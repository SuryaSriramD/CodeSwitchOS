//! Synthetic admission facts only: no account, runtime process or inference.
#[path = "ordinary_egress/admission_tests.rs"]
mod egress_tests;
use super::*;
use crate::admission::KEY;
use crate::{
    connections::*,
    project_activity::{ProjectRunInput, RunOutcome},
    Actor, Command, Operation, Provider,
};
use codeswitch_providers::{
    AuthenticationState, BillingSource, ConnectionAuthMode, ConnectionObservation,
};
use std::{
    cell::{Cell, RefCell},
    os::unix::fs::PermissionsExt,
};

#[test]
fn signed_policy_change_blocks_original_partial_transmission_and_preserves_receipt() {
    use crate::runtime_policy::tests::{payload, sign};
    let f = Fixture::new(
        ChargeExposure::SubscriptionOnly,
        ConversationPurpose::DirectedTurn,
    );
    let admitted = f.admit().unwrap();
    assert_eq!(
        admitted.record.runtime_policy.as_ref().unwrap().generation,
        1
    );
    f.write(admitted.permit, || Ok(())).unwrap();
    f.service
        .install_runtime_policy(Uuid::new_v4(), &sign(payload(2, false)))
        .unwrap();
    assert!(f
        .write::<()>(None, || panic!("disabled continuation"))
        .is_err());
    let original = f.admit().unwrap();
    assert!(original.duplicate && original.permit.is_none());
    assert_eq!(
        original.record.runtime_policy.as_ref().unwrap().generation,
        1
    );
    f.service
        .install_runtime_policy(Uuid::new_v4(), &sign(payload(3, true)))
        .unwrap();
    assert!(f
        .write::<()>(None, || panic!("renewed policy revived old frame"))
        .is_err());
}

