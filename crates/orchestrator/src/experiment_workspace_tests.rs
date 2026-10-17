use super::*;
use crate::{
    native_qualification_experiment::*, qualification::ExecutionSurface,
    service::CoordinatorService, Actor,
};
use codeswitch_providers::{qualification::measure_launch_files, ProviderKind};
use std::{
    cell::Cell,
    fs,
    os::unix::fs::PermissionsExt,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

thread_local! { static FAULT: Cell<u8> = const { Cell::new(0) }; }
thread_local! { static ROLLBACK: Cell<u64> = const { Cell::new(0) }; }
pub(super) fn projection_read(
    store: &Store,
    id: Uuid,
    projection: codeswitch_storage::Projection,
) -> Result<codeswitch_storage::Projection> {
    let revision = ROLLBACK.get();
    if revision == 0 {
        return Ok(projection);
    }
    let evidence = store
        .load_command_evidence(&key(id), &command(id, revision))
        .map_err(persistence)?
        .ok_or_else(integrity)?;
    Ok(codeswitch_storage::Projection {
        revision,
        value: evidence.projection,
    })
}
pub(super) fn fault_before_commit() -> Result<()> {
    fault(1)
}
pub(super) fn fault_after_commit() -> Result<()> {
    fault(2)
}
pub(super) fn fail_next_after_commit() {
    FAULT.set(2);
}
fn fault(at: u8) -> Result<()> {
    if FAULT.get() == at {
        FAULT.set(0);
        return Err(Error::Persistence("Synthetic journal ACK failure".into()));
    }
    Ok(())
}
pub(super) struct Fixture {
    pub(super) dir: tempfile::TempDir,
    pub(super) service: CoordinatorService,
    pub(super) session: CoreSession,
    pub(super) candidate: MeasuredCandidateTemplate,
    pub(super) command: ReserveExperimentCommand,
}
impl Fixture {
    pub(super) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for name in ["runtime", "helper"] {
            let p = root.join(name);
            fs::write(&p, b"#!/bin/sh\nexit 99\n").unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let files = measure_launch_files(&root.join("runtime"), &root.join("helper")).unwrap();
        let candidate = MeasuredCandidateTemplate::from_measurement(
            CandidateTemplateSpec {
                provider: ProviderKind::Codex,
                runtime_version: "0.153.4".into(),
                app_version: "0.1.0".into(),
                adapter_protocol: "synthetic-v1".into(),
                startup_permission_profile: "startup-v1".into(),
                turn_permission_profile: "turn-v1".into(),
                command_template_digest: "a".repeat(64),
                environment_template_digest: "b".repeat(64),
                configuration_template_digest: "c".repeat(64),
                permission_template_digest: "d".repeat(64),
                test_spec_digest: "e".repeat(64),
                enabled_surfaces: [ExecutionSurface::CommandTool].into(),
            },
            files,
        )
        .unwrap();
        let service =
            CoordinatorService::new(Store::open(root.join("state.db"), &[197; 32]).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        Self {
            dir,
            service,
            session,
            candidate,
            command: ReserveExperimentCommand {
                command_id: Uuid::new_v4(),
                expected_revision: 0,
                actor: Actor::User,
                experiment_id: Uuid::new_v4(),
                volume_id: Uuid::new_v4(),
                workspace_id: Uuid::new_v4(),
            },
        }
    }
    pub(super) fn permit(&self) -> ExperimentReservationPermit<'_> {
        match self
            .service
            .qualification_experiments()
            .reserve(
                &self.session,
                &self.command,
                &self.candidate,
                &SyntheticExperimentFixture::boundary_canaries_v1(),
            )
            .unwrap()
        {
            ExperimentReservation::Fresh { permit, .. } => permit,
            _ => panic!("fresh only"),
        }
    }
    fn owner(&self, backend: Backend) -> ExperimentWorkspaceOwner<'_, Backend> {
        ExperimentWorkspaceService::new(&self.service.store).begin(
            &self.session,
            self.permit(),
            backend,
        )
    }
}
#[derive(Default)]
struct Counts {
    allocate: AtomicUsize,
    prepare: AtomicUsize,
    dropped: AtomicUsize,
}
struct Held(Arc<Counts>);
impl Drop for Held {
    fn drop(&mut self) {
        self.0.dropped.fetch_add(1, Ordering::SeqCst);
    }
}
type Hook = Box<dyn FnOnce(&VolumeCancellation) + Send>;
struct Backend {
    counts: Arc<Counts>,
    fail: u8,
    hook: Option<Hook>,
}
impl Backend {
    fn new() -> Self {
        Self {
            counts: Arc::new(Counts::default()),
            fail: 0,
            hook: None,
        }
    }
}
impl ExperimentWorkspaceBackend for Backend {
    type Allocation = Held;
    type Preparation = Held;
    fn allocate(
        &mut self,
        _: &ExperimentEffectIdentity,
        stop: &VolumeCancellation,
    ) -> std::result::Result<(Held, ExperimentBackendObservation), ExperimentEffectFailure> {
        self.counts.allocate.fetch_add(1, Ordering::SeqCst);
        if let Some(hook) = self.hook.take() {
            hook(stop);
        }
        if self.fail == 1 {
            return Err(ExperimentEffectFailure);
        }
        assert_ne!(self.fail, 5, "synthetic allocation panic");
        Ok((
            Held(self.counts.clone()),
            ExperimentBackendObservation {
                digest: if self.fail == 3 {
                    "invalid".into()
                } else {
                    "a".repeat(64)
                },
                fixture_manifest_digest: None,
            },
        ))
    }
    fn prepare(
        &mut self,
        identity: &ExperimentEffectIdentity,
        _: &mut Held,
        _: &VolumeCancellation,
    ) -> std::result::Result<(Held, ExperimentBackendObservation), ExperimentEffectFailure> {
        self.counts.prepare.fetch_add(1, Ordering::SeqCst);
        if self.fail == 2 {
            return Err(ExperimentEffectFailure);
        }
        assert_ne!(self.fail, 6, "synthetic preparation panic");
        Ok((
            Held(self.counts.clone()),
            ExperimentBackendObservation {
                digest: "b".repeat(64),
                fixture_manifest_digest: Some(if self.fail == 4 {
                    "c".repeat(64)
                } else {
                    identity.fixture_manifest_digest.clone()
                }),
            },
        ))
    }
}
fn calls(counts: &Counts) -> (usize, usize) {
    (
        counts.allocate.load(Ordering::SeqCst),
        counts.prepare.load(Ordering::SeqCst),
    )
}

