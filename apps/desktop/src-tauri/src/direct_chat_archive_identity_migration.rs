//! Actual frozen-source identity pass; no freeze issuer or body publication.
use super::*;
use crate::native_activity::{archive_identities, NativeActivity};
use codeswitch_orchestrator::ordinary_history::OrdinaryHistoryMode;
use codeswitch_storage::ordinary_archive::ArchiveIdentityRunStep;

pub(super) struct IdentityMigrationDriver {
    original: archive_identities::Original,
}
impl IdentityMigrationDriver {
    pub(super) fn open(backend: &Backend, activity: &Arc<NativeActivity>) -> Result<Self> {
        let OrdinaryHistoryMode::Frozen {
            epoch,
            manifest_digest,
        } = backend
            .service
            .ordinary_history_mode(&backend.session)
            .map_err(|e| e.to_string())?
        else {
            return Err("An original frozen archive is required".into());
        };
        let mut original = archive_identities::Original::retain(
            activity,
            epoch,
            manifest_digest,
            &backend.service,
            &backend.session,
            &backend.blobs,
            &backend._application_lock,
        )?;
        original.open()?;
        Ok(Self { original })
    }
    pub(super) fn step(&mut self) -> Result<ArchiveIdentityRunStep> {
        self.original.step()
    }
}

#[cfg(test)]
#[path = "direct_chat_archive_identity_migration_tests.rs"]
mod tests;
