//! One unresolved global install attempt. This pre-snapshot Store claim is not
//! a replacement permission. No durable settlement transition exists yet.
use super::*;
use crate::service::CoordinatorService;
use codeswitch_storage::{DispatchGuard, Store};
use std::sync::Mutex;
#[path = "install_exclusion_journal.rs"]
mod journal;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Attempt {
    request: Uuid,
    operation: Uuid,
    core: (Uuid, u64),
}
/// Exactly one slot per retained native CoordinatorService, not a static path
/// registry. Drop of a failed/prepared publisher never releases this fence.
#[derive(Default)]
pub(crate) struct InstallCoordinatorSlot(Mutex<Option<Attempt>>);
impl InstallCoordinatorSlot {
    fn reserve(&self, value: &Attempt) -> Result<()> {
        let mut slot = self.0.lock().map_err(persist)?;
        if slot.is_some() {
            return Err(refusal(
                "another original install attempt retains this native service",
            ));
        }
        *slot = Some(value.clone());
        Ok(())
    }
    fn require(&self, value: &Attempt) -> Result<()> {
        if self.0.lock().map_err(persist)?.as_ref() != Some(value) {
            return Err(refusal("original install coordinator slot changed"));
        }
        Ok(())
    }
    fn original(&self) -> Result<Option<Attempt>> {
        Ok(self.0.lock().map_err(persist)?.clone())
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstallExclusionReceipt {
    pub request_id: Uuid,
    pub operation_id: Uuid,
    pub intent_digest: String,
    pub revision: u64,
    pub replacement_available: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallExclusionState {
    OriginalRecorded,
    AnotherOriginalRecorded,
    NativeAttemptUnresolved,
    EvidenceUnavailable,
}
/// Read-only history, never an empty/unused proof or a live lease constructor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstallExclusionInspection {
    pub requested_id: Uuid,
    pub state: InstallExclusionState,
    pub durable: Option<InstallExclusionReceipt>,
    pub native_request_id: Option<Uuid>,
    pub recovery_required: bool,
    pub lease_available: bool,
    pub replacement_available: bool,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    format: u32,
    owner: OwnerBinding,
    operation: Uuid,
    preparation: BundlePreparationReceipt,
    preservation: PreviousBundleReceipt,
    manifest: ReleaseReceipt,
    directory: StagingDirectoryObservation,
    intent_digest: String,
}
impl Record {
    fn receipt(&self) -> InstallExclusionReceipt {
        InstallExclusionReceipt {
            request_id: self.owner.request_id,
            operation_id: self.operation,
            intent_digest: self.intent_digest.clone(),
            revision: 1,
            replacement_available: false,
        }
    }
    fn attempt(&self) -> Attempt {
        Attempt {
            request: self.owner.request_id,
            operation: self.operation,
            core: (self.owner.core_instance, self.owner.core_generation),
        }
    }
}
/// Constructed from live originals before UpgradeBackupSource is prepared.
/// The operation UUID and payload are frozen once. Once persistence is attempted,
/// only an exact read of that same operation may recover it; no second commit.
pub struct PreparedInstallExclusion<'a> {
    service: &'a CoordinatorService,
    dispatch: &'a DispatchGuard<'a>,
    directory: ArtifactStagingDirectory,
    trust: crate::release_update::NativeReleaseTrust,
    record: Record,
    validate: Box<dyn Fn() -> Result<()> + 'a>,
    attempted: bool,
}
/// Borrowed original coordinator claim. No Clone/Serde/path/receipt constructor.
/// It only permits the external journal reservation, never bundle replacement.
pub struct InstallExclusionLease<'claim, 'owner> {
    claim: &'claim PreparedInstallExclusion<'owner>,
}
fn current_core(store: &Store, record: &Record) -> Result<()> {
    let state = ExecutionAuthority::new(store).snapshot()?;
    if state.core_instance != Some(record.owner.core_instance)
        || state.core_generation != record.owner.core_generation
    {
        return Err(refusal("original install claim core changed"));
    }
    Ok(())
}
/// Persistence/readback only. This helper neither constructs a lease nor checks
/// physical bundle owners. The live publisher must surround it with native().
fn persist_original(
    store: &Store,
    dispatch: &DispatchGuard<'_>,
    trust: crate::release_update::NativeReleaseTrust,
    record: &Record,
    attempted: &mut bool,
) -> Result<()> {
    store.validate_dispatch_guard(dispatch).map_err(persist)?;
    current_core(store, record)?;
    if !*attempted {
        if journal::latest(store, trust)?.is_some()
            || journal::original(store, trust, record.owner.request_id)?.is_some()
        {
            return Err(refusal("global install exclusion was already occupied"));
        }
        *attempted = true;
        journal::commit(store, dispatch, record)?;
    }
    if journal::latest(store, trust)?.as_ref() != Some(record)
        || journal::original(store, trust, record.owner.request_id)?.as_ref() != Some(record)
    {
        return Err(refusal("original global install claim requires recovery"));
    }
    current_core(store, record)
}
impl CoordinatorService {
    pub fn prepare_install_exclusion<'a>(
        &'a self,
        session: &CoreSession,
        previous: &'a PreservedPreviousBundle<'_, '_, '_>,
        dispatch: &'a DispatchGuard<'a>,
        directory: ArtifactStagingDirectory,
    ) -> Result<PreparedInstallExclusion<'a>> {
        self.store
            .validate_dispatch_guard(dispatch)
            .map_err(persist)?;
        crate::working_copy::check_session(self, session)?;
        if !std::ptr::eq(&self.store, previous.owner.preparation.service.store) {
            return Err(refusal("install exclusion belongs to another native Store"));
        }
        previous.revalidate_with_dispatch(dispatch)?;
        let owner = binding(previous);
        if (owner.core_instance, owner.core_generation)
            != (session.instance(), session.generation())
        {
            return Err(refusal("install exclusion belongs to an older core"));
        }
        directory.verify()?;
        outside_bundles(previous, &directory)?;
        let trust = previous.owner.preparation.service.trust;
        // Both readers fail closed on one-sided retained evidence. Even another
        // UUID cannot pass an unresolved authenticated global head.
        if journal::latest(&self.store, trust)?.is_some()
            || journal::original(&self.store, trust, owner.request_id)?.is_some()
        {
            return Err(refusal("an original install exclusion remains unresolved"));
        }
        let mut record = Record {
            format: 1,
            owner,
            operation: Uuid::new_v4(),
            preparation: previous.owner.claim.intent.preparation.clone(),
            preservation: previous.receipt().clone(),
            manifest: previous.owner.claim.intent.manifest.clone(),
            directory: directory.observation().clone(),
            intent_digest: String::new(),
        };
        record.intent_digest = journal::digest(&record)?;
        journal::validate_shape(&record)?;
        self.install_exclusion.reserve(&record.attempt())?;
        Ok(PreparedInstallExclusion {
            service: self,
            dispatch,
            directory,
            trust,
            record,
            validate: Box::new(move || previous.revalidate_with_dispatch(dispatch)),
            attempted: false,
        })
    }
    pub fn inspect_install_exclusion(
        &self,
        session: &CoreSession,
        dispatch: &DispatchGuard<'_>,
        request: Uuid,
    ) -> Result<InstallExclusionInspection> {
        self.store
            .validate_dispatch_guard(dispatch)
            .map_err(persist)?;
        crate::working_copy::check_session(self, session)?;
        if request.is_nil() {
            return Err(refusal("original install UUID is invalid"));
        }
        let native = self.install_exclusion.original()?;
        // Status can authenticate the structural inventory receipt without
        // acquiring a release publisher or granting an execution capability.
        let proof = journal::inspect(&self.store);
        let (state, durable) = match proof {
            Ok(Some(record)) => (
                if record.owner.request_id == request {
                    InstallExclusionState::OriginalRecorded
                } else {
                    InstallExclusionState::AnotherOriginalRecorded
                },
                Some(record.receipt()),
            ),
            _ if native.is_some() => (InstallExclusionState::NativeAttemptUnresolved, None),
            _ => (InstallExclusionState::EvidenceUnavailable, None),
        };
        Ok(InstallExclusionInspection {
            requested_id: request,
            state,
            durable,
            native_request_id: native.map(|v| v.request),
            recovery_required: true,
            lease_available: false,
            replacement_available: false,
        })
    }
}
impl<'owner> PreparedInstallExclusion<'owner> {
    pub fn operation_id(&self) -> Uuid {
        self.record.operation
    }
    pub fn request_id(&self) -> Uuid {
        self.record.owner.request_id
    }
    fn native(&self) -> Result<()> {
        self.service
            .store
            .validate_dispatch_guard(self.dispatch)
            .map_err(persist)?;
        self.service
            .install_exclusion
            .require(&self.record.attempt())?;
        current_core(&self.service.store, &self.record)?;
        (self.validate)()?;
        self.directory.verify()
    }
    fn recorded(&self) -> Result<()> {
        self.native()?;
        if journal::latest(&self.service.store, self.trust)?.as_ref() != Some(&self.record)
            || journal::original(&self.service.store, self.trust, self.request_id())?.as_ref()
                != Some(&self.record)
        {
            return Err(refusal("original global install claim requires recovery"));
        }
        self.native()
    }
    pub fn publish(&mut self) -> Result<InstallExclusionLease<'_, 'owner>> {
        self.native()?;
        persist_original(
            &self.service.store,
            self.dispatch,
            self.trust,
            &self.record,
            &mut self.attempted,
        )?;
        self.recorded()?;
        Ok(InstallExclusionLease { claim: self })
    }
}
impl InstallExclusionLease<'_, '_> {
    pub fn receipt(&self) -> InstallExclusionReceipt {
        self.claim.record.receipt()
    }
    pub fn revalidate(&self) -> Result<()> {
        self.claim.recorded()
    }
    pub(super) fn directory_for(
        &self,
        previous: &PreservedPreviousBundle<'_, '_, '_>,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<ArtifactStagingDirectory> {
        self.revalidate()?;
        if !std::ptr::eq(
            &self.claim.service.store,
            previous.owner.preparation.service.store,
        ) || !std::ptr::eq(self.claim.dispatch, dispatch)
            || self.claim.record.owner != binding(previous)
        {
            return Err(refusal(
                "journal reservation lacks its original native exclusion",
            ));
        }
        self.claim.directory.retained_clone()
    }
}

#[cfg(test)]
#[path = "install_exclusion_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "install_exclusion_store_tests.rs"]
mod store_tests;