#[test]
fn exact_intent_and_started_records_precede_each_single_effect_without_production_authority() {
    let f = Fixture::new();
    let backend = Backend::new();
    let counts = backend.counts.clone();
    let before = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    let mut owner = f.owner(backend);
    assert!(owner.record().is_none());
    assert_eq!(calls(&counts), (0, 0));
    use ExperimentWorkspacePhase::*;
    for (phase, expected_calls) in [
        (Intent, (0, 0)),
        (AllocationStarted, (0, 0)),
        (AllocationObserved, (1, 0)),
        (PreparationStarted, (1, 0)),
        (PreparedEvidence, (1, 1)),
    ] {
        assert_eq!(owner.advance().unwrap().record.phase, phase);
        assert_eq!(calls(&counts), expected_calls);
    }
    for _ in 0..3 {
        assert_eq!(owner.advance().unwrap().record.phase, PreparedEvidence);
    }
    assert_eq!(calls(&counts), (1, 1));
    assert_eq!(counts.dropped.load(Ordering::SeqCst), 0);
    assert_eq!(
        owner.record().unwrap().record.identity.experiment_id,
        f.command.experiment_id
    );
    assert!(!owner.record().unwrap().record.execution_available);
    assert_eq!(
        ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap(),
        before
    );
    for prefix in ["workspace.", crate::admission::KEY, "native.qualification."] {
        assert!(f
            .service
            .store
            .projection_keys_page(prefix, None, None, 2)
            .unwrap()
            .keys
            .is_empty());
    }
    drop(owner);
    assert_eq!(counts.dropped.load(Ordering::SeqCst), 2);
    let history = ExperimentWorkspaceService::new(&f.service.store)
        .snapshot(&f.session, f.command.experiment_id)
        .unwrap()
        .unwrap();
    assert_eq!(history.record.phase, PreparedEvidence);
    assert!(matches!(
        f.service
            .qualification_experiments()
            .reserve(
                &f.session,
                &f.command,
                &f.candidate,
                &SyntheticExperimentFixture::boundary_canaries_v1()
            )
            .unwrap(),
        ExperimentReservation::Existing(_)
    ));
}

