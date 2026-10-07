//! Live native originals only. Unresolved outcomes are retained, never evicted.
use super::*;
use std::collections::BTreeMap;
use std::sync::{MutexGuard, OnceLock};

const MAX_OWNERS: usize = 64;
enum Entry {
    Running,
    Completion(Box<SourceControlCompletion>),
}
#[derive(Default)]
pub(super) struct Owners {
    entries: BTreeMap<Uuid, Entry>,
}
pub(super) type Registry = Arc<Mutex<Owners>>;
static LIVE: OnceLock<Registry> = OnceLock::new();
pub(super) fn registry() -> Registry {
    Arc::clone(LIVE.get_or_init(|| Arc::new(Mutex::new(Owners::default()))))
}
fn locked(registry: &Registry) -> MutexGuard<'_, Owners> {
    // Poison is not permission to discard a retained original observation.
    registry.lock().unwrap_or_else(|poison| poison.into_inner())
}
pub(super) enum Admission {
    Existing,
    Full,
    New(LiveOwner),
}
pub(super) struct LiveOwner {
    id: Uuid,
    registry: Registry,
}
impl Drop for LiveOwner {
    fn drop(&mut self) {
        let mut owners = locked(&self.registry);
        if matches!(owners.entries.get(&self.id), Some(Entry::Running)) {
            owners.entries.remove(&self.id);
        }
    }
}
pub(super) fn admit(registry: &Registry, id: Uuid) -> Admission {
    let mut owners = locked(registry);
    if owners.entries.contains_key(&id) {
        return Admission::Existing;
    }
    if owners.entries.len() >= MAX_OWNERS {
        return Admission::Full;
    }
    owners.entries.insert(id, Entry::Running);
    Admission::New(LiveOwner {
        id,
        registry: Arc::clone(registry),
    })
}
impl LiveOwner {
    pub(super) fn complete(
        &self,
        completion: SourceControlCompletion,
        persist: impl FnOnce(&SourceControlCompletion) -> Result<ScmOperation, String>,
    ) -> Result<ScmOperation, String> {
        let mut owners = locked(&self.registry);
        if completion.request_id() != self.id
            || !matches!(owners.entries.get(&self.id), Some(Entry::Running))
        {
            return Err("Original Git owner changed; recovery is required".into());
        }
        owners
            .entries
            .insert(self.id, Entry::Completion(Box::new(completion)));
        let Some(Entry::Completion(completion)) = owners.entries.get(&self.id) else {
            unreachable!("the original observation was just retained")
        };
        // Only Store work occurs here. Git/process execution never holds this lock.
        let result = persist(completion)?;
        owners.entries.remove(&self.id);
        Ok(result)
    }
}
/// Hold exclusion through no-owner settlement, or retry the retained completion.
/// An error leaves the original observation present for a later exact poll.
pub(super) fn inspect(
    registry: &Registry,
    id: Uuid,
    persist: impl FnOnce(&SourceControlCompletion) -> Result<ScmOperation, String>,
    absent: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    let mut owners = locked(registry);
    match owners.entries.get(&id) {
        Some(Entry::Running) => Ok(false),
        Some(Entry::Completion(completion)) => {
            persist(completion)?;
            owners.entries.remove(&id);
            Ok(true)
        }
        None => {
            absent()?;
            Ok(true)
        }
    }
}

#[cfg(test)]
pub(super) fn contains(registry: &Registry, id: Uuid) -> bool {
    locked(registry).entries.contains_key(&id)
}

#[cfg(test)]
pub(super) fn capacity() -> usize {
    MAX_OWNERS
}
