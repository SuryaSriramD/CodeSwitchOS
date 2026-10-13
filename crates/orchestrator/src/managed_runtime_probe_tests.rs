//! Synthetic installation reports and native Python fixtures, never a provider.
use super::*;
use crate::{
    admission::AdmissionService,
    runtime_probe::tests::fixture_launch_policy,
    worker_request::tests::{with_ready, with_ready_result, Fixture},
};
use codeswitch_providers::{
    connection::inspection::*, AuthenticationState, BillingSource, ConnectionObservation,
};
use std::{path::PathBuf, thread, time::Instant};

fn setup(
    f: &Fixture,
    job: Uuid,
    workspace: &ManagedWorkspaceExecution<'_>,
) -> (
    StartManagedRuntimeProbeRequest,
    WorkerLaunchConfiguration,
    PathBuf,
) {
    let (_, launch, marker) = fixture_launch_policy(f, job, workspace, "normal", false);
    let files = measure_launch_files(&launch.command.program, &launch.helper_path).unwrap();
    let connection = f.service.connections().unwrap().connections.remove(0);
    let observed_at = chrono::Utc::now().to_rfc3339();
    let report = CodexRuntimeInspection {
        provider: ProviderKind::Codex,
        observed_at: observed_at.clone(),
        executable: files.runtime().clone(),
        runtime_version: connection.version.clone(),
        inspection_cwd: "/".into(),
        environment: InspectionEnvironment {
            credential_overrides_present: false,
            provider_endpoint_overrides_present: false,
            runtime_home_override_present: false,
        },
        configuration: CodexConfigurationSummary {
            sandbox: ReportedSandbox::ReadOnly,
            approval: ReportedApproval::OnRequest,
            forced_login: ReportedLogin::Chatgpt,
            model_provider: ReportedModelProvider::Openai,
            workspace_network_access: None,
            custom_providers_present: None,
            mcp_configuration_present: None,
            hooks_configuration_present: None,
        },
        connection: ConnectionObservation {
            provider: ProviderKind::Codex,
            installed: true,
            version: Some(connection.version),
            authentication: AuthenticationState::Authenticated,
            auth_mode: ConnectionAuthMode::Subscription,
            account_fingerprint: Some(connection.account_fingerprint),
            account_label: None,
            observed_at,
            billing_source: BillingSource::Unknown,
            credential_precedence_verified: false,
            execution_eligible: false,
            detail: "Synthetic report".into(),
        },
        continuity_isolation: None,
        inspection_digest: "a".repeat(64),
        execution_eligible: false,
        credential_precedence_verified: false,
        limitations: vec![InspectionLimitation::InstallationScopeOnly],
    };
    let inspection = crate::runtime_evidence::InspectCodexRuntimeRequest {
        command_id: Uuid::new_v4(),
    };
    let crate::runtime_evidence::InspectionPreparation::Start(ticket) = f
        .service
        .runtime_evidence()
        .prepare(&f.session, &inspection)
        .unwrap()
    else {
        panic!("fresh inspection")
    };
    f.service
        .runtime_evidence()
        .commit(&f.session, &ticket.finish(Some(report)).unwrap())
        .unwrap();
    (
        StartManagedRuntimeProbeRequest {
            command_id: Uuid::new_v4(),
            probe_id: Uuid::new_v4(),
            job_id: job,
            expected_job_revision: f
                .service
                .assignment_workspaces()
                .get(&f.session, job)
                .unwrap()
                .revision,
        },
        launch,
        marker,
    )
}
fn plan(
    f: &Fixture,
    request: &StartManagedRuntimeProbeRequest,
    launch: &WorkerLaunchConfiguration,
) -> PreparedManagedRuntimeProbe {
    let ManagedRuntimeProbePreparation::Start(plan) = f
        .service
        .prepare_managed_runtime_probe(&f.session, request, &launch.helper_path, "0.1.0")
        .unwrap()
    else {
        panic!("fresh plan")
    };
    *plan
}
fn complete(owner: &mut crate::runtime_probe::RuntimeProbeOwner<'_, '_>) {
    let end = Instant::now() + Duration::from_secs(15);
    while !owner.terminal_observed() || owner.has_pending_persistence() {
        let _ = owner.poll();
        assert!(Instant::now() < end, "bounded native probe");
        thread::sleep(Duration::from_millis(5));
    }
}
#[test]
fn explicit_native_probe_needs_no_inference_policy_and_keeps_the_workspace_fenced() {
    let f = Fixture::new();
    with_ready(&f, |job, workspace| {
        let (request, launch, marker) = setup(&f, job, workspace);
        let before =
            serde_json::to_value(AdmissionService::new(&f.service.store).snapshot().unwrap())
                .unwrap();
        let prepared = plan(&f, &request, &launch);
        assert_authorization_owned(&f.service, request.probe_id);
        let mut owner = prepared
            .prepare(
                &f.service,
                &f.session,
                workspace,
                VolumeOperationOptions::default(),
            )
            .unwrap()
            .owner
            .unwrap();
        assert!(owner.record().binding.explicit_authorization.is_some());
        owner.start().unwrap();
        complete(&mut owner);
        assert_eq!(
            owner.record().phase,
            crate::runtime_probe::RuntimeProbePhase::Observed
        );
        let saved = f
            .service
            .managed_runtime_probe_history(&f.session, job)
            .unwrap()
            .unwrap();
        assert_eq!(saved.binding.job_id, job);
        assert!(saved.history_only && !saved.execution_available);
        assert_eq!(saved.record.as_ref().unwrap().written_frames, 5);
        let json = serde_json::to_string(&saved).unwrap();
        assert!(!json.contains("PRIVATE-PROBE"));
        assert!(!json.contains("workingDirectory"));
        assert!(!json.contains("environment"));
        assert!(!json.contains("/usr/bin/python"));
        assert_eq!(std::fs::read_to_string(marker).unwrap().lines().count(), 5);
        assert_eq!(
            before,
            serde_json::to_value(AdmissionService::new(&f.service.store).snapshot().unwrap())
                .unwrap()
        );
        assert!(crate::workspace_lifecycle::writer_guard(
            &f.service.store,
            &owner.record().binding.physical_scope
        )
        .is_err());
        assert!(matches!(
            f.service
                .prepare_managed_runtime_probe(&f.session, &request, &launch.helper_path, "0.1.0")
                .unwrap(),
            ManagedRuntimeProbePreparation::Existing(_)
        ));
        let other = StartManagedRuntimeProbeRequest {
            probe_id: Uuid::new_v4(),
            command_id: Uuid::new_v4(),
            ..request
        };
        assert!(f
            .service
            .prepare_managed_runtime_probe(&f.session, &other, &launch.helper_path, "0.1.0")
            .is_err());
    });
}
#[test]
fn original_stop_receipt_prevents_launch_and_cannot_alias_the_start_command() {
    let f = Fixture::new();
    with_ready(&f, |job, workspace| {
        let (request, launch, marker) = setup(&f, job, workspace);
        let prepared = plan(&f, &request, &launch);
        let mut stop = StopManagedRuntimeProbeRequest {
            command_id: request.command_id,
            probe_id: request.probe_id,
            job_id: job,
        };
        assert!(f
            .service
            .stop_managed_runtime_probe(&f.session, &stop)
            .is_err());
        stop.command_id = Uuid::new_v4();
        let saved = f
            .service
            .stop_managed_runtime_probe(&f.session, &stop)
            .unwrap();
        assert_eq!(saved.stop_command_id, Some(stop.command_id));
        assert_authorization_owned(&f.service, request.probe_id);
        assert_eq!(
            f.service
                .stop_managed_runtime_probe(&f.session, &stop)
                .unwrap()
                .authorization_revision,
            2
        );
        assert!(prepared
            .prepare(
                &f.service,
                &f.session,
                workspace,
                VolumeOperationOptions::default()
            )
            .is_err());
        assert!(!marker.exists());
        assert!(f
            .service
            .runtime_probe_history(request.probe_id)
            .unwrap()
            .is_none());
    });
}
#[test]
fn lost_authorization_reply_returns_history_without_any_reconstructible_plan() {
    let f = Fixture::new();
    with_ready(&f, |job, workspace| {
        let (request, launch, marker) = setup(&f, job, workspace);
        LOSE_PREPARATION_REPLY.with(|flag| flag.set(true));
        for _ in 0..2 {
            assert!(matches!(
                f.service
                    .prepare_managed_runtime_probe(
                        &f.session,
                        &request,
                        &launch.helper_path,
                        "0.1.0"
                    )
                    .unwrap(),
                ManagedRuntimeProbePreparation::Existing(_)
            ));
        }
        assert!(f
            .service
            .runtime_probe_history(request.probe_id)
            .unwrap()
            .is_none());
        assert!(!marker.exists());
    });
}
#[test]
fn restart_keeps_original_history_and_rejects_a_retained_old_plan() {
    let f = Fixture::new();
    let mut job_id = None;
    let result = with_ready_result(&f, |job, workspace| {
        job_id = Some(job);
        let (request, launch, marker) = setup(&f, job, workspace);
        let prepared = plan(&f, &request, &launch);
        let next = f.service.begin_execution_lifecycle()?;
        assert!(prepared
            .prepare(
                &f.service,
                &next,
                workspace,
                VolumeOperationOptions::default()
            )
            .is_err());
        let saved = f
            .service
            .managed_runtime_probe_history(&next, job)?
            .unwrap();
        assert_eq!(saved.originating_core, f.session.instance());
        assert!(!marker.exists());
        assert!(matches!(
            f.service.prepare_managed_runtime_probe(
                &next,
                &request,
                &launch.helper_path,
                "0.1.0"
            )?,
            ManagedRuntimeProbePreparation::Existing(_)
        ));
        Ok(())
    });
    assert!(result.is_err());
    assert!(job_id.is_some());
}
#[test]
fn account_revocation_and_shared_preflight_cancellation_block_native_start() {
    for cancelled in [false, true] {
        let f = Fixture::new();
        with_ready(&f, |job, workspace| {
            let (request, launch, marker) = setup(&f, job, workspace);
            let prepared = plan(&f, &request, &launch);
            let options = VolumeOperationOptions::default();
            if cancelled {
                options.cancellation.cancel();
            } else {
                let registry = f.service.connections().unwrap();
                f.service
                    .update_connection(
                        &crate::connections::ConnectionCommand {
                            command_id: Uuid::new_v4().to_string(),
                            expected_revision: registry.revision,
                            actor: crate::Actor::User,
                            operation: crate::connections::ConnectionOperation::Disconnect {
                                provider: ProviderKind::Codex,
                            },
                        },
                        None,
                    )
                    .unwrap();
            }
            assert!(prepared
                .prepare(&f.service, &f.session, workspace, options)
                .is_err());
            assert!(!marker.exists());
        });
    }
}
#[test]
fn changed_authorization_or_index_cannot_be_presented_as_original_history() {
    for change_index in [false, true] {
        let f = Fixture::new();
        with_ready(&f, |job, workspace| {
            let (request, launch, _) = setup(&f, job, workspace);
            drop(plan(&f, &request, &launch));
            let projection = if change_index {
                job_key(job)
            } else {
                key(request.probe_id)
            };
            let saved = f
                .service
                .store
                .load_projection(&projection)
                .unwrap()
                .unwrap();
            f.service
                .store
                .commit(&projection, saved.revision, "tamper", &saved.value, &[])
                .unwrap();
            assert!(f
                .service
                .managed_runtime_probe_history(&f.session, job)
                .is_err());
        });
    }
}
#[test]
fn renderer_arguments_cannot_supply_native_configuration_or_authority() {
    let request = serde_json::json!({"commandId":Uuid::new_v4(),"probeId":Uuid::new_v4(),"jobId":Uuid::new_v4(),"expectedJobRevision":1});
    assert!(serde_json::from_value::<StartManagedRuntimeProbeRequest>(request.clone()).is_ok());
    for field in [
        "program",
        "environment",
        "frames",
        "actor",
        "profileId",
        "policyRevision",
    ] {
        let mut changed = request.clone();
        changed[field] = serde_json::json!("forbidden");
        assert!(serde_json::from_value::<StartManagedRuntimeProbeRequest>(changed).is_err());
    }
}