#[test]
fn lost_ack_keeps_exact_pending_observation_and_resource_without_repeating_effect() {
    let f = Fixture::new();
    let backend = Backend::new();
    let counts = backend.counts.clone();
    let mut owner = f.owner(backend);
    owner.advance().unwrap();
    owner.advance().unwrap();
    let before = owner.record().cloned().unwrap();
    FAULT.set(2);
    assert!(owner.advance().is_err());
    assert_eq!(owner.record(), Some(&before));
    assert!(owner.persistence_pending());
    assert_eq!(calls(&counts), (1, 0));
    assert_eq!(counts.dropped.load(Ordering::SeqCst), 0);
    let published = ExperimentWorkspaceService::new(&f.service.store)
        .snapshot(&f.session, f.command.experiment_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        published.record.phase,
        ExperimentWorkspacePhase::AllocationObserved
    );
    assert_eq!(owner.advance().unwrap(), &published);
    assert_eq!(
        owner.advance().unwrap().record.phase,
        ExperimentWorkspacePhase::PreparationStarted
    );
    assert_eq!(
        owner.advance().unwrap().record.phase,
        ExperimentWorkspacePhase::PreparedEvidence
    );
    assert_eq!(calls(&counts), (1, 1));
    assert_eq!(counts.dropped.load(Ordering::SeqCst), 0);
    assert_eq!(f.service.store.replay(EVENTS, 0, 20).unwrap().len(), 5);
}

#[test]
fn before_commit_error_retains_retry_and_explicit_queued_stop_keeps_capacity() {
    for fail in [false, true] {
        let f = Fixture::new();
        let backend = Backend::new();
        let counts = backend.counts.clone();
        let mut owner = f.owner(backend);
        if fail {
            FAULT.set(1);
            assert!(owner.advance().is_err());
            assert!(owner.record().is_none());
        } else {
            owner.request_stop();
        }
        owner.advance().unwrap();
        if fail {
            assert_eq!(
                owner.advance().unwrap().record.phase,
                ExperimentWorkspacePhase::AllocationStarted
            );
            for _ in 0..3 {
                owner.advance().unwrap();
            }
            assert_eq!(
                owner.record().unwrap().record.phase,
                ExperimentWorkspacePhase::PreparedEvidence
            );
            assert_eq!(calls(&counts), (1, 1));
        } else {
            assert_eq!(
                owner.advance().unwrap().record.phase,
                ExperimentWorkspacePhase::StoppedBeforeEffects
            );
            assert_eq!(calls(&counts), (0, 0));
        }
        assert!(f
            .service
            .qualification_experiments()
            .snapshot(&f.session)
            .unwrap()
            .reserved
            .is_some());
    }
}

#[test]
fn failures_and_mismatched_fixture_observations_remain_uncertain_without_retry() {
    for fail in 1..=6 {
        let f = Fixture::new();
        let mut backend = Backend::new();
        backend.fail = fail;
        let counts = backend.counts.clone();
        let mut owner = f.owner(backend);
        for _ in 0..7 {
            owner.advance().unwrap();
        }
        let record = &owner.record().unwrap().record;
        assert_eq!(
            record.phase,
            ExperimentWorkspacePhase::ReconciliationRequired
        );
        assert_eq!(
            calls(&counts),
            if fail == 1 || fail == 3 || fail == 5 {
                (1, 0)
            } else {
                (1, 1)
            }
        );
        assert!(record.preparation.is_none());
    }
}

#[test]
fn shared_stop_during_response_preserves_observation_but_cannot_prepare() {
    let f = Fixture::new();
    let mut backend = Backend::new();
    let counts = backend.counts.clone();
    backend.hook = Some(Box::new(|stop| stop.cancel()));
    let mut owner = f.owner(backend);
    owner.advance().unwrap();
    owner.advance().unwrap();
    let record = &owner.advance().unwrap().record;
    assert_eq!(
        record.phase,
        ExperimentWorkspacePhase::ReconciliationRequired
    );
    assert!(record.stop_requested);
    assert!(record.allocation.is_some());
    owner.advance().unwrap();
    assert_eq!(calls(&counts), (1, 0));
}

#[test]
fn permit_rejects_a_different_store_even_for_same_database_and_current_core() {
    let f = Fixture::new();
    let permit = f.permit();
    let other = Store::open(f.dir.path().join("state.db"), &[197; 32]).unwrap();
    let mut owner =
        ExperimentWorkspaceService::new(&other).begin(&f.session, permit, Backend::new());
    assert!(owner.advance().is_err());
    assert!(ExperimentWorkspaceService::new(&f.service.store)
        .snapshot(&f.session, f.command.experiment_id)
        .unwrap()
        .is_none());
}

