//! Synthetic admission facts only: no account, runtime process or inference.
use super::*;
use crate::{
    connections::*,
    project_activity::{ProjectRunInput, RunOutcome},
    Actor, Command, Operation, Provider,
};
use codeswitch_providers::{
    AuthenticationState, BillingSource, ConnectionAuthMode, ConnectionObservation,
};
use std::{cell::Cell, os::unix::fs::PermissionsExt};

struct Fixture {
    _directory: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
    writer: DirectChatWriter,
    run: ProjectRunHandle,
    request: ConversationSubmission,
    connection: ConnectionBinding,
    account: String,
    frame: Vec<u8>,
}
impl Fixture {
    fn new(exposure: ChargeExposure, purpose: ConversationPurpose) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let runtime = directory.path().join("fixture-runtime");
        std::fs::write(&runtime, b"#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
        let service = CoordinatorService::new(
            Store::open(directory.path().join("test.db"), &[17; 32]).unwrap(),
        );
        let session = service.begin_execution_lifecycle().unwrap();
        let state = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "admission fixture".into(),
                    root_path: root.to_string_lossy().into(),
                },
            })
            .unwrap();
        let project = Uuid::parse_str(&state.project.unwrap().id).unwrap();
        let observation = ConnectionObservation {
            provider: ProviderKind::Codex,
            installed: true,
            version: Some("0.153.4".into()),
            authentication: AuthenticationState::Authenticated,
            auth_mode: ConnectionAuthMode::Subscription,
            account_fingerprint: Some("a".repeat(64)),
            account_label: None,
            observed_at: chrono::Utc::now().to_rfc3339(),
            billing_source: BillingSource::Unknown,
            credential_precedence_verified: false,
            execution_eligible: false,
            detail: "synthetic admission fixture".into(),
        };
        let registry = service
            .update_connection(
                &ConnectionCommand {
                    command_id: Uuid::new_v4().to_string(),
                    expected_revision: 0,
                    actor: Actor::User,
                    operation: ConnectionOperation::Connect {
                        provider: ProviderKind::Codex,
                        expected_fingerprint: observation.account_fingerprint.clone().unwrap(),
                        expected_runtime_version: observation.version.clone().unwrap(),
                    },
                },
                Some(&observation),
            )
            .unwrap();
        let c = &registry.connections[0];
        let connection = ConnectionBinding {
            id: c.id.parse().unwrap(),
            generation: c.generation,
            provider: c.provider,
            account_fingerprint: c.account_fingerprint.clone(),
            runtime_version: c.version.clone(),
            configuration_digest: "c".repeat(64),
        };
        let conversation = Uuid::new_v4();
        let writer = service
            .reserve_direct_chat_writer(&session, project, state.revision, Uuid::new_v4())
            .unwrap();
        let run = service
            .register_project_run(
                &session,
                &writer,
                ProjectRunInput {
                    conversation_id: conversation.to_string(),
                    task_id: None,
                    parent_run_id: None,
                    provider: Provider::Codex,
                    objective: "Synthetic admission test".into(),
                    depends_on: vec![],
                    parallel_enabled: false,
                },
            )
            .unwrap();
        assert!(service.try_start_project_run(&session, &run).unwrap());
        let profile_id = Uuid::new_v4();
        let account = "b".repeat(64);
        let runtime = runtime.canonicalize().unwrap();
        let launch =
            codeswitch_providers::qualification::measure_launch_files(&runtime, &runtime).unwrap();
        let grant =
            QualifiedConversationProfile::from_native_evidence(ConversationProfileEvidence {
                id: profile_id,
                connection: connection.clone(),
                provider_account: account.clone(),
                runtime: launch.runtime().clone(),
                launch_digest: "d".repeat(64),
                working_directory: PhysicalScope::observe(&writer.root_path).unwrap(),
                qualification_receipt: Uuid::new_v4(),
                credential_precedence_receipt: Uuid::new_v4(),
                charge_exposure: exposure,
                policy_revision: 1,
                expires_at_ms: now_ms() + 120_000,
                purposes: vec![purpose],
            })
            .unwrap();
        service
            .register_conversation_profile(&session, grant)
            .unwrap();
        let admission = AdmissionService::new(&service.store);
        admission
            .update_setting(
                &session,
                &Uuid::new_v4().to_string(),
                0,
                &Actor::User,
                AdmissionSetting::SetProjectPolicy(ProjectAdmissionPolicy {
                    project_id: project,
                    revision: 1,
                    allowed_profiles: std::collections::BTreeSet::from([profile_id]),
                    allow_unattended: true,
                    max_active_attempts: 2,
                    max_total_attempts: 10,
                }),
            )
            .unwrap();
        admission
            .update_setting(
                &session,
                &Uuid::new_v4().to_string(),
                1,
                &Actor::User,
                AdmissionSetting::SetAccountLimit(AccountAttemptLimit {
                    connection_id: connection.id,
                    max_active_attempts: 2,
                    max_total_attempts: 10,
                }),
            )
            .unwrap();
        let request = ConversationSubmission {
            command_id: Uuid::new_v4().to_string(),
            dispatch_id: Uuid::new_v4(),
            profile_id,
            purpose,
            conversation_id: conversation,
            lifecycle_generation: 0,
            context_digest: "e".repeat(64),
            settings_digest: "f".repeat(64),
            acknowledgment_id: None,
        };
        Self {
            _directory: directory,
            service,
            session,
            writer,
            run,
            request,
            connection,
            account,
            frame: b"{\"nativeTurn\":\"exact prompt\"}\n".to_vec(),
        }
    }
    fn owners(&self) -> ConversationOwners<'_> {
        ConversationOwners {
            writer: &self.writer,
            run: &self.run,
        }
    }
    fn admit(&self) -> Result<AdmissionReceipt> {
        self.service.admit_conversation(
            &self.session,
            &self.owners(),
            &self.request,
            &self.account,
            &self.frame,
        )
    }
    fn disconnect(&self) {
        let registry = self.service.connections().unwrap();
        self.service
            .update_connection(
                &ConnectionCommand {
                    command_id: Uuid::new_v4().to_string(),
                    expected_revision: registry.revision,
                    actor: Actor::User,
                    operation: ConnectionOperation::Disconnect {
                        provider: ProviderKind::Codex,
                    },
                },
                None,
            )
            .unwrap();
    }
    fn write<T>(&self, permit: Option<DispatchPermit>, f: impl FnOnce() -> Result<T>) -> Result<T> {
        self.service.write_conversation(
            &self.session,
            &self.owners(),
            &self.request,
            &self.account,
            permit,
            &self.frame,
            f,
        )
    }
}
#[test]
fn exact_duplicate_has_no_second_permit_even_after_disconnect() {
    let f = Fixture::new(
        ChargeExposure::SubscriptionOnly,
        ConversationPurpose::DirectedTurn,
    );
    let first = f.admit().unwrap();
    assert!(first.permit.is_some());
    f.disconnect();
    let retry = f.admit().unwrap();
    assert!(retry.duplicate);
    assert!(retry.permit.is_none());
    assert_eq!(first.record.dispatch_id, retry.record.dispatch_id);
}
#[test]
fn claim_precedes_callback_and_partial_write_cannot_readmit() {
    let f = Fixture::new(
        ChargeExposure::SubscriptionOnly,
        ConversationPurpose::DirectedTurn,
    );
    let permit = f.admit().unwrap().permit;
    f.write(permit, || {
        let snapshot = AdmissionService::new(&f.service.store).snapshot()?;
        assert_eq!(
            snapshot.attempts[&f.request.dispatch_id].state,
            AdmissionState::Claimed
        );
        Ok(1usize)
    })
    .unwrap();
    assert!(f.admit().unwrap().permit.is_none());
    f.write(None, || Ok(2usize)).unwrap();
}
#[test]
fn disconnect_between_admission_and_write_executes_zero_io() {
    let f = Fixture::new(
        ChargeExposure::SubscriptionOnly,
        ConversationPurpose::DirectedTurn,
    );
    let permit = f.admit().unwrap().permit;
    f.disconnect();
    let writes = Cell::new(0);
    assert!(f
        .write(permit, || {
            writes.set(writes.get() + 1);
            Ok(())
        })
        .is_err());
    assert_eq!(writes.get(), 0);
}
#[test]
fn disconnect_blocks_later_claimed_writes_and_keeps_unknown_reservation() {
    let f = Fixture::new(
        ChargeExposure::SubscriptionOnly,
        ConversationPurpose::DirectedTurn,
    );
    f.write(f.admit().unwrap().permit, || Ok(1)).unwrap();
    f.disconnect();
    assert!(f.write::<()>(None, || panic!("revoked write")).is_err());
    assert_eq!(
        AdmissionService::new(&f.service.store)
            .snapshot()
            .unwrap()
            .attempts[&f.request.dispatch_id]
            .state,
        AdmissionState::Claimed
    );
}
#[test]
fn unknown_spend_requires_exact_ack_and_never_admits_helpers() {
    for purpose in [
        ConversationPurpose::DirectedTurn,
        ConversationPurpose::Helper,
        ConversationPurpose::Evaluation,
        ConversationPurpose::Verification,
        ConversationPurpose::Reflection,
    ] {
        let f = Fixture::new(ChargeExposure::Unknown, purpose);
        assert!(f.admit().is_err());
        assert!(AdmissionService::new(&f.service.store)
            .snapshot()
            .unwrap()
            .attempts
            .is_empty());
    }
}
#[test]
fn directed_unknown_ack_consumes_once_in_same_admission() {
    let mut f = Fixture::new(ChargeExposure::Unknown, ConversationPurpose::DirectedTurn);
    let id = Uuid::new_v4();
    let admission = AdmissionService::new(&f.service.store);
    admission
        .update_setting(
            &f.session,
            &Uuid::new_v4().to_string(),
            2,
            &Actor::User,
            AdmissionSetting::Acknowledge(DirectedTurnAcknowledgment {
                id,
                subject: AdmissionSubject::Conversation {
                    run_id: f.run.run_id,
                    action_id: f.run.run_id,
                    generation: f.writer.generation,
                    purpose: f.request.purpose,
                },
                project_id: f.writer.working_copy.project_id,
                profile_id: f.request.profile_id,
                policy_revision: 1,
                request_hash: hash(&f.frame),
                expires_at_ms: now_ms() + 60_000,
                consumed_by: None,
            }),
        )
        .unwrap();
    f.request.acknowledgment_id = Some(id);
    let first = f.admit().unwrap();
    assert_eq!(first.record.acknowledged_by, Some(id));
    assert_eq!(
        admission.snapshot().unwrap().acknowledgments[&id].consumed_by,
        Some(f.request.dispatch_id)
    );
    assert!(f.admit().unwrap().permit.is_none());
    f.write(first.permit, || Ok(())).unwrap();
}
#[test]
fn altered_frame_account_settings_or_copy_cannot_claim() {
    for change in 0..4 {
        let mut f = Fixture::new(
            ChargeExposure::SubscriptionOnly,
            ConversationPurpose::DirectedTurn,
        );
        let permit = f.admit().unwrap().permit;
        match change {
            0 => f.frame.push(b' '),
            1 => f.account = "other".into(),
            2 => f.request.settings_digest = "0".repeat(64),
            _ => f.request.conversation_id = Uuid::new_v4(),
        };
        assert!(f
            .write::<()>(permit, || panic!("mismatched write"))
            .is_err());
    }
}
#[test]
fn missing_profile_changed_runtime_and_restarted_core_refuse_launch() {
    let f = Fixture::new(
        ChargeExposure::SubscriptionOnly,
        ConversationPurpose::DirectedTurn,
    );
    assert!(f
        .service
        .conversation_profile_for_launch(
            &f.session,
            ProviderKind::Claude,
            &"d".repeat(64),
            &f.writer.root_path
        )
        .is_err());
    assert!(f
        .service
        .conversation_profile_for_launch(
            &f.session,
            ProviderKind::Codex,
            &"1".repeat(64),
            &f.writer.root_path
        )
        .is_err());
    let next = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .conversation_profile(
            &next,
            f.request.profile_id,
            ProviderKind::Codex,
            &"d".repeat(64),
            &f.writer.root_path
        )
        .is_err());
}
#[test]
fn active_or_unknown_owner_cannot_reconcile_attempt() {
    let f = Fixture::new(
        ChargeExposure::SubscriptionOnly,
        ConversationPurpose::DirectedTurn,
    );
    f.write(f.admit().unwrap().permit, || Ok(())).unwrap();
    let admission = AdmissionService::new(&f.service.store);
    assert!(admission
        .reconcile_reservation(
            &f.session,
            &Uuid::new_v4().to_string(),
            admission.snapshot().unwrap().revision,
            f.request.dispatch_id
        )
        .is_err());
    f.service
        .finish_project_run(
            &f.session,
            &f.run,
            RunOutcome::Uncertain,
            "Unknown submission",
        )
        .unwrap();
    f.service
        .finish_direct_chat_writer(&f.session, &f.writer, false)
        .unwrap();
    assert!(admission
        .reconcile_reservation(
            &f.session,
            &Uuid::new_v4().to_string(),
            admission.snapshot().unwrap().revision,
            f.request.dispatch_id
        )
        .is_err());
}

