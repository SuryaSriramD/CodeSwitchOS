//! Actual managed RunnerClient/helper with synthetic Python children only.
//! No installed provider, credential file, account RPC or inference is accessed.
use super::*;
use crate::{
    admission::{AdmissionService, AdmissionSetting, ProjectAdmissionPolicy},
    connections::{ConnectionCommand, ConnectionOperation},
    execution::{ConnectionBinding, ExecutionCommand, ExecutionOperation},
    plans::{PlanActor, PlanCommand, PlanOperation, PlanRegistry},
    worker_request::tests::{with_ready, with_ready_result, Fixture},
    Actor,
};
use codeswitch_providers::{
    session::{CodexSession, SessionAccess, SessionProfile},
    AuthenticationState, BillingSource, ConnectionAuthMode, ConnectionObservation,
};
use codeswitch_runner::{RunnerCommand, RunnerPolicy};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    thread,
};
const DB_KEY: [u8; 32] = [19; 32];
const EMAIL: &str = "probe@example.test";
fn id() -> String {
    Uuid::new_v4().to_string()
}
fn fingerprint() -> String {
    hash(format!("codeswitchos-official-identity-v1\0codex\0{EMAIL}").as_bytes())
}
fn fixture_launch(
    f: &Fixture,
    job: Uuid,
    workspace: &ManagedWorkspaceExecution<'_>,
    mode: &str,
) -> (PrepareRuntimeProbe, WorkerLaunchConfiguration, PathBuf) {
    fixture_launch_policy(f, job, workspace, mode, true)
}
pub(crate) fn fixture_launch_policy(
    f: &Fixture,
    job: Uuid,
    workspace: &ManagedWorkspaceExecution<'_>,
    mode: &str,
    create_policy: bool,
) -> (PrepareRuntimeProbe, WorkerLaunchConfiguration, PathBuf) {
    let account = fingerprint();
    let observed = ConnectionObservation {
        provider: ProviderKind::Codex,
        installed: true,
        version: Some("0.153.4".into()),
        authentication: AuthenticationState::Authenticated,
        auth_mode: ConnectionAuthMode::Subscription,
        account_fingerprint: Some(account.clone()),
        account_label: None,
        observed_at: chrono::Utc::now().to_rfc3339(),
        billing_source: BillingSource::Unknown,
        credential_precedence_verified: false,
        execution_eligible: false,
        detail: "Synthetic runtime probe fixture".into(),
    };
    let registry = f
        .service
        .update_connection(
            &ConnectionCommand {
                command_id: id(),
                expected_revision: f.service.connections().unwrap().revision,
                actor: Actor::User,
                operation: ConnectionOperation::Connect {
                    provider: ProviderKind::Codex,
                    expected_fingerprint: account,
                    expected_runtime_version: "0.153.4".into(),
                },
            },
            Some(&observed),
        )
        .unwrap();
    let c = &registry.connections[0];
    let connection = ConnectionBinding {
        id: c.id.parse().unwrap(),
        generation: c.generation,
        provider: ProviderKind::Codex,
        account_fingerprint: c.account_fingerprint.clone(),
        runtime_version: c.version.clone(),
        configuration_digest: "b".repeat(64),
    };
    let profile_id = Uuid::new_v4();
    let admission = AdmissionService::new(&f.service.store);
    if create_policy {
        admission
            .update_setting(
                &f.session,
                &id(),
                admission.snapshot().unwrap().revision,
                &Actor::User,
                AdmissionSetting::SetProjectPolicy(ProjectAdmissionPolicy {
                    project_id: workspace.binding().project_id.parse().unwrap(),
                    revision: 1,
                    allowed_profiles: BTreeSet::from([profile_id]),
                    allow_unattended: false,
                    max_active_attempts: 1,
                    max_total_attempts: 1,
                }),
            )
            .unwrap();
    }
    let marker = f._temp.path().join(format!("{mode}-probe-frames.jsonl"));
    // Python is a measured synthetic child executable. It consumes the exact
    // fixed app-server argument shape by opening this fixture file in anchored cwd.
    let script = format!(
        r#"import json, os, sys, time
mode={mode}
marker={marker}
def send(value):
    data=(json.dumps(value)+'\n').encode()
    if mode=='fragmented':
        for byte in data:
            os.write(1,bytes([byte]))
            time.sleep(0.0002)
    else:
        os.write(1,data)
account={{'requiresOpenaiAuth':True,'account':{{'type':'chatgpt','email':'probe@example.test','planType':'pro','token':'PRIVATE-PROBE-SECRET'}}}}
for line in sys.stdin.buffer:
    with open(marker,'ab') as out: out.write(line)
    value=json.loads(line)
    method=value.get('method')
    if mode=='stall':
        time.sleep(20)
    if mode=='server-request' and method=='initialize':
        send({{'id':'refresh','method':'account/chatgptAuthTokens/refresh','params':{{}}}})
        continue
    if method=='initialize':
        send({{'id':0,'result':{{'userAgent':'synthetic','platformFamily':'unix','platformOs':'macos','codexHome':'PRIVATE-PROBE-HOME'}}}})
    elif method=='initialized': pass
    elif method=='account/read':
        assert value['params']=={{'refreshToken':False}}
        if mode=='changed-account' and value['id']==3:
            account['account']['email']='other@example.test'
        send({{'id':value['id'],'result':account}})
        if mode=='late-update' and value['id']==3:
            send({{'method':'account/updated','params':{{'authMode':'apiKey'}}}})
    elif method=='config/read':
        assert value['params']=={{'includeLayers':False,'cwd':os.getcwd()}}
        send({{'id':2,'result':{{'config':{{'sandbox_mode':'read-only','approval_policy':'on-request','mcp_servers':{{'private':{{'command':'PRIVATE-PROBE-SECRET'}}}}}}}}}})
    else:
        raise Exception('unexpected model or tool request')
if mode=='nonzero': sys.exit(7)
"#,
        mode = serde_json::to_string(mode).unwrap(),
        marker = serde_json::to_string(marker.to_str().unwrap()).unwrap()
    );
    fs::write(workspace.root().join("app-server"), script).unwrap();
    let helper = std::env::var_os("CODESWITCH_RUNNER_TEST_HELPER")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::current_exe()
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("codeswitch-runner")
        })
        .canonicalize()
        .unwrap();
    let launch = WorkerLaunchConfiguration {
        helper_path: helper,
        command: RunnerCommand {
            program: Path::new("/usr/bin/python3").canonicalize().unwrap(),
            arguments: vec![
                "app-server".into(),
                "--stdio".into(),
                "-c".into(),
                "analytics.enabled=false".into(),
            ],
            working_directory: workspace.root().into(),
            environment: BTreeMap::new(),
        },
        policy: RunnerPolicy {
            heartbeat_timeout_ms: 10_000,
            max_runtime_ms: 10_000,
            stop_grace_ms: 50,
            max_output_bytes: 64 * 1024,
            io_mode: RunnerIoMode::Duplex,
        },
        profile: SessionProfile::new(
            ProviderKind::Codex,
            connection.runtime_version.clone(),
            connection.configuration_digest.clone(),
            workspace.root().into(),
            "synthetic-model-never-used".into(),
            SessionAccess::ReadOnly,
        )
        .unwrap(),
        app_version: "0.1.0".into(),
        client_message_id: Uuid::nil(),
        handshake_timeout: Duration::from_secs(3),
    };
    let request = PrepareRuntimeProbe {
        command_id: id(),
        probe_id: Uuid::new_v4(),
        expected_job_revision: f
            .service
            .assignment_workspaces()
            .get(&f.session, job)
            .unwrap()
            .revision,
        target: QualificationTarget {
            id: Uuid::new_v4(),
            profile_id,
            job_id: job,
            project_id: workspace.binding().project_id.parse().unwrap(),
            policy_revision: 1,
            connection,
            role: AdmissionRole::Worker,
            enabled_surfaces: BTreeSet::new(),
            valid_for_ms: 60_000,
        },
    };
    (request, launch, marker)
}
fn finish(owner: &mut RuntimeProbeOwner<'_, '_>) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !owner.terminal_seen {
        let _ = owner.poll();
        assert!(
            Instant::now() < deadline,
            "probe did not reach bounded terminal: {:?}",
            owner.record()
        );
        thread::sleep(Duration::from_millis(3));
    }
    owner.save_current().unwrap();
}
fn frames(path: &Path) -> Vec<serde_json::Value> {
    if !path.exists() {
        return vec![];
    }
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
fn assert_fenced(f: &Fixture, record: &RuntimeProbeRecord) {
    let lifecycle = WorkspaceLifecycleService::new(&f.service.store);
    assert!(lifecycle
        .snapshot()
        .unwrap()
        .active
        .contains_key(&record.lifecycle_id.unwrap()));
    for kind in [LifecycleKind::Detach, LifecycleKind::Prepare] {
        assert!(lifecycle
            .begin(
                &f.session,
                &LifecycleRequest {
                    command_id: id(),
                    expected_revision: lifecycle.snapshot().unwrap().revision,
                    target: LifecycleTarget::Workspace {
                        workspace_id: record.binding.workspace.workspace_id
                    },
                    kind,
                    operation_digest: "a".repeat(64)
                }
            )
            .is_err());
    }
    assert!(crate::workspace_lifecycle::writer_guard(
        &f.service.store,
        &record.binding.physical_scope
    )
    .is_err());
    let authority = ExecutionAuthority::new(&f.service.store);
    let team = PlanRegistry::new(&f.service.store)
        .snapshot(record.binding.job.team_id)
        .unwrap()
        .unwrap();
    let error = authority
        .execute(
            &f.session,
            &ExecutionCommand {
                command_id: id(),
                expected_revision: authority.snapshot().unwrap().revision,
                operation: ExecutionOperation::ReserveWriter {
                    run_id: Uuid::new_v4(),
                    root: record.binding.physical_scope.canonical_path.clone(),
                    bindings: crate::execution::RunBindings {
                        assignment_id: record.binding.job.assignment_id,
                        assignment_generation: record.binding.job.assignment_generation,
                        connection: record.binding.connection.clone(),
                        supervisor: Some(crate::execution::SupervisorBinding {
                            team_id: team.team_id,
                            generation: team.supervisor_generation,
                            approved_plan_revision: record.binding.job.approved_plan_revision,
                        }),
                        policy_revision: record.binding.policy_revision,
                        runner_instance: Uuid::new_v4(),
                    },
                },
            },
        )
        .unwrap_err();
    assert!(
        error.to_string().contains("lifecycle"),
        "writer must fail on the probe fence: {error}"
    );
}
#[test]
fn managed_fixed_probe_records_actual_receipts_without_model_authority_or_lifecycle_release() {
    let f = Fixture::new();
    with_ready(&f, |job, workspace| {
        let (request, launch, marker) = fixture_launch(&f, job, workspace, "normal");
        let before = AdmissionService::new(&f.service.store).snapshot().unwrap();
        let preparation = f
            .service
            .prepare_runtime_probe(
                &f.session,
                &request,
                workspace,
                launch.clone(),
                VolumeOperationOptions::default(),
            )
            .unwrap();
        assert!(!marker.exists());
        assert_probe_owned(&f.service.store, &preparation.record);
        // Legacy callers retain the original request digest and omit the new
        // optional purpose authorization entirely from their persisted bytes.
        assert_eq!(
            preparation.record.request_digest,
            digest(&(
                &request,
                admission::launch_command_digest(&launch.command, &launch.policy).unwrap(),
                launch.profile.digest(),
                &launch.helper_path,
                &launch.app_version,
                launch.handshake_timeout.as_millis(),
            ))
            .unwrap()
        );
        let legacy_binding = serde_json::to_value(&preparation.record.binding).unwrap();
        assert!(legacy_binding.get("explicitAuthorization").is_none());
        let restored: RuntimeProbeBinding = serde_json::from_value(legacy_binding).unwrap();
        assert_eq!(restored, preparation.record.binding);
        assert_fenced(&f, &preparation.record);
        let mut owner = preparation.owner.unwrap();
        owner.start().unwrap();
        finish(&mut owner);
        let record = owner.record().clone();
        assert_eq!(record.phase, RuntimeProbePhase::Observed);
        assert_probe_owned(&f.service.store, &record);
        assert!(record.fault.is_none(), "{record:?}");
        assert_eq!(record.writes.len(), 5);
        assert_eq!(record.responses.len(), 4);
        assert!(record.files_remeasured_equal);
        assert!(record
            .writes
            .iter()
            .all(|w| w.control_sequence.is_some() && w.written_sequence.is_some()));
        let facts = record.facts.as_ref().unwrap();
        assert_eq!(facts.model_requests_sent, 0);
        assert!(!facts.execution_eligible && !facts.credential_precedence_verified);
        let methods = frames(&marker);
        assert_eq!(
            methods
                .iter()
                .map(|v| v["method"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec![
                "initialize",
                "initialized",
                "account/read",
                "config/read",
                "account/read"
            ]
        );
        assert!(
            record.runner.run_id.is_nil()
                && record.runner.action_id.is_nil()
                && record.runner.dispatch_id.is_nil()
        );
        assert_eq!(owner.stop().unwrap(), &record); // sealed terminal evidence is immutable
        assert_fenced(&f, &record);
        drop(owner);
        assert_fenced(&f, &record);
        let retry = f
            .service
            .prepare_runtime_probe(
                &f.session,
                &request,
                workspace,
                launch,
                VolumeOperationOptions::default(),
            )
            .unwrap();
        assert!(retry.owner.is_none());
        assert_eq!(retry.record, record);
        assert_eq!(frames(&marker).len(), 5);
        let after = AdmissionService::new(&f.service.store).snapshot().unwrap();
        assert_eq!(value(&before).unwrap(), value(&after).unwrap());
        assert!(
            after.profiles.is_empty()
                && after.attempts.is_empty()
                && after.acknowledgments.is_empty()
        );
        assert!(ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap()
            .runs
            .is_empty());
        let encoded = serde_json::to_string(&record).unwrap();
        for secret in ["PRIVATE-PROBE-SECRET", "PRIVATE-PROBE-HOME", EMAIL] {
            assert!(!encoded.contains(secret));
        }
        let operation = WorkspaceLifecycleService::new(&f.service.store)
            .operation(record.lifecycle_id.unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(
            operation.phase,
            crate::workspace_lifecycle::LifecyclePhase::Uncertain
        );
        assert_eq!(
            f.service
                .runtime_probe_history(request.probe_id)
                .unwrap()
                .unwrap(),
            record
        );
    });
}
#[test]
fn fragmented_managed_output_is_bounded_and_server_requests_or_nonzero_exits_never_qualify() {
    for mode in [
        "fragmented",
        "server-request",
        "changed-account",
        "late-update",
        "nonzero",
    ] {
        let f = Fixture::new();
        with_ready(&f, |job, workspace| {
            let (request, launch, marker) = fixture_launch(&f, job, workspace, mode);
            let mut owner = f
                .service
                .prepare_runtime_probe(
                    &f.session,
                    &request,
                    workspace,
                    launch,
                    VolumeOperationOptions::default(),
                )
                .unwrap()
                .owner
                .unwrap();
            owner.start().unwrap();
            finish(&mut owner);
            if mode == "fragmented" {
                assert_eq!(
                    owner.record().phase,
                    RuntimeProbePhase::Observed,
                    "{:?}",
                    owner.record()
                );
            } else {
                assert_eq!(owner.record().phase, RuntimeProbePhase::Uncertain);
                assert!(owner.record().facts.is_none());
            }
            assert!(owner.record().revision < MAX_REVISIONS);
            assert_fenced(&f, owner.record());
            assert!(frames(&marker).iter().all(|v| [
                "initialize",
                "initialized",
                "account/read",
                "config/read"
            ]
            .contains(&v["method"].as_str().unwrap())));
            if mode == "server-request" {
                assert_eq!(frames(&marker).len(), 1);
            }
        });
    }
}
#[test]
fn unsupported_launches_do_not_create_intents_fences_or_native_children() {
    let f = Fixture::new();
    with_ready(&f, |job, workspace| {
        let (request, launch, marker) = fixture_launch(&f, job, workspace, "normal");
        let before = WorkspaceLifecycleService::new(&f.service.store)
            .snapshot()
            .unwrap()
            .revision;
        for change in 0..4 {
            let mut bad = launch.clone();
            match change {
                0 => bad
                    .command
                    .arguments
                    .push("--arbitrary-startup-flag".into()),
                1 => {
                    bad.command
                        .environment
                        .insert("DYLD_INSERT_LIBRARIES".into(), "/arbitrary".into());
                }
                2 => bad.policy.io_mode = RunnerIoMode::TerminalCapture,
                3 => bad.command.working_directory = f._temp.path().into(),
                _ => unreachable!(),
            }
            assert!(f
                .service
                .prepare_runtime_probe(
                    &f.session,
                    &request,
                    workspace,
                    bad,
                    VolumeOperationOptions::default()
                )
                .is_err());
        }
        assert!(!marker.exists());
        assert!(f
            .service
            .runtime_probe_history(request.probe_id)
            .unwrap()
            .is_none());
        assert_eq!(
            WorkspaceLifecycleService::new(&f.service.store)
                .snapshot()
                .unwrap()
                .revision,
            before
        );
    });
}
#[test]
fn stop_before_started_and_lost_commit_ack_preserve_monotone_durable_history() {
    let f = Fixture::new();
    with_ready(&f, |job, workspace| {
        let (request, launch, marker) = fixture_launch(&f, job, workspace, "normal");
        let mut owner = f
            .service
            .prepare_runtime_probe(
                &f.session,
                &request,
                workspace,
                launch,
                VolumeOperationOptions::default(),
            )
            .unwrap()
            .owner
            .unwrap();
        owner.start().unwrap();
        // Hold the actual correlated Started result before the owner processes
        // it, then stop first. This deterministically exercises the late event.
        let deadline = Instant::now() + Duration::from_secs(5);
        let started = loop {
            match owner
                .runner
                .as_mut()
                .unwrap()
                .poll(Duration::from_millis(20))
                .unwrap()
            {
                item @ ClientPoll::Started { .. } => break item,
                ClientPoll::Pending => assert!(Instant::now() < deadline),
                other => panic!("unexpected synthetic startup event: {other:?}"),
            }
        };
        let persisted = owner.record().clone();
        let process_id = match &started {
            ClientPoll::Started { process_id } => *process_id,
            _ => unreachable!(),
        };
        // Persist Stop, but make the owner unable to see its acknowledgment.
        LOSE_TRANSITION_REPLY.with(|flag| flag.set(true));
        assert!(owner.stop().is_err());
        assert_eq!(owner.record(), &persisted);
        let pending = owner.pending_commit.as_ref().unwrap().clone();
        assert_eq!(
            f.service
                .runtime_probe_history(request.probe_id)
                .unwrap()
                .unwrap(),
            pending
        );
        // A late Started frame may add the real PID, never reverse Stop to Started.
        owner.observe(started).unwrap();
        owner.save_current().unwrap();
        assert_eq!(owner.record().phase, RuntimeProbePhase::Uncertain);
        assert_eq!(owner.record().process_id, Some(process_id));
        assert_eq!(owner.record().fault, Some(RuntimeProbeFault::StopRequested));
        assert!(owner.pending_commit.is_none());
        finish(&mut owner);
        assert!(frames(&marker).is_empty());
        assert_fenced(&f, owner.record());
        let record = owner.record().clone();
        assert_eq!(owner.stop().unwrap(), &record);
    });
}
#[test]
fn plan_account_policy_and_measured_helper_revocations_fence_before_spawn() {
    for change in 0..4 {
        let f = Fixture::new();
        let result = with_ready_result(&f, |job, workspace| {
            let (request, mut launch, marker) = fixture_launch(&f, job, workspace, "normal");
            if change == 3 {
                let path = f._temp.path().join("measured-runner");
                fs::copy(&launch.helper_path, &path).unwrap();
                launch.helper_path = path.canonicalize().unwrap();
            }
            let mut owner = f
                .service
                .prepare_runtime_probe(
                    &f.session,
                    &request,
                    workspace,
                    launch.clone(),
                    VolumeOperationOptions::default(),
                )?
                .owner
                .unwrap();
            match change {
                0 => {
                    let registry = PlanRegistry::new(&f.service.store);
                    let team = registry
                        .snapshot(owner.record().binding.job.team_id)?
                        .unwrap();
                    registry.execute(
                        &f.session,
                        &PlanCommand {
                            command_id: id(),
                            expected_revision: team.revision,
                            team_id: team.team_id,
                            actor: PlanActor::User,
                            operation: PlanOperation::Stop,
                        },
                    )?;
                }
                1 => {
                    f.service.update_connection(
                        &ConnectionCommand {
                            command_id: id(),
                            expected_revision: f.service.connections()?.revision,
                            actor: Actor::User,
                            operation: ConnectionOperation::Disconnect {
                                provider: ProviderKind::Codex,
                            },
                        },
                        None,
                    )?;
                }
                2 => {
                    let admission = AdmissionService::new(&f.service.store);
                    let mut policy =
                        admission.snapshot()?.policies[&request.target.project_id].clone();
                    policy.revision += 1;
                    admission.update_setting(
                        &f.session,
                        &id(),
                        admission.snapshot()?.revision,
                        &Actor::User,
                        AdmissionSetting::SetProjectPolicy(policy),
                    )?;
                }
                3 => {
                    fs::write(&launch.helper_path, b"changed measured helper bytes").unwrap();
                }
                _ => unreachable!(),
            }
            assert!(owner.start().is_err());
            assert!(!marker.exists());
            assert!(owner.runner.is_none());
            let retry = f.service.prepare_runtime_probe(
                &f.session,
                &request,
                workspace,
                launch,
                VolumeOperationOptions::default(),
            )?;
            assert!(retry.owner.is_none());
            assert_fenced(&f, &retry.record);
            Ok(())
        });
        result.unwrap();
    }
}
#[test]
fn live_authority_revocation_prevents_further_fixed_frames_and_restart_cannot_relaunch() {
    let f = Fixture::new();
    let result = with_ready_result(&f, |job, workspace| {
        let (request, launch, marker) = fixture_launch(&f, job, workspace, "normal");
        let mut owner = f
            .service
            .prepare_runtime_probe(
                &f.session,
                &request,
                workspace,
                launch.clone(),
                VolumeOperationOptions::default(),
            )?
            .owner
            .unwrap();
        owner.start()?;
        let deadline = Instant::now() + Duration::from_secs(5);
        while owner.record().writes.is_empty() {
            owner.poll()?;
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(3));
        }
        assert_eq!(owner.record().writes.len(), 1);
        let reopened = CoordinatorService::new(Store::open(&f.database, &DB_KEY).unwrap());
        let session = reopened.begin_execution_lifecycle()?;
        assert!(owner.poll().is_err());
        drop(owner);
        let retry = reopened.prepare_runtime_probe(
            &session,
            &request,
            workspace,
            launch,
            VolumeOperationOptions::default(),
        )?;
        assert!(retry.owner.is_none());
        assert!(retry.record.facts.is_none());
        assert!(frames(&marker).len() <= 1);
        assert!(WorkspaceLifecycleService::new(&reopened.store)
            .snapshot()?
            .active
            .contains_key(&retry.record.lifecycle_id.unwrap()));
        assert!(AdmissionService::new(&reopened.store)
            .snapshot()?
            .attempts
            .is_empty());
        Ok(())
    });
    assert!(
        result.is_err(),
        "old workspace owner must observe changed core"
    );
}
#[test]
fn model_transport_rejects_probe_owner_and_changed_history_fails_authentication() {
    let f = Fixture::new();
    with_ready(&f, |job, workspace| {
        let (request, launch, _) = fixture_launch(&f, job, workspace, "normal");
        let mut owner = f
            .service
            .prepare_runtime_probe(
                &f.session,
                &request,
                workspace,
                launch.clone(),
                VolumeOperationOptions::default(),
            )
            .unwrap()
            .owner
            .unwrap();
        owner.start().unwrap();
        let runner = owner.runner.take().unwrap();
        assert!(crate::native_transport::NativeTransport::attach(
            runner,
            CodexSession::new(launch.profile).unwrap().into()
        )
        .is_err());
        let mut saved = f
            .service
            .store
            .load_projection(&key(request.probe_id))
            .unwrap()
            .unwrap();
        saved.value["binding"]["policyRevision"] = serde_json::json!(900);
        f.service
            .store
            .commit(
                &key(request.probe_id),
                saved.revision,
                &id(),
                &saved.value,
                &[],
            )
            .unwrap();
        assert!(f.service.runtime_probe_history(request.probe_id).is_err());
        assert!(owner.start().is_err());
    });
}

#[test]
fn current_policy_change_after_initialize_blocks_all_later_provider_frames() {
    let f = Fixture::new();
    with_ready(&f, |job, workspace| {
        let (request, launch, marker) = fixture_launch(&f, job, workspace, "normal");
        let mut owner = f
            .service
            .prepare_runtime_probe(
                &f.session,
                &request,
                workspace,
                launch,
                VolumeOperationOptions::default(),
            )
            .unwrap()
            .owner
            .unwrap();
        owner.start().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while owner.record().writes.is_empty() {
            owner.poll().unwrap();
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(3));
        }
        let admission = AdmissionService::new(&f.service.store);
        let mut policy = admission.snapshot().unwrap().policies[&request.target.project_id].clone();
        policy.revision += 1;
        admission
            .update_setting(
                &f.session,
                &id(),
                admission.snapshot().unwrap().revision,
                &Actor::User,
                AdmissionSetting::SetProjectPolicy(policy),
            )
            .unwrap();
        assert!(owner.poll().is_err());
        finish(&mut owner);
        assert_eq!(owner.record().phase, RuntimeProbePhase::Uncertain);
        assert_eq!(owner.record().writes.len(), 1);
        assert!(frames(&marker).len() <= 1);
        assert_fenced(&f, owner.record());
    });
}

fn assert_probe_owned(store: &Store, record: &RuntimeProbeRecord) {
    let primary = key(record.probe_id);
    let original = store
        .authenticated_command_projection(&primary, &record.last_command)
        .unwrap()
        .unwrap();
    let project = record.binding.job.project_id.to_string();
    let ownership = codeswitch_storage::InventoryOwnership::project(&project);
    assert_eq!(original.ownership, ownership);
    assert_eq!(original.projection, value(record).unwrap());
    let original = store
        .load_command_evidence(&primary, &record.last_command)
        .unwrap()
        .unwrap();
    assert_eq!(original.events.len(), 1);
    assert_eq!(
        store.event_ownership(original.events[0].sequence).unwrap(),
        Some(ownership)
    );
    let inventory = store.project_deletion_inventory(&project).unwrap();
    for identity in [
        format!(
            "workspace.managed.repository.v1:{}",
            record.binding.workspace.workspace_id
        ),
        format!("workspace.storage.volume.v1:{}", record.binding.volume_id),
    ] {
        let resource = inventory
            .resources
            .iter()
            .find(|r| r.resource.identity == identity)
            .unwrap();
        assert_eq!(
            resource.resource.kind,
            codeswitch_storage::InventoryResourceKind::ManagedResource
        );
        assert_eq!(resource.resource.bytes, None);
        assert!(resource.referenced_by_projects.contains(&project));
        assert!(!resource.physical_state_verified);
    }
}
