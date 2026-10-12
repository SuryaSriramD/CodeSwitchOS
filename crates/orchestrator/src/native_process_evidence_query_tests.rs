use super::*;
use crate::{
    native_process_evidence::{
        AppendNativeProcessObservation, NativeProcessData, PrepareNativeProcess,
    },
    Actor, Command, Operation,
};
use codeswitch_storage::{CommitInventory, InventoryAttribution, NewEvent, Store};
use serde_json::json;
use sha2::{Digest, Sha256};

struct Fixture {
    dir: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
    request: PrepareNativeProcess,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let service =
            CoordinatorService::new(Store::open(dir.path().join("store.db"), &[76; 32]).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let state = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Process query fixture".into(),
                    root_path: root.to_string_lossy().into(),
                },
            })
            .unwrap();
        let project = state.project.unwrap().id.parse().unwrap();
        let copy = service
            .resolve_working_copy(&session, project, "original")
            .unwrap();
        let request = PrepareNativeProcess {
            request_id: Uuid::new_v4(),
            project_id: project,
            original_project_revision: state.revision,
            binding: copy.binding,
            kind: NativeProcessKind::PtyShell,
            canonical_cwd: copy.root.to_str().unwrap().into(),
            program: "/bin/sh".into(),
            args: vec!["needle".into()],
            definition: None,
            native_service_session_id: None,
        };
        Self {
            dir,
            service,
            session,
            request,
        }
    }
    fn prepare(&self) -> NativeProcessBatch {
        self.service
            .prepare_native_process(&self.session, &self.request)
            .unwrap()
    }
    fn query(&self) -> NativeProcessEvidenceSearchRequest {
        NativeProcessEvidenceSearchRequest {
            recorded_dates: None,
            project_id: self.request.project_id,
            query: "needle".into(),
            process_run_id: None,
            role: None,
            limit: 20,
        }
    }
    fn append(
        &self,
        prior: &NativeProcessReceipt,
        data: NativeProcessData,
    ) -> NativeProcessReceipt {
        let request = AppendNativeProcessObservation {
            event_id: Uuid::new_v4(),
            project_id: prior.project_id,
            process_run_id: prior.process_run_id,
            expected_revision: prior.revision,
            observed_at_ms: 1000,
            data,
        };
        if matches!(request.data, NativeProcessData::LeaderExited { .. }) {
            self.service
                .append_native_waitid_observation(&self.session, &request)
                .unwrap()
        } else {
            self.service
                .append_native_launcher_observation(&self.session, &request)
                .unwrap()
        }
    }
    fn read(&self, receipt: &NativeProcessReceipt) -> NativeProcessEvidenceReadResult {
        self.service
            .read_native_process_evidence_batch(
                &self.session,
                &NativeProcessEvidenceReadRequest {
                    reference: reference_of(receipt),
                },
            )
            .unwrap()
    }
    fn synthetic_original(&self) -> NativeProcessBatch {
        let mut batch = self.prepare();
        batch.receipt.command_id = Uuid::new_v4();
        batch.receipt.project_sequence = 2;
        let intent = batch.intent.as_mut().unwrap();
        intent.descriptor.request_id = batch.receipt.command_id;
        let canonical = serde_json::to_value(&intent.descriptor).unwrap();
        let digest = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&canonical).unwrap())
        );
        intent.retained_descriptor_digest = digest.clone();
        intent.original_descriptor_digest = digest.clone();
        batch.receipt.request_digest = digest;
        batch
    }
    fn decoy(&self, project: Uuid, payload: serde_json::Value, owner: Uuid) {
        let id = Uuid::new_v4().to_string();
        self.service
            .store
            .commit_with_inventory(
                &id,
                0,
                &id,
                &json!({}),
                &[NewEvent::new(
                    project.to_string(),
                    "nativeProcessEvidence",
                    payload,
                )],
                &[],
                &[],
                &CommitInventory::project(&owner.to_string(), 1),
            )
            .unwrap();
    }
}

