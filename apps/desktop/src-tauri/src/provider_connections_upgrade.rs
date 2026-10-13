//! The actual first unpublished startup may upgrade a closed metadata-only
//! profile after a retained authenticated backup. Broader history stays readable
//! but unavailable for provider input; no restored owner or runtime is created.
use super::*;
use crate::startup_resources::UnpublishedStartupBorrow;
use codeswitch_storage::{BackupDestination, BackupError, BackupOptions, UpgradeBackupLocks};
use std::{
    fs::{DirBuilder, File},
    os::unix::fs::DirBuilderExt,
    path::Path,
};
impl StartupControl {
    pub(crate) fn initialize_existing_provider_metadata(
        &self,
        resources: &UnpublishedStartupBorrow<'_>,
        backup_parent: &Path,
    ) {
        let original = Uuid::new_v4();
        {
            let Ok(mut state) = self.provider_connections.lock() else {
                return;
            };
            if state.phase != Phase::Unavailable
                || state.original.is_some()
                || self.stop_token().is_cancelled()
            {
                return;
            }
            state.phase = Phase::Inspecting;
            state.original = Some(original);
        }
        let result = self.upgrade_existing_provider_metadata(resources, backup_parent, original);
        if let Ok(mut state) = self.provider_connections.lock() {
            match result {
                Ok(()) if !self.stop_token().is_cancelled() => {
                    state.phase = Phase::Ready;
                    state.detail = None;
                }
                _ => {
                    state.phase = Phase::Unavailable;
                    state.detail=Some("Provider metadata upgrade did not complete. Preserved history remains read-only and any original recovery package or interrupted backup has been retained. No provider input is authorized.".into());
                }
            }
        }
    }
    fn upgrade_existing_provider_metadata(
        &self,
        resources: &UnpublishedStartupBorrow<'_>,
        parent: &Path,
        original: Uuid,
    ) -> Result<(), ()> {
        let deadline = Instant::now() + Duration::from_secs(120);
        self.provider_step(deadline)?;
        let exclusion = self
            .worker
            .as_ref()
            .ok_or(())?
            .capture_metadata(self, resources)
            .map_err(|_| ())?;
        let result = (|| {
            let destination = destination(parent, original).map_err(|_| ())?;
            self.recovery_package(destination.path()).map_err(|_| ())?;
            self.metadata_backup_stage(false)?;
            let result = resources.service().upgrade_provider_metadata(
                resources.session(),
                resources.blobs(),
                UpgradeBackupLocks {
                    base: &resources.ownership().base,
                    selected: resources.ownership().selected.as_ref(),
                },
                original,
                &destination,
                BackupOptions {
                    stop: self.stop_token(),
                    timeout: deadline.saturating_duration_since(Instant::now()),
                    ..Default::default()
                },
                || {
                    self.provider_step(deadline)
                        .map_err(|_| BackupError::Interrupted)?;
                    exclusion.revalidate().map_err(|_| BackupError::Drift)
                },
                || {
                    #[cfg(test)]
                    if STOP_AFTER_BACKUP.replace(false) {
                        self.cancel().map_err(|_| BackupError::Interrupted)?;
                    }
                    self.metadata_backup_stage(true)
                        .map_err(|_| BackupError::Interrupted)
                },
            );
            #[cfg(test)]
            let result = if LOSE_UPGRADE_REPLY.replace(false) && result.is_ok() {
                Err(codeswitch_orchestrator::Error::Persistence(
                    "lost original metadata upgrade reply".into(),
                ))
            } else {
                result
            };
            let recorded = match result {
                Ok(value) => value,
                Err(_) => resources
                    .service()
                    .read_original_provider_metadata_upgrade(resources.session(), original)
                    .map_err(|_| ())?
                    .ok_or(())?,
            };
            warm(self, resources.service(), resources.session(), deadline)?;
            if resources
                .service()
                .inspect_current_provider_connections(resources.session())
                .map_err(|_| ())?
                != recorded
            {
                return Err(());
            }
            self.provider_step(deadline)
        })();
        // The synchronous source/backup borrow has ended before releasing the
        // capture. No detached backup or unjoined child is introduced here.
        let finished = exclusion.finish().map_err(|_| ());
        if let Ok(mut progress) = self.progress.lock() {
            progress.stage = super::super::StartupStage::Recovering;
            progress.can_cancel = false;
        }
        finished?;
        result
    }
    fn metadata_backup_stage(&self, activating: bool) -> Result<(), ()> {
        let mut progress = self.progress.lock().map_err(|_| ())?;
        if self.stop_token().is_cancelled() {
            return Err(());
        }
        // Stop and the final format transition are ordered by this exact native
        // progress mutex. Before the final boundary, cancellation stays live.
        progress.stage = if activating {
            super::super::StartupStage::VerifyingBackup
        } else {
            super::super::StartupStage::BackingUp
        };
        progress.can_cancel = !activating;
        Ok(())
    }
}
fn destination(
    parent: &Path,
    original: Uuid,
) -> codeswitch_storage::BackupResult<BackupDestination> {
    match DirBuilder::new().mode(0o700).create(parent) {
        Ok(()) => {
            File::open(parent)?.sync_all()?;
            File::open(parent.parent().ok_or(BackupError::InvalidPackage)?)?.sync_all()?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    // The existing storage constructor authenticates no-follow private parent
    // identity. Existing paths are never chmodded, replaced or recursively made.
    BackupDestination::open_existing_parent(parent.join(format!("provider-current-{original}")))
}
#[cfg(test)]
#[path = "provider_connections_upgrade_tests.rs"]
mod tests;

#[cfg(test)]
thread_local! {
    static STOP_AFTER_BACKUP:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
    static LOSE_UPGRADE_REPLY:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
}
