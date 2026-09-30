//! Native launch configuration and isolated verification stores.
//! Cold recovery is selected before any webview, Keychain or Store initializer.
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use tauri::Manager;
use zeroize::Zeroizing;

fn profile_from(arguments: impl Iterator<Item = String>) -> Result<Option<String>, String> {
    let matches: Vec<_> = arguments
        .filter_map(|arg| {
            arg.strip_prefix("--verification-profile=")
                .map(str::to_owned)
        })
        .collect();
    if matches.is_empty() {
        return Ok(None);
    }
    if !cfg!(debug_assertions) {
        return Err("Verification profiles are only supported by debug builds.".into());
    }
    if matches.len() != 1
        || matches[0].is_empty()
        || matches[0].len() > 64
        || !matches[0]
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(
            "Use one verification profile with up to 64 lowercase letters, digits or hyphens."
                .into(),
        );
    }
    Ok(Some(matches[0].clone()))
}
/// Set the initial local page before Tauri creates its webview. A post-load
/// eval/navigation would race the renderer's automatic workspace startup.
pub(crate) fn configure_launch(
    config: &mut tauri::Config,
    arguments: impl Iterator<Item = String>,
) -> Result<bool, String> {
    let arguments = arguments.collect::<Vec<_>>();
    profile_from(arguments.iter().cloned())?;
    let requested = arguments
        .iter()
        .filter(|arg| arg.as_str() == "--recovery")
        .count();
    if requested > 1 || arguments.iter().any(|arg| arg.starts_with("--recovery=")) {
        return Err("Use --recovery once, without a value.".into());
    }
    if requested == 0 {
        return Ok(false);
    }
    let main = config
        .app
        .windows
        .iter_mut()
        .find(|window| window.label == "main")
        .ok_or("The recovery window configuration is unavailable.")?;
    main.url = tauri::WebviewUrl::App(PathBuf::from("index.html?startup=recovery"));
    Ok(true)
}

/// The native maintenance gate also rejects any accidental renderer initializer.
/// No storage/account callbacks run until the user explicitly leaves recovery.
pub(crate) fn startup_for_launch<T: Send + 'static>(
    recovery: bool,
    backup: &crate::offline_backup::OfflineBackupBroker,
) -> Result<std::sync::Arc<crate::startup::Startup<T>>, String> {
    let startup = std::sync::Arc::new(crate::startup::Startup::new());
    if recovery {
        backup.enter_maintenance(&startup)?;
    }
    Ok(startup)
}

pub(crate) fn name() -> Result<Option<String>, String> {
    profile_from(std::env::args())
}
pub(crate) fn ownership_directory(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let base = app.path().app_data_dir().map_err(|e| e.to_string())?;
    Ok(match name()? {
        Some(profile) => base.join("verification-profiles").join(profile),
        None => base,
    })
}
pub(crate) fn resolve_directory(base: &std::path::Path, key: &[u8; 32]) -> Result<PathBuf, String> {
    if name()?.is_some() {
        return Ok(base.to_owned());
    }
    codeswitch_storage::active_store_path(base, key)
        .map_err(|e| format!("Restored application data could not be authenticated: {e}"))
}
pub(crate) fn directory(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let base = ownership_directory(app)?;
    if name()?.is_some() {
        return Ok(base);
    }
    match std::fs::symlink_metadata(base.join("active-store.enc")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(base),
        Err(e) => Err(format!(
            "Application store selection could not be inspected: {e}"
        )),
        Ok(_) => resolve_directory(&base, &*key(app, false)?),
    }
}
pub(crate) fn key(app: &tauri::AppHandle, may_create: bool) -> Result<Zeroizing<[u8; 32]>, String> {
    let base = app.path().app_data_dir().map_err(|e| e.to_string())?;
    // A missing verification store must never permit replacing the production key.
    let may_create = may_create && super::may_create_application_key(&base)?;
    let master = Zeroizing::new(
        codeswitch_storage::app_key("dev.codeswitchos.desktop", "database-v1", may_create)
            .map_err(|e| e.to_string())?,
    );
    match name()? {
        None => Ok(master),
        Some(profile) => {
            let mut hash = Sha256::new();
            hash.update(b"CodeSwitchOS isolated verification store v1\0");
            hash.update(master.as_slice());
            hash.update(profile.as_bytes());
            Ok(Zeroizing::new(hash.finalize().into()))
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_path_traversal_and_multiple_profiles() {
        for args in [
            vec!["--verification-profile=../prod"],
            vec!["--verification-profile=x/y"],
            vec!["--verification-profile=x", "--verification-profile=y"],
        ] {
            assert!(profile_from(args.into_iter().map(str::to_owned)).is_err());
        }
    }
    #[test]
    fn no_argument_uses_normal_store() {
        assert_eq!(
            profile_from(vec!["CodeSwitchOS".to_owned()].into_iter()).unwrap(),
            None
        );
    }
    #[test]
    fn cold_recovery_sets_initial_url_and_excludes_all_normal_initializers() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };
        let mut config: tauri::Config =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let recovery = configure_launch(
            &mut config,
            ["CodeSwitchOS", "--recovery"]
                .into_iter()
                .map(str::to_owned),
        )
        .unwrap();
        assert!(recovery);
        assert_eq!(
            config.app.windows[0].url,
            tauri::WebviewUrl::App(PathBuf::from("index.html?startup=recovery"))
        );
        let backup = crate::offline_backup::OfflineBackupBroker::default();
        let startup = startup_for_launch::<()>(recovery, &backup).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let callback = Arc::clone(&calls);
        assert!(startup
            .start(move || {
                callback.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            startup.status().unwrap().phase,
            crate::startup::StartupPhase::Maintenance
        );
        assert!(startup.status().unwrap().maintenance_id.is_some());
    }
    #[test]
    fn ordinary_launch_stays_automatic_and_recovery_preserves_profile_validation() {
        let mut config: tauri::Config =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let original = config.app.windows[0].url.clone();
        assert!(
            !configure_launch(&mut config, ["CodeSwitchOS"].into_iter().map(str::to_owned))
                .unwrap()
        );
        assert_eq!(config.app.windows[0].url, original);
        assert_eq!(
            startup_for_launch::<()>(
                false,
                &crate::offline_backup::OfflineBackupBroker::default()
            )
            .unwrap()
            .status()
            .unwrap()
            .phase,
            crate::startup::StartupPhase::Choice
        );
        for args in [
            vec!["--recovery", "--recovery"],
            vec!["--recovery=yes"],
            vec!["--recovery", "--verification-profile=../normal"],
        ] {
            assert!(configure_launch(&mut config, args.into_iter().map(str::to_owned)).is_err());
            assert_eq!(config.app.windows[0].url, original);
        }
        #[cfg(debug_assertions)]
        {
            assert!(configure_launch(
                &mut config,
                ["--recovery", "--verification-profile=isolated-recovery"]
                    .into_iter()
                    .map(str::to_owned)
            )
            .unwrap());
            assert_eq!(
                profile_from(
                    ["--recovery", "--verification-profile=isolated-recovery"]
                        .into_iter()
                        .map(str::to_owned)
                )
                .unwrap(),
                Some("isolated-recovery".into())
            );
        }
    }
}