#[test]
fn bounded_search_and_exact_read_preserve_redacted_original_metadata() {
    let mut f = Fixture::new();
    f.request.args = vec![format!(
        "needle Bearer abcdef1234567890 \u{1b} {}",
        "🙂".repeat(600)
    )];
    for _ in 0..22 {
        f.request.request_id = Uuid::new_v4();
        f.prepare();
    }
    let result = f
        .service
        .search_native_process_evidence(&f.session, &f.query())
        .unwrap();
    assert_eq!(result.matches.len(), 20);
    assert!(result.has_more);
    assert_eq!(result.project_id, f.request.project_id);
    assert_eq!(result.lifecycle_generation, 0);
    assert!(!result.execution_available);
    for hit in &result.matches {
        assert_eq!(hit.role, NativeProcessEvidenceRole::Intent);
        assert!(hit.preview.len() <= 2048);
        assert!(hit.preview_truncated && hit.retained_redacted);
        assert!(hit.preview.contains("[REDACTED]"));
        assert!(!hit.preview.contains("abcdef1234567890"));
        assert!(!hit.preview.contains('\u{1b}'));
        assert!(hit.output_omitted && hit.descendant_unverified && !hit.execution_available);
        let exact = f
            .service
            .read_native_process_evidence_batch(
                &f.session,
                &NativeProcessEvidenceReadRequest {
                    reference: hit.reference.clone(),
                },
            )
            .unwrap();
        assert_eq!(exact.reference, hit.reference);
        assert_eq!(exact.role, NativeProcessEvidenceRole::Intent);
        assert!(exact.output_omitted && exact.descendant_unverified && !exact.execution_available);
        let intent = exact.batch.intent.unwrap();
        assert!(intent.descriptor_redacted);
        assert!(intent.descriptor.args[0].len() > 2048);
        assert!(!intent.descriptor.args[0].contains("abcdef1234567890"));
    }
}

#[test]
fn historical_exact_reference_survives_new_observations_and_restart_without_authority() {
    let f = Fixture::new();
    let prepared = f.prepare();
    let issued = f.append(&prepared.receipt, NativeProcessData::LaunchIssued);
    let spawned = f.append(
        &issued,
        NativeProcessData::SpawnObserved { started_at_ms: 100 },
    );
    let exited = f.append(
        &spawned,
        NativeProcessData::LeaderExited {
            started_at_ms: 100,
            ended_at_ms: 130,
            duration_ms: 30,
            exit_code: Some(0),
            signal: None,
        },
    );
    let before = f.read(&prepared.receipt);
    assert_eq!(before.batch.receipt.revision, 1);
    assert!(before.batch.intent.is_some());
    assert!(before.batch.observation.is_none());
    let original_spawn = f.read(&spawned);
    assert_eq!(original_spawn.batch.receipt.revision, 3);
    assert_eq!(original_spawn.role, NativeProcessEvidenceRole::Observation);
    assert!(matches!(
        original_spawn.batch.observation.unwrap().data,
        NativeProcessData::SpawnObserved { .. }
    ));
    assert!(matches!(
        f.read(&exited).batch.observation.unwrap().data,
        NativeProcessData::LeaderExited {
            exit_code: Some(0),
            ..
        }
    ));
    let exact = NativeProcessEvidenceReadRequest {
        reference: reference_of(&spawned),
    };
    let Fixture {
        dir,
        service,
        session,
        ..
    } = f;
    drop(service);
    let service =
        CoordinatorService::new(Store::open(dir.path().join("store.db"), &[76; 32]).unwrap());
    let current = service.begin_execution_lifecycle().unwrap();
    assert!(service
        .read_native_process_evidence_batch(&session, &exact)
        .is_err());
    let restored = service
        .read_native_process_evidence_batch(&current, &exact)
        .unwrap();
    assert_eq!(restored.reference, exact.reference);
    assert_eq!(restored.batch.receipt.revision, 3);
    assert!(!restored.execution_available && !restored.batch.receipt.execution_available);
    assert!(!restored.batch.receipt.duplicate);
}

