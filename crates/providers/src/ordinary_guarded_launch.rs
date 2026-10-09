//! Fixed native-owned launch recipe, NOT an accepting runtime qualification.
//! Public CommandSpec/measurements/receipts cannot construct these private
//! resources. Genuine endpoint, loaded-image, provider/tool and account controls
//! are still prerequisites to the coordinator's separate profile issuer.
use super::*;
use crate::{
    ordinary_startup::{coordinator_recipe, recipe},
    qualification::measure_launch_files,
};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom},
    net::{Ipv4Addr, TcpListener},
    os::{
        fd::AsFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
};
const MAX_FILE: usize = 64 * 1024;
const MAX_RETAINED: usize = 256 * 1024;

struct HeldDirectory {
    path: PathBuf,
    file: File,
    device: u64,
    inode: u64,
    private: bool,
}
impl HeldDirectory {
    fn open(path: &Path, private: bool) -> io::Result<Self> {
        canonical(path)?;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)?;
        let metadata = file.metadata()?;
        let result = Self {
            path: path.into(),
            file,
            device: metadata.dev(),
            inode: metadata.ino(),
            private,
        };
        result.verify()?;
        Ok(result)
    }
    fn verify(&self) -> io::Result<()> {
        canonical(&self.path)?;
        let held = self.file.metadata()?;
        let current = std::fs::symlink_metadata(&self.path)?;
        if !held.is_dir()
            || !current.is_dir()
            || held.dev() != self.device
            || held.ino() != self.inode
            || current.dev() != self.device
            || current.ino() != self.inode
            || self.private
                && (current.uid() != unsafe { libc::geteuid() } || current.mode() & 0o077 != 0)
        {
            return Err(invalid("Original guarded directory changed"));
        }
        Ok(())
    }
}
struct HeldInput {
    path: PathBuf,
    file: Mutex<File>,
    identity: [u64; 4],
    digest: [u8; 32],
}
impl HeldInput {
    fn open(path: &Path, expected: Option<&[u8]>) -> io::Result<Self> {
        canonical(path)?;
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.mode() & 0o077 != 0
            || metadata.len() > MAX_FILE as u64
        {
            return Err(invalid(
                "Original configuration must be private and bounded",
            ));
        }
        let mut bytes = Vec::new();
        (&mut file)
            .take(MAX_FILE as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_FILE || expected.is_some_and(|value| value != bytes) {
            bytes.fill(0);
            return Err(invalid(
                "Guarded configuration differs from the fixed recipe",
            ));
        }
        let digest = Sha256::digest(&bytes).into();
        bytes.fill(0);
        Ok(Self {
            path: path.into(),
            file: Mutex::new(file),
            identity: identity(&metadata),
            digest,
        })
    }
    fn verify(&self) -> io::Result<()> {
        canonical(&self.path)?;
        let current = std::fs::symlink_metadata(&self.path)?;
        let mut file = self
            .file
            .lock()
            .map_err(|_| invalid("Original configuration custody was interrupted"))?;
        if !current.is_file()
            || current.uid() != unsafe { libc::geteuid() }
            || current.mode() & 0o077 != 0
            || identity(&current) != self.identity
            || identity(&file.metadata()?) != self.identity
        {
            return Err(invalid("Original guarded configuration changed"));
        }
        file.seek(SeekFrom::Start(0))?;
        let mut bytes = Vec::new();
        (&mut *file)
            .take(MAX_FILE as u64 + 1)
            .read_to_end(&mut bytes)?;
        let matched =
            bytes.len() <= MAX_FILE && <[u8; 32]>::from(Sha256::digest(&bytes)) == self.digest;
        bytes.fill(0);
        if !matched {
            return Err(invalid("Original guarded configuration bytes changed"));
        }
        Ok(())
    }
}
fn identity(meta: &std::fs::Metadata) -> [u64; 4] {
    [meta.dev(), meta.ino(), meta.len(), u64::from(meta.mode())]
}
fn canonical(path: &Path) -> io::Result<()> {
    if !path.is_absolute()
        || path.as_os_str().len() > 4096
        || path
            .to_str()
            .is_none_or(|p| p.chars().any(char::is_control))
        || path.canonicalize()? != path
    {
        return Err(invalid("Guarded launch requires exact canonical paths"));
    }
    Ok(())
}
fn exact_entries(path: &Path, expected: &[&str]) -> io::Result<()> {
    let mut names = Vec::new();
    for item in std::fs::read_dir(path)? {
        let item = item?;
        if names.len() >= 8 || item.file_type()?.is_symlink() {
            return Err(invalid("Unexpected guarded configuration entry"));
        }
        names.push(
            item.file_name()
                .into_string()
                .map_err(|_| invalid("Unexpected guarded configuration name"))?,
        );
    }
    names.sort();
    let mut expected: Vec<_> = expected.iter().map(|s| (*s).to_owned()).collect();
    expected.sort();
    if names != expected {
        return Err(invalid("The exact guarded configuration namespace changed"));
    }
    Ok(())
}
struct Resources {
    spec: CommandSpec,
    measured: crate::qualification::LaunchFileMeasurement,
    runtime_file: File,
    wrapper_file: File,
    directories: Vec<HeldDirectory>,
    inputs: Vec<HeldInput>,
    auth_present: bool,
    responses_base: Option<String>,
    listener: TcpListener,
    port: u16,
    home: PathBuf,
    launch_digest: String,
    bytes: usize,
    attempted: AtomicBool,
    failed: AtomicBool,
}
/// Native-created recipe custody only. Non-Clone/non-Serde; no constructor from
/// a mutable CommandSpec or a saved successful transcript. The process retains
/// the same allocation and its original files/listener after a one-shot launch.
pub struct GuardedOrdinaryLaunch {
    resources: Arc<Resources>,
}
impl GuardedOrdinaryLaunch {
    /// Read/open explicit original resources only. No provider process, account
    /// discovery or configuration mutation. The URL must be the exact retained
    /// native gate's credential; matching syntax/listener is NOT route authority.
    pub fn prepare_codex(
        runtime: &Path,
        repository: &Path,
        configuration: &Path,
        listener: &TcpListener,
        proxy_url: &str,
    ) -> io::Result<Self> {
        let address = listener.local_addr()?;
        let suffix = format!("@127.0.0.1:{}", address.port());
        let Some(token) = proxy_url
            .strip_prefix("http://codeswitch:")
            .and_then(|s| s.strip_suffix(&suffix))
        else {
            return Err(invalid("Foreign proxy launch configuration"));
        };
        if token.len() != 64 || !token.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(invalid("Foreign proxy launch credential"));
        }
        Self::prepare_fixed(
            runtime,
            repository,
            configuration,
            listener,
            Some(proxy_url),
            None,
        )
    }
    /// Separate fixed HTTP gateway candidate; only exact native configuration
    /// bytes are accepted. This does not authenticate a URL as network authority.
    pub fn prepare_codex_responses(
        runtime: &Path,
        repository: &Path,
        configuration: &Path,
        listener: &TcpListener,
        base: &str,
    ) -> io::Result<Self> {
        let port = listener.local_addr()?.port();
        if !base.starts_with(&format!("http://127.0.0.1:{port}/codeswitch/"))
            || crate::ordinary_startup::responses_recipe::configuration(base).is_none()
        {
            return Err(invalid("Foreign fixed Responses gateway configuration"));
        }
        Self::prepare_fixed(
            runtime,
            repository,
            configuration,
            listener,
            None,
            Some(base),
        )
    }
    fn prepare_fixed(
        runtime: &Path,
        repository: &Path,
        configuration: &Path,
        listener: &TcpListener,
        proxy_url: Option<&str>,
        responses_base: Option<&str>,
    ) -> io::Result<Self> {
        if !cfg!(target_os = "macos") {
            return Err(invalid("The coordinator guard is unavailable on this OS"));
        }
        if configuration.starts_with(repository) || repository.starts_with(configuration) {
            return Err(invalid(
                "Guarded configuration and repository must be disjoint",
            ));
        }
        let address = listener.local_addr()?;
        if address.ip() != Ipv4Addr::LOCALHOST || address.port() == 0 {
            return Err(invalid("An exact native loopback listener is required"));
        }
        let expected_configuration = match responses_base {
            Some(base) => crate::ordinary_startup::responses_recipe::configuration(base)
                .ok_or_else(|| invalid("Fixed Responses configuration unavailable"))?,
            None => recipe::configuration(),
        };
        let measured = measure_launch_files(runtime, Path::new(recipe::OUTER_GUARD_WRAPPER))
            .map_err(invalid)?;
        let runtime_file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(runtime)?;
        let wrapper_file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(recipe::OUTER_GUARD_WRAPPER)?;
        let home = configuration.join("provider-home");
        let directories = vec![
            HeldDirectory::open(repository, false)?,
            HeldDirectory::open(configuration, true)?,
            HeldDirectory::open(&configuration.join("home"), true)?,
            HeldDirectory::open(&home, true)?,
            HeldDirectory::open(&configuration.join("runtime-tmp"), true)?,
        ];
        let mut inputs = vec![
            HeldInput::open(
                &home.join("config.toml"),
                Some(expected_configuration.as_bytes()),
            )?,
            HeldInput::open(
                &home.join("environments.toml"),
                Some(recipe::ENVIRONMENTS.as_bytes()),
            )?,
        ];
        let auth_present = match std::fs::symlink_metadata(home.join("auth.json")) {
            Ok(_) => {
                inputs.push(HeldInput::open(&home.join("auth.json"), None)?);
                true
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error),
        };
        // No inherited config/helper/loader/plugin/search path is admitted.
        let args = coordinator_recipe::guard_parameters_for_repository(
            runtime,
            repository,
            configuration,
            address.port(),
        )
        .ok_or_else(|| invalid("Guarded launch paths exceed the fixed recipe"))?
        .into_iter()
        .chain([runtime
            .to_str()
            .ok_or_else(|| invalid("Non-UTF8 runtime"))?
            .to_owned()])
        .chain(recipe::arguments())
        .map(Into::into)
        .collect();
        let mut spec = CommandSpec {
            program: recipe::OUTER_GUARD_WRAPPER.into(),
            args,
            cwd: repository.into(),
            environment: [
                ("HOME", configuration.join("home").into_os_string()),
                ("CODEX_HOME", home.clone().into_os_string()),
                ("TMPDIR", configuration.join("runtime-tmp").into_os_string()),
                ("PATH", "/usr/bin:/bin".into()),
                ("LC_ALL", "C".into()),
            ]
            .into_iter()
            .map(|(key, value)| (key.into(), value))
            .collect(),
            max_output_bytes: recipe::MAX_STREAM_BYTES,
        };
        if let Some(proxy) = proxy_url {
            for key in ["HTTPS_PROXY", "HTTP_PROXY", "https_proxy", "http_proxy"] {
                spec.environment.insert(key.into(), proxy.into());
            }
            for key in ["NO_PROXY", "no_proxy"] {
                spec.environment.insert(key.into(), "".into());
            }
        }
        let specification_digest = ordinary_launch_digest(&spec).map_err(invalid)?;
        let launch_digest = if responses_base.is_some() {
            // The endpoint secret stays out of process arguments/environment,
            // but its immutable native configuration still binds the profile.
            format!(
                "{:x}",
                Sha256::digest(
                    serde_json::to_vec(&(
                        crate::ordinary_startup::responses_recipe::TEMPLATE,
                        &specification_digest,
                        &expected_configuration,
                    ))
                    .map_err(invalid)?
                )
            )
        } else {
            specification_digest
        };
        let bytes = spec
            .args
            .iter()
            .map(|a| a.len())
            .sum::<usize>()
            .checked_add(
                spec.environment
                    .iter()
                    .map(|(a, b)| a.len() + b.len())
                    .sum(),
            )
            .and_then(|n| n.checked_add(spec.program.as_os_str().len()))
            .and_then(|n| n.checked_add(spec.cwd.as_os_str().len()))
            .and_then(|n| n.checked_add(home.as_os_str().len()))
            .and_then(|n| n.checked_add(directories.iter().map(|d| d.path.as_os_str().len()).sum()))
            .and_then(|n| n.checked_add(inputs.iter().map(|i| i.path.as_os_str().len()).sum()))
            .and_then(|n| n.checked_add(responses_base.map_or(0, str::len)))
            .and_then(|n| n.checked_add(3 * MAX_FILE))
            .ok_or_else(|| invalid("Guarded launch exceeds its retained budget"))?;
        if bytes > MAX_RETAINED {
            return Err(invalid("Guarded launch exceeds its retained budget"));
        }
        let owner = Self {
            resources: Arc::new(Resources {
                spec,
                measured,
                runtime_file,
                wrapper_file,
                directories,
                inputs,
                auth_present,
                responses_base: responses_base.map(str::to_owned),
                listener: listener.try_clone()?,
                port: address.port(),
                home,
                launch_digest,
                bytes,
                attempted: AtomicBool::new(false),
                failed: AtomicBool::new(false),
            }),
        };
        owner.verify()?;
        Ok(owner)
    }
    pub fn verify(&self) -> io::Result<()> {
        if self.resources.failed.load(Ordering::Acquire) {
            return Err(invalid("Original guarded resources require recovery"));
        }
        let result = self.verify_current();
        if result.is_err() {
            self.resources.failed.store(true, Ordering::Release);
        }
        result
    }
    fn verify_current(&self) -> io::Result<()> {
        let r = &self.resources;
        verify_file_identity(r.measured.runtime()).map_err(invalid)?;
        verify_file_identity(r.measured.helper()).map_err(invalid)?;
        for (file, measured) in [
            (&r.runtime_file, r.measured.runtime()),
            (&r.wrapper_file, r.measured.helper()),
        ] {
            let meta = file.metadata()?;
            if meta.dev().to_string() != measured.device
                || meta.ino().to_string() != measured.inode
                || meta.len() != measured.size_bytes
            {
                return Err(invalid("Original guarded executable custody changed"));
            }
        }
        for directory in &r.directories {
            directory.verify()?;
        }
        for input in &r.inputs {
            input.verify()?;
        }
        exact_entries(
            &r.directories[1].path,
            &["home", "provider-home", "runtime-tmp"],
        )?;
        exact_entries(&r.directories[2].path, &[])?;
        exact_entries(
            &r.home,
            if r.auth_present {
                &["config.toml", "environments.toml", "auth.json"]
            } else {
                &["config.toml", "environments.toml"]
            },
        )?;
        if !r.auth_present {
            match std::fs::symlink_metadata(r.home.join("auth.json")) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                _ => return Err(invalid("The original signed-out credential state changed")),
            }
        }
        if r.listener.local_addr()? != std::net::SocketAddr::from((Ipv4Addr::LOCALHOST, r.port)) {
            return Err(invalid("Original guarded listener changed"));
        }
        Ok(())
    }
    pub fn runtime(&self) -> &MeasuredExecutable {
        self.resources.measured.runtime()
    }
    pub fn specification(&self) -> &CommandSpec {
        &self.resources.spec
    }
    pub fn codex_home(&self) -> &Path {
        &self.resources.home
    }
    pub fn launch_digest(&self) -> &str {
        &self.resources.launch_digest
    }
    pub fn retained_bytes(&self) -> usize {
        self.resources.bytes
    }
    pub(super) fn responses_base(&self) -> Option<&str> {
        self.resources.responses_base.as_deref()
    }
    pub(super) fn retain(&self) -> Self {
        Self {
            resources: Arc::clone(&self.resources),
        }
    }
    pub(super) fn spawn(&self) -> io::Result<NativeRunner> {
        if self.resources.attempted.swap(true, Ordering::AcqRel) {
            return Err(invalid("Original guarded launch was already attempted"));
        }
        self.verify()?;
        NativeRunner::spawn_duplex_in_directory(
            &self.resources.spec,
            self.resources.directories[0].file.as_fd(),
        )
    }
}

#[cfg(all(test, target_os = "macos"))]
#[path = "ordinary_guarded_launch_tests.rs"]
mod tests;
