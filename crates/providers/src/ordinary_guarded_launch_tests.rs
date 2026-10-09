//! Disposable native launch custody only; no provider, account, endpoint,
//! containment qualification or accepting profile is synthesized by these tests.
use super::*;
use std::{ffi::OsStr, os::unix::fs::PermissionsExt};
struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    configuration: PathBuf,
    listener: TcpListener,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let root = base.join("repository");
        let configuration = base.join("configuration");
        for path in [
            &root,
            &configuration,
            &configuration.join("home"),
            &configuration.join("provider-home"),
            &configuration.join("runtime-tmp"),
        ] {
            std::fs::create_dir(path).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        for (name, bytes) in [
            ("config.toml", recipe::configuration()),
            ("environments.toml", recipe::ENVIRONMENTS.into()),
        ] {
            private_write(
                &configuration.join("provider-home").join(name),
                bytes.as_bytes(),
            );
        }
        Self {
            _dir: dir,
            root,
            configuration,
            listener: TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap(),
        }
    }
    fn prepare(&self) -> GuardedOrdinaryLaunch {
        self.prepare_with_url(&format!(
            "http://codeswitch:{}@127.0.0.1:{}",
            "a".repeat(64),
            self.listener.local_addr().unwrap().port()
        ))
        .unwrap()
    }
    fn prepare_with_url(&self, url: &str) -> io::Result<GuardedOrdinaryLaunch> {
        GuardedOrdinaryLaunch::prepare_codex(
            Path::new("/usr/bin/true"),
            &self.root,
            &self.configuration,
            &self.listener,
            url,
        )
    }
}
fn private_write(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}
#[test]
fn fixed_factory_retains_actual_runtime_wrapper_and_disjoint_configuration() {
    let f = Fixture::new();
    let launch = f.prepare();
    launch.verify().unwrap();
    assert_eq!(launch.runtime().path, Path::new("/usr/bin/true"));
    assert_eq!(
        launch.specification().program,
        Path::new(recipe::OUTER_GUARD_WRAPPER)
    );
    assert_eq!(launch.specification().cwd, f.root);
    assert_eq!(launch.codex_home(), f.configuration.join("provider-home"));
    let mut copy = launch.specification().clone();
    copy.environment
        .insert("OPENAI_API_KEY".into(), "forged".into());
    assert_ne!(
        ordinary_launch_digest(&copy).unwrap(),
        launch.launch_digest()
    );
    assert!(!launch
        .specification()
        .environment
        .contains_key(OsStr::new("OPENAI_API_KEY")));
    assert!(launch.retained_bytes() <= MAX_RETAINED);
    assert!(f
        .prepare_with_url("http://codeswitch:bad@127.0.0.1:1234")
        .is_err());
}
#[test]
fn changed_configuration_consumes_original_spawn_attempt_without_replacement() {
    let f = Fixture::new();
    let launch = f.prepare();
    let config = f.configuration.join("provider-home/config.toml");
    private_write(&config, b"changed");
    assert!(OrdinaryRuntimeOwner::spawn_guarded(&launch).is_err());
    private_write(&config, recipe::configuration().as_bytes());
    assert!(launch.verify().is_err()); // observed drift is irreversible, even after restoration
    assert!(OrdinaryRuntimeOwner::spawn_guarded(&launch).is_err());
}
#[test]
fn namespace_credential_and_symlink_drift_are_not_silent_profile_changes() {
    for variant in 0..3 {
        let f = Fixture::new();
        let launch = f.prepare();
        let home = f.configuration.join("provider-home");
        match variant {
            0 => private_write(&home.join("auth.json"), b"disposable-auth-fixture"),
            1 => private_write(&home.join("extra.toml"), b"extra"),
            _ => {
                let config = home.join("config.toml");
                std::fs::remove_file(&config).unwrap();
                std::os::unix::fs::symlink(home.join("environments.toml"), config).unwrap();
            }
        }
        assert!(launch.verify().is_err(), "variant {variant}");
    }
}
#[test]
fn actual_local_guarded_process_retains_one_owner_and_has_no_legacy_write_escape() {
    let f = Fixture::new();
    let launch = f.prepare();
    let mut process = OrdinaryRuntimeOwner::spawn_guarded(&launch).unwrap();
    let identity = process.identity();
    process.verify_original(&identity).unwrap();
    assert!(OrdinaryRuntimeOwner::spawn_guarded(&launch).is_err());
    assert!(process.try_write_legacy(b"unadmitted").is_err());
    assert!(process
        .begin_metadata(&identity, crate::ProviderKind::Codex, &f.root)
        .is_err());
    let original = Arc::as_ptr(&launch.resources);
    assert_eq!(
        Arc::as_ptr(&process.guarded.as_ref().unwrap().resources),
        original
    );
    let mut output = Vec::new();
    let outcome = process
        .stop_with_stream(Duration::from_millis(100), &mut |chunk| {
            output.extend(chunk.bytes);
            Ok(())
        })
        .unwrap();
    assert!(outcome.stream.is_some_and(|stream| stream.complete));
    assert!(outcome.output.capture_complete);
    assert!(output.is_empty());
}
#[test]
fn responses_factory_binds_exact_secret_configuration_without_proxy_environment() {
    let f = Fixture::new();
    let base = format!(
        "http://127.0.0.1:{}/codeswitch/{}",
        f.listener.local_addr().unwrap().port(),
        "a".repeat(64)
    );
    let config = crate::ordinary_startup::responses_recipe::configuration(&base).unwrap();
    private_write(
        &f.configuration.join("provider-home/config.toml"),
        config.as_bytes(),
    );
    let launch = GuardedOrdinaryLaunch::prepare_codex_responses(
        Path::new("/usr/bin/true"),
        &f.root,
        &f.configuration,
        &f.listener,
        &base,
    )
    .unwrap();
    launch.verify().unwrap();
    for name in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "http_proxy",
        "https_proxy",
        "OPENAI_API_KEY",
    ] {
        assert!(!launch
            .specification()
            .environment
            .contains_key(OsStr::new(name)));
    }
    assert_eq!(launch.responses_base(), Some(base.as_str()));
    assert_ne!(
        ordinary_launch_digest(launch.specification()).unwrap(),
        launch.launch_digest()
    );
    let changed = base.replace(&"a".repeat(64), &"b".repeat(64));
    assert!(GuardedOrdinaryLaunch::prepare_codex_responses(
        Path::new("/usr/bin/true"),
        &f.root,
        &f.configuration,
        &f.listener,
        &changed
    )
    .is_err());
    private_write(
        &f.configuration.join("provider-home/config.toml"),
        recipe::configuration().as_bytes(),
    );
    assert!(launch.verify().is_err());
    private_write(
        &f.configuration.join("provider-home/config.toml"),
        config.as_bytes(),
    );
    assert!(launch.verify().is_err());
}
