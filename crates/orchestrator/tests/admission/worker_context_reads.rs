//! Actual encrypted stores and borrowed managed workspaces; protocol input and
//! qualification are explicitly synthetic. No child, provider or mount runs.
use super::*;
use codeswitch_orchestrator::{
    admission::worker_context_reads::LiveWorkerReads, native_dispatch::NativeDispatchRecord,
    team_context::TeamContextService, team_inbox::*,
};
use codeswitch_runner::{RunnerBinding, RunnerScope};
use codeswitch_storage::NewEvent;
use managed::ManagedHarness;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{cell::Cell, path::Path};

const THREAD: &str = "11111111-1111-4111-8111-111111111111";

pub(super) fn prepared(
    f: &Fixture,
    root: &Path,
    workspace: Uuid,
    excluded: BTreeSet<String>,
    seal: bool,
    enabled: bool,
) -> Prepared {
    let mut profile = f.protocol_profile(root.to_str().unwrap());
    if enabled {
        profile = profile.with_codex_worker_context_reads_v1().unwrap();
    }
    prepared_inner(
        f,
        root,
        workspace,
        profile,
        Startup {
            excluded,
            seal,
            launch: None,
        },
    )
}

#[cfg(feature = "fixture-dispatch")]
pub(super) fn prepared_for_launch(
    f: &Fixture,
    root: &Path,
    workspace: Uuid,
    profile: SessionProfile,
    command: &codeswitch_runner::RunnerCommand,
    policy: &codeswitch_runner::RunnerPolicy,
) -> Prepared {
    assert!(profile.has_worker_context_reads_v1());
    prepared_inner(
        f,
        root,
        workspace,
        profile,
        Startup {
            excluded: BTreeSet::new(),
            seal: true,
            launch: Some((command, policy)),
        },
    )
}
struct Startup<'a> {
    excluded: BTreeSet<String>,
    seal: bool,
    launch: Option<(
        &'a codeswitch_runner::RunnerCommand,
        &'a codeswitch_runner::RunnerPolicy,
    )>,
}
fn prepared_inner(
    f: &Fixture,
    root: &Path,
    workspace: Uuid,
    profile: SessionProfile,
    options: Startup<'_>,
) -> Prepared {
    let profile_id = Uuid::new_v4();
    let native_profile = NativeExecutionProfile {
        id: profile_id,
        connection: f.connection.clone(),
        role: AdmissionRole::Worker,
        profile_hash: profile.digest(),
        charge_exposure: ChargeExposure::SubscriptionOnly,
        expires_at_ms: now() + 600_000,
        credential_precedence_evidence: Uuid::new_v4(),
        containment_evidence: Uuid::new_v4(),
        runtime_profile_evidence: Uuid::new_v4(),
        revoked: false,
    };
    let observation = match options.launch {
        Some((command, policy)) => {
            NativeProfileObservation::observed_launch(native_profile, &profile, command, policy)
        }
        None => NativeProfileObservation::observed(native_profile, &profile),
    }
    .unwrap();
    f.admission()
        .record_profile(&f.session, &id(), f.revision(), observation)
        .unwrap();
    let mut policy = f.admission().snapshot().unwrap().policies[&f.project].clone();
    policy.revision += 1;
    policy.allowed_profiles.insert(profile_id);
    f.setting(AdmissionSetting::SetProjectPolicy(policy));
    let team = f.approved();
    let approved = team.approved.as_ref().unwrap();
    let assignment = &approved.assignments[0];
    let run = Uuid::new_v4();
    let action = Uuid::new_v4();
    let runner = Uuid::new_v4();
    let state = f.execution(ExecutionOperation::ReserveWriter {
        run_id: run,
        root: root.into(),
        bindings: RunBindings {
            assignment_id: assignment.id,
            assignment_generation: assignment.generation,
            connection: f.connection.clone(),
            supervisor: Some(SupervisorBinding {
                team_id: f.team,
                generation: team.supervisor_generation,
                approved_plan_revision: approved.revision,
            }),
            policy_revision: f.policy_revision(),
            runner_instance: runner,
        },
    });
    let generation = state.runs[&run].lease.generation;
    f.execution(ExecutionOperation::PrepareAction {
        run_id: run,
        writer_generation: generation,
        action_id: action,
        kind: ActionKind::ModelAttempt,
    });
    let mut binding = f.context_binding(&team, assignment.worker_id);
    binding.assignment_id = Some(assignment.id.to_string());
    binding.assignment_generation = Some(assignment.generation);
    binding.workspace_id = Some(workspace.to_string());
    binding.workspace_generation = Some(generation);
    binding.source_revision = team.revision;
    let command = QueueContextCommand {
        command_id: id(),
        expected_revision: 0,
        run_id: run,
        action_id: action,
        writer_generation: generation,
        acknowledgment_capability: AcknowledgmentCapability::ExactManifest,
    };
    let input = f.context_input(binding, Some(assignment));
    let mut context_options = context_options();
    context_options.excluded_event_ids = options.excluded;
    let receipt = if options.seal {
        TeamContextService::new(&f.store).compile_and_queue(
            &f.session,
            &command,
            input,
            &context_options,
        )
    } else {
        ContextDeliveryService::new(&f.store).compile_and_queue(
            &f.session,
            &command,
            input,
            &context_options,
        )
    }
    .unwrap();
    Prepared {
        subject: AdmissionSubject::Worker {
            run_id: run,
            action_id: action,
            generation,
        },
        input: receipt.record.package.provider_input.into_bytes(),
        runner,
        root: Some(root.into()),
        profile_id,
        protocol_profile: profile,
    }
}