#[test]
fn exact_read_rejects_every_forged_reference_field_and_invalid_bounds() {
    let f = Fixture::new();
    let prepared = f.prepare();
    let observed = f.append(&prepared.receipt, NativeProcessData::LaunchIssued);
    let reference = reference_of(&observed);
    for field in 0..7 {
        let mut changed = reference.clone();
        match field {
            0 => changed.project_id = Uuid::new_v4(),
            1 => changed.process_run_id = Uuid::new_v4(),
            2 => changed.command_id = Uuid::new_v4(),
            3 => changed.project_sequence += 1,
            4 => changed.revision += 1,
            5 => changed.event_id = Some(Uuid::new_v4()),
            _ => changed.request_digest = "f".repeat(64),
        }
        assert!(
            f.service
                .read_native_process_evidence_batch(
                    &f.session,
                    &NativeProcessEvidenceReadRequest { reference: changed }
                )
                .is_err(),
            "forged field {field}"
        );
    }
    for field in 0..7 {
        let mut changed = reference.clone();
        match field {
            0 => changed.project_id = Uuid::nil(),
            1 => changed.process_run_id = Uuid::nil(),
            2 => changed.command_id = Uuid::nil(),
            3 => changed.project_sequence = 0,
            4 => changed.revision = 7,
            5 => changed.event_id = Some(Uuid::nil()),
            _ => changed.request_digest = "z".repeat(64),
        }
        assert!(f
            .service
            .read_native_process_evidence_batch(
                &f.session,
                &NativeProcessEvidenceReadRequest { reference: changed }
            )
            .is_err());
    }
    for field in 0..5 {
        let mut query = f.query();
        match field {
            0 => query.project_id = Uuid::nil(),
            1 => query.process_run_id = Some(Uuid::nil()),
            2 => query.limit = 0,
            3 => query.limit = 21,
            _ => query.query = "🙂".repeat(1025),
        }
        assert!(f
            .service
            .search_native_process_evidence(&f.session, &query)
            .is_err());
    }
    let mut query = f.query();
    query.query = "   ".into();
    assert!(f
        .service
        .search_native_process_evidence(&f.session, &query)
        .unwrap()
        .matches
        .is_empty());
}

#[test]
fn run_role_project_and_attribution_filters_exclude_decoys_before_ranking() {
    let f = Fixture::new();
    let prepared = f.prepare();
    let wanted = f.append(
        &prepared.receipt,
        NativeProcessData::LaunchNotStarted {
            detail: "needle with enough unrelated retained words to rank below a shorter decoy"
                .into(),
        },
    );
    let payload = serde_json::to_value(&f.read(&wanted).batch).unwrap();
    let foreign = Uuid::new_v4();
    for mode in 0..5 {
        let mut decoy = payload.clone();
        decoy["observation"]["data"] = json!({"kind":"launchNotStarted","detail":"needle"});
        let (project, owner) = match mode {
            0 => {
                decoy["receipt"]["projectId"] = json!(foreign);
                (foreign, foreign)
            }
            1 => {
                decoy["receipt"]["projectId"] = json!(foreign);
                (f.request.project_id, f.request.project_id)
            }
            2 => (f.request.project_id, foreign),
            3 => {
                decoy["receipt"]["processRunId"] = json!(Uuid::new_v4());
                (f.request.project_id, f.request.project_id)
            }
            _ => {
                decoy["intent"] = json!({"text":"needle"});
                decoy["observation"] = serde_json::Value::Null;
                (f.request.project_id, f.request.project_id)
            }
        };
        f.decoy(project, decoy, owner);
    }
    let mut query = f.query();
    query.process_run_id = Some(wanted.process_run_id);
    query.role = Some(NativeProcessEvidenceRole::Observation);
    query.limit = 1;
    let result = f
        .service
        .search_native_process_evidence(&f.session, &query)
        .unwrap();
    assert_eq!(result.matches.len(), 1);
    assert!(!result.has_more);
    assert_eq!(result.matches[0].reference, reference_of(&wanted));
    assert!(result.matches[0].preview.contains("unrelated"));
}

#[test]
fn matching_candidates_without_original_proof_fail_closed_including_extra_row() {
    let mut f = Fixture::new();
    let first = f.prepare();
    // A copied canonical payload is not evidence from its claimed command.
    f.decoy(
        f.request.project_id,
        serde_json::to_value(&first).unwrap(),
        f.request.project_id,
    );
    f.request.request_id = Uuid::new_v4();
    let newest = f.prepare();
    let mut query = f.query();
    query.limit = 1;
    let rows = f
        .service
        .store
        .search_native_process_events(
            &f.request.project_id.to_string(),
            "needle",
            &NativeProcessEventSearchScope::default(),
            2,
        )
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0].payload["receipt"]["commandId"],
        json!(newest.receipt.command_id)
    );
    assert_eq!(
        rows[1].payload["receipt"]["commandId"],
        json!(first.receipt.command_id)
    );
    assert!(
        f.service
            .search_native_process_evidence(&f.session, &query)
            .is_err(),
        "the extra has-more row also requires exact original identity"
    );
    let mut missing = serde_json::to_value(first).unwrap();
    missing["receipt"]["commandId"] = json!(Uuid::new_v4());
    f.decoy(f.request.project_id, missing, f.request.project_id);
    assert!(f
        .service
        .search_native_process_evidence(&f.session, &f.query())
        .is_err());
}