#[test]
fn retry_absence_proof_requires_current_core_and_both_original_indexes_absent() {
    let f = Fixture::new();
    let mut original = None;
    with_ready(&f, |job, workspace| {
        let (request, launch, _) = setup(&f, job, workspace);
        assert!(f
            .service
            .managed_runtime_probe_absent(&f.session, &request)
            .unwrap());
        assert!(f
            .service
            .managed_runtime_probe_history(&f.session, job)
            .unwrap()
            .is_none());
        let _prepared = plan(&f, &request, &launch);
        assert!(!f
            .service
            .managed_runtime_probe_absent(&f.session, &request)
            .unwrap());
        let mut same_auth_other_job = request.clone();
        same_auth_other_job.job_id = Uuid::new_v4();
        assert!(!f
            .service
            .managed_runtime_probe_absent(&f.session, &same_auth_other_job)
            .unwrap());
        let mut same_job_other_auth = request.clone();
        same_job_other_auth.probe_id = Uuid::new_v4();
        // Reusing the original command for a different projection is itself
        // rejected by the immutable receipt lookup.
        assert!(f
            .service
            .managed_runtime_probe_absent(&f.session, &same_job_other_auth)
            .is_err());
        same_job_other_auth.command_id = Uuid::new_v4();
        assert!(!f
            .service
            .managed_runtime_probe_absent(&f.session, &same_job_other_auth)
            .unwrap());
        original = Some(request);
    });
    f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .managed_runtime_probe_absent(&f.session, &original.unwrap())
        .is_err());
}

