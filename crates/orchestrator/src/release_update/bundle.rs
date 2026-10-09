//! Original local extraction/signature owner. No installation or restart adoption.
use super::{
    bundle_commands, bundle_fs::PreparedTree, bundle_journal as journal,
    bundle_policy::NativeBundleTrust, persist, refusal, staging::VerifiedArtifactSource, storage,
    ArtifactStage, ArtifactStageReceipt, ArtifactStageStop, BundlePublisherObservation,
    PreparedTreeObservation, ReleaseReceipt, ReleaseUpdateService, ReleaseVersion,
    StagingDirectoryObservation,
};
use crate::{
    execution::{CoreSession, ExecutionAuthority},
    Result,
};
use codeswitch_providers::connection::inspection::MeasuredExecutable;
use codeswitch_storage::DispatchGuard;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use uuid::Uuid;

#[path = "install.rs"]
mod install;
#[path = "preservation.rs"]
pub(super) mod preservation;
pub use install::{
    InertInstallIntent, InstallIntentAcknowledgment, InstallIntentBlocker, InstallIntentPreview,
    InstallIntentReceipt, InstallIntentState, InstallLaunchHealth, InstallReplacementState,
};
pub(crate) use preservation::InstallCoordinatorSlot;
pub use preservation::{
    ExternalInstallJournal, FrozenInstallPublicationInput, InstallExclusionInspection,
    InstallExclusionLease, InstallExclusionReceipt, InstallExclusionState,
    InstallInputCompatibilityBlocker, InstallInputObservation, InstallJournalInspection,
    InstallJournalObservedState, InstallJournalReceipt, OriginalInstallIntent,
    PreparedInstallExclusion, PreparedInstallInputs, PreservedPreviousBundle,
    PreviousBundlePreservation, PreviousBundleReceipt, PreviousBundleStatus,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BundlePreparationStatus {
    Claimed,
    Verified,
    RecoveryRequired,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BundlePreparationFailure {
    Interrupted,
    ValidationOrEffectUncertain,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BundlePreparationReceipt {
    pub request_id: Uuid,
    pub revision: u64,
    pub intent_digest: String,
    pub status: BundlePreparationStatus,
    pub tree: Option<PreparedTreeObservation>,
    pub completed_checks: u8,
    pub failure: Option<BundlePreparationFailure>,
    pub observed_at_ms: u64,
    pub execution_available: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PreparationIntent {
    pub request_id: Uuid,
    pub owner_nonce: Uuid,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub stage: ArtifactStageReceipt,
    pub manifest: ReleaseReceipt,
    pub version: ReleaseVersion,
    pub directory: StagingDirectoryObservation,
    pub helper: MeasuredExecutable,
    pub tools: Vec<MeasuredExecutable>,
    pub publisher: BundlePublisherObservation,
    pub claimed_at_ms: u64,
}
pub struct BundlePreparation<'a> {
    source: VerifiedArtifactSource<'a>,
    service: ReleaseUpdateService<'a>,
    claim: journal::Record,
    prior_revision: u64,
    persistence_attempted: bool,
    reserved: bool,
    started: bool,
    deadline: Instant,
    tree: Option<PreparedTree>,
    tree_creation: Option<crate::release_update::bundle_fs::creation::TreeCreation>,
    command: Option<bundle_commands::Check>,
    completed: u8,
    pending: Option<journal::Record>,
}
/// A native owner rechecks its original durable claim before each file effect.
/// This crate-private generic boundary has no serialized or IPC constructor.
pub(super) trait EffectGate {
    fn run<T>(&self, effect: impl FnOnce() -> Result<T>) -> Result<T>;
    fn check(&self) -> Result<()> {
        self.run(|| Ok(()))
    }
}
/// Reuses only a Store-validated original guard. It neither acquires a second
/// lock nor makes a quiescence/backup claim.
pub(super) trait GuardedEffectGate {
    fn run_with_dispatch<T>(
        &self,
        dispatch: &DispatchGuard<'_>,
        effect: impl FnOnce() -> Result<T>,
    ) -> Result<T>;
}
pub(super) struct WithDispatch<'a, 'd, G> {
    pub gate: &'a G,
    pub dispatch: &'a DispatchGuard<'d>,
}
impl<G: GuardedEffectGate> EffectGate for WithDispatch<'_, '_, G> {
    fn run<T>(&self, effect: impl FnOnce() -> Result<T>) -> Result<T> {
        self.gate.run_with_dispatch(self.dispatch, effect)
    }
}
pub(super) struct Gate<'a, 's> {
    pub service: &'a ReleaseUpdateService<'s>,
    pub claim: &'a journal::Record,
    pub stop: &'a ArtifactStageStop,
    pub deadline: Instant,
    pub live_download:
        Option<&'a super::installed_identity::download_owned::DownloadEffectBinding<'s>>,
}
impl Gate<'_, '_> {
    pub fn check(&self) -> Result<()> {
        self.run(|| Ok(()))
    }
    pub fn run<T>(&self, effect: impl FnOnce() -> Result<T>) -> Result<T> {
        let dispatch = self.service.store.dispatch_guard().map_err(persist)?;
        self.run_with_dispatch(&dispatch, effect)
    }
}
impl GuardedEffectGate for Gate<'_, '_> {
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
            || journal::original(
                self.service.store,
                self.service.trust,
                self.claim.intent.request_id,
            )?
            .as_ref()
                != Some(self.claim)
            || journal::latest(self.service.store, self.service.trust)?.as_ref() != Some(self.claim)
        {
            return Err(refusal("original bundle preparation is no longer current"));
        }
        let snapshot = ExecutionAuthority::new(self.service.store).snapshot()?;
        if snapshot.core_instance != Some(self.claim.intent.core_instance)
            || snapshot.core_generation != self.claim.intent.core_generation
        {
            return Err(refusal(
                "original bundle preparation belongs to a fenced core",
            ));
        }
        storage::current_for_staging(self.service, &self.claim.intent.manifest)?;
        if let Some(binding) = self.live_download {
            binding.check(self.service.store, dispatch, false)?;
        }
        let value = effect()?;
        if let Some(binding) = self.live_download {
            binding.check(self.service.store, dispatch, false)?;
        }
        self.service
            .store
            .validate_dispatch_guard(dispatch)
            .map_err(persist)?;
        Ok(value)
    }
}
impl EffectGate for Gate<'_, '_> {
    fn run<T>(&self, effect: impl FnOnce() -> Result<T>) -> Result<T> {
        Gate::run(self, effect)
    }
}
impl ArtifactStage<'_> {
    pub fn prepare_bundle(
        &mut self,
        session: &CoreSession,
        helper: MeasuredExecutable,
        trust: NativeBundleTrust,
    ) -> Result<BundlePreparation<'_>> {
        let publisher = trust.observation()?;
        let tools = bundle_commands::measure_tools()?;
        bundle_commands::validate_measurements(&helper, &tools)?;
        codeswitch_providers::qualification::verify_file_identity(&helper)
            .map_err(|_| refusal("native verification helper changed"))?;
        let (source, service) = self.verified_source()?;
        let (prior, intent) = {
            let _gate = service.store.dispatch_guard().map_err(persist)?;
            if let Some(binding) = source.live_download() {
                binding.check(service.store, &_gate, true)?;
            }
            let id = source.original.intent.request_id;
            if journal::original(service.store, service.trust, id)?.is_some() {
                return Err(refusal(
                    "original bundle preparation is spent; inspect its receipt",
                ));
            }
            let prior = journal::latest(service.store, service.trust)?;
            if prior.as_ref().is_some_and(|r| {
                r.receipt.status != BundlePreparationStatus::Verified
                    || r.retained.len() >= journal::MAX_RETAINED
            }) {
                return Err(refusal(
                    "prior bundle preparation is unresolved or retention is full",
                ));
            }
            let snapshot = ExecutionAuthority::new(service.store).snapshot()?;
            if snapshot.core_instance != Some(session.instance())
                || snapshot.core_generation != session.generation()
            {
                return Err(refusal("bundle preparation core is not current"));
            }
            let manifest = storage::original_manifest(
                service.store,
                service.trust,
                &source.original.intent.manifest,
            )?;
            if manifest.envelope.payload.artifact.platform != super::ReleasePlatform::MacosAarch64 {
                return Err(refusal(
                    "bundle preparation supports the qualified arm64 platform only",
                ));
            }
            let intent = PreparationIntent {
                request_id: id,
                owner_nonce: Uuid::new_v4(),
                core_instance: session.instance(),
                core_generation: session.generation(),
                stage: source.original.receipt.clone(),
                manifest: source.original.intent.manifest.clone(),
                version: manifest.envelope.payload.version,
                directory: source.original.intent.directory.clone(),
                helper,
                tools,
                publisher,
                claimed_at_ms: super::now(),
            };
            (prior, intent)
        };
        let prior_revision = prior.as_ref().map_or(0, |r| r.receipt.revision);
        let mut retained = prior.map_or_else(Vec::new, |r| r.retained);
        let digest = journal::digest(&intent)?;
        retained.push(journal::Seen {
            request_id: intent.request_id,
            intent_digest: digest.clone(),
            intent_revision: prior_revision + 1,
            terminal_revision: None,
        });
        let receipt = BundlePreparationReceipt {
            request_id: intent.request_id,
            revision: prior_revision + 1,
            intent_digest: digest,
            status: BundlePreparationStatus::Claimed,
            tree: None,
            completed_checks: 0,
            failure: None,
            observed_at_ms: super::now(),
            execution_available: false,
        };
        Ok(BundlePreparation {
            source,
            service,
            claim: journal::Record {
                intent,
                receipt,
                retained,
            },
            prior_revision,
            persistence_attempted: false,
            reserved: false,
            started: false,
            deadline: Instant::now() + Duration::from_secs(300),
            tree: None,
            tree_creation: None,
            command: None,
            completed: 0,
            pending: None,
        })
    }
}
impl ReleaseUpdateService<'_> {
    pub fn inspect_bundle_preparation(&self, id: Uuid) -> Result<Option<BundlePreparationReceipt>> {
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        Ok(journal::original(self.store, self.trust, id)?.map(|r| r.receipt))
    }
}
impl BundlePreparation<'_> {
    pub fn request_id(&self) -> Uuid {
        self.claim.intent.request_id
    }
    pub fn stop_handle(&self) -> ArtifactStageStop {
        self.source.stop.clone()
    }
    fn reserve(&mut self) -> Result<()> {
        let gate = self.service.store.dispatch_guard().map_err(persist)?;
        if let Some(saved) =
            journal::original(self.service.store, self.service.trust, self.request_id())?
        {
            if !self.persistence_attempted || saved != self.claim {
                return Err(refusal("original preparation reservation differs"));
            }
            self.reserved = true;
            return Ok(());
        }
        if self.reserved
            || self.source.stop.is_cancelled()
            || Instant::now() >= self.deadline
            || journal::latest(self.service.store, self.service.trust)?
                .as_ref()
                .map_or(0, |r| r.receipt.revision)
                != self.prior_revision
        {
            return Err(refusal("original preparation reservation is unavailable"));
        }
        let snapshot = ExecutionAuthority::new(self.service.store).snapshot()?;
        if snapshot.core_instance != Some(self.claim.intent.core_instance)
            || snapshot.core_generation != self.claim.intent.core_generation
        {
            return Err(refusal("original preparation core changed"));
        }
        storage::current_for_staging(&self.service, &self.claim.intent.manifest)?;
        if let Some(binding) = self.source.live_download() {
            binding.check(self.service.store, &gate, true)?;
        }
        self.source.directory.verify()?;
        self.persistence_attempted = true;
        journal::commit(self.service.store, &gate, &self.claim)?;
        fault(1)?;
        if journal::original(self.service.store, self.service.trust, self.request_id())?.as_ref()
            != Some(&self.claim)
        {
            return Err(refusal("original preparation claim was not observed"));
        }
        self.reserved = true;
        Ok(())
    }
    pub fn run(&mut self) -> Result<BundlePreparationReceipt> {
        self.run_once(Self::execute)
    }
    fn run_once(
        &mut self,
        execute: impl FnOnce(&mut Self) -> Result<PreparedTreeObservation>,
    ) -> Result<BundlePreparationReceipt> {
        if self.started {
            return Err(refusal("original bundle preparation was already submitted"));
        }
        self.reserve()?;
        self.started = true;
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| execute(self))) {
            Ok(Ok(tree)) => self.freeze(Some(tree), None),
            _ => {
                let reason = if self.source.stop.is_cancelled() {
                    BundlePreparationFailure::Interrupted
                } else {
                    BundlePreparationFailure::ValidationOrEffectUncertain
                };
                self.cancel();
                self.freeze(None, Some(reason));
            }
        }
        self.persist()
    }
    fn execute(&mut self) -> Result<PreparedTreeObservation> {
        let stop = self.source.stop.clone();
        let gate = Gate {
            service: &self.service,
            claim: &self.claim,
            stop: &stop,
            deadline: self.deadline,
            live_download: self.source.live_download(),
        };
        let request = self.claim.intent.request_id;
        gate.run(|| {
            PreparedTree::create_retained(
                self.source.directory,
                request,
                &mut self.tree_creation,
                &mut self.tree,
            )
        })?;
        let tree = self
            .tree
            .as_mut()
            .ok_or_else(|| refusal("original preparation tree is absent"))?;
        super::bundle_archive::extract(&mut self.source, tree, &gate)?;
        let before = tree.seal(self.source.directory, &gate)?;
        for step in 0..bundle_commands::CHECKS {
            self.command =
                Some(gate.run(|| bundle_commands::Check::prepare(&self.claim, tree.path(), step))?);
            let command = self
                .command
                .as_mut()
                .ok_or_else(|| refusal("original verification command is absent"))?;
            gate.run(|| {
                tree.verify_root(self.source.directory)?;
                command.launch()
            })?;
            loop {
                if gate.run(|| {
                    tree.verify_root(self.source.directory)?;
                    command.poll()
                })? {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            self.completed = step + 1;
        }
        let after = tree.verify(self.source.directory, &gate)?;
        if after != before {
            return Err(refusal("release tree changed across verification"));
        }
        if let Some(binding) = self.source.live_download() {
            let dispatch = self.service.store.dispatch_guard().map_err(persist)?;
            binding.check(self.service.store, &dispatch, true)?;
            gate.run_with_dispatch(&dispatch, || Ok(()))?;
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
            BundlePreparationStatus::Verified
        } else {
            BundlePreparationStatus::RecoveryRequired
        };
        record.receipt.tree = tree;
        record.receipt.failure = failure;
        record.receipt.completed_checks = self.completed;
        record.receipt.observed_at_ms = super::now();
        record
            .retained
            .last_mut()
            .expect("original preparation identity")
            .terminal_revision = Some(record.receipt.revision);
        self.pending = Some(record);
    }
    fn persist(&mut self) -> Result<BundlePreparationReceipt> {
        let record = self
            .pending
            .as_ref()
            .ok_or_else(|| refusal("original preparation terminal result is absent"))?;
        let gate = self.service.store.dispatch_guard().map_err(persist)?;
        let original =
            journal::original(self.service.store, self.service.trust, self.request_id())?;
        if original.as_ref() == Some(record) {
            return Ok(record.receipt.clone());
        }
        if original.as_ref() != Some(&self.claim)
            || journal::latest(self.service.store, self.service.trust)?.as_ref()
                != Some(&self.claim)
        {
            return Err(refusal("original preparation cannot reconcile its result"));
        }
        if let Some(binding) = self
            .source
            .live_download()
            .filter(|_| record.receipt.status == BundlePreparationStatus::Verified)
        {
            // Full original content checks bracket the final candidate
            // rehash under this same guard before first terminal publication.
            // Exact previously committed ACKs above remain historical.
            binding.check(self.service.store, &gate, true)?;
            let original_gate = Gate {
                service: &self.service,
                claim: &self.claim,
                stop: &self.source.stop,
                deadline: self.deadline,
                live_download: Some(binding),
            };
            let held = WithDispatch {
                gate: &original_gate,
                dispatch: &gate,
            };
            let tree = self
                .tree
                .as_ref()
                .ok_or_else(|| refusal("original candidate tree is unavailable"))?
                .verify(self.source.directory, &held)?;
            if record.receipt.tree.as_ref() != Some(&tree) {
                return Err(refusal("original candidate changed before completion"));
            }
            binding.check(self.service.store, &gate, true)?;
        }
        journal::commit(self.service.store, &gate, record)?;
        fault(2)?;
        if journal::original(self.service.store, self.service.trust, self.request_id())?.as_ref()
            != Some(record)
        {
            return Err(refusal("original preparation completion was not observed"));
        }
        Ok(record.receipt.clone())
    }
    pub fn recover_original_result(&mut self) -> Result<BundlePreparationReceipt> {
        if !self.started {
            // A lost reservation reply may leave the exact claim durable. This
            // branch is read-only: it never retries reservation or extraction.
            if !self.persistence_attempted {
                return Err(refusal("original preparation was not submitted"));
            }
            let _guard = self.service.store.dispatch_guard().map_err(persist)?;
            let original =
                journal::original(self.service.store, self.service.trust, self.request_id())?;
            if original.as_ref() != Some(&self.claim)
                || journal::latest(self.service.store, self.service.trust)?.as_ref()
                    != Some(&self.claim)
            {
                return Err(refusal("original preparation claim is unavailable"));
            }
            return Ok(self.claim.receipt.clone());
        }
        if self.pending.is_none() {
            self.cancel();
            self.freeze(None, Some(BundlePreparationFailure::Interrupted));
        }
        self.persist()
    }
    pub fn stop(&mut self) -> Result<BundlePreparationReceipt> {
        self.cancel();
        self.recover_original_result()
    }
    fn cancel(&mut self) {
        self.source.stop.cancel();
        if let Some(command) = &mut self.command {
            command.cancel();
        }
    }
    pub fn poll_cleanup(&mut self) -> Result<bool> {
        match &mut self.command {
            Some(command) => command.poll_cleanup(),
            None => Ok(true),
        }
    }
}
impl Drop for BundlePreparation<'_> {
    fn drop(&mut self) {
        self.cancel();
    }
}
#[cfg(not(test))]
fn fault(_: u8) -> Result<()> {
    Ok(())
}
#[cfg(test)]
thread_local! {pub(super) static FAULT:std::cell::Cell<u8>=const{std::cell::Cell::new(0)};}
#[cfg(test)]
fn fault(boundary: u8) -> Result<()> {
    if FAULT.get() == boundary {
        FAULT.set(0);
        Err(persist("synthetic preparation lost ACK"))
    } else {
        Ok(())
    }
}
#[cfg(all(test, target_os = "macos"))]
#[path = "bundle_tests.rs"]
mod tests;