struct Fixture {
    _directory: tempfile::TempDir,
    _provider_lock: codeswitch_storage::RetainedApplicationLock,
    service: CoordinatorService,
    session: CoreSession,
    writer: DirectChatWriter,
    run: ProjectRunHandle,
    request: ConversationSubmission,
    connection: ConnectionBinding,
    account: String,
    frame: Vec<u8>,
    transmission: RefCell<Option<ConversationTransmission>>,
}
impl Fixture {
    fn unapproved_template(&mut self) -> Uuid {
        let mut profile = self
            .service
            .load_conversation_profile(&self.session, self.request.profile_id)
            .unwrap();
        profile.id = Uuid::new_v4();
        profile.policy_profile_id = Uuid::new_v4();
        let template = profile.policy_profile_id;
        self.request.profile_id = self
            .service
            .register_conversation_profile(
                &self.session,
                QualifiedConversationProfile::from_native_evidence(profile).unwrap(),
            )
            .unwrap();
        template
    }
    fn new(exposure: ChargeExposure, purpose: ConversationPurpose) -> Self {
        let directory = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let root = directory.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let runtime = directory.path().join("fixture-runtime");
        std::fs::write(&runtime, b"#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
        let (service, session, provider_lock) =
            crate::connections::current::tests::fixture_service(directory.path(), &[17; 32]);
        service
            .install_runtime_policy(
                Uuid::new_v4(),
                &crate::runtime_policy::tests::sign(crate::runtime_policy::tests::payload(1, true)),
            )
            .unwrap();
        crate::admission::initialization::initialize_fixture(&service, &session);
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
                    expected_revision: service.connections().unwrap().revision,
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
                policy_profile_id: profile_id,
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
                admission.snapshot().unwrap().revision,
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
                admission.snapshot().unwrap().revision,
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
            _provider_lock: provider_lock,
            service,
            session,
            writer,
            run,
            request,
            connection,
            account,
            frame: b"{\"nativeTurn\":\"exact prompt\"}\n".to_vec(),
            transmission: RefCell::new(None),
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
        if let Some(permit) = permit {
            let transmission = self.service.claim_conversation(
                &self.session,
                &self.owners(),
                &self.request,
                &self.account,
                permit,
                &self.frame,
            )?;
            self.transmission.replace(Some(transmission));
        }
        let mut transmission = self.transmission.borrow_mut();
        let transmission = transmission
            .as_mut()
            .ok_or_else(|| denied("No original live fixture transmission"))?;
        let mut observed = None;
        self.service
            .write_conversation(
                &self.session,
                &self.owners(),
                &self.request,
                &self.account,
                transmission,
                |_| {
                    observed = Some(f());
                    if observed.as_ref().unwrap().is_ok() {
                        Ok(1)
                    } else {
                        Err(std::io::Error::other("fixture write error"))
                    }
                },
            )?
            .map_err(persistence)?;
        observed.ok_or_else(|| denied("Fixture callback was not reached"))?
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
fn live_transmission_advances_before_return_and_never_replays_the_initial_frame() {
    let f = Fixture::new(
        ChargeExposure::SubscriptionOnly,
        ConversationPurpose::DirectedTurn,
    );
    let permit = f.admit().unwrap().permit.unwrap();
    let mut transmission = f
        .service
        .claim_conversation(
            &f.session,
            &f.owners(),
            &f.request,
            &f.account,
            permit,
            &f.frame,
        )
        .unwrap();
    let mut written = Vec::new();
    // Discarding the first write's caller result simulates a lost observation.
    // The retained native cursor still advances before the callback returns.
    f.service
        .write_conversation(
            &f.session,
            &f.owners(),
            &f.request,
            &f.account,
            &mut transmission,
            |bytes| {
                written.extend_from_slice(&bytes[..3]);
                Ok(3)
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(transmission.bytes_written(), 3);
    f.service
        .write_conversation(
            &f.session,
            &f.owners(),
            &f.request,
            &f.account,
            &mut transmission,
            |bytes| {
                assert_eq!(bytes, &f.frame[3..]);
                written.extend_from_slice(bytes);
                Ok(bytes.len())
            },
        )
        .unwrap()
        .unwrap();
    assert!(transmission.complete());
    assert_eq!(written, f.frame);
    assert!(f
        .service
        .write_conversation(
            &f.session,
            &f.owners(),
            &f.request,
            &f.account,
            &mut transmission,
            |_| panic!("completed frame replayed")
        )
        .is_err());
    assert!(f.admit().unwrap().permit.is_none());
}

#[test]
fn lost_claim_handle_cannot_be_reconstructed_from_a_claimed_receipt() {
    let f = Fixture::new(
        ChargeExposure::SubscriptionOnly,
        ConversationPurpose::DirectedTurn,
    );
    let permit = f.admit().unwrap().permit.unwrap();
    let transmission = f
        .service
        .claim_conversation(
            &f.session,
            &f.owners(),
            &f.request,
            &f.account,
            permit,
            &f.frame,
        )
        .unwrap();
    assert_eq!(transmission.bytes_written(), 0);
    drop(transmission);
    let retry = f.admit().unwrap();
    assert!(retry.duplicate);
    assert!(retry.permit.is_none());
    assert_eq!(
        AdmissionService::new(&f.service.store)
            .snapshot()
            .unwrap()
            .attempts[&f.request.dispatch_id]
            .state,
        AdmissionState::Claimed
    );
    assert!(f
        .write::<()>(None, || panic!(
            "a receipt recreated transmission authority"
        ))
        .is_err());
}

#[test]
fn ambiguous_or_unwinding_write_invalidates_its_live_transmission() {
    for panic_write in [false, true] {
        let f = Fixture::new(
            ChargeExposure::SubscriptionOnly,
            ConversationPurpose::DirectedTurn,
        );
        let permit = f.admit().unwrap().permit.unwrap();
        let mut transmission = f
            .service
            .claim_conversation(
                &f.session,
                &f.owners(),
                &f.request,
                &f.account,
                permit,
                &f.frame,
            )
            .unwrap();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            f.service.write_conversation(
                &f.session,
                &f.owners(),
                &f.request,
                &f.account,
                &mut transmission,
                |_| {
                    if panic_write {
                        panic!("synthetic lost native write result");
                    }
                    Err(std::io::Error::other("write outcome unavailable"))
                },
            )
        }));
        if panic_write {
            assert!(result.is_err());
        } else {
            assert!(result.unwrap().unwrap().is_err());
        }
        assert!(!transmission.complete());
        assert!(f
            .service
            .write_conversation(
                &f.session,
                &f.owners(),
                &f.request,
                &f.account,
                &mut transmission,
                |_| panic!("unknown write replayed")
            )
            .is_err());
        assert!(f.admit().unwrap().permit.is_none());
    }
}

#[test]
fn would_block_preserves_the_exact_unwritten_slice_but_invalid_counts_do_not() {
    for invalid_count in [0, 100_000] {
        let f = Fixture::new(
            ChargeExposure::SubscriptionOnly,
            ConversationPurpose::DirectedTurn,
        );
        let permit = f.admit().unwrap().permit.unwrap();
        let mut transmission = f
            .service
            .claim_conversation(
                &f.session,
                &f.owners(),
                &f.request,
                &f.account,
                permit,
                &f.frame,
            )
            .unwrap();
        let blocked = f
            .service
            .write_conversation(
                &f.session,
                &f.owners(),
                &f.request,
                &f.account,
                &mut transmission,
                |bytes| {
                    assert_eq!(bytes, f.frame);
                    Err(std::io::ErrorKind::WouldBlock.into())
                },
            )
            .unwrap();
        assert_eq!(blocked.unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        assert_eq!(transmission.bytes_written(), 0);
        assert!(f
            .service
            .write_conversation(
                &f.session,
                &f.owners(),
                &f.request,
                &f.account,
                &mut transmission,
                |bytes| {
                    assert_eq!(bytes, f.frame);
                    Ok(invalid_count)
                }
            )
            .is_err());
        assert!(f
            .service
            .write_conversation(
                &f.session,
                &f.owners(),
                &f.request,
                &f.account,
                &mut transmission,
                |_| panic!("invalid count replayed")
            )
            .is_err());
    }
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
            admission.snapshot().unwrap().revision,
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
                request_hash: acknowledgment_hash(
                    &admission.snapshot().unwrap(),
                    f.writer.working_copy.project_id,
                    &f.connection,
                    &hash(&f.frame),
                )
                .unwrap(),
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
            f.service.store.commit_with_inventory(
                &crate::project_lifecycle::project_lifecycle_key(project),
                0,
                "delete-fence",
                &serde_json::json!({"schema_version":1,"project_id":project,"generation":1,"state":state}),
                &[],
                &[],
                &[],
                &codeswitch_storage::CommitInventory::project(&project.to_string(), 0)
            ).unwrap();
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
    assert_eq!(usage(&snapshot, None, Some(&f.connection)).unwrap(), (0, 1));
}

fn profile_authorization(f: &Fixture) -> ConversationProfileAuthorization {
    f.service
        .prepare_conversation_profile_authorization(&f.session, &f.owners(), &f.request)
        .unwrap()
        .unwrap()
}

#[test]
fn profile_authorization_adds_only_one_template_and_preserves_finite_policy() {
    let mut f = Fixture::new(ChargeExposure::Unknown, ConversationPurpose::DirectedTurn);
    let template = f.unapproved_template();
    let before = AdmissionService::new(&f.service.store).snapshot().unwrap();
    let project = f.writer.working_copy.project_id;
    let authorization = profile_authorization(&f);
    assert_eq!(authorization.view().project_id, project);
    assert_eq!(authorization.view().policy_profile_id, template);
    assert_eq!(
        authorization.view().account_fingerprint,
        f.connection.account_fingerprint
    );
    assert_eq!(
        AdmissionService::new(&f.service.store)
            .snapshot()
            .unwrap()
            .revision,
        before.revision
    );
    assert!(f.admit().is_err());
    let original = f.request.clone();
    let profile = f
        .service
        .authorize_conversation_profile(&f.session, &f.owners(), &original, &authorization)
        .unwrap();
    let after = AdmissionService::new(&f.service.store).snapshot().unwrap();
    let expected = &before.policies[&project];
    let actual = &after.policies[&project];
    assert_eq!(actual.revision, expected.revision + 1);
    assert_eq!(
        actual.allowed_profiles.len(),
        expected.allowed_profiles.len() + 1
    );
    assert!(actual.allowed_profiles.contains(&template));
    assert!(expected
        .allowed_profiles
        .is_subset(&actual.allowed_profiles));
    assert_eq!(actual.max_active_attempts, expected.max_active_attempts);
    assert_eq!(actual.max_total_attempts, expected.max_total_attempts);
    assert_eq!(actual.allow_unattended, expected.allow_unattended);
    assert_eq!(
        serde_json::to_value(&after.account_limits).unwrap(),
        serde_json::to_value(&before.account_limits).unwrap()
    );
    assert!(after.acknowledgments.is_empty());
    assert!(after.attempts.is_empty());
    assert!(
        f.admit().is_err(),
        "the old launch still carries its previous policy revision"
    );
    f.request.profile_id = profile;
    assert!(
        f.admit().is_err(),
        "authorizing a provider does not approve unknown charge exposure"
    );
    assert!(f
        .service
        .prepare_conversation_profile_authorization(&f.session, &f.owners(), &f.request)
        .unwrap()
        .is_none());
    let usage = f
        .service
        .prepare_conversation_usage(&f.session, &f.owners(), &f.request, &f.account, &f.frame)
        .unwrap()
        .unwrap();
    f.request.acknowledgment_id = Some(
        f.service
            .approve_conversation_usage(
                &f.session,
                &f.owners(),
                &f.request,
                &f.account,
                &f.frame,
                &usage,
            )
            .unwrap(),
    );
    assert!(f.admit().unwrap().permit.is_some());
}

#[test]
fn profile_authorization_retry_returns_original_result_after_disconnect_without_permit() {
    let mut f = Fixture::new(
        ChargeExposure::SubscriptionOnly,
        ConversationPurpose::DirectedTurn,
    );
    f.unapproved_template();
    let authorization = profile_authorization(&f);
    let original = f.request.clone();
    let profile = f
        .service
        .authorize_conversation_profile(&f.session, &f.owners(), &original, &authorization)
        .unwrap();
    assert_shared_admission_original(
        &f,
        &format!("conversation-profile-consent:{}", authorization.view().id),
    );
    let revision = AdmissionService::new(&f.service.store)
        .snapshot()
        .unwrap()
        .revision;
    f.disconnect();
    assert_eq!(
        f.service
            .authorize_conversation_profile(&f.session, &f.owners(), &original, &authorization)
            .unwrap(),
        profile
    );
    assert_eq!(
        AdmissionService::new(&f.service.store)
            .snapshot()
            .unwrap()
            .revision,
        revision
    );
    let mut changed = original.clone();
    changed.context_digest = "0".repeat(64);
    assert!(f
        .service
        .authorize_conversation_profile(&f.session, &f.owners(), &changed, &authorization)
        .is_err());
    f.request.profile_id = profile;
    assert!(f.admit().is_err());
}

#[test]
fn profile_authorization_invalidates_previous_reserved_and_claimed_permits() {
    for claimed in [false, true] {
        let mut f = Fixture::new(
            ChargeExposure::SubscriptionOnly,
            ConversationPurpose::DirectedTurn,
        );
        let original = f.request.clone();
        let mut permit = f.admit().unwrap().permit;
        if claimed {
            f.write(permit.take(), || Ok(())).unwrap();
        }
        f.unapproved_template();
        let authorization = profile_authorization(&f);
        f.service
            .authorize_conversation_profile(&f.session, &f.owners(), &f.request, &authorization)
            .unwrap();
        f.request = original;
        assert!(f
            .write::<()>(permit, || panic!("stale grant wrote input"))
            .is_err());
        assert!(f.admit().unwrap().permit.is_none());
    }
}

#[test]
fn profile_authorization_rejects_changed_account_policy_runtime_and_lifecycle() {
    for drift in [
        "disconnect",
        "limits",
        "policy",
        "runtime",
        "deletion",
        "revoke",
        "expiry",
        "core",
    ] {
        let mut f = Fixture::new(
            ChargeExposure::SubscriptionOnly,
            ConversationPurpose::DirectedTurn,
        );
        let template = f.unapproved_template();
        let authorization = profile_authorization(&f);
        let admission = AdmissionService::new(&f.service.store);
        let before = admission.snapshot().unwrap();
        match drift {
            "disconnect" => f.disconnect(),
            "limits" => {
                let mut limits = before.account_limits[&f.connection.id].clone();
                limits.max_total_attempts += 1;
                admission
                    .update_setting(
                        &f.session,
                        "authorization-account-drift",
                        before.revision,
                        &Actor::User,
                        AdmissionSetting::SetAccountLimit(limits),
                    )
                    .unwrap();
            }
            "policy" => {
                let mut policy = before.policies[&f.writer.working_copy.project_id].clone();
                policy.revision += 1;
                admission
                    .update_setting(
                        &f.session,
                        "authorization-policy-drift",
                        before.revision,
                        &Actor::User,
                        AdmissionSetting::SetProjectPolicy(policy),
                    )
                    .unwrap();
            }
            "runtime" => {
                let profile = f
                    .service
                    .load_conversation_profile(&f.session, f.request.profile_id)
                    .unwrap();
                std::fs::write(&profile.runtime.path, b"changed native executable").unwrap();
            }
            "deletion" => {
                let project = f.writer.working_copy.project_id;
                f.service.store.commit_with_inventory(
                    &crate::project_lifecycle::project_lifecycle_key(project),
                    0,
                    "authorization-delete-fence",
                    &serde_json::json!({"schema_version":1,"project_id":project,"generation":1,"state":"deleting"}),
                    &[],
                    &[],
                    &[],
                    &codeswitch_storage::CommitInventory::project(&project.to_string(), 0)
                ).unwrap();
            }
            "revoke" => f
                .service
                .revoke_conversation_profile(
                    &f.session,
                    "authorization-revoke",
                    f.request.profile_id,
                )
                .unwrap(),
            "expiry" => {
                let key = profile_key(f.request.profile_id);
                let row = f.service.store.load_projection(&key).unwrap().unwrap();
                let mut record: ProfileRecord = serde_json::from_value(row.value).unwrap();
                record.evidence.expires_at_ms = now_ms().saturating_sub(1);
                f.service
                    .store
                    .commit(
                        &key,
                        row.revision,
                        "expire-fixture-profile",
                        &serde_json::to_value(record).unwrap(),
                        &[],
                    )
                    .unwrap();
            }
            "core" => {
                f.service.begin_execution_lifecycle().unwrap();
            }
            _ => unreachable!(),
        }
        assert!(
            f.service
                .authorize_conversation_profile(&f.session, &f.owners(), &f.request, &authorization)
                .is_err(),
            "{drift}"
        );
        let after = admission.snapshot().unwrap();
        assert!(!after.policies[&f.writer.working_copy.project_id]
            .allowed_profiles
            .contains(&template));
        assert!(after.attempts.is_empty());
    }
}

#[test]
fn profile_authorization_refuses_unattended_or_metered_profiles() {
    for (exposure, purpose) in [
        (ChargeExposure::Metered, ConversationPurpose::DirectedTurn),
        (
            ChargeExposure::SubscriptionOnly,
            ConversationPurpose::Helper,
        ),
        (
            ChargeExposure::SubscriptionOnly,
            ConversationPurpose::Evaluation,
        ),
        (
            ChargeExposure::SubscriptionOnly,
            ConversationPurpose::Verification,
        ),
        (
            ChargeExposure::SubscriptionOnly,
            ConversationPurpose::Reflection,
        ),
    ] {
        let mut f = Fixture::new(exposure, purpose);
        f.unapproved_template();
        assert!(f
            .service
            .prepare_conversation_profile_authorization(&f.session, &f.owners(), &f.request)
            .is_err());
    }
}

#[test]
fn finite_account_setup_precedes_new_template_authorization_without_widening_policy() {
    let mut f = without_limits(false, true);
    let template = f.unapproved_template();
    assert!(f
        .service
        .prepare_conversation_profile_authorization(&f.session, &f.owners(), &f.request)
        .is_err());
    let before = AdmissionService::new(&f.service.store).snapshot().unwrap();
    let enrollment = setup(&f);
    assert!(enrollment.view().existing_project.is_some());
    assert!(enrollment.view().existing_account.is_none());
    f.service
        .enroll_conversation_policy(
            &f.session,
            &f.owners(),
            &f.request,
            &enrollment,
            &finite_selection(false, true),
        )
        .unwrap();
    let after = AdmissionService::new(&f.service.store).snapshot().unwrap();
    let project = f.writer.working_copy.project_id;
    assert_eq!(
        serde_json::to_value(&after.policies[&project]).unwrap(),
        serde_json::to_value(&before.policies[&project]).unwrap()
    );
    assert!(!after.policies[&project]
        .allowed_profiles
        .contains(&template));
    assert!(f.admit().is_err());
    assert!(f
        .service
        .prepare_conversation_profile_authorization(&f.session, &f.owners(), &f.request)
        .unwrap()
        .is_some());
}

fn usage_challenge(f: &Fixture) -> ConversationUsageApproval {
    f.service
        .prepare_conversation_usage(&f.session, &f.owners(), &f.request, &f.account, &f.frame)
        .unwrap()
        .unwrap()
}
fn approve_usage(f: &Fixture, approval: &ConversationUsageApproval) -> Result<Uuid> {
    f.service.approve_conversation_usage(
        &f.session,
        &f.owners(),
        &f.request,
        &f.account,
        &f.frame,
        approval,
    )
}
#[test]
fn usage_challenge_is_not_approval_and_does_not_reserve_or_expand_policy() {
    let f = Fixture::new(ChargeExposure::Unknown, ConversationPurpose::DirectedTurn);
    let before =
        serde_json::to_value(AdmissionService::new(&f.service.store).snapshot().unwrap()).unwrap();
    let _challenge = usage_challenge(&f);
    assert!(f.admit().is_err());
    let after =
        serde_json::to_value(AdmissionService::new(&f.service.store).snapshot().unwrap()).unwrap();
    assert_eq!(
        before, after,
        "preparing/declining creates no charge authority or attempt"
    );
}
#[test]
fn native_explicit_usage_approval_is_consumed_once_by_exact_turn() {
    let mut f = Fixture::new(ChargeExposure::Unknown, ConversationPurpose::DirectedTurn);
    let challenge = usage_challenge(&f);
    let id = approve_usage(&f, &challenge).unwrap();
    assert_shared_admission_original(&f, &format!("conversation-usage-approval:{id}"));
    assert_eq!(approve_usage(&f, &challenge).unwrap(), id);
    f.request.acknowledgment_id = Some(id);
    let receipt = f.admit().unwrap();
    assert_eq!(receipt.record.acknowledged_by, Some(id));
    f.write(receipt.permit, || Ok(1usize)).unwrap();
    assert!(f.admit().unwrap().permit.is_none());
    let snapshot = AdmissionService::new(&f.service.store).snapshot().unwrap();
    assert_eq!(
        snapshot.acknowledgments[&id].consumed_by,
        Some(f.request.dispatch_id)
    );
}
#[test]
fn usage_approval_binds_full_frame_account_settings_and_context_even_on_retry() {
    for changed in 0..5 {
        for already_approved in [false, true] {
            let mut f = Fixture::new(ChargeExposure::Unknown, ConversationPurpose::DirectedTurn);
            let challenge = usage_challenge(&f);
            if already_approved {
                approve_usage(&f, &challenge).unwrap();
            }
            match changed {
                0 => f.frame.push(b' '),
                1 => f.account = "0".repeat(64),
                2 => f.request.settings_digest = "0".repeat(64),
                3 => f.request.context_digest = "0".repeat(64),
                _ => f.request.conversation_id = Uuid::new_v4(),
            }
            assert!(approve_usage(&f, &challenge).is_err());
            assert!(f.admit().is_err());
        }
    }
}
#[test]
fn disconnected_or_revoked_profile_cannot_approve_usage() {
    for disconnect in [false, true] {
        let f = Fixture::new(ChargeExposure::Unknown, ConversationPurpose::DirectedTurn);
        let challenge = usage_challenge(&f);
        if disconnect {
            f.disconnect();
        } else {
            f.service
                .revoke_conversation_profile(
                    &f.session,
                    "revoke-before-approval",
                    f.request.profile_id,
                )
                .unwrap();
        }
        assert!(approve_usage(&f, &challenge).is_err());
        assert!(AdmissionService::new(&f.service.store)
            .snapshot()
            .unwrap()
            .acknowledgments
            .is_empty());
    }
}
#[test]
fn exact_usage_receipt_survives_disconnect_without_authorizing_new_dispatch() {
    let mut f = Fixture::new(ChargeExposure::Unknown, ConversationPurpose::DirectedTurn);
    let challenge = usage_challenge(&f);
    let id = approve_usage(&f, &challenge).unwrap();
    f.disconnect();
    assert_eq!(approve_usage(&f, &challenge).unwrap(), id);
    f.request.acknowledgment_id = Some(id);
    assert!(f.admit().is_err());
}
#[test]
fn changed_policy_or_project_lifecycle_invalidates_pending_usage_approval() {
    for lifecycle in [false, true] {
        let f = Fixture::new(ChargeExposure::Unknown, ConversationPurpose::DirectedTurn);
        let challenge = usage_challenge(&f);
        let project = f.writer.working_copy.project_id;
        if lifecycle {
            f.service.store.commit_with_inventory(
                &crate::project_lifecycle::project_lifecycle_key(project),
                0,
                "approval-deletion",
                &serde_json::json!({"schema_version":1,"project_id":project,"generation":1,"state":"deleting"}),
                &[],
                &[],
                &[],
                &codeswitch_storage::CommitInventory::project(&project.to_string(), 0)
            ).unwrap();
        } else {
            let admission = AdmissionService::new(&f.service.store);
            let snapshot = admission.snapshot().unwrap();
            let mut policy = snapshot.policies[&project].clone();
            policy.revision += 1;
            admission
                .update_setting(
                    &f.session,
                    "policy-before-approval",
                    snapshot.revision,
                    &Actor::User,
                    AdmissionSetting::SetProjectPolicy(policy),
                )
                .unwrap();
        }
        assert!(approve_usage(&f, &challenge).is_err());
    }
}
#[test]
fn unknown_unattended_and_metered_paths_cannot_request_usage_approval() {
    for purpose in [
        ConversationPurpose::Helper,
        ConversationPurpose::Evaluation,
        ConversationPurpose::Verification,
        ConversationPurpose::Reflection,
    ] {
        let f = Fixture::new(ChargeExposure::Unknown, purpose);
        assert!(f
            .service
            .prepare_conversation_usage(&f.session, &f.owners(), &f.request, &f.account, &f.frame)
            .is_err());
    }
    let f = Fixture::new(ChargeExposure::Metered, ConversationPurpose::DirectedTurn);
    assert!(f
        .service
        .prepare_conversation_usage(&f.session, &f.owners(), &f.request, &f.account, &f.frame)
        .is_err());
    let f = Fixture::new(
        ChargeExposure::SubscriptionOnly,
        ConversationPurpose::DirectedTurn,
    );
    assert!(f
        .service
        .prepare_conversation_usage(&f.session, &f.owners(), &f.request, &f.account, &f.frame)
        .unwrap()
        .is_none());
}

fn without_limits(project_missing: bool, account_missing: bool) -> Fixture {
    let f = Fixture::new(ChargeExposure::Unknown, ConversationPurpose::DirectedTurn);
    let mut snapshot = AdmissionService::new(&f.service.store).snapshot().unwrap();
    let revision = snapshot.revision;
    if project_missing {
        snapshot.policies.remove(&f.writer.working_copy.project_id);
    }
    if account_missing {
        snapshot.account_limits.remove(&f.connection.id);
    }
    snapshot.revision += 1;
    f.service
        .store
        .commit_with_inventory(
            crate::admission::KEY,
            revision,
            "fixture-missing-limits",
            &serde_json::to_value(snapshot).unwrap(),
            &[],
            &[],
            &[],
            &crate::admission::admission_inventory(vec![]),
        )
        .unwrap();
    f
}
fn setup(f: &Fixture) -> ConversationEnrollment {
    f.service
        .prepare_conversation_enrollment(&f.session, &f.owners(), &f.request)
        .unwrap()
        .unwrap()
}
fn finite_selection(
    project_missing: bool,
    account_missing: bool,
) -> ConversationEnrollmentSelection {
    let limits = ConversationAttemptLimits {
        max_active_attempts: 1,
        max_total_attempts: 5,
    };
    ConversationEnrollmentSelection {
        project: project_missing.then(|| limits.clone()),
        account: account_missing.then_some(limits),
    }
}
#[test]
fn setup_requires_explicit_finite_limits_and_never_approves_current_usage() {
    let f = without_limits(true, true);
    let enrollment = setup(&f);
    assert_eq!(enrollment.view().maximum_active_attempts, 3);
    assert!(enrollment.view().existing_project.is_none());
    assert!(f.admit().is_err());
    let selection = finite_selection(true, true);
    f.service
        .enroll_conversation_policy(&f.session, &f.owners(), &f.request, &enrollment, &selection)
        .unwrap();
    assert_shared_admission_original(
        &f,
        &format!("conversation-enrollment:{}", enrollment.view().id),
    );
    f.service
        .enroll_conversation_policy(&f.session, &f.owners(), &f.request, &enrollment, &selection)
        .unwrap();
    assert!(
        f.admit().is_err(),
        "setup does not acknowledge unknown charge exposure"
    );
    let snapshot = AdmissionService::new(&f.service.store).snapshot().unwrap();
    let policy = &snapshot.policies[&f.writer.working_copy.project_id];
    assert!(!policy.allow_unattended);
    assert_eq!(
        policy.allowed_profiles,
        BTreeSet::from([f.request.profile_id])
    );
    assert_eq!(policy.max_total_attempts, 5);
    assert!(snapshot.acknowledgments.is_empty());
}
#[test]
fn setup_preserves_existing_rows_and_rejects_zero_missing_or_widening_values() {
    for (project_missing, account_missing) in [(true, false), (false, true)] {
        let f = without_limits(project_missing, account_missing);
        let enrollment = setup(&f);
        let before = AdmissionService::new(&f.service.store).snapshot().unwrap();
        assert!(f
            .service
            .enroll_conversation_policy(
                &f.session,
                &f.owners(),
                &f.request,
                &enrollment,
                &finite_selection(true, true)
            )
            .is_err());
        assert!(f
            .service
            .enroll_conversation_policy(
                &f.session,
                &f.owners(),
                &f.request,
                &enrollment,
                &finite_selection(false, false)
            )
            .is_err());
        let mut invalid = finite_selection(project_missing, account_missing);
        let selected = invalid
            .project
            .as_mut()
            .or(invalid.account.as_mut())
            .unwrap();
        selected.max_total_attempts = 0;
        assert!(f
            .service
            .enroll_conversation_policy(&f.session, &f.owners(), &f.request, &enrollment, &invalid)
            .is_err());
        let selected = invalid
            .project
            .as_mut()
            .or(invalid.account.as_mut())
            .unwrap();
        selected.max_total_attempts = 5;
        selected.max_active_attempts = 4;
        assert!(f
            .service
            .enroll_conversation_policy(&f.session, &f.owners(), &f.request, &enrollment, &invalid)
            .is_err());
        f.service
            .enroll_conversation_policy(
                &f.session,
                &f.owners(),
                &f.request,
                &enrollment,
                &finite_selection(project_missing, account_missing),
            )
            .unwrap();
        let after = AdmissionService::new(&f.service.store).snapshot().unwrap();
        if !project_missing {
            assert_eq!(
                serde_json::to_value(&before.policies).unwrap(),
                serde_json::to_value(&after.policies).unwrap()
            );
        }
        if !account_missing {
            assert_eq!(
                serde_json::to_value(&before.account_limits).unwrap(),
                serde_json::to_value(&after.account_limits).unwrap()
            );
        }
    }
}
#[test]
fn setup_drift_and_different_exact_retry_never_raise_limits() {
    let f = without_limits(true, true);
    let enrollment = setup(&f);
    f.service
        .set_project_concurrency_limit(&f.session, 2)
        .unwrap();
    assert!(f
        .service
        .enroll_conversation_policy(
            &f.session,
            &f.owners(),
            &f.request,
            &enrollment,
            &finite_selection(true, true)
        )
        .is_err());
    assert!(AdmissionService::new(&f.service.store)
        .snapshot()
        .unwrap()
        .policies
        .is_empty());
    let enrollment = setup(&f);
    let mut selection = finite_selection(true, true);
    f.service
        .enroll_conversation_policy(&f.session, &f.owners(), &f.request, &enrollment, &selection)
        .unwrap();
    selection.project.as_mut().unwrap().max_total_attempts += 1;
    assert!(f
        .service
        .enroll_conversation_policy(&f.session, &f.owners(), &f.request, &enrollment, &selection)
        .is_err());
    assert_eq!(
        AdmissionService::new(&f.service.store)
            .snapshot()
            .unwrap()
            .policies[&f.writer.working_copy.project_id]
            .max_total_attempts,
        5
    );
}
#[test]
fn disconnected_unqualified_or_unattended_profiles_cannot_offer_setup() {
    let mut f = without_limits(true, true);
    f.request.profile_id = Uuid::new_v4();
    assert!(f
        .service
        .prepare_conversation_enrollment(&f.session, &f.owners(), &f.request)
        .is_err());
    let f = without_limits(true, true);
    f.disconnect();
    assert!(f
        .service
        .prepare_conversation_enrollment(&f.session, &f.owners(), &f.request)
        .is_err());
    let mut f = without_limits(true, true);
    f.request.purpose = ConversationPurpose::Helper;
    assert!(f
        .service
        .prepare_conversation_enrollment(&f.session, &f.owners(), &f.request)
        .is_err());
}
#[test]
fn approved_template_does_not_require_policy_expansion_for_each_exact_launch() {
    let mut f = Fixture::new(
        ChargeExposure::SubscriptionOnly,
        ConversationPurpose::DirectedTurn,
    );
    let mut profile = f
        .service
        .load_conversation_profile(&f.session, f.request.profile_id)
        .unwrap();
    let stable_id = profile.policy_profile_id;
    profile.id = Uuid::new_v4();
    profile.launch_digest = "9".repeat(64);
    f.request.profile_id = profile.id;
    f.service
        .register_conversation_profile(
            &f.session,
            QualifiedConversationProfile::from_native_evidence(profile).unwrap(),
        )
        .unwrap();
    assert_ne!(stable_id, f.request.profile_id);
    assert!(f
        .service
        .prepare_conversation_enrollment(&f.session, &f.owners(), &f.request)
        .unwrap()
        .is_none());
    let receipt = f.admit().unwrap();
    assert_eq!(receipt.record.profile_id, f.request.profile_id);
    assert_eq!(
        AdmissionService::new(&f.service.store)
            .snapshot()
            .unwrap()
            .policies[&f.writer.working_copy.project_id]
            .allowed_profiles,
        BTreeSet::from([stable_id])
    );
}

#[test]
fn relevant_account_budget_changes_invalidate_usage_approval_and_each_dispatch_boundary() {
    for stage in 0..4 {
        let mut f = Fixture::new(ChargeExposure::Unknown, ConversationPurpose::DirectedTurn);
        let challenge = usage_challenge(&f);
        let mut permit = None;
        if stage > 0 {
            f.request.acknowledgment_id = Some(approve_usage(&f, &challenge).unwrap());
        }
        if stage > 1 {
            permit = f.admit().unwrap().permit;
        }
        if stage > 2 {
            f.write(permit.take(), || Ok(1usize)).unwrap();
        }
        let admission = AdmissionService::new(&f.service.store);
        let snapshot = admission.snapshot().unwrap();
        let mut limits = snapshot.account_limits[&f.connection.id].clone();
        limits.max_total_attempts += 1;
        admission
            .update_setting(
                &f.session,
                "change-relevant-budget",
                snapshot.revision,
                &Actor::User,
                AdmissionSetting::SetAccountLimit(limits),
            )
            .unwrap();
        match stage {
            0 => assert!(approve_usage(&f, &challenge).is_err()),
            1 => assert!(f.admit().is_err()),
            _ => assert!(f
                .write::<()>(permit, || panic!("changed-budget input"))
                .is_err()),
        }
    }
}
#[test]
fn unrelated_budget_updates_do_not_invalidate_a_frozen_usage_configuration() {
    let f = Fixture::new(ChargeExposure::Unknown, ConversationPurpose::DirectedTurn);
    let challenge = usage_challenge(&f);
    let admission = AdmissionService::new(&f.service.store);
    let snapshot = admission.snapshot().unwrap();
    admission
        .update_setting(
            &f.session,
            "unrelated-account-budget",
            snapshot.revision,
            &Actor::User,
            AdmissionSetting::SetAccountLimit(AccountAttemptLimit {
                connection_id: Uuid::new_v4(),
                max_active_attempts: 1,
                max_total_attempts: 1,
            }),
        )
        .unwrap();
    approve_usage(&f, &challenge).unwrap();
}

#[test]
fn coding_process_credentials_must_match_qualified_route_and_current_connection() {
    let mut f = Fixture::new(ChargeExposure::Unknown, ConversationPurpose::DirectedTurn);
    let account = serde_json::json!({"requiresOpenaiAuth": true, "account": {"type": "chatgpt", "email": "fixture@example.test", "planType": "pro"}});
    let config = serde_json::json!({"config": {"forced_login_method": "chatgpt", "model_provider": "openai", "model_providers": {}}});
    let (native_account, route) =
        codeswitch_providers::connection::ordinary::codex_credential_route(&account, &config)
            .unwrap();
    let mut profile = f
        .service
        .load_conversation_profile(&f.session, f.request.profile_id)
        .unwrap();
    profile.id = Uuid::new_v4();
    profile.provider_account = native_account;
    profile.connection.configuration_digest = route;
    f.request.profile_id = f
        .service
        .register_conversation_profile(
            &f.session,
            QualifiedConversationProfile::from_native_evidence(profile).unwrap(),
        )
        .unwrap();
    assert!(f
        .service
        .verify_conversation_codex_credentials(
            &f.session,
            &f.owners(),
            &f.request,
            &account,
            &config
        )
        .is_ok());
    let mut changed = account.clone();
    changed["account"]["email"] = serde_json::json!("different@example.test");
    assert!(f
        .service
        .verify_conversation_codex_credentials(
            &f.session,
            &f.owners(),
            &f.request,
            &changed,
            &config
        )
        .is_err());
    let mut custom = config.clone();
    custom["config"]["model_providers"] =
        serde_json::json!({"openai": {"env_key": "OPENAI_API_KEY"}});
    assert!(f
        .service
        .verify_conversation_codex_credentials(
            &f.session,
            &f.owners(),
            &f.request,
            &account,
            &custom
        )
        .is_err());
    f.disconnect();
    assert!(f
        .service
        .verify_conversation_codex_credentials(
            &f.session,
            &f.owners(),
            &f.request,
            &account,
            &config
        )
        .is_err());
}

#[test]
fn prepared_admission_can_stage_durable_evidence_before_single_permit_claim() {
    use crate::chat_evidence::{
        AppendChatEvidence, ChatEvidenceData, ChatEvidenceIdentity, ChatObservationInput,
        RawChatEvidenceInput,
    };
    use crate::chat_evidence_outbox::ChatEvidenceDeliveryState;
    let f = Fixture::new(
        ChargeExposure::SubscriptionOnly,
        ConversationPurpose::DirectedTurn,
    );
    let receipt = f.admit().unwrap();
    let request = AppendChatEvidence {
        command_id: Uuid::new_v4(),
        expected_revision: 0,
        identity: ChatEvidenceIdentity {
            project_id: receipt.record.project_id,
            conversation_id: f.request.conversation_id,
            turn_id: f.request.dispatch_id,
            originating_request_id: Uuid::new_v4(),
            run_id: Some(f.run.run_id),
            provider: Provider::Codex,
            native_session_id: None,
            account_binding: None,
            runtime_version: Some(f.connection.runtime_version.clone()),
            runtime_fingerprint: None,
            requested_model: None,
            effective_model: None,
            requested_effort: None,
            effective_effort: None,
            admission_id: Some(receipt.record.dispatch_id),
        },
        observations: vec![ChatObservationInput {
            event_id: Uuid::new_v4(),
            source_event_id: None,
            data: ChatEvidenceData::ProviderObservation {
                name: "inferenceAdmitted".into(),
                summary: serde_json::to_string(&receipt.record).unwrap(),
            },
            normalized_pre_redacted: false,
            raw: RawChatEvidenceInput::Unavailable {
                reason: "Native admission is not a provider frame".into(),
            },
        }],
    };
    // Staging takes the Store gate independently. Completing this call proves
    // admission returned without retaining it; no transport callback has run.
    let staged = f.service.stage_chat_evidence(&f.session, &request).unwrap();
    assert_eq!(staged.state, ChatEvidenceDeliveryState::Pending);
    assert!(!staged.execution_available);
    let snapshot = AdmissionService::new(&f.service.store).snapshot().unwrap();
    assert_eq!(snapshot.attempts.len(), 1);
    assert_eq!(
        snapshot.attempts[&f.request.dispatch_id].state,
        AdmissionState::Reserved
    );
    assert!(f.admit().unwrap().permit.is_none());
    let calls = Cell::new(0);
    f.write(receipt.permit, || {
        calls.set(calls.get() + 1);
        Ok(1usize)
    })
    .unwrap();
    assert_eq!(calls.get(), 1);
    assert_eq!(
        AdmissionService::new(&f.service.store)
            .snapshot()
            .unwrap()
            .attempts
            .len(),
        1
    );
}

#[test]
fn actual_conversation_admission_and_claim_own_shared_counters_and_project_events() {
    let f = Fixture::new(
        ChargeExposure::SubscriptionOnly,
        ConversationPurpose::DirectedTurn,
    );
    let receipt = f.admit().unwrap();
    let app = InventoryOwnership {
        application: true,
        projects: vec![],
    };
    assert_eq!(
        f.service
            .store
            .projection_revision_with_ownership(KEY)
            .unwrap()
            .unwrap()
            .1,
        app
    );
    let proof = f
        .service
        .store
        .authenticated_command_projection(KEY, &f.request.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(proof.ownership, app);
    assert_eq!(
        f.service
            .store
            .read_admission_original(KEY, &f.request.command_id)
            .unwrap()
            .unwrap()
            .revision,
        proof.result.revision
    );
    f.write(receipt.permit, || Ok(())).unwrap();
    let claim = f
        .service
        .store
        .authenticated_command_projection(
            KEY,
            &format!("conversation-claim:{}", f.request.dispatch_id),
        )
        .unwrap()
        .unwrap();
    assert_eq!(claim.ownership, app);
    assert!(f.admit().unwrap().permit.is_none());
}

fn assert_shared_admission_original(f: &Fixture, command: &str) {
    let original = f
        .service
        .store
        .authenticated_command_projection(crate::admission::KEY, command)
        .unwrap()
        .unwrap();
    assert_eq!(
        original.ownership,
        InventoryOwnership {
            application: true,
            projects: vec![]
        }
    );
    assert_eq!(
        f.service
            .store
            .read_admission_original(crate::admission::KEY, command)
            .unwrap()
            .unwrap()
            .revision,
        original.result.revision
    );
    assert_eq!(
        AdmissionService::new(&f.service.store)
            .snapshot()
            .unwrap()
            .revision,
        original.result.revision
    );
    let sequence = original.result.first_sequence.unwrap();
    assert_eq!(original.result.last_sequence, Some(sequence));
    let inventory = f
        .service
        .store
        .project_deletion_inventory(&f.writer.working_copy.project_id.to_string())
        .unwrap();
    let event = inventory
        .records
        .iter()
        .find(|record| {
            record.kind == codeswitch_storage::InventoryRecordKind::Event
                && record.id == sequence.to_string()
        })
        .unwrap();
    assert_eq!(
        event.ownership,
        Some(InventoryOwnership::project(
            f.writer.working_copy.project_id.to_string()
        ))
    );
}
