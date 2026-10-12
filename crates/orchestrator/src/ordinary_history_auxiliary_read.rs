//! Closed auxiliary content reads under the actual access and byte/time fence.
//! A projected historical receipt cannot admit a helper or restore an owner.
use super::*;
use crate::project_lifecycle::active_project_fence;
use codeswitch_storage::ProjectionGuard;

#[derive(PartialEq, Eq)]
struct Scope {
    core: u64,
    catalog: u64,
    project: u64,
    generation: u64,
    lifecycle: ProjectionGuard,
}
fn scope(service: &CoordinatorService, session: &CoreSession, project: Uuid) -> Result<Scope> {
    let core = working_copy::check_session(service, session)?;
    let catalog = service.project_catalog(session)?;
    if project.is_nil() || !catalog.projects.iter().any(|p| p.id == project.to_string()) {
        return Err(Error::Permission(
            "This project is no longer available.".into(),
        ));
    }
    let lifecycle = active_project_fence(&service.store, project)?;
    Ok(Scope {
        core,
        catalog: catalog.revision,
        project: catalog.project_revision,
        generation: lifecycle.generation,
        lifecycle: lifecycle.projection_guard,
    })
}
fn same(a: &ArchiveDomainView, b: &ArchiveDomainView) -> bool {
    a.record == b.record
        && a.body == b.body
        && a.revision == b.revision
        && a.epoch == b.epoch
        && a.lifecycle_revision == b.lifecycle_revision
}
impl CoordinatorService {
    /// Exact closed-domain selection only. The native projection must be pure:
    /// no effects, Store recursion or publishing partial values. Its output is
    /// withheld until the same original body, activation and access are reread.
    /// This does not require a turn body: a cold helper duplicate can recover
    /// its own exact proposal independently of missing original turn content.
    #[allow(clippy::too_many_arguments)]
    pub fn ordinary_history_auxiliary_read<T>(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        project: Uuid,
        kind: ArchiveDomainKind,
        id: Uuid,
        project_receipt: impl FnOnce(&ArchiveDomainView) -> Result<T>,
    ) -> Result<ArchiveRecordRead<T>> {
        if project.is_nil() || id.is_nil() {
            return Err(invalid("Choose an exact original auxiliary record."));
        }
        let gate = self.store.dispatch_guard().map_err(persist)?;
        // Install before all scope/activation metadata. Storage charges text
        // before copying and ciphertext before opening, including every repeat.
        let budget = self.store.evidence_read_budget(&gate).map_err(persist)?;
        let result = (|| {
            let original_scope = scope(self, session, project)?;
            let Some(activation) = self
                .store
                .read_archive_activation_with_dispatch(&gate)
                .map_err(persist)?
            else {
                return Ok(ArchiveRecordRead::RecoveryRequired {
                    reason:
                        codeswitch_storage::ordinary_archive::RecoveryReason::ArchiveUnavailable,
                });
            };
            let read = || {
                self.store
                    .read_archive_domain(&gate, blobs, kind, project, id)
                    .map_err(persist)
            };
            let original = match read()? {
                ArchiveRecordRead::Present(value) => value,
                ArchiveRecordRead::RecoveryRequired { reason } => {
                    return Ok(ArchiveRecordRead::RecoveryRequired { reason })
                }
            };
            if original.record.project_id != project
                || original.record.kind != kind
                || original.record.id != id
                || original.revision == 0
                || original.epoch != activation.epoch()
                || original.lifecycle_revision != original_scope.lifecycle.expected_revision
            {
                return Ok(unavailable());
            }
            budget.check().map_err(persist)?;
            let output = project_receipt(&original)?;
            budget.check().map_err(persist)?;
            match read()? {
                ArchiveRecordRead::Present(current) if same(&original, &current) => {}
                _ => return Ok(unavailable()),
            }
            if scope(self, session, project)? != original_scope {
                return Err(Error::Permission(
                    "Auxiliary history access changed during this read.".into(),
                ));
            }
            if !self
                .store
                .read_archive_activation_with_dispatch(&gate)
                .map_err(persist)?
                .is_some_and(|current| {
                    current.epoch() == activation.epoch()
                        && current.activation_id() == activation.activation_id()
                })
            {
                return Ok(unavailable());
            }
            Ok(ArchiveRecordRead::Present(output))
        })();
        // A budget failure never becomes a successful partial/unavailable read.
        budget.check().map_err(persist)?;
        result
    }
}

#[cfg(test)]
#[path = "ordinary_history_auxiliary_read_tests.rs"]
mod tests;
