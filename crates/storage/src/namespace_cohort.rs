//! Closed multi-selection currentness. Original proofs remain per selection;
//! one actual retained cohort shares only each physical row's authentication.
use super::*;
use rusqlite::Transaction;

pub(super) struct CohortSources {
    selections: Vec<NativeNamespaceSelection>,
    candidates: Vec<Option<namespace::Binding>>,
    census: namespace::Cohort,
    complete: bool,
    interrupted: bool,
}
impl CohortSources {
    pub(super) fn progress(&self) -> NativeNamespaceCurrentProgress {
        NativeNamespaceCurrentProgress {
            complete: self.complete && !self.interrupted,
            interrupted: self.interrupted,
            original_records: self.census.original_records(),
            physical_rows: self.census.physical_rows(),
        }
    }
    pub(super) fn cut(&self) -> RangeCut {
        self.census.cut()
    }
    pub(super) fn selections(&self) -> &[NativeNamespaceSelection] {
        &self.selections
    }
}
fn closed(selections: &[NativeNamespaceSelection]) -> bool {
    if !(2..=4).contains(&selections.len()) {
        return false;
    }
    let count =
        |f: fn(&NativeNamespaceSelection) -> bool| selections.iter().filter(|s| f(s)).count();
    let providers = count(|s| matches!(s, NativeNamespaceSelection::ProviderConnections));
    let admission = count(|s| matches!(s, NativeNamespaceSelection::Admission));
    let active = count(|s| matches!(s, NativeNamespaceSelection::DesktopActiveProject));
    let catalog = count(|s| matches!(s, NativeNamespaceSelection::DesktopProjectCatalog));
    let archives = count(|s| matches!(s, NativeNamespaceSelection::DesktopProjectArchive { .. }));
    let lifecycles = count(|s| matches!(s, NativeNamespaceSelection::ProjectLifecycle { .. }));
    (selections.len() == 2 && ((providers == 1 && admission == 1) || (active == 1 && catalog == 1)))
        || ((1..=2).contains(&archives)
            && (1..=2).contains(&lifecycles)
            && archives + lifecycles == selections.len())
}
pub(super) fn capture_cohort_in(
    tx: &Transaction<'_>,
    key: &[u8; 32],
    selections: &[NativeNamespaceSelection],
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<CohortSources> {
    if !closed(selections) {
        return Err(Error::InvalidInput);
    }
    charge(
        selections
            .len()
            .checked_mul(4096)
            .ok_or(Error::InvalidInput)?,
    )?;
    let mut keys = Vec::with_capacity(selections.len());
    let mut candidates = Vec::with_capacity(selections.len());
    for selection in selections {
        let selected = selection.selected()?;
        let bootstrap = selection.bootstrap()?;
        if keys.iter().any(|(known, _)| known == &selected) {
            return Err(Error::InvalidInput);
        }
        candidates.push(candidate(tx, key, selection, charge)?.map(|(_, binding)| binding));
        keys.push((selected, bootstrap));
    }
    let census = namespace::Cohort::capture(tx, key, &keys, charge)?;
    charge(0)?;
    Ok(CohortSources {
        selections: selections.to_vec(),
        candidates,
        census,
        complete: false,
        interrupted: false,
    })
}
fn validate_members(
    tx: &Transaction<'_>,
    key: &[u8; 32],
    sources: &CohortSources,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Vec<Option<Projection>>> {
    if !sources.census.complete()?
        || sources.census.len() != sources.selections.len()
        || sources.candidates.len() != sources.selections.len()
    {
        return Err(Error::IntegrityFailed);
    }
    charge(
        sources
            .selections
            .len()
            .checked_mul(1024)
            .ok_or(Error::InvalidInput)?,
    )?;
    let mut result = Vec::with_capacity(sources.selections.len());
    for (index, selection) in sources.selections.iter().enumerate() {
        let actual = candidate(tx, key, selection, charge)?;
        let binding = actual.as_ref().map(|(_, binding)| binding);
        let scan = sources.census.member(index)?;
        if binding != sources.candidates[index].as_ref()
            || scan.latest() != binding
            || (actual.is_none() && scan.namespace_writes() != 0)
        {
            return Err(Error::IntegrityFailed);
        }
        result.push(actual.map(|(projection, _)| projection));
        charge(0)?;
    }
    charge(0)?;
    Ok(result)
}
pub(super) fn advance_cohort_in(
    tx: &Transaction<'_>,
    key: &[u8; 32],
    sources: &mut CohortSources,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    if sources.complete || sources.interrupted {
        return Err(Error::InvalidInput);
    }
    sources.interrupted = true;
    sources.census.advance(tx, key, charge)?;
    let complete = sources.census.complete()?;
    if complete {
        validate_members(tx, key, sources, charge)?;
    }
    charge(0)?;
    sources.complete = complete;
    sources.interrupted = false;
    Ok(())
}
pub(super) fn read_cohort_in(
    tx: &Transaction<'_>,
    key: &[u8; 32],
    sources: &CohortSources,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Vec<Option<Projection>>> {
    if !sources.progress().complete {
        return Err(Error::RequestClaimArchiveUnavailable);
    }
    validate_members(tx, key, sources, charge)
}
impl Store {
    /// Last fallible step after the caller's read-TX commit, stamp and guard
    /// checks, while its actual Store connection lock remains held. This is
    /// read-only currentness evidence, independent of later upper Stop refusal.
    pub(super) fn publish_completed_cohort_current(
        &self,
        c: &Connection,
        expected_stamp: (u64, u64),
        sources: &CohortSources,
        charge: &mut impl FnMut(usize) -> Result<()>,
    ) -> Result<()> {
        if !sources.progress().complete
            || !sources.census.complete()?
            || stamp(c)? != expected_stamp
        {
            return Err(Error::IntegrityFailed);
        }
        // The existing cache has at most 64 entries; account for its staged
        // immutable copy and bounded fanout before allocating either.
        charge(
            (MAX_CACHED + sources.selections.len())
                .checked_mul(4096)
                .ok_or(Error::InvalidInput)?,
        )?;
        let mut cache = self
            .namespace_current
            .lock()
            .map_err(|_| Error::LockPoisoned)?;
        let cut = sources.cut();
        let mut next = if cache.stamp == Some(expected_stamp) {
            if cache.cut.as_ref() != Some(&cut) {
                if cache.cut.is_some()
                    || !cache.entries.is_empty()
                    || !cache.lifecycle_absent.is_empty()
                {
                    return Err(Error::IntegrityFailed);
                }
                Cache::default()
            } else {
                Cache {
                    stamp: cache.stamp,
                    cut: cache.cut.clone(),
                    entries: cache.entries.clone(),
                    lifecycle_absent: cache.lifecycle_absent.clone(),
                }
            }
        } else {
            Cache::default()
        };
        let mut updates = Vec::new();
        for (selection, candidate) in sources.selections.iter().zip(&sources.candidates) {
            match selection {
                NativeNamespaceSelection::Admission
                | NativeNamespaceSelection::ProviderConnections => {
                    if candidate.is_none() {
                        return Err(Error::RequestClaimArchiveUnavailable);
                    }
                }
                NativeNamespaceSelection::ProjectLifecycle { .. } => {}
                _ => continue,
            }
            let selected = selection.selected()?;
            let bootstrap = selection.bootstrap()?;
            // Contradictory evidence at the same cut is never repaired by a
            // newly prepared source or converted to absence.
            match (
                candidate,
                next.entries.get(&selected),
                next.lifecycle_absent.get(&selected),
            ) {
                (Some(actual), Some(known), None) if actual == known => {}
                (None, None, Some(known)) if known == &bootstrap => {}
                (_, None, None) => {}
                _ => return Err(Error::IntegrityFailed),
            }
            updates.push((selected, bootstrap, candidate.clone()));
        }
        if updates.is_empty() {
            charge(0)?;
            return Ok(());
        }
        let protected: std::collections::BTreeSet<_> =
            updates.iter().map(|(key, _, _)| key.clone()).collect();
        for (selected, _, _) in &updates {
            next.entries.remove(selected);
            next.lifecycle_absent.remove(selected);
        }
        while next.entries.len() + next.lifecycle_absent.len() + updates.len() > MAX_CACHED {
            if let Some(key) = next
                .lifecycle_absent
                .keys()
                .find(|key| !protected.contains(*key))
                .cloned()
            {
                next.lifecycle_absent.remove(&key);
            } else {
                let key = next
                    .entries
                    .keys()
                    .find(|key| {
                        key.as_str() != "execution.admission.v1" && !protected.contains(*key)
                    })
                    .or_else(|| next.entries.keys().find(|key| !protected.contains(*key)))
                    .cloned()
                    .ok_or(Error::RequestClaimArchiveUnavailable)?;
                next.entries.remove(&key);
            }
        }
        for (selected, bootstrap, candidate) in updates {
            match candidate {
                Some(binding) => {
                    next.entries.insert(selected, binding);
                }
                None => {
                    next.lifecycle_absent.insert(selected, bootstrap);
                }
            }
        }
        next.stamp = Some(expected_stamp);
        next.cut = Some(cut);
        if stamp(c)? != expected_stamp {
            return Err(Error::IntegrityFailed);
        }
        charge(0)?;
        *cache = next;
        Ok(())
    }
}

/// Actual in-memory custody for the fixed Provider + Admission pair.
pub struct NativeProviderAdmissionCurrent {
    instance: Uuid,
    stamp: (u64, u64),
    sources: CohortSources,
    interrupted: bool,
}
impl NativeProviderAdmissionCurrent {
    pub fn progress(&self) -> NativeNamespaceCurrentProgress {
        let mut progress = self.sources.progress();
        progress.interrupted |= self.interrupted;
        progress.complete &= !self.interrupted;
        progress
    }
}
pub struct NativeProviderAdmissionRead {
    pub provider_connections: Projection,
    pub admission: Projection,
}
impl Store {
    pub fn prepare_native_provider_admission_current_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
    ) -> Result<Option<NativeProviderAdmissionCurrent>> {
        self.validate_dispatch_guard(gate)?;
        let mut c = self.lock()?;
        let before = stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = Budget::new();
        let sources = capture_cohort_in(
            &tx,
            &self.key,
            &[
                NativeNamespaceSelection::ProviderConnections,
                NativeNamespaceSelection::Admission,
            ],
            &mut |n| budget.charge(n),
        )?;
        // Preserve the standalone missing-candidate corruption distinction:
        // disappearance of an already cached selected head is not plain None.
        {
            let mut cache = self
                .namespace_current
                .lock()
                .map_err(|_| Error::LockPoisoned)?;
            for (selection, actual) in sources.selections.iter().zip(&sources.candidates) {
                let selected = selection.selected()?;
                if actual.is_none() && cache.entries.contains_key(&selected) {
                    cache.invalidate();
                    return Err(Error::IntegrityFailed);
                }
            }
            if cache.stamp.is_some_and(|known| known != before) {
                cache.invalidate();
            }
            for (selection, actual) in sources.selections.iter().zip(&sources.candidates) {
                let selected = selection.selected()?;
                if let Some(known) = cache.entries.get(&selected) {
                    if cache.stamp != Some(before) || actual.as_ref() != Some(known) {
                        cache.invalidate();
                        return Err(Error::IntegrityFailed);
                    }
                }
                if cache.lifecycle_absent.contains_key(&selected) {
                    cache.invalidate();
                    return Err(Error::IntegrityFailed);
                }
            }
        }
        let present = sources.candidates.iter().all(Option::is_some);
        budget.charge(0)?;
        tx.commit()?;
        if stamp(&c)? != before {
            return Err(Error::IntegrityFailed);
        }
        self.validate_dispatch_guard(gate)?;
        if !present {
            return Ok(None);
        }
        Ok(Some(NativeProviderAdmissionCurrent {
            instance: self.archive_instance,
            stamp: before,
            sources,
            interrupted: false,
        }))
    }
    pub fn advance_native_provider_admission_current_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        owner: &mut NativeProviderAdmissionCurrent,
    ) -> Result<NativeNamespaceCurrentProgress> {
        self.validate_dispatch_guard(gate)?;
        if owner.instance != self.archive_instance
            || owner.interrupted
            || owner.sources.progress().complete
        {
            return Err(Error::InvalidInput);
        }
        owner.interrupted = true;
        let mut c = self.lock()?;
        if stamp(&c)? != owner.stamp {
            return Err(Error::IntegrityFailed);
        }
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = Budget::new();
        advance_cohort_in(&tx, &self.key, &mut owner.sources, &mut |n| {
            budget.charge(n)
        })?;
        budget.charge(0)?;
        tx.commit()?;
        if stamp(&c)? != owner.stamp {
            return Err(Error::IntegrityFailed);
        }
        self.validate_dispatch_guard(gate)?;
        if owner.sources.progress().complete {
            self.publish_completed_cohort_current(&c, owner.stamp, &owner.sources, &mut |n| {
                budget.charge(n)
            })?;
        }
        owner.interrupted = false;
        Ok(owner.progress())
    }
    pub fn read_native_provider_admission_current_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        owner: &NativeProviderAdmissionCurrent,
    ) -> Result<NativeProviderAdmissionRead> {
        self.validate_dispatch_guard(gate)?;
        if owner.instance != self.archive_instance || !owner.progress().complete {
            return Err(Error::InvalidInput);
        }
        let mut c = self.lock()?;
        if stamp(&c)? != owner.stamp {
            return Err(Error::IntegrityFailed);
        }
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = Budget::new();
        let mut values = read_cohort_in(&tx, &self.key, &owner.sources, &mut |n| budget.charge(n))?;
        // Retain the existing current-cache requirement, not just a historical
        // matching body, while refusing to rebind this exact original owner.
        for selection in owner.sources.selections() {
            self.require_native_namespace_current_in(&tx, selection.clone(), &mut |n| {
                budget.charge(n)
            })?;
        }
        let admission = values.pop().flatten().ok_or(Error::IntegrityFailed)?;
        let provider_connections = values.pop().flatten().ok_or(Error::IntegrityFailed)?;
        budget.charge(0)?;
        tx.commit()?;
        if stamp(&c)? != owner.stamp {
            return Err(Error::IntegrityFailed);
        }
        self.validate_dispatch_guard(gate)?;
        Ok(NativeProviderAdmissionRead {
            provider_connections,
            admission,
        })
    }
}

#[cfg(test)]
#[path = "namespace_cohort_tests.rs"]
mod tests;