#[test]
fn authenticated_original_command_requires_ownership_receipt_and_singleton_range() {
    for corruption in 0..6 {
        let f = Fixture::new();
        let batch = f.synthetic_original();
        let mut payload = serde_json::to_value(&batch).unwrap();
        let projection = serde_json::to_value(&batch.receipt).unwrap();
        let project = f.request.project_id.to_string();
        let mut inventory = CommitInventory::project(&project, if corruption == 2 { 2 } else { 1 });
        let kind = if corruption == 4 {
            "ordinaryChatEvidence"
        } else {
            "nativeProcessEvidence"
        };
        match corruption {
            0 => inventory.command = InventoryAttribution::project(Uuid::new_v4().to_string()),
            1 => payload["receipt"]["requestDigest"] = json!("f".repeat(64)),
            3 => payload["receipt"]["projectSequence"] = json!(3),
            _ => {}
        }
        let mut events = vec![NewEvent::new(&project, kind, payload)];
        if corruption == 2 {
            events.push(NewEvent::new(&project, kind, json!({"extra":true})));
        }
        f.service
            .store
            .commit_with_inventory(
                &format!("native-process.index.v1:{project}"),
                1,
                &format!("native-process.evidence:{}", batch.receipt.command_id),
                &projection,
                &events,
                &[],
                &[],
                &inventory,
            )
            .unwrap();
        let read = f.service.read_native_process_evidence_batch(
            &f.session,
            &NativeProcessEvidenceReadRequest {
                reference: reference_of(&batch.receipt),
            },
        );
        assert_eq!(
            read.is_ok(),
            corruption == 5,
            "original proof corruption {corruption}"
        );
    }
}

#[test]
fn current_lifecycle_and_core_fences_apply_to_exact_reads_and_empty_queries() {
    let f = Fixture::new();
    let prepared = f.prepare();
    let read = NativeProcessEvidenceReadRequest {
        reference: reference_of(&prepared.receipt),
    };
    let lifecycle = crate::project_lifecycle::project_lifecycle_key(f.request.project_id);
    f.service
        .store
        .commit_with_inventory(
            &lifecycle,
            0,
            "active",
            &json!({
                "schema_version":1,"project_id":f.request.project_id,"generation":4,"state":"active"
            }),
            &[],
            &[],
            &[],
            &codeswitch_storage::CommitInventory::project(&f.request.project_id.to_string(), 0),
        )
        .unwrap();
    assert_eq!(
        f.service
            .read_native_process_evidence_batch(&f.session, &read)
            .unwrap()
            .lifecycle_generation,
        4
    );
    let mut query = f.query();
    query.query.clear();
    assert_eq!(
        f.service
            .search_native_process_evidence(&f.session, &query)
            .unwrap()
            .lifecycle_generation,
        4
    );
    let current = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .read_native_process_evidence_batch(&f.session, &read)
        .is_err());
    assert!(f
        .service
        .search_native_process_evidence(&f.session, &query)
        .is_err());
    for (revision, state) in [(1, "deleting"), (2, "deleted")] {
        f.service.store.commit_with_inventory(
            &lifecycle,
            revision,
            state,
            &json!({
            "schema_version":1,"project_id":f.request.project_id,"generation":5,"state":state
        }),
            &[],
            &[],
            &[],
            &codeswitch_storage::CommitInventory::project(&f.request.project_id.to_string(), 0)
        ).unwrap();
        assert!(f
            .service
            .read_native_process_evidence_batch(&current, &read)
            .is_err());
        assert!(f
            .service
            .search_native_process_evidence(&current, &query)
            .is_err());
    }
}

#[test]
fn observation_preview_is_bounded_redacted_and_distinct_from_output_evidence() {
    let f = Fixture::new();
    let prepared = f.prepare();
    let observation = f.append(
        &prepared.receipt,
        NativeProcessData::LaunchNotStarted {
            detail: format!("needle Bearer abcdef1234567890 {}", "🙂".repeat(600)),
        },
    );
    let mut query = f.query();
    query.process_run_id = Some(observation.process_run_id);
    query.role = Some(NativeProcessEvidenceRole::Observation);
    let result = f
        .service
        .search_native_process_evidence(&f.session, &query)
        .unwrap();
    assert_eq!(result.matches.len(), 1);
    let hit = &result.matches[0];
    assert_eq!(hit.reference, reference_of(&observation));
    assert!(hit.preview_truncated && hit.retained_redacted);
    assert!(hit.preview.len() <= 2048);
    assert!(hit.preview.contains("[REDACTED]"));
    assert!(!hit.preview.contains("abcdef1234567890"));
    assert!(hit.output_omitted && hit.descendant_unverified && !hit.execution_available);
    let read = f.read(&observation);
    let retained = read.batch.observation.unwrap();
    assert!(retained.detail_redacted);
    assert_eq!(retained.output_coverage, "omitted");
    assert_eq!(retained.descendant_settlement, "unverified");
    let NativeProcessData::LaunchNotStarted { detail } = retained.data else {
        panic!("wrong observation")
    };
    assert!(detail.len() > 2048 && detail.contains("[REDACTED]"));
    assert!(!detail.contains("abcdef1234567890"));
}

