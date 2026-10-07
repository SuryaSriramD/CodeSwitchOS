//! Sealed, zero-process observations of the two files in a proposed native launch.
//! Measurement proves file bytes and identity only: it never proves that a loader
//! executed them, authenticates an account, or qualifies a runtime capability.
use crate::connection::inspection::{InspectionError, MeasuredExecutable};
use serde::Serialize;
use std::path::Path;

/// Sealed zero-process measurement of a single provider executable. It proves
/// these file bytes/identity, never the reported version, auth mode or loading.
#[derive(Debug)]
pub struct RuntimeFileMeasurement {
    runtime: MeasuredExecutable,
}
impl RuntimeFileMeasurement {
    pub fn runtime(&self) -> &MeasuredExecutable {
        &self.runtime
    }
}
pub fn measure_runtime_file(runtime: &Path) -> Result<RuntimeFileMeasurement, InspectionError> {
    #[cfg(unix)]
    {
        let runtime = crate::connection::inspection::measure_executable(runtime)?;
        verify_file_identity(&runtime)?;
        Ok(RuntimeFileMeasurement { runtime })
    }
    #[cfg(not(unix))]
    {
        let _ = runtime;
        Err(InspectionError::UnsupportedPlatform)
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchFileMeasurement {
    runtime: MeasuredExecutable,
    helper: MeasuredExecutable,
    observed_at_ms: u64,
}
impl LaunchFileMeasurement {
    pub fn runtime(&self) -> &MeasuredExecutable {
        &self.runtime
    }
    pub fn helper(&self) -> &MeasuredExecutable {
        &self.helper
    }
    pub fn observed_at_ms(&self) -> u64 {
        self.observed_at_ms
    }
}

/// Reads explicit canonical files, never PATH, provider configuration, auth
/// stores, the process environment, or a provider subprocess. Call outside the
/// dispatch gate: hashing each bounded executable can take up to 15 seconds.
pub fn measure_launch_files(
    runtime: &Path,
    helper: &Path,
) -> Result<LaunchFileMeasurement, InspectionError> {
    measure_launch_files_with_checkpoint(runtime, helper, || Ok(()))
}

/// The synchronous checkpoint runs before each file measurement, before each
/// final identity read and before sealing the complete result. It must not
/// reenter this operation or perform native effects. A rejected checkpoint
/// returns no partial measurement. Per-file byte/time limits are unchanged;
/// an active filesystem syscall cannot be interrupted by this callback.
pub fn measure_launch_files_with_checkpoint(
    runtime: &Path,
    helper: &Path,
    mut checkpoint: impl FnMut() -> Result<(), InspectionError>,
) -> Result<LaunchFileMeasurement, InspectionError> {
    #[cfg(unix)]
    {
        checkpoint()?;
        let runtime = crate::connection::inspection::measure_executable(runtime)?;
        checkpoint()?;
        let helper = crate::connection::inspection::measure_executable(helper)?;
        checkpoint()?;
        verify_file_identity(&runtime)?;
        checkpoint()?;
        verify_file_identity(&helper)?;
        checkpoint()?;
        Ok(LaunchFileMeasurement {
            runtime,
            helper,
            observed_at_ms: now(),
        })
    }
    #[cfg(not(unix))]
    {
        let _ = (runtime, helper, checkpoint);
        Err(InspectionError::UnsupportedPlatform)
    }
}

/// Cheap current identity check, not a new byte measurement or execution proof.
/// A changed path/inode/length/mode/mtime/ctime invalidates the measured binding.
pub fn verify_file_identity(expected: &MeasuredExecutable) -> Result<(), InspectionError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let canonical = expected
            .path
            .canonicalize()
            .map_err(|_| InspectionError::ExecutableChanged)?;
        let metadata = std::fs::symlink_metadata(&expected.path)
            .map_err(|_| InspectionError::ExecutableChanged)?;
        if canonical != expected.path
            || !metadata.is_file()
            || metadata.dev().to_string() != expected.device
            || metadata.ino().to_string() != expected.inode
            || metadata.len() != expected.size_bytes
            || metadata.mode() != expected.file_mode
            || format!("{}:{:09}", metadata.mtime(), metadata.mtime_nsec())
                != expected.modified_at_ns
            || format!("{}:{:09}", metadata.ctime(), metadata.ctime_nsec())
                != expected.changed_at_ns
        {
            return Err(InspectionError::ExecutableChanged);
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = expected;
        Err(InspectionError::UnsupportedPlatform)
    }
}
fn now() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};
    fn executable(root: &Path, name: &str) -> std::path::PathBuf {
        let path = root.join(name);
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\nprintf executed > \"{}\"\nexit 99\n",
                root.join("execution-marker").display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }
    #[test]
    fn measures_two_exact_files_without_executing_and_detects_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let runtime = executable(&root, "runtime");
        let helper = executable(&root, "helper");
        let measured = measure_launch_files(&runtime, &helper).unwrap();
        assert!(!root.join("execution-marker").exists());
        assert_eq!(measured.runtime().path, runtime);
        assert_eq!(measured.helper().path, helper);
        assert_eq!(measured.runtime().sha256.len(), 64);
        verify_file_identity(measured.runtime()).unwrap();
        std::fs::write(&runtime, b"changed").unwrap();
        assert!(verify_file_identity(measured.runtime()).is_err());
    }
    #[test]
    fn single_file_policy_measurement_never_runs_the_executable_and_detects_replacement() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let path = executable(&root, "provider");
        let measured = measure_runtime_file(&path).unwrap();
        assert_eq!(measured.runtime().path, path);
        assert_eq!(measured.runtime().sha256.len(), 64);
        assert!(!root.join("execution-marker").exists());
        std::fs::write(&path, b"replaced").unwrap();
        assert!(verify_file_identity(measured.runtime()).is_err());
    }
    #[test]
    fn rejects_aliases_nonexecutable_and_missing_paths() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let runtime = executable(&root, "runtime");
        let helper = executable(&root, "helper");
        let alias = root.join("alias");
        symlink(&runtime, &alias).unwrap();
        assert!(measure_launch_files(&alias, &helper).is_err());
        std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(measure_launch_files(&runtime, &helper).is_err());
        assert!(measure_launch_files(&root.join("missing"), &helper).is_err());
    }

    #[test]
    fn checkpoint_rejection_never_exposes_a_partial_measurement_or_starts_next_phase() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let runtime = executable(&root, "runtime");
        let helper = executable(&root, "helper");
        for stop_at in 0..5 {
            let mut checks = 0;
            let result = measure_launch_files_with_checkpoint(&runtime, &helper, || {
                let at = checks;
                checks += 1;
                if at == stop_at {
                    Err(InspectionError::MeasurementTimedOut)
                } else {
                    Ok(())
                }
            });
            assert!(matches!(result, Err(InspectionError::MeasurementTimedOut)));
            assert_eq!(checks, stop_at + 1);
        }
        let mut checks = 0;
        let measured = measure_launch_files_with_checkpoint(&runtime, &helper, || {
            checks += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(checks, 5);
        assert_eq!(measured.runtime().path, runtime);
        assert_eq!(measured.helper().path, helper);
        assert!(!root.join("execution-marker").exists());
        // An unavailable helper is never inspected once the between-file
        // checkpoint rejects: its distinct error cannot replace cancellation.
        let mut checks = 0;
        let result = measure_launch_files_with_checkpoint(&runtime, &root.join("absent"), || {
            checks += 1;
            if checks == 2 {
                Err(InspectionError::MeasurementTimedOut)
            } else {
                Ok(())
            }
        });
        assert!(matches!(result, Err(InspectionError::MeasurementTimedOut)));
    }
}
