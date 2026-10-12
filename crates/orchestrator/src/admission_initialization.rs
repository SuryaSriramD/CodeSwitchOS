//! Explicit admission initialization from the original bounded native namespace
//! census. Empty public rows alone never establish a new policy/counter state.
use super::*;
use codeswitch_storage::{
    NativeNamespaceCensus, NativeNamespaceCurrent, NativeNamespaceCurrentProgress,
    NativeNamespaceProgress, NativeNamespaceSelection,
};

pub struct AdmissionInitialization {
    original: Uuid,
    core_instance: Uuid,
    core_generation: u64,
    core_revision: u64,
    census: NativeNamespaceCensus,
    complete: bool,
    attempted: bool,
}
impl AdmissionInitialization {
    pub fn original(&self) -> Uuid {
        self.original
    }
}
/// Read-only original native inspection, retained by startup before resources
/// become available to producers. Restored metadata cannot reconstruct it.
pub struct AdmissionCurrentInspection {
    core_instance: Uuid,
    core_generation: u64,
    core_revision: u64,
    owner: NativeNamespaceCurrent,
}
impl AdmissionCurrentInspection {
    pub fn progress(&self) -> NativeNamespaceCurrentProgress {
        self.owner.progress()
    }
}
fn decode(projection: codeswitch_storage::Projection) -> Result<AdmissionSnapshot> {
    let snapshot: AdmissionSnapshot =
        serde_json::from_value(projection.value).map_err(persistence)?;
    if snapshot.revision != projection.revision || snapshot.revision == 0 {
        return Err(Error::Persistence("Admission revision mismatch".into()));
    }
    for (key, capacity) in &snapshot.reviewer_capacity {
        capacity.validate(key)?;
    }
    Ok(snapshot)
}
impl AdmissionService<'_> {
    pub(super) fn positive_snapshot(&self) -> Result<Option<AdmissionSnapshot>> {
        self.store
            .read_native_namespace_current(NativeNamespaceSelection::Admission)
            .map_err(persistence)?
            .map(decode)
            .transpose()
    }
    fn initialization_core(
        &self,
        session: &CoreSession,
        original: &AdmissionInitialization,
    ) -> Result<ExecutionSnapshot> {
        let current = self.current_core(session)?;
        if original.core_instance != session.instance()
            || original.core_generation != session.generation()
            || original.core_revision != current.revision
        {
            return Err(denied("Admission initialization belongs to a changed Core"));
        }
        Ok(current)
    }
}
impl crate::service::CoordinatorService {
    /// Capture current protected admission history for bounded native inspection.
    /// A missing public candidate is only unavailable, never proven absence.
    pub fn prepare_admission_current_inspection(
        &self,
        session: &CoreSession,
    ) -> Result<Option<AdmissionCurrentInspection>> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        let current = AdmissionService::new(&self.store).current_core(session)?;
        let owner = self
            .store
            .prepare_native_namespace_current_with_dispatch(
                &gate,
                NativeNamespaceSelection::Admission,
            )
            .map_err(persistence)?;
        Ok(owner.map(|owner| AdmissionCurrentInspection {
            core_instance: session.instance(),
            core_generation: session.generation(),
            core_revision: current.revision,
            owner,
        }))
    }
    /// One bounded source step. No guard survives the call; interruption or
    /// source/Core drift cannot release current policy or reset any counter.
    pub fn advance_admission_current_inspection(
        &self,
        session: &CoreSession,
        original: &mut AdmissionCurrentInspection,
    ) -> Result<NativeNamespaceCurrentProgress> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        let current = AdmissionService::new(&self.store).current_core(session)?;
        if original.core_instance != session.instance()
            || original.core_generation != session.generation()
            || original.core_revision != current.revision
        {
            return Err(denied(
                "Admission current inspection belongs to a changed Core",
            ));
        }
        self.store
            .advance_native_namespace_current_with_dispatch(&gate, &mut original.owner)
            .map_err(persistence)
    }
    /// A positive current original is ready. None means unavailable until the
    /// explicit native initialization below completes; it is not empty policy.
    pub fn inspect_admission_initialization(
        &self,
        session: &CoreSession,
    ) -> Result<Option<AdmissionSnapshot>> {
        let _gate = self.store.dispatch_guard().map_err(persistence)?;
        let service = AdmissionService::new(&self.store);
        service.current_core(session)?;
        service.positive_snapshot()
    }
    /// The caller retains this original UUID before entering the first scan.
    /// Neither the UUID nor serialized progress can recreate the native owner.
    pub fn prepare_admission_initialization(
        &self,
        session: &CoreSession,
        original: Uuid,
    ) -> Result<AdmissionInitialization> {
        if original.is_nil() {
            return Err(invalid(
                "Admission initialization requires its original UUID",
            ));
        }
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        let service = AdmissionService::new(&self.store);
        let current = service.current_core(session)?;
        if service.positive_snapshot()?.is_some() {
            return Err(invalid("Admission is already initialized"));
        }
        let census = self
            .store
            .begin_native_namespace_census_with_dispatch(
                &gate,
                NativeNamespaceSelection::Admission,
                original,
            )
            .map_err(persistence)?;
        Ok(AdmissionInitialization {
            original,
            core_instance: session.instance(),
            core_generation: session.generation(),
            core_revision: current.revision,
            census,
            complete: false,
            attempted: false,
        })
    }
    /// One bounded original or physical source page. The dispatch guard is
    /// released between steps; any intervening write invalidates the census.
    pub fn advance_admission_initialization(
        &self,
        session: &CoreSession,
        original: &mut AdmissionInitialization,
    ) -> Result<NativeNamespaceProgress> {
        if original.attempted || original.complete {
            return Err(invalid("Admission initialization cannot repeat this step"));
        }
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        AdmissionService::new(&self.store).initialization_core(session, original)?;
        let progress = self
            .store
            .advance_native_namespace_census_with_dispatch(&gate, &mut original.census)
            .map_err(persistence)?;
        original.complete = progress.complete;
        Ok(progress)
    }
    /// A single fixed empty record, with no profiles, permissions or inference.
    /// Lost replies use exact original readback, never another initialization.
    pub fn finish_admission_initialization(
        &self,
        session: &CoreSession,
        original: &mut AdmissionInitialization,
    ) -> Result<AdmissionSnapshot> {
        if original.attempted || !original.complete {
            return Err(invalid("Complete original admission coverage is required"));
        }
        original.attempted = true;
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        let current = AdmissionService::new(&self.store).initialization_core(session, original)?;
        let receipt = self
            .store
            .initialize_empty_admission_with_dispatch(
                &gate,
                &mut original.census,
                &[ProjectionGuard {
                    key: crate::execution::KEY.into(),
                    expected_revision: current.revision,
                }],
            )
            .map_err(persistence)?;
        if receipt.original != original.original || receipt.projection.revision != 1 {
            return Err(invalid(
                "Admission initialization returned another original",
            ));
        }
        let recorded = decode(receipt.projection)?;
        // The native cache seed follows the committed original and can refuse.
        // Historical publication alone must not report current admission Ready.
        let current = AdmissionService::new(&self.store)
            .positive_snapshot()?
            .ok_or_else(|| {
                invalid("Admission initialized, but current protected state requires inspection")
            })?;
        if serde_json::to_value(&current).map_err(persistence)?
            != serde_json::to_value(&recorded).map_err(persistence)?
        {
            return Err(invalid(
                "Admission current proof differs from its original initialization",
            ));
        }
        Ok(current)
    }
    /// Authenticated historical metadata only. This does not recreate a census
    /// owner or a permit and cannot fill in a missing current admission head.
    pub fn read_original_admission_initialization(
        &self,
        session: &CoreSession,
        original: Uuid,
    ) -> Result<Option<AdmissionSnapshot>> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        AdmissionService::new(&self.store).current_core(session)?;
        let receipt = self
            .store
            .read_native_namespace_initialization_with_dispatch(
                &gate,
                NativeNamespaceSelection::Admission,
                original,
            )
            .map_err(persistence)?;
        receipt
            .map(|receipt| {
                if receipt.original != original || receipt.projection.revision != 1 {
                    return Err(invalid("Admission initialization history changed"));
                }
                decode(receipt.projection)
            })
            .transpose()
    }
}

#[cfg(test)]
pub(crate) fn initialize_fixture(
    service: &crate::service::CoordinatorService,
    session: &CoreSession,
) {
    assert!(service
        .inspect_admission_initialization(session)
        .unwrap()
        .is_none());
    let mut original = service
        .prepare_admission_initialization(session, Uuid::new_v4())
        .unwrap();
    while !service
        .advance_admission_initialization(session, &mut original)
        .unwrap()
        .complete
    {}
    let empty = service
        .finish_admission_initialization(session, &mut original)
        .unwrap();
    assert_eq!(empty.revision, 1);
    assert!(empty.policies.is_empty() && empty.profiles.is_empty() && empty.attempts.is_empty());
}

#[cfg(test)]
pub(crate) fn inspect_current_fixture(
    service: &crate::service::CoordinatorService,
    session: &CoreSession,
) {
    let mut original = service
        .prepare_admission_current_inspection(session)
        .unwrap()
        .unwrap();
    for _ in 0..4096 {
        if original.progress().complete {
            return;
        }
        service
            .advance_admission_current_inspection(session, &mut original)
            .unwrap();
    }
    panic!("small fixture failed bounded current admission inspection");
}

#[cfg(test)]
#[path = "admission_initialization_tests.rs"]
mod tests;
