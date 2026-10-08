//! Original historical domain witnessing through the actual desktop DTOs.
//! No saved accepted/settled field becomes native ownership or fresh admission.
use super::*;
use codeswitch_orchestrator::ordinary_history::{
    DomainOriginNativeRun, OrdinaryHistoryDomainBackfillSource, OrdinaryHistoryRequestDomain,
    PreparedOrdinaryHistoryDomainBackfill,
};
use codeswitch_storage::ordinary_archive::{
    ArchiveDomainKind, ArchiveDomainOriginBackfillReceipt, ArchiveDomainRecord,
    ArchiveRequestDomain,
};

/// Retains the actual application custody and native recipe across an uncertain
/// reply. No constructor from a receipt or replacement Backend is exposed.
pub(super) struct OriginBackfill {
    backend: Backend,
    prepared: PreparedOrdinaryHistoryDomainBackfill,
}
impl OriginBackfill {
    pub(super) fn prepare(
        backend: &Backend,
        project: Uuid,
        domain: Uuid,
        target: OrdinaryHistoryRequestDomain,
    ) -> Result<Self> {
        let retained = Backend {
            service: Arc::clone(&backend.service),
            session: Arc::clone(&backend.session),
            blobs: Arc::clone(&backend.blobs),
            workspace_root: backend.workspace_root.clone(),
            _application_lock: backend
                ._application_lock
                .try_clone()
                .map_err(|_| "Application ownership is unavailable")?,
        };
        let prepared = retained
            .service
            .prepare_ordinary_history_domain_backfill(
                &retained.session,
                &retained.blobs,
                project,
                domain,
                target,
                validate_source,
            )
            .map_err(|e| e.to_string())?;
        Ok(Self {
            backend: retained,
            prepared,
        })
    }
    pub(super) fn publish(&self) -> Result<ArchiveDomainOriginBackfillReceipt> {
        self.backend
            .service
            .publish_ordinary_history_domain_backfill(
                &self.backend.session,
                &self.backend.blobs,
                &self.prepared,
            )
            .map_err(|e| e.to_string())
    }
}
fn validate_source(
    source: &OrdinaryHistoryDomainBackfillSource<'_>,
) -> codeswitch_orchestrator::Result<()> {
    validate_captured(source).map_err(codeswitch_orchestrator::Error::InvalidInput)
}
fn validate_captured(source: &OrdinaryHistoryDomainBackfillSource<'_>) -> Result<()> {
    let versions = source.domain.versions();
    let first = versions.first().ok_or(INVALID)?;
    let last = versions.last().ok_or(INVALID)?;
    checked(
        first.record() == source.domain.first_record()
            && first.canonical_body() == source.domain.canonical_first_body()
            && last.record() == source.domain.record()
            && last.canonical_body() == source.domain.canonical_body(),
    )?;
    validate_versions(
        source.original,
        source.target,
        &source.native,
        versions.iter().map(|v| (v.record(), v.canonical_body())),
    )
}
fn validate_versions<'a>(
    identity: &RequestIdentity,
    target: &ArchiveRequestDomain,
    native: &DomainOriginNativeRun,
    versions: impl Iterator<Item = (&'a ArchiveDomainRecord, &'a [u8])>,
) -> Result<()> {
    checked(
        native.run_id == identity.turn_id
            && native.project_id == identity.project_id
            && native.conversation_id == identity.conversation_id,
    )?;
    let (kind, key) = match target {
        ArchiveRequestDomain::SourceSettlement => (
            ArchiveDomainKind::SourceSettlement,
            identity.turn_id.to_string(),
        ),
        ArchiveRequestDomain::ParallelProposal { native_request_id } => {
            checked(!native_request_id.is_empty() && native_request_id.len() <= 256)?;
            (
                ArchiveDomainKind::ParallelProposal,
                format!("{}:{native_request_id}", identity.turn_id),
            )
        }
    };
    let mut previous = None;
    let mut observed = false;
    for (record, original_bytes) in versions {
        checked(record.project_id == identity.project_id && record.kind == kind)?;
        let DecodedItem::Domain {
            body,
            project_id,
            record_id,
            evidence,
        } = domains::map(
            kind,
            &key,
            Some(identity.project_id),
            Some(record.id),
            Some(identity.turn_id),
            original_bytes,
        )?
        else {
            return invalid();
        };
        checked(
            project_id == identity.project_id
                && record_id == record.id
                && body.original_bytes() == original_bytes,
        )?;
        match (body.decoded(), evidence) {
            (HistoricalDomain::SourceSettlement(settlement), None) => {
                checked(
                    settlement.run_id == identity.turn_id.to_string()
                        && settlement.working_copy == native.working_copy,
                )?;
                // Scope, failure, launched/submitted and settled are preserved
                // historical fields; none changes native writer classification.
            }
            (
                HistoricalDomain::ParallelProposal(_),
                Some(NativeEvidenceRequired::ProposalParentRun {
                    project_id,
                    parent_run_id,
                }),
            ) => {
                checked(project_id == native.project_id && parent_run_id == native.run_id)?;
                let value = source_value(original_bytes)?;
                if let Some(old) = &previous {
                    proposal_transition(old, &value)?;
                }
                previous = Some(value);
            }
            _ => return invalid(),
        }
        observed = true;
    }
    checked(observed)
}
fn proposal_transition(previous: &Value, current: &Value) -> Result<()> {
    checked(previous.get("digest") == current.get("digest"))?;
    let old = previous
        .get("children")
        .and_then(Value::as_array)
        .ok_or(INVALID)?;
    let new = current
        .get("children")
        .and_then(Value::as_array)
        .ok_or(INVALID)?;
    checked(old.len() == new.len())?;
    for (a, b) in old.iter().zip(new) {
        for key in ["id", "command_id", "run_id", "task_id", "depends_on"] {
            checked(a.get(key) == b.get(key))?;
        }
        checked(
            a.get("accepted").and_then(Value::as_bool) != Some(true)
                || b.get("accepted").and_then(Value::as_bool) == Some(true),
        )?;
        if let Some(conversation) = a.get("conversation_id").filter(|v| !v.is_null()) {
            checked(b.get("conversation_id") == Some(conversation))?;
        }
    }
    // A recorded proposal is terminal bookkeeping. Its observations cannot be
    // replaced to reinterpret children or gain a second original submission.
    if previous.get("phase").and_then(Value::as_str) == Some("recorded") {
        checked(previous == current)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "direct_chat_archive_domain_backfill_tests.rs"]
mod tests;

#[path = "direct_chat_archive_domain_backfill_driver.rs"]
pub(super) mod driver;
