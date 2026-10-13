//! Read-only lifecycle state under an actual completed native source cut.
//! No initializer, producer, project-existence or deletion capability is issued.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NativeProjectLifecycleState {
    Active,
    Deleting,
    Deleted,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    schema_version: u32,
    project_id: Uuid,
    generation: u64,
    state: NativeProjectLifecycleState,
}
/// An observation, not a reusable authorization. Consumers must recheck through
/// the actual Store connection/guard at their own atomic boundary.
#[derive(Debug, PartialEq, Eq)]
pub struct NativeProjectLifecycleRead {
    project: Uuid,
    revision: u64,
    generation: u64,
    state: NativeProjectLifecycleState,
    proven_absent: bool,
}
impl NativeProjectLifecycleRead {
    pub fn project(&self) -> Uuid {
        self.project
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn state(&self) -> NativeProjectLifecycleState {
        self.state
    }
    pub fn proven_absent(&self) -> bool {
        self.proven_absent
    }
}
fn decode(project: Uuid, projection: &Projection) -> Result<NativeProjectLifecycleRead> {
    let body: Body = serde_json::from_value(projection.value.clone())?;
    if body.schema_version != 1
        || body.project_id != project
        || body.generation == 0
        || projection.revision == 0
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(NativeProjectLifecycleRead {
        project,
        revision: projection.revision,
        generation: body.generation,
        state: body.state,
        proven_absent: false,
    })
}
pub(super) fn authenticate_candidate(
    c: &Connection,
    project: Uuid,
    selected: &str,
    projection: &Projection,
    original: &str,
    binding: &namespace::Binding,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    charge(4096)?;
    decode(project, projection)?;
    let expected = InventoryOwnership::project(project.to_string());
    if binding.primary != selected
        || inventory::projection_revision_with_ownership_in(c, selected)?
            != Some((projection.revision, expected.clone()))
    {
        return Err(Error::IntegrityFailed);
    }
    // candidate() already joined this exact original and selected body to P/Q
    // and its private footprint. Require its original project attribution too.
    execution_receipts::charge_inventoried_fixed(c, selected, original, charge)?;
    let original = inventory::authenticated_command_projection_in(c, selected, original)?
        .ok_or(Error::IntegrityFailed)?;
    if original.ownership != expected {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
/// Original native inspection, including an initially missing candidate. Neither
/// Clone nor serialization can reconstruct its actual Store/source custody.
pub struct NativeProjectLifecycleInspection {
    instance: Uuid,
    stamp: (u64, u64),
    project: Uuid,
    candidate: Option<namespace::Binding>,
    scan: Option<namespace::Scan>,
    complete: bool,
    interrupted: bool,
}
impl NativeProjectLifecycleInspection {
    pub fn progress(&self) -> NativeNamespaceCurrentProgress {
        NativeNamespaceCurrentProgress {
            complete: self.complete && !self.interrupted,
            interrupted: self.interrupted,
            original_records: self.scan.as_ref().map_or(0, |s| s.originals()),
            physical_rows: self.scan.as_ref().map_or(0, |s| s.rows()),
        }
    }
}
impl Store {
    pub fn prepare_native_project_lifecycle_inspection_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        project: Uuid,
    ) -> Result<NativeProjectLifecycleInspection> {
        self.validate_dispatch_guard(gate)?;
        let selection = NativeNamespaceSelection::ProjectLifecycle { project };
        let selected = selection.selected()?;
        let bootstrap = selection.bootstrap()?;
        let mut c = self.lock()?;
        let before = stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = Budget::new();
        let found = candidate(&tx, &self.key, &selection, &mut |n| budget.charge(n))?
            .map(|(_, binding)| binding);
        let ready = {
            let mut cache = self
                .namespace_current
                .lock()
                .map_err(|_| Error::LockPoisoned)?;
            if cache.stamp.is_some_and(|s| s != before) {
                cache.invalidate();
            }
            let matched = match (
                &found,
                cache.entries.get(&selected),
                cache.lifecycle_absent.get(&selected),
            ) {
                (Some(actual), Some(expected), None) if actual == expected => true,
                (None, None, Some(control)) if control == &bootstrap => true,
                (_, None, None) => false,
                _ => {
                    cache.invalidate();
                    return Err(Error::IntegrityFailed);
                }
            };
            matched && cache.stamp == Some(before) && cache.cut.is_some()
        };
        let scan = if ready {
            None
        } else {
            Some(namespace::Scan::capture(
                &tx,
                &self.key,
                &selected,
                &bootstrap,
                &mut |n| budget.charge(n),
            )?)
        };
        budget.charge(0)?;
        tx.commit()?;
        if stamp(&c)? != before {
            return Err(Error::IntegrityFailed);
        }
        self.validate_dispatch_guard(gate)?;
        Ok(NativeProjectLifecycleInspection {
            instance: self.archive_instance,
            stamp: before,
            project,
            candidate: found,
            scan,
            complete: ready,
            interrupted: false,
        })
    }
    /// At most one native original or one physical survivor per advance. A
    /// failed/interrupted owner cannot resume or publish a partial proof.
    pub fn advance_native_project_lifecycle_inspection_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        owner: &mut NativeProjectLifecycleInspection,
    ) -> Result<NativeNamespaceCurrentProgress> {
        self.validate_dispatch_guard(gate)?;
        if owner.instance != self.archive_instance || owner.complete || owner.interrupted {
            return Err(Error::InvalidInput);
        }
        owner.interrupted = true;
        let selection = NativeNamespaceSelection::ProjectLifecycle {
            project: owner.project,
        };
        let selected = selection.selected()?;
        let mut c = self.lock()?;
        if stamp(&c)? != owner.stamp {
            return Err(Error::IntegrityFailed);
        }
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = Budget::new();
        let scan = owner.scan.as_mut().ok_or(Error::IntegrityFailed)?;
        scan.advance(&tx, &self.key, &mut |n| budget.charge(n))?;
        let complete = scan.complete()?;
        if complete {
            let actual = candidate(&tx, &self.key, &selection, &mut |n| budget.charge(n))?
                .map(|(_, binding)| binding);
            if actual != owner.candidate
                || scan.latest() != actual.as_ref()
                || (actual.is_none() && scan.namespace_writes() != 0)
            {
                return Err(Error::IntegrityFailed);
            }
        }
        budget.charge(0)?;
        tx.commit()?;
        if stamp(&c)? != owner.stamp {
            return Err(Error::IntegrityFailed);
        }
        self.validate_dispatch_guard(gate)?;
        if complete {
            let mut cache = self
                .namespace_current
                .lock()
                .map_err(|_| Error::LockPoisoned)?;
            if cache.stamp != Some(owner.stamp) {
                cache.invalidate();
            }
            if cache.cut.as_ref().is_some_and(|cut| cut != &scan.cut()) {
                cache.invalidate();
                return Err(Error::IntegrityFailed);
            }
            cache.make_room(&selected)?;
            cache.entries.remove(&selected);
            cache.lifecycle_absent.remove(&selected);
            match &owner.candidate {
                Some(binding) => {
                    cache.entries.insert(selected, binding.clone());
                }
                None => {
                    cache
                        .lifecycle_absent
                        .insert(selected, selection.bootstrap()?);
                }
            }
            cache.stamp = Some(owner.stamp);
            cache.cut = Some(scan.cut());
            owner.complete = true;
        }
        owner.interrupted = false;
        Ok(owner.progress())
    }
    /// Same-connection check for future fixed consumers. SQL None alone never
    /// yields Active0. This method never scans, repairs or seeds a cache entry.
    pub(crate) fn require_native_project_lifecycle_in(
        &self,
        c: &Connection,
        project: Uuid,
        charge: &mut impl FnMut(usize) -> Result<()>,
    ) -> Result<NativeProjectLifecycleRead> {
        let selection = NativeNamespaceSelection::ProjectLifecycle { project };
        let selected = selection.selected()?;
        let before = stamp(c)?;
        let actual = candidate(c, &self.key, &selection, charge)?;
        let mut cache = self
            .namespace_current
            .lock()
            .map_err(|_| Error::LockPoisoned)?;
        if cache.stamp != Some(before) || cache.cut.is_none() {
            cache.invalidate();
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        let result = match (
            &actual,
            cache.entries.get(&selected),
            cache.lifecycle_absent.get(&selected),
        ) {
            (Some((projection, binding)), Some(expected), None) if binding == expected => {
                charge(4096)?;
                decode(project, projection)?
            }
            (None, None, Some(bootstrap)) if bootstrap == &selection.bootstrap()? => {
                NativeProjectLifecycleRead {
                    project,
                    revision: 0,
                    generation: 0,
                    state: NativeProjectLifecycleState::Active,
                    proven_absent: true,
                }
            }
            (_, None, None) => return Err(Error::RequestClaimArchiveUnavailable),
            _ => {
                cache.invalidate();
                return Err(Error::IntegrityFailed);
            }
        };
        if stamp(c)? != before {
            cache.invalidate();
            return Err(Error::IntegrityFailed);
        }
        charge(0)?;
        Ok(result)
    }
    pub fn read_native_project_lifecycle_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        project: Uuid,
    ) -> Result<NativeProjectLifecycleRead> {
        self.read_project_lifecycle(gate, project, None)
    }
    /// A completed original owner cannot silently become the observation of a
    /// later lifecycle revision, even if the Store cache tracked that revision.
    pub fn read_native_project_lifecycle_owner_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        owner: &NativeProjectLifecycleInspection,
    ) -> Result<NativeProjectLifecycleRead> {
        self.validate_dispatch_guard(gate)?;
        if owner.instance != self.archive_instance || !owner.complete || owner.interrupted {
            return Err(Error::InvalidInput);
        }
        self.read_project_lifecycle(gate, owner.project, Some(&owner.candidate))
    }
    fn read_project_lifecycle(
        &self,
        gate: &DispatchGuard<'_>,
        project: Uuid,
        expected: Option<&Option<namespace::Binding>>,
    ) -> Result<NativeProjectLifecycleRead> {
        self.validate_dispatch_guard(gate)?;
        let mut c = self.lock()?;
        let before = stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = Budget::new();
        if let Some(expected) = expected {
            let actual = candidate(
                &tx,
                &self.key,
                &NativeNamespaceSelection::ProjectLifecycle { project },
                &mut |n| budget.charge(n),
            )?
            .map(|(_, binding)| binding);
            if &actual != expected {
                return Err(Error::IntegrityFailed);
            }
        }
        let result =
            self.require_native_project_lifecycle_in(&tx, project, &mut |n| budget.charge(n))?;
        budget.charge(0)?;
        tx.commit()?;
        if stamp(&c)? != before {
            self.namespace_current
                .lock()
                .map_err(|_| Error::LockPoisoned)?
                .invalidate();
            return Err(Error::IntegrityFailed);
        }
        self.validate_dispatch_guard(gate)?;
        Ok(result)
    }
}

#[cfg(test)]
#[path = "namespace_project_lifecycle_tests.rs"]
mod tests;
