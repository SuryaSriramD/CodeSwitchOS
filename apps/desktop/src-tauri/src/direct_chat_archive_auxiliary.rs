//! Exact historical auxiliary bodies. Selectors are locators only: no missing
//! body becomes unused and no decoded receipt grants native execution.
use super::*;
use codeswitch_storage::ordinary_archive::{
    legacy_proposal_domain_id, ArchiveDomainView, ArchiveRecordRead,
};

pub(in crate::direct_chat) enum Selector<'a> {
    Settlement {
        run: Uuid,
    },
    Proposal {
        parent: Uuid,
        native_request: &'a str,
    },
    Handoff {
        id: Uuid,
    },
    Policy,
}
impl Selector<'_> {
    fn locator(&self, project: Uuid) -> Result<(ArchiveDomainKind, Uuid, String, Option<Uuid>)> {
        checked(!project.is_nil())?;
        let value = match self {
            Self::Settlement { run } => (
                ArchiveDomainKind::SourceSettlement,
                *run,
                run.to_string(),
                Some(*run),
            ),
            Self::Proposal {
                parent,
                native_request,
            } => {
                checked(
                    !parent.is_nil() && !native_request.is_empty() && native_request.len() <= 256,
                )?;
                let key = format!("{parent}:{native_request}");
                (
                    ArchiveDomainKind::ParallelProposal,
                    legacy_proposal_domain_id(project, &key).map_err(|_| INVALID)?,
                    key,
                    Some(*parent),
                )
            }
            Self::Handoff { id } => (ArchiveDomainKind::Handoff, *id, id.to_string(), None),
            Self::Policy => (
                ArchiveDomainKind::FailoverPolicy,
                project,
                project.to_string(),
                None,
            ),
        };
        checked(!value.1.is_nil())?;
        Ok(value)
    }
}
pub(in crate::direct_chat) fn read(
    backend: &Backend,
    project: Uuid,
    selector: Selector<'_>,
) -> Result<HistoricalBody<HistoricalDomain>> {
    read_projected(backend, project, selector, Ok)
}

/// Actual helper/domain interpretation stays inside the same native read fence.
/// The projection is pure and its result is withheld until the exact source is
/// reread. A missing original never selects a legacy cache or creates a request.
pub(in crate::direct_chat) fn read_projected<T>(
    backend: &Backend,
    project: Uuid,
    selector: Selector<'_>,
    project_receipt: impl FnOnce(HistoricalBody<HistoricalDomain>) -> Result<T>,
) -> Result<T> {
    let (kind, id, _, _) = selector.locator(project)?;
    let value = backend
        .service
        .ordinary_history_auxiliary_read(
            &backend.session,
            &backend.blobs,
            project,
            kind,
            id,
            |value| {
                let body = decode_exact(project, &selector, value)
                    .map_err(codeswitch_orchestrator::Error::InvalidState)?;
                project_receipt(body).map_err(codeswitch_orchestrator::Error::InvalidState)
            },
        )
        .map_err(|e| e.to_string())?;
    match value {
        ArchiveRecordRead::Present(value) => Ok(value),
        ArchiveRecordRead::RecoveryRequired { .. } => Err("The exact original auxiliary record requires recovery. No replacement request was created.".into()),
    }
}

pub(in crate::direct_chat) fn decode_exact(
    project: Uuid,
    selector: &Selector<'_>,
    value: &ArchiveDomainView,
) -> Result<HistoricalBody<HistoricalDomain>> {
    let (kind, id, key, parent) = selector.locator(project)?;
    checked(
        value.revision > 0
            && !value.epoch.is_nil()
            && value.record.kind == kind
            && value.record.id == id
            && value.record.project_id == project,
    )?;
    value.record.validate().map_err(|_| INVALID)?;
    checked(
        value.record.body.size == value.body.len() as u64
            && value.record.body.hash == format!("{:x}", Sha256::digest(&value.body)),
    )?;
    if let Some(source) = &value.record.legacy_source {
        checked(source.original_key == key)?;
    }
    match domains::map(kind, &key, Some(project), Some(id), parent, &value.body)? {
        DecodedItem::Domain {
            body,
            project_id,
            record_id,
            ..
        } if project_id == project && record_id == id => Ok(body),
        _ => Err(INVALID.into()),
    }
}
