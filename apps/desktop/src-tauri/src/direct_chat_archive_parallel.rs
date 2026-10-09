//! Existing archived provider tool calls inspect one exact original proposal.
//! This branch cannot publish, admit children, or treat missing history as new.
use super::*;
use codeswitch_orchestrator::ordinary_history::OrdinaryHistoryMode;

pub(super) fn existing(
    service: &ChatService,
    parent: &ProjectRunHandle,
    arguments: &serde_json::Value,
) -> Result<Option<serde_json::Value>> {
    let mode = service
        .backend
        .service
        .ordinary_history_mode(&service.backend.session)
        .map_err(|e| e.to_string())?;
    match mode {
        OrdinaryHistoryMode::Legacy => return Ok(None),
        OrdinaryHistoryMode::Frozen { .. } => {
            return Err(
                "Parallel task history requires upgrade recovery; no child was started.".into(),
            )
        }
        OrdinaryHistoryMode::Activated { .. } => {}
    }
    let original = service
        .backend
        .service
        .inspect_project_run(&service.backend.session, parent)
        .map_err(|e| e.to_string())?;
    // This current native handle scopes a read only. Phase, parallel-enabled and
    // historical accepted flags do not authorize any additional child launch.
    let value = read_original(
        &service.backend,
        original.project_id,
        parent.run_id,
        arguments,
    )?;
    if service
        .backend
        .service
        .ordinary_history_mode(&service.backend.session)
        .map_err(|e| e.to_string())?
        != mode
    {
        return Err("Parallel task history changed during inspection.".into());
    }
    Ok(Some(value))
}
pub(in crate::direct_chat) fn read_original(
    backend: &Backend,
    project: Uuid,
    parent: Uuid,
    arguments: &serde_json::Value,
) -> Result<serde_json::Value> {
    let proposal: Proposal =
        serde_json::from_value(arguments.clone()).map_err(|_| "Invalid parallel task proposal")?;
    validate(&proposal)?;
    let body = archive_codec::auxiliary::read(
        backend,
        project,
        archive_codec::auxiliary::Selector::Proposal {
            parent,
            native_request: &proposal.native_request_id,
        },
    )?;
    let archive_codec::HistoricalDomain::ParallelProposal(receipt) = body.decoded() else {
        return Err("The original parallel proposal has a different record kind.".into());
    };
    let digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(arguments).map_err(|e| e.to_string())?)
    );
    if receipt.digest != digest {
        return Err("This provider tool request already proposed different tasks.".into());
    }
    // Preserve the exact original body, including opaque identity and order.
    // Deserialization is for the historical reply only; it is not a run owner.
    serde_json::from_slice(body.original_bytes()).map_err(|e| e.to_string())
}
