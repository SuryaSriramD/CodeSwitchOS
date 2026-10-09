//! Original process-local negative controls for the legacy send producer.
//! No transcript, phase, receipt or renderer identifier can create an entry.
//! This registry retains cancellation only; it never releases a writer.
use super::*;

// Match the existing legacy history envelope, rather than introducing a lower
// turn limit. Failed original attempts remain retained until process recovery.
const MAX_ORIGINAL_CONTROLS: usize = 128 * 100;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct OriginalScope {
    pub(super) project: Uuid,
    pub(super) conversation: Uuid,
    pub(super) turn: Uuid,
    pub(super) request: Uuid,
    pub(super) provider: ChatProvider,
}
impl OriginalScope {
    fn validate(self) -> Result<()> {
        if [self.project, self.conversation, self.turn, self.request]
            .into_iter()
            .any(|value| value.is_nil())
        {
            return Err("The original Stop identity is invalid.".into());
        }
        Ok(())
    }
}
struct Original {
    scope: OriginalScope,
    stop: Arc<AtomicBool>,
    parent: Option<Uuid>,
}
#[derive(Default)]
struct State {
    closing: bool,
    originals: BTreeMap<Uuid, Original>,
    requests: BTreeMap<Uuid, Uuid>,
    children: BTreeMap<Uuid, std::collections::BTreeSet<Uuid>>,
}
#[derive(Default)]
pub(super) struct OriginalControls {
    state: Mutex<State>,
}
/// Native observation only. Its fields cannot reconstruct an original control
/// or prove that the provider stopped, a writer settled, or a body is readable.
pub(super) struct RequestedStop {
    pub(super) scope: OriginalScope,
}
pub(super) enum StopRoute<T> {
    Requested(RequestedStop),
    Fallback(T),
}
impl OriginalControls {
    /// The sole production caller is send_admitted after selecting its native
    /// turn/conversation and validating the helper producer, before reserving a
    /// writer. `parent_stop` is borrowed from the original Lifecycle run map.
    pub(super) fn retain(
        &self,
        scope: OriginalScope,
        stop: &Arc<AtomicBool>,
        helper: Option<(&parallel::PeerOrigin, &Arc<AtomicBool>)>,
    ) -> Result<()> {
        scope.validate()?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| "Original Stop controls are unavailable")?;
        if state.closing {
            stop.store(true, Ordering::Release);
            return Err("CodeSwitchOS is closing. This original cannot start.".into());
        }
        let parent = match helper {
            None => None,
            Some((origin, parent_stop)) => {
                let parent = state
                    .originals
                    .get(&origin.parent_run_id)
                    .ok_or("The original helper parent control is unavailable")?;
                if origin.project_id != scope.project
                    || origin.run_id != scope.turn
                    || origin.task_id.is_nil()
                    || parent.scope.project != scope.project
                    || parent.scope.turn == scope.turn
                    || !Arc::ptr_eq(&parent.stop, parent_stop)
                {
                    return Err("The helper Stop relation differs from its original parent.".into());
                }
                // Stop and registration serialize on this mutex. An original
                // parent Stop cannot be missed by a helper arriving afterward.
                if parent.stop.load(Ordering::Acquire) {
                    stop.store(true, Ordering::Release);
                    return Err(
                        "The original parent stopped before this helper could start.".into(),
                    );
                }
                Some(parent.scope.turn)
            }
        };
        if let Some(prior) = state.originals.get(&scope.turn) {
            return if prior.scope == scope
                && prior.parent == parent
                && Arc::ptr_eq(&prior.stop, stop)
            {
                Ok(())
            } else {
                Err("The original Stop control cannot be replaced or reconstructed.".into())
            };
        }
        if state.requests.contains_key(&scope.request) {
            return Err("An original request already retains a different Stop control.".into());
        }
        if state.originals.len() >= MAX_ORIGINAL_CONTROLS {
            return Err(
                "Original Stop controls are full. Retained operations require recovery.".into(),
            );
        }
        state.originals.insert(
            scope.turn,
            Original {
                scope,
                stop: Arc::clone(stop),
                parent,
            },
        );
        state.requests.insert(scope.request, scope.turn);
        if let Some(parent) = parent {
            state.children.entry(parent).or_default().insert(scope.turn);
        }
        Ok(())
    }

    /// Synchronous negative-only lookup. No Startup, Core, history, status,
    /// admission, application-activity or pending-publication lock is acquired.
    pub(super) fn request(&self, request: &StopRequest) -> Result<Option<RequestedStop>> {
        let project = uuid(&request.project_id)?;
        let conversation = uuid(&request.conversation_id)?;
        let turn = uuid(&request.turn_id)?;
        let state = self
            .state
            .lock()
            .map_err(|_| "Original Stop controls are unavailable")?;
        let Some(original) = state.originals.get(&turn) else {
            return Ok(None);
        };
        if original.scope.project != project || original.scope.conversation != conversation {
            return Err("This Stop request does not match the original native scope.".into());
        }
        original.stop.store(true, Ordering::Release);
        // Each edge points to a previously retained original. Traverse each
        // owned descendant once; no history scan or quadratic closure walk.
        let mut pending = vec![turn];
        while let Some(parent) = pending.pop() {
            if let Some(children) = state.children.get(&parent) {
                for child in children {
                    let original = state
                        .originals
                        .get(child)
                        .ok_or("Original helper control ownership is inconsistent")?;
                    original.stop.store(true, Ordering::Release);
                    pending.push(*child);
                }
            }
        }
        Ok(Some(RequestedStop {
            scope: original.scope,
        }))
    }

    pub(super) fn shutdown(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.closing = true;
            for original in state.originals.values() {
                original.stop.store(true, Ordering::Release);
            }
        }
    }
}

impl DirectChatBroker {
    /// Used by the actual IPC before even attempting its Startup closure.
    pub(super) fn original_stop_before_startup<T>(
        &self,
        request: &StopRequest,
        startup: impl FnOnce() -> Result<T>,
    ) -> Result<StopRoute<T>> {
        match self.lifecycle.original_controls.request(request)? {
            Some(original) => Ok(StopRoute::Requested(original)),
            None => startup().map(StopRoute::Fallback),
        }
    }
}

#[cfg(test)]
#[path = "direct_chat_original_controls_tests.rs"]
mod tests;