#[test]
fn attributed_intent_requires_immutable_descriptor_self_consistency() {
    for corruption in 0..6 {
        let f = Fixture::new();
        let mut batch = f.synthetic_original();
        let intent = batch.intent.as_mut().unwrap();
        match corruption {
            0 => intent.format += 1,
            1 => intent.descriptor.binding.project_id = Uuid::new_v4(),
            2 => intent.descriptor.request_id = Uuid::new_v4(),
            3 => intent.retained_descriptor_digest = "f".repeat(64),
            4 => intent.original_descriptor_digest = "f".repeat(64),
            _ => intent.redaction_version += 1,
        }
        let project = f.request.project_id.to_string();
        f.service
            .store
            .commit_with_inventory(
                &format!("native-process.index.v1:{project}"),
                1,
                &format!("native-process.evidence:{}", batch.receipt.command_id),
                &serde_json::to_value(&batch.receipt).unwrap(),
                &[NewEvent::new(
                    &project,
                    "nativeProcessEvidence",
                    serde_json::to_value(&batch).unwrap(),
                )],
                &[],
                &[],
                &CommitInventory::project(&project, 1),
            )
            .unwrap();
        assert!(
            f.service
                .read_native_process_evidence_batch(
                    &f.session,
                    &NativeProcessEvidenceReadRequest {
                        reference: reference_of(&batch.receipt),
                    }
                )
                .is_err(),
            "intent corruption {corruption}"
        );
        assert!(
            f.service
                .search_native_process_evidence(&f.session, &f.query())
                .is_err(),
            "intent search corruption {corruption}"
        );
    }
}

#[test]
fn attributed_observation_requires_original_event_and_allowed_native_source() {
    use crate::native_process_evidence::NativeProcessSource;
    for corruption in 0..5 {
        let f = Fixture::new();
        let prepared = f.prepare();
        let issued = f.append(&prepared.receipt, NativeProcessData::LaunchIssued);
        let mut batch = f.read(&issued).batch;
        let event_id = Uuid::new_v4();
        batch.receipt.command_id = event_id;
        batch.receipt.event_id = Some(event_id);
        batch.receipt.project_sequence = 3;
        let observation = batch.observation.as_mut().unwrap();
        observation.event_id = event_id;
        match corruption {
            0 => batch.receipt.command_id = Uuid::new_v4(),
            1 => observation.source = NativeProcessSource::NativeWaitid,
            2 => observation.source = NativeProcessSource::PackagedTaskHost,
            3 => {
                observation.data = NativeProcessData::LeaderExited {
                    started_at_ms: 100,
                    ended_at_ms: 200,
                    duration_ms: 100,
                    exit_code: Some(0),
                    signal: None,
                }
            }
            _ => {}
        }
        let project = f.request.project_id.to_string();
        f.service
            .store
            .commit_with_inventory(
                &format!("native-process.index.v1:{project}"),
                2,
                &format!("native-process.evidence:{}", batch.receipt.command_id),
                &serde_json::to_value(&batch.receipt).unwrap(),
                &[NewEvent::new(
                    &project,
                    "nativeProcessEvidence",
                    serde_json::to_value(&batch).unwrap(),
                )],
                &[],
                &[],
                &CommitInventory::project(&project, 1),
            )
            .unwrap();
        let read = f.service.read_native_process_evidence_batch(
            &f.session,
            &NativeProcessEvidenceReadRequest {
                reference: reference_of(&batch.receipt),
            },
        );
        assert_eq!(
            read.is_ok(),
            corruption == 4,
            "observation corruption {corruption}"
        );
        let mut query = f.query();
        query.query = "observation".into();
        query.role = Some(NativeProcessEvidenceRole::Observation);
        assert_eq!(
            f.service
                .search_native_process_evidence(&f.session, &query)
                .is_ok(),
            corruption == 4,
            "observation search corruption {corruption}"
        );
    }
}

#[path = "native_process_evidence_scope_tests.rs"]
mod scope_tests;