#[test]
fn restart_fences_original_owner_and_history_never_recreates_one() {
    let f = Fixture::new();
    let backend = Backend::new();
    let counts = backend.counts.clone();
    let mut owner = f.owner(backend);
    owner.advance().unwrap();
    let original = owner.record().cloned().unwrap();
    let next = f.service.begin_execution_lifecycle().unwrap();
    assert!(owner.advance().is_err());
    assert_eq!(calls(&counts), (0, 0));
    assert_eq!(owner.record(), Some(&original));
    assert_eq!(
        ExperimentWorkspaceService::new(&f.service.store)
            .snapshot(&next, f.command.experiment_id)
            .unwrap(),
        Some(original)
    );
    assert!(matches!(
        f.service
            .qualification_experiments()
            .reserve(
                &next,
                &f.command,
                &f.candidate,
                &SyntheticExperimentFixture::boundary_canaries_v1()
            )
            .unwrap(),
        ExperimentReservation::Existing(_)
    ));
}

#[test]
fn concurrent_core_change_cannot_slip_between_effect_validation_and_callback() {
    let f = Fixture::new();
    let other =
        CoordinatorService::new(Store::open(f.dir.path().join("state.db"), &[197; 32]).unwrap());
    let mut backend = Backend::new();
    let counts = backend.counts.clone();
    let (request, receiver) = std::sync::mpsc::sync_channel(1);
    let (answer, result) = std::sync::mpsc::sync_channel(1);
    let thread = std::thread::spawn(move || {
        receiver
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        answer
            .send(other.begin_execution_lifecycle().is_err())
            .unwrap();
    });
    backend.hook = Some(Box::new(move |_| {
        request.send(()).unwrap();
        assert!(result
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap());
    }));
    let mut owner = f.owner(backend);
    owner.advance().unwrap();
    owner.advance().unwrap();
    assert_eq!(
        owner.advance().unwrap().record.phase,
        ExperimentWorkspacePhase::AllocationObserved
    );
    thread.join().unwrap();
    assert_eq!(calls(&counts), (1, 0));
    assert_eq!(counts.dropped.load(Ordering::SeqCst), 0);
    f.service.begin_execution_lifecycle().unwrap();
    assert!(owner.advance().is_err());
    assert_eq!(calls(&counts), (1, 0));
}

#[test]
fn projection_tampering_and_orphaned_command_receipts_cannot_recreate_work() {
    let f = Fixture::new();
    let backend = Backend::new();
    let counts = backend.counts.clone();
    let mut owner = f.owner(backend);
    owner.advance().unwrap();
    let value = value(&owner.record().unwrap().record).unwrap();
    f.service
        .store
        .commit(
            &key(f.command.experiment_id),
            1,
            "tamper-journal",
            &value,
            &[],
        )
        .unwrap();
    assert!(owner.advance().is_err());
    assert_eq!(calls(&counts), (0, 0));
    assert!(ExperimentWorkspaceService::new(&f.service.store)
        .snapshot(&f.session, f.command.experiment_id)
        .is_err());
    let f = Fixture::new();
    let permit = f.permit();
    f.service
        .store
        .commit(
            "orphan-domain",
            0,
            &command(f.command.experiment_id, 7),
            &serde_json::json!({}),
            &[],
        )
        .unwrap();
    let mut owner =
        ExperimentWorkspaceService::new(&f.service.store).begin(&f.session, permit, Backend::new());
    assert!(owner.advance().is_err());
}

#[test]
fn intact_older_projection_cannot_hide_preserved_later_receipts() {
    let f = Fixture::new();
    let mut owner = f.owner(Backend::new());
    owner.advance().unwrap();
    owner.advance().unwrap();
    // Both original command/event receipts remain intact; only the cached
    // projection read is rolled back to its authenticated revision-1 value.
    ROLLBACK.set(1);
    assert!(ExperimentWorkspaceService::new(&f.service.store)
        .snapshot(&f.session, f.command.experiment_id)
        .is_err());
    assert!(owner.advance().is_err());
    ROLLBACK.set(0);
    assert_eq!(
        ExperimentWorkspaceService::new(&f.service.store)
            .snapshot(&f.session, f.command.experiment_id)
            .unwrap()
            .unwrap()
            .record
            .revision,
        2
    );
}

