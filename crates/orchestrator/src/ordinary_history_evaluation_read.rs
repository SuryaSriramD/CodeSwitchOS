//! Exact historical evaluation content and independent operation observations.
//! A saved evaluation selector does not authorize capture, dispatch or settlement.
use super::*;
use codeswitch_storage::{ordinary_archive::RequestIdentity, DispatchGuard, ProjectionGuard};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::Write;

/// The native caller validates its actual immutable evaluation input inside the
/// read. Body failure remains separate from occupied identity and active status.
pub struct OrdinaryHistoryEvaluationSource {
    pub identity: RequestIdentity,
    pub original: Result<ArchiveRecordRead<OrdinaryHistoryOriginalView>>,
    pub view: OrdinaryHistoryView,
}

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
    let lifecycle = crate::project_lifecycle::active_project_fence(&service.store, project)?;
    Ok(Scope {
        core,
        catalog: catalog.revision,
        project: catalog.project_revision,
        generation: lifecycle.generation,
        lifecycle: lifecycle.projection_guard,
    })
}
fn read(
    service: &CoordinatorService,
    gate: &DispatchGuard,
    session: &CoreSession,
    blobs: &BlobStore,
    project: Uuid,
    request: Uuid,
) -> Result<ArchiveRecordRead<OrdinaryHistoryEvaluationSource>> {
    let identity = match identity::identity(
        project,
        request,
        service
            .store
            .inspect_request_claim(project, request)
            .map_err(persist)?,
    )? {
        ArchiveRecordRead::Present(value) => value,
        ArchiveRecordRead::RecoveryRequired { reason } => {
            return Ok(ArchiveRecordRead::RecoveryRequired { reason })
        }
    };
    let original = service.ordinary_history_original_view_with_dispatch(
        gate,
        session,
        blobs,
        project,
        identity.conversation_id,
        request,
    );
    let view = service.ordinary_history_view_with_dispatch(
        gate,
        session,
        blobs,
        &OrdinaryHistoryRequest {
            project_id: project,
            conversation_id: identity.conversation_id,
            original_request_id: Some(request),
            limit: 1,
            cursor: None,
        },
    )?;
    Ok(ArchiveRecordRead::Present(
        OrdinaryHistoryEvaluationSource {
            identity,
            original,
            view,
        },
    ))
}

