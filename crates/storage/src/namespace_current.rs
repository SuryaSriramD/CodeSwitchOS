//! Completed native latestness, never a persisted freshness flag. A cold proof
//! closes the dense protected originals and all eight reverse public surfaces.
//! Only an observed complete native transaction can advance its protected cut.
pub(crate) use super::stamp;
use super::*;
use crate::commit_engine::execution_receipts::census_range::RangeCut;
use std::collections::BTreeMap;
#[path = "namespace_project_lifecycle.rs"]
mod lifecycle;
pub use lifecycle::{
    NativeProjectLifecycleInspection, NativeProjectLifecycleRead, NativeProjectLifecycleState,
};
#[path = "namespace_desktop_selection.rs"]
mod desktop_selection;
pub use desktop_selection::{
    NativeDesktopSelectionInspection, NativeDesktopSelectionRead, NativeDesktopSelectionTarget,
};
#[path = "namespace_cohort.rs"]
mod cohort;
use cohort::{advance_cohort_in, capture_cohort_in, read_cohort_in, CohortSources};
pub use cohort::{NativeProviderAdmissionCurrent, NativeProviderAdmissionRead};
const MAX_CACHED: usize = 64;
#[derive(Default)]
pub(crate) struct Cache {
    stamp: Option<(u64, u64)>,
    cut: Option<RangeCut>,
    entries: BTreeMap<String, namespace::Binding>,
    // Exact selected key -> reserved bootstrap key, issued only by the closed
    // lifecycle full scan. Shares the positive cache's cut, stamp and capacity.
    lifecycle_absent: BTreeMap<String, String>,
}
impl Cache {
    fn invalidate(&mut self) {
        self.stamp = None;
        self.cut = None;
        self.entries.clear();
        self.lifecycle_absent.clear();
    }
    fn make_room(&mut self, selected: &str) -> Result<()> {
        if self.entries.contains_key(selected) || self.lifecycle_absent.contains_key(selected) {
            return Ok(());
        }
        if self.entries.len() + self.lifecycle_absent.len() >= MAX_CACHED {
            if let Some(first) = self.lifecycle_absent.keys().next().cloned() {
                self.lifecycle_absent.remove(&first);
            } else {
                let first = self
                    .entries
                    .keys()
                    .find(|v| v.as_str() != "execution.admission.v1")
                    .or_else(|| self.entries.keys().next())
                    .cloned()
                    .ok_or(Error::IntegrityFailed)?;
                self.entries.remove(&first);
            }
        }
        Ok(())
    }
    fn selected_write(&mut self, written: &str) {
        self.lifecycle_absent
            .retain(|selected, bootstrap| selected != written && bootstrap != written);
    }
}
pub struct NativeNamespaceCurrent {
    instance: Uuid,
    stamp: (u64, u64),
    selection: NativeNamespaceSelection,
    candidate: namespace::Binding,
    scan: Option<namespace::Scan>,
    complete: bool,
    interrupted: bool,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NativeNamespaceCurrentProgress {
    pub complete: bool,
    pub interrupted: bool,
    pub original_records: u64,
    pub physical_rows: u64,
}
impl NativeNamespaceCurrent {
    pub fn progress(&self) -> NativeNamespaceCurrentProgress {
        NativeNamespaceCurrentProgress {
            complete: self.complete && !self.interrupted,
            interrupted: self.interrupted,
            original_records: self.scan.as_ref().map_or(0, |v| v.originals()),
            physical_rows: self.scan.as_ref().map_or(0, |v| v.rows()),
        }
    }
}
fn candidate(
    c: &Connection,
    key: &[u8; 32],
    selection: &NativeNamespaceSelection,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Option<(Projection, namespace::Binding)>> {
    let selected = selection.selected()?;
    let selected = selected.as_str();
    charge(512)?;
    let metadata:Option<(u64,usize)>=c.query_row("SELECT revision,length(CAST(value_json AS BLOB)) FROM projections WHERE projection_key=?1",[selected],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    let Some((revision, length)) = metadata else {
        return Ok(None);
    };
    if length > MAX_COMMIT_BYTES
        || (matches!(selection, NativeNamespaceSelection::ProjectLifecycle { .. }) && length > 1024)
    {
        return Err(Error::InvalidInput);
    }
    charge(length)?;
    let bytes: String = c.query_row(
        "SELECT value_json FROM projections WHERE projection_key=?1",
        [selected],
        |r| bounded_text(r, 0, MAX_COMMIT_BYTES),
    )?;
    let projection = Projection {
        revision,
        value: serde_json::from_str(&bytes)?,
    };
    charge(512)?;
    let original:String=c.query_row("SELECT origin_command_id FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",[selected],|r|bounded_text(r,0,256)).optional()?.ok_or(Error::RequestClaimArchiveUnavailable)?;
    let binding =
        namespace::authenticate_selected(c, key, selected, &projection, &original, charge)?;
    authenticate_version_companion(c, key, selected, &projection, &original, charge)?;
    authenticate_reviewer_selection(c, selection, selected, &projection, charge)?;
    if let NativeNamespaceSelection::ProjectLifecycle { project } = selection {
        lifecycle::authenticate_candidate(
            c,
            *project,
            selected,
            &projection,
            &original,
            &binding,
            charge,
        )?;
    }
    if let NativeNamespaceSelection::ArtifactCheckRequests { project } = selection {
        let ids =
            execution_receipts::artifact_checks::index_ids(&projection.value, projection.revision)?;
        let last = *ids.last().ok_or(Error::IntegrityFailed)?;
        if original != execution_receipts::artifact_checks::command(*project, last)
            || binding.primary != execution_receipts::artifact_checks::intent_key(last)
            || inventory::projection_revision_with_ownership_in(c, selected)?
                != Some((projection.revision, selection.attribution().ownership))
        {
            return Err(Error::IntegrityFailed);
        }
        execution_receipts::artifact_checks::authenticate_index_in(
            c,
            key,
            *project,
            &projection,
            charge,
        )?;
    }
    if matches!(selection, NativeNamespaceSelection::DesktopActiveProject) {
        execution_receipts::desktop_project::authenticate_selected(
            c,
            key,
            &projection,
            &original,
            charge,
        )?;
    }
    if matches!(selection, NativeNamespaceSelection::DesktopProjectCatalog) {
        execution_receipts::desktop_project::selection::authenticate_catalog(
            c,
            key,
            &projection,
            &original,
            charge,
        )?;
    }
    if let NativeNamespaceSelection::DesktopProjectArchive { project } = selection {
        execution_receipts::desktop_project::selection::authenticate_archive(
            c,
            key,
            *project,
            &projection,
            &original,
            charge,
        )?;
    }
    if matches!(selection, NativeNamespaceSelection::ProviderConnections) {
        charge(1024)?;
        if binding.primary != selected
            || inventory::projection_revision_with_ownership_in(c, selected)?
                != Some((projection.revision, selection.attribution().ownership))
            || projection
                .value
                .pointer("/registry/revision")
                .and_then(Value::as_u64)
                != Some(projection.revision)
            || !projection
                .value
                .pointer("/registry/connections")
                .is_some_and(Value::is_array)
        {
            return Err(Error::IntegrityFailed);
        }
    }

    if let NativeNamespaceSelection::NativeQualification {
        project,
        qualification,
    } = selection
    {
        if binding.primary != selected
            || !(1..=2).contains(&projection.revision)
            || projection.value.get("id") != Some(&Value::from(qualification.to_string()))
            || projection.value.get("revision").and_then(Value::as_u64) != Some(projection.revision)
            || projection.value.pointer("/binding/projectId")
                != Some(&Value::from(project.to_string()))
        {
            return Err(Error::IntegrityFailed);
        }
        execution_receipts::charge_inventoried_fixed(c, selected, &original, charge)?;
        let proof = inventory::authenticated_command_projection_in(c, selected, &original)?
            .ok_or(Error::IntegrityFailed)?;
        if proof.ownership != InventoryOwnership::project(project.to_string()) {
            return Err(Error::IntegrityFailed);
        }
    }
    if let NativeNamespaceSelection::CanonicalChatEvidence {
        project,
        conversation,
    } = selection
    {
        if binding.primary != selected
            || projection.value.pointer("/receipt/projectId")
                != Some(&Value::from(project.to_string()))
            || projection.value.pointer("/receipt/conversationId")
                != Some(&Value::from(conversation.to_string()))
        {
            return Err(Error::IntegrityFailed);
        }
        execution_receipts::charge_inventoried_fixed(c, selected, &original, charge)?;
        let proof = inventory::authenticated_command_projection_in(c, selected, &original)?
            .ok_or(Error::IntegrityFailed)?;
        if proof.ownership.projects != [project.to_string()]
            || (proof.ownership.application
                && projection.value.get("format") != Some(&Value::from(2)))
        {
            return Err(Error::IntegrityFailed);
        }
    }
    Ok(Some((projection, binding)))
}
fn authenticate_version_companion(
    c: &Connection,
    key: &[u8; 32],
    selected: &str,
    projection: &Projection,
    original: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    let version_key = if let Some(suffix) = selected.strip_prefix("learning-proposal:") {
        if projection
            .value
            .pointer("/request/reference/version")
            .and_then(Value::as_u64)
            != Some(projection.revision)
        {
            return Err(Error::IntegrityFailed);
        }
        format!("learning-version:{suffix}:{}", projection.revision)
    } else if let Some(suffix) = selected.strip_prefix("project.learning.memory-control.v1.") {
        if projection.value.get("revision").and_then(Value::as_u64) != Some(projection.revision) {
            return Err(Error::IntegrityFailed);
        }
        format!(
            "project.learning.memory-control-version.v1.{suffix}.{}",
            projection.revision
        )
    } else {
        return Ok(());
    };
    charge(512)?;
    let length: usize = c
        .query_row(
            "SELECT length(CAST(value_json AS BLOB)) FROM projections WHERE projection_key=?1",
            [&version_key],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Error::IntegrityFailed)?;
    if length > MAX_COMMIT_BYTES {
        return Err(Error::InvalidInput);
    }
    charge(length)?;
    let (revision, bytes): (u64, String) = c.query_row(
        "SELECT revision,value_json FROM projections WHERE projection_key=?1",
        [&version_key],
        |r| Ok((r.get(0)?, bounded_text(r, 1, MAX_COMMIT_BYTES)?)),
    )?;
    let companion = Projection {
        revision,
        value: serde_json::from_str(&bytes)?,
    };
    charge(512)?;
    let origin: String = c.query_row("SELECT origin_command_id FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1", [&version_key], |r| bounded_text(r,0,256)).optional()?.ok_or(Error::IntegrityFailed)?;
    if revision != 1 || companion.value != projection.value || origin != original {
        return Err(Error::IntegrityFailed);
    }
    original_companion::authenticate(c, key, selected, original, &version_key, &companion, charge)
}
fn authenticate_reviewer_selection(
    c: &Connection,
    selection: &NativeNamespaceSelection,
    selected: &str,
    projection: &Projection,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    let (project, job) = match selection {
        NativeNamespaceSelection::LearningReviewSettings { project }
        | NativeNamespaceSelection::LearningReviewQuota { project } => (Some(*project), None),
        NativeNamespaceSelection::LearningReviewJob { project, job } => {
            (Some(*project), Some(*job))
        }
        NativeNamespaceSelection::LearningReviewScheduler => (None, None),
        _ => return Ok(()),
    };
    charge(1024)?;
    if inventory::projection_revision_with_ownership_in(c, selected)?
        != Some((projection.revision, selection.attribution().ownership))
        || projection.value.get("format").and_then(Value::as_u64) != Some(1)
        || projection.value.get("revision").and_then(Value::as_u64) != Some(projection.revision)
        || project.is_some_and(|project| {
            projection.value.get("project") != Some(&Value::from(project.to_string()))
        })
        || job.is_some_and(|job| {
            projection.value.get("original") != Some(&Value::from(job.to_string()))
        })
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
impl Store {
    /// A public head can be proposed for bounded native inspection, never used
    /// as current authority before completion. None is not namespace absence.
    pub fn prepare_native_namespace_current_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        selection: NativeNamespaceSelection,
    ) -> Result<Option<NativeNamespaceCurrent>> {
        self.validate_dispatch_guard(gate)?;
        let selected = selection.selected()?;
        let control = selection.bootstrap()?;
        let mut c = self.lock()?;
        let before = stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut b = Budget::new();
        let Some((_, candidate)) = candidate(&tx, &self.key, &selection, &mut |n| b.charge(n))?
        else {
            let mut cache = self
                .namespace_current
                .lock()
                .map_err(|_| Error::LockPoisoned)?;
            if cache.entries.contains_key(&selected) {
                cache.invalidate();
                return Err(Error::IntegrityFailed);
            }
            tx.commit()?;
            if stamp(&c)? != before {
                return Err(Error::IntegrityFailed);
            }
            return Ok(None);
        };
        let ready = {
            let mut cache = self
                .namespace_current
                .lock()
                .map_err(|_| Error::LockPoisoned)?;
            if cache.stamp.is_some_and(|v| v != before) {
                cache.invalidate();
            }
            match cache.entries.get(&selected) {
                Some(value) if cache.stamp == Some(before) && value == &candidate => true,
                Some(_) => {
                    cache.invalidate();
                    return Err(Error::IntegrityFailed);
                }
                None => false,
            }
        };
        let scan = if ready {
            None
        } else {
            Some(namespace::Scan::capture(
                &tx,
                &self.key,
                &selected,
                &control,
                &mut |n| b.charge(n),
            )?)
        };
        b.charge(0)?;
        tx.commit()?;
        if stamp(&c)? != before {
            return Err(Error::IntegrityFailed);
        }
        Ok(Some(NativeNamespaceCurrent {
            instance: self.archive_instance,
            stamp: before,
            selection,
            candidate,
            scan,
            complete: ready,
            interrupted: false,
        }))
    }
    /// One bounded native page; no Store or dispatch lock survives the call.
    pub fn advance_native_namespace_current_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        owner: &mut NativeNamespaceCurrent,
    ) -> Result<NativeNamespaceCurrentProgress> {
        self.validate_dispatch_guard(gate)?;
        if owner.instance != self.archive_instance || owner.complete || owner.interrupted {
            return Err(Error::InvalidInput);
        }
        owner.interrupted = true;
        let mut c = self.lock()?;
        if stamp(&c)? != owner.stamp {
            return Err(Error::IntegrityFailed);
        }
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut b = Budget::new();
        let scan = owner.scan.as_mut().ok_or(Error::IntegrityFailed)?;
        scan.advance(&tx, &self.key, &mut |n| b.charge(n))?;
        let complete = scan.complete()?;
        if complete {
            let (_, actual) = candidate(&tx, &self.key, &owner.selection, &mut |n| b.charge(n))?
                .ok_or(Error::IntegrityFailed)?;
            if scan.latest() != Some(&actual) || actual != owner.candidate {
                return Err(Error::IntegrityFailed);
            }
        }
        b.charge(0)?;
        tx.commit()?;
        if stamp(&c)? != owner.stamp {
            return Err(Error::IntegrityFailed);
        }
        if complete {
            let mut cache = self
                .namespace_current
                .lock()
                .map_err(|_| Error::LockPoisoned)?;
            if cache.stamp != Some(owner.stamp) {
                cache.invalidate();
            }
            let selected = owner.selection.selected()?;
            cache.make_room(&selected)?;
            cache.lifecycle_absent.remove(&selected);
            cache.stamp = Some(owner.stamp);
            cache.cut = Some(scan.cut());
            cache
                .entries
                .insert(owner.selection.selected()?, owner.candidate.clone());
            owner.complete = true;
        }
        owner.interrupted = false;
        Ok(owner.progress())
    }
    pub fn read_native_namespace_current_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        selection: NativeNamespaceSelection,
    ) -> Result<Option<Projection>> {
        self.validate_dispatch_guard(gate)?;
        self.read_native_namespace_current(selection)
    }
    /// Read-only native metadata. Admission/grant callers must still hold their
    /// actual dispatch guard and recheck all policy/source guards before effects.
    pub fn read_native_namespace_current(
        &self,
        selection: NativeNamespaceSelection,
    ) -> Result<Option<Projection>> {
        let selected = selection.selected()?;
        let mut c = self.lock()?;
        let before = stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut b = Budget::new();
        let candidate = candidate(&tx, &self.key, &selection, &mut |n| b.charge(n))?;
        if candidate.is_none() {
            let mut cache = self
                .namespace_current
                .lock()
                .map_err(|_| Error::LockPoisoned)?;
            if cache.entries.contains_key(&selected) {
                cache.invalidate();
                return Err(Error::IntegrityFailed);
            }
            drop(cache);
            b.charge(0)?;
            tx.commit()?;
            if stamp(&c)? != before {
                return Err(Error::IntegrityFailed);
            }
            // Observation only: callers still require the complete first-write
            // census. No unused namespace or execution authority is returned.
            return Ok(None);
        }
        {
            let mut cache = self
                .namespace_current
                .lock()
                .map_err(|_| Error::LockPoisoned)?;
            if cache.stamp != Some(before) {
                cache.invalidate();
                return Err(Error::RequestClaimArchiveUnavailable);
            }
            match (&candidate, cache.entries.get(&selected)) {
                (Some((_, actual)), Some(expected)) if actual == expected => {}
                // A new, uninspected selection has no completed proof. It
                // remains unavailable without erasing independent proofs at
                // this exact native source stamp.
                (Some(_), None) => return Err(Error::RequestClaimArchiveUnavailable),
                _ => {
                    cache.invalidate();
                    return Err(Error::IntegrityFailed);
                }
            }
        }
        b.charge(0)?;
        tx.commit()?;
        if stamp(&c)? != before {
            return Err(Error::IntegrityFailed);
        }
        Ok(candidate.map(|(projection, _)| projection))
    }
    /// Compound native writers already hold the actual Store connection and
    /// transaction. This checks the same in-memory protected-current binding
    /// without reacquiring Store or constructing a proof from public locators.
    pub(crate) fn require_native_namespace_current_in(
        &self,
        c: &Connection,
        selection: NativeNamespaceSelection,
        charge: &mut impl FnMut(usize) -> Result<()>,
    ) -> Result<Projection> {
        let before = stamp(c)?;
        let selected = selection.selected()?;
        let found = candidate(c, &self.key, &selection, charge)?;
        let mut cache = self
            .namespace_current
            .lock()
            .map_err(|_| Error::LockPoisoned)?;
        if cache.stamp != Some(before) {
            cache.invalidate();
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        let Some((projection, binding)) = found else {
            cache.invalidate();
            return Err(Error::IntegrityFailed);
        };
        let Some(expected) = cache.entries.get(&selected) else {
            return Err(Error::RequestClaimArchiveUnavailable);
        };
        if expected != &binding || stamp(c)? != before {
            cache.invalidate();
            return Err(Error::IntegrityFailed);
        }
        charge(0)?;
        Ok(projection)
    }
    /// Closed source binding for the provider compatibility transaction. Only
    /// an already completed protected-current cache can supply this digest.
    pub(super) fn provider_connections_source_in(
        &self,
        c: &Connection,
        charge: &mut impl FnMut(usize) -> Result<()>,
    ) -> Result<(Projection, String, String)> {
        let projection = self.require_native_namespace_current_in(
            c,
            NativeNamespaceSelection::ProviderConnections,
            charge,
        )?;
        let cache = self
            .namespace_current
            .lock()
            .map_err(|_| Error::LockPoisoned)?;
        let selected = NativeNamespaceSelection::ProviderConnections.selected()?;
        let binding = cache.entries.get(&selected).ok_or(Error::IntegrityFailed)?;
        let cut = cache.cut.as_ref().ok_or(Error::IntegrityFailed)?;
        if cache.stamp != Some(stamp(c)?) {
            return Err(Error::IntegrityFailed);
        }
        let bytes = serde_json::to_vec(&(
            "CodeSwitchOS/provider-current-source/v1",
            cut,
            (
                &binding.primary,
                &binding.original,
                binding.sequence,
                binding.revision,
                &binding.digest,
            ),
        ))?;
        charge(bytes.len())?;
        Ok((projection, binding.original.clone(), hash(&bytes)))
    }
    /// Exact completed native qualification inspection only. Restored data or
    /// another Store allocation cannot substitute for this retained owner.
    /// Errors preserve the original proof; no retry owner or cache is created.
    pub fn read_native_qualification_current_owner_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        owner: &NativeNamespaceCurrent,
    ) -> Result<Projection> {
        self.validate_dispatch_guard(gate)?;
        if owner.instance != self.archive_instance
            || !owner.complete
            || owner.interrupted
            || !matches!(
                owner.selection,
                NativeNamespaceSelection::NativeQualification { .. }
            )
        {
            return Err(Error::InvalidInput);
        }
        let selected = owner.selection.selected()?;
        let mut c = self.lock()?;
        let before = stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = Budget::new();
        let (projection, binding) =
            candidate(&tx, &self.key, &owner.selection, &mut |n| budget.charge(n))?
                .ok_or(Error::IntegrityFailed)?;
        if binding != owner.candidate {
            return Err(Error::IntegrityFailed);
        }
        let cache = self
            .namespace_current
            .lock()
            .map_err(|_| Error::LockPoisoned)?;
        if cache.stamp != Some(before) || cache.entries.get(&selected) != Some(&binding) {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        drop(cache);
        budget.charge(0)?;
        tx.commit()?;
        if stamp(&c)? != before {
            return Err(Error::IntegrityFailed);
        }
        self.validate_dispatch_guard(gate)?;
        Ok(projection)
    }
    /// Exact original Provider inspection, including its activation witness.
    /// A newer selected native write cannot silently rebind the completed owner.
    pub fn read_native_provider_connections_current_owner_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        owner: &NativeNamespaceCurrent,
    ) -> Result<Projection> {
        self.validate_dispatch_guard(gate)?;
        if owner.instance != self.archive_instance
            || !owner.complete
            || owner.interrupted
            || !matches!(
                owner.selection,
                NativeNamespaceSelection::ProviderConnections
            )
        {
            return Err(Error::InvalidInput);
        }
        let selected = owner.selection.selected()?;
        let mut c = self.lock()?;
        let before = stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = Budget::new();
        if !super::provider_connections::verify(&tx, &self.key)? {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        let (projection, binding) =
            candidate(&tx, &self.key, &owner.selection, &mut |n| budget.charge(n))?
                .ok_or(Error::IntegrityFailed)?;
        if binding != owner.candidate {
            return Err(Error::IntegrityFailed);
        }
        let cache = self
            .namespace_current
            .lock()
            .map_err(|_| Error::LockPoisoned)?;
        if cache.stamp != Some(before) || cache.entries.get(&selected) != Some(&binding) {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        drop(cache);
        budget.charge(0)?;
        tx.commit()?;
        if stamp(&c)? != before {
            return Err(Error::IntegrityFailed);
        }
        self.validate_dispatch_guard(gate)?;
        Ok(projection)
    }
    /// Exact original selected project inspection.
    /// A newer selected native write cannot silently rebind the completed owner.
    pub fn read_native_desktop_project_current_owner_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        owner: &NativeNamespaceCurrent,
    ) -> Result<Projection> {
        self.validate_dispatch_guard(gate)?;
        if owner.instance != self.archive_instance
            || !owner.complete
            || owner.interrupted
            || !matches!(
                owner.selection,
                NativeNamespaceSelection::DesktopActiveProject
            )
        {
            return Err(Error::InvalidInput);
        }
        let selected = owner.selection.selected()?;
        let mut c = self.lock()?;
        let before = stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = Budget::new();
        let (projection, binding) =
            candidate(&tx, &self.key, &owner.selection, &mut |n| budget.charge(n))?
                .ok_or(Error::IntegrityFailed)?;
        if binding != owner.candidate {
            return Err(Error::IntegrityFailed);
        }
        let cache = self
            .namespace_current
            .lock()
            .map_err(|_| Error::LockPoisoned)?;
        if cache.stamp != Some(before) || cache.entries.get(&selected) != Some(&binding) {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        drop(cache);
        budget.charge(0)?;
        tx.commit()?;
        if stamp(&c)? != before {
            return Err(Error::IntegrityFailed);
        }
        self.validate_dispatch_guard(gate)?;
        Ok(projection)
    }
    /// Exact completed artifact-check index inspection.
    /// A newer selected native write cannot silently rebind the completed owner.
    pub fn read_native_artifact_check_current_owner_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        owner: &NativeNamespaceCurrent,
    ) -> Result<Projection> {
        self.validate_dispatch_guard(gate)?;
        if owner.instance != self.archive_instance
            || !owner.complete
            || owner.interrupted
            || !matches!(
                owner.selection,
                NativeNamespaceSelection::ArtifactCheckRequests { .. }
            )
        {
            return Err(Error::InvalidInput);
        }
        let selected = owner.selection.selected()?;
        let mut c = self.lock()?;
        let before = stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = Budget::new();
        let (projection, binding) =
            candidate(&tx, &self.key, &owner.selection, &mut |n| budget.charge(n))?
                .ok_or(Error::IntegrityFailed)?;
        if binding != owner.candidate {
            return Err(Error::IntegrityFailed);
        }
        let cache = self
            .namespace_current
            .lock()
            .map_err(|_| Error::LockPoisoned)?;
        if cache.stamp != Some(before) || cache.entries.get(&selected) != Some(&binding) {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        drop(cache);
        budget.charge(0)?;
        tx.commit()?;
        if stamp(&c)? != before {
            return Err(Error::IntegrityFailed);
        }
        self.validate_dispatch_guard(gate)?;
        Ok(projection)
    }
    /// Notification belongs only to the complete Store-owned native transaction.
    /// It cannot seed a proof, interpret a public row as current, or recover an
    /// interrupted proof. Failure invalidates the cache; the commit stays real.
    pub(crate) fn advance_namespace_cache_after_native_commit(
        &self,
        c: &Connection,
        before: (u64, u64),
        command: &str,
    ) {
        self.advance_namespace_cache_after_native_batch(c, before, &[command]);
    }
    /// The private caller retains the exact ordered originals applied by one
    /// Store-owned transaction. This only advances already completed proofs.
    pub(crate) fn advance_namespace_cache_after_native_batch(
        &self,
        c: &Connection,
        before: (u64, u64),
        commands: &[&str],
    ) {
        let Ok(mut cache) = self.namespace_current.lock() else {
            return;
        };
        let result = (|| -> Result<()> {
            let after = stamp(c)?;
            if cache.stamp != Some(before) || before.0 != after.0 {
                return Err(Error::IntegrityFailed);
            }
            let mut b = Budget::new();
            let previous = cache.cut.as_ref().ok_or(Error::IntegrityFailed)?;
            for selected in cache.entries.keys() {
                for command in commands {
                    namespace::authenticate_related_original(
                        c,
                        &self.key,
                        selected,
                        command,
                        &mut |n| b.charge(n),
                    )?;
                }
            }
            let appended =
                namespace::append_batch(c, &self.key, previous, commands, &mut |n| b.charge(n))?;
            for write in appended.writes {
                cache.selected_write(&write.key);
                if let Some(known) = cache.entries.get_mut(&write.key) {
                    if known.revision != write.before {
                        return Err(Error::IntegrityFailed);
                    }
                    *known = write.binding;
                }
            }
            b.charge(0)?;
            if stamp(c)? != after {
                return Err(Error::IntegrityFailed);
            }
            cache.cut = Some(appended.cut);
            cache.stamp = Some(after);
            Ok(())
        })();
        if result.is_err() {
            cache.invalidate();
        }
    }
    pub(super) fn seed_namespace_current_after_initialization(
        &self,
        c: &Connection,
        run: &NativeNamespaceCensus,
        command: &str,
        memory_activation_published: bool,
    ) {
        let Ok(mut cache) = self.namespace_current.lock() else {
            return;
        };
        let result = (|| -> Result<()> {
            let after = stamp(c)?;
            if run.instance != self.archive_instance
                || !run.consumed
                || !run.scan.complete()?
                || run.scan.namespace_writes() != 0
                || after.0 != run.stamp.0
            {
                return Err(Error::IntegrityFailed);
            }
            let mut b = Budget::new();
            if memory_activation_published
                && !matches!(
                    run.selection,
                    NativeNamespaceSelection::LearningMemoryControl { .. }
                )
            {
                return Err(Error::IntegrityFailed);
            }
            // First memory publication commits exactly two protected originals
            // in this order. Both belong to the consumed census transaction;
            // omitting the compatibility original invalidates the entire cut.
            let commands = if memory_activation_published {
                vec![command, super::memory_activation::COMMAND]
            } else {
                vec![command]
            };
            let appended =
                namespace::append_batch(c, &self.key, &run.scan.cut(), &commands, &mut |n| {
                    b.charge(n)
                })?;
            let selected = run.selection.selected()?;
            let write = appended
                .writes
                .iter()
                .find(|write| write.key == selected)
                .ok_or(Error::IntegrityFailed)?;
            if write.before != 0 || write.binding.revision != 1 {
                return Err(Error::IntegrityFailed);
            }
            if stamp(c)? != after {
                return Err(Error::IntegrityFailed);
            }
            // Preserve other completed selections only when their exact native
            // source cut/stamp is the same full cut consumed by this initializer.
            // An unrecognized mutation cannot carry an older entry forward.
            if cache.stamp != Some(run.stamp) || cache.cut.as_ref() != Some(&run.scan.cut()) {
                cache.invalidate();
            }
            for applied in &appended.writes {
                cache.selected_write(&applied.key);
            }
            cache.make_room(&selected)?;
            cache.lifecycle_absent.remove(&selected);
            cache.stamp = Some(after);
            cache.cut = Some(appended.cut);
            cache.entries.insert(selected, write.binding.clone());
            Ok(())
        })();
        if result.is_err() {
            cache.invalidate();
        }
    }
}

#[cfg(test)]
#[path = "namespace_current_tests.rs"]
mod tests;