fn receive(protocol: &mut CodexSession, value: Value) -> Vec<SessionEvent> {
    protocol
        .receive(&serde_json::to_vec(&value).unwrap())
        .unwrap()
}
fn ready(
    f: &Fixture,
    p: &Prepared,
    managed: &ManagedWorkerAdmission<'_, '_>,
    request: &AdmitRequest,
) -> (CodexSession, OutboundFrame) {
    let turn = managed.prepare_turn(&f.session, request).unwrap();
    let mut protocol = CodexSession::new(p.protocol_profile.clone()).unwrap();
    protocol.initialize("fixture").unwrap();
    receive(
        &mut protocol,
        json!({"id":0,"result":{"userAgent":"synthetic"}}),
    );
    protocol.initialized_notification().unwrap();
    protocol.open_session(None).unwrap();
    receive(
        &mut protocol,
        json!({"id":1,"result":{"thread":{"id":THREAD},"cwd":p.protocol_profile.cwd(),"model":"synthetic-model","modelProvider":"openai","sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"untrusted","approvalsReviewer":"user"}}),
    );
    let frame = protocol
        .start_turn(TurnIntent::new(turn.binding, &p.protocol_profile, turn.input, id()).unwrap())
        .unwrap();
    receive(
        &mut protocol,
        json!({"id":2,"result":{"turn":{"id":"turn","status":"inProgress"}}}),
    );
    (protocol, frame)
}
fn issue<'s, 'c>(
    f: &'s Fixture,
    p: &Prepared,
    managed: &ManagedWorkerAdmission<'s, '_>,
    session: &'c CoreSession,
) -> (LiveWorkerReads<'s, 'c>, CodexSession) {
    let request = f.request(p);
    let (protocol, frame) = ready(f, p, managed, &request);
    let receipt = managed.admit(&f.session, &request, &frame).unwrap();
    let called = Cell::new(0);
    let owner = managed
        .submit_once_with_worker_reads(session, receipt.permit.unwrap(), &frame, |bytes| {
            called.set(called.get() + 1);
            assert_eq!(bytes, frame.bytes());
            Ok(())
        })
        .unwrap();
    assert_eq!(called.get(), 1);
    (owner, protocol)
}
fn request(protocol: &mut CodexSession, n: u64, tool: &str, args: Value) -> WorkerReadRequest {
    let call = format!("call-{n}");
    receive(
        protocol,
        json!({"method":"item/started","params":{"threadId":THREAD,"turnId":"turn","item":{"id":call,"type":"dynamicToolCall","tool":tool,"arguments":args,"status":"inProgress","namespace":null,"contentItems":null,"success":null,"durationMs":null}}}),
    );
    receive(protocol,json!({"id":n+100,"method":"item/tool/call","params":{"threadId":THREAD,"turnId":"turn","callId":call,"namespace":null,"tool":tool,"arguments":args}}))
        .into_iter().find_map(|event| match event {SessionEvent::WorkerRead(WorkerReadEvent::Requested(r))=>Some(r),_=>None}).unwrap()
}
fn snapshot_request(protocol: &mut CodexSession, n: u64) -> WorkerReadRequest {
    request(protocol, n, "codeswitch_worker_team_snapshot", json!({}))
}
fn recipient(f: &Fixture) -> InboxRecipient {
    TeamInboxService::new(&f.store)
        .recipients(&f.session, f.team)
        .unwrap()
        .recipients
        .into_iter()
        .find(|r| r.assignment_id == Some(f.approved().approved.unwrap().assignments[0].id))
        .unwrap()
}
fn page(f: &Fixture, recipient: &InboxRecipient) -> RecipientInboxPage {
    TeamInboxService::new(&f.store)
        .recipient_page(
            &f.session,
            &RecipientInboxQuery {
                recipient: recipient.clone(),
                after: None,
                limit: 16,
            },
        )
        .unwrap()
}

/// Real execution rows and immutable encrypted native-source receipts, with
/// explicitly synthetic native observations (no native process is inferred).
pub(super) fn peer_updates(f: &Fixture, count: usize) -> Vec<TeamInboxRouteReceipt> {
    let p = f.worker(1);
    let dispatch = Uuid::new_v4();
    f.execution(ExecutionOperation::MarkDispatched {
        run_id: p.subject.run_id(),
        writer_generation: p.subject.generation(),
        action_id: p.subject.action_id(),
        dispatch_id: dispatch,
    });
    let native = NativeDispatchRecord {
        revision: 0,
        last_observation_digest: String::new(),
        project_id: f.project.to_string(),
        binding: RunnerBinding {
            core_instance: f.session.instance(),
            core_generation: f.session.generation(),
            run_id: p.subject.run_id(),
            action_id: p.subject.action_id(),
            dispatch_id: dispatch,
            runner_instance: p.runner,
            scope: RunnerScope::ProjectWriter {
                generation: p.subject.generation(),
            },
            authority_digest: "c".repeat(64),
        },
        wire_digest: "d".repeat(64),
        input_digest: "e".repeat(64),
        launch_digest: "f".repeat(64),
        input_written: false,
        provider_accepted: false,
        input_echoed: false,
        native_session_id: Some("synthetic-peer".into()),
        native_turn_id: None,
        provider_status: None,
        stop_requested: false,
        fault: None,
        approval_request: None,
        terminal: None,
        effects: "unknown".into(),
    };
    append_native(f, native, count)
}

#[cfg(feature = "fixture-dispatch")]
pub(super) fn append_peer_updates(
    f: &Fixture,
    previous: &TeamInboxRouteReceipt,
    count: usize,
) -> Vec<TeamInboxRouteReceipt> {
    let saved = f
        .store
        .load_projection(&previous.update.source.projection_key)
        .unwrap()
        .unwrap();
    assert_eq!(saved.revision, previous.update.source.revision);
    let native: NativeDispatchRecord = serde_json::from_value(saved.value).unwrap();
    append_native(f, native, count)
}
fn append_native(
    f: &Fixture,
    mut native: NativeDispatchRecord,
    count: usize,
) -> Vec<TeamInboxRouteReceipt> {
    let run = native.binding.run_id;
    let action = native.binding.action_id;
    let dispatch = native.binding.dispatch_id;
    let key = format!("native.dispatch.v1.{run}.{action}");
    (0..count)
        .map(|_| {
            let previous = native.revision;
            native.revision += 1;
            let kind = "providerObserved";
            let payload =
                json!({"message":format!("PRIVATE-PEER-{}",native.revision),"claim":"unvalidated"});
            native.last_observation_digest = format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(&(kind, &payload, &native)).unwrap())
            );
            let command = format!("native-observation.{dispatch}.{}", native.revision);
            f.store
                .commit(
                    &key,
                    previous,
                    &command,
                    &serde_json::to_value(&native).unwrap(),
                    &[NewEvent::new(
                        f.project.to_string(),
                        "nativeDispatchObserved",
                        json!({"dispatchId":dispatch,
                "runId":run,"actionId":action,"revision":native.revision,
                "kind":kind,"evidenceKind":"observed","simulation":false,"payload":payload}),
                    )],
                )
                .unwrap();
            let proof = f
                .store
                .load_command_evidence(&key, &command)
                .unwrap()
                .unwrap();
            TeamInboxService::new(&f.store)
                .route(
                    &f.session,
                    &RouteTeamUpdateCommand {
                        team_id: f.team,
                        expected_team_revision: f.approved().revision,
                        source: TeamUpdateSource::WorkerObservation {
                            run_id: run,
                            action_id: action,
                            native_revision: native.revision,
                            event_id: proof.events[0].id.parse().unwrap(),
                            event_sequence: proof.events[0].sequence,
                        },
                    },
                )
                .unwrap()
        })
        .collect()
}

#[test]
fn post_start_recent_page_contains_new_peer_sources_without_startup_or_delivery_mutation() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let p = prepared(
        &f,
        workspace.root(),
        h.binding.workspace_id,
        BTreeSet::new(),
        true,
        true,
    );
    let managed = h.wrapper(&workspace);
    let (mut owner, mut protocol) = issue(&f, &p, &managed, &f.session);
    let startup = TeamContextService::new(&f.store)
        .snapshot(p.subject.run_id(), p.subject.action_id())
        .unwrap()
        .unwrap();
    let updates = peer_updates(&f, 23);
    let recipient = recipient(&f);
    let before = page(&f, &recipient);
    let read = snapshot_request(&mut protocol, 1);
    let capsule = owner.prepare(&managed, &read).unwrap();
    assert!(capsule.matches_request(&read));
    let response: Value = serde_json::from_str(capsule.response_json()).unwrap();
    let result = &response["result"];
    let entries = result["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 16);
    assert_eq!(result["queueUpper"], before.queued_through);
    assert_eq!(result["queueLower"], before.queued_through - 15);
    assert_eq!(result["omittedEarlier"], before.queued_through - 16);
    assert!(result["nextCursor"].as_str().is_some());
    assert_eq!(
        entries.last().unwrap()["updateId"],
        updates.last().unwrap().update.update_id
    );
    assert_eq!(
        entries.last().unwrap()["source"],
        serde_json::to_value(&updates.last().unwrap().update.source).unwrap()
    );
    assert!(entries
        .windows(2)
        .all(|e| e[0]["sequence"].as_u64().unwrap() + 1 == e[1]["sequence"].as_u64().unwrap()));
    assert!(!capsule.response_json().contains("PRIVATE-PEER"));
    assert_eq!(result["observation"]["executionAvailable"], false);
    assert_eq!(result["observation"]["artifactConsumptionChanged"], false);
    assert_eq!(result["capturedQueueHead"], before.queued_through);
    assert_eq!(result["ingestion"]["hasMore"], true);
    assert_eq!(capsule.response_digest(),format!("{:x}",Sha256::digest(serde_json::to_vec(&json!({"contentItems":[{"type":"inputText","text":capsule.response_json()}],"success":true})).unwrap())));
    assert_eq!(
        serde_json::to_value(
            TeamContextService::new(&f.store)
                .snapshot(p.subject.run_id(), p.subject.action_id())
                .unwrap()
                .unwrap()
        )
        .unwrap(),
        serde_json::to_value(startup).unwrap()
    );
    assert_eq!(
        serde_json::to_value(page(&f, &recipient)).unwrap(),
        serde_json::to_value(before).unwrap()
    );
    assert!(owner.prepare(&managed, &read).is_err());
    let next = snapshot_request(&mut protocol, 2);
    assert!(
        owner.prepare(&managed, &next).is_err(),
        "pending exact sample must not be replaced"
    );
}

#[test]
fn original_user_exclusion_is_not_reintroduced_by_fresh_snapshot() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    TeamInboxService::new(&f.store)
        .reconcile(
            &f.session,
            &ReconcileTeamInboxRequest {
                team_id: f.team,
                max_events: 16,
            },
        )
        .unwrap();
    let r = recipient(&f);
    let source = page(&f, &r).entries[0].update.source.event_id.to_string();
    let p = prepared(
        &f,
        workspace.root(),
        h.binding.workspace_id,
        [source.clone()].into(),
        true,
        true,
    );
    let sealed = TeamContextService::new(&f.store)
        .snapshot(p.subject.run_id(), p.subject.action_id())
        .unwrap()
        .unwrap();
    assert!(sealed
        .package
        .manifest
        .omissions
        .iter()
        .any(|o| o.event_id == source && o.reason == OmissionReason::UserExcluded));
    let managed = h.wrapper(&workspace);
    let (mut owner, mut protocol) = issue(&f, &p, &managed, &f.session);
    let read = snapshot_request(&mut protocol, 1);
    let capsule = owner.prepare(&managed, &read).unwrap();
    let result: Value = serde_json::from_str(capsule.response_json()).unwrap();
    assert_eq!(result["result"]["excludedInPage"], 1);
    assert!(result["result"]["entries"].as_array().unwrap().is_empty());
    assert!(!capsule.response_json().contains(&source));
}

