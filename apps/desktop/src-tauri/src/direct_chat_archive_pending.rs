//! Original live publication recipes remain owned across lost replies. This
//! registry is held by ChatService with its own exact application-lock custody; it
//! starts empty after restart and cannot recover execution from serialized IDs.
use super::*;
use codeswitch_orchestrator::ordinary_history::{
    PreparedOrdinaryHistoryAppend, PreparedOrdinaryHistoryDomainUpdate,
    PreparedOrdinaryHistoryUpdate,
};
use codeswitch_storage::{
    ordinary_archive::{ArchivePublicationReceipt, RequestIdentity},
    RequestClaimCommit,
};

#[path = "direct_chat_archive_activity.rs"]
mod activity;
#[path = "direct_chat_archive_execution.rs"]
mod execution;
#[path = "direct_chat_archive_worker.rs"]
pub(in crate::direct_chat) mod worker;
pub(crate) use activity::PendingSnapshot;

const MAX_PENDING: usize = 16;
const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::direct_chat) struct PendingKey {
    project: Uuid,
    conversation: Uuid,
    request: Uuid,
    attempt: Uuid,
}
impl PendingKey {
    fn scope(self) -> (Uuid, Uuid) {
        (self.project, self.conversation)
    }
    fn from_original(id: &RequestIdentity, attempt: Uuid) -> Self {
        Self {
            project: id.project_id,
            conversation: id.conversation_id,
            request: id.request_id,
            attempt,
        }
    }
}
pub(super) enum Publication {
    Send(Box<send::Send>),
    Append(Box<PreparedOrdinaryHistoryAppend>),
    Update(Box<PreparedOrdinaryHistoryUpdate>),
    Domain(Box<PreparedOrdinaryHistoryDomainUpdate>),
}
pub(super) enum Published {
    Append(RequestClaimCommit),
    Update(ArchivePublicationReceipt),
    Domain(ArchivePublicationReceipt),
}
trait Recipe {
    fn key(&self) -> PendingKey;
    fn retained_bytes(&self) -> usize;
}
impl Recipe for Publication {
    fn key(&self) -> PendingKey {
        match self {
            Self::Send(value) => {
                PendingKey::from_original(value.identity(), value.identity().request_id)
            }
            Self::Append(value) => {
                PendingKey::from_original(value.identity(), value.identity().request_id)
            }
            Self::Update(value) => {
                PendingKey::from_original(value.identity(), value.publication_id())
            }
            Self::Domain(value) => {
                PendingKey::from_original(value.original_identity(), value.publication_id())
            }
        }
    }
    fn retained_bytes(&self) -> usize {
        match self {
            Self::Send(value) => value.retained_bytes(),
            Self::Append(value) => value.retained_body_bytes(),
            Self::Update(value) => value.retained_body_bytes(),
            Self::Domain(value) => value.retained_body_bytes(),
        }
    }
}
struct Ledger<T> {
    entries: BTreeMap<(Uuid, Uuid), T>,
    retained_bytes: usize,
}
impl<T> Default for Ledger<T> {
    fn default() -> Self {
        Self {
            entries: BTreeMap::new(),
            retained_bytes: 0,
        }
    }
}
impl<T: Recipe> Ledger<T> {
    fn retain(&mut self, value: T) -> Result<PendingKey> {
        let key = value.key();
        let next = self.retained_bytes.checked_add(value.retained_bytes())
            .filter(|bytes| *bytes <= MAX_BODY_BYTES)
            .ok_or("Pending conversation saves reached their byte budget. Recover an original save first.")?;
        if [key.project, key.conversation, key.request, key.attempt]
            .iter()
            .any(Uuid::is_nil)
            || self.entries.len() >= MAX_PENDING
            || self.entries.contains_key(&key.scope())
        {
            return Err("This conversation has an unresolved original save, or the pending-save limit is reached.".into());
        }
        self.entries.insert(key.scope(), value);
        self.retained_bytes = next;
        Ok(key)
    }
    fn attempt<R>(
        &mut self,
        key: PendingKey,
        publish: impl FnOnce(&mut T) -> Result<R>,
    ) -> Result<R> {
        let value = self.entries.get_mut(&key.scope())
            .filter(|value| value.key() == key)
            .ok_or("The original live save is unavailable. Inspect its saved status; it cannot be recreated.")?;
        // An error retains the exact (possibly spent) recipe and its budget.
        // In particular, no new native UUID or input is prepared by this retry.
        let result = publish(value)?;
        let bytes = value.retained_bytes();
        self.entries.remove(&key.scope());
        self.retained_bytes -= bytes;
        Ok(result)
    }
}
pub(crate) struct PendingPublications {
    activity: activity::Binding,
    originals: Ledger<Publication>,
    workers: BTreeMap<PendingKey, worker::Worker>,
    // Recipes retain native service/run owners; the registry also retains both
    // original application locks. It cannot be rebound to a reopened Backend.
    backend: Backend,
}
impl PendingPublications {
    #[cfg(test)]
    pub(in crate::direct_chat) fn new(backend: &Backend) -> Result<Self> {
        Self::new_bound(backend, activity::Binding::Fixture)
    }
    fn new_bound(backend: &Backend, activity: activity::Binding) -> Result<Self> {
        Ok(Self {
            activity,
            originals: Ledger::default(),
            workers: BTreeMap::new(),
            backend: Backend {
                service: Arc::clone(&backend.service),
                session: Arc::clone(&backend.session),
                blobs: Arc::clone(&backend.blobs),
                workspace_root: backend.workspace_root.clone(),
                _application_lock: backend
                    ._application_lock
                    .try_clone()
                    .map_err(|_| "Original application ownership is unavailable")?,
            },
        })
    }
    pub(super) fn check_backend(&self, backend: &Backend) -> Result<()> {
        checked(
            Arc::ptr_eq(&self.backend.service, &backend.service)
                && Arc::ptr_eq(&self.backend.session, &backend.session)
                && Arc::ptr_eq(&self.backend.blobs, &backend.blobs)
                && self.backend.workspace_root == backend.workspace_root,
        )
    }
    pub(super) fn retain(&mut self, publication: Publication) -> Result<PendingKey> {
        self.activity.before_new()?;
        self.originals.retain(publication)
    }
    /// Read-only preparation first; admission to this one shared ledger precedes
    /// every durable native send effect. Capacity failure cannot drop a writer.
    pub(in crate::direct_chat) fn retain_send(
        &mut self,
        consumed: crate::direct_chat::preparation::archive::ConsumedArchivePreparation,
    ) -> Result<PendingKey> {
        let owner = send::prepare(&self.backend, consumed)?;
        self.retain(Publication::Send(Box::new(owner)))
    }
    pub(in crate::direct_chat) fn advance_send(
        &mut self,
        key: PendingKey,
    ) -> Result<codeswitch_orchestrator::ordinary_history::OrdinarySendDisposition> {
        self.activity.before_existing()?;
        let owner = self
            .originals
            .entries
            .get_mut(&key.scope())
            .filter(|owner| owner.key() == key)
            .ok_or("The original live send is unavailable; saved IDs cannot recreate it")?;
        let Publication::Send(owner) = owner else {
            return Err("This original pending operation is not a native send".into());
        };
        // Never remove on success: Fresh and writer/run remain here before an
        // outer caller can lose its ACK. Later advances observe this same owner.
        owner.advance(&self.backend)
    }
    pub(in crate::direct_chat) fn recover_send_publication(
        &mut self,
        key: PendingKey,
    ) -> Result<codeswitch_orchestrator::ordinary_history::OrdinarySendDisposition> {
        self.activity.before_existing()?;
        let owner = self
            .originals
            .entries
            .get_mut(&key.scope())
            .filter(|owner| owner.key() == key)
            .ok_or("The original live send is unavailable; inspect historical status")?;
        let Publication::Send(owner) = owner else {
            return Err("This original pending operation is not a native send".into());
        };
        owner.recover_publication(&self.backend)
    }
    fn send_owner(&mut self, key: PendingKey) -> Result<&mut send::Send> {
        match self
            .originals
            .entries
            .get_mut(&key.scope())
            .filter(|owner| owner.key() == key)
        {
            Some(Publication::Send(owner)) => Ok(owner),
            _ => Err("The original live Send is unavailable; history cannot recreate it.".into()),
        }
    }
    pub(super) fn send_control(
        &mut self,
        key: PendingKey,
    ) -> Result<codeswitch_orchestrator::ordinary_history::NativeOrdinarySendControl> {
        Ok(self.send_owner(key)?.cancellation_control())
    }
    pub(super) fn send_identity(&mut self, key: PendingKey) -> Result<RequestIdentity> {
        self.activity.before_existing()?;
        let backend = &self.backend;
        let Some(Publication::Send(owner)) = self
            .originals
            .entries
            .get_mut(&key.scope())
            .filter(|owner| owner.key() == key)
        else {
            return Err("The original live Send is unavailable.".into());
        };
        owner.check_bookkeeping(backend)?;
        Ok(owner.identity().clone())
    }
    pub(super) fn send_update_id(&mut self, key: PendingKey) -> Result<Option<Uuid>> {
        Ok(self.send_owner(key)?.update_id())
    }
    pub(super) fn retain_send_update(
        &mut self,
        key: PendingKey,
        baseline: &update::RecordBinding,
        header: &Conversation,
        turn: &Turn,
        evidence: Option<codeswitch_orchestrator::chat_evidence::AppendChatEvidence>,
    ) -> Result<Uuid> {
        self.activity.before_existing()?;
        let Some(Publication::Send(owner)) = self
            .originals
            .entries
            .get_mut(&key.scope())
            .filter(|owner| owner.key() == key)
        else {
            return Err("The original live Send is unavailable.".into());
        };
        let child = owner.prepare_update(&self.backend, baseline, header, turn, evidence)?;
        self.install_send_child(key, child)
    }
    pub(super) fn send_evidence_identity(
        &mut self,
        key: PendingKey,
    ) -> Result<Option<codeswitch_orchestrator::chat_evidence::ChatEvidenceIdentity>> {
        Ok(self.send_owner(key)?.evidence_identity().cloned())
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn retain_send_effect(
        &mut self,
        key: PendingKey,
        baseline: &update::RecordBinding,
        header: &Conversation,
        turn: &Turn,
        run: &ProjectRunHandle,
        effect: effects::PreparedEffect,
    ) -> Result<Uuid> {
        self.activity.before_existing()?;
        let Some(Publication::Send(owner)) = self
            .originals
            .entries
            .get_mut(&key.scope())
            .filter(|owner| owner.key() == key)
        else {
            return Err("The original live Send is unavailable.".into());
        };
        let child =
            owner.prepare_effect_update(&self.backend, baseline, header, turn, run, effect)?;
        self.install_send_child(key, child)
    }
    pub(super) fn prepare_send_output(&mut self, key: PendingKey) -> Result<()> {
        self.activity.before_existing()?;
        if self.send_owner(key)?.has_output_parser() {
            return Ok(());
        }
        let next = self
            .originals
            .retained_bytes
            .checked_add(output::RESERVE)
            .filter(|n| *n <= MAX_BODY_BYTES)
            .ok_or(INVALID)?;
        let Some(Publication::Send(owner)) = self
            .originals
            .entries
            .get_mut(&key.scope())
            .filter(|owner| owner.key() == key)
        else {
            return Err(INVALID.into());
        };
        if owner.retain_output_parser(&self.backend)? {
            self.originals.retained_bytes = next;
        }
        Ok(())
    }
    pub(super) fn next_send_output(
        &mut self,
        key: PendingKey,
    ) -> Result<(output::Progress, Option<(Uuid, Effect)>)> {
        self.activity.before_existing()?;
        let Some(Publication::Send(owner)) = self
            .originals
            .entries
            .get_mut(&key.scope())
            .filter(|owner| owner.key() == key)
        else {
            return Err(INVALID.into());
        };
        owner.next_output_effect(&self.backend)
    }
    pub(super) fn retain_send_output_effect(
        &mut self,
        key: PendingKey,
        baseline: &update::RecordBinding,
        header: &Conversation,
        turn: &Turn,
        effect: effects::PreparedEffect,
    ) -> Result<Uuid> {
        self.activity.before_existing()?;
        let Some(Publication::Send(owner)) = self
            .originals
            .entries
            .get_mut(&key.scope())
            .filter(|owner| owner.key() == key)
        else {
            return Err(INVALID.into());
        };
        let child = owner.prepare_output_update(&self.backend, baseline, header, turn, effect)?;
        self.install_send_child(key, child)
    }
    fn install_send_child(&mut self, key: PendingKey, child: send::UpdateChild) -> Result<Uuid> {
        self.activity.before_existing()?;
        let next = self
            .originals
            .retained_bytes
            .checked_add(child.bytes())
            .filter(|bytes| *bytes <= MAX_BODY_BYTES)
            .ok_or("The original pending saves reached their shared byte budget.")?;
        // Every child effect remains after original custody and shared capacity.
        let id = self.send_owner(key)?.retain_update(child)?;
        self.originals.retained_bytes = next;
        Ok(id)
    }
    pub(super) fn publish_send_update(
        &mut self,
        chat: &ChatService,
        key: PendingKey,
        child: Uuid,
    ) -> Result<()> {
        self.activity.before_existing()?;
        let Some(Publication::Send(owner)) = self
            .originals
            .entries
            .get_mut(&key.scope())
            .filter(|owner| owner.key() == key)
        else {
            return Err("The original live Send is unavailable.".into());
        };
        owner.publish_update(&self.backend, chat, child)
    }
    pub(super) fn verify_send_update(
        &mut self,
        key: PendingKey,
        child: Uuid,
        entry: &working_set::WorkingEntry,
    ) -> Result<()> {
        self.send_owner(key)?.verify_update(child, entry)
    }
    pub(super) fn complete_send_update(
        &mut self,
        key: PendingKey,
        child: Uuid,
        entry: &working_set::WorkingEntry,
    ) -> Result<()> {
        self.activity.before_existing()?;
        let bytes = self.send_owner(key)?.complete_update(child, entry)?;
        self.originals.retained_bytes -= bytes;
        Ok(())
    }
    pub(super) fn publish(&mut self, key: PendingKey) -> Result<Published> {
        self.activity.before_existing()?;
        let service = &self.backend.service;
        let session = &self.backend.session;
        let blobs = &self.backend.blobs;
        self.originals.attempt(key, |original| match original {
            Publication::Send(_) => Err("Native sends retain their original owner through publication; use the original send advancement.".into()),
            Publication::Append(value) => service
                .publish_ordinary_history_append(session, value)
                .map(Published::Append)
                .map_err(|error| error.to_string()),
            Publication::Update(value) => service
                .publish_ordinary_history_update(session, blobs, value)
                .map(Published::Update)
                .map_err(|error| error.to_string()),
            Publication::Domain(value) => service
                .publish_ordinary_history_domain_update(session, blobs, value)
                .map(Published::Domain)
                .map_err(|error| error.to_string()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn update_recipe(f: &store_fixture::Fixture) -> PreparedOrdinaryHistoryUpdate {
        let backend = &f.chat.backend;
        let codeswitch_storage::ordinary_archive::ArchiveRecordRead::Present(original) = backend
            .service
            .ordinary_history_original_view(
                &backend.session,
                &backend.blobs,
                f.identity.project_id,
                f.identity.conversation_id,
                f.identity.request_id,
            )
            .unwrap()
        else {
            panic!("fixture original must remain available")
        };
        let decoded = decode_conversation(&original.conversation).unwrap();
        let mut header = decoded.decoded().conversation_without_turns().clone();
        header.title = "Same original request, updated title".into();
        header.updated_at += 1;
        update::prepare(
            &backend.service,
            &backend.session,
            &backend.blobs,
            &header,
            f.identity.request_id,
            mutation::TurnUpdate::PreserveOriginal,
        )
        .unwrap()
    }

    #[test]
    fn actual_chat_registry_retains_committed_original_after_lost_ack_and_only_recovers_receipt() {
        let f = store_fixture::Fixture::new();
        let original = update_recipe(&f);
        let publication_id = original.publication_id();
        let mut pending = f.chat.pending_publications.lock().unwrap();
        let key = pending
            .retain(Publication::Update(Box::new(original)))
            .unwrap();
        let service = Arc::clone(&pending.backend.service);
        let session = Arc::clone(&pending.backend.session);
        let blobs = Arc::clone(&pending.backend.blobs);
        let mut committed = None;
        let lost: Result<()> = pending.originals.attempt(key, |recipe| {
            let Publication::Update(original) = recipe else {
                panic!("same original recipe")
            };
            committed = Some(
                service
                    .publish_ordinary_history_update(&session, &blobs, original)
                    .unwrap(),
            );
            Err("The saved result was lost before acknowledgement".into())
        });
        assert!(lost.is_err());
        let Publication::Update(retained) = &pending.originals.entries[&key.scope()] else {
            panic!()
        };
        assert_eq!(retained.publication_id(), publication_id);
        assert!(pending.originals.retained_bytes > 0);
        let Published::Update(recovered) = pending.publish(key).unwrap() else {
            panic!()
        };
        let mut expected = committed.unwrap();
        assert!(!expected.receipt.duplicate);
        expected.receipt.duplicate = true;
        assert_eq!(recovered.publication_id, expected.publication_id);
        assert_eq!(recovered.receipt, expected.receipt);
        assert_eq!(pending.originals.retained_bytes, 0);
        assert!(pending.originals.entries.is_empty());
        assert!(pending.publish(key).is_err());
    }

    #[test]
    fn pending_original_retains_both_application_locks_after_original_backend_is_dropped() {
        use crate::application_lock::ApplicationOwnership;
        use codeswitch_storage::{BackupError, RetainedApplicationLock};
        use std::os::unix::fs::PermissionsExt;
        let f = store_fixture::Fixture::new();
        let recipe = update_recipe(&f);
        let temporary = tempfile::tempdir().unwrap();
        let directory = |name: &str| {
            let path = temporary.path().join(name);
            std::fs::create_dir(&path).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
            path.canonicalize().unwrap()
        };
        let base = directory("base");
        let selected = directory("selected");
        let owners = ApplicationOwnership {
            base: RetainedApplicationLock::acquire(&base).unwrap(),
            selected: Some(RetainedApplicationLock::acquire(&selected).unwrap()),
        };
        let backend = Backend {
            service: Arc::clone(&f.chat.backend.service),
            session: Arc::clone(&f.chat.backend.session),
            blobs: Arc::clone(&f.chat.backend.blobs),
            workspace_root: f.chat.backend.workspace_root.clone(),
            _application_lock: owners.lease().unwrap(),
        };
        let mut pending = PendingPublications::new(&backend).unwrap();
        let key = pending
            .retain(Publication::Update(Box::new(recipe)))
            .unwrap();
        drop(backend);
        drop(owners);
        for path in [&base, &selected] {
            assert!(matches!(
                RetainedApplicationLock::acquire(path),
                Err(BackupError::Busy)
            ));
        }
        let failed: Result<()> = pending
            .originals
            .attempt(key, |_| Err("uncertain save".into()));
        assert!(failed.is_err());
        assert_eq!(pending.originals.entries.len(), 1);
        for path in [&base, &selected] {
            assert!(matches!(
                RetainedApplicationLock::acquire(path),
                Err(BackupError::Busy)
            ));
        }
        drop(pending);
        let _base = RetainedApplicationLock::acquire(&base).unwrap();
        let _selected = RetainedApplicationLock::acquire(&selected).unwrap();
    }

    struct ModelRecipe {
        key: PendingKey,
        bytes: usize,
        attempts: usize,
    }
    impl Recipe for ModelRecipe {
        fn key(&self) -> PendingKey {
            self.key
        }
        fn retained_bytes(&self) -> usize {
            self.bytes
        }
    }
    fn fixture() -> ModelRecipe {
        ModelRecipe {
            key: PendingKey {
                project: Uuid::new_v4(),
                conversation: Uuid::new_v4(),
                request: Uuid::new_v4(),
                attempt: Uuid::new_v4(),
            },
            bytes: 4096,
            attempts: 0,
        }
    }
    #[test]
    fn lost_reply_retains_the_same_recipe_and_recovery_removes_it_only_after_success() {
        let mut ledger = Ledger::default();
        let key = ledger.retain(fixture()).unwrap();
        let result: Result<()> = ledger.attempt(key, |value| {
            value.attempts += 1;
            Err("lost reply".into())
        });
        assert!(result.is_err());
        assert_eq!(ledger.retained_bytes, 4096);
        assert_eq!(ledger.entries[&key.scope()].attempts, 1);
        ledger
            .attempt(key, |value| {
                assert_eq!(value.attempts, 1);
                value.attempts += 1;
                Ok(())
            })
            .unwrap();
        assert_eq!(ledger.retained_bytes, 0);
        assert!(ledger.entries.is_empty());
        assert!(ledger
            .attempt(key, |_| -> Result<()> {
                panic!("removed original cannot run")
            })
            .is_err());
    }
    #[test]
    fn newer_attempt_cannot_be_operated_by_an_old_key_or_replace_an_uncertain_one() {
        let mut ledger = Ledger::default();
        let old = ledger.retain(fixture()).unwrap();
        let mut next = fixture();
        next.key = PendingKey {
            attempt: Uuid::new_v4(),
            ..old
        };
        assert!(ledger.retain(next).is_err());
        ledger.attempt(old, |_| Ok(())).unwrap();
        let mut next = fixture();
        next.key = PendingKey {
            attempt: Uuid::new_v4(),
            ..old
        };
        let current = ledger.retain(next).unwrap();
        assert!(ledger
            .attempt(old, |_| -> Result<()> {
                panic!("old key cannot use new original")
            })
            .is_err());
        assert_eq!(ledger.entries[&current.scope()].attempts, 0);
    }
    #[test]
    fn byte_and_entry_limits_refuse_before_any_operation_and_never_evict() {
        let mut ledger = Ledger::default();
        for _ in 0..MAX_PENDING {
            ledger.retain(fixture()).unwrap();
        }
        assert!(ledger.retain(fixture()).is_err());
        assert_eq!(ledger.entries.len(), MAX_PENDING);
        assert_eq!(ledger.retained_bytes, MAX_PENDING * 4096);
        let mut ledger = Ledger::default();
        let mut full = fixture();
        full.bytes = MAX_BODY_BYTES;
        let key = ledger.retain(full).unwrap();
        assert!(ledger.retain(fixture()).is_err());
        assert!(ledger.entries.contains_key(&key.scope()));
        assert_eq!(ledger.retained_bytes, MAX_BODY_BYTES);
    }
    #[test]
    fn a_new_process_registry_has_no_live_recipe_from_a_retained_uuid() {
        let key = fixture().key;
        let mut restarted: Ledger<ModelRecipe> = Ledger::default();
        assert!(restarted
            .attempt(key, |_| -> Result<()> {
                panic!("saved UUID is not live authority")
            })
            .is_err());
    }
}

#[cfg(test)]
#[path = "direct_chat_archive_send_tests.rs"]
mod send_tests;
