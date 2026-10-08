//! Same-capture structural execution history. This observation grants no native
//! owner, settlement, command replay, writer release or all-writer quiescence.
use super::*;
use codeswitch_storage::{
    ExecutionContinuityAnchorKind, ExecutionContinuityClassification,
    ExecutionContinuityObservation,
};

#[path = "execution_inference_census.rs"]
pub mod inference;
#[path = "execution_continuity_native.rs"]
mod native;
#[path = "execution_workspace_census.rs"]
pub mod workspace;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SharedExecutionContinuityState {
    Complete,
    LegacyUnproven,
    RecoveryRequired,
}

/// Display/structural evidence only, never a capability. The enclosing native
/// reservation observation retains and revalidates the actual sealed capture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedExecutionContinuityObservation {
    state: SharedExecutionContinuityState,
    execution_revision: u64,
    original_count: usize,
}
impl SharedExecutionContinuityObservation {
    pub fn state(&self) -> SharedExecutionContinuityState {
        self.state
    }
    pub fn execution_revision(&self) -> u64 {
        self.execution_revision
    }
    pub fn original_count(&self) -> usize {
        self.original_count
    }
}

pub(crate) fn authenticate(
    captured: &ExecutionContinuityObservation,
    session: &CoreSession,
) -> Result<SharedExecutionContinuityObservation> {
    let current = native::decode(captured.execution_projection())?;
    validate_session(&current, session)?;
    let state = match captured.classification() {
        ExecutionContinuityClassification::LegacyUnproven => {
            SharedExecutionContinuityState::LegacyUnproven
        }
        ExecutionContinuityClassification::Unproven => {
            SharedExecutionContinuityState::RecoveryRequired
        }
        ExecutionContinuityClassification::FreshComplete => {
            fresh_chain(captured)?;
            SharedExecutionContinuityState::Complete
        }
    };
    Ok(SharedExecutionContinuityObservation {
        state,
        execution_revision: current.revision,
        original_count: captured.transitions().len(),
    })
}

fn fresh_chain(captured: &ExecutionContinuityObservation) -> Result<()> {
    // Store's FreshComplete requires the original fresh-database anchor and
    // complete independent global P↔Q accounting. These native checks cannot
    // turn an empty current map or an anchored legacy tail into that proof.
    require(
        captured.anchor_kind() == ExecutionContinuityAnchorKind::FreshStore
            && captured.baseline_revision() == 0
            && hex_digest(captured.baseline_digest()),
    )?;
    let mut before = ExecutionSnapshot::default();
    let mut previous_digest = captured.baseline_digest();
    let mut last_projection = None;
    for (index, transition) in captured.transitions().iter().enumerate() {
        require(
            transition.sequence() == index as u64 + 1
                && transition.before_revision() == before.revision
                && transition.before_digest() == previous_digest
                && hex_digest(transition.after_digest()),
        )?;
        let after = if transition.changed() {
            let projection = transition.after_projection().ok_or_else(invalid)?;
            require(projection.revision == transition.after_revision())?;
            last_projection = Some(projection);
            native::decode(Some(projection))?
        } else {
            require(
                transition.after_projection().is_none()
                    && transition.after_revision() == transition.before_revision()
                    && transition.after_digest() == transition.before_digest(),
            )?;
            before.clone()
        };
        let original = transition.original();
        let events = original
            .events()
            .iter()
            .map(|event| native::Event {
                project: &event.project_id,
                kind: &event.kind,
                // The storage capture authenticates and accepts only schema1
                // originals; EventRecord deliberately carries no caller schema.
                schema: 1,
                payload: &event.payload,
            })
            .collect::<Vec<_>>();
        native::step(
            &before,
            &after,
            &native::Original {
                key: original.primary_key(),
                command: original.command_id(),
                revision: original.result().revision,
                value: original.projection(),
                events: &events,
            },
            transition.changed(),
        )?;
        before = after;
        previous_digest = transition.after_digest();
    }
    require(
        captured.execution_projection() == last_projection
            && native::decode(captured.execution_projection())? == before,
    )
}

fn require(condition: bool) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(invalid())
    }
}
fn invalid() -> Error {
    Error::Permission("The complete original execution continuity proof is unavailable.".into())
}

#[cfg(test)]
#[path = "execution_continuity_tests.rs"]
mod tests;
