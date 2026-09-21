use super::*;
use crate::{native_qualification_experiment::*, Actor};
use codeswitch_providers::qualification::measure_launch_files;
use codeswitch_storage::Store;
use std::os::unix::fs::PermissionsExt;

fn fixture() -> (tempfile::TempDir, CoordinatorService, CoreSession) {
    let dir = tempfile::tempdir().unwrap();
    let service =
        CoordinatorService::new(Store::open(dir.path().join("app.db"), &[93; 32]).unwrap());
    let session = service.begin_execution_lifecycle().unwrap();
    (dir, service, session)
}

fn reserve(dir: &std::path::Path, service: &CoordinatorService, session: &CoreSession) -> Uuid {
    let root = dir.canonicalize().unwrap();
    let runtime = root.join("private-runtime-path");
    let helper = root.join("private-helper-path");
    for path in [&runtime, &helper] {
        std::fs::write(path, b"synthetic inert file, never executed").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let candidate = MeasuredCandidateTemplate::from_measurement(
        CandidateTemplateSpec {
            provider: ProviderKind::Codex,
            runtime_version: "0.153.4".into(),
            app_version: "0.1.0".into(),
            adapter_protocol: "synthetic-v1".into(),
            startup_permission_profile: "synthetic-startup-v1".into(),
            turn_permission_profile: "synthetic-turn-v1".into(),
            command_template_digest: "a".repeat(64),
            environment_template_digest: "b".repeat(64),
            configuration_template_digest: "c".repeat(64),
            permission_template_digest: "d".repeat(64),
            test_spec_digest: "e".repeat(64),
            enabled_surfaces: Default::default(),
        },
        measure_launch_files(&runtime, &helper).unwrap(),
    )
    .unwrap();
    let id = Uuid::new_v4();
    let command = ReserveExperimentCommand {
        command_id: Uuid::new_v4(),
        expected_revision: 0,
        actor: Actor::User,
        experiment_id: id,
        volume_id: Uuid::new_v4(),
        workspace_id: Uuid::new_v4(),
    };
    assert!(matches!(
        service
            .qualification_experiments()
            .reserve(
                session,
                &command,
                &candidate,
                &SyntheticExperimentFixture::boundary_canaries_v1()
            )
            .unwrap(),
        ExperimentReservation::Fresh { .. }
    ));
    id
}

#[test]
fn empty_read_preserves_events_and_rejects_stale_core() {
    let (_dir, service, session) = fixture();
    let before = serde_json::to_value(service.store.pending_outbox(100).unwrap()).unwrap();
    let view = service.qualification_experiment_view(&session).unwrap();
    assert_eq!(view.revision, 0);
    assert!(view.reserved.is_none());
    assert_eq!(
        serde_json::to_value(service.store.pending_outbox(100).unwrap()).unwrap(),
        before
    );
    let replacement = service.begin_execution_lifecycle().unwrap();
    assert!(service.qualification_experiment_view(&session).is_err());
    assert!(service
        .qualification_experiment_view(&replacement)
        .unwrap()
        .reserved
        .is_none());
}

#[test]
fn historical_read_is_path_free_unchanged_after_restart_and_has_no_effects() {
    let (dir, service, session) = fixture();
    let id = reserve(dir.path(), &service, &session);
    let before = serde_json::to_value(service.store.pending_outbox(100).unwrap()).unwrap();
    let encoded =
        serde_json::to_value(service.qualification_experiment_view(&session).unwrap()).unwrap();
    let reservation = &encoded["reserved"];
    assert_eq!(reservation["experimentId"], id.to_string());
    for field in [
        "executionAvailable",
        "nativeEffectsStarted",
        "capacityPhysicallyAllocated",
    ] {
        assert_eq!(reservation[field], false);
    }
    assert_eq!(reservation.as_object().unwrap().len(), 15);
    let text = encoded.to_string();
    for excluded in [
        "private-runtime-path",
        "private-helper-path",
        "measuredAtMs",
        "startupPermissionProfile",
        "environmentTemplateDigest",
        "sourceRoot",
    ] {
        assert!(!text.contains(excluded));
    }
    assert_eq!(
        serde_json::to_value(service.store.pending_outbox(100).unwrap()).unwrap(),
        before
    );
    drop(service);
    let service =
        CoordinatorService::new(Store::open(dir.path().join("app.db"), &[93; 32]).unwrap());
    let restarted = service.begin_execution_lifecycle().unwrap();
    let before = serde_json::to_value(service.store.pending_outbox(100).unwrap()).unwrap();
    assert_eq!(
        serde_json::to_value(service.qualification_experiment_view(&restarted).unwrap()).unwrap(),
        encoded
    );
    assert_eq!(
        serde_json::to_value(service.store.pending_outbox(100).unwrap()).unwrap(),
        before
    );
}

#[test]
fn orphaned_evidence_never_appears_as_empty_capacity() {
    let (_dir, service, session) = fixture();
    service
        .store
        .commit(
            "qualification.experiment.capacity.v1",
            0,
            "orphan-fixture",
            &serde_json::json!({}),
            &[],
        )
        .unwrap();
    assert!(service.qualification_experiment_view(&session).is_err());
}