#[test]
fn orphaned_original_receipts_and_low_level_records_never_advertise_absent_intent() {
    for source in 0..3 {
        let f = Fixture::new();
        let request = StartManagedRuntimeProbeRequest {
            command_id: Uuid::new_v4(),
            probe_id: Uuid::new_v4(),
            job_id: Uuid::new_v4(),
            expected_job_revision: 1,
        };
        assert!(f
            .service
            .managed_runtime_probe_absent(&f.session, &request)
            .unwrap());
        let (projection, command) = match source {
            // A corrupted/colliding original command remains in the immutable
            // receipt family even though both expected indexes are absent.
            0 => (
                "orphan.original.receipt".to_owned(),
                request.command_id.to_string(),
            ),
            1 => (
                "orphan.lower.receipt".to_owned(),
                format!("managed-runtime-probe-{}", request.command_id),
            ),
            _ => (
                format!("runtime.probe.v1.{}", request.probe_id),
                Uuid::new_v4().to_string(),
            ),
        };
        let value = serde_json::json!({"syntheticOrphan":true});
        f.service
            .store
            .commit(&projection, 0, &command, &value, &[])
            .unwrap();
        assert!(f
            .service
            .store
            .load_projection(&key(request.probe_id))
            .unwrap()
            .is_none());
        assert!(f
            .service
            .store
            .load_projection(&job_key(request.job_id))
            .unwrap()
            .is_none());
        assert!(!f
            .service
            .managed_runtime_probe_absent(&f.session, &request)
            .unwrap_or(false));
        assert_eq!(
            f.service
                .store
                .load_command_projection(&projection, &command)
                .unwrap(),
            Some(value)
        );
    }
}

