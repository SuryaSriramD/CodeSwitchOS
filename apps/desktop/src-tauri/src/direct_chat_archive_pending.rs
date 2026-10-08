//! Original live publication recipes remain owned across lost replies. This
//! registry is held by ChatService alongside its application-lock custody; it
//! starts empty after restart and cannot recover execution from serialized IDs.
use super::*;
use codeswitch_orchestrator::ordinary_history::{
    PreparedOrdinaryHistoryAppend, PreparedOrdinaryHistoryUpdate,
};
use codeswitch_storage::{
    ordinary_archive::{ArchivePublicationReceipt, RequestIdentity},
    BlobStore, RequestClaimCommit,
};

const MAX_PENDING: usize = 16;
const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct PendingKey {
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
    Append(Box<PreparedOrdinaryHistoryAppend>),
    Update(Box<PreparedOrdinaryHistoryUpdate>),
}
pub(super) enum Published {
    Append(RequestClaimCommit),
    Update(ArchivePublicationReceipt),
}
trait Recipe {
    fn key(&self) -> PendingKey;
    fn retained_bytes(&self) -> usize;
}
impl Recipe for Publication {
    fn key(&self) -> PendingKey {
        match self {
            Self::Append(value) => {
                PendingKey::from_original(value.identity(), value.identity().request_id)
            }
            Self::Update(value) => {
                PendingKey::from_original(value.identity(), value.publication_id())
            }
        }
    }
    fn retained_bytes(&self) -> usize {
        match self {
            Self::Append(value) => value.retained_body_bytes(),
            Self::Update(value) => value.retained_body_bytes(),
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
#[derive(Default)]
pub(super) struct PendingPublications {
    originals: Ledger<Publication>,
}
impl PendingPublications {
    pub(super) fn retain(&mut self, publication: Publication) -> Result<PendingKey> {
        self.originals.retain(publication)
    }
    pub(super) fn publish(
        &mut self,
        service: &CoordinatorService,
        session: &CoreSession,
        blobs: &BlobStore,
        key: PendingKey,
    ) -> Result<Published> {
        self.originals.attempt(key, |original| match original {
            Publication::Append(value) => service
                .publish_ordinary_history_append(session, value)
                .map(Published::Append)
                .map_err(|error| error.to_string()),
            Publication::Update(value) => service
                .publish_ordinary_history_update(session, blobs, value)
                .map(Published::Update)
                .map_err(|error| error.to_string()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
