//! Synchronous metadata-only upgrade on the original unpublished native worker.
//! The actual native exclusion is a restriction on a closed historical source
//! proof. It does not replace that proof or issue any runtime/account grant.
use super::*;
use crate::execution::CoreSession;
use codeswitch_storage::{
    BackupDestination, BackupError, BackupOptions, BackupResult, BlobStore, ProjectionGuard,
    UpgradeBackupLocks,
};
impl CoordinatorService {
    #[allow(clippy::too_many_arguments)]
    pub fn upgrade_provider_metadata(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        locks: UpgradeBackupLocks<'_>,
        original: Uuid,
        destination: &BackupDestination,
        options: BackupOptions,
        native_exclusion: impl Fn() -> BackupResult<()>,
        activation_boundary: impl FnOnce() -> BackupResult<()>,
    ) -> Result<ConnectionRegistry> {
        if original.is_nil() {
            return Err(Error::InvalidInput(
                "Original backup identity is required".into(),
            ));
        }
        let stop = options.stop.clone();
        let deadline = std::time::Instant::now()
            .checked_add(options.timeout)
            .ok_or_else(|| Error::InvalidInput("Backup deadline overflow".into()))?;
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        let core = crate::working_copy::check_session(self, session)?;
        native_exclusion().map_err(persistence)?;
        let proof = self
            .store
            .prepare_provider_metadata_backup_cut_with_dispatch(
                &gate,
                blobs,
                (session.instance(), session.generation()),
            )
            .map_err(persistence)?;
        if proof.core_revision() != core {
            return Err(Error::Permission("Metadata source Core changed".into()));
        }
        let check = || -> BackupResult<()> {
            if stop.is_cancelled() || std::time::Instant::now() >= deadline {
                return Err(BackupError::Interrupted);
            }
            native_exclusion()?;
            proof.revalidate_with_dispatch(&self.store, &gate)?;
            Ok(())
        };
        check().map_err(persistence)?;
        let selection = codeswitch_storage::NativeNamespaceSelection::ProviderConnections;
        let mut current = self
            .store
            .prepare_native_namespace_current_with_dispatch(&gate, selection.clone())
            .map_err(persistence)?;
        if let Some(owner) = current.as_mut() {
            while !owner.progress().complete {
                check().map_err(persistence)?;
                self.store
                    .advance_native_namespace_current_with_dispatch(&gate, owner)
                    .map_err(persistence)?;
            }
        }
        let mut absent = if current.is_none() {
            Some(
                self.store
                    .begin_native_namespace_census_with_dispatch(&gate, selection, original)
                    .map_err(persistence)?,
            )
        } else {
            None
        };
        if let Some(owner) = absent.as_mut() {
            while !owner.progress().map_err(persistence)?.complete {
                check().map_err(persistence)?;
                self.store
                    .advance_native_namespace_census_with_dispatch(&gate, owner)
                    .map_err(persistence)?;
            }
            if owner.progress().map_err(persistence)?.namespace_writes != 0 {
                return Err(Error::Permission("Provider namespace is occupied".into()));
            }
        }
        check().map_err(persistence)?;
        let guards = [ProjectionGuard {
            key: crate::execution::KEY.into(),
            expected_revision: core,
        }];
        let mut source = self
            .store
            .prepare_upgrade_backup(&gate, locks, original, destination, options, check)
            .map_err(persistence)?;
        let verified = source.create_verified().map_err(persistence)?;
        activation_boundary().map_err(persistence)?;
        if let Some(owner) = absent.as_mut() {
            self.store
                .initialize_empty_provider_connections_with_backup_with_dispatch(
                    &gate, owner, &verified, &guards,
                )
                .map_err(persistence)?;
        } else {
            self.store
                .activate_provider_connections_with_backup_with_dispatch(&gate, &verified, &guards)
                .map_err(persistence)?;
        }
        // The source/backup owner remains retained until the guarded publication
        // returns. Only the original historical result is returned from this call.
        let projection = self
            .store
            .read_provider_metadata_upgrade_original_with_dispatch(&gate, original)
            .map_err(persistence)?
            .ok_or_else(|| {
                Error::Persistence("Original provider upgrade receipt missing".into())
            })?;
        decode_registry(projection)
    }
    pub fn read_original_provider_metadata_upgrade(
        &self,
        session: &CoreSession,
        original: Uuid,
    ) -> Result<Option<ConnectionRegistry>> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        crate::working_copy::check_session(self, session)?;
        self.store
            .read_provider_metadata_upgrade_original_with_dispatch(&gate, original)
            .map_err(persistence)?
            .map(decode_registry)
            .transpose()
    }
}
#[cfg(test)]
#[path = "connections_metadata_upgrade_tests.rs"]
mod tests;
