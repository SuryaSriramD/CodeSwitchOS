use super::*;
use crate::{
    execution::ExecutionAuthority,
    experiment_workspace::{
        ExperimentBackendObservation, ExperimentEffectFailure, ExperimentWorkspaceBackend,
        ExperimentWorkspaceOwner, ExperimentWorkspaceService,
    },
    native_qualification_experiment::*,
    Actor,
};
use codeswitch_providers::{qualification::measure_launch_files, ProviderKind};
use codeswitch_storage::Store;
use codeswitch_workspace::VolumeCancellation;
use std::{
    os::unix::fs::PermissionsExt,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

struct Fixture {
    dir: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
    candidate: MeasuredCandidateTemplate,
    command: ReserveExperimentCommand,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for name in ["private-runtime", "private-helper"] {
            std::fs::write(root.join(name), b"inert measured fixture; never executed").unwrap();
            std::fs::set_permissions(root.join(name), std::fs::Permissions::from_mode(0o700))
                .unwrap();
        }
        let candidate = MeasuredCandidateTemplate::from_measurement(
            CandidateTemplateSpec {
                provider: ProviderKind::Codex,
                runtime_version: "0.153.4".into(),
                app_version: "0.1.0".into(),
                adapter_protocol: "synthetic-v1".into(),
                startup_permission_profile: "private-startup".into(),
                turn_permission_profile: "private-turn".into(),
                command_template_digest: "a".repeat(64),
                environment_template_digest: "b".repeat(64),
                configuration_template_digest: "c".repeat(64),
                permission_template_digest: "d".repeat(64),
                test_spec_digest: "e".repeat(64),
                enabled_surfaces: Default::default(),
            },
            measure_launch_files(&root.join("private-runtime"), &root.join("private-helper"))
                .unwrap(),
        )
        .unwrap();
        let service = CoordinatorService::new(Store::open(root.join("app.db"), &[63; 32]).unwrap());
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
    fn permit(&self) -> ExperimentReservationPermit<'_> {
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
    fn read(&self) -> ExperimentWorkspaceView {
        self.service
            .experiment_workspace_view(&self.session)
            .unwrap()
    }
    fn facts(&self) -> serde_json::Value {
        serde_json::json!({
            "outbox": self.service.store.pending_outbox(100).unwrap(),
            "authority": ExecutionAuthority::new(&self.service.store).snapshot().unwrap(),
        })
    }
}
#[derive(Default)]
struct Backend {
    calls: Arc<AtomicUsize>,
    fail: bool,
}
impl ExperimentWorkspaceBackend for Backend {
    type Allocation = ();
    type Preparation = ();
    fn allocate(
        &mut self,
        _: &ExperimentEffectIdentity,
        _: &VolumeCancellation,
    ) -> std::result::Result<((), ExperimentBackendObservation), ExperimentEffectFailure> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail {
            return Err(ExperimentEffectFailure);
        }
        Ok((
            (),
            ExperimentBackendObservation {
                digest: "a".repeat(64),
                fixture_manifest_digest: None,
            },
        ))
    }
    fn prepare(
        &mut self,
        identity: &ExperimentEffectIdentity,
        _: &mut (),
        _: &VolumeCancellation,
    ) -> std::result::Result<((), ExperimentBackendObservation), ExperimentEffectFailure> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok((
            (),
            ExperimentBackendObservation {
                digest: "b".repeat(64),
                fixture_manifest_digest: Some(identity.fixture_manifest_digest.clone()),
            },
        ))
    }
}

#[test]
fn empty_and_reserved_without_journal_are_distinct_and_read_only() {
    let f = Fixture::new();
    let before = f.facts();
    let empty = f.read();
    assert_eq!(empty.state, ExperimentWorkspaceViewState::Empty);
    assert!(empty.reserved.is_none() && empty.journal.is_none());
    assert_eq!(empty.reservation_revision, 0);
    assert_eq!(empty.read_core_instance, f.session.instance());
    assert!(!empty.execution_available);
    assert_eq!(f.facts(), before);
    let _permit = f.permit();
    let before = f.facts();
    let reserved = f.read();
    assert_eq!(
        reserved.state,
        ExperimentWorkspaceViewState::ReservedWithoutJournal
    );
    assert_eq!(reserved.reservation_revision, 1);
    assert!(reserved.journal.is_none());
    assert_eq!(
        reserved.reserved.unwrap().identity.experiment_id,
        f.command.experiment_id
    );
    assert_eq!(f.facts(), before);
}

