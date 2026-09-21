//! Synthetic encrypted-ledger tests only. No provider/native-volume operation.
use super::*;
use codeswitch_providers::qualification::measure_launch_files;
use std::{
    cell::Cell,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Barrier},
    thread,
    time::{Duration, Instant},
};
const TEST_KEY: [u8; 32] = [173; 32];
thread_local! { static FAULT: Cell<u8> = const { Cell::new(0) }; }
pub(super) fn fault_before_commit() -> Result<()> {
    fault(1, 3)
}
pub(super) fn fault_after_commit() -> Result<()> {
    fault(2, 4)
}
fn fault(error: u8, death: u8) -> Result<()> {
    let mode = FAULT.get();
    if mode == death {
        std::process::exit(i32::from(70 + death));
    }
    if mode == error {
        FAULT.set(0);
        return Err(Error::Persistence(
            "Injected unavailable reservation acknowledgment".into(),
        ));
    }
    Ok(())
}
struct Fixture {
    directory: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
    candidate: MeasuredCandidateTemplate,
    fixture: SyntheticExperimentFixture,
    command: ReserveExperimentCommand,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let candidate = candidate(&root);
        let service =
            CoordinatorService::new(Store::open(root.join("ledger.db"), &TEST_KEY).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        Self {
            directory,
            service,
            session,
            candidate,
            fixture: SyntheticExperimentFixture::boundary_canaries_v1(),
            command: command(),
        }
    }
    fn reserve(&self) -> Result<ExperimentReservation<'_>> {
        self.service.qualification_experiments().reserve(
            &self.session,
            &self.command,
            &self.candidate,
            &self.fixture,
        )
    }
    fn path(&self) -> PathBuf {
        self.directory.path().join("ledger.db")
    }
}
fn command() -> ReserveExperimentCommand {
    ReserveExperimentCommand {
        command_id: Uuid::new_v4(),
        expected_revision: 0,
        actor: Actor::User,
        experiment_id: Uuid::new_v4(),
        volume_id: Uuid::new_v4(),
        workspace_id: Uuid::new_v4(),
    }
}
fn copy_command(c: &ReserveExperimentCommand) -> ReserveExperimentCommand {
    ReserveExperimentCommand {
        command_id: c.command_id,
        expected_revision: c.expected_revision,
        actor: c.actor.clone(),
        experiment_id: c.experiment_id,
        volume_id: c.volume_id,
        workspace_id: c.workspace_id,
    }
}
fn spec() -> CandidateTemplateSpec {
    CandidateTemplateSpec {
        provider: ProviderKind::Codex,
        runtime_version: "0.153.4".into(),
        app_version: "0.1.0".into(),
        adapter_protocol: "codex-boundary-intended-v1".into(),
        startup_permission_profile: "startup-restricted-v1".into(),
        turn_permission_profile: "worker-restricted-v1".into(),
        command_template_digest: "a".repeat(64),
        environment_template_digest: "b".repeat(64),
        configuration_template_digest: "c".repeat(64),
        permission_template_digest: "d".repeat(64),
        test_spec_digest: "e".repeat(64),
        enabled_surfaces: [ExecutionSurface::CommandTool].into(),
    }
}
fn candidate(root: &Path) -> MeasuredCandidateTemplate {
    let runtime = root.join("synthetic-runtime");
    let helper = root.join("synthetic-helper");
    for path in [&runtime, &helper] {
        if !path.exists() {
            fs::write(
                path,
                b"#!/bin/sh\nexit 99\n# synthetic measured file, never executed\n",
            )
            .unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
    }
    MeasuredCandidateTemplate::from_measurement(
        spec(),
        measure_launch_files(&runtime, &helper).unwrap(),
    )
    .unwrap()
}
fn fresh(result: ExperimentReservation<'_>) -> ExperimentReservationHistory {
    match result {
        ExperimentReservation::Fresh { history, permit } => {
            drop(permit);
            *history
        }
        ExperimentReservation::Existing(_) => panic!("fresh acknowledgment required"),
    }
}
fn existing(result: ExperimentReservation<'_>) -> ExperimentReservationHistory {
    match result {
        ExperimentReservation::Existing(history) => *history,
        ExperimentReservation::Fresh { .. } => panic!("history must never recreate permit"),
    }
}

#[test]
fn reserves_one_policy_slot_and_exact_fixture_without_native_or_production_authority() {
    let f = Fixture::new();
    let execution_before = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    let admission_before = f
        .service
        .store
        .load_projection(crate::admission::KEY)
        .unwrap();
    let before = f
        .service
        .qualification_experiments()
        .snapshot(&f.session)
        .unwrap();
    assert_eq!(before.revision, 0);
    assert_eq!(
        (before.max_active_or_unresolved, before.disk_policy_cap_mib),
        (1, 256)
    );
    assert!(before.reserved.is_none());
    let history = fresh(f.reserve().unwrap());
    assert_eq!(
        history.record.identity.experiment_id,
        f.command.experiment_id
    );
    assert_eq!(history.record.reserved_disk_mib, 256);
    assert!(
        !history.record.execution_available
            && !history.record.native_effects_started
            && !history.record.capacity_physically_allocated
    );
    assert_eq!(history.record.fixture, fixture_manifest());
    assert_eq!(history.record.candidate, *f.candidate.record());
    assert_eq!(
        history.record.subject,
        ExperimentSubject::QualificationExperiment {
            experiment_id: f.command.experiment_id
        }
    );
    let serialized = serde_json::to_string(&history).unwrap();
    for field in [
        "assignmentId",
        "captureId",
        "projectId",
        "profileId",
        "observedGates",
        "effectiveConfiguration",
    ] {
        assert!(!serialized.contains(field), "{field}");
    }
    assert_eq!(
        f.service
            .qualification_experiments()
            .snapshot(&f.session)
            .unwrap()
            .reserved
            .unwrap(),
        history
    );
    for prefix in [
        "workspace.",
        "native.qualification.",
        crate::admission::KEY,
        "runtime.probe.",
    ] {
        assert!(f
            .service
            .store
            .projection_keys_page(prefix, None, None, 2)
            .unwrap()
            .keys
            .is_empty());
    }
    assert!(!f.directory.path().join("repository").exists());
    assert_eq!(
        ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap(),
        execution_before
    );
    assert_eq!(
        f.service
            .store
            .load_projection(crate::admission::KEY)
            .unwrap()
            .map(|p| (p.revision, p.value)),
        admission_before.map(|p| (p.revision, p.value))
    );
    assert!(!f.directory.path().join("workspaces").exists());
}

#[test]
fn exact_retries_after_drop_remeasurement_and_restart_return_original_history_only() {
    let f = Fixture::new();
    let original = fresh(f.reserve().unwrap());
    assert_eq!(existing(f.reserve().unwrap()), original);
    let measured_again = candidate(&f.directory.path().canonicalize().unwrap());
    assert_eq!(
        measured_again.record.template_digest,
        f.candidate.record.template_digest
    );
    assert_eq!(
        existing(
            f.service
                .qualification_experiments()
                .reserve(&f.session, &f.command, &measured_again, &f.fixture)
                .unwrap()
        ),
        original
    );
    let reopened = CoordinatorService::new(Store::open(f.path(), &TEST_KEY).unwrap());
    let next = reopened.begin_execution_lifecycle().unwrap();
    assert!(f.reserve().is_err());
    assert!(f
        .service
        .qualification_experiments()
        .snapshot(&f.session)
        .is_err());
    assert_eq!(
        existing(
            reopened
                .qualification_experiments()
                .reserve(&next, &f.command, &f.candidate, &f.fixture)
                .unwrap()
        ),
        original
    );
    assert!(reopened
        .qualification_experiments()
        .reserve(&next, &command(), &f.candidate, &f.fixture)
        .is_err());
}

#[test]
fn intent_identity_and_intended_configuration_are_immutable_and_never_refill_capacity() {
    let f = Fixture::new();
    let original = fresh(f.reserve().unwrap());
    for field in 0..6 {
        let mut changed = copy_command(&f.command);
        let mut candidate = MeasuredCandidateTemplate {
            record: f.candidate.record.clone(),
        };
        match field {
            0 => changed.command_id = Uuid::new_v4(),
            1 => changed.experiment_id = Uuid::new_v4(),
            2 => changed.volume_id = Uuid::new_v4(),
            3 => changed.workspace_id = Uuid::new_v4(),
            4 => changed.expected_revision = 1,
            _ => {
                candidate.record.configuration_template_digest = "f".repeat(64);
                candidate.record.template_digest = template_digest(&candidate.record).unwrap();
            }
        }
        assert!(f
            .service
            .qualification_experiments()
            .reserve(&f.session, &changed, &candidate, &f.fixture)
            .is_err());
    }
    assert_eq!(existing(f.reserve().unwrap()), original);
}

#[test]
fn changed_files_block_first_reservation_but_cannot_erase_committed_history() {
    let f = Fixture::new();
    fs::write(&f.candidate.record.runtime.path, b"changed executable").unwrap();
    assert!(f.reserve().is_err());
    assert!(f
        .service
        .qualification_experiments()
        .snapshot(&f.session)
        .unwrap()
        .reserved
        .is_none());
    let f = Fixture::new();
    let original = fresh(f.reserve().unwrap());
    fs::remove_file(&f.candidate.record.runtime.path).unwrap();
    assert_eq!(existing(f.reserve().unwrap()), original);
}

#[test]
fn rejects_actor_spoofing_stale_revision_alias_ids_and_unbounded_template_metadata() {
    let f = Fixture::new();
    for actor in [
        Actor::Simulator,
        Actor::Supervisor {
            team_id: Uuid::new_v4().to_string(),
            generation: 1,
        },
    ] {
        let mut c = copy_command(&f.command);
        c.actor = actor;
        assert!(f
            .service
            .qualification_experiments()
            .reserve(&f.session, &c, &f.candidate, &f.fixture)
            .is_err());
    }
    for case in 0..4 {
        let mut c = copy_command(&f.command);
        match case {
            0 => c.command_id = Uuid::nil(),
            1 => c.volume_id = c.workspace_id,
            2 => c.expected_revision = 1,
            _ => c.experiment_id = c.command_id,
        }
        assert!(f
            .service
            .qualification_experiments()
            .reserve(&f.session, &c, &f.candidate, &f.fixture)
            .is_err());
    }
    for case in 0..4 {
        let mut s = spec();
        match case {
            0 => s.adapter_protocol = "a".repeat(129),
            1 => s.startup_permission_profile = "unsafe\nfield".into(),
            2 => s.runtime_version = "unqualified-version".into(),
            _ => s.permission_template_digest = "unbounded".into(),
        }
        assert!(MeasuredCandidateTemplate::from_measurement(
            s,
            measure_launch_files(
                &f.candidate.record.runtime.path,
                &f.candidate.record.helper.path
            )
            .unwrap()
        )
        .is_err());
    }
    assert!(f
        .service
        .qualification_experiments()
        .snapshot(&f.session)
        .unwrap()
        .reserved
        .is_none());
}

#[test]
fn before_commit_failure_is_empty_and_lost_ack_never_recreates_a_fresh_permit() {
    let f = Fixture::new();
    FAULT.set(1);
    assert!(f.reserve().is_err());
    assert!(f
        .service
        .qualification_experiments()
        .snapshot(&f.session)
        .unwrap()
        .reserved
        .is_none());
    FAULT.set(2);
    assert!(f.reserve().is_err());
    let committed = f
        .service
        .qualification_experiments()
        .snapshot(&f.session)
        .unwrap()
        .reserved
        .unwrap();
    assert_eq!(existing(f.reserve().unwrap()), committed);
    assert!(f
        .service
        .qualification_experiments()
        .reserve(&f.session, &command(), &f.candidate, &f.fixture)
        .is_err());
}

#[test]
fn competing_store_handles_can_acknowledge_only_one_fresh_app_wide_reservation() {
    for same_identity in [false, true] {
        let f = Fixture::new();
        let stores = [
            Store::open(f.path(), &TEST_KEY).unwrap(),
            Store::open(f.path(), &TEST_KEY).unwrap(),
        ];
        let barrier = Arc::new(Barrier::new(3));
        let mut handles = vec![];
        for store in stores {
            let barrier = barrier.clone();
            let session = f.session.clone();
            let candidate = MeasuredCandidateTemplate {
                record: f.candidate.record.clone(),
            };
            let command = if same_identity {
                copy_command(&f.command)
            } else {
                command()
            };
            handles.push(thread::spawn(move || {
                barrier.wait();
                let result = QualificationExperimentService::new(&store).reserve(
                    &session,
                    &command,
                    &candidate,
                    &SyntheticExperimentFixture::boundary_canaries_v1(),
                );
                match result {
                    Ok(ExperimentReservation::Fresh { .. }) => 1,
                    Ok(ExperimentReservation::Existing(_)) | Err(_) => 0,
                }
            }));
        }
        barrier.wait();
        assert_eq!(
            handles.into_iter().map(|h| h.join().unwrap()).sum::<u8>(),
            1
        );
        let saved = f
            .service
            .qualification_experiments()
            .snapshot(&f.session)
            .unwrap()
            .reserved
            .unwrap();
        assert_eq!(saved.source.revision, 1);
        assert_eq!(f.service.store.replay(EVENT_SCOPE, 0, 10).unwrap().len(), 1);
    }
}

#[test]
fn corrupt_or_orphaned_capacity_evidence_fails_closed_instead_of_replenishing() {
    for case in 0..5 {
        let f = Fixture::new();
        if case <= 1 {
            let original = fresh(f.reserve().unwrap());
            let key = if case == 0 {
                KEY.into()
            } else {
                record_key(f.command.experiment_id)
            };
            f.service
                .store
                .commit(
                    &key,
                    1,
                    &Uuid::new_v4().to_string(),
                    &value(&original.record).unwrap(),
                    &[],
                )
                .unwrap();
        } else if case == 2 {
            f.service
                .store
                .commit(
                    KEY,
                    0,
                    "fabricated-capacity",
                    &serde_json::json!({"revision":1}),
                    &[],
                )
                .unwrap();
        } else if case == 3 {
            f.service
                .store
                .commit(
                    &record_key(Uuid::new_v4()),
                    0,
                    "orphan-experiment",
                    &serde_json::json!({}),
                    &[],
                )
                .unwrap();
        } else {
            f.service
                .store
                .commit(
                    "foreign-key",
                    0,
                    CAPACITY_COMMAND,
                    &serde_json::json!({}),
                    &[],
                )
                .unwrap();
        }
        assert!(f
            .service
            .qualification_experiments()
            .snapshot(&f.session)
            .is_err());
        assert!(f
            .service
            .qualification_experiments()
            .reserve(&f.session, &command(), &f.candidate, &f.fixture)
            .is_err());
    }
}

#[test]
fn fixed_synthetic_manifest_binds_exact_owned_bytes_and_rejects_relabeling() {
    let f = Fixture::new();
    let mut manifest = f.fixture.manifest.clone();
    assert_eq!(manifest.files.len(), 4);
    assert_eq!(
        manifest.total_bytes,
        FIXTURE_FILES
            .iter()
            .map(|(_, bytes)| bytes.len() as u64)
            .sum::<u64>()
    );
    for (file, (path, bytes)) in manifest.files.iter().zip(FIXTURE_FILES) {
        assert_eq!(file.relative_path, path);
        assert_eq!(file.sha256, format!("{:x}", Sha256::digest(bytes)));
    }
    manifest.files[0].relative_path = "../original-repository".into();
    let forged = SyntheticExperimentFixture { manifest };
    assert!(f
        .service
        .qualification_experiments()
        .reserve(&f.session, &f.command, &f.candidate, &forged)
        .is_err());
    assert!(f
        .service
        .qualification_experiments()
        .snapshot(&f.session)
        .unwrap()
        .reserved
        .is_none());
}

#[test]
fn process_death_before_and_after_commit_preserves_capacity_and_never_replays() {
    for phase in [3_u8, 4] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let candidate = candidate(&root);
        let request = command();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "native_qualification_experiment::tests::experiment_crash_child",
                "--ignored",
                "--nocapture",
            ])
            .env("CODESWITCH_EXPERIMENT_TEST_ROOT", &root)
            .env("CODESWITCH_EXPERIMENT_TEST_PHASE", phase.to_string())
            .env(
                "CODESWITCH_EXPERIMENT_TEST_IDS",
                format!(
                    "{},{},{},{}",
                    request.command_id,
                    request.experiment_id,
                    request.volume_id,
                    request.workspace_id
                ),
            )
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("bounded crash child timeout");
            }
            thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(status.code(), Some(i32::from(70 + phase)));
        let service =
            CoordinatorService::new(Store::open(root.join("ledger.db"), &TEST_KEY).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let snapshot = service
            .qualification_experiments()
            .snapshot(&session)
            .unwrap();
        let result = service
            .qualification_experiments()
            .reserve(
                &session,
                &request,
                &candidate,
                &SyntheticExperimentFixture::boundary_canaries_v1(),
            )
            .unwrap();
        if phase == 3 {
            assert!(snapshot.reserved.is_none());
            fresh(result);
        } else {
            assert_eq!(existing(result), snapshot.reserved.unwrap());
        }
        assert_eq!(service.store.replay(EVENT_SCOPE, 0, 10).unwrap().len(), 1);
        assert!(!root.join("repository").exists());
    }
}

