//! Read-only discovery and exact reads of retained native process evidence.
//! Historical receipts describe observations; they never restore process control.
use crate::{
    execution::CoreSession,
    native_process_evidence::{
        access, authenticated_query_batch, NativeProcessBatch, NativeProcessKind,
        NativeProcessReceipt,
    },
    service::CoordinatorService,
    Error, Result,
};
use codeswitch_storage::{NativeProcessEventRole, NativeProcessEventSearchScope};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum NativeProcessEvidenceRole {
    Intent,
    Observation,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeProcessEvidenceSearchRequest {
    pub recorded_dates: Option<codeswitch_storage::EvidenceSearchDates>,
    pub project_id: Uuid,
    pub query: String,
    pub process_run_id: Option<Uuid>,
    pub role: Option<NativeProcessEvidenceRole>,
    pub limit: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeProcessEvidenceRef {
    pub project_id: Uuid,
    pub process_run_id: Uuid,
    pub command_id: Uuid,
    pub project_sequence: u64,
    pub revision: u64,
    pub event_id: Option<Uuid>,
    pub request_digest: String,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeProcessEvidenceSearchHit {
    pub reference: NativeProcessEvidenceRef,
    pub role: NativeProcessEvidenceRole,
    pub recorded_at: String,
    pub preview: String,
    pub preview_truncated: bool,
    pub retained_redacted: bool,
    pub output_omitted: bool,
    pub descendant_unverified: bool,
    pub execution_available: bool,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeProcessEvidenceSearchResult {
    pub project_id: Uuid,
    pub lifecycle_generation: u64,
    pub matches: Vec<NativeProcessEvidenceSearchHit>,
    pub has_more: bool,
    pub execution_available: bool,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeProcessEvidenceReadRequest {
    pub reference: NativeProcessEvidenceRef,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeProcessEvidenceReadResult {
    pub project_id: Uuid,
    pub lifecycle_generation: u64,
    pub reference: NativeProcessEvidenceRef,
    pub role: NativeProcessEvidenceRole,
    pub batch: NativeProcessBatch,
    pub output_omitted: bool,
    pub descendant_unverified: bool,
    pub execution_available: bool,
}

impl CoordinatorService {
    /// Filters apply before ranking. Every selected row, including the extra
    /// has-more candidate, must authenticate or the entire query is refused.
    pub fn search_native_process_evidence(
        &self,
        session: &CoreSession,
        request: &NativeProcessEvidenceSearchRequest,
    ) -> Result<NativeProcessEvidenceSearchResult> {
        if request.project_id.is_nil()
            || request.process_run_id.is_some_and(|id| id.is_nil())
            || !(1..=20).contains(&request.limit)
            || request.query.len() > 4096
        {
            return Err(invalid(
                "Choose a project and between one and 20 process matches.",
            ));
        }
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        let scope = access::read(self, session, request.project_id)?;
        let query_scope = NativeProcessEventSearchScope {
            recorded_dates: request.recorded_dates.clone(),
            process_run_id: request.process_run_id.map(|id| id.to_string()),
            role: request.role.map(|role| match role {
                NativeProcessEvidenceRole::Intent => NativeProcessEventRole::Intent,
                NativeProcessEvidenceRole::Observation => NativeProcessEventRole::Observation,
            }),
        };
        let rows = self
            .store
            .search_native_process_events(
                &request.project_id.to_string(),
                &request.query,
                &query_scope,
                request.limit + 1,
            )
            .map_err(persist)?;
        let mut matches = Vec::with_capacity(rows.len());
        for row in rows {
            let candidate: NativeProcessBatch =
                serde_json::from_value(row.payload.clone()).map_err(persist)?;
            let (batch, original) = authenticated_query_batch(
                &self.store,
                request.project_id,
                candidate.receipt.command_id,
            )?
            .ok_or_else(|| invalid("Original process search evidence is unavailable."))?;
            let role = role_of(&batch)?;
            if let Some(dates) = &request.recorded_dates {
                if !dates.contains(&original.recorded_at).map_err(persist)? {
                    return Err(invalid(
                        "Process recording date escaped the selected UTC dates.",
                    ));
                }
            }
            if original != row
                || serde_json::to_value(&batch).map_err(persist)? != row.payload
                || request
                    .process_run_id
                    .is_some_and(|id| id != batch.receipt.process_run_id)
                || request.role.is_some_and(|requested| requested != role)
            {
                return Err(invalid(
                    "Process search evidence changed or escaped its requested scope.",
                ));
            }
            let reference = reference_of(&batch.receipt);
            validate_reference(&reference)?;
            let (preview, preview_truncated, retained_redacted) = preview(&batch)?;
            matches.push(NativeProcessEvidenceSearchHit {
                reference,
                role,
                recorded_at: original.recorded_at,
                preview,
                preview_truncated,
                retained_redacted,
                output_omitted: true,
                descendant_unverified: true,
                execution_available: false,
            });
        }
        let has_more = matches.len() > request.limit;
        matches.truncate(request.limit);
        access::revalidate(self, session, request.project_id, &scope)?;
        Ok(NativeProcessEvidenceSearchResult {
            project_id: request.project_id,
            lifecycle_generation: scope.generation(),
            matches,
            has_more,
            execution_available: false,
        })
    }

    /// Read exactly the immutable selected receipt, never a replacement run head.
    pub fn read_native_process_evidence_batch(
        &self,
        session: &CoreSession,
        request: &NativeProcessEvidenceReadRequest,
    ) -> Result<NativeProcessEvidenceReadResult> {
        let reference = &request.reference;
        validate_reference(reference)?;
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        let scope = access::read(self, session, reference.project_id)?;
        let result = exact_observation_under_dispatch(self, reference, scope.generation())?;
        access::revalidate(self, session, reference.project_id, &scope)?;
        Ok(result)
    }
}
fn reference_of(receipt: &NativeProcessReceipt) -> NativeProcessEvidenceRef {
    NativeProcessEvidenceRef {
        project_id: receipt.project_id,
        process_run_id: receipt.process_run_id,
        command_id: receipt.command_id,
        project_sequence: receipt.project_sequence,
        revision: receipt.revision,
        event_id: receipt.event_id,
        request_digest: receipt.request_digest.clone(),
    }
}
fn validate_reference(reference: &NativeProcessEvidenceRef) -> Result<()> {
    if reference.project_id.is_nil()
        || reference.process_run_id.is_nil()
        || reference.command_id.is_nil()
        || reference.event_id.is_some_and(|id| id.is_nil())
        || reference.project_sequence == 0
        || !(1..=6).contains(&reference.revision)
        || (reference.revision == 1) != reference.event_id.is_none()
        || reference.request_digest.len() != 64
        || !reference
            .request_digest
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(invalid("Process evidence references must be complete."));
    }
    Ok(())
}
fn role_of(batch: &NativeProcessBatch) -> Result<NativeProcessEvidenceRole> {
    match (&batch.intent, &batch.observation) {
        (Some(_), None) => Ok(NativeProcessEvidenceRole::Intent),
        (None, Some(_)) => Ok(NativeProcessEvidenceRole::Observation),
        _ => Err(invalid("Process evidence role is inconsistent.")),
    }
}
fn preview(batch: &NativeProcessBatch) -> Result<(String, bool, bool)> {
    let (text, retained_redacted) = match (&batch.intent, &batch.observation) {
        (Some(intent), None) => {
            let kind = match intent.descriptor.kind {
                NativeProcessKind::PtyShell => "PTY shell",
                NativeProcessKind::NamedTask => "Named task",
            };
            (
                format!(
                    "{kind}: {} {}\nDirectory: {}",
                    intent.descriptor.program,
                    intent.descriptor.args.join(" "),
                    intent.descriptor.canonical_cwd
                ),
                intent.descriptor_redacted,
            )
        }
        (None, Some(observation)) => (
            serde_json::to_string(&observation.data).map_err(persist)?,
            observation.detail_redacted,
        ),
        _ => return Err(invalid("Process evidence preview is unavailable.")),
    };
    // Retained evidence is already redacted. This second display boundary also
    // strips terminal/control characters without modifying the stored batch.
    let redacted = codeswitch_storage::redact_text(&text);
    let sanitized: String = redacted
        .chars()
        .map(|ch| {
            if ch.is_control() && ch != '\n' && ch != '\t' {
                ' '
            } else {
                ch
            }
        })
        .collect();
    let mut end = sanitized.len().min(2048);
    while !sanitized.is_char_boundary(end) {
        end -= 1;
    }
    Ok((
        sanitized[..end].into(),
        end < sanitized.len(),
        retained_redacted || redacted != text,
    ))
}
fn invalid(message: &str) -> Error {
    Error::InvalidInput(message.into())
}
fn persist(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}

#[cfg(test)]
#[path = "native_process_evidence_query_tests.rs"]
mod tests;

/// Internal exact reader; caller holds its current project/Core dispatch gate.
pub(crate) fn exact_observation_under_dispatch(
    service: &CoordinatorService,
    reference: &NativeProcessEvidenceRef,
    generation: u64,
) -> Result<NativeProcessEvidenceReadResult> {
    validate_reference(reference)?;
    let (batch, _) =
        authenticated_query_batch(&service.store, reference.project_id, reference.command_id)?
            .ok_or_else(|| invalid("Original process evidence is unavailable."))?;
    if reference_of(&batch.receipt) != *reference {
        return Err(invalid("Original process evidence reference changed."));
    }
    Ok(NativeProcessEvidenceReadResult {
        project_id: reference.project_id,
        lifecycle_generation: generation,
        reference: reference.clone(),
        role: role_of(&batch)?,
        batch,
        output_omitted: true,
        descendant_unverified: true,
        execution_available: false,
    })
}
