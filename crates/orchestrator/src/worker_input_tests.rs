//! Real encrypted ledger/provenance tests with synthetic provider observations.
//! No live protocol owner, native runtime, qualification or reply is created here.
use super::*;
use crate::{
    admission::{AdmissionSetting, ProjectAdmissionPolicy},
    native_dispatch::{self, inventory},
    plans::PlanOperation,
    service::projects::{OpenProjectRequest, ProjectOpenOperation},
    supervisor_instructions::tests::Fixture,
};
use codeswitch_providers::{
    session::{CodexSession, TurnIntent},
    ChargeExposure, ProviderKind,
};
use codeswitch_storage::{InventoryDisposition, InventoryRecordKind};
use std::collections::BTreeSet;

const THREAD: &str = "11111111-1111-4111-8111-111111111111";
const NATIVE_ID: i64 = 9_007_199_254_740_993;

struct Case {
    f: Fixture,
    first: InputSnapshot,
    input: Uuid,
}
impl Case {
    fn new() -> Self {
        let mut f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
        let service = CoordinatorService::new(Store::open(f.path(), &[97; 32]).unwrap());
        let opened = service
            .open_project_fixture(
                &f.session,
                &OpenProjectRequest {
                    command_id: "input-ledger-original-project".into(),
                    expected_project_id: None,
                    expected_project_revision: 0,
                    expected_catalog_revision: 0,
                    operation: ProjectOpenOperation::Register {
                        name: "Original worker input".into(),
                        root_path: f.directory.path().to_str().unwrap().into(),
                    },
                },
            )
            .unwrap();
        drop(service);
        // The real project registration used another Store allocation. Recheck
        // these original native sources before fixture policy setup, never in
        // revision() or after any test's deliberate corruption/legacy writes.
        assert!(f.admission().snapshot().is_err());
        f.refresh_current();
        f.project = opened.project_id;
        f.team = Uuid::new_v4();
        f.plan(PlanOperation::Register {
            project_id: f.project,
            conversation_id: f.conversation,
            supervisor_id: f.supervisor,
            supervisor_provider: ProviderKind::Codex,
            objective: "Retain original User answer provenance".into(),
        });
        f.setting(AdmissionSetting::SetProjectPolicy(ProjectAdmissionPolicy {
            project_id: f.project,
            revision: 1,
            allowed_profiles: BTreeSet::from([
                f.worker_profile,
                f.second_worker_profile,
                f.supervisor_profile,
            ]),
            allow_unattended: true,
            max_active_attempts: 2,
            max_total_attempts: 20,
        }));
        let prepared = f.worker(0);
        let request = f.request(&prepared);
        let frame = f.frame(&prepared, &request);
        let binding = frame.binding().unwrap().clone();
        let admitted = f.admission().admit(&f.session, &request, &frame).unwrap();
        assert!(admitted.permit.is_some() && !admitted.duplicate);
        let initial = NativeDispatchRecord {
            revision: 0,
            last_observation_digest: String::new(),
            project_id: f.project.to_string(),
            binding: RunnerBinding {
                core_instance: f.session.instance(),
                core_generation: f.session.generation(),
                run_id: request.subject.run_id(),
                action_id: request.subject.action_id(),
                dispatch_id: request.dispatch_id,
                runner_instance: prepared.runner,
                scope: RunnerScope::ProjectWriter {
                    generation: request.subject.generation(),
                },
                authority_digest: binding.authority_digest.clone(),
            },
            wire_digest: frame.digest(),
            input_digest: frame.input_digest().unwrap().into(),
            launch_digest: "e".repeat(64),
            input_written: false,
            provider_accepted: false,
            input_echoed: false,
            native_session_id: Some(THREAD.into()),
            native_turn_id: Some("native-turn".into()),
            provider_status: None,
            stop_requested: false,
            fault: None,
            approval_request: None,
            terminal: None,
            effects: "unknown".into(),
        };
        let origin = inventory::Origin::admitted(&request, &admitted.record, &initial).unwrap();
        // Observe the pinned parser on a synthetic session. The legacy profile
        // suffices for inert ledger data and is never made answer-capable here.
        let mut protocol = CodexSession::new(prepared.protocol_profile.clone()).unwrap();
        protocol.initialize("0.1.0").unwrap();
        protocol
            .receive(br#"{"id":0,"result":{"userAgent":"synthetic"}}"#)
            .unwrap();
        protocol.initialized_notification().unwrap();
        protocol.open_session(None).unwrap();
        protocol.receive(&serde_json::to_vec(&json!({"id":1,"result":{"thread":{"id":THREAD},"cwd":prepared.protocol_profile.cwd(),"model":"synthetic-model","modelProvider":"openai","sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"untrusted","approvalsReviewer":"user"}})).unwrap()).unwrap();
        protocol
            .start_turn(
                TurnIntent::new(
                    binding.clone(),
                    &prepared.protocol_profile,
                    String::from_utf8(prepared.input.clone()).unwrap(),
                    binding.action_id.clone(),
                )
                .unwrap(),
            )
            .unwrap();
        protocol
            .receive(br#"{"id":2,"result":{"turn":{"id":"native-turn","status":"inProgress"}}}"#)
            .unwrap();
        let event = protocol.receive(&serde_json::to_vec(&json!({"id":NATIVE_ID,"method":"item/tool/requestUserInput","params":{"threadId":THREAD,"turnId":"native-turn","itemId":"question-item","questions":[{"id":"design","header":"Direction","question":"Which synthetic direction?","isOther":true,"isSecret":false,"options":[{"label":"Inspect","description":"Review original evidence"},{"label":"Wait","description":"Keep current task"}]}]}})).unwrap()).unwrap().remove(0);
        let SessionEvent::InputRequested(observed) = event else {
            panic!("typed request expected")
        };
        let payload = native_dispatch::questions::observed(3, &observed).unwrap();
        let identity_digest = payload["identityDigest"].as_str().unwrap().to_owned();
        let native = native_dispatch::commit(
            &f.store,
            &f.session,
            &origin,
            initial,
            "workerInputAwaitingUser",
            payload,
        )
        .unwrap();
        let native_command = format!(
            "native-observation.{}.{}",
            request.dispatch_id, native.revision
        );
        let proof = f
            .store
            .load_command_evidence(
                &native_dispatch::key(native.binding.run_id, native.binding.action_id),
                &native_command,
            )
            .unwrap()
            .unwrap();
        let input = Uuid::new_v4();
        let first = InputSnapshot {
            revision: 0,
            command_id: String::new(),
            command_digest: String::new(),
            origin: origin.input_source(&f.store).unwrap(),
            requests: BTreeMap::from([(
                input,
                InputRecord {
                    id: input,
                    revision: 1,
                    source: NativeSource {
                        command_id: native_command,
                        revision: native.revision,
                        event_id: proof.events[0].id.clone(),
                        event_sequence: proof.events[0].sequence,
                        record: native,
                    },
                    identity_digest,
                    request_digest: observed.request_digest().into(),
                    profile_digest: prepared.protocol_profile.digest(),
                    binding: WorkerInputBinding::observe(&binding),
                    identity: WorkerInputNativeIdentity {
                        request_id: WorkerInputNativeId {
                            kind: "number".into(),
                            value: NATIVE_ID.to_string(),
                        },
                        native_session_id: THREAD.into(),
                        native_turn_id: "native-turn".into(),
                        item_id: "question-item".into(),
                    },
                    questions: observed.questions().to_vec(),
                    deadline_ms: chrono::Utc::now().timestamp_millis() as u64 + 60_000,
                    answer: None,
                    resolved: false,
                    invalidated: false,
                    unknown: false,
                },
            )]),
        };
        let first = {
            let gate = f.store.dispatch_guard().unwrap();
            commit(
                &f.store,
                &gate,
                "ledger-request-observed",
                &hash(&"observed").unwrap(),
                first,
            )
            .unwrap()
        };
        Self { f, first, input }
    }
    fn dispatch(&self) -> Uuid {
        self.first.origin.attempt.dispatch_id
    }
    fn answer(&self) -> WorkerInputAnswerInput {
        WorkerInputAnswerInput {
            command_id: "exact-user-answer".into(),
            dispatch_id: self.dispatch(),
            input_id: self.input,
            expected_revision: self.first.revision,
            request_digest: self.first.requests[&self.input].request_digest.clone(),
            answers: BTreeMap::from([("design".into(), vec!["Inspect".into()])]),
        }
    }
    fn stage(&self, answer: &WorkerInputAnswerInput) -> InputSnapshot {
        let mut next = self.first.clone();
        let row = next.requests.get_mut(&self.input).unwrap();
        row.revision = next.revision + 1;
        row.answer = Some(AnswerRecord {
            request: answer.clone(),
            digest: answer_digest(&answer.request_digest, &answer.answers).unwrap(),
            intent_revision: row.revision,
            claim_id: None,
            wire_digest: None,
            byte_count: None,
            queued: false,
            written: None,
        });
        next
    }
    fn save_intent(&self) -> InputSnapshot {
        let input = self.answer();
        let gate = self.f.store.dispatch_guard().unwrap();
        commit(
            &self.f.store,
            &gate,
            &answer_command(&input.command_id),
            &hash(&input).unwrap(),
            self.stage(&input),
        )
        .unwrap()
    }
    fn save_claim(&self, mut next: InputSnapshot) -> InputSnapshot {
        let row = next.requests.get_mut(&self.input).unwrap();
        row.revision = next.revision + 1;
        let answer = row.answer.as_mut().unwrap();
        answer.claim_id = Some(Uuid::new_v4());
        answer.wire_digest = Some("d".repeat(64));
        answer.byte_count = Some(100);
        let gate = self.f.store.dispatch_guard().unwrap();
        commit(
            &self.f.store,
            &gate,
            "synthetic-claim",
            &hash(&"synthetic-claim").unwrap(),
            next,
        )
        .unwrap()
    }
    fn raw_head(&self, mut next: InputSnapshot, command: &str) -> InputSnapshot {
        // Deliberately bypass only the domain writer in an encrypted test store
        // to model corrupted/missing authenticated evidence, never send a reply.
        let prior = self
            .f
            .store
            .load_projection(&key(self.dispatch()))
            .unwrap()
            .unwrap()
            .revision;
        next.revision = prior + 1;
        next.command_id = command.into();
        next.command_digest = hash(&command).unwrap();
        next.requests.get_mut(&self.input).unwrap().revision = next.revision;
        let value = json(&next).unwrap();
        self.f
            .store
            .commit(
                &key(self.dispatch()),
                prior,
                command,
                &value,
                &[NewEvent::new(
                    self.f.project.to_string(),
                    "workerInputChanged",
                    value.clone(),
                )],
            )
            .unwrap();
        next
    }
}

#[test]
fn original_request_and_answer_are_owned_by_original_project_and_recover_exact_ack() {
    let c = Case::new();
    let intent = c.save_intent();
    let claimed = c.save_claim(intent.clone());
    let gate = c.f.store.dispatch_guard().unwrap();
    let recovered = commit(
        &c.f.store,
        &gate,
        &answer_command(&c.answer().command_id),
        &hash(&c.answer()).unwrap(),
        c.stage(&c.answer()),
    )
    .unwrap();
    assert_eq!(json(&recovered).unwrap(), json(&intent).unwrap());
    drop(gate);
    assert_eq!(
        read(&c.f.store, c.dispatch()).unwrap().unwrap().revision,
        claimed.revision
    );
    let inventory =
        c.f.store
            .project_deletion_inventory(&c.f.project.to_string())
            .unwrap();
    for (kind, id) in [
        (InventoryRecordKind::Projection, key(c.dispatch())),
        (
            InventoryRecordKind::Command,
            answer_command(&c.answer().command_id),
        ),
    ] {
        let record = inventory
            .records
            .iter()
            .find(|row| row.kind == kind && row.id == id)
            .unwrap();
        assert_eq!(record.disposition, InventoryDisposition::ProjectExclusive);
        assert_eq!(
            record.ownership.as_ref().unwrap().projects,
            vec![c.f.project.to_string()]
        );
    }
    assert!(!request_view(&claimed.requests[&c.input]).answer_available);
}

#[test]
fn copied_claim_without_original_user_intent_is_rejected_by_authenticated_reader() {
    let c = Case::new();
    let mut missing = c.stage(&c.answer());
    let row = missing.requests.get_mut(&c.input).unwrap();
    let answer = row.answer.as_mut().unwrap();
    answer.claim_id = Some(Uuid::new_v4());
    answer.wire_digest = Some("d".repeat(64));
    answer.byte_count = Some(100);
    let missing = c.raw_head(missing, "copied-without-original-answer");
    authenticate_snapshot_shape(&c.f.store, &missing).unwrap();
    assert!(authenticate_intents(&c.f.store, &missing, false).is_err());
    assert!(read(&c.f.store, c.dispatch()).is_err());
}

#[test]
fn changed_answer_after_claim_cannot_replace_exact_original_user_intent() {
    let c = Case::new();
    let mut changed = c.save_claim(c.save_intent());
    let answer = changed
        .requests
        .get_mut(&c.input)
        .unwrap()
        .answer
        .as_mut()
        .unwrap();
    answer
        .request
        .answers
        .insert("design".into(), vec!["Wait".into()]);
    answer.digest = answer_digest(&answer.request.request_digest, &answer.request.answers).unwrap();
    let changed = c.raw_head(changed, "replaced-copied-answer");
    authenticate_snapshot_shape(&c.f.store, &changed).unwrap();
    assert!(authenticate_intents(&c.f.store, &changed, false).is_err());
    assert!(read(&c.f.store, c.dispatch()).is_err());
}

#[test]
fn original_native_identity_cannot_be_relabelled_in_a_valid_input_record() {
    let c = Case::new();
    for changed in 0..5 {
        let mut row = c.first.requests[&c.input].clone();
        match changed {
            0 => row.identity.request_id.kind = "text".into(),
            1 => row.identity.item_id = "other".into(),
            2 => row.identity.request_id.value = (NATIVE_ID + 1).to_string(),
            3 => row.identity.request_id.value = format!("+{NATIVE_ID}"),
            _ => row.identity.request_id.value = format!("0{NATIVE_ID}"),
        }
        assert!(authenticate_source(&c.f.store, &c.first.origin, &row).is_err());
    }
    let mut wrong = c.first.origin.clone();
    wrong.attempt.project_id = Uuid::new_v4();
    assert!(authenticate_origin(&c.f.store, &wrong).is_err());
}

#[test]
fn native_identity_wire_uses_exact_tagged_decimal_and_camel_case_binding() {
    let c = Case::new();
    let view = request_view(&c.first.requests[&c.input]);
    let value = json(&view).unwrap();
    assert_eq!(
        value["nativeIdentity"]["requestId"],
        json!({"kind":"number","value":"9007199254740993"})
    );
    assert_eq!(
        value["binding"]["coreInstance"],
        c.f.session.instance().to_string()
    );
    assert_eq!(value["binding"]["dispatchId"], c.dispatch().to_string());
    assert!(value["binding"].get("core_instance").is_none());
    assert_eq!(value["answerAvailable"], false);
}

#[test]
fn exact_answer_history_survives_reopen_without_registry_or_live_owner() {
    let c = Case::new();
    c.save_claim(c.save_intent());
    let service = CoordinatorService::new(Store::open(c.f.path(), &[97; 32]).unwrap());
    let authority = ExecutionAuthority::new(&service.store);
    let resumed = authority
        .begin_core(
            "input-history-new-core",
            authority.snapshot().unwrap().revision,
        )
        .unwrap();
    assert_ne!(resumed.session.instance(), c.f.session.instance());
    let registry = crate::approval_desktop::ApprovalRegistry::default();
    assert!(registry.worker_inputs().unwrap().is_empty());
    let answer = c.answer();
    let result = registry
        .answer_worker_input(&service, &resumed.session, answer.clone())
        .unwrap();
    assert_eq!(result.request, answer);
    assert_eq!(result.state, WorkerInputAnswerState::Persisted);
    assert!(registry.worker_inputs().unwrap().is_empty());
    let mut missing = answer.clone();
    missing.command_id = "never-saved".into();
    assert!(registry
        .answer_worker_input(&service, &resumed.session, missing.clone())
        .is_err());
    assert!(answer_receipt(&service, &resumed.session, &missing)
        .unwrap()
        .is_none());
    let mut conflict = answer;
    conflict
        .answers
        .insert("design".into(), vec!["Wait".into()]);
    assert!(registry
        .answer_worker_input(&service, &resumed.session, conflict)
        .is_err());
}

#[test]
fn native_resolution_remains_distinct_from_an_exact_written_fact() {
    let c = Case::new();
    let mut row = c.save_intent().requests[&c.input].clone();
    row.resolved = true;
    assert_eq!(request_view(&row).phase, WorkerInputPhase::Resolved);
    assert!(request_view(&row).native_resolved);
    row.unknown = true;
    assert_eq!(request_view(&row).phase, WorkerInputPhase::Unknown);
    row.answer.as_mut().unwrap().written = Some(crate::tool_approvals::ResponseWritten {
        frame_id: Uuid::new_v4(),
        byte_count: 100,
        first_control_sequence: 10,
        last_control_sequence: 10,
        last_result_sequence: 20,
    });
    let view = request_view(&row);
    assert_eq!(view.phase, WorkerInputPhase::Written);
    assert!(view.native_resolved);
    assert!(!view.answer_available);
}

#[test]
fn answer_shape_rejects_sensitive_or_incomplete_inputs_without_rewriting_valid_bytes() {
    let mut answer = WorkerInputAnswerInput {
        command_id: "shape-test".into(),
        dispatch_id: Uuid::new_v4(),
        input_id: Uuid::new_v4(),
        expected_revision: 1,
        request_digest: "a".repeat(64),
        answers: BTreeMap::from([("design".into(), vec!["  explicit User text 🦀  ".into()])]),
    };
    let original = answer.clone();
    validate_answer_shape(&answer).unwrap();
    assert_eq!(answer, original);
    for values in [
        vec![" ".into()],
        vec!["api_key=syntheticsecret0123456789".into()],
        vec!["same".into(), "same".into()],
        vec!["x".repeat(2049)],
        vec![],
        vec!["bad\0answer".into()],
    ] {
        answer.answers.insert("design".into(), values);
        assert!(validate_answer_shape(&answer).is_err());
    }
    answer = original;
    let mut untrusted = json(&answer).unwrap();
    untrusted["actor"] = json!("User");
    assert!(serde_json::from_value::<WorkerInputAnswerInput>(untrusted).is_err());
    answer.expected_revision = 0;
    assert!(validate_answer_shape(&answer).is_err());
}