#[test]
fn each_committed_phase_has_exact_sources_and_only_path_free_backend_facts() {
    let f = Fixture::new();
    let backend = Backend::default();
    let calls = backend.calls.clone();
    let mut owner = f.owner(backend);
    for phase in [
        ExperimentWorkspacePhase::Intent,
        ExperimentWorkspacePhase::AllocationStarted,
        ExperimentWorkspacePhase::AllocationObserved,
        ExperimentWorkspacePhase::PreparationStarted,
        ExperimentWorkspacePhase::PreparedEvidence,
    ] {
        let expected = owner.advance().unwrap().clone();
        assert_eq!(expected.record.phase, phase);
        let before = f.facts();
        let calls_before = calls.load(Ordering::SeqCst);
        let view = f.read();
        assert_eq!(view.state, ExperimentWorkspaceViewState::SavedJournal);
        let journal = view.journal.as_ref().unwrap();
        assert_eq!(journal.phase, phase);
        assert_eq!(journal.revision, expected.record.revision);
        assert_eq!(journal.source.command_id, expected.command_id);
        assert_eq!(journal.source.event_id, expected.event_id);
        assert_eq!(journal.source.event_sequence, expected.event_sequence);
        assert_eq!(journal.source.revision, expected.record.revision);
        assert_eq!(
            journal.allocation_may_have_started,
            expected.record.allocation_may_have_started
        );
        assert_eq!(
            journal.preparation_may_have_started,
            expected.record.preparation_may_have_started
        );
        let serialized = serde_json::to_string(&view).unwrap();
        for private in [
            "private-runtime",
            "private-helper",
            "private-startup",
            "private-turn",
            "path",
            "handle",
            "configurationTemplateDigest",
        ] {
            assert!(!serialized.contains(private));
        }
        assert!(!view.execution_available);
        assert_eq!(f.facts(), before);
        assert_eq!(calls.load(Ordering::SeqCst), calls_before);
    }
    let view = f.read();
    let journal = view.journal.unwrap();
    assert_eq!(
        journal.allocation_digest.as_deref(),
        Some("a".repeat(64).as_str())
    );
    assert_eq!(
        journal.preparation_digest.as_deref(),
        Some("b".repeat(64).as_str())
    );
    assert_eq!(
        journal.preparation_fixture_manifest_digest,
        Some(view.reserved.unwrap().identity.fixture_manifest_digest)
    );
}

#[test]
fn stop_before_effects_and_backend_uncertainty_are_saved_facts_not_live_authority() {
    for fail in [false, true] {
        let f = Fixture::new();
        let mut owner = f.owner(Backend {
            fail,
            ..Default::default()
        });
        owner.advance().unwrap();
        if fail {
            owner.advance().unwrap();
            owner.advance().unwrap();
        } else {
            owner.request_stop();
            owner.advance().unwrap();
        }
        let before = f.facts();
        let view = f.read();
        let journal = view.journal.unwrap();
        assert_eq!(
            journal.phase,
            if fail {
                ExperimentWorkspacePhase::ReconciliationRequired
            } else {
                ExperimentWorkspacePhase::StoppedBeforeEffects
            }
        );
        assert!(journal.stop_requested);
        assert_eq!(journal.allocation_may_have_started, fail);
        assert!(!view.execution_available);
        assert_eq!(f.facts(), before);
    }
}