fn assert_authorization_owned(service: &CoordinatorService, id: Uuid) {
    let auth = read(service, id).unwrap().unwrap();
    let command = auth
        .stop_command
        .unwrap_or(auth.request.command_id)
        .to_string();
    let proof = service
        .store
        .authenticated_command_projection(&key(id), &command)
        .unwrap()
        .unwrap();
    let ownership =
        codeswitch_storage::InventoryOwnership::project(auth.job.project_id.to_string());
    assert_eq!(proof.ownership, ownership);
    assert_eq!(proof.projection, value(&auth).unwrap());
    let original = service
        .store
        .load_command_evidence(&key(id), &command)
        .unwrap()
        .unwrap();
    assert_eq!(original.events.len(), 1);
    assert_eq!(
        service
            .store
            .event_ownership(original.events[0].sequence)
            .unwrap(),
        Some(ownership.clone())
    );
    let gate = service.store.dispatch_guard().unwrap();
    let companion = service
        .store
        .authenticated_projection_from_original_primary(
            &gate,
            &key(id),
            &auth.request.command_id.to_string(),
            &job_key(auth.job.job_id),
        )
        .unwrap();
    assert_eq!(companion.ownership(), &ownership);
    let original = service
        .store
        .authenticated_command_projection(&key(id), &auth.request.command_id.to_string())
        .unwrap()
        .unwrap();
    assert_eq!(companion.original().projection, original.projection);
    assert_eq!(companion.original().result, original.result);
    assert_eq!(companion.original().ownership, original.ownership);
}
