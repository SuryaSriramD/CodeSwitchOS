//! Exact historical auxiliary bodies. Selectors are locators only: no missing
//! body becomes unused and no decoded receipt grants native execution.
use super::*;
use codeswitch_orchestrator::ordinary_history::OrdinaryHistoryMode;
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
    let mode = backend
        .service
        .ordinary_history_mode(&backend.session)
        .map_err(|e| e.to_string())?;
    checked(matches!(mode, OrdinaryHistoryMode::Activated { .. }))?;
    let (kind, id, _, _) = selector.locator(project)?;
    let value = backend
        .service
        .ordinary_history_domain(&backend.session, &backend.blobs, project, kind, id)
        .map_err(|e| e.to_string())?;
    let body = match value {
        ArchiveRecordRead::Present(value) => decode_exact(project, &selector, &value)?,
        ArchiveRecordRead::RecoveryRequired { .. } => return Err("The exact original auxiliary record requires recovery. No replacement request was created.".into()),
    };
    checked(
        backend
            .service
            .ordinary_history_mode(&backend.session)
            .map_err(|e| e.to_string())?
            == mode,
    )?;
    Ok(body)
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
