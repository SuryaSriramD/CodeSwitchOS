use super::*;
use crate::codex_demo::{run_child, Tools};
use codeswitch_orchestrator::peer_integration::PeerCheckResult;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        LazyLock, Mutex,
    },
    time::Duration,
};
use std::{io::Read, os::unix::fs::MetadataExt};
static OWNERS: LazyLock<Mutex<BTreeMap<Uuid, Arc<AtomicBool>>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));
pub(super) fn reconcile_interrupted(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
) -> Result<(), codeswitch_orchestrator::Error> {
    let owners = OWNERS.lock().map_err(|_| {
        codeswitch_orchestrator::Error::InvalidState("Check ownership is unavailable.".into())
    })?;
    for review in service.peer_integrations(session, project)? {
        if review.phase == "checking" && !owners.contains_key(&review.id) {
            service.mark_peer_checks_interrupted(session, project, review.id)?;
        }
    }
    Ok(())
}
pub fn stop_all_checks() {
    if let Ok(owners) = OWNERS.lock() {
        for stop in owners.values() {
            stop.store(true, Ordering::Release);
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopRequest {
    id: Uuid,
}
#[tauri::command]
pub fn stop_peer_integration_checks(request: StopRequest) -> Result<(), String> {
    let owners = OWNERS.lock().map_err(|_| "Check owner unavailable")?;
    if let Some(stop) = owners.get(&request.id) {
        stop.store(true, Ordering::Release);
        Ok(())
    } else {
        Err("No retained check process is running. Refresh the saved review.".into())
    }
}
struct OwnerGuard(Uuid);
impl Drop for OwnerGuard {
    fn drop(&mut self) {
        if let Ok(mut owners) = OWNERS.lock() {
            owners.remove(&self.0);
        }
    }
}
#[tauri::command]
pub async fn run_peer_integration_checks(
    state: State<'_, DesktopState>,
    request: ApplyRequest,
) -> Result<PeerIntegrationView, String> {
    run(state, move |service, session, blobs, parent| {
        let stop = Arc::new(AtomicBool::new(false));
        {
            let mut owners = OWNERS.lock().map_err(|_| {
                codeswitch_orchestrator::Error::InvalidState(
                    "Check ownership is unavailable.".into(),
                )
            })?;
            if owners.contains_key(&request.id) {
                return Err(codeswitch_orchestrator::Error::InvalidState(
                    "These checks are already running.".into(),
                ));
            }
            owners.insert(request.id, Arc::clone(&stop));
        }
        let _owner = OwnerGuard(request.id);
        let prepared = service.begin_peer_integration_checks(
            session,
            blobs,
            request.project_id,
            request.id,
            &request.expected_digest,
            &parent.join("checks"),
        )?;
        let mut results = Vec::new();
        let mut settled = true;
        for check in &prepared.checks {
            if stop.load(Ordering::Acquire) {
                break;
            }
            let result = run_reviewed_check(check, &prepared.root, &stop, || {
                service
                    .peer_integration_check_preflight(session, &prepared, check)
                    .map_err(|e| e.to_string())
            });
            settled &= result.settled;
            results.push(result);
            if !settled {
                break;
            }
        }
        service.finish_peer_integration_checks(session, &prepared, results, settled)
    })
    .await
}
/// Shared native check runner. The caller supplies a live core ownership and
/// exact-definition preflight immediately before the subprocess is launched.
pub(crate) fn run_reviewed_check(
    check: &codeswitch_orchestrator::peer_integration::PeerCheckExecution,
    root: &Path,
    stop: &AtomicBool,
    preflight: impl Fn() -> Result<(), String>,
) -> PeerCheckResult {
    let mut launch_evidence = String::new();
    let discovery_uncertain = AtomicBool::new(false);
    let outcome = (|| {
        preflight()?;
        let mut tools = Tools::discover();
        let home = root.join(".codeswitch-check-home");
        let temporary = root.join(".codeswitch-check-tmp");
        std::fs::create_dir_all(&home).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&temporary).map_err(|e| e.to_string())?;
        tools.home = home;
        let cwd = root
            .join(&check.definition.relative_cwd)
            .canonicalize()
            .map_err(|e| e.to_string())?;
        if !cwd.starts_with(root) {
            return Err("Configured check directory escapes its disposable copy.".into());
        }
        let developer = DeveloperTools::discover(&tools, root, stop, &discovery_uncertain)?;
        let configured = program(&check.definition.program, root, &tools)?;
        let executable = resolve_developer_shim(
            &configured,
            developer.as_ref(),
            &tools,
            root,
            stop,
            &discovery_uncertain,
        )?;
        let identity = FileIdentity::capture(&executable, true)?;
        let configured_identity = FileIdentity::capture(&configured, true)?;
        launch_evidence = format!(
            "Native launch identity: {}\n",
            serde_json::to_string(&serde_json::json!({
                "configured": configured_identity, "executable": identity,
                "developer": developer,
            }))
            .map_err(|e| e.to_string())?
        );
        if launch_evidence.len() > 2200 {
            return Err(
                "Native toolchain identity exceeds the retained check evidence limit.".into(),
            );
        }
        let policy = profile_with_developer(root, developer.as_ref())?;
        preflight()?;
        let mut args = vec![
            OsString::from("-p"),
            policy.into(),
            "/usr/bin/env".into(),
            format!("TMPDIR={}", temporary.display()).into(),
        ];
        if let Some(developer) = &developer {
            args.push(format!("DEVELOPER_DIR={}", developer.directory.path.display()).into());
            args.push(format!("SDKROOT={}", developer.sdk.path.display()).into());
        }
        args.push(executable.into_os_string());
        args.extend(check.definition.args.iter().map(OsString::from));
        // Runtime selection is observed native evidence, separate from the
        // user's immutable command definition. A changed selection is refused.
        if DeveloperTools::discover(&tools, root, stop, &discovery_uncertain)? != developer
            || FileIdentity::capture(&configured_identity.path, true)? != configured_identity
            || FileIdentity::capture(&identity.path, true)? != identity
        {
            return Err("The selected developer toolchain changed before the check could start. Review and run the check again.".into());
        }
        preflight()?;
        run_child(
            &tools,
            Path::new("/usr/bin/sandbox-exec"),
            &cwd,
            &args,
            Duration::from_millis(check.definition.timeout_ms),
            1024 * 1024,
            stop,
            |_| Ok(()),
        )
    })();
    let (exit_code, output, passed, settled) = match outcome {
        Ok(output) => {
            let text = format!(
                "{}{}\n{}",
                launch_evidence,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            (
                output.code,
                codeswitch_storage::redact_text(&text)
                    .chars()
                    .take(3000)
                    .collect(),
                output.code == Some(0) && !output.uncertain && !stop.load(Ordering::Acquire),
                !output.uncertain,
            )
        }
        Err(error) => (
            None,
            format!("{launch_evidence}{error}"),
            false,
            !discovery_uncertain.load(Ordering::Acquire),
        ),
    };
    PeerCheckResult {
        check_id: check.check_id,
        definition_hash: check.definition_hash.clone(),
        authorization_generation: check.authorization_generation,
        title: check.definition.title.clone(),
        exit_code,
        output,
        passed,
        settled,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct FileIdentity {
    path: PathBuf,
    device: u64,
    inode: u64,
    length: u64,
    modified: (i64, i64),
    sha256: Option<String>,
}
impl FileIdentity {
    fn capture(path: &Path, hash: bool) -> Result<Self, String> {
        let path = path.canonicalize().map_err(|e| e.to_string())?;
        let metadata = std::fs::metadata(&path).map_err(|e| e.to_string())?;
        let sha256 = if hash {
            if !metadata.is_file() || metadata.len() > 512 * 1024 * 1024 {
                return Err("The configured executable exceeds the native identity limit.".into());
            }
            let mut file = std::fs::File::open(&path).map_err(|e| e.to_string())?;
            let mut digest = Sha256::new();
            let mut buffer = [0; 64 * 1024];
            loop {
                let count = file.read(&mut buffer).map_err(|e| e.to_string())?;
                if count == 0 {
                    break;
                }
                digest.update(&buffer[..count]);
            }
            let after = file.metadata().map_err(|e| e.to_string())?;
            if (
                metadata.dev(),
                metadata.ino(),
                metadata.len(),
                metadata.mtime(),
                metadata.mtime_nsec(),
            ) != (
                after.dev(),
                after.ino(),
                after.len(),
                after.mtime(),
                after.mtime_nsec(),
            ) {
                return Err(
                    "The configured executable changed while its identity was read.".into(),
                );
            }
            Some(format!("{:x}", digest.finalize()))
        } else {
            None
        };
        Ok(Self {
            path,
            device: metadata.dev(),
            inode: metadata.ino(),
            length: metadata.len(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            sha256,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
struct DeveloperTools {
    directory: FileIdentity,
    sdk: FileIdentity,
    bundle: FileIdentity,
}
impl DeveloperTools {
    fn discover(
        tools: &Tools,
        root: &Path,
        stop: &AtomicBool,
        uncertain: &AtomicBool,
    ) -> Result<Option<Self>, String> {
        let Some(directory) = native_tool_path(
            tools,
            root,
            "/usr/bin/xcode-select",
            &["-p"],
            stop,
            uncertain,
        )?
        else {
            return Ok(None);
        };
        let bundle = directory
            .ancestors()
            .find(|p| p.extension().is_some_and(|ext| ext == "app"))
            .unwrap_or(&directory)
            .to_path_buf();
        if directory
            .file_name()
            .is_none_or(|name| name != "Developer" && name != "CommandLineTools")
            || bundle.parent().is_none()
            || !directory.is_dir()
        {
            return Err(
                "The selected developer directory has an unsupported native layout.".into(),
            );
        }
        let sdk = native_tool_path(
            tools,
            root,
            "/usr/bin/xcrun",
            // Explicit SDK: plain `xcrun` can resolve to the CommandLineTools SDK on macOS 27.
            &["--sdk", "macosx", "--show-sdk-path"],
            stop,
            uncertain,
        )?
        .ok_or("The selected developer SDK is unavailable.")?;
        if !sdk.starts_with(&bundle) || !sdk.is_dir() {
            return Err("The selected SDK is outside its developer toolchain.".into());
        }
        Ok(Some(Self {
            directory: FileIdentity::capture(&directory, false)?,
            sdk: FileIdentity::capture(&sdk, false)?,
            bundle: FileIdentity::capture(&bundle, false)?,
        }))
    }
}

fn native_tool_path(
    tools: &Tools,
    root: &Path,
    command: &str,
    args: &[&str],
    stop: &AtomicBool,
    uncertain: &AtomicBool,
) -> Result<Option<PathBuf>, String> {
    let result = run_child(
        tools,
        Path::new(command),
        root,
        &args.iter().map(OsString::from).collect::<Vec<_>>(),
        Duration::from_secs(5),
        4096,
        stop,
        |_| Ok(()),
    )?;
    if result.uncertain {
        uncertain.store(true, Ordering::Release);
        return Err("Native developer-tool discovery could not be fully observed.".into());
    }
    if result.code != Some(0) {
        return Ok(None);
    }
    let value = std::str::from_utf8(&result.stdout)
        .map_err(|_| "Native developer path is not UTF-8")?
        .trim();
    let path = Path::new(value);
    if !path.is_absolute() || value.lines().count() != 1 {
        return Err("Native developer-tool discovery returned an invalid path.".into());
    }
    path.canonicalize().map(Some).map_err(|e| e.to_string())
}

fn resolve_developer_shim(
    configured: &Path,
    developer: Option<&DeveloperTools>,
    tools: &Tools,
    root: &Path,
    stop: &AtomicBool,
    uncertain: &AtomicBool,
) -> Result<PathBuf, String> {
    let Some(developer) = developer else {
        return Ok(configured.to_owned());
    };
    let shim = std::fs::metadata("/usr/bin/clang").map_err(|e| e.to_string())?;
    let metadata = std::fs::metadata(configured).map_err(|e| e.to_string())?;
    // Apple's /usr/bin developer shims are hard links to one launcher. Resolve
    // the selected tool before entering the sandbox: xcrun itself overwrites
    // TMPDIR, which must never grant the check the user's whole temporary tree.
    if configured.parent() != Some(Path::new("/usr/bin"))
        || (metadata.dev(), metadata.ino()) != (shim.dev(), shim.ino())
    {
        return Ok(configured.to_owned());
    }
    let name = configured
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("Developer tool name must be UTF-8")?;
    let resolved = native_tool_path(
        tools,
        root,
        "/usr/bin/xcrun",
        &["--find", name],
        stop,
        uncertain,
    )?
    .ok_or("The selected developer executable is unavailable.")?;
    if !resolved.starts_with(&developer.bundle.path) {
        return Err("The resolved developer executable is outside its selected toolchain.".into());
    }
    Ok(resolved)
}
fn program(value: &str, root: &Path, tools: &Tools) -> Result<PathBuf, String> {
    use std::os::unix::fs::PermissionsExt;
    let path = Path::new(value);
    let resolved = if path.is_absolute() {
        path.canonicalize().ok()
    } else if value.contains('/') {
        root.join(path).canonicalize().ok()
    } else {
        std::env::split_paths(&tools.path).find_map(|folder| folder.join(value).canonicalize().ok())
    }
    .ok_or_else(|| format!("Configured check executable '{value}' is unavailable."))?;
    if !resolved.starts_with(root)
        && !["/usr", "/bin", "/sbin", "/opt/homebrew"]
            .iter()
            .any(|base| resolved.starts_with(base))
    {
        return Err(
            "Configured executable is outside the supported system/toolchain directories.".into(),
        );
    }
    let metadata = std::fs::metadata(&resolved).map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return Err("Configured check executable is not executable.".into());
    }
    Ok(resolved)
}
#[cfg(test)]
fn profile(root: &Path) -> Result<String, String> {
    profile_with_developer(root, None)
}
fn profile_with_developer(
    root: &Path,
    developer: Option<&DeveloperTools>,
) -> Result<String, String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let path = serde_json::to_string(root.to_str().ok_or("Check path must be UTF-8")?)
        .map_err(|e| e.to_string())?;
    let mut extra = String::new();
    let mut ancestors = std::collections::BTreeSet::new();
    ancestors.extend(root.ancestors().map(Path::to_path_buf));
    if let Some(developer) = developer {
        let bundle = serde_json::to_string(&developer.bundle.path).map_err(|e| e.to_string())?;
        extra.push_str(&format!("(allow file-read* (subpath {bundle}))"));
        ancestors.extend(developer.directory.path.ancestors().map(Path::to_path_buf));
    }
    for ancestor in ancestors {
        extra.push_str(&format!(
            "(allow file-read-metadata (literal {}))",
            serde_json::to_string(&ancestor).map_err(|e| e.to_string())?
        ));
    }
    Ok(format!("(version 1)(deny default)(allow process*)(allow signal)(allow sysctl-read)(allow mach-lookup){extra}(allow file-read* (literal \"/\") (literal \"/private/var/select/sh\") (subpath \"/System\") (subpath \"/Library\") (subpath \"/usr\") (subpath \"/bin\") (subpath \"/sbin\") (subpath \"/opt/homebrew\") (subpath \"/private/var/db\") (subpath \"/dev\") (subpath {path}))(allow file-write* (subpath {path})(literal \"/dev/null\"))"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn configured_check_sandbox_denies_network_and_original_writes() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("check");
        std::fs::create_dir(&root).unwrap();
        let outside = temp.path().join("original.txt");
        std::fs::write(&outside, "unchanged").unwrap();
        let root = root.canonicalize().unwrap();
        let tools = Tools::discover();
        let args = vec![
            "-p".into(),
            profile(&root).unwrap().into(),
            "/bin/sh".into(),
            "-c".into(),
            format!(
                "echo changed > {}; /usr/bin/nc -vz -G 1 127.0.0.1 9; echo inside > result.txt",
                outside.display()
            )
            .into(),
        ];
        let output = run_child(
            &tools,
            Path::new("/usr/bin/sandbox-exec"),
            &root,
            &args,
            Duration::from_secs(5),
            16384,
            &AtomicBool::new(false),
            |_| Ok(()),
        )
        .unwrap();
        assert!(!output.uncertain);
        assert_eq!(
            output.code,
            Some(0),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "unchanged");
        assert_eq!(
            std::fs::read_to_string(root.join("result.txt")).unwrap(),
            "inside\n"
        );
        assert!(String::from_utf8_lossy(&output.stderr).contains("Operation not permitted"));
    }

    #[test]
    fn selected_developer_checks_keep_private_temporary_files_and_denials() {
        use codeswitch_orchestrator::{peer_integration::PeerCheckExecution, project_checks::*};
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("check");
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let original = temp.path().join("original.txt");
        std::fs::write(&original, "unchanged").unwrap();
        let stop = AtomicBool::new(false);
        if DeveloperTools::discover(&Tools::discover(), &root, &stop, &AtomicBool::new(false))
            .unwrap()
            .is_none()
        {
            eprintln!(
                "No selected developer toolchain; the generic sandbox regression still applies."
            );
            return;
        }
        let check = |program: &str, args: Vec<String>| PeerCheckExecution {
            check_id: Uuid::new_v4(),
            definition_hash: "native-regression".into(),
            authorization_generation: 1,
            definition: CheckDefinition {
                title: "Developer tool regression".into(),
                purpose: "Verify native toolchain and private temp".into(),
                kind: CheckKind::Test,
                program: program.into(),
                args,
                relative_cwd: ".".into(),
                timeout_ms: 15_000,
                target: CheckTarget::Integration,
                required_environment_names: vec![],
                network: CheckNetwork::Denied,
            },
        };
        let python = format!(
            r#"import errno, os, pathlib, socket, tempfile
root = pathlib.Path.cwd()
assert pathlib.Path(tempfile.gettempdir()) == root / '.codeswitch-check-tmp'
with tempfile.TemporaryFile() as f:
    f.write(b'private temporary bytes'); f.seek(0); assert f.read() == b'private temporary bytes'
outside = pathlib.Path({})
for operation in [lambda: outside.write_text('changed'), lambda: outside.read_text()]:
    try: operation()
    except PermissionError: pass
    else: raise AssertionError('original file was accessible')
s = socket.socket()
try:
    try: s.connect(('127.0.0.1', 9))
    except OSError as error: assert error.errno in (errno.EPERM, errno.EACCES), error
    else: raise AssertionError('network was allowed')
finally: s.close()
print('PYTHON_PRIVATE_TMP_AND_DENIALS_OK')
"#,
            serde_json::to_string(&original).unwrap()
        );
        let python = run_reviewed_check(
            &check("/usr/bin/python3", vec!["-c".into(), python]),
            &root,
            &stop,
            || Ok(()),
        );
        assert!(
            python.passed && python.output.contains("PYTHON_PRIVATE_TMP_AND_DENIALS_OK"),
            "{}",
            python.output
        );
        assert!(
            python.output.contains("sha256") && python.output.contains("Native launch identity:")
        );
        std::fs::write(
            root.join("probe.c"),
            "#include <stdio.h>\nint main(void){puts(\"CLANG_PRIVATE_TMP_OK\");return 0;}\n",
        )
        .unwrap();
        let compiled = run_reviewed_check(
            &check(
                "/usr/bin/clang",
                vec!["probe.c".into(), "-o".into(), "probe".into()],
            ),
            &root,
            &stop,
            || Ok(()),
        );
        assert!(compiled.passed, "{}", compiled.output);
        let executed = run_reviewed_check(&check("./probe", vec![]), &root, &stop, || Ok(()));
        assert!(
            executed.passed && executed.output.contains("CLANG_PRIVATE_TMP_OK"),
            "{}",
            executed.output
        );
        assert_eq!(std::fs::read_to_string(original).unwrap(), "unchanged");
    }

    #[test]
    fn native_executable_identity_rejects_replacement_before_spawn() {
        use codeswitch_orchestrator::{peer_integration::PeerCheckExecution, project_checks::*};
        use std::{cell::Cell, os::unix::fs::PermissionsExt};
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let executable = root.join("tool");
        std::fs::write(&executable, "#!/bin/sh\nprintf old > executed\n").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let calls = Cell::new(0);
        let check = PeerCheckExecution {
            check_id: Uuid::new_v4(),
            definition_hash: "replacement-regression".into(),
            authorization_generation: 1,
            definition: CheckDefinition {
                title: "Native identity".into(),
                purpose: "Reject replacement".into(),
                kind: CheckKind::Test,
                program: "./tool".into(),
                args: vec![],
                relative_cwd: ".".into(),
                timeout_ms: 5000,
                target: CheckTarget::Integration,
                required_environment_names: vec![],
                network: CheckNetwork::Denied,
            },
        };
        let result = run_reviewed_check(&check, &root, &AtomicBool::new(false), || {
            calls.set(calls.get() + 1);
            if calls.get() == 2 {
                std::fs::write(&executable, "#!/bin/sh\nprintf changed > executed\n").unwrap();
            }
            Ok(())
        });
        assert!(!result.passed && result.settled);
        assert!(
            result
                .output
                .contains("changed before the check could start"),
            "{}",
            result.output
        );
        assert!(!temp.path().join("executed").exists());
    }

    #[test]
    fn unbounded_native_discovery_output_retains_uncertain_ownership() {
        let temp = tempfile::tempdir().unwrap();
        let uncertain = AtomicBool::new(false);
        let result = native_tool_path(
            &Tools::discover(),
            temp.path(),
            "/usr/bin/yes",
            &["fixture output"],
            &AtomicBool::new(false),
            &uncertain,
        );
        assert!(result.is_err());
        assert!(uncertain.load(Ordering::Acquire));
    }
}
