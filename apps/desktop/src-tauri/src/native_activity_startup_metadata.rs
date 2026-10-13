//! The actual first unpublished startup only. Monotonic native admission history
//! and original running thread custody are required; an empty ledger is not a
//! quiescence proof. Historical Store effects are checked independently below.
use super::*;
use crate::startup_resources::UnpublishedStartupBorrow;

pub(crate) struct MetadataExclusion<'a> {
    task: Arc<Task>,
    owner: Arc<NativeActivity>,
    capture: Uuid,
    generation: u64,
    _unpublished: &'a UnpublishedStartupBorrow<'a>,
}
impl Link {
    pub(crate) fn capture_metadata<'a>(
        &self,
        control: &StartupControl,
        unpublished: &'a UnpublishedStartupBorrow<'a>,
    ) -> Result<MetadataExclusion<'a>> {
        let task = self.task.upgrade().ok_or(UNAVAILABLE)?;
        if !task.control.same_original(control) {
            return Err(UNAVAILABLE.into());
        }
        let state = task.state.lock().map_err(|_| UNAVAILABLE)?;
        running_original(&task, &state)?;
        let owner = task.activity.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        task.exact(&inner)?;
        if state.metadata_genesis != Some(inner.generation)
            || inner.capture.is_some()
            || inner.entries.len() != 1
            || inner.startup_workers.len() != 1
            || !inner.resources.is_empty()
        {
            return Err(UNAVAILABLE.into());
        }
        let capture = Uuid::new_v4();
        let generation = next(&mut inner)?;
        inner.capture = Some(capture);
        drop(inner);
        drop(state);
        Ok(MetadataExclusion {
            task,
            owner,
            capture,
            generation,
            _unpublished: unpublished,
        })
    }
}
fn running_original(task: &Task, state: &TaskState) -> Result<()> {
    if !state.attached
        || state.joined.is_some()
        || state.joining
        || state.returned.is_some()
        || state.resources.is_some()
        || state.metadata_genesis.is_none()
        || task.native_join.load(Ordering::Acquire) != 0
        || !state
            .handle
            .as_ref()
            .is_some_and(|h| !h.is_finished() && h.thread().id() == std::thread::current().id())
    {
        return Err(UNAVAILABLE.into());
    }
    Ok(())
}
impl MetadataExclusion<'_> {
    pub(crate) fn revalidate(&self) -> Result<()> {
        let state = self.task.state.lock().map_err(|_| UNAVAILABLE)?;
        running_original(&self.task, &state)?;
        let inner = self.owner.lock()?;
        self.task.exact(&inner)?;
        if inner.capture != Some(self.capture)
            || inner.generation != self.generation
            || inner.entries.len() != 1
            || inner.startup_workers.len() != 1
            || !inner.resources.is_empty()
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    /// Explicitly close this synchronous backup scope after its original source
    /// is dropped. Unknown custody or a panic leaves admission closed.
    pub(crate) fn finish(self) -> Result<()> {
        let state = self.task.state.lock().map_err(|_| UNAVAILABLE)?;
        running_original(&self.task, &state)?;
        let mut inner = self.owner.lock()?;
        self.task.exact(&inner)?;
        if inner.capture != Some(self.capture) || inner.generation != self.generation {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        inner.capture = None;
        Ok(())
    }
}