// The projector consumes its observation. Keep a private comparison commitment,
// not a second copy of all bodies or a serialized capability. Each JSON value
// ends with a newline (escaped inside JSON strings), so fields cannot coalesce.
struct Fingerprint(Sha256);
impl Write for Fingerprint {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Fingerprint {
    fn value(&mut self, value: &impl Serialize) -> Result<()> {
        serde_json::to_writer(&mut *self, value).map_err(persist)?;
        self.0.update(b"\n");
        Ok(())
    }
    fn body(&mut self, value: &[u8]) -> Result<()> {
        self.value(&(value.len(), format!("{:x}", Sha256::digest(value))))
    }
    fn record<T>(
        &mut self,
        value: &ArchiveRecordRead<T>,
        present: impl FnOnce(&mut Self, &T) -> Result<()>,
    ) -> Result<()> {
        match value {
            ArchiveRecordRead::Present(value) => {
                self.value(&"present")?;
                present(self, value)
            }
            ArchiveRecordRead::RecoveryRequired { reason } => {
                self.value(&("recovery", format!("{reason:?}")))
            }
        }
    }
    fn result<T>(
        &mut self,
        value: &Result<T>,
        ok: impl FnOnce(&mut Self, &T) -> Result<()>,
    ) -> Result<()> {
        match value {
            Ok(value) => {
                self.value(&"ok")?;
                ok(self, value)
            }
            Err(error) => self.value(&("error", error.to_string())),
        }
    }
    fn header(&mut self, value: &ArchiveConversationView) -> Result<()> {
        self.value(&(
            &value.record,
            value.revision,
            value.epoch,
            value.lifecycle_revision,
        ))?;
        self.body(&value.body)
    }
    fn exact(&mut self, value: &ExactRequestRead) -> Result<()> {
        match value {
            ExactRequestRead::Present {
                request,
                turn,
                body,
            } => {
                self.value(&("present", request, turn))?;
                self.body(body)
            }
            ExactRequestRead::Redacted { request, tombstone } => {
                self.value(&("redacted", request, tombstone))
            }
            ExactRequestRead::RecoveryRequired { reason } => {
                self.value(&("recovery", format!("{reason:?}")))
            }
        }
    }
    fn optional(&mut self, value: &Option<Result<ExactRequestRead>>) -> Result<()> {
        self.value(&value.is_some())?;
        if let Some(value) = value {
            self.result(value, Self::exact)?;
        }
        Ok(())
    }
    fn turn(
        &mut self,
        value: &codeswitch_storage::ordinary_archive::ArchiveTurnView,
    ) -> Result<()> {
        self.value(&(&value.record, value.revision))?;
        self.body(&value.body)
    }
}
fn fingerprint(source: &OrdinaryHistoryEvaluationSource) -> Result<[u8; 32]> {
    let mut digest = Fingerprint(Sha256::new());
    digest.value(&("ordinary-evaluation-read-v1", &source.identity))?;
    digest.result(&source.original, |d, original| {
        d.record(original, |d, original| {
            d.header(&original.conversation)?;
            d.exact(&original.original)
        })
    })?;
    let view = &source.view;
    digest.value(&(view.project_id, view.conversation_id))?;
    digest.record(&view.active, |d, active| {
        d.value(&(
            &active.record,
            active.revision,
            active.epoch,
            active.lifecycle_revision,
        ))
    })?;
    digest.optional(&view.active_request)?;
    digest.optional(&view.requested)?;
    digest.result(&view.content, |d, content| {
        d.record(content, |d, content| {
            d.header(&content.conversation)?;
            let latest = &content.latest;
            d.value(&(
                latest.epoch,
                latest.lifecycle_revision,
                latest.conversation_revision,
                latest.turn.is_some(),
            ))?;
            if let Some(turn) = &latest.turn {
                d.turn(turn)?;
            }
            let history = &content.history;
            d.value(&(
                history.through_ordinal,
                &history.next_cursor,
                history.turns.len(),
            ))?;
            for turn in &history.turns {
                d.turn(turn)?;
            }
            Ok(())
        })
    })?;
    Ok(digest.0.finalize().into())
}

impl CoordinatorService {
    /// Fixed one-turn historical evaluation observation. The native projector
    /// must be pure and expose nothing until return. All SQL/body reads,
    /// including repeated reads, share the existing 32 MiB / five-second fence.
    pub fn ordinary_history_evaluation_read<T>(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        project: Uuid,
        request: Uuid,
        project_status: impl FnOnce(OrdinaryHistoryEvaluationSource) -> Result<T>,
    ) -> Result<ArchiveRecordRead<T>> {
        if project.is_nil() || request.is_nil() {
            return Err(invalid("Choose the exact original evaluation request."));
        }
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let budget = self.store.evidence_read_budget(&gate).map_err(persist)?;
        let result = (|| {
            let original_scope = scope(self, session, project)?;
            let Some(activation) = self
                .store
                .read_archive_activation_with_dispatch(&gate)
                .map_err(persist)?
            else {
                return Ok(unavailable());
            };
            let source = read(self, &gate, session, blobs, project, request)?;
            let output = match source {
                ArchiveRecordRead::Present(source) => {
                    budget.check().map_err(persist)?;
                    let expected = fingerprint(&source)?;
                    let projected = project_status(source)?;
                    budget.check().map_err(persist)?;
                    match read(self, &gate, session, blobs, project, request)? {
                        ArchiveRecordRead::Present(current)
                            if fingerprint(&current)? == expected =>
                        {
                            ArchiveRecordRead::Present(projected)
                        }
                        _ => unavailable(),
                    }
                }
                ArchiveRecordRead::RecoveryRequired { reason } => {
                    ArchiveRecordRead::RecoveryRequired { reason }
                }
            };
            if scope(self, session, project)? != original_scope {
                return Err(Error::Permission(
                    "Evaluation history access changed during this read.".into(),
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
            Ok(output)
        })();
        budget.check().map_err(persist)?;
        result
    }
}

#[cfg(test)]
#[path = "ordinary_history_evaluation_read_tests.rs"]
mod tests;
