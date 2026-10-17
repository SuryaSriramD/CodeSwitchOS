//! Actual retained selection cohorts. Original routing remains per selected key;
//! each closed phase shares only its physical-survivor traversal.
use super::*;

pub struct NativeDesktopSelectionRead {
    pub active: Option<Projection>,
    pub catalog: Option<Projection>,
    pub archives: BTreeMap<Uuid, Option<Projection>>,
    pub destination: Option<Uuid>,
}
/// A closed metadata selection, never a lifecycle token or publication grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeDesktopSelectionTarget {
    Destination { project: Uuid },
    Remove { project: Uuid },
}
/// Native custody only: never serializable, cloneable, or a persisted grant.
pub struct NativeDesktopSelectionInspection {
    instance: Uuid,
    stamp: (u64, u64),
    heads: CohortSources,
    targets: Option<CohortSources>,
    destination: Option<Uuid>,
    interrupted: bool,
}
impl NativeDesktopSelectionInspection {
    pub fn progress(&self) -> NativeNamespaceCurrentProgress {
        let heads = self.heads.progress();
        let targets = self.targets.as_ref().map(CohortSources::progress);
        NativeNamespaceCurrentProgress {
            complete: targets.as_ref().unwrap_or(&heads).complete && !self.interrupted,
            interrupted: self.interrupted,
            original_records: heads.original_records
                + targets.as_ref().map_or(0, |p| p.original_records),
            physical_rows: heads.physical_rows + targets.as_ref().map_or(0, |p| p.physical_rows),
        }
    }
}
impl Store {
    pub fn prepare_native_desktop_selection_inspection_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
    ) -> Result<NativeDesktopSelectionInspection> {
        self.validate_dispatch_guard(gate)?;
        let mut c = self.lock()?;
        let before = stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = Budget::new();
        let heads = capture_cohort_in(
            &tx,
            &self.key,
            &[
                NativeNamespaceSelection::DesktopActiveProject,
                NativeNamespaceSelection::DesktopProjectCatalog,
            ],
            &mut |n| budget.charge(n),
        )?;
        budget.charge(0)?;
        tx.commit()?;
        if stamp(&c)? != before {
            return Err(Error::IntegrityFailed);
        }
        self.validate_dispatch_guard(gate)?;
        Ok(NativeDesktopSelectionInspection {
            instance: self.archive_instance,
            stamp: before,
            heads,
            targets: None,
            destination: None,
            interrupted: false,
        })
    }
    /// Compatibility entry for a destination selection. Removal uses the typed
    /// entry below so its additional lifecycle subject cannot be omitted.
    pub fn prepare_native_desktop_selection_archives_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        owner: &mut NativeDesktopSelectionInspection,
        destination: Uuid,
    ) -> Result<()> {
        self.prepare_native_desktop_selection_targets_with_dispatch(
            gate,
            owner,
            NativeDesktopSelectionTarget::Destination {
                project: destination,
            },
        )
    }
    /// The second phase freezes at most four exact archive/lifecycle members.
    /// No independently prepared owner or caller-supplied namespace list enters.
    pub fn prepare_native_desktop_selection_targets_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        owner: &mut NativeDesktopSelectionInspection,
        target: NativeDesktopSelectionTarget,
    ) -> Result<()> {
        self.validate_dispatch_guard(gate)?;
        if owner.destination.is_some() || owner.targets.is_some() {
            return Err(Error::InvalidInput);
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = Budget::new();
        let read =
            self.require_native_desktop_selection_in(&tx, owner, &mut |n| budget.charge(n))?;
        owner.interrupted = true;
        // Bound the target-ID strings and closed sets before allocating them.
        budget.charge(4096)?;
        let active = read
            .active
            .as_ref()
            .map(|active| {
                let id = active
                    .value
                    .pointer("/snapshot/project/id")
                    .and_then(Value::as_str)
                    .ok_or(Error::IntegrityFailed)?;
                let parsed = Uuid::parse_str(id).map_err(|_| Error::IntegrityFailed)?;
                if parsed.is_nil() || parsed.to_string() != id {
                    return Err(Error::IntegrityFailed);
                }
                Ok(parsed)
            })
            .transpose()?;
        let (destination, removed) = match target {
            NativeDesktopSelectionTarget::Destination { project } => {
                if project.is_nil() {
                    return Err(Error::InvalidInput);
                }
                (project, None)
            }
            NativeDesktopSelectionTarget::Remove { project } => {
                let active = active.ok_or(Error::InvalidInput)?;
                if project.is_nil() || project == active {
                    return Err(Error::InvalidInput);
                }
                // The authenticated catalogue's removedProjects map is not
                // current membership. A previously removed subject is refused.
                let project_id = project.to_string();
                let selected = read
                    .catalog
                    .as_ref()
                    .and_then(|catalog| catalog.value.get("projects"))
                    .and_then(Value::as_object)
                    .and_then(|projects| projects.get(&project_id))
                    .ok_or(Error::InvalidInput)?;
                if selected.get("id").and_then(Value::as_str) != Some(project_id.as_str()) {
                    return Err(Error::IntegrityFailed);
                }
                (active, Some(project))
            }
        };
        let mut archives = std::collections::BTreeSet::from([destination]);
        archives.extend(active);
        let mut lifecycles = archives.clone();
        lifecycles.extend(removed);
        let selections: Vec<_> = archives
            .into_iter()
            .map(|project| NativeNamespaceSelection::DesktopProjectArchive { project })
            .chain(
                lifecycles
                    .into_iter()
                    .map(|project| NativeNamespaceSelection::ProjectLifecycle { project }),
            )
            .collect();
        let targets = capture_cohort_in(&tx, &self.key, &selections, &mut |n| budget.charge(n))?;
        if targets.cut() != owner.heads.cut() {
            return Err(Error::IntegrityFailed);
        }
        budget.charge(0)?;
        tx.commit()?;
        if stamp(&c)? != owner.stamp {
            return Err(Error::IntegrityFailed);
        }
        self.validate_dispatch_guard(gate)?;
        owner.targets = Some(targets);
        owner.destination = Some(destination);
        owner.interrupted = false;
        Ok(())
    }
    /// One original member page or one shared physical row; never a full scan.
    pub fn advance_native_desktop_selection_inspection_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        owner: &mut NativeDesktopSelectionInspection,
    ) -> Result<NativeNamespaceCurrentProgress> {
        self.validate_dispatch_guard(gate)?;
        if owner.instance != self.archive_instance || owner.interrupted || owner.progress().complete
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
        let publishes_lifecycles = owner.targets.is_some();
        let sources = owner.targets.as_mut().unwrap_or(&mut owner.heads);
        advance_cohort_in(&tx, &self.key, sources, &mut |n| budget.charge(n))?;
        budget.charge(0)?;
        tx.commit()?;
        if stamp(&c)? != owner.stamp {
            return Err(Error::IntegrityFailed);
        }
        self.validate_dispatch_guard(gate)?;
        if publishes_lifecycles && sources.progress().complete {
            // Last fallible boundary. Only genuine completed lifecycle members
            // are cacheable here. Upper Stop/Core refusal never grants a writer,
            // although this valid read-only currentness may remain available.
            self.publish_completed_cohort_current(&c, owner.stamp, sources, &mut |n| {
                budget.charge(n)
            })?;
        }
        owner.interrupted = false;
        Ok(owner.progress())
    }
    /// Same-transaction point reads of the exact completed original phases.
    /// Conservative: any intervening Store write requires a new inspection.
    pub(crate) fn require_native_desktop_selection_in(
        &self,
        c: &rusqlite::Transaction<'_>,
        owner: &NativeDesktopSelectionInspection,
        charge: &mut impl FnMut(usize) -> Result<()>,
    ) -> Result<NativeDesktopSelectionRead> {
        if owner.instance != self.archive_instance || !owner.progress().complete {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        if stamp(c)? != owner.stamp {
            return Err(Error::IntegrityFailed);
        }
        let mut heads = read_cohort_in(c, &self.key, &owner.heads, charge)?.into_iter();
        let active = heads.next().ok_or(Error::IntegrityFailed)?;
        let catalog = heads.next().ok_or(Error::IntegrityFailed)?;
        if heads.next().is_some() {
            return Err(Error::IntegrityFailed);
        }
        let mut archives = BTreeMap::new();
        if let Some(targets) = &owner.targets {
            let reads = read_cohort_in(c, &self.key, targets, charge)?;
            if reads.len() != targets.selections().len() {
                return Err(Error::IntegrityFailed);
            }
            for (selection, read) in targets.selections().iter().zip(reads) {
                match selection {
                    NativeNamespaceSelection::DesktopProjectArchive { project } => {
                        if archives.insert(*project, read).is_some() {
                            return Err(Error::IntegrityFailed);
                        }
                    }
                    NativeNamespaceSelection::ProjectLifecycle { .. } => {}
                    _ => return Err(Error::IntegrityFailed),
                }
            }
        }
        if stamp(c)? != owner.stamp {
            return Err(Error::IntegrityFailed);
        }
        charge(0)?;
        Ok(NativeDesktopSelectionRead {
            active,
            catalog,
            archives,
            destination: owner.destination,
        })
    }
    pub fn read_native_desktop_selection_inspection_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        owner: &NativeDesktopSelectionInspection,
    ) -> Result<NativeDesktopSelectionRead> {
        self.validate_dispatch_guard(gate)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = Budget::new();
        let result =
            self.require_native_desktop_selection_in(&tx, owner, &mut |n| budget.charge(n))?;
        budget.charge(0)?;
        tx.commit()?;
        if stamp(&c)? != owner.stamp {
            return Err(Error::IntegrityFailed);
        }
        self.validate_dispatch_guard(gate)?;
        Ok(result)
    }
}