#[test]
fn policy_revision_change_blocks_reserved_and_claimed_writes() {
    for claimed in [false, true] {
        let f = Fixture::new(
            ChargeExposure::SubscriptionOnly,
            ConversationPurpose::DirectedTurn,
        );
        let mut permit = f.admit().unwrap().permit;
        if claimed {
            f.write(permit.take(), || Ok(())).unwrap();
        }
        let admission = AdmissionService::new(&f.service.store);
        let snapshot = admission.snapshot().unwrap();
        let mut policy = snapshot.policies[&f.writer.working_copy.project_id].clone();
        policy.revision += 1;
        admission
            .update_setting(
                &f.session,
                &Uuid::new_v4().to_string(),
                snapshot.revision,
                &Actor::User,
                AdmissionSetting::SetProjectPolicy(policy),
            )
            .unwrap();
        assert!(f
            .write::<()>(permit, || panic!("policy-revoked write"))
            .is_err());
    }
}
#[test]
fn runtime_file_change_refuses_a_previously_enrolled_profile() {
    let f = Fixture::new(
        ChargeExposure::SubscriptionOnly,
        ConversationPurpose::DirectedTurn,
    );
    let profile = f
        .service
        .load_conversation_profile(&f.session, f.request.profile_id)
        .unwrap();
    std::fs::write(&profile.runtime.path, b"#!/bin/sh\nexit 2\n").unwrap();
    assert!(f.admit().is_err());
}

