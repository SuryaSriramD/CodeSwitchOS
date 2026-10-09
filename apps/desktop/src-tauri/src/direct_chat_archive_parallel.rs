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
    // Bound canonical arguments before any duplicate DTO/string allocation.
    // Three existing 16,000-byte task objectives can require JSON escaping.
    let encoded = bounded_arguments(arguments)?;
    let proposal =
        Proposal::deserialize(arguments).map_err(|_| "Invalid parallel task proposal")?;
    validate(&proposal)?;
    let digest = format!("{:x}", Sha256::digest(&encoded));
    archive_codec::auxiliary::read_projected(
        backend,
        project,
        archive_codec::auxiliary::Selector::Proposal {
            parent,
            native_request: &proposal.native_request_id,
        },
        |body| {
            let archive_codec::HistoricalDomain::ParallelProposal(receipt) = body.decoded() else {
                return Err("The original parallel proposal has a different record kind.".into());
            };
            if receipt.digest != digest {
                return Err("This provider tool request already proposed different tasks.".into());
            }
            // Exact original bytes/order are historical output, not child owners.
            serde_json::from_slice(body.original_bytes()).map_err(|e| e.to_string())
        },
    )
}
fn bounded_arguments(value: &serde_json::Value) -> Result<Vec<u8>> {
    struct Bounded(Vec<u8>);
    impl std::io::Write for Bounded {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() > (320 * 1024usize).saturating_sub(self.0.len()) {
                return Err(std::io::Error::other(
                    "Parallel proposal arguments exceed their bound",
                ));
            }
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut encoded = Bounded(Vec::new());
    serde_json::to_writer(&mut encoded, value).map_err(|e| e.to_string())?;
    Ok(encoded.0)
}
