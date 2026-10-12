//! Actual bounded original-update consumer. Native Send custody stays in the
//! single pending ledger. This state cannot be reconstructed from saved IDs and
//! does not enable archived launch, answers, Stop, activation or admission.
use super::*;
use codeswitch_orchestrator::{
    chat_evidence::ChatEvidenceIdentity, ordinary_history::OrdinaryHistoryMode,
};
use working_set::{BoundedWorkingSet, WorkingLookup, WorkingPin, WorkingScope};

const MAX_LIVE: usize = 16;
const CACHE_BYTES: usize = 64 * 1024 * 1024;
struct Attached {
    key: pending::PendingKey,
    original: RequestIdentity,
    _pin: WorkingPin,
}
pub(in crate::direct_chat) struct ArchiveRuntime {
    working: BoundedWorkingSet,
    attached: BTreeMap<WorkingScope, Attached>,
    mode: Option<OrdinaryHistoryMode>,
}
impl ArchiveRuntime {
    pub(in crate::direct_chat) fn new() -> Result<Self> {
        Ok(Self {
            working: BoundedWorkingSet::new(MAX_LIVE, CACHE_BYTES)?,
            attached: BTreeMap::new(),
            mode: None,
        })
    }
    fn current(
        &self,
        backend: &Backend,
        pending: &pending::PendingPublications,
    ) -> Result<OrdinaryHistoryMode> {
        pending.check_backend(backend)?;
        let mode = backend
            .service
            .ordinary_history_mode(&backend.session)
            .map_err(|e| e.to_string())?;
        checked(
            matches!(mode, OrdinaryHistoryMode::Activated { .. })
                && self.mode.as_ref().is_none_or(|original| original == &mode),
        )?;
        Ok(mode)
    }
    /// Only the already-published original live Send can attach. Reading a saved
    /// active pointer or restoring a request UUID cannot supply this ownership.
    /// A load/capacity failure retains the Send in pending custody for recovery.
    pub(in crate::direct_chat) fn attach(
        &mut self,
        backend: &Backend,
        pending: &mut pending::PendingPublications,
        key: pending::PendingKey,
    ) -> Result<()> {
        let mode = self.current(backend, pending)?;
        let original = pending.send_identity(key)?;
        let scope = WorkingScope {
            project: original.project_id,
            conversation: original.conversation_id,
        };
        checked(!self.attached.contains_key(&scope))?;
        let loaded =
            working_set::load::load(&backend.service, &backend.session, &backend.blobs, scope)?;
        require_original(&loaded.entry, &original)?;
        // Establish exact complete baselines before making the slot usable.
        update::RecordBinding::from_entry(&loaded.entry)?;
        checked(self.current(backend, pending)? == mode)?;
        self.working.insert(loaded.entry)?;
        let WorkingLookup::Present(pin) = self.working.pin(scope) else {
            return invalid();
        };
        self.attached.insert(
            scope,
            Attached {
                key,
                original,
                _pin: pin,
            },
        );
        self.mode = Some(mode);
        Ok(())
    }
    fn original(
        &self,
        conversation: &str,
        turn: &str,
    ) -> Result<(WorkingScope, pending::PendingKey, RequestIdentity)> {
        let conversation = uuid(conversation)?;
        let turn = uuid(turn)?;
        let mut matches = self.attached.iter().filter(|(scope, value)| {
            scope.conversation == conversation && value.original.turn_id == turn
        });
        let (scope, value) = matches
            .next()
            .ok_or("Original archived response is not attached; historical IDs cannot adopt it.")?;
        checked(matches.next().is_none())?;
        Ok((*scope, value.key, value.original.clone()))
    }
    pub(in crate::direct_chat) fn update(
        &mut self,
        chat: &ChatService,
        pending: &mut pending::PendingPublications,
        conversation: &str,
        turn: &str,
        inherited: Option<&ChatEvidenceIdentity>,
        change: impl FnOnce(&mut Turn),
    ) -> Result<()> {
        self.current(&chat.backend, pending)?;
        let (scope, key, original) = self.original(conversation, turn)?;
        checked(pending.send_identity(key)? == original)?;
        if pending.send_update_id(key)?.is_some() {
            return Err("The original child save needs recovery before another observation can be recorded.".into());
        }
        let WorkingLookup::Present(entry) = self.working.get(scope) else {
            return invalid();
        };
        require_original(entry, &original)?;
        let baseline = update::RecordBinding::from_entry(entry)?;
        let WorkingLookup::Present(header) = entry.header() else {
            return invalid();
        };
        let mut header = header.conversation_without_turns().clone();
        let WorkingLookup::Present(turn) = entry.exact(&original) else {
            return invalid();
        };
        let mut turn = turn.clone();
        let previous = (turn.phase.clone(), turn.error.clone());
        change(&mut turn);
        header.updated_at = now().max(header.updated_at);
        let original_evidence = pending.send_evidence_identity(key)?;
        let evidence = (previous != (turn.phase.clone(), turn.error.clone()))
            .then(|| {
                crate::direct_chat::evidence::turn_status_request(
                    &header,
                    &turn,
                    original_evidence.as_ref().or(inherited),
                )
            })
            .transpose()?;
        let child = pending.retain_send_update(key, &baseline, &header, &turn, evidence)?;
        self.finish(chat, pending, scope, key, child, &original)
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn effect(
        &mut self,
        chat: &ChatService,
        pending: &mut pending::PendingPublications,
        conversation: &str,
        turn: &str,
        inherited: Option<&ChatEvidenceIdentity>,
        run: &ProjectRunHandle,
        manifest: Uuid,
        effect: Effect,
    ) -> Result<()> {
        self.current(&chat.backend, pending)?;
        let (scope, key, original) = self.original(conversation, turn)?;
        checked(pending.send_identity(key)? == original)?;
        checked(pending.send_update_id(key)?.is_none())?;
        let WorkingLookup::Present(entry) = self.working.get(scope) else {
            return invalid();
        };
        require_original(entry, &original)?;
        let baseline = update::RecordBinding::from_entry(entry)?;
        let WorkingLookup::Present(header) = entry.header() else {
            return invalid();
        };
        let mut header = header.conversation_without_turns().clone();
        let WorkingLookup::Present(turn) = entry.exact(&original) else {
            return invalid();
        };
        let mut turn = turn.clone();
        let retained = pending.send_evidence_identity(key)?;
        let prepared = effects::prepare(
            &mut header,
            &mut turn,
            retained.as_ref().or(inherited),
            run.run_id,
            manifest,
            effect,
        )?;
        header.updated_at = now().max(header.updated_at);
        // This exact live run pointer must match native Send custody before a
        // child or any evidence/publication/activity effect can be installed.
        let child = pending.retain_send_effect(key, &baseline, &header, &turn, run, prepared)?;
        self.finish(chat, pending, scope, key, child, &original)
    }
    /// One bounded parser/child step on an already attached genuine Send. A
    /// pending child is recovered before parsing another frame or minting IDs.
    pub(super) fn output(
        &mut self,
        chat: &ChatService,
        pending: &mut pending::PendingPublications,
        key: pending::PendingKey,
    ) -> Result<output::Progress> {
        self.current(&chat.backend, pending)?;
        let original = pending.send_identity(key)?;
        let (scope, actual, attached) = self.original(
            &original.conversation_id.to_string(),
            &original.turn_id.to_string(),
        )?;
        checked(actual == key && attached == original)?;
        if let Some(child) = pending.send_update_id(key)? {
            self.finish(chat, pending, scope, key, child, &original)?;
            return Ok(output::Progress::Inspecting);
        }
        pending.prepare_send_output(key)?;
        let (progress, observed) = pending.next_send_output(key)?;
        let Some((run, effect)) = observed else {
            return Ok(progress);
        };
        let WorkingLookup::Present(entry) = self.working.get(scope) else {
            return invalid();
        };
        require_original(entry, &original)?;
        let baseline = update::RecordBinding::from_entry(entry)?;
        let WorkingLookup::Present(header) = entry.header() else {
            return invalid();
        };
        let mut header = header.conversation_without_turns().clone();
        let WorkingLookup::Present(turn) = entry.exact(&original) else {
            return invalid();
        };
        let mut turn = turn.clone();
        let inherited = pending.send_evidence_identity(key)?;
        let prepared =
            effects::prepare_output(&mut header, &mut turn, inherited.as_ref(), run, effect)?;
        header.updated_at = now().max(header.updated_at);
        let child = pending.retain_send_output_effect(key, &baseline, &header, &turn, prepared)?;
        self.finish(chat, pending, scope, key, child, &original)?;
        Ok(output::Progress::Inspecting)
    }
    /// Explicit recovery never invokes an update closure or prepares new input.
    /// New observations remain refused until this exact child is accounted for.
    pub(in crate::direct_chat) fn recover(
        &mut self,
        chat: &ChatService,
        pending: &mut pending::PendingPublications,
        conversation: &str,
        turn: &str,
    ) -> Result<()> {
        self.current(&chat.backend, pending)?;
        let (scope, key, original) = self.original(conversation, turn)?;
        checked(pending.send_identity(key)? == original)?;
        let child = pending
            .send_update_id(key)?
            .ok_or("There is no original child save to recover.")?;
        self.finish(chat, pending, scope, key, child, &original)
    }
    fn finish(
        &mut self,
        chat: &ChatService,
        pending: &mut pending::PendingPublications,
        scope: WorkingScope,
        key: pending::PendingKey,
        child: Uuid,
        original: &RequestIdentity,
    ) -> Result<()> {
        pending.publish_send_update(chat, key, child)?;
        let loaded = working_set::load::load(
            &chat.backend.service,
            &chat.backend.session,
            &chat.backend.blobs,
            scope,
        )?;
        require_original(&loaded.entry, original)?;
        pending.verify_send_update(key, child, &loaded.entry)?;
        self.current(&chat.backend, pending)?;
        // Atomic cache replacement can fail while retaining the old slot and
        // exact committed child. No candidate DTO is visible before its receipt.
        self.working.insert(loaded.entry)?;
        let WorkingLookup::Present(entry) = self.working.get(scope) else {
            return invalid();
        };
        pending.complete_send_update(key, child, entry)
    }
}
fn require_original(entry: &working_set::WorkingEntry, original: &RequestIdentity) -> Result<()> {
    let WorkingLookup::Present(active) = entry.active() else {
        return invalid();
    };
    checked(active.record.identity.as_ref() == Some(original))?;
    let WorkingLookup::Present((_, latest)) = entry.baselines() else {
        return invalid();
    };
    checked(
        latest
            .turn
            .as_ref()
            .is_some_and(|turn| &turn.record.identity == original),
    )?;
    let WorkingLookup::Present(_) = entry.exact(original) else {
        return invalid();
    };
    Ok(())
}

impl ChatService {
    /// Future actual send caller attaches only its already-retained native key.
    /// Neither startup history nor a renderer command can synthesize this key.
    pub(in crate::direct_chat) fn attach_archive_send(
        &self,
        key: pending::PendingKey,
    ) -> Result<()> {
        self.require_archive_current()?;
        let mut runtime = self
            .archive_runtime
            .lock()
            .map_err(|_| "Archived working data is unavailable")?;
        let mut pending = self
            .pending_publications
            .lock()
            .map_err(|_| "Original pending saves are unavailable")?;
        // Register cancellation before any body/cache read. Even a failed attach
        // leaves the exact native Stop available on the independent Lifecycle.
        self.lifecycle
            .archive_controls
            .register(pending.send_control(key)?)?;
        if runtime.is_none() {
            *runtime = Some(ArchiveRuntime::new()?);
        }
        runtime
            .as_mut()
            .ok_or(INVALID)?
            .attach(&self.backend, &mut pending, key)
    }
    pub(in crate::direct_chat) fn update_archive(
        &self,
        conversation: &str,
        turn: &str,
        change: impl FnOnce(&mut Turn),
    ) -> Result<()> {
        self.require_archive_current()?;
        // This independent metadata map contains original evidence provenance,
        // not a history fallback. Release Inner before archive -> pending locks.
        let inherited = self
            .inner
            .lock()
            .map_err(|_| "Original evidence identity is unavailable")?
            .evidence_identities
            .get(turn)
            .cloned();
        let mut runtime = self
            .archive_runtime
            .lock()
            .map_err(|_| "Archived working data is unavailable")?;
        let mut pending = self
            .pending_publications
            .lock()
            .map_err(|_| "Original pending saves are unavailable")?;
        runtime
            .as_mut()
            .ok_or("No live archived owner is attached. Historical records remain read-only.")?
            .update(
                self,
                &mut pending,
                conversation,
                turn,
                inherited.as_ref(),
                change,
            )
    }
    pub(in crate::direct_chat) fn recover_archive_update(
        &self,
        conversation: &str,
        turn: &str,
    ) -> Result<()> {
        self.require_archive_current()?;
        let mut runtime = self
            .archive_runtime
            .lock()
            .map_err(|_| "Archived working data is unavailable")?;
        let mut pending = self
            .pending_publications
            .lock()
            .map_err(|_| "Original pending saves are unavailable")?;
        runtime
            .as_mut()
            .ok_or("The original archived child save is not retained in this process.")?
            .recover(self, &mut pending, conversation, turn)
    }
}

#[cfg(test)]
#[path = "direct_chat_archive_runtime_tests.rs"]
mod tests;
