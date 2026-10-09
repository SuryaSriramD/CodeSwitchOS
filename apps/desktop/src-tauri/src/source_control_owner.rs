//! Live native originals only. Unresolved outcomes are retained, never evicted.
use super::*;
use std::collections::BTreeMap;
use std::sync::{MutexGuard, OnceLock, Weak};

const MAX_OWNERS: usize = 64;
enum Entry {
    Running(Option<workbench::Original>),
    Completion {
        completion: Arc<SourceControlCompletion>,
        activity: Option<workbench::Original>,
    },
}
#[derive(Default)]
pub(crate) struct Owners {
    entries: BTreeMap<Uuid, Entry>,
}
pub(crate) type Registry = Arc<Mutex<Owners>>;
static LIVE: OnceLock<Registry> = OnceLock::new();
pub(crate) fn registry() -> Registry {
    Arc::clone(LIVE.get_or_init(|| Arc::new(Mutex::new(Owners::default()))))
}
fn locked(registry: &Registry) -> MutexGuard<'_, Owners> {
    // Poison is not permission to discard a retained original observation.
    registry.lock().unwrap_or_else(|poison| poison.into_inner())
}
pub(crate) enum Admission {
    Existing,
    Full,
    New(LiveOwner),
}
pub(crate) struct LiveOwner {
    id: Uuid,
    registry: Weak<Mutex<Owners>>,
}
impl Drop for LiveOwner {
    fn drop(&mut self) {
        let Some(registry) = self.registry.upgrade() else {
            return;
        };
        let mut owners = locked(&registry);
        if matches!(owners.entries.get(&self.id), Some(Entry::Running(_))) {
            owners.entries.remove(&self.id);
        }
    }
}
pub(crate) fn admit(registry: &Registry, id: Uuid) -> Admission {
    let mut owners = locked(registry);
    if owners.entries.contains_key(&id) {
        return Admission::Existing;
    }
    if owners.entries.len() >= MAX_OWNERS {
        return Admission::Full;
    }
    owners.entries.insert(id, Entry::Running(None));
    Admission::New(LiveOwner {
        id,
        registry: Arc::downgrade(registry),
    })
}
impl LiveOwner {
    pub(crate) fn attach_activity(&self, activity: workbench::Original) -> Result<(), String> {
        if activity.id() != self.id {
            return Err("Git activity identity changed".into());
        }
        let registry = self
            .registry
            .upgrade()
            .ok_or("Original Git registry was lost")?;
        let mut owners = locked(&registry);
        let Some(Entry::Running(slot)) = owners.entries.get_mut(&self.id) else {
            return Err("Original Git owner changed".into());
        };
        if slot.is_some() {
            return Err("Original Git activity is already bound".into());
        }
        *slot = Some(activity);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn complete(
        &self,
        completion: SourceControlCompletion,
        persist: impl FnOnce(&SourceControlCompletion) -> Result<ScmOperation, String>,
    ) -> Result<ScmOperation, String> {
        self.complete_shared(Arc::new(completion), persist)
    }
    /// Retry only this exact retained completion allocation. Map absence never
    /// creates work or releases an owner; the original receipt is authenticated.
    pub(crate) fn retry_shared(
        &self,
        completion: &Arc<SourceControlCompletion>,
        persist: impl FnOnce(&SourceControlCompletion) -> Result<ScmOperation, String>,
    ) -> Result<ScmOperation, String> {
        let registry = self
            .registry
            .upgrade()
            .ok_or("Original Git registry was lost")?;
        let mut owners = locked(&registry);
        match owners.entries.get(&self.id) {
            Some(Entry::Completion {
                completion: retained,
                ..
            }) if Arc::ptr_eq(retained, completion) => {}
            None => {} // Already saved; only exact retained receipt replay below.
            _ => return Err("Original Git completion allocation changed".into()),
        }
        let result = persist(completion)?;
        acknowledge_completion(&mut owners, self.id)?;
        Ok(result)
    }
    pub(crate) fn complete_shared(
        &self,
        completion: Arc<SourceControlCompletion>,
        persist: impl FnOnce(&SourceControlCompletion) -> Result<ScmOperation, String>,
    ) -> Result<ScmOperation, String> {
        let registry = self
            .registry
            .upgrade()
            .ok_or("Original Git registry was lost")?;
        let mut owners = locked(&registry);
        if completion.request_id() != self.id
            || !matches!(owners.entries.get(&self.id), Some(Entry::Running(_)))
        {
            return Err("Original Git owner changed; recovery is required".into());
        }
        let Some(Entry::Running(activity)) = owners.entries.remove(&self.id) else {
            unreachable!()
        };
        owners.entries.insert(
            self.id,
            Entry::Completion {
                completion,
                activity,
            },
        );
        let Some(Entry::Completion { completion, .. }) = owners.entries.get(&self.id) else {
            unreachable!("the original observation was just retained")
        };
        // Only Store work occurs here. Git/process execution never holds this lock.
        let result = persist(completion)?;
        acknowledge_completion(&mut owners, self.id)?;
        Ok(result)
    }
}
// Keep the full original completion and activity until acknowledgement succeeds.
// Persistence may already be durable when bookkeeping fails; that is recovery,
// never permission to discard the owner or stage a new mutation.
fn acknowledge_completion(owners: &mut Owners, id: Uuid) -> Result<(), String> {
    match owners.entries.get_mut(&id) {
        Some(Entry::Completion {
            activity: Some(activity),
            ..
        }) => activity.acknowledge_scm_return()?,
        Some(Entry::Completion { activity: None, .. }) | None => {}
        Some(Entry::Running(_)) => return Err("Original Git completion changed".into()),
    }
    owners.entries.remove(&id);
    Ok(())
}
/// Hold exclusion through no-owner settlement, or retry the retained completion.
/// An error leaves the original observation present for a later exact poll.
pub(crate) fn inspect(
    registry: &Registry,
    id: Uuid,
    persist: impl FnOnce(&SourceControlCompletion) -> Result<ScmOperation, String>,
    absent: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    let mut owners = locked(registry);
    match owners.entries.get(&id) {
        Some(Entry::Running(_)) => Ok(false),
        Some(Entry::Completion { completion, .. }) => {
            persist(completion)?;
            acknowledge_completion(&mut owners, id)?;
            Ok(true)
        }
        None => {
            absent()?;
            Ok(true)
        }
    }
}

#[cfg(test)]
pub(crate) fn contains(registry: &Registry, id: Uuid) -> bool {
    locked(registry).entries.contains_key(&id)
}

#[cfg(test)]
pub(crate) fn capacity() -> usize {
    MAX_OWNERS
}

/// Borrow exact original resources only; no token/work/child can be reconstructed.
pub(crate) fn resources(
    registry: &Registry,
    id: Uuid,
) -> Option<Arc<crate::native_activity::resources::Resources>> {
    let owners = locked(registry);
    match owners.entries.get(&id)? {
        Entry::Running(activity) | Entry::Completion { activity, .. } => {
            activity.as_ref().map(|a| Arc::clone(a.resources()))
        }
    }
}
