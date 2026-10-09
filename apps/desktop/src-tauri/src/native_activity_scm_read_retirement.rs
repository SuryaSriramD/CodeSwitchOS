//! Retirement is confined to successful fixed process-free IPC reads. Mutation
//! originals and unresolved read owners never pass this boundary.
use super::*;

fn count(inner: &Inner) -> usize {
    inner
        .entries
        .keys()
        .filter(|(family, _)| *family == Family::ScmRead)
        .count()
}

pub(super) fn admission_available(inner: &Inner) -> bool {
    let count = count(inner);
    count < ORDINARY
        || (count == ORDINARY && inner.scm_reads.values().any(|task| task.reusable(inner)))
}

fn consumed(task: &Task, slot: &Slot) -> bool {
    slot.attempted
        && slot.released
        && slot.returned
        && slot.taken
        && slot.reply.is_none()
        && slot.waiter.is_none()
        && slot.published.is_none()
        && slot.consumed.as_ref().is_some_and(|proof| {
            proof.original == task.original && proof.generation == task.generation
        })
        && !task.cancelled.load(Ordering::Acquire)
}

impl Task {
    // Called under activity only. Do not wait for the opposite slot -> activity
    // order. is_finished merely reserves the cleanup worker; only join retires.
    pub(super) fn reusable(&self, inner: &Inner) -> bool {
        if self.exact(inner).is_err()
            || inner
                .entries
                .get(&(Family::ScmRead, self.original))
                .is_none_or(|entry| entry.state != State::ReturnedRecoveryRequired)
        {
            return false;
        }
        let Ok(slot) = self.slot.try_lock() else {
            return false;
        };
        consumed(self, &slot)
            && !slot.joining
            && slot.joined != Some(false)
            && (slot.joined == Some(true)
                || slot.handle.as_ref().is_some_and(JoinHandle::is_finished))
    }

    // Runs on the new retained worker, never the async IPC executor. The eighth
    // owner has no permission to read until an actual predecessor was removed.
    pub(super) fn join_predecessors(&self) -> Result<()> {
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let predecessors = {
            let inner = owner.lock()?;
            self.exact(&inner)?;
            inner
                .scm_reads
                .values()
                .filter(|task| !std::ptr::eq(task.as_ref(), self) && task.reusable(&inner))
                .cloned()
                .collect::<Vec<_>>()
        };
        for prior in predecessors {
            if prior.retired.load(Ordering::Acquire) {
                continue;
            }
            if let Err(error) = prior.observe(true) {
                if prior.retired.load(Ordering::Acquire) {
                    continue;
                }
                return Err(error);
            }
            prior.retire_success()?;
        }
        let inner = owner.lock()?;
        self.exact(&inner)?;
        if count(&inner) > ORDINARY {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }

    pub(super) fn retire_success(&self) -> Result<bool> {
        let slot = self.slot.try_lock().map_err(|_| UNAVAILABLE)?;
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        if self.retired.load(Ordering::Acquire) {
            return Ok(false);
        }
        self.exact(&inner)?;
        if !consumed(self, &slot)
            || slot.joining
            || slot.joined != Some(true)
            || slot.handle.is_some()
            || !self.resources_shed.load(Ordering::Acquire)
        {
            return Ok(false);
        }
        let key = (Family::ScmRead, self.original);
        if inner
            .entries
            .get(&key)
            .is_none_or(|entry| entry.state != State::ReturnedRecoveryRequired)
            || inner.resources.contains_key(&key)
            || self
                .resources
                .try_lock()
                .map_err(|_| UNAVAILABLE)?
                .is_some()
        {
            return Err(UNAVAILABLE.into());
        }
        let retired = inner.scm_reads_retired.checked_add(1).ok_or(UNAVAILABLE)?;
        next(&mut inner)?;
        // Exact membership/generation were authenticated above. No caller can
        // select this family's original UUID or recreate an old ticket.
        let removed = inner.scm_reads.remove(&self.original).ok_or(UNAVAILABLE)?;
        if inner.entries.remove(&key).is_none() {
            inner.scm_reads.insert(self.original, removed);
            return Err(UNAVAILABLE.into());
        }
        inner.scm_reads_retired = retired;
        inner.scm_reads_latest_retired_generation = inner
            .scm_reads_latest_retired_generation
            .max(self.generation);
        self.retired.store(true, Ordering::Release);
        drop(inner);
        drop(slot);
        drop(removed);
        Ok(true)
    }
}