#[test]
fn invented_cursor_and_unwritten_snapshot_handle_are_refused_without_sampling() {
    for tool in [
        "codeswitch_worker_team_snapshot",
        "codeswitch_worker_evidence_read",
    ] {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
        let h = ManagedHarness::new(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let p = prepared(
            &f,
            workspace.root(),
            h.binding.workspace_id,
            BTreeSet::new(),
            true,
            true,
        );
        let managed = h.wrapper(&workspace);
        let (mut owner, mut protocol) = issue(&f, &p, &managed, &f.session);
        let args = if tool.ends_with("snapshot") {
            json!({"cursor":Uuid::new_v4()})
        } else {
            let entry = page(&f, &recipient(&f)).entries.remove(0);
            json!({"snapshotId":Uuid::new_v4(),"sequence":entry.sequence,"updateId":entry.update.update_id})
        };
        let bad = request(&mut protocol, 1, tool, args);
        assert!(owner.prepare(&managed, &bad).is_err());
        let good = snapshot_request(&mut protocol, 2);
        assert!(owner.prepare(&managed, &good).is_ok());
    }
}

#[test]
fn current_core_plan_profile_and_managed_workspace_fences_prevent_new_samples() {
    for fence in ["core", "plan", "profile", "workspace"] {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
        let h = ManagedHarness::new(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let p = prepared(
            &f,
            workspace.root(),
            h.binding.workspace_id,
            BTreeSet::new(),
            true,
            true,
        );
        let managed = h.wrapper(&workspace);
        let (mut owner, mut protocol) = issue(&f, &p, &managed, &f.session);
        let read = snapshot_request(&mut protocol, 1);
        match fence {
            "core" => {
                ExecutionAuthority::new(&f.store)
                    .begin_core(
                        &id(),
                        ExecutionAuthority::new(&f.store)
                            .snapshot()
                            .unwrap()
                            .revision,
                    )
                    .unwrap();
            }
            "plan" => {
                f.plan(PlanOperation::Stop);
            }
            "profile" => {
                f.setting(AdmissionSetting::RevokeProfile {
                    profile_id: p.profile_id,
                });
            }
            "workspace" => {
                let guard = &managed.workspace().projection_guards()[2];
                let mut saved = f.store.load_projection(&guard.key).unwrap().unwrap();
                saved.value["snapshot"]["revision"] = json!(saved.revision + 1);
                f.store
                    .commit(&guard.key, saved.revision, &id(), &saved.value, &[])
                    .unwrap();
            }
            _ => unreachable!(),
        }
        assert!(owner.prepare(&managed, &read).is_err(), "{fence}");
    }
}

#[test]
fn legacy_profile_or_missing_original_team_seal_cannot_mint_read_owner() {
    for (enabled, seal) in [(false, true), (true, false)] {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
        let h = ManagedHarness::new(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let p = prepared(
            &f,
            workspace.root(),
            h.binding.workspace_id,
            BTreeSet::new(),
            seal,
            enabled,
        );
        let managed = h.wrapper(&workspace);
        let request = f.request(&p);
        let (_, frame) = ready(&f, &p, &managed, &request);
        let receipt = managed.admit(&f.session, &request, &frame).unwrap();
        assert!(managed
            .submit_once_with_worker_reads(&f.session, receipt.permit.unwrap(), &frame, |_| panic!(
                "no submission"
            ))
            .is_err());
        assert_eq!(
            f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state,
            AdmissionState::Reserved
        );
    }
}

#[test]
fn failed_original_submit_returns_no_reader_and_does_not_restore_permit() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let p = prepared(
        &f,
        workspace.root(),
        h.binding.workspace_id,
        BTreeSet::new(),
        true,
        true,
    );
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (_, frame) = ready(&f, &p, &managed, &request);
    let receipt = managed.admit(&f.session, &request, &frame).unwrap();
    let calls = Cell::new(0);
    assert!(managed
        .submit_once_with_worker_reads(&f.session, receipt.permit.unwrap(), &frame, |_| {
            calls.set(calls.get() + 1);
            Err(Error::Persistence(
                "synthetic lost original queue return".into(),
            ))
        })
        .is_err());
    assert_eq!(calls.get(), 1);
    assert_eq!(
        f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state,
        AdmissionState::Claimed
    );
    assert!(managed
        .admit(&f.session, &request, &frame)
        .unwrap()
        .permit
        .is_none());
}

#[test]
fn another_original_worker_request_or_store_cannot_choose_reader_scope() {
    let a = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let b = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let ah = ManagedHarness::new(&a);
    let av = ah.volume();
    let aw = ah.prepare(&av);
    let bh = ManagedHarness::new(&b);
    let bv = bh.volume();
    let bw = bh.prepare(&bv);
    let ap = prepared(
        &a,
        aw.root(),
        ah.binding.workspace_id,
        BTreeSet::new(),
        true,
        true,
    );
    let bp = prepared(
        &b,
        bw.root(),
        bh.binding.workspace_id,
        BTreeSet::new(),
        true,
        true,
    );
    let am = ah.wrapper(&aw);
    let bm = bh.wrapper(&bw);
    let (mut reader, mut protocol) = issue(&a, &ap, &am, &a.session);
    let (_other, mut other_protocol) = issue(&b, &bp, &bm, &b.session);
    let own_request = snapshot_request(&mut protocol, 1);
    let foreign_request = snapshot_request(&mut other_protocol, 1);
    assert!(reader.prepare(&am, &foreign_request).is_err());
    assert!(reader.prepare(&bm, &own_request).is_err());
    let capsule = reader.prepare(&am, &own_request).unwrap();
    assert!(!capsule.matches_request(&foreign_request));
    let response: Value = serde_json::from_str(capsule.response_json()).unwrap();
    assert_eq!(
        response["result"]["observation"]["recipient"]["projectId"],
        a.project.to_string()
    );
    assert!(!capsule.response_json().contains(&b.project.to_string()));
}

#[test]
fn replaced_startup_seal_is_rejected_without_rebinding_original_reader() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let v = h.volume();
    let w = h.prepare(&v);
    let p = prepared(
        &f,
        w.root(),
        h.binding.workspace_id,
        BTreeSet::new(),
        true,
        true,
    );
    let managed = h.wrapper(&w);
    let (mut owner, mut protocol) = issue(&f, &p, &managed, &f.session);
    let key = format!(
        "team.context.snapshot.v1:{}:{}",
        p.subject.run_id(),
        p.subject.action_id()
    );
    let mut saved = f.store.load_projection(&key).unwrap().unwrap();
    saved.value["capturedAt"] = json!("changed immutable startup");
    f.store
        .commit(&key, saved.revision, &id(), &saved.value, &[])
        .unwrap();
    let request = snapshot_request(&mut protocol, 1);
    assert!(owner.prepare(&managed, &request).is_err());
    assert_eq!(f.store.load_projection(&key).unwrap().unwrap().revision, 2);
}
