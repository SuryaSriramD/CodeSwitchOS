//! Original installed-bundle capture/copy/check owner. No replacement or launch.
use super::*;
use crate::release_update::{
    bundle_policy as policy, preservation_source::InstalledSource, ArtifactStagingDirectory,
    InstalledBundleObservation,
};

#[path = "install_external.rs"]
mod external;
#[path = "install_inputs.rs"]
mod inputs;
pub(crate) use external::InstallCoordinatorSlot;
pub use external::{
    ExternalInstallJournal, FrozenInstallPublicationInput, InstallExclusionInspection,
    InstallExclusionLease, InstallExclusionReceipt, InstallExclusionState,
    InstallJournalInspection, InstallJournalObservedState, InstallJournalReceipt,
    OriginalInstallIntent, PreparedInstallExclusion,
};
#[path = "preservation_journal.rs"]
pub(in crate::release_update) mod log;
pub use inputs::{
    InstallInputCompatibilityBlocker, InstallInputObservation, PreparedInstallInputs,
};
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviousBundleStatus {
    Claimed,
    Preserved,
    RecoveryRequired,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviousBundleReceipt {
    pub request_id: Uuid,
    pub revision: u64,
    pub intent_digest: String,
    pub status: PreviousBundleStatus,
    pub source: InstalledBundleObservation,
    pub tree: Option<PreparedTreeObservation>,
    pub completed_checks: u8,
    pub failure: Option<BundlePreparationFailure>,
    pub observed_at_ms: u64,
    pub record_compatibility_proven: bool,
    pub execution_available: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::release_update) struct Intent {
    pub request_id: Uuid,
    pub owner_nonce: Uuid,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub preparation: BundlePreparationReceipt,
    pub manifest: ReleaseReceipt,
    pub release_sequence: u64,
    pub version: ReleaseVersion,
    pub running_schema: u64,
    pub source: InstalledBundleObservation,
    pub destination: StagingDirectoryObservation,
    pub helper: MeasuredExecutable,
    pub tools: Vec<MeasuredExecutable>,
    pub publisher: BundlePublisherObservation,
    pub claimed_at_ms: u64,
}
pub struct PreviousBundlePreservation<'p, 's> {
    preparation: &'p mut BundlePreparation<'s>,
    source: InstalledSource,
    destination: ArtifactStagingDirectory,
    claim: log::Record,
    prior_revision: u64,
    persistence_attempted: bool,
    reserved: bool,
    started: bool,
    deadline: Instant,
    tree: Option<PreparedTree>,
    tree_creation: Option<crate::release_update::bundle_fs::creation::TreeCreation>,
    command: Option<bundle_commands::Check>,
    completed: u8,
    pending: Option<log::Record>,
    journal_reserved: std::cell::Cell<bool>,
}
/// Borrowed live capability. A copied receipt cannot construct or recover it.
/// It proves retained installed bytes/identity, not data-format compatibility.
pub struct PreservedPreviousBundle<'a, 'p, 's> {
    owner: &'a mut PreviousBundlePreservation<'p, 's>,
}
impl PreservedPreviousBundle<'_, '_, '_> {
    pub fn receipt(&self) -> &PreviousBundleReceipt {
        &self
            .owner
            .pending
            .as_ref()
            .expect("verified retained original")
            .receipt
    }
    pub fn revalidate(&self) -> Result<()> {
        self.owner.verify_preserved()
    }
    pub fn revalidate_with_dispatch(&self, dispatch: &DispatchGuard<'_>) -> Result<()> {
        self.owner.verify_preserved_with_dispatch(dispatch)
    }
    /// Reads only original signed resources/binaries while the physical owner
    /// remains live. Missing legacy metadata proves no compatibility. This
    /// observation still does not bind a backup or grant replacement authority.
    pub fn compatibility(
        &self,
    ) -> Result<Option<crate::release_update::BundleCompatibilityObservation>> {
        let dispatch = self
            .owner
            .preparation
            .service
            .store
            .dispatch_guard()
            .map_err(persist)?;
        self.compatibility_with_dispatch(&dispatch)
    }
    /// Same original descriptors and receipts, with no recursive acquisition.
    pub fn compatibility_with_dispatch(
        &self,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<Option<crate::release_update::BundleCompatibilityObservation>> {
        use crate::release_update::compatibility;
        use std::io::Read;
        self.revalidate_with_dispatch(dispatch)?;
        let source = &self.owner.source;
        let value = if let Some(mut resource) =
            source.compatibility_file(compatibility::RESOURCE, compatibility::MAX_RESOURCE)?
        {
            let mut bytes = Vec::new();
            resource
                .by_ref()
                .take(compatibility::MAX_RESOURCE + 1)
                .read_to_end(&mut bytes)
                .map_err(persist)?;
            let app = source
                .compatibility_file(policy::MAIN, policy::MAX_FILE)?
                .ok_or_else(|| refusal("original app absent"))?;
            let helper = source
                .compatibility_file(policy::HELPER, policy::MAX_FILE)?
                .ok_or_else(|| refusal("original helper absent"))?;
            Some(compatibility::match_resource(
                &bytes,
                &app,
                &helper,
                self.owner.claim.intent.version,
            )?)
        } else {
            None
        };
        self.revalidate_with_dispatch(dispatch)?;
        Ok(value)
    }
}
struct PreservationGate<'a, 's> {
    service: &'a ReleaseUpdateService<'s>,
    record: &'a log::Record,
    stop: &'a ArtifactStageStop,
    deadline: Instant,
}
impl EffectGate for PreservationGate<'_, '_> {
    fn run<T>(&self, effect: impl FnOnce() -> Result<T>) -> Result<T> {
        let dispatch = self.service.store.dispatch_guard().map_err(persist)?;
        self.run_with_dispatch(&dispatch, effect)
    }
}
impl GuardedEffectGate for PreservationGate<'_, '_> {
    fn run_with_dispatch<T>(
        &self,
        dispatch: &DispatchGuard<'_>,
        effect: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        self.service
            .store
            .validate_dispatch_guard(dispatch)
            .map_err(persist)?;
        if self.stop.is_cancelled()
            || Instant::now() >= self.deadline
            || log::original(
                self.service.store,
                self.service.trust,
                self.record.intent.request_id,
            )?
            .as_ref()
                != Some(self.record)
            || log::latest(self.service.store, self.service.trust)?.as_ref() != Some(self.record)
        {
            return Err(refusal("original previous-bundle owner is fenced"));
        }
        let preparation = journal::original(
            self.service.store,
            self.service.trust,
            self.record.intent.request_id,
        )?
        .ok_or_else(|| refusal("original preparation absent"))?;
        if preparation.receipt != self.record.intent.preparation
            || preparation.receipt.status != BundlePreparationStatus::Verified
        {
            return Err(refusal("original verified preparation changed"));
        }
        let core = ExecutionAuthority::new(self.service.store).snapshot()?;
        if core.core_instance != Some(self.record.intent.core_instance)
            || core.core_generation != self.record.intent.core_generation
        {
            return Err(refusal("original preservation core changed"));
        }
        storage::current_for_staging(self.service, &self.record.intent.manifest)?;
        let value = effect()?;
        self.service
            .store
            .validate_dispatch_guard(dispatch)
            .map_err(persist)?;
        Ok(value)
    }
}
impl<'s> BundlePreparation<'s> {
    pub fn prepare_previous_bundle<'p>(
        &'p mut self,
        session: &CoreSession,
        destination: ArtifactStagingDirectory,
    ) -> Result<PreviousBundlePreservation<'p, 's>> {
        let terminal = self.verified_install_input()?;
        if session.instance() != terminal.intent.core_instance
            || session.generation() != terminal.intent.core_generation
        {
            return Err(refusal("previous bundle belongs to another core"));
        }
        let stop = self.source.stop.clone();
        let gate = Gate {
            service: &self.service,
            claim: &terminal,
            stop: &stop,
            deadline: Instant::now() + Duration::from_secs(300),
            live_download: self.source.live_download(),
        };
        let source = InstalledSource::capture_current(&gate)?;
        self.prepare_previous_source(source, destination)
    }
    fn prepare_previous_source<'p>(
        &'p mut self,
        source: InstalledSource,
        destination: ArtifactStagingDirectory,
    ) -> Result<PreviousBundlePreservation<'p, 's>> {
        let terminal = self.verified_install_input()?;
        destination.verify()?;
        let source_path = &source.observation().path;
        let retained_path = &destination.observation().path;
        let candidate_path = &self.source.directory.observation().path;
        if retained_path.starts_with(source_path)
            || source_path.starts_with(retained_path)
            || retained_path.starts_with(candidate_path)
            || candidate_path.starts_with(retained_path)
            || destination.observation().device == source.observation().device
                && destination.observation().inode == source.observation().inode
        {
            return Err(refusal(
                "previous retention root must be separate from installed and candidate trees",
            ));
        }
        let (prior, intent) = {
            let _guard = self.service.store.dispatch_guard().map_err(persist)?;
            if log::original(self.service.store, self.service.trust, self.request_id())?.is_some() {
                return Err(refusal(
                    "original previous-bundle request is spent; inspect it",
                ));
            }
            let prior = log::latest(self.service.store, self.service.trust)?;
            if prior.as_ref().is_some_and(|r| {
                r.receipt.status != PreviousBundleStatus::Preserved
                    || r.retained.len() >= log::MAX_RETAINED
            }) {
                return Err(refusal("prior previous-bundle owner is unresolved or full"));
            }
            let intent = Intent {
                request_id: self.request_id(),
                owner_nonce: Uuid::new_v4(),
                core_instance: terminal.intent.core_instance,
                core_generation: terminal.intent.core_generation,
                preparation: terminal.receipt,
                manifest: terminal.intent.manifest,
                release_sequence: self.service.installed.release_sequence,
                version: self.service.installed.version,
                running_schema: codeswitch_storage::supported_schema_version() as u64,
                source: source.observation().clone(),
                destination: destination.observation().clone(),
                helper: terminal.intent.helper,
                tools: terminal.intent.tools,
                publisher: terminal.intent.publisher,
                claimed_at_ms: crate::release_update::now(),
            };
            (prior, intent)
        };
        let revision = prior.as_ref().map_or(0, |r| r.receipt.revision);
        let digest = log::digest(&intent)?;
        let mut retained = prior.map_or_else(Vec::new, |r| r.retained);
        retained.push(log::Seen {
            request_id: intent.request_id,
            intent_digest: digest.clone(),
            intent_revision: revision + 1,
            terminal_revision: None,
        });
        let receipt = PreviousBundleReceipt {
            request_id: intent.request_id,
            revision: revision + 1,
            intent_digest: digest,
            status: PreviousBundleStatus::Claimed,
            source: intent.source.clone(),
            tree: None,
            completed_checks: 0,
            failure: None,
            observed_at_ms: crate::release_update::now(),
            record_compatibility_proven: false,
            execution_available: false,
        };
        Ok(PreviousBundlePreservation {
            preparation: self,
            source,
            destination,
            claim: log::Record {
                intent,
                receipt,
                retained,
            },
            prior_revision: revision,
            persistence_attempted: false,
            reserved: false,
            started: false,
            deadline: Instant::now() + Duration::from_secs(600),
            tree: None,
            tree_creation: None,
            command: None,
            completed: 0,
            pending: None,
            journal_reserved: std::cell::Cell::new(false),
        })
    }
}
impl<'p, 's> PreviousBundlePreservation<'p, 's> {
    pub fn request_id(&self) -> Uuid {
        self.claim.intent.request_id
    }
    fn reserve(&mut self) -> Result<()> {
        let service = &self.preparation.service;
        let guard = service.store.dispatch_guard().map_err(persist)?;
        if let Some(saved) = log::original(service.store, service.trust, self.request_id())? {
            if !self.persistence_attempted || saved != self.claim {
                return Err(refusal("original preservation reservation differs"));
            }
            self.reserved = true;
            return Ok(());
        }
        if self.reserved
            || self.preparation.source.stop.is_cancelled()
            || Instant::now() >= self.deadline
            || log::latest(service.store, service.trust)?
                .as_ref()
                .map_or(0, |r| r.receipt.revision)
                != self.prior_revision
        {
            return Err(refusal("original preservation reservation unavailable"));
        }
        let preparation = journal::original(service.store, service.trust, self.request_id())?
            .ok_or_else(|| refusal("original preparation absent"))?;
        if preparation.receipt != self.claim.intent.preparation {
            return Err(refusal("original preparation changed"));
        }
        let core = ExecutionAuthority::new(service.store).snapshot()?;
        if core.core_instance != Some(self.claim.intent.core_instance)
            || core.core_generation != self.claim.intent.core_generation
        {
            return Err(refusal("original preservation core changed"));
        }
        storage::current_for_staging(service, &self.claim.intent.manifest)?;
        self.source.verify_root()?;
        self.destination.verify()?;
        self.persistence_attempted = true;
        log::commit(service.store, &guard, &self.claim)?;
        fault(1)?;
        if log::original(service.store, service.trust, self.request_id())?.as_ref()
            != Some(&self.claim)
        {
            return Err(refusal("original preservation claim was not observed"));
        }
        self.reserved = true;
        Ok(())
    }
    pub fn run(&mut self) -> Result<PreviousBundleReceipt> {
        self.run_once(Self::execute)
    }
    fn run_once(
        &mut self,
        execute: impl FnOnce(&mut Self) -> Result<PreparedTreeObservation>,
    ) -> Result<PreviousBundleReceipt> {
        if self.started {
            return Err(refusal("original preservation was already submitted"));
        }
        self.reserve()?;
        self.started = true;
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| execute(self))) {
            Ok(Ok(tree)) => self.freeze(Some(tree), None),
            _ => {
                let failure = if self.preparation.source.stop.is_cancelled() {
                    BundlePreparationFailure::Interrupted
                } else {
                    BundlePreparationFailure::ValidationOrEffectUncertain
                };
                self.cancel();
                self.freeze(None, Some(failure));
            }
        }
        self.persist()
    }
    fn execute(&mut self) -> Result<PreparedTreeObservation> {
        let stop = self.preparation.source.stop.clone();
        let gate = PreservationGate {
            service: &self.preparation.service,
            record: &self.claim,
            stop: &stop,
            deadline: self.deadline,
        };
        self.source.verify(&gate)?;
        // Check the actual installed source before copying and the retained
        // destination afterward. Both use original measured fixed executables.
        let source_parent = self
            .claim
            .intent
            .source
            .path
            .parent()
            .ok_or_else(|| refusal("installed source parent absent"))?;
        for step in 0..bundle_commands::CHECKS {
            self.command = Some(gate.run(|| {
                bundle_commands::Check::prepare_preservation(
                    &self.claim,
                    source_parent,
                    self.source.verification_directory()?,
                    step,
                )
            })?);
            let command = self
                .command
                .as_mut()
                .ok_or_else(|| refusal("original preservation child absent"))?;
            gate.run(|| {
                self.source.verify_root()?;
                command.launch()
            })?;
            loop {
                if gate.run(|| {
                    self.source.verify_root()?;
                    command.poll()
                })? {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            self.completed = step + 1;
        }
        self.source.verify(&gate)?;
        let request = self.claim.intent.request_id;
        gate.run(|| {
            PreparedTree::create_retained(
                &self.destination,
                request,
                &mut self.tree_creation,
                &mut self.tree,
            )
        })?;
        let tree = self
            .tree
            .as_mut()
            .ok_or_else(|| refusal("original retained tree absent"))?;
        self.source.copy_into(tree, &gate)?;
        let before = tree.seal(&self.destination, &gate)?;
        for step in bundle_commands::CHECKS..bundle_commands::CHECKS * 2 {
            self.command = Some(gate.run(|| {
                bundle_commands::Check::prepare_preservation(
                    &self.claim,
                    tree.path(),
                    tree.verification_directory()?,
                    step,
                )
            })?);
            let command = self
                .command
                .as_mut()
                .ok_or_else(|| refusal("original retention check absent"))?;
            gate.run(|| {
                self.source.verify_root()?;
                tree.verify_root(&self.destination)?;
                command.launch()
            })?;
            loop {
                if gate.run(|| {
                    self.source.verify_root()?;
                    tree.verify_root(&self.destination)?;
                    command.poll()
                })? {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            self.completed = step + 1;
        }
        self.source.verify(&gate)?;
        let after = tree.verify(&self.destination, &gate)?;
        if before != after {
            return Err(refusal(
                "retained previous bundle changed across verification",
            ));
        }
        Ok(after)
    }
    fn freeze(
        &mut self,
        tree: Option<PreparedTreeObservation>,
        failure: Option<BundlePreparationFailure>,
    ) {
        if self.pending.is_some() {
            return;
        }
        let mut record = self.claim.clone();
        record.receipt.revision += 1;
        record.receipt.status = if tree.is_some() {
            PreviousBundleStatus::Preserved
        } else {
            PreviousBundleStatus::RecoveryRequired
        };
        record.receipt.tree = tree;
        record.receipt.failure = failure;
        record.receipt.completed_checks = self.completed;
        record.receipt.observed_at_ms = crate::release_update::now();
        record
            .retained
            .last_mut()
            .expect("retained original identity")
            .terminal_revision = Some(record.receipt.revision);
        self.pending = Some(record);
    }
    fn persist(&mut self) -> Result<PreviousBundleReceipt> {
        let record = self
            .pending
            .as_ref()
            .ok_or_else(|| refusal("original preservation terminal absent"))?;
        let service = &self.preparation.service;
        let guard = service.store.dispatch_guard().map_err(persist)?;
        let original = log::original(service.store, service.trust, self.request_id())?;
        if original.as_ref() == Some(record) {
            return Ok(record.receipt.clone());
        }
        if original.as_ref() != Some(&self.claim)
            || log::latest(service.store, service.trust)?.as_ref() != Some(&self.claim)
        {
            return Err(refusal("original preservation requires reconciliation"));
        }
        log::commit(service.store, &guard, record)?;
        fault(2)?;
        if log::original(service.store, service.trust, self.request_id())?.as_ref() != Some(record)
        {
            return Err(refusal("original preservation result not observed"));
        }
        Ok(record.receipt.clone())
    }
    pub fn recover_original_result(&mut self) -> Result<PreviousBundleReceipt> {
        if !self.started {
            return Err(refusal("original preservation was not submitted"));
        }
        if self.pending.is_none() {
            self.cancel();
            self.freeze(None, Some(BundlePreparationFailure::Interrupted));
        }
        self.persist()
    }
    fn verify_preserved(&self) -> Result<()> {
        let dispatch = self
            .preparation
            .service
            .store
            .dispatch_guard()
            .map_err(persist)?;
        self.verify_preserved_with_dispatch(&dispatch)
    }
    fn verify_preserved_with_dispatch(&self, dispatch: &DispatchGuard<'_>) -> Result<()> {
        self.preparation
            .verified_install_input_with_dispatch(dispatch)?;
        let record = self
            .pending
            .as_ref()
            .filter(|r| {
                r.receipt.status == PreviousBundleStatus::Preserved
                    && self.completed == bundle_commands::CHECKS * 2
            })
            .ok_or_else(|| refusal("original successful previous-bundle owner absent"))?;
        let original_gate = PreservationGate {
            service: &self.preparation.service,
            record,
            stop: &self.preparation.source.stop,
            deadline: self.deadline,
        };
        let gate = WithDispatch {
            gate: &original_gate,
            dispatch,
        };
        self.source.verify(&gate)?;
        let observed = self
            .tree
            .as_ref()
            .ok_or_else(|| refusal("original retained descriptor absent"))?
            .verify(&self.destination, &gate)?;
        if record.receipt.tree.as_ref() != Some(&observed) {
            return Err(refusal("original previous bundle changed"));
        }
        Ok(())
    }
    pub fn verified<'a>(&'a mut self) -> Result<PreservedPreviousBundle<'a, 'p, 's>> {
        self.verify_preserved()?;
        Ok(PreservedPreviousBundle { owner: self })
    }
    pub fn verified_with_dispatch<'a>(
        &'a mut self,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<PreservedPreviousBundle<'a, 'p, 's>> {
        self.verify_preserved_with_dispatch(dispatch)?;
        Ok(PreservedPreviousBundle { owner: self })
    }
    pub fn stop(&mut self) -> Result<PreviousBundleReceipt> {
        self.cancel();
        self.recover_original_result()
    }
    fn cancel(&mut self) {
        self.preparation.source.stop.cancel();
        if let Some(command) = &mut self.command {
            command.cancel();
        }
    }
    pub fn poll_cleanup(&mut self) -> Result<bool> {
        self.command.as_mut().map_or(Ok(true), |c| c.poll_cleanup())
    }
}
impl Drop for PreviousBundlePreservation<'_, '_> {
    fn drop(&mut self) {
        self.cancel();
    }
}
impl ReleaseUpdateService<'_> {
    pub fn inspect_previous_bundle(&self, id: Uuid) -> Result<Option<PreviousBundleReceipt>> {
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        Ok(log::original(self.store, self.trust, id)?.map(|r| r.receipt))
    }
}
#[cfg(not(test))]
fn fault(_: u8) -> Result<()> {
    Ok(())
}
#[cfg(test)]
thread_local! {static FAULT:std::cell::Cell<u8>=const{std::cell::Cell::new(0)};}
#[cfg(test)]
fn fault(n: u8) -> Result<()> {
    if FAULT.get() == n {
        FAULT.set(0);
        Err(persist("synthetic preservation lost ACK"))
    } else {
        Ok(())
    }
}

#[cfg(all(test, target_os = "macos"))]
#[path = "preservation_tests.rs"]
mod tests;
