//! An explicit metadata-only read, independent of the database and native owners.
use codeswitch_storage::experiment_key::{
    experiment_signing_preflight, ExperimentSigningPreflight,
};

#[tauri::command]
pub(crate) async fn inspect_experiment_signing() -> Result<ExperimentSigningPreflight, String> {
    inspect_with(experiment_signing_preflight).await
}

async fn inspect_with(
    read: impl FnOnce() -> ExperimentSigningPreflight + Send + 'static,
) -> Result<ExperimentSigningPreflight, String> {
    tauri::async_runtime::spawn_blocking(read)
        .await
        .map_err(|_| "Signing inspection could not complete".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use codeswitch_storage::experiment_key::ExperimentSigningPreflightState;
    use std::{
        collections::BTreeSet,
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
    };

    #[test]
    fn inspection_runs_once_in_background_without_database_or_native_query() {
        let caller = std::thread::current().id();
        let calls = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&calls);
        let result = tauri::async_runtime::block_on(inspect_with(move || {
            assert_ne!(caller, std::thread::current().id());
            observed.fetch_add(1, Ordering::SeqCst);
            ExperimentSigningPreflight {
                state: ExperimentSigningPreflightState::MetadataCompatibleUnverified,
                reasons: BTreeSet::new(),
                read_only: true,
                keychain_acceptance_observed: false,
                execution_available: false,
            }
        }))
        .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(result.read_only);
        assert!(!result.keychain_acceptance_observed);
        assert!(!result.execution_available);
    }

    #[test]
    fn interrupted_background_read_returns_only_a_fixed_error() {
        let result = tauri::async_runtime::block_on(inspect_with(|| {
            panic!("synthetic private native detail")
        }));
        assert_eq!(result.unwrap_err(), "Signing inspection could not complete");
    }
}