#[test]
fn infallible_construction_retains_original_inputs_before_any_storage_call() {
    let f = Fixture::new();
    let permit = f.permit();
    let gate = f.service.store.dispatch_guard().unwrap();
    let mut owner =
        ExperimentWorkspaceService::new(&f.service.store).begin(&f.session, permit, Backend::new());
    assert!(owner.persistence_pending());
    assert!(owner.record().is_none());
    drop(gate);
    owner.advance().unwrap();
    assert_eq!(
        owner.record().unwrap().record.phase,
        ExperimentWorkspacePhase::Intent
    );
}

#[test]
fn fresh_core_after_uncommitted_response_keeps_original_handles_and_cannot_publish() {
    let f = Fixture::new();
    let backend = Backend::new();
    let counts = backend.counts.clone();
    let mut owner = f.owner(backend);
    owner.advance().unwrap();
    owner.advance().unwrap();
    let original = owner.record().cloned().unwrap();
    FAULT.set(1);
    assert!(owner.advance().is_err());
    assert!(owner.persistence_pending());
    assert_eq!(owner.record(), Some(&original));
    assert_eq!(counts.dropped.load(Ordering::SeqCst), 0);
    let next = f.service.begin_execution_lifecycle().unwrap();
    assert!(owner.advance().is_err());
    assert_eq!(calls(&counts), (1, 0));
    assert_eq!(counts.dropped.load(Ordering::SeqCst), 0);
    assert_eq!(
        ExperimentWorkspaceService::new(&f.service.store)
            .snapshot(&next, f.command.experiment_id)
            .unwrap(),
        Some(original)
    );
}

#[test]
fn actual_workspace_journal_originals_are_application_owned_logical_references_only() {
    let f = Fixture::new();
    let backend = Backend::new();
    let counts = backend.counts.clone();
    let mut owner = f.owner(backend);
    for revision in 1..=5 {
        let saved = owner.advance().unwrap().clone();
        assert_eq!(saved.record.revision, revision);
        let original = f
            .service
            .store
            .read_native_experiment_workspace_original(f.command.experiment_id, revision)
            .unwrap()
            .unwrap();
        assert_eq!(original.projection, value(&saved.record).unwrap());
        let proof = f
            .service
            .store
            .authenticated_command_projection(&key(f.command.experiment_id), &saved.command_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            proof.ownership,
            InventoryOwnership {
                application: true,
                projects: vec![]
            }
        );
        assert_eq!(
            f.service
                .store
                .event_ownership(saved.event_sequence)
                .unwrap(),
            Some(proof.ownership)
        );
    }
    let ids = [
        format!("qualification.experiment.v1.{}", f.command.experiment_id),
        format!("workspace.managed.repository.v1:{}", f.command.workspace_id),
        format!("workspace.storage.volume.v1:{}", f.command.volume_id),
    ];
    let resources = application_resources(&f.service.store, &ids);
    for resource in &resources {
        assert_eq!(
            resource.resource.kind,
            InventoryResourceKind::ManagedResource
        );
        assert_eq!(resource.resource.bytes, None);
        assert!(resource.referenced_by_application);
        assert!(resource.referenced_by_projects.is_empty());
        assert!(!resource.physical_state_verified);
    }
    let saved = owner.record().unwrap().clone();
    assert_eq!(owner.advance().unwrap(), &saved);
    assert_eq!(calls(&counts), (1, 1));
    assert!(!saved.record.execution_available);
}

