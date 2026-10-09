//! Independent negative controls retained on the original broker Lifecycle.
//! This registry never reads a transcript/Store or acquires runtime/pending
//! locks. Original cancellation remains usable during failed persistence.
use super::*;
use codeswitch_orchestrator::ordinary_history::NativeOrdinarySendControl;
use codeswitch_storage::ordinary_archive::ArchiveProvider;
const MAX_CONTROLS: usize = 16;
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Scope {
    project: Uuid,
    conversation: Uuid,
    turn: Uuid,
}
impl Scope {
    fn identity(id: &RequestIdentity) -> Self {
        Self {
            project: id.project_id,
            conversation: id.conversation_id,
            turn: id.turn_id,
        }
    }
    fn request(request: &StopRequest) -> Result<Self> {
        Ok(Self {
            project: uuid(&request.project_id)?,
            conversation: uuid(&request.conversation_id)?,
            turn: uuid(&request.turn_id)?,
        })
    }
}
/// A status observation only, never a serializable native control handle.
pub(in crate::direct_chat) struct ControlObservation {
    pub(super) identity: RequestIdentity,
    pub(super) provider: ChatProvider,
    pub(super) requested: bool,
}
fn observation(control: &NativeOrdinarySendControl) -> ControlObservation {
    ControlObservation {
        identity: control.identity().clone(),
        requested: control.requested(),
        provider: match control.provider() {
            ArchiveProvider::Codex => ChatProvider::Codex,
            ArchiveProvider::Claude => ChatProvider::Claude,
        },
    }
}
#[derive(Default)]
pub(in crate::direct_chat) struct ArchiveControls {
    originals: Mutex<BTreeMap<Scope, NativeOrdinarySendControl>>,
}
impl ArchiveControls {
    pub(super) fn register(&self, control: NativeOrdinarySendControl) -> Result<()> {
        control.identity().validate().map_err(|e| e.to_string())?;
        let mut originals = self
            .originals
            .lock()
            .map_err(|_| "Original Stop controls are unavailable")?;
        let scope = Scope::identity(control.identity());
        if let Some(old) = originals.get(&scope) {
            // Even byte-identical selectors cannot replace original live custody.
            return checked(old.identity() == control.identity() && old.is_same_original(&control));
        }
        checked(originals.len() < MAX_CONTROLS)?;
        originals.insert(scope, control);
        Ok(())
    }
    pub(in crate::direct_chat) fn request(
        &self,
        request: &StopRequest,
    ) -> Result<Option<ControlObservation>> {
        let scope = Scope::request(request)?;
        let control = self
            .originals
            .lock()
            .map_err(|_| "Original Stop controls are unavailable")?
            .get(&scope)
            .cloned();
        Ok(control.map(|control| {
            // No Core/account/lifecycle/body access precedes this one-way signal.
            control.request_stop();
            observation(&control)
        }))
    }
    pub(super) fn observe(
        &self,
        project: Uuid,
        conversation: Uuid,
        turn: Uuid,
        request: Uuid,
    ) -> Result<Option<ControlObservation>> {
        let originals = self
            .originals
            .lock()
            .map_err(|_| "Original Stop controls are unavailable")?;
        Ok(originals
            .get(&Scope {
                project,
                conversation,
                turn,
            })
            .filter(|owner| owner.identity().request_id == request)
            .map(observation))
    }
    pub(in crate::direct_chat) fn shutdown(&self) {
        if let Ok(originals) = self.originals.lock() {
            for control in originals.values() {
                control.request_stop();
            }
        }
    }
}
/// Selection is synchronous and touches only the bounded negative registry on
/// an original hit. In particular the Startup mutex is not acquired first.
pub(in crate::direct_chat) enum StopRoute {
    Original(Box<Status>),
    Legacy(Arc<Mutex<DesktopRuntime>>),
}
pub(in crate::direct_chat) fn stop_before_runtime(
    registry: &ArchiveControls,
    request: &StopRequest,
    runtime: impl FnOnce() -> Result<Arc<Mutex<DesktopRuntime>>>,
) -> Result<StopRoute> {
    if let Some(original) = registry.request(request)? {
        return wire::stop_requested(original).map(|status| StopRoute::Original(Box::new(status)));
    }
    runtime().map(StopRoute::Legacy)
}
/// This check runs in the blocking fallback before broker.open/any legacy
/// Journal access. Missing live negative custody can never be rebuilt by mode.
pub(in crate::direct_chat) fn require_legacy_stop(backend: &Backend) -> Result<()> {
    match backend.service.ordinary_history_mode(&backend.session).map_err(|e| e.to_string())? {
        codeswitch_orchestrator::ordinary_history::OrdinaryHistoryMode::Legacy => Ok(()),
        _ => Err("No original live Stop control is retained for this archived operation. Its ownership remains unresolved.".into()),
    }
}
/// This cutover has no accepting transmission owner for archived answers.
/// Historical Awaiting/Answered flags, bare grant IDs and control observations
/// cannot send provider bytes through the legacy reply implementation.
pub(in crate::direct_chat) fn require_legacy_reply(backend: &Backend) -> Result<()> {
    match backend.service.ordinary_history_mode(&backend.session).map_err(|e| e.to_string())? {
        codeswitch_orchestrator::ordinary_history::OrdinaryHistoryMode::Legacy => Ok(()),
        _ => Err("Archived answers require the original qualified native transmission owner. No response was sent.".into()),
    }
}

impl ChatService {
    /// Single future native entry: capacity/custody is recorded before callers
    /// can start any native stage. A failed registry insert leaves only the
    /// prepared original pending; it cannot have acquired a writer/process.
    pub(in crate::direct_chat) fn retain_archive_send(
        &self,
        consumed: crate::direct_chat::preparation::archive::ConsumedArchivePreparation,
    ) -> Result<pending::PendingKey> {
        self.require_archive_current()?;
        let mut pending = self
            .pending_publications
            .lock()
            .map_err(|_| "Original pending saves are unavailable")?;
        let key = pending.retain_send(consumed)?;
        self.lifecycle
            .archive_controls
            .register(pending.send_control(key)?)?;
        Ok(key)
    }
    pub(in crate::direct_chat) fn advance_archive_send(
        &self,
        key: pending::PendingKey,
    ) -> Result<codeswitch_orchestrator::ordinary_history::OrdinarySendDisposition> {
        self.require_archive_current()?;
        let mut pending = self
            .pending_publications
            .lock()
            .map_err(|_| "Original pending saves are unavailable")?;
        self.lifecycle
            .archive_controls
            .register(pending.send_control(key)?)?;
        pending.advance_send(key)
    }
}

#[cfg(test)]
#[path = "direct_chat_archive_controls_tests.rs"]
mod tests;

#[path = "direct_chat_archive_evaluation_stop.rs"]
pub(in crate::direct_chat) mod evaluation_stop;