#[test]
fn native_profile_revocation_blocks_write_without_erasing_receipts() {
    let f = Fixture::new(
        ChargeExposure::SubscriptionOnly,
        ConversationPurpose::DirectedTurn,
    );
    let permit = f.admit().unwrap().permit;
    let command = Uuid::new_v4().to_string();
    f.service
        .revoke_conversation_profile(&f.session, &command, f.request.profile_id)
        .unwrap();
    f.service
        .revoke_conversation_profile(&f.session, &command, f.request.profile_id)
        .unwrap();
    assert!(f
        .write::<()>(permit, || panic!("revoked profile write"))
        .is_err());
    assert!(f.admit().unwrap().permit.is_none());
}

#[test]
fn deletion_and_generation_changes_fence_reserved_and_claimed_writes() {
    for state in ["deleting", "deleted", "active"] {
        for claimed in [false, true] {
            let f = Fixture::new(
                ChargeExposure::SubscriptionOnly,
                ConversationPurpose::DirectedTurn,
            );
            let mut permit = f.admit().unwrap().permit;
            if claimed {
                f.write(permit.take(), || Ok(())).unwrap();
            }
            let project = f.writer.working_copy.project_id;
            f.service.store.commit(&crate::project_lifecycle::project_lifecycle_key(project),0,"delete-fence",&serde_json::json!({"schema_version":1,"project_id":project,"generation":1,"state":state}),&[]).unwrap();
            assert!(f
                .write::<()>(permit, || panic!("deleted project write"))
                .is_err());
            assert!(
                f.admit().unwrap().permit.is_none(),
                "historical receipt remains readable"
            );
        }
    }
}

#[test]
fn independently_closed_writer_frees_active_capacity_but_never_reissues_permit() {
    let f = Fixture::new(
        ChargeExposure::SubscriptionOnly,
        ConversationPurpose::DirectedTurn,
    );
    f.write(f.admit().unwrap().permit, || Ok(())).unwrap();
    f.service
        .finish_project_run(
            &f.session,
            &f.run,
            RunOutcome::Completed,
            "Observed terminal result",
        )
        .unwrap();
    f.service
        .finish_direct_chat_writer(&f.session, &f.writer, true)
        .unwrap();
    f.service
        .reconcile_conversation_after_owner(&f.session, f.request.dispatch_id)
        .unwrap();
    f.service
        .reconcile_conversation_after_owner(&f.session, f.request.dispatch_id)
        .unwrap();
    assert!(f.admit().unwrap().permit.is_none());
    let snapshot = AdmissionService::new(&f.service.store).snapshot().unwrap();
    assert_eq!(
        snapshot.attempts[&f.request.dispatch_id].state,
        AdmissionState::Reconciled
    );
    assert_eq!(usage(&snapshot, None, Some(&f.connection)), (0, 1));
}