#[test]
fn retained_owner_recovers_exact_legacy_workspace_ack_before_any_fresh_effect() {
    let f = Fixture::new();
    let backend = Backend::new();
    let counts = backend.counts.clone();
    let mut owner = f.owner(backend);
    let record = owner.pending.as_ref().unwrap().clone();
    let original = command(f.command.experiment_id, 1);
    let guard = current(&f.service.store, &f.session).unwrap();
    // The old guarded recipe is published while the original live owner remains
    // retained. Reading history never creates a replacement permit or backend.
    f.service
        .store
        .commit_guarded(
            &key(f.command.experiment_id),
            0,
            &original,
            &value(&record).unwrap(),
            &[event(&record).unwrap()],
            &[guard],
        )
        .unwrap();
    let before = f
        .service
        .store
        .load_command_evidence(&key(f.command.experiment_id), &original)
        .unwrap()
        .unwrap();
    let events = f.service.store.replay(EVENTS, 0, 20).unwrap();
    let project = Uuid::new_v4().to_string();
    let inventory = f
        .service
        .store
        .project_deletion_inventory(&project)
        .unwrap();
    assert_eq!(owner.advance().unwrap().record, record);
    assert_eq!(calls(&counts), (0, 0));
    assert_eq!(
        f.service
            .store
            .load_command_evidence(&key(f.command.experiment_id), &original)
            .unwrap()
            .unwrap(),
        before
    );
    assert_eq!(f.service.store.replay(EVENTS, 0, 20).unwrap(), events);
    assert_eq!(
        f.service
            .store
            .project_deletion_inventory(&project)
            .unwrap(),
        inventory
    );
    assert!(matches!(
        f.service
            .store
            .authenticated_command_projection(&key(f.command.experiment_id), &original),
        Err(codeswitch_storage::Error::IntegrityFailed)
    ));
    assert_eq!(
        owner.advance().unwrap().record.phase,
        ExperimentWorkspacePhase::AllocationStarted
    );
    assert_eq!(calls(&counts), (0, 0));
    assert!(
        f.service
            .store
            .authenticated_command_projection(
                &key(f.command.experiment_id),
                &command(f.command.experiment_id, 2)
            )
            .unwrap()
            .unwrap()
            .ownership
            .application
    );
    assert_eq!(
        f.service
            .store
            .read_native_experiment_workspace_original(f.command.experiment_id, 1)
            .unwrap()
            .unwrap(),
        before
    );
}

#[test]
fn erased_declared_workspace_inventory_blocks_the_retained_owner_before_effects() {
    let f = Fixture::new();
    let backend = Backend::new();
    let counts = backend.counts.clone();
    let mut owner = f.owner(backend);
    let saved = owner.advance().unwrap().clone();
    let original = &saved.command_id;
    let c = rusqlite::Connection::open(f.dir.path().join("state.db")).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "c5".repeat(32)))
        .unwrap();
    c.pragma_update(None, "foreign_keys", false).unwrap();
    c.execute("DELETE FROM data_inventory_references WHERE (record_kind,record_id) IN (SELECT record_kind,record_id FROM data_inventory_records WHERE origin_command_id=?1)",[original]).unwrap();
    c.execute(
        "DELETE FROM data_inventory_records WHERE origin_command_id=?1",
        [original],
    )
    .unwrap();
    assert_eq!(
        c.execute(
            "DELETE FROM data_inventory_commits WHERE command_id=?1",
            [original]
        )
        .unwrap(),
        1
    );
    let count = || {
        c.query_row("SELECT count(*) FROM commands", [], |r| r.get::<_, u64>(0))
            .unwrap()
    };
    let before = count();
    assert!(f
        .service
        .store
        .load_command_evidence(&key(f.command.experiment_id), original)
        .unwrap()
        .is_some());
    assert!(owner.advance().is_err());
    assert_eq!(owner.record(), Some(&saved));
    assert_eq!(calls(&counts), (0, 0));
    assert_eq!(count(), before);
    assert!(ExperimentWorkspaceService::new(&f.service.store)
        .snapshot(&f.session, f.command.experiment_id)
        .is_err());
    assert_eq!(count(), before);
}

/// Read authenticated application resource groups from the actual complete
/// inventory scan; a deletion preview for an unrelated project excludes them.
pub(super) fn application_resources(
    store: &Store,
    identities: &[String],
) -> Vec<codeswitch_storage::InventoryResourceSummary> {
    let project = Uuid::new_v4().to_string();
    let summary = store.project_deletion_inventory(&project).unwrap();
    assert!(summary
        .resources
        .iter()
        .all(|r| !identities.contains(&r.resource.identity)));
    let mut scan = store.begin_deletion_inventory(&project).unwrap();
    let mut resources = Vec::new();
    let mut complete = false;
    for _ in 0..1000 {
        let page = scan.next_page(128).unwrap();
        for resource in page.resources {
            if identities.contains(&resource.resource.identity) {
                assert!(!resources.iter().any(
                    |prior: &codeswitch_storage::InventoryResourceSummary| prior.resource.identity
                        == resource.resource.identity
                ));
                resources.push(resource);
            }
        }
        if page.complete {
            complete = true;
            break;
        }
    }
    assert!(
        complete,
        "actual inventory scan did not complete within the original bounded allowance"
    );
    assert_eq!(
        resources.len(),
        identities.len(),
        "every exact application resource must be present once"
    );
    resources
}
