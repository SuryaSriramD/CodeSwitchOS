//! Typed historical handoff/policy validation over every authenticated version.
//! This uses the real desktop DTOs; historical verification/settled/accepted
//! fields never create native ownership, grants or a live command alias.
use super::*;
use codeswitch_orchestrator::ordinary_history::PreparedOrdinaryHistoryAuxiliaryBackfill;
use codeswitch_storage::ordinary_archive::{
    ArchiveAuxiliaryOriginReceipt, ArchiveDomainAccountingRecord,
};
pub(super) struct AuxiliaryBackfill {
    backend: Backend,
    prepared: PreparedOrdinaryHistoryAuxiliaryBackfill,
}
impl AuxiliaryBackfill {
    pub(super) fn prepare(
        backend: &Backend,
        project: Uuid,
        kind: ArchiveDomainKind,
        domain: Uuid,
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
            .prepare_ordinary_history_auxiliary_backfill(
                &retained.session,
                &retained.blobs,
                project,
                kind,
                domain,
                validate_source,
            )
            .map_err(|e| e.to_string())?;
        Ok(Self {
            backend: retained,
            prepared,
        })
    }
    pub(super) fn publish(&self) -> Result<ArchiveAuxiliaryOriginReceipt> {
        self.backend
            .service
            .publish_ordinary_history_auxiliary_backfill(
                &self.backend.session,
                &self.backend.blobs,
                &self.prepared,
            )
            .map_err(|e| e.to_string())
    }
}
pub(super) fn validate_source(
    entry: &ArchiveDomainAccountingRecord,
) -> codeswitch_orchestrator::Result<()> {
    validate_versions(
        entry.record().project_id,
        entry.record().kind,
        entry.record().id,
        entry
            .versions()
            .iter()
            .map(|v| (v.record(), v.canonical_body())),
    )
    .map_err(codeswitch_orchestrator::Error::InvalidInput)
}
fn validate_versions<'a>(
    project: Uuid,
    kind: ArchiveDomainKind,
    id: Uuid,
    versions: impl Iterator<
        Item = (
            &'a codeswitch_storage::ordinary_archive::ArchiveDomainRecord,
            &'a [u8],
        ),
    >,
) -> Result<()> {
    checked(matches!(
        kind,
        ArchiveDomainKind::Handoff | ArchiveDomainKind::FailoverPolicy
    ))?;
    let key = id.to_string();
    let mut previous = None;
    let mut count = 0usize;
    for (record, bytes) in versions {
        checked(record.project_id == project && record.id == id && record.kind == kind)?;
        let DecodedItem::Domain {
            body,
            project_id,
            record_id,
            evidence,
        } = domains::map(kind, &key, Some(project), Some(id), None, bytes)?
        else {
            return invalid();
        };
        checked(
            project_id == project
                && record_id == id
                && evidence.is_none()
                && body.original_bytes() == bytes,
        )?;
        let current = source_value(bytes)?;
        match body.decoded() {
            HistoricalDomain::Handoff(_) => {
                // Every immutable checkpoint fact is inherited from the first
                // captured preview, not a later verifier/update flag.
                if let Some(old) = &previous {
                    handoff_transition(old, &current)?;
                }
                let content = current
                    .get("content")
                    .and_then(Value::as_str)
                    .ok_or(INVALID)?;
                checked(
                    current.get("digest").and_then(Value::as_str)
                        == Some(format!("{:x}", Sha256::digest(content.as_bytes())).as_str()),
                )?;
                checked(content.len() <= 96 * 1024)?;
            }
            HistoricalDomain::FailoverPolicy(_) => {
                if let Some(old) = &previous {
                    policy_transition(old, &current)?;
                }
            }
            _ => return invalid(),
        }
        previous = Some(current);
        count += 1;
    }
    checked(count > 0)
}
fn retained_map(previous: &Value, current: &Value, field: &str) -> Result<()> {
    let old = previous
        .get(field)
        .and_then(Value::as_object)
        .ok_or(INVALID)?;
    let new = current
        .get(field)
        .and_then(Value::as_object)
        .ok_or(INVALID)?;
    checked(old.iter().all(|(key, value)| new.get(key) == Some(value)))
}
fn handoff_transition(previous: &Value, current: &Value) -> Result<()> {
    for field in [
        "id",
        "projectId",
        "sourceId",
        "sourceProvider",
        "sourceUpdatedAt",
        "sourceDigest",
        "targetProvider",
        "binding",
        "snapshot",
        "repositoryId",
        "stateToken",
        "content",
        "digest",
        "omittedTurns",
        "omissions",
        "denials",
        "sourceSettlement",
    ] {
        checked(previous.get(field) == current.get(field))?;
    }
    retained_map(previous, current, "commands")?;
    if let Some(target) = previous
        .get("activatedConversation")
        .filter(|v| !v.is_null())
    {
        checked(current.get("activatedConversation") == Some(target))?;
    }
    // Target observation, verifier flags and block messages may change through
    // original bookkeeping. Nothing here treats their success as authority.
    Ok(())
}
fn policy_transition(previous: &Value, current: &Value) -> Result<()> {
    retained_map(previous, current, "receipts")?;
    let revision = |v: &Value| {
        v.get("policy")
            .and_then(|p| p.get("revision"))
            .and_then(Value::as_u64)
            .ok_or(INVALID)
    };
    let before = revision(previous)?;
    let after = revision(current)?;
    checked(after >= before)?;
    if after == before {
        checked(previous == current)?;
    }
    Ok(())
}
#[cfg(test)]
#[path = "direct_chat_archive_auxiliary_origins_tests.rs"]
mod tests;
