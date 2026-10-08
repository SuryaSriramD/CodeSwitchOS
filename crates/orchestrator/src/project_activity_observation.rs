//! Original archived callback bookkeeping under its existing dispatch/lifecycle
//! fence. It neither discovers a run nor grants provider transmission authority.
use super::*;
use crate::ordinary_history::OrdinarySendBookkeeping;

pub(crate) fn apply(
    service: &CoordinatorService,
    session: &CoreSession,
    gate: &DispatchGuard<'_>,
    handle: &ProjectRunHandle,
    observation: &OrdinarySendBookkeeping,
    lifecycle: ProjectionGuard,
) -> Result<()> {
    if matches!(observation, OrdinarySendBookkeeping::None) {
        return Ok(());
    }
    mutate_with_dispatch(service, session, gate, &[lifecycle], |state| {
        check_handle(session, state, handle)?;
        if state.runs[&handle.run_id].phase != RunPhase::Running {
            return Err(invalid(
                "Only an original running native owner can record this observation.",
            ));
        }
        match observation {
            OrdinarySendBookkeeping::None => {}
            OrdinarySendBookkeeping::Activity(update) => {
                append(
                    state,
                    handle.project_id,
                    Some(handle.run_id),
                    update.clone(),
                )?;
            }
            OrdinarySendBookkeeping::Delivery {
                manifest,
                acknowledged,
            } => {
                let run = state
                    .runs
                    .get_mut(&handle.run_id)
                    .ok_or_else(|| invalid("Original activity owner is unavailable."))?;
                let receipt = run
                    .delivery
                    .as_mut()
                    .filter(|value| {
                        value.id == *manifest
                            && value.run_id == handle.run_id
                            && value.project_id == handle.project_id
                    })
                    .ok_or_else(|| {
                        invalid("Context receipt does not match this exact recipient and turn.")
                    })?;
                if receipt.scanned_through_sequence < run.delivered_through_sequence {
                    return Err(invalid(
                        "A reordered delivery cannot advance context state.",
                    ));
                }
                run.delivered_through_sequence = receipt.scanned_through_sequence;
                if *acknowledged {
                    run.acknowledged_through_sequence = receipt.scanned_through_sequence;
                    receipt.state = DeliveryState::ProviderAcknowledged;
                } else if receipt.state != DeliveryState::ProviderAcknowledged {
                    receipt.state = DeliveryState::Delivered;
                }
            }
        }
        Ok(())
    })
}