#[test]
#[ignore = "child-process entry point used by the bounded crash test"]
fn experiment_crash_child() {
    let root = PathBuf::from(std::env::var_os("CODESWITCH_EXPERIMENT_TEST_ROOT").unwrap());
    let phase = std::env::var("CODESWITCH_EXPERIMENT_TEST_PHASE")
        .unwrap()
        .parse::<u8>()
        .unwrap();
    let ids = std::env::var("CODESWITCH_EXPERIMENT_TEST_IDS").unwrap();
    let ids: Vec<Uuid> = ids.split(',').map(|id| id.parse().unwrap()).collect();
    let candidate = candidate(&root);
    let service = CoordinatorService::new(Store::open(root.join("ledger.db"), &TEST_KEY).unwrap());
    let session = service.begin_execution_lifecycle().unwrap();
    let request = ReserveExperimentCommand {
        command_id: ids[0],
        expected_revision: 0,
        actor: Actor::User,
        experiment_id: ids[1],
        volume_id: ids[2],
        workspace_id: ids[3],
    };
    FAULT.set(phase);
    let _ = service.qualification_experiments().reserve(
        &session,
        &request,
        &candidate,
        &SyntheticExperimentFixture::boundary_canaries_v1(),
    );
    panic!("child must stop at reservation boundary");
}