#[test]
fn reopened_history_keeps_original_core_and_fences_stale_reader_without_replay() {
    let f = Fixture::new();
    let mut owner = f.owner(Backend::default());
    owner.advance().unwrap();
    let original = serde_json::to_value(f.read()).unwrap();
    drop(owner);
    let reopened =
        CoordinatorService::new(Store::open(f.dir.path().join("app.db"), &[63; 32]).unwrap());
    let next = reopened.begin_execution_lifecycle().unwrap();
    assert!(f.service.experiment_workspace_view(&f.session).is_err());
    let before = serde_json::to_value(reopened.store.pending_outbox(100).unwrap()).unwrap();
    let mut read =
        serde_json::to_value(reopened.experiment_workspace_view(&next).unwrap()).unwrap();
    assert_ne!(read["readCoreInstance"], original["readCoreInstance"]);
    assert_eq!(
        read["reserved"]["identity"]["coreInstance"],
        original["reserved"]["identity"]["coreInstance"]
    );
    read["readCoreInstance"] = original["readCoreInstance"].clone();
    read["readCoreGeneration"] = original["readCoreGeneration"].clone();
    assert_eq!(read, original);
    assert_eq!(
        serde_json::to_value(reopened.store.pending_outbox(100).unwrap()).unwrap(),
        before
    );
}

#[test]
fn orphan_projection_or_immutable_receipt_cannot_appear_as_empty() {
    for (receipt_only, reserved) in [(false, false), (true, false), (false, true), (true, true)] {
        let f = Fixture::new();
        let _permit = reserved.then(|| f.permit());
        let key = if receipt_only {
            "unrelated".into()
        } else {
            format!(
                "qualification.experiment.workspace.v1.{}",
                f.command.experiment_id
            )
        };
        let command = if receipt_only {
            format!("experiment-workspace:{}:1", f.command.experiment_id)
        } else {
            "other-command".into()
        };
        f.service
            .store
            .commit(&key, 0, &command, &serde_json::json!({}), &[])
            .unwrap();
        let before = f.facts();
        assert!(f.service.experiment_workspace_view(&f.session).is_err());
        assert_eq!(f.facts(), before);
    }
}

#[test]
fn journal_index_overflow_fails_closed_without_reading_or_mutating_payloads() {
    for receipt_index in [false, true] {
        let f = Fixture::new();
        let _permit = f.permit();
        for i in 0..if receipt_index { 9 } else { 3 } {
            let key = if receipt_index {
                format!("unrelated-{i}")
            } else {
                format!("qualification.experiment.workspace.v1.{}", Uuid::new_v4())
            };
            let command = if receipt_index {
                format!("experiment-workspace:{}:1", Uuid::new_v4())
            } else {
                format!("unrelated-{i}")
            };
            f.service
                .store
                .commit(
                    &key,
                    0,
                    &command,
                    &serde_json::json!({"unsupported":true}),
                    &[],
                )
                .unwrap();
        }
        let before = f.facts();
        assert!(f.service.experiment_workspace_view(&f.session).is_err());
        assert_eq!(f.facts(), before);
    }
}

#[test]
fn foreign_or_extra_journal_ids_cannot_hide_beside_valid_history() {
    for command in [
        format!("experiment-workspace:{}:1", Uuid::new_v4()),
        "experiment-workspace:malformed".into(),
    ] {
        let f = Fixture::new();
        let mut owner = f.owner(Backend::default());
        owner.advance().unwrap();
        f.service
            .store
            .commit("unrelated", 0, &command, &serde_json::json!({}), &[])
            .unwrap();
        assert!(f.service.experiment_workspace_view(&f.session).is_err());
    }
}

#[test]
fn corrupt_current_projection_is_not_rendered_as_authenticated_history() {
    let f = Fixture::new();
    let mut owner = f.owner(Backend::default());
    let record = owner.advance().unwrap().record.clone();
    let key = format!(
        "qualification.experiment.workspace.v1.{}",
        f.command.experiment_id
    );
    let mut value = serde_json::to_value(record).unwrap();
    value["stopRequested"] = serde_json::json!(true);
    f.service
        .store
        .commit(&key, 1, "tampered-projection", &value, &[])
        .unwrap();
    let before = f.facts();
    assert!(f.service.experiment_workspace_view(&f.session).is_err());
    assert_eq!(f.facts(), before);
}
