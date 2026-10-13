//! Real encrypted Store, native writer/run/Fresh, local process and shared
//! admission join. Qualification and publisher trust are explicit cfg(test)
//! facts only: these tests do not qualify any provider/account/OS confinement.
use super::*;
use crate::{
    admission::{
        conversation::{ConversationProfileEvidence, QualifiedConversationProfile},
        AccountAttemptLimit, AdmissionService, AdmissionSetting, ProjectAdmissionPolicy,
    },
    connections::{ConnectionCommand, ConnectionOperation},
    execution::PhysicalScope,
    Actor,
};
use codeswitch_providers::{
    AuthenticationState, BillingSource, ChargeExposure, ConnectionAuthMode, ConnectionObservation,
};
use codeswitch_storage::ordinary_archive::{
    ActiveTurnRecord, ArchivePhase, CatalogMetadata, IndexedConversationRecord, IndexedTurnRecord,
    INDEXED_RECORD_FORMAT,
};
use serde_json::json;
use std::{
    collections::BTreeMap,
    thread,
    time::{Duration, Instant},
};

struct Fixture {
    _dir: tempfile::TempDir,
    _provider_lock: Option<codeswitch_storage::RetainedApplicationLock>,
    service: Arc<CoordinatorService>,
    session: CoreSession,
    owner: NativeOrdinarySend,
}
impl Fixture {
    fn new(exposure: ChargeExposure, fault: &str) -> Self {
        Self::with_prompt(exposure, fault, "Exact immutable fixture prompt")
    }
    fn with_prompt(exposure: ChargeExposure, fault: &str, prompt: &str) -> Self {
        Self::with_provider(exposure, fault, prompt, ProviderKind::Codex)
    }
    fn with_provider(
        exposure: ChargeExposure,
        fault: &str,
        prompt: &str,
        provider: ProviderKind,
    ) -> Self {
        Self::with_provider_codec(exposure, fault, prompt, provider, None)
    }
    fn with_provider_codec(
        exposure: ChargeExposure,
        fault: &str,
        prompt: &str,
        provider: ProviderKind,
        codec: Option<NativeOrdinaryOutputCodec>,
    ) -> Self {
        Self::with_provider_codec_consent(exposure, fault, prompt, provider, codec, true)
    }
    fn with_provider_consent(
        exposure: ChargeExposure,
        fault: &str,
        prompt: &str,
        provider: ProviderKind,
        approved: bool,
    ) -> Self {
        Self::with_provider_codec_consent(exposure, fault, prompt, provider, None, approved)
    }
    fn with_provider_codec_consent(
        exposure: ChargeExposure,
        fault: &str,
        prompt: &str,
        provider: ProviderKind,
        codec: Option<NativeOrdinaryOutputCodec>,
        approved: bool,
    ) -> Self {
        let (archive_provider, version) = match provider {
            ProviderKind::Codex => (ArchiveProvider::Codex, "0.153.4"),
            ProviderKind::Claude => (ArchiveProvider::Claude, "2.1.283"),
        };
        let mut source = crate::ordinary_history::reads::tests::Fixture::provider_ready();
        source.service.runtime_policy_trust = crate::runtime_policy::tests::TRUST;
        source
            .service
            .install_runtime_policy(
                Uuid::new_v4(),
                &crate::runtime_policy::tests::sign(crate::runtime_policy::tests::payload(1, true)),
            )
            .unwrap();
        source.activate_empty(); // Explicit test-only quiescence callback, no provider evidence.
        crate::connections::current::tests::warm(&source.service, &source.session);
        if let Some(codec) = codec {
            source.service = source.service.with_ordinary_output_codec(codec).unwrap();
        }
        let service = Arc::new(source.service);
        let blobs = Arc::new(source.blobs);
        let session = source.session;
        let copy = service
            .resolve_working_copy(&session, source.project, "original")
            .unwrap();
        let native = service
            .mint_ordinary_history_request(&session, source.project, None)
            .unwrap();
        let append = service
            .prepare_ordinary_history_append(
                &session,
                &blobs,
                native,
                b"exact local startup fixture input",
                |_, id| {
                    let header = serde_json::to_vec(
                        &json!({"workingCopy":copy.binding,"workingCopyRoot":copy.root}),
                    )
                    .unwrap();
                    let turn = serde_json::to_vec(
                        &json!({"prompt":"Joined native startup fixture","parallelEnabled":false}),
                    )
                    .unwrap();
                    Ok(OrdinaryHistoryUpdateContent {
                        conversation_body: header.clone(),
                        turn_body: Some(turn.clone()),
                        changes: vec![
                            ArchiveRecordChange::Conversation {
                                expected_revision: 0,
                                record: IndexedConversationRecord {
                                    format: INDEXED_RECORD_FORMAT,
                                    project_id: id.project_id,
                                    conversation_id: id.conversation_id,
                                    body: body_ref(&header),
                                    catalog: CatalogMetadata {
                                        title: "Startup fixture".into(),
                                        provider: archive_provider,
                                        updated_at: 1,
                                        phase: Some(ArchivePhase::Queued),
                                        needs_attention: false,
                                    },
                                    first_turn: Some(id.clone()),
                                    last_turn_ordinal: 1,
                                    closed_through_ordinal: 0,
                                    redaction_generation: 1,
                                },
                            },
                            ArchiveRecordChange::Turn {
                                expected_revision: 0,
                                record: IndexedTurnRecord {
                                    format: INDEXED_RECORD_FORMAT,
                                    identity: id.clone(),
                                    body: body_ref(&turn),
                                    ordinal: 1,
                                    closed: false,
                                },
                            },
                            ArchiveRecordChange::ActiveTurn {
                                expected_revision: 0,
                                record: ActiveTurnRecord {
                                    format: INDEXED_RECORD_FORMAT,
                                    project_id: id.project_id,
                                    conversation_id: id.conversation_id,
                                    identity: Some(id.clone()),
                                },
                            },
                        ],
                    })
                },
            )
            .unwrap();
        // The actual expected-blob publication must preserve the already
        // completed provider proof; this is a read, never a fixture refresh.
        service
            .inspect_current_provider_connections(&session)
            .unwrap();
        let mut owner = service
            .prepare_ordinary_history_send(&session, append, &copy.binding, &copy.root)
            .unwrap();
        for expected in [
            OrdinarySendDisposition::OriginRetained,
            OrdinarySendDisposition::WriterHeld,
            OrdinarySendDisposition::RunHeld,
            OrdinarySendDisposition::FreshRetained,
        ] {
            assert_eq!(
                service
                    .advance_ordinary_history_send(&session, &mut owner)
                    .unwrap(),
                expected
            );
            service
                .inspect_current_provider_connections(&session)
                .unwrap();
        }
        let observation = ConnectionObservation {
            provider,
            installed: true,
            version: Some(version.into()),
            authentication: AuthenticationState::Authenticated,
            auth_mode: ConnectionAuthMode::Subscription,
            account_fingerprint: Some("a".repeat(64)),
            account_label: None,
            observed_at: chrono::Utc::now().to_rfc3339(),
            billing_source: BillingSource::Unknown,
            credential_precedence_verified: false,
            execution_eligible: false,
            detail: "Synthetic qualification; actual local protocol fixture only".into(),
        };
        let registry = service
            .update_connection(
                &ConnectionCommand {
                    command_id: Uuid::new_v4().to_string(),
                    expected_revision: service.connections().unwrap().revision,
                    actor: Actor::User,
                    operation: ConnectionOperation::Connect {
                        provider,
                        expected_fingerprint: observation.account_fingerprint.clone().unwrap(),
                        expected_runtime_version: version.into(),
                    },
                },
                Some(&observation),
            )
            .unwrap();
        let saved = &registry.connections[0];
        let (account,credentials)=codeswitch_providers::connection::ordinary::codex_credential_route(
            &json!({"requiresOpenaiAuth":true,"account":{"type":"chatgpt","email":"fixture@example.test","planType":"pro"}}),
            &json!({"config":{"forced_login_method":"chatgpt","model_provider":"openai","model_providers":{}}}),
        ).unwrap();
        // Synthetic qualification below is deliberately insufficient for
        // Claude: actual bootstrap cannot provide exact organization identity.
        let (account, credentials) = if provider == ProviderKind::Claude {
            ("b".repeat(64), "c".repeat(64))
        } else {
            (account, credentials)
        };
        let (spec, input) = if provider == ProviderKind::Claude {
            let input = ClaudeTurnInput::new(
                prompt.into(),
                Some("fixture-model".into()),
                Some("low".into()),
            )
            .unwrap();
            let mut spec = claude::specification(&copy.root, fault);
            input.bind_launch(&mut spec).unwrap();
            (spec, StartupInput::Claude(Box::new(input)))
        } else {
            (
                specification(&copy.root, fault),
                StartupInput::Codex(Box::new(CodexTurnInput {
                    prompt: prompt.into(),
                    model: Some("fixture-model".into()),
                    effort: Some("low".into()),
                    coordinator_tools: json!([]),
                })),
            )
        };
        let measured =
            codeswitch_providers::qualification::measure_launch_files(&spec.program, &spec.program)
                .unwrap();
        let profile_id = Uuid::new_v4();
        let grant =
            QualifiedConversationProfile::from_native_evidence(ConversationProfileEvidence {
                id: profile_id,
                policy_profile_id: profile_id,
                connection: crate::execution::ConnectionBinding {
                    id: saved.id.parse().unwrap(),
                    generation: saved.generation,
                    provider: saved.provider,
                    account_fingerprint: saved.account_fingerprint.clone(),
                    runtime_version: saved.version.clone(),
                    configuration_digest: credentials,
                },
                provider_account: account,
                runtime: measured.runtime().clone(),
                launch_digest: codeswitch_providers::connection::ordinary::ordinary_launch_digest(
                    &spec,
                )
                .unwrap(),
                working_directory: PhysicalScope::observe(&copy.root).unwrap(),
                qualification_receipt: Uuid::new_v4(),
                credential_precedence_receipt: Uuid::new_v4(),
                charge_exposure: exposure,
                policy_revision: 1,
                expires_at_ms: chrono::Utc::now().timestamp_millis() as u64 + 120_000,
                purposes: vec![ConversationPurpose::DirectedTurn],
            })
            .unwrap();
        let retained = service
            .register_retained_conversation_profile(&session, grant)
            .unwrap();
        crate::admission::initialization::inspect_current_fixture(&service, &session);
        let admission = AdmissionService::new(&service.store);
        admission
            .update_setting(
                &session,
                &Uuid::new_v4().to_string(),
                admission.snapshot().unwrap().revision,
                &Actor::User,
                AdmissionSetting::SetProjectPolicy(ProjectAdmissionPolicy {
                    project_id: source.project,
                    revision: 1,
                    allowed_profiles: if approved {
                        [profile_id].into()
                    } else {
                        Default::default()
                    },
                    allow_unattended: false,
                    max_active_attempts: 1,
                    max_total_attempts: 10,
                }),
            )
            .unwrap();
        admission
            .update_setting(
                &session,
                &Uuid::new_v4().to_string(),
                admission.snapshot().unwrap().revision,
                &Actor::User,
                AdmissionSetting::SetAccountLimit(AccountAttemptLimit {
                    connection_id: saved.id.parse().unwrap(),
                    max_active_attempts: 1,
                    max_total_attempts: 10,
                }),
            )
            .unwrap();
        let prepared = match input {
            StartupInput::Codex(input) => service.prepare_ordinary_history_startup(
                &session, &owner, retained, spec, copy.root, *input,
            ),
            StartupInput::Claude(input) => service
                .prepare_claude_ordinary_history_startup(&session, &owner, retained, spec, *input),
        }
        .unwrap();
        service
            .retain_ordinary_history_startup(&mut owner, prepared)
            .unwrap();
        Self {
            _dir: source.dir,
            _provider_lock: source.provider_lock,
            service,
            session,
            owner,
        }
    }
    fn advance(&mut self) -> Result<OrdinaryStartupProgress> {
        self.service
            .advance_ordinary_history_startup(&self.session, &mut self.owner)
    }
    fn ready(&mut self) {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            if self.advance().unwrap() == OrdinaryStartupProgress::ReadyForAdmission {
                break;
            }
            assert!(
                Instant::now() < end,
                "original local metadata fixture did not complete"
            );
            thread::sleep(Duration::from_millis(1));
        }
    }
    fn admit(&mut self) -> Result<OrdinaryStartupProgress> {
        self.service
            .admit_ordinary_history_startup(&self.session, &mut self.owner)
    }
    fn write(&mut self) -> Result<OrdinaryStartupProgress> {
        self.service
            .write_ordinary_history_startup(&self.session, &mut self.owner)
    }
    fn disconnect(&self) {
        let current = self.service.connections().unwrap();
        self.service
            .update_connection(
                &ConnectionCommand {
                    command_id: Uuid::new_v4().to_string(),
                    expected_revision: current.revision,
                    actor: Actor::User,
                    operation: ConnectionOperation::Disconnect {
                        provider: ProviderKind::Codex,
                    },
                },
                None,
            )
            .unwrap();
    }
    fn assert_held(&self) {
        let view = self
            .service
            .ordinary_history_working_view(
                &self.session,
                &self.owner.append.blobs,
                self.owner.identity().project_id,
                self.owner.identity().conversation_id,
            )
            .unwrap();
        let ArchiveRecordRead::Present(active) = view.active.unwrap() else {
            panic!()
        };
        assert_eq!(active.record.identity.as_ref(), Some(self.owner.identity()));
        assert!(self.owner.writer.is_some() && self.owner.run.is_some());
    }
}
fn specification(root: &Path, fault: &str) -> CommandSpec {
    CommandSpec {
        program:Path::new("/usr/bin/python3").canonicalize().unwrap(),cwd:root.to_path_buf(),environment:BTreeMap::new(),
        max_output_bytes:256*1024,args:vec!["-u".into(),"-c".into(),r#"
import json,os,sys
home,fault=sys.argv[1:]
for line in sys.stdin.buffer:
 r=json.loads(line); m=r.get('method')
 if m=='initialized':continue
 if m=='initialize':v={'codexHome':home,'platformFamily':'unix','platformOs':'macos','userAgent':'joined-local-fixture'}
 elif m=='account/read':
  email='changed@example.test' if fault=='account' else 'fixture@example.test'
  v={'requiresOpenaiAuth':True,'account':{'type':'chatgpt','email':email,'planType':'pro'}}
 elif m=='config/read':
  v={'config':{'forced_login_method':'chatgpt','model_provider':'openai','model_providers':{}}}
  if fault=='config':v['config']['chatgpt_base_url']='https://example.invalid'
 elif m=='thread/start':v={'thread':{'id':'native-fixture-thread'},'model':r['params'].get('model'),'reasoningEffort':r['params'].get('config',{}).get('model_reasoning_effort')}
 elif m=='turn/start':
  if fault=='output-children':
   frames=[{'id':4,'result':{'turn':{'id':'original-native-turn'}}},{'method':'item/completed','params':{'threadId':'native-fixture-thread','turnId':'original-native-turn','item':{'id':'original-item','type':'agentMessage','text':'Exact retained answer'}}}]
   os.write(1,b''.join(json.dumps(frame).encode()+b'\n' for frame in frames))
  else:os.write(1,line)
  continue
 else:raise Exception('unexpected input')
 os.write(1,json.dumps({'id':r['id'],'result':v}).encode()+b'\n')
"#.into(),root.to_str().unwrap().into(),fault.into()],
    }
}
#[test]
fn actual_original_process_receives_one_shared_claimed_frame_and_keeps_writer_held() {
    let mut f = Fixture::new(ChargeExposure::SubscriptionOnly, "none");
    assert_eq!(
        f.service
            .inspect_project_run(&f.session, f.owner.run.as_ref().unwrap())
            .unwrap()
            .phase,
        crate::project_activity::RunPhase::Queued
    );
    f.ready();
    assert_eq!(f.owner.journal_revision, 5);
    assert_eq!(
        f.service
            .inspect_project_run(&f.session, f.owner.run.as_ref().unwrap())
            .unwrap()
            .phase,
        crate::project_activity::RunPhase::Running
    );
    assert_eq!(f.admit().unwrap(), OrdinaryStartupProgress::InputHeld);
    assert!(f.owner.fresh.is_none());
    assert_eq!(f.write().unwrap(), OrdinaryStartupProgress::InputSent);
    for _ in 0..3 {
        assert_eq!(f.admit().unwrap(), OrdinaryStartupProgress::InputSent);
        assert_eq!(f.write().unwrap(), OrdinaryStartupProgress::InputSent);
    }
    let end = Instant::now() + Duration::from_secs(3);
    let mut output = vec![];
    while !output.ends_with(b"\n") {
        for chunk in f
            .service
            .ordinary_history_startup_output(&f.session, &mut f.owner)
            .unwrap()
            .chunks
        {
            output.extend(chunk.bytes);
        }
        assert!(
            Instant::now() < end,
            "fixture did not receive original frame"
        );
        thread::sleep(Duration::from_millis(1));
    }
    let lines: Vec<_> = output
        .split(|b| *b == b'\n')
        .filter(|v| !v.is_empty())
        .collect();
    assert_eq!(lines.len(), 1);
    let actual: serde_json::Value = serde_json::from_slice(lines[0]).unwrap();
    assert_eq!(actual["method"], "turn/start");
    assert_eq!(
        AdmissionService::new(&f.service.store)
            .snapshot()
            .unwrap()
            .attempts
            .len(),
        1
    );
    f.assert_held();
}
#[test]
fn same_process_account_or_configuration_drift_retains_stage_and_sends_no_frame() {
    for fault in ["account", "config"] {
        let mut f = Fixture::new(ChargeExposure::SubscriptionOnly, fault);
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            if f.advance().is_err() {
                break;
            }
            assert!(Instant::now() < end);
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(f.owner.journal_revision, 5);
        assert!(f.owner.fresh.is_some());
        assert!(f.owner.startup.as_ref().unwrap().initial_frame.is_none());
        assert!(f.advance().is_err() && f.admit().is_err() && f.write().is_err());
        assert!(AdmissionService::new(&f.service.store)
            .snapshot()
            .unwrap()
            .attempts
            .is_empty());
        f.assert_held();
    }
}
#[test]
fn lost_claimed_transmission_never_reconstructs_it_from_original_admission() {
    let mut f = Fixture::new(ChargeExposure::SubscriptionOnly, "none");
    f.ready();
    f.admit().unwrap();
    {
        let _lost = f
            .owner
            .startup
            .as_mut()
            .unwrap()
            .transmission
            .take()
            .unwrap();
    }
    assert!(f.admit().is_err() && f.write().is_err());
    assert!(f.owner.fresh.is_none());
    assert!(!f
        .owner
        .startup
        .as_ref()
        .unwrap()
        .process
        .as_ref()
        .unwrap()
        .first_input_complete());
    assert_eq!(
        AdmissionService::new(&f.service.store)
            .snapshot()
            .unwrap()
            .attempts
            .len(),
        1
    );
    f.assert_held();
}
#[test]
fn original_stop_before_spawn_or_after_core_revocation_cannot_restart_or_release() {
    for spawned in [false, true] {
        let mut f = Fixture::new(ChargeExposure::SubscriptionOnly, "none");
        if spawned {
            assert_eq!(f.advance().unwrap(), OrdinaryStartupProgress::Metadata);
        }
        f.owner.control.request_stop();
        let revision = f.owner.journal_revision;
        let _new_core = f.service.begin_execution_lifecycle().unwrap();
        f.service
            .stop_ordinary_history_startup(&mut f.owner)
            .unwrap();
        f.service
            .stop_ordinary_history_startup(&mut f.owner)
            .unwrap();
        assert!(f.advance().is_err() && f.admit().is_err() && f.write().is_err());
        assert_eq!(f.owner.journal_revision, revision);
        let startup = f.owner.startup.as_ref().unwrap();
        assert_eq!(startup.process.is_some(), spawned);
        assert!(startup.shutdown_attempted);
        assert_eq!(startup.shutdown.is_some(), spawned);
        assert!(f.owner.fresh.is_some() && f.owner.writer.is_some() && f.owner.run.is_some());
    }
}
#[test]
fn account_disconnect_or_signed_policy_change_blocks_first_actual_byte() {
    for policy in [false, true] {
        let mut f = Fixture::new(ChargeExposure::SubscriptionOnly, "none");
        f.ready();
        f.admit().unwrap();
        if policy {
            f.service
                .install_runtime_policy(
                    Uuid::new_v4(),
                    &crate::runtime_policy::tests::sign(crate::runtime_policy::tests::payload(
                        2, false,
                    )),
                )
                .unwrap();
        } else {
            f.disconnect();
        }
        assert!(f.write().is_err());
        assert!(!f
            .owner
            .startup
            .as_ref()
            .unwrap()
            .process
            .as_ref()
            .unwrap()
            .first_input_complete());
        assert!(f.owner.fresh.is_none());
        f.assert_held();
    }
}
#[test]
fn unknown_charge_requires_original_approval_before_fresh_or_input_is_consumed() {
    let mut f = Fixture::new(ChargeExposure::Unknown, "none");
    f.ready();
    let before = AdmissionService::new(&f.service.store).snapshot().unwrap();
    assert_eq!(
        f.admit().unwrap(),
        OrdinaryStartupProgress::UsageApprovalRequired
    );
    assert!(f.owner.fresh.is_some());
    assert!(f.write().is_err());
    let challenge = f.service.ordinary_history_startup_usage(&f.owner).unwrap();
    assert!(f
        .service
        .approve_ordinary_history_startup_usage(&f.session, &mut f.owner, Uuid::new_v4())
        .is_err());
    f.service
        .approve_ordinary_history_startup_usage(&f.session, &mut f.owner, challenge)
        .unwrap();
    assert_eq!(f.admit().unwrap(), OrdinaryStartupProgress::InputHeld);
    assert_eq!(f.write().unwrap(), OrdinaryStartupProgress::InputSent);
    let after = AdmissionService::new(&f.service.store).snapshot().unwrap();
    assert_eq!(
        serde_json::to_value(before.policies).unwrap(),
        serde_json::to_value(after.policies).unwrap()
    );
    assert_eq!(
        serde_json::to_value(before.account_limits).unwrap(),
        serde_json::to_value(after.account_limits).unwrap()
    );
    f.assert_held();
}
#[test]
fn changed_exact_launch_or_original_service_refuses_before_startup_effects() {
    for substitute in [false, true] {
        let mut f = Fixture::new(ChargeExposure::SubscriptionOnly, "none");
        if substitute {
            let other = Fixture::new(ChargeExposure::SubscriptionOnly, "none");
            assert!(other
                .service
                .advance_ordinary_history_startup(&f.session, &mut f.owner)
                .is_err());
        } else {
            f.owner
                .startup
                .as_mut()
                .unwrap()
                .prepared
                .spec
                .args
                .push("changed".into());
            assert!(f.advance().is_err());
        }
        assert_eq!(f.owner.journal_revision, 4);
        assert!(f.owner.startup.as_ref().unwrap().process.is_none());
        assert!(f.owner.fresh.is_some());
        f.assert_held();
    }
}

#[test]
fn lost_partial_write_reply_preserves_both_original_cursors_and_never_repeats_prefix() {
    let prompt = "x".repeat(48 * 1024);
    let mut f = Fixture::with_prompt(ChargeExposure::SubscriptionOnly, "none", &prompt);
    f.ready();
    f.admit().unwrap();
    assert_eq!(f.write().unwrap(), OrdinaryStartupProgress::InputHeld);
    let prefix = f
        .owner
        .startup
        .as_ref()
        .unwrap()
        .transmission
        .as_ref()
        .unwrap()
        .bytes_written();
    assert!(prefix > 0 && prefix <= 16 * 1024);
    // Lose only the outward reply. Native process and shared admission cursors
    // stay together; a repeated admit observes their same original custody.
    assert_eq!(f.admit().unwrap(), OrdinaryStartupProgress::InputHeld);
    assert_eq!(
        f.owner
            .startup
            .as_ref()
            .unwrap()
            .transmission
            .as_ref()
            .unwrap()
            .bytes_written(),
        prefix
    );
    let end = Instant::now() + Duration::from_secs(3);
    while f.write().unwrap() != OrdinaryStartupProgress::InputSent {
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(1));
    }
    let mut bytes = vec![];
    while !bytes.ends_with(b"\n") {
        for chunk in f
            .service
            .ordinary_history_startup_output(&f.session, &mut f.owner)
            .unwrap()
            .chunks
        {
            bytes.extend(chunk.bytes);
        }
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(bytes.iter().filter(|v| **v == b'\n').count(), 1);
    let actual: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(actual["params"]["input"][0]["text"], prompt);
    f.assert_held();
}
#[test]
fn lost_durable_startup_reply_does_not_repeat_scheduler_or_spawn() {
    let mut f = Fixture::new(ChargeExposure::SubscriptionOnly, "none");
    {
        let gate = f.service.store.dispatch_guard().unwrap();
        let (profile, policy_guard) = f
            .service
            .validate_startup(&gate, &f.session, &f.owner)
            .unwrap();
        let startup = f.owner.startup.as_mut().unwrap();
        startup.progress = OrdinaryStartupProgress::RecoveryRequired;
        f.owner.startup_binding = Some(StartupBindingV1 {
            format: 1,
            startup_id: startup.prepared.request.dispatch_id,
            profile,
        });
        f.service
            .retain_send_stage_with_dispatch(
                &gate,
                &f.session,
                &mut f.owner,
                Stage::ProviderStartupClaimed,
                &[policy_guard],
            )
            .unwrap();
    }
    assert!(f.advance().is_err() && f.admit().is_err());
    assert_eq!(f.owner.journal_revision, 5);
    assert!(f.owner.startup.as_ref().unwrap().process.is_none() && f.owner.fresh.is_some());
    assert_eq!(
        f.service
            .inspect_project_run(&f.session, f.owner.run.as_ref().unwrap())
            .unwrap()
            .phase,
        crate::project_activity::RunPhase::Queued
    );
    assert!(AdmissionService::new(&f.service.store)
        .snapshot()
        .unwrap()
        .attempts
        .is_empty());
    f.assert_held();
}

#[test]
fn oversized_codex_home_is_rejected_by_pure_preparation_before_startup_effects() {
    let mut f = Fixture::new(ChargeExposure::SubscriptionOnly, "none");
    // Dismantle only the not-yet-started test recipe to exercise the public pure
    // preparation boundary again with its same actual retained qualification.
    let prior = f.owner.startup.take().unwrap().prepared;
    let StartupInput::Codex(input) = prior.input.unwrap() else {
        panic!("fixture must retain its original Codex input");
    };
    let oversized = PathBuf::from(format!("/{}", "x".repeat(32 * 1024)));
    assert!(f
        .service
        .prepare_ordinary_history_startup(
            &f.session,
            &f.owner,
            prior.profile,
            prior.spec,
            oversized,
            *input
        )
        .is_err());
    assert!(f.owner.startup.is_none() && f.owner.fresh.is_some());
    assert_eq!(f.owner.journal_revision, 4);
    assert_eq!(
        f.service
            .inspect_project_run(&f.session, f.owner.run.as_ref().unwrap())
            .unwrap()
            .phase,
        crate::project_activity::RunPhase::Queued
    );
    f.assert_held();
}

#[test]
fn fresh_claim_requires_exact_retained_original_request_root_revision() {
    let mut f = Fixture::new(ChargeExposure::SubscriptionOnly, "none");
    f.ready();
    let original = f
        .owner
        .append
        .submitted
        .as_ref()
        .unwrap()
        .expected_root_revision;
    f.owner
        .append
        .submitted
        .as_mut()
        .unwrap()
        .expected_root_revision = original.checked_add(1).unwrap();
    assert!(f.admit().is_err());
    assert!(f.owner.fresh.is_none());
    assert!(f.owner.startup.as_ref().unwrap().transmission.is_none());
    assert!(!f
        .owner
        .startup
        .as_ref()
        .unwrap()
        .process
        .as_ref()
        .unwrap()
        .first_input_complete());
    assert!(AdmissionService::new(&f.service.store)
        .snapshot()
        .unwrap()
        .attempts
        .is_empty());
    f.assert_held();
}

#[path = "ordinary_history_send_claude_tests.rs"]
mod claude;
#[path = "ordinary_history_send_responses_tests.rs"]
mod responses_tests;

#[path = "ordinary_history_send_retained_cleanup_tests.rs"]
mod retained_cleanup_tests;

#[path = "ordinary_history_send_output_tests.rs"]
mod output_tests;

#[path = "ordinary_history_send_profile_consent_tests.rs"]
mod profile_consent;
