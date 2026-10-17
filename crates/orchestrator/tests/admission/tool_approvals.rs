//! Synthetic qualified ceilings and mounts; real encrypted services and, in the
//! final case, actual helper/native-child pipes. No provider qualification claim.
use super::{
    managed::ManagedHarness,
    native_dispatch::{native_session, synthetic_command},
    *,
};
use codeswitch_orchestrator::{native_transport::*, tool_approvals::*};
use serde_json::{json, Value};
use std::{
    fs,
    time::{Duration, Instant},
};

const THREAD: &str = "11111111-1111-4111-8111-111111111111";
fn receive(protocol: &mut CodexSession, value: Value) -> Vec<SessionEvent> {
    protocol
        .receive(&serde_json::to_vec(&value).unwrap())
        .unwrap()
}
fn pending(
    f: &Fixture,
    p: &Prepared,
    managed: &ManagedWorkerAdmission<'_, '_>,
    request: &AdmitRequest,
) -> (CodexSession, SessionApproval) {
    let turn = managed.prepare_turn(&f.session, request).unwrap();
    let mut protocol = CodexSession::new(p.protocol_profile.clone()).unwrap();
    protocol.initialize("0.1.0").unwrap();
    receive(
        &mut protocol,
        json!({"id":0,"result":{"userAgent":"synthetic codex"}}),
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
    let mut admitted = managed.admit(&f.session, request, &frame).unwrap();
    managed
        .submit_once(&f.session, admitted.permit.take().unwrap(), &frame, |_| {
            Ok(())
        })
        .unwrap();
    receive(
        &mut protocol,
        json!({"id":2,"result":{"turn":{"id":"native-turn","status":"inProgress"}}}),
    );
    let approval = request_approval(&mut protocol, p, 1, "echo synthetic approval");
    (protocol, approval)
}
fn request_approval(
    protocol: &mut CodexSession,
    p: &Prepared,
    n: u64,
    command: &str,
) -> SessionApproval {
    receive(
        protocol,
        json!({"method":"item/started","params":{"threadId":THREAD,"turnId":"native-turn","item":{"id":format!("item-{n}"),"type":"commandExecution","command":command,"cwd":p.protocol_profile.cwd()}}}),
    );
    receive(protocol,json!({"id":100+n,"method":"item/commandExecution/requestApproval","params":{"threadId":THREAD,"turnId":"native-turn","itemId":format!("item-{n}"),"startedAtMs":100,"command":command,"cwd":p.protocol_profile.cwd(),"reason":"api_key=fixtureapproval0123456789"}})).into_iter().find_map(|e|match e { SessionEvent::ApprovalRequested(a)=>Some(a),_=>None }).unwrap()
}
fn qualify(f: &Fixture, p: &Prepared, command: &str, expected: u64) -> ToolPolicyCeiling {
    save_scope(f, true);
    record_qualified_policy(
        &f.store,
        &f.session,
        &id(),
        expected,
        QualifiedToolPolicyObservation::observed(
            f.project,
            p.profile_id,
            &p.protocol_profile,
            f.policy_revision(),
            &[ToolEffect::Command {
                command: command.into(),
                cwd: p.protocol_profile.cwd().to_str().unwrap().into(),
            }],
            Uuid::new_v4(),
            now() + 30_000,
        )
        .unwrap(),
    )
    .unwrap()
}
fn codex(transport: &mut NativeTransport) -> &mut CodexSession {
    let NativeProtocol::Codex(session) = transport.protocol_mut().unwrap() else {
        panic!()
    };
    session
}

fn qualified_boundaries() -> BTreeSet<QualifiedToolBoundary> {
    use QualifiedToolBoundary::*;
    [
        ProcessTreeAndHostServices,
        ProfileFilesystemScope,
        ProtectedRepositoryMetadata,
        RedirectsAndHardlinks,
        NetworkDenied,
        PermissionEscalationDenied,
        ExactApprovedFileEffects,
    ]
    .into_iter()
    .collect()
}
fn user_scope(files: bool) -> PriorUserToolScope {
    PriorUserToolScope {
        id: Uuid::new_v4(),
        revision: 1,
        evidence_id: Uuid::new_v4(),
        commands: Some(WorkspaceCommandCapability {
            max_command_bytes: 1024,
        }),
        file_changes: files.then(|| WorkspaceFileCapability {
            allowed: [
                FileMutation::Add,
                FileMutation::Update,
                FileMutation::Delete,
            ]
            .into_iter()
            .collect(),
            max_files: 4,
            max_total_diff_bytes: 4096,
        }),
    }
}
fn qualify_capabilities(
    f: &Fixture,
    p: &Prepared,
    managed: &ManagedWorkerAdmission<'_, '_>,
    scope: PriorUserToolScope,
    expected: u64,
) -> ToolPolicyCeiling {
    save_scope(f, true);
    let observation = QualifiedToolPolicyObservation::observed_workspace_capabilities(
        managed,
        p.profile_id,
        &p.protocol_profile,
        f.policy_revision(),
        scope,
        qualified_boundaries(),
        Uuid::new_v4(),
        now() + 30_000,
    )
    .unwrap();
    record_qualified_policy(&f.store, &f.session, &id(), expected, observation).unwrap()
}
fn writable_run(
    f: &Fixture,
    path: &std::path::Path,
    workspace_id: Uuid,
    command: &codeswitch_runner::RunnerCommand,
    policy: &codeswitch_runner::RunnerPolicy,
) -> Prepared {
    let profile = SessionProfile::new(
        ProviderKind::Codex,
        f.connection.runtime_version.clone(),
        f.connection.configuration_digest.clone(),
        path.to_path_buf(),
        "synthetic-model".into(),
        SessionAccess::WorkspaceWrite,
    )
    .unwrap();
    let profile_id = Uuid::new_v4();
    let native = NativeExecutionProfile {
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
    f.admission()
        .record_profile(
            &f.session,
            &id(),
            f.revision(),
            NativeProfileObservation::observed_launch(native, &profile, command, policy).unwrap(),
        )
        .unwrap();
    let mut project_policy = f.admission().snapshot().unwrap().policies[&f.project].clone();
    project_policy.revision += 1;
    project_policy.allowed_profiles.insert(profile_id);
    f.setting(AdmissionSetting::SetProjectPolicy(project_policy));
    let mut p = f.worker_in_workspace(
        0,
        path.to_str().unwrap(),
        profile_id,
        Some(workspace_id),
        AcknowledgmentCapability::ExactManifest,
    );
    p.protocol_profile = profile;
    p
}
fn file_request(protocol: &mut CodexSession, n: u64, changes: Value) -> SessionApproval {
    receive(
        protocol,
        json!({"method":"item/started","params":{"threadId":THREAD,"turnId":"native-turn","item":{"id":format!("file-{n}"),"type":"fileChange","changes":changes}}}),
    );
    receive(protocol,json!({"id":1000+n,"method":"item/fileChange/requestApproval","params":{"threadId":THREAD,"turnId":"native-turn","itemId":format!("file-{n}"),"startedAtMs":100}}))
        .into_iter().find_map(|e| match e { SessionEvent::ApprovalRequested(a) => Some(a), _ => None }).unwrap()
}

#[test]
fn qualified_workspace_commands_cover_new_text_with_one_exact_user_decision_and_no_prefix_parser() {
    let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new_tool_scoped(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, _) = synthetic_command(&f, workspace.root(), "hang");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    // Scope is enrolled before any pending tool is observed. No command allowlist exists.
    let ceiling = qualify_capabilities(&f, &p, &managed, user_scope(false), 0);
    assert!(ceiling.effect_digests.is_empty());
    let request = f.request(&p);
    let (mut protocol, _) = pending(&f, &p, &managed, &request);
    let approval = request_approval(
        &mut protocol,
        &p,
        2,
        "python3 -c 'print(123)' && printf '%s\\n' completely-new-effect",
    );
    let service = ToolApprovalService::new(&managed, &f.session, request.dispatch_id);
    let live = service
        .inspect(&protocol, &approval, Duration::from_secs(20))
        .unwrap();
    let observed = service.observe(&id(), &protocol, &live).unwrap();
    assert!(service.approve_once_available(&protocol, &live).unwrap());
    assert_eq!(
        service.snapshot().unwrap().unwrap().revision,
        observed.revision,
        "read-only eligibility must not grant authority"
    );
    let decision = service
        .decide(
            &id(),
            observed.revision,
            &Actor::User,
            &protocol,
            &live,
            live.identity_digest(),
            ToolDecision::ApproveOnce,
        )
        .unwrap();
    let record = &decision.requests[&live.id()];
    assert_eq!(
        record.authorized_effect.as_deref(),
        Some(record.effect_digest.as_str())
    );
    assert_eq!(record.ceiling_revision, Some(ceiling.revision));
    assert_eq!(record.response, ResponseState::Intent);
    assert!(!service.approve_once_available(&protocol, &live).unwrap());
    let frame = service.prepare_response(&mut protocol, &live).unwrap();
    assert!(service
        .claim_response(&id(), &protocol, &live, &frame)
        .unwrap()
        .is_some());
}

#[test]
fn capability_enrollment_requires_complete_containment_and_monotonic_explicit_prior_scope() {
    let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new_tool_scoped(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, _) = synthetic_command(&f, workspace.root(), "hang");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let scope = user_scope(false);
    for missing in qualified_boundaries()
        .into_iter()
        .filter(|b| *b != QualifiedToolBoundary::ExactApprovedFileEffects)
    {
        let mut boundaries = qualified_boundaries();
        boundaries.remove(&missing);
        assert!(
            QualifiedToolPolicyObservation::observed_workspace_capabilities(
                &managed,
                p.profile_id,
                &p.protocol_profile,
                f.policy_revision(),
                scope.clone(),
                boundaries,
                Uuid::new_v4(),
                now() + 30_000
            )
            .is_err()
        );
    }
    assert!(
        QualifiedToolPolicyObservation::observed_workspace_capabilities(
            &managed,
            p.profile_id,
            &p.protocol_profile,
            f.policy_revision(),
            user_scope(true),
            qualified_boundaries(),
            Uuid::new_v4(),
            now() + 30_000
        )
        .is_err(),
        "read-only profile cannot qualify file writes"
    );
    qualify_capabilities(&f, &p, &managed, scope.clone(), 0);
    let mut changed = scope.clone();
    changed.commands.as_mut().unwrap().max_command_bytes += 1;
    let observation = QualifiedToolPolicyObservation::observed_workspace_capabilities(
        &managed,
        p.profile_id,
        &p.protocol_profile,
        f.policy_revision(),
        changed.clone(),
        qualified_boundaries(),
        Uuid::new_v4(),
        now() + 30_000,
    )
    .unwrap();
    assert!(
        record_qualified_policy(&f.store, &f.session, &id(), 1, observation).is_err(),
        "same user scope version cannot change its meaning"
    );
    changed.revision += 1;
    qualify_capabilities(&f, &p, &managed, changed, 1);
    let observation = QualifiedToolPolicyObservation::observed_workspace_capabilities(
        &managed,
        p.profile_id,
        &p.protocol_profile,
        f.policy_revision(),
        scope,
        qualified_boundaries(),
        Uuid::new_v4(),
        now() + 30_000,
    )
    .unwrap();
    assert!(
        record_qualified_policy(&f.store, &f.session, &id(), 2, observation).is_err(),
        "prior user scope cannot roll back"
    );
}

#[test]
fn changed_qualified_workspace_revision_blocks_enrollment_before_any_ceiling_is_written() {
    let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new_tool_scoped(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, _) = synthetic_command(&f, workspace.root(), "hang");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let observation = QualifiedToolPolicyObservation::observed_workspace_capabilities(
        &managed,
        p.profile_id,
        &p.protocol_profile,
        f.policy_revision(),
        user_scope(false),
        qualified_boundaries(),
        Uuid::new_v4(),
        now() + 30_000,
    )
    .unwrap();
    let guard = &managed.workspace().projection_guards()[2];
    let mut stored = f.store.load_projection(&guard.key).unwrap().unwrap();
    stored.value["snapshot"]["revision"] = json!(stored.revision + 1);
    f.store
        .commit(&guard.key, stored.revision, &id(), &stored.value, &[])
        .unwrap();
    assert!(record_qualified_policy(&f.store, &f.session, &id(), 0, observation).is_err());
    assert!(f
        .store
        .load_projection("native.tool.policies.v1")
        .unwrap()
        .is_none());
}

#[test]
fn capability_limits_scope_evidence_expiry_and_replacement_block_positive_decision_or_reply() {
    for fence in ["limit", "workspace", "evidence", "expired", "replacement"] {
        let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
        let h = ManagedHarness::new_tool_scoped(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let (command, policy, _) = synthetic_command(&f, workspace.root(), "hang");
        let p = h.run_with_launch(&workspace, &command, &policy);
        let managed = h.wrapper(&workspace);
        qualify_capabilities(&f, &p, &managed, user_scope(false), 0);
        let request = f.request(&p);
        let (mut protocol, first) = pending(&f, &p, &managed, &request);
        let approval = if fence == "limit" {
            request_approval(&mut protocol, &p, 2, &"x".repeat(1025))
        } else {
            first
        };
        let service = ToolApprovalService::new(&managed, &f.session, request.dispatch_id);
        let live = service
            .inspect(&protocol, &approval, Duration::from_secs(20))
            .unwrap();
        let observed = service.observe(&id(), &protocol, &live).unwrap();
        if fence != "limit" {
            assert!(service.approve_once_available(&protocol, &live).unwrap());
            service
                .decide(
                    &id(),
                    observed.revision,
                    &Actor::User,
                    &protocol,
                    &live,
                    live.identity_digest(),
                    ToolDecision::ApproveOnce,
                )
                .unwrap();
        }
        if fence == "replacement" {
            // An independently revoked/deny-all ceiling cannot be restored from a prior decision.
            record_qualified_policy(
                &f.store,
                &f.session,
                &id(),
                1,
                QualifiedToolPolicyObservation::observed(
                    f.project,
                    p.profile_id,
                    &p.protocol_profile,
                    f.policy_revision(),
                    &[],
                    Uuid::new_v4(),
                    now() + 30_000,
                )
                .unwrap(),
            )
            .unwrap();
        } else if fence != "limit" {
            // Synthetic qualification/clock corruption; normal enrollment cannot rewrite saved facts.
            let key = "native.tool.policies.v1";
            let mut stored = f.store.load_projection(key).unwrap().unwrap();
            let entry = &mut stored.value["entries"][format!("{}:{}", f.project, p.profile_id)];
            match fence {
                "workspace" => {
                    entry["workspaceCapabilities"]["workspace"]["binding"]["workspaceId"] =
                        json!(Uuid::new_v4())
                }
                "evidence" => {
                    entry["workspaceCapabilities"]["containmentEvidence"] = json!(Uuid::new_v4())
                }
                "expired" => entry["expiresAtMs"] = json!(now() - 1),
                _ => unreachable!(),
            }
            stored.value["revision"] = json!(stored.revision + 1);
            f.store
                .commit(key, stored.revision, &id(), &stored.value, &[])
                .unwrap();
        }
        if fence == "limit" {
            assert!(!service.approve_once_available(&protocol, &live).unwrap());
            assert!(service
                .decide(
                    &id(),
                    observed.revision,
                    &Actor::User,
                    &protocol,
                    &live,
                    live.identity_digest(),
                    ToolDecision::ApproveOnce
                )
                .is_err());
            assert_eq!(
                service.snapshot().unwrap().unwrap().requests[&live.id()].response,
                ResponseState::None
            );
        } else {
            assert!(
                service.prepare_response(&mut protocol, &live).is_err(),
                "{fence}"
            );
            assert_eq!(
                service.snapshot().unwrap().unwrap().requests[&live.id()].response,
                ResponseState::Intent
            );
        }
    }
}

#[test]
fn legacy_exact_policy_serialization_and_command_receipt_digest_remain_compatible() {
    use sha2::{Digest, Sha256};
    let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new_tool_scoped(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, _) = synthetic_command(&f, workspace.root(), "hang");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let effect = ToolEffect::Command {
        command: "legacy exact command".into(),
        cwd: p.protocol_profile.cwd().to_str().unwrap().into(),
    };
    let evidence = Uuid::new_v4();
    let expires = now() + 30_000;
    let command_id = id();
    let expected = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&json!([
                f.session.instance(),
                f.session.generation(),
                0,
                f.project,
                p.profile_id,
                p.protocol_profile.digest(),
                f.policy_revision(),
                BTreeSet::from([effect.digest().unwrap()]),
                evidence,
                expires
            ]))
            .unwrap()
        )
    );
    let observation = || {
        QualifiedToolPolicyObservation::observed(
            f.project,
            p.profile_id,
            &p.protocol_profile,
            f.policy_revision(),
            std::slice::from_ref(&effect),
            evidence,
            expires,
        )
        .unwrap()
    };
    // Retain an actual pre-inventory original, using its unchanged old recipe.
    // This is historical test evidence, not a newly qualified production owner.
    let legacy_ceiling = ToolPolicyCeiling {
        revision: 1,
        project_id: f.project,
        profile_id: p.profile_id,
        profile_hash: p.protocol_profile.digest(),
        admission_policy_revision: f.policy_revision(),
        effect_digests: BTreeSet::from([effect.digest().unwrap()]),
        evidence_id: evidence,
        expires_at_ms: expires,
        workspace_capabilities: None,
    };
    let legacy = json!({"revision":1,"lastCommandDigest":expected,
        "entries":{(format!("{}:{}",f.project,p.profile_id)):legacy_ceiling}});
    f.store
        .commit_guarded(
            "native.tool.policies.v1",
            0,
            &command_id,
            &legacy,
            &[codeswitch_storage::NewEvent::new(
                f.project.to_string(),
                "toolPolicyQualified",
                json!({"profileId":p.profile_id,"revision":1}),
            )],
            &[],
        )
        .unwrap();
    let original = f
        .store
        .load_command_evidence("native.tool.policies.v1", &command_id)
        .unwrap()
        .unwrap();
    let ceiling =
        record_qualified_policy(&f.store, &f.session, &command_id, 0, observation()).unwrap();
    let encoded = serde_json::to_value(&ceiling).unwrap();
    assert!(encoded.get("workspaceCapabilities").is_none());
    assert!(serde_json::from_value::<ToolPolicyCeiling>(encoded)
        .unwrap()
        .workspace_capabilities
        .is_none());
    assert_eq!(
        f.store
            .load_projection("native.tool.policies.v1")
            .unwrap()
            .unwrap()
            .value["lastCommandDigest"],
        expected
    );
    assert_eq!(
        record_qualified_policy(&f.store, &f.session, &command_id, 0, observation())
            .unwrap()
            .revision,
        ceiling.revision
    );
    assert_eq!(
        f.store
            .load_command_evidence("native.tool.policies.v1", &command_id)
            .unwrap()
            .unwrap(),
        original
    );
    assert!(matches!(
        f.store
            .authenticated_command_projection("native.tool.policies.v1", &command_id),
        Err(codeswitch_storage::Error::IntegrityFailed)
    ));
}

#[test]
fn newly_proposed_file_changes_require_exact_user_approval_and_reject_unsafe_forms() {
    let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new_tool_scoped(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, _) = synthetic_command(&f, workspace.root(), "hang");
    let p = writable_run(
        &f,
        workspace.root(),
        h.binding.workspace_id,
        &command,
        &policy,
    );
    let managed = h.wrapper(&workspace);
    let ceiling = qualify_capabilities(&f, &p, &managed, user_scope(true), 0);
    let request = f.request(&p);
    let (mut protocol, _) = pending(&f, &p, &managed, &request);
    let service = ToolApprovalService::new(&managed, &f.session, request.dispatch_id);
    let approval = file_request(
        &mut protocol,
        1,
        json!([{"path":"new-module.rs","kind":{"type":"add"},"diff":"+pub fn new_feature() {}"},
        {"path":"fixture.txt","kind":{"type":"update"},"diff":"-old\n+new"}]),
    );
    let live = service
        .inspect(&protocol, &approval, Duration::from_secs(20))
        .unwrap();
    let observed = service.observe(&id(), &protocol, &live).unwrap();
    assert!(service.approve_once_available(&protocol, &live).unwrap());
    let decided = service
        .decide(
            &id(),
            observed.revision,
            &Actor::User,
            &protocol,
            &live,
            live.identity_digest(),
            ToolDecision::ApproveOnce,
        )
        .unwrap();
    assert_eq!(
        decided.requests[&live.id()].ceiling_revision,
        Some(ceiling.revision)
    );
    assert_eq!(
        decided.requests[&live.id()].authorized_effect.as_ref(),
        Some(&decided.requests[&live.id()].effect_digest)
    );
    assert!(
        !workspace.root().join("new-module.rs").exists(),
        "approval stores intent, it does not execute a file change"
    );
    fs::write(f.directory.path().join("outside.txt"), "outside").unwrap();
    std::os::unix::fs::symlink(
        f.directory.path().join("outside.txt"),
        workspace.root().join("redirect.txt"),
    )
    .unwrap();
    std::os::unix::fs::symlink(f.directory.path(), workspace.root().join("redirect-dir")).unwrap();
    fs::hard_link(
        f.directory.path().join("outside.txt"),
        workspace.root().join("hardlink.txt"),
    )
    .unwrap();
    let cases = [
        json!([{"path":"../outside.txt","kind":{"type":"update"},"diff":"+bad"}]),
        json!([{"path":f.directory.path().join("outside.txt"),"kind":{"type":"update"},"diff":"+bad"}]),
        json!([{"path":".git/config","kind":{"type":"update"},"diff":"+bad"}]),
        json!([{"path":".GIT /config","kind":{"type":"update"},"diff":"+bad"}]),
        json!([{"path":".codeswitch-workspace-root.json","kind":{"type":"add"},"diff":"+bad"}]),
        json!([{"path":"redirect.txt","kind":{"type":"update"},"diff":"+bad"}]),
        json!([{"path":"redirect-dir/new.txt","kind":{"type":"add"},"diff":"+bad"}]),
        json!([{"path":"hardlink.txt","kind":{"type":"delete"},"diff":"-bad"}]),
        json!([{"path":"fixture.txt","kind":{"type":"update","movePath":"elsewhere.txt"},"diff":"+bad"}]),
        json!([{"path":"fixture.txt","kind":{"type":"update","mode":511},"diff":"+bad"}]),
        json!([{"path":"fixture.txt","kind":{"type":"update"},"diff":"old mode 100644\nnew mode 100755"}]),
        json!([{"path":"fixture.txt","kind":{"type":"update"},"diff":"rename from fixture.txt\nrename to ../outside.txt"}]),
        json!([{"path":"new.txt","kind":{"type":"add"},"diff":"+one"},{"path":"new.txt","kind":{"type":"add"},"diff":"+two"}]),
        json!([{"path":"new.txt","kind":{"type":"add"},"diff":"x".repeat(4097)}]),
    ];
    for (index, changes) in cases.into_iter().enumerate() {
        let approval = file_request(&mut protocol, index as u64 + 2, changes);
        let live = service
            .inspect(&protocol, &approval, Duration::from_secs(20))
            .unwrap();
        let observed = service.observe(&id(), &protocol, &live).unwrap();
        assert!(
            !service.approve_once_available(&protocol, &live).unwrap(),
            "case {index}"
        );
        assert!(
            service
                .decide(
                    &id(),
                    observed.revision,
                    &Actor::User,
                    &protocol,
                    &live,
                    live.identity_digest(),
                    ToolDecision::ApproveOnce
                )
                .is_err(),
            "case {index}"
        );
        assert_eq!(
            service.snapshot().unwrap().unwrap().requests[&live.id()].response,
            ResponseState::None
        );
    }
    assert_eq!(
        fs::read_to_string(f.directory.path().join("outside.txt")).unwrap(),
        "outside"
    );
}

#[test]
fn user_approve_once_requires_existing_exact_ceiling_and_commits_one_decision_outbox_receipt() {
    let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new_tool_scoped(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, _) = synthetic_command(&f, workspace.root(), "hang");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (mut protocol, approval) = pending(&f, &p, &managed, &request);
    let service = ToolApprovalService::new(&managed, &f.session, request.dispatch_id);
    let live = service
        .inspect(&protocol, &approval, Duration::from_secs(20))
        .unwrap();
    let observation_id = id();
    let observed = service.observe(&observation_id, &protocol, &live).unwrap();
    assert_tool_original_ownership(
        &f.store,
        &format!("native.tool.requests.v1:{}", request.dispatch_id),
        &observation_id,
        f.project,
        false,
    );
    let stored = serde_json::to_string(&observed).unwrap();
    assert!(!stored.contains("userScope")); // Both new optional fields preserve legacy observation bytes.
    assert!(!stored.contains("fixtureapproval0123456789"));
    assert!(stored.contains("[REDACTED]"));
    assert!(!stored.contains("item-1") && !stored.contains("native-turn"));
    assert!(service
        .decide(
            &id(),
            1,
            &Actor::User,
            &protocol,
            &live,
            live.identity_digest(),
            ToolDecision::ApproveOnce
        )
        .is_err());
    assert_eq!(service.snapshot().unwrap().unwrap().revision, 1);
    qualify(&f, &p, "a different exact command", 0);
    assert!(service
        .decide(
            &id(),
            1,
            &Actor::User,
            &protocol,
            &live,
            live.identity_digest(),
            ToolDecision::ApproveOnce
        )
        .is_err());
    qualify(&f, &p, "echo synthetic approval", 1);
    let policy_command = f
        .store
        .latest_command_id("native.tool.policies.v1")
        .unwrap()
        .unwrap();
    assert_tool_original_ownership(
        &f.store,
        "native.tool.policies.v1",
        &policy_command,
        f.project,
        true,
    );
    assert!(service
        .decide(
            &id(),
            1,
            &Actor::Supervisor {
                team_id: f.team.to_string(),
                generation: 1
            },
            &protocol,
            &live,
            live.identity_digest(),
            ToolDecision::ApproveOnce
        )
        .is_err());
    assert!(service
        .decide(
            &id(),
            1,
            &Actor::User,
            &protocol,
            &live,
            &"f".repeat(64),
            ToolDecision::ApproveOnce
        )
        .is_err());
    let command_id = id();
    let approved = service
        .decide(
            &command_id,
            1,
            &Actor::User,
            &protocol,
            &live,
            live.identity_digest(),
            ToolDecision::ApproveOnce,
        )
        .unwrap();
    let record = &approved.requests[&live.id()];
    assert_eq!(record.decision, Some(ToolDecision::ApproveOnce));
    assert_eq!(record.response, ResponseState::Intent);
    assert_eq!(
        record.authorized_effect.as_ref(),
        Some(&record.effect_digest)
    );
    assert_eq!(record.ceiling_revision, Some(2));
    let duplicate = service
        .decide(
            &command_id,
            1,
            &Actor::User,
            &protocol,
            &live,
            live.identity_digest(),
            ToolDecision::ApproveOnce,
        )
        .unwrap();
    assert_eq!(duplicate.revision, approved.revision);
    assert!(service
        .decide(
            &command_id,
            1,
            &Actor::User,
            &protocol,
            &live,
            live.identity_digest(),
            ToolDecision::Deny
        )
        .is_err());
    let frame = service.prepare_response(&mut protocol, &live).unwrap();
    assert!(service.prepare_response(&mut protocol, &live).is_err());
    let claim_command = id();
    let claim = service
        .claim_response(&claim_command, &protocol, &live, &frame)
        .unwrap()
        .unwrap();
    assert!(service
        .claim_response(&claim_command, &protocol, &live, &frame)
        .unwrap()
        .is_none());
    assert!(service
        .claim_response(&id(), &protocol, &live, &frame)
        .is_err());
    drop(claim);
    // Dropping a claim is not permission to issue another native effect.
    assert!(service
        .claim_response(&claim_command, &protocol, &live, &frame)
        .unwrap()
        .is_none());
    assert_eq!(f.admission().snapshot().unwrap().attempts.len(), 1);
}

#[test]
fn concurrent_conflicting_user_decisions_commit_at_most_one_outbox_intent() {
    let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new_tool_scoped(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, _) = synthetic_command(&f, workspace.root(), "hang");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (protocol, approval) = pending(&f, &p, &managed, &request);
    qualify(&f, &p, "echo synthetic approval", 0);
    let service = ToolApprovalService::new(&managed, &f.session, request.dispatch_id);
    let live = service
        .inspect(&protocol, &approval, Duration::from_secs(20))
        .unwrap();
    service.observe(&id(), &protocol, &live).unwrap();
    let barrier = Barrier::new(2);
    let results = std::thread::scope(|scope| {
        let a = scope.spawn(|| {
            let managed = h.wrapper(&workspace);
            let service = ToolApprovalService::new(&managed, &f.session, request.dispatch_id);
            barrier.wait();
            service.decide(
                &id(),
                1,
                &Actor::User,
                &protocol,
                &live,
                live.identity_digest(),
                ToolDecision::ApproveOnce,
            )
        });
        let b = scope.spawn(|| {
            let managed = h.wrapper(&workspace);
            let service = ToolApprovalService::new(&managed, &f.session, request.dispatch_id);
            barrier.wait();
            service.decide(
                &id(),
                1,
                &Actor::User,
                &protocol,
                &live,
                live.identity_digest(),
                ToolDecision::Deny,
            )
        });
        [a.join().unwrap(), b.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(service.snapshot().unwrap().unwrap().revision, 2);
}

#[test]
fn deny_needs_no_positive_ceiling_and_stop_never_prepares_a_native_response() {
    for choice in [ToolDecision::Deny, ToolDecision::Stop] {
        let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
        let h = ManagedHarness::new_tool_scoped(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let (command, policy, _) = synthetic_command(&f, workspace.root(), "hang");
        let p = h.run_with_launch(&workspace, &command, &policy);
        let managed = h.wrapper(&workspace);
        let request = f.request(&p);
        let (mut protocol, approval) = pending(&f, &p, &managed, &request);
        let service = ToolApprovalService::new(&managed, &f.session, request.dispatch_id);
        let live = service
            .inspect(&protocol, &approval, Duration::from_secs(20))
            .unwrap();
        service.observe(&id(), &protocol, &live).unwrap();
        let result = service
            .decide(
                &id(),
                1,
                &Actor::User,
                &protocol,
                &live,
                live.identity_digest(),
                choice,
            )
            .unwrap();
        assert!(result.requests[&live.id()].authorized_effect.is_none());
        if choice == ToolDecision::Deny {
            assert_eq!(
                service
                    .prepare_response(&mut protocol, &live)
                    .unwrap()
                    .approval_reply()
                    .unwrap()
                    .choice(),
                ApprovalChoice::Decline
            );
        } else {
            assert_eq!(result.requests[&live.id()].response, ResponseState::None);
            assert!(service.prepare_response(&mut protocol, &live).is_err());
        }
    }
}

#[test]
fn policy_replacement_native_resolution_and_current_account_revocation_fence_response_claims() {
    for fence in ["policy", "resolution", "account"] {
        let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
        let h = ManagedHarness::new_tool_scoped(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let (command, policy, _) = synthetic_command(&f, workspace.root(), "hang");
        let p = h.run_with_launch(&workspace, &command, &policy);
        let managed = h.wrapper(&workspace);
        let request = f.request(&p);
        let (mut protocol, approval) = pending(&f, &p, &managed, &request);
        qualify(&f, &p, "echo synthetic approval", 0);
        let service = ToolApprovalService::new(&managed, &f.session, request.dispatch_id);
        let live = service
            .inspect(&protocol, &approval, Duration::from_secs(20))
            .unwrap();
        service.observe(&id(), &protocol, &live).unwrap();
        service
            .decide(
                &id(),
                1,
                &Actor::User,
                &protocol,
                &live,
                live.identity_digest(),
                ToolDecision::ApproveOnce,
            )
            .unwrap();
        let frame = service.prepare_response(&mut protocol, &live).unwrap();
        match fence {
            "policy" => {
                qualify(&f, &p, "replacement", 1);
            }
            "resolution" => {
                receive(
                    &mut protocol,
                    json!({"method":"serverRequest/resolved","params":{"threadId":THREAD,"requestId":approval.request_id}}),
                );
            }
            "account" => disconnect_with_fixture_allowance(&f),
            _ => unreachable!(),
        }
        assert!(
            service
                .claim_response(&id(), &protocol, &live, &frame)
                .is_err(),
            "{fence}"
        );
        assert_eq!(
            service.snapshot().unwrap().unwrap().requests[&live.id()].response,
            ResponseState::Intent
        );
    }
}

#[test]
fn restarted_core_interrupts_requests_and_never_remints_claim_or_replays_response() {
    let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new_tool_scoped(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, _) = synthetic_command(&f, workspace.root(), "hang");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (mut protocol, approval) = pending(&f, &p, &managed, &request);
    let service = ToolApprovalService::new(&managed, &f.session, request.dispatch_id);
    let live = service
        .inspect(&protocol, &approval, Duration::from_secs(20))
        .unwrap();
    service.observe(&id(), &protocol, &live).unwrap();
    service
        .decide(
            &id(),
            1,
            &Actor::User,
            &protocol,
            &live,
            live.identity_digest(),
            ToolDecision::Deny,
        )
        .unwrap();
    let frame = service.prepare_response(&mut protocol, &live).unwrap();
    let command = id();
    let _claim = service
        .claim_response(&command, &protocol, &live, &frame)
        .unwrap()
        .unwrap();
    let fresh = ExecutionAuthority::new(&f.store)
        .begin_core(
            &id(),
            ExecutionAuthority::new(&f.store)
                .snapshot()
                .unwrap()
                .revision,
        )
        .unwrap()
        .session;
    assert!(service
        .claim_response(&command, &protocol, &live, &frame)
        .is_err());
    let recovery_id = id();
    let repaired = recover_fenced_requests(&f.store, &fresh, request.dispatch_id, &recovery_id)
        .unwrap()
        .unwrap();
    assert_tool_original_ownership(
        &f.store,
        &format!("native.tool.requests.v1:{}", request.dispatch_id),
        &recovery_id,
        f.project,
        false,
    );
    assert_eq!(
        repaired.requests[&live.id()].validity,
        RequestValidity::Interrupted
    );
    assert_eq!(
        repaired.requests[&live.id()].response,
        ResponseState::Uncertain
    );
    let restarted = ToolApprovalService::new(&managed, &fresh, request.dispatch_id);
    assert!(restarted.prepare_response(&mut protocol, &live).is_err());
    assert!(restarted
        .claim_response(&id(), &protocol, &live, &frame)
        .is_err());
}

#[test]
fn observed_request_bound_and_elapsed_deadline_cannot_be_reset_by_reinspection() {
    let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new_tool_scoped(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, _) = synthetic_command(&f, workspace.root(), "hang");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (protocol, approval) = pending(&f, &p, &managed, &request);
    let service = ToolApprovalService::new(&managed, &f.session, request.dispatch_id);
    assert!(service
        .inspect(&protocol, &approval, Duration::ZERO)
        .is_err());
    let live = service
        .inspect(&protocol, &approval, Duration::from_millis(150))
        .unwrap();
    service.observe(&id(), &protocol, &live).unwrap();
    let replacement = service
        .inspect(&protocol, &approval, Duration::from_secs(60))
        .unwrap();
    assert!(service.observe(&id(), &protocol, &replacement).is_err());
    std::thread::sleep(Duration::from_millis(160));
    assert!(service
        .decide(
            &id(),
            1,
            &Actor::User,
            &protocol,
            &live,
            live.identity_digest(),
            ToolDecision::Deny
        )
        .is_err());
    assert!(service
        .decide(
            &id(),
            1,
            &Actor::User,
            &protocol,
            &replacement,
            replacement.identity_digest(),
            ToolDecision::Deny
        )
        .is_err());
    assert_eq!(service.snapshot().unwrap().unwrap().revision, 1);
}

#[test]
fn actual_pipe_approve_and_deny_use_committed_outbox_guard_and_separate_receipts() {
    for choice in [ToolDecision::ApproveOnce, ToolDecision::Deny] {
        let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
        let h = ManagedHarness::new_tool_scoped(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let (command, policy, _) = synthetic_command(&f, workspace.root(), "approval_transport");
        let p = h.run_with_launch(&workspace, &command, &policy);
        // Establish the exact user scope and ceiling before the native runtime
        // and its original approval deadline start.
        if choice == ToolDecision::ApproveOnce {
            qualify(&f, &p, "echo synthetic approval", 0);
        }
        let managed = h.wrapper(&workspace);
        let request = f.request(&p);
        let (mut transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
        let admitted = managed.admit(&f.session, &request, &frame).unwrap();
        managed
            .submit_once(&f.session, admitted.permit.unwrap(), &frame, |_| {
                transport
                    .queue_turn(&frame)
                    .map_err(|e| Error::InvalidState(e.to_string()))
            })
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut pending = None;
        while pending.is_none() {
            transport
                .write_next_chunk(|_| {
                    managed
                        .claimed_write_guard(&f.session, request.dispatch_id)
                        .map_err(|_| TransportError::AuthorityRevoked)
                })
                .unwrap();
            for event in transport.poll() {
                if let TransportEvent::Session {
                    event: SessionEvent::ApprovalRequested(request),
                    ..
                } = event
                {
                    pending = Some(request);
                }
            }
            assert!(Instant::now() < deadline);
        }
        let service = ToolApprovalService::new(&managed, &f.session, request.dispatch_id);
        let approval = pending.unwrap();
        let live = service
            .inspect(codex(&mut transport), &approval, Duration::from_secs(4))
            .unwrap();
        service
            .observe(&id(), codex(&mut transport), &live)
            .unwrap();
        service
            .decide(
                &id(),
                1,
                &Actor::User,
                codex(&mut transport),
                &live,
                live.identity_digest(),
                choice,
            )
            .unwrap();
        let reply = service
            .prepare_response(codex(&mut transport), &live)
            .unwrap();
        let mut claim = service
            .claim_response(&id(), codex(&mut transport), &live, &reply)
            .unwrap()
            .unwrap();
        let mut queued = false;
        let mut wrote = false;
        let mut resolved = false;
        assert!(!workspace.root().join("approval-replies.jsonl").exists());
        while !(wrote && resolved) {
            if !queued {
                queued = service
                    .queue_response(&live, &mut claim, &reply, &mut transport)
                    .unwrap();
            }
            transport
                .write_next_chunk(|chunk| {
                    if chunk.operation() == OutboundOperation::ApprovalReply {
                        service
                            .write_guard(&live, &claim, chunk)
                            .map_err(|_| TransportError::AuthorityRevoked)
                    } else {
                        managed
                            .claimed_write_guard(&f.session, request.dispatch_id)
                            .map_err(|_| TransportError::AuthorityRevoked)
                    }
                })
                .unwrap();
            for event in transport.poll() {
                match event {
                    TransportEvent::FrameWritten(mut written)
                        if written.operation == OutboundOperation::ApprovalReply =>
                    {
                        let actual_count = written.byte_count;
                        written.byte_count = actual_count - 1;
                        assert!(service
                            .record_written(&id(), &live, &claim, &written)
                            .is_err());
                        written.byte_count = actual_count;
                        if choice == ToolDecision::ApproveOnce {
                            change_scope(&f, true);
                        }
                        // Original authenticated receipt remains a written fact after scope revoke.
                        service
                            .record_written(&id(), &live, &claim, &written)
                            .unwrap();
                        wrote = true;
                    }
                    TransportEvent::Session {
                        event:
                            SessionEvent::ApprovalResolved {
                                binding,
                                request_id,
                            },
                        ..
                    } => {
                        service
                            .record_resolved(&id(), &live, &binding, &request_id)
                            .unwrap();
                        resolved = true;
                    }
                    TransportEvent::Fault(e) => panic!("{e:?}"),
                    _ => {}
                }
            }
            assert!(Instant::now() < deadline);
        }
        let snapshot = service.snapshot().unwrap().unwrap();
        let record = &snapshot.requests[&live.id()];
        assert_eq!(record.response, ResponseState::Written);
        assert!(record.written.is_some() && record.native_resolved);
        assert_eq!(record.validity, RequestValidity::Invalidated);
        assert!(service
            .queue_response(&live, &mut claim, &reply, &mut transport)
            .is_err());
        assert_eq!(
            fs::read_to_string(workspace.root().join("approval-replies.jsonl"))
                .unwrap()
                .lines()
                .count(),
            1
        );
        assert_eq!(
            workspace.root().join("approval-tool-effect").exists(),
            choice == ToolDecision::ApproveOnce
        );
        assert_eq!(
            super::native_dispatch::delivery(&f, &p).record.state,
            ContextDeliveryState::Queued
        );
        if choice == ToolDecision::ApproveOnce {
            // The final current read needs this Store's proof after the revoke.
            // All original live transport/effect assertions above must pass first.
            inspect_after_independent_fixture_write(&f);
        }
        assert_eq!(f.admission().snapshot().unwrap().attempts.len(), 1);
    }
}

#[cfg(feature = "fixture-dispatch")]
#[test]
fn committed_claim_with_lost_ack_never_returns_a_replacement_permit() {
    let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new_tool_scoped(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, _) = synthetic_command(&f, workspace.root(), "hang");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (mut protocol, approval) = pending(&f, &p, &managed, &request);
    let service = ToolApprovalService::new(&managed, &f.session, request.dispatch_id);
    let live = service
        .inspect(&protocol, &approval, Duration::from_secs(20))
        .unwrap();
    service.observe(&id(), &protocol, &live).unwrap();
    service
        .decide(
            &id(),
            1,
            &Actor::User,
            &protocol,
            &live,
            live.identity_digest(),
            ToolDecision::Deny,
        )
        .unwrap();
    let frame = service.prepare_response(&mut protocol, &live).unwrap();
    let command = id();
    assert!(service
        .claim_response_with_ack_observer(&command, &protocol, &live, &frame, || Err(
            Error::Persistence("Synthetic lost commit ACK".into())
        ))
        .is_err());
    assert_eq!(
        service.snapshot().unwrap().unwrap().requests[&live.id()].response,
        ResponseState::Claimed
    );
    assert!(service
        .claim_response(&command, &protocol, &live, &frame)
        .unwrap()
        .is_none());
    assert!(service
        .claim_response(&id(), &protocol, &live, &frame)
        .is_err());
    assert!(service.prepare_response(&mut protocol, &live).is_err());
}

#[test]
fn approval_projection_revision_dispatch_and_admission_tampering_fail_closed() {
    for field in ["revision", "dispatch", "context"] {
        let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
        let h = ManagedHarness::new_tool_scoped(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let (command, policy, _) = synthetic_command(&f, workspace.root(), "hang");
        let p = h.run_with_launch(&workspace, &command, &policy);
        let managed = h.wrapper(&workspace);
        let request = f.request(&p);
        let (protocol, approval) = pending(&f, &p, &managed, &request);
        let service = ToolApprovalService::new(&managed, &f.session, request.dispatch_id);
        let live = service
            .inspect(&protocol, &approval, Duration::from_secs(20))
            .unwrap();
        let observed = service.observe(&id(), &protocol, &live).unwrap();
        let mut corrupted = serde_json::to_value(observed).unwrap();
        corrupted["revision"] = json!(2);
        match field {
            "revision" => corrupted["revision"] = json!(77),
            "dispatch" => corrupted["attempt"]["dispatchId"] = json!(Uuid::new_v4()),
            "context" => corrupted["attempt"]["contextHash"] = json!("f".repeat(64)),
            _ => unreachable!(),
        }
        f.store
            .commit(
                &format!("native.tool.requests.v1:{}", request.dispatch_id),
                1,
                &id(),
                &corrupted,
                &[],
            )
            .unwrap();
        assert!(
            service
                .decide(
                    &id(),
                    2,
                    &Actor::User,
                    &protocol,
                    &live,
                    live.identity_digest(),
                    ToolDecision::Deny
                )
                .is_err(),
            "{field}"
        );
    }
}

#[test]
fn qualified_policy_revocation_after_queue_blocks_actual_reply_write_and_preserves_uncertainty() {
    let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new_tool_scoped(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, _) = synthetic_command(&f, workspace.root(), "approval_transport");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (mut transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
    let admitted = managed.admit(&f.session, &request, &frame).unwrap();
    managed
        .submit_once(&f.session, admitted.permit.unwrap(), &frame, |_| {
            transport
                .queue_turn(&frame)
                .map_err(|e| Error::InvalidState(e.to_string()))
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut approval = None;
    while approval.is_none() {
        transport
            .write_next_chunk(|_| {
                managed
                    .claimed_write_guard(&f.session, request.dispatch_id)
                    .map_err(|_| TransportError::AuthorityRevoked)
            })
            .unwrap();
        for event in transport.poll() {
            if let TransportEvent::Session {
                event: SessionEvent::ApprovalRequested(request),
                ..
            } = event
            {
                approval = Some(request);
            }
        }
        assert!(Instant::now() < deadline);
    }
    qualify(&f, &p, "echo synthetic approval", 0);
    let service = ToolApprovalService::new(&managed, &f.session, request.dispatch_id);
    let live = service
        .inspect(
            codex(&mut transport),
            &approval.unwrap(),
            Duration::from_secs(4),
        )
        .unwrap();
    service
        .observe(&id(), codex(&mut transport), &live)
        .unwrap();
    service
        .decide(
            &id(),
            1,
            &Actor::User,
            codex(&mut transport),
            &live,
            live.identity_digest(),
            ToolDecision::ApproveOnce,
        )
        .unwrap();
    let reply = service
        .prepare_response(codex(&mut transport), &live)
        .unwrap();
    let mut claim = service
        .claim_response(&id(), codex(&mut transport), &live, &reply)
        .unwrap()
        .unwrap();
    while !service
        .queue_response(&live, &mut claim, &reply, &mut transport)
        .unwrap()
    {
        transport.poll();
        assert!(Instant::now() < deadline);
    }
    qualify(&f, &p, "a replacement ceiling", 1);
    assert_eq!(
        transport.write_next_chunk(|chunk| service
            .write_guard(&live, &claim, chunk)
            .map_err(|_| TransportError::AuthorityRevoked)),
        Err(TransportError::AuthorityRevoked)
    );
    let stopped = service.invalidate(&id(), &live, false).unwrap();
    assert_eq!(
        stopped.requests[&live.id()].response,
        ResponseState::Uncertain
    );
    assert!(stopped.requests[&live.id()].written.is_none());
    while Instant::now() < deadline {
        if transport
            .poll()
            .iter()
            .any(|e| matches!(e, TransportEvent::Terminal(_)))
        {
            break;
        }
    }
    assert!(!workspace.root().join("approval-replies.jsonl").exists());
    assert!(!workspace.root().join("approval-tool-effect").exists());
}

/// Opt-in real desktop metadata/journal fixture. Native profiles and mounted
/// backends remain explicitly synthetic; no scope proof or owner is fabricated.
pub(super) fn scoped_fixture(exposure: ChargeExposure, capacity: u32) -> Fixture {
    use codeswitch_orchestrator::plan_desktop::*;
    let mut f = Fixture::new(exposure, capacity);
    let service = CoordinatorService::new(Store::open(f.path(), &KEY).unwrap());
    let source = f.directory.path().join("scope-source");
    git2::Repository::init(&source).unwrap();
    fs::write(source.join("fixture.txt"), "selected synthetic baseline\n").unwrap();
    let state = service
        .execute(codeswitch_orchestrator::Command {
            command_id: id(),
            expected_revision: 0,
            actor: Actor::User,
            operation: codeswitch_orchestrator::Operation::CreateProject {
                name: "Tool scope fixture".into(),
                root_path: source.to_str().unwrap().into(),
            },
        })
        .unwrap();
    let project = Uuid::parse_str(&state.project.unwrap().id).unwrap();
    let created = service
        .create_production_team(
            &f.session,
            &CreateProductionTeamRequest {
                command_id: id(),
                expected_project_id: project,
                expected_selection_revision: 0,
                objective: "Explicit User scope fixture".into(),
                supervisor_provider: ProviderKind::Codex,
            },
        )
        .unwrap();
    let selection = created.selection.unwrap();
    let team = created.team.unwrap();
    let selected = ProductionSelectionRequest {
        expected_project_id: project,
        expected_selection_revision: selection.revision,
        expected_team_id: team.team_id,
    };
    let draft = service
        .save_production_draft(
            &f.session,
            &SaveProductionDraftRequest {
                command_id: id(),
                selection: selected.clone(),
                expected_revision: team.revision,
                expected_draft_revision: team.draft_revision,
                workers: ["Server worker", "Client worker"]
                    .into_iter()
                    .map(|title| UserAuthoredWorker {
                        provider: ProviderKind::Codex,
                        title: title.into(),
                        scope: vec!["fixture.txt".into()],
                        deliverables: vec!["Implementation".into()],
                        acceptance_checks: vec!["Synthetic check".into()],
                        depends_on: vec![],
                    })
                    .collect(),
            },
        )
        .unwrap()
        .team
        .unwrap();
    let proposed = draft.draft.unwrap();
    service
        .approve_production_plan(
            &f.session,
            &ApproveProductionPlanRequest {
                command_id: id(),
                selection: selected,
                expected_revision: draft.revision,
                draft_revision: proposed.revision,
                content_hash: proposed.content_hash,
            },
        )
        .unwrap();
    // The independent setup service published the real project/team/plan.
    // This retained Store must inspect that source before new policy work.
    drop(service);
    assert!(f.admission().snapshot().is_err());
    provider_fixture::warm_store(&f.store);
    let mut policy = f.admission().snapshot().unwrap().policies[&f.project].clone();
    f.project = project;
    f.conversation = selection.conversation_id;
    f.team = team.team_id;
    f.supervisor = team.supervisor_id;
    policy.project_id = project;
    policy.revision = 1;
    f.setting(AdmissionSetting::SetProjectPolicy(policy));
    f
}
pub(super) fn scope_job(
    f: &Fixture,
    root: &std::path::Path,
) -> (
    codeswitch_orchestrator::workspace_jobs::WorkspacePreparationView,
    codeswitch_workspace::Snapshot,
) {
    use codeswitch_orchestrator::{
        capture_desktop::CaptureProjectBaselineRequest, plan_desktop::ProductionSelectionRequest,
        workspace_jobs::PrepareAssignmentWorkspaceRequest,
    };
    let service = CoordinatorService::new(Store::open(f.path(), &KEY).unwrap());
    let blobs =
        codeswitch_storage::BlobStore::open(f.directory.path().join("scope-blobs"), &KEY).unwrap();
    let published = service
        .prepare_project_baseline(
            &f.session,
            &CaptureProjectBaselineRequest {
                command_id: id(),
                expected_project_id: f.project,
                expected_selection_revision: 0,
                selected_paths: vec!["fixture.txt".into()],
            },
        )
        .unwrap()
        .publish(&blobs)
        .unwrap();
    let captured = published.record().open(&blobs).unwrap();
    service
        .commit_project_baseline(&f.session, &published, f.project)
        .unwrap();
    let approved = f.approved().approved.unwrap();
    let assignment = &approved.assignments[0];
    let job = service
        .assignment_workspaces()
        .create(
            &f.session,
            &PrepareAssignmentWorkspaceRequest {
                command_id: id(),
                selection: ProductionSelectionRequest {
                    expected_project_id: f.project,
                    expected_selection_revision: 1,
                    expected_team_id: f.team,
                },
                approved_plan_revision: approved.revision,
                approved_plan_hash: approved.content_hash.clone(),
                assignment_id: assignment.id,
                assignment_generation: assignment.generation,
                expected_capture_selection_revision: 1,
                expected_revision: 0,
            },
            root,
        )
        .unwrap();
    // Baseline and assignment setup used another connection. Finish genuine
    // current inspection before the caller creates its native profile/attempt.
    drop(service);
    assert!(f.admission().snapshot().is_err());
    provider_fixture::warm_store(&f.store);
    (job, captured)
}
// A newly opened fixture service must establish its own current proofs before
// a positive scope context/write. No old owner or historical receipt supplies it.
fn inspect_positive_scope_context(f: &Fixture, service: &CoordinatorService) {
    assert!(service.connections().is_err());
    super::census_allowance::warm_provider_for_fixture(service, &f.session, &f.path(), &KEY);
    super::census_allowance::warm_admission_for_fixture(service, &f.session, &f.path(), &KEY);
}

// Independent fixture mutations invalidate this Store's private current proof.
// Recover through the genuine bounded inspection, preserving the live approval.
fn inspect_after_independent_fixture_write(f: &Fixture) {
    inspect_after_independent_fixture_write_with_timing(f, None);
}
fn inspect_after_independent_fixture_write_with_timing(
    f: &Fixture,
    reports: Option<&mut [Option<super::census_allowance::FixtureCensusTiming>; 2]>,
) {
    for selection in [
        codeswitch_storage::NativeNamespaceSelection::ProviderConnections,
        codeswitch_storage::NativeNamespaceSelection::Admission,
    ] {
        assert!(matches!(
            f.store.read_native_namespace_current(selection),
            Err(codeswitch_storage::Error::RequestClaimArchiveUnavailable)
        ));
    }
    let _ = super::census_allowance::warm_provider_admission_for_fixture(
        &f.store,
        &f.path(),
        &KEY,
        reports,
    );
}

// This larger fixture uses the same actual Disconnect and current-proof work
// as Fixture::disconnect, with an explicit finite effort allowance. Other
// fixtures retain the default helpers and their original bounds.
fn disconnect_with_fixture_allowance(f: &Fixture) {
    let coordinator = CoordinatorService::new(Store::open(f.path(), &KEY).unwrap());
    super::census_allowance::warm_provider_for_fixture(&coordinator, &f.session, &f.path(), &KEY);
    coordinator
        .update_connection(
            &ConnectionCommand {
                command_id: id(),
                expected_revision: coordinator.connections().unwrap().revision,
                actor: Actor::User,
                operation: ConnectionOperation::Disconnect {
                    provider: ProviderKind::Codex,
                },
            },
            None,
        )
        .unwrap();
    let _ = super::census_allowance::warm_store_for_fixture(&f.store, &f.path(), &KEY);
}

pub(super) fn save_scope(
    f: &Fixture,
    files: bool,
) -> codeswitch_orchestrator::worker_tool_scope::WorkerToolScopeReceipt {
    use codeswitch_orchestrator::worker_tool_scope::*;
    let service = CoordinatorService::new(Store::open(f.path(), &KEY).unwrap());
    let jobs = service.assignment_workspaces().list(&f.session).unwrap();
    let job = jobs.iter().find(|j| j.project_id == f.project).unwrap();
    if let Some(old) = service
        .worker_tool_scope()
        .current(&f.session, job.job_id)
        .unwrap()
    {
        return old;
    }
    // This newly opened service has no current Provider/Admission proof. Read
    // genuine bounded originals before the first positive scope context only;
    // historical receipt recovery and later revocation/drift stay unchanged.
    inspect_positive_scope_context(f, &service);
    let context = service
        .worker_tool_scope()
        .context(
            &f.session,
            &WorkerToolScopeContextRequest {
                job_id: job.job_id,
                expected_job_revision: job.revision,
            },
        )
        .unwrap();
    let receipt = service
        .worker_tool_scope()
        .set_user(
            &f.session,
            &SetWorkerToolScope {
                command_id: Uuid::new_v4(),
                binding: context.binding.unwrap(),
                expected_revision: 0,
                operation: WorkerToolScopeOperation::Set {
                    rules: WorkerToolScopeRules {
                        commands: Some(WorkspaceCommandCapability {
                            max_command_bytes: 32768,
                        }),
                        file_changes: files.then(|| WorkspaceFileCapability {
                            allowed: [
                                FileMutation::Add,
                                FileMutation::Update,
                                FileMutation::Delete,
                            ]
                            .into_iter()
                            .collect(),
                            max_files: 32,
                            max_total_diff_bytes: 32768,
                        }),
                    },
                },
            },
        )
        .unwrap();
    // Only this first explicit scope publication is setup for later positive
    // qualification. The separate change_scope revocation/drift helper never
    // refreshes the original Store's proof.
    drop(service);
    assert!(f.admission().snapshot().is_err());
    let _ = super::census_allowance::warm_store_for_fixture(&f.store, &f.path(), &KEY);
    receipt
}
fn change_scope(
    f: &Fixture,
    revoke: bool,
) -> codeswitch_orchestrator::worker_tool_scope::WorkerToolScopeReceipt {
    use codeswitch_orchestrator::worker_tool_scope::*;
    let service = CoordinatorService::new(Store::open(f.path(), &KEY).unwrap());
    let job = service
        .assignment_workspaces()
        .list(&f.session)
        .unwrap()
        .into_iter()
        .find(|j| j.project_id == f.project)
        .unwrap();
    let old = service
        .worker_tool_scope()
        .current(&f.session, job.job_id)
        .unwrap()
        .unwrap();
    let binding = if revoke {
        old.record.request.binding.clone()
    } else {
        // Positive replacement requires this new Store's real current proof.
        // Revocation still uses only the saved original binding above.
        inspect_positive_scope_context(f, &service);
        service
            .worker_tool_scope()
            .context(
                &f.session,
                &WorkerToolScopeContextRequest {
                    job_id: job.job_id,
                    expected_job_revision: job.revision,
                },
            )
            .unwrap()
            .binding
            .unwrap()
    };
    service
        .worker_tool_scope()
        .set_user(
            &f.session,
            &SetWorkerToolScope {
                command_id: Uuid::new_v4(),
                binding,
                expected_revision: old.record.revision,
                operation: if revoke {
                    WorkerToolScopeOperation::Revoke
                } else {
                    old.record.request.operation.clone()
                },
            },
        )
        .unwrap()
}
#[test]
fn qualified_exact_effect_without_real_user_scope_cannot_approve_once() {
    let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new_tool_scoped(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, _) = synthetic_command(&f, workspace.root(), "hang");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (protocol, approval) = pending(&f, &p, &managed, &request);
    record_qualified_policy(
        &f.store,
        &f.session,
        &id(),
        0,
        QualifiedToolPolicyObservation::observed(
            f.project,
            p.profile_id,
            &p.protocol_profile,
            f.policy_revision(),
            &[ToolEffect::Command {
                command: "echo synthetic approval".into(),
                cwd: p.protocol_profile.cwd().to_str().unwrap().into(),
            }],
            Uuid::new_v4(),
            now() + 30_000,
        )
        .unwrap(),
    )
    .unwrap();
    let service = ToolApprovalService::new(&managed, &f.session, request.dispatch_id);
    let live = service
        .inspect(&protocol, &approval, Duration::from_secs(20))
        .unwrap();
    let observed = service.observe(&id(), &protocol, &live).unwrap();
    assert!(!service.approve_once_available(&protocol, &live).unwrap());
    assert!(service
        .decide(
            &id(),
            observed.revision,
            &Actor::User,
            &protocol,
            &live,
            live.identity_digest(),
            ToolDecision::ApproveOnce
        )
        .is_err());
    assert!(service.snapshot().unwrap().unwrap().requests[&live.id()]
        .decision
        .is_none());
    // This is the real User mutation API. It creates policy, not a profile or a callback.
    save_scope(&f, true);
    assert!(service.approve_once_available(&protocol, &live).unwrap());
}
#[test]
fn replacement_and_revoke_fence_decision_prepare_and_claim_without_rebinding_old_intent() {
    for revoke in [false, true] {
        for boundary in ["decision", "prepare", "claim"] {
            if boundary == "decision" && !revoke {
                continue;
            }
            let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
            let h = ManagedHarness::new_tool_scoped(&f);
            let volume = h.volume();
            let workspace = h.prepare(&volume);
            let (command, policy, _) = synthetic_command(&f, workspace.root(), "hang");
            let p = h.run_with_launch(&workspace, &command, &policy);
            let managed = h.wrapper(&workspace);
            let request = f.request(&p);
            let (mut protocol, approval) = pending(&f, &p, &managed, &request);
            qualify(&f, &p, "echo synthetic approval", 0);
            let service = ToolApprovalService::new(&managed, &f.session, request.dispatch_id);
            let live = service
                .inspect(&protocol, &approval, Duration::from_secs(20))
                .unwrap();
            let observed = service.observe(&id(), &protocol, &live).unwrap();
            if boundary == "decision" {
                change_scope(&f, true);
                assert!(service
                    .decide(
                        &id(),
                        observed.revision,
                        &Actor::User,
                        &protocol,
                        &live,
                        live.identity_digest(),
                        ToolDecision::ApproveOnce
                    )
                    .is_err());
                continue;
            }
            let decision_id = id();
            let decision = service
                .decide(
                    &decision_id,
                    observed.revision,
                    &Actor::User,
                    &protocol,
                    &live,
                    live.identity_digest(),
                    ToolDecision::ApproveOnce,
                )
                .unwrap();
            let pin = decision.requests[&live.id()]
                .user_scope
                .as_ref()
                .unwrap()
                .clone();
            let frame = (boundary == "claim")
                .then(|| service.prepare_response(&mut protocol, &live).unwrap());
            let original = f
                .store
                .read_native_tool_request_original(request.dispatch_id, &decision_id)
                .unwrap()
                .unwrap();
            let next = change_scope(&f, revoke);
            assert!(next.record.revision > pin.revision);
            // Scope drift leaves this Store's current proof stale. Historical
            // recovery must not refresh it or issue a second decision/claim.
            let stale_admission = || {
                assert!(matches!(
                    f.store.read_native_namespace_current(
                        codeswitch_storage::NativeNamespaceSelection::Admission
                    ),
                    Err(codeswitch_storage::Error::RequestClaimArchiveUnavailable)
                ));
            };
            stale_admission();
            let database = rusqlite::Connection::open_with_flags(
                f.path(),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .unwrap();
            let encoded: String = KEY.iter().map(|byte| format!("{byte:02x}")).collect();
            database
                .pragma_update(None, "key", format!("x'{encoded}'"))
                .unwrap();
            let counts = || {
                database
                    .query_row(
                        "SELECT (SELECT COUNT(*) FROM commands), \
                         (SELECT COUNT(*) FROM events), (SELECT COUNT(*) FROM outbox)",
                        [],
                        |row| {
                            Ok((
                                row.get::<_, u64>(0)?,
                                row.get::<_, u64>(1)?,
                                row.get::<_, u64>(2)?,
                            ))
                        },
                    )
                    .unwrap()
            };
            let before = counts();
            let refused_claim = id();
            if let Some(frame) = frame {
                assert!(service
                    .claim_response(&refused_claim, &protocol, &live, &frame)
                    .is_err());
            } else {
                assert!(service.prepare_response(&mut protocol, &live).is_err());
            }
            // This is the same historical entry point used by the retained
            // native broker before its live-operation checks. It returns only
            // the exact original snapshot, never response authority.
            let old = service
                .decision_receipt(
                    &decision_id,
                    observed.revision,
                    &live,
                    live.identity_digest(),
                    ToolDecision::ApproveOnce,
                )
                .unwrap()
                .unwrap();
            assert_eq!(
                serde_json::to_value(old).unwrap(),
                serde_json::to_value(&decision).unwrap()
            );
            assert_eq!(
                service.snapshot().unwrap().unwrap().requests[&live.id()]
                    .user_scope
                    .as_ref(),
                Some(&pin)
            );
            assert_eq!(
                f.store
                    .read_native_tool_request_original(request.dispatch_id, &decision_id)
                    .unwrap()
                    .unwrap(),
                original
            );
            assert!(f
                .store
                .read_native_tool_request_original(request.dispatch_id, &refused_claim)
                .unwrap()
                .is_none());
            let retained = service.snapshot().unwrap().unwrap();
            assert_eq!(
                retained.requests[&live.id()].response,
                ResponseState::Intent
            );
            assert!(retained.requests[&live.id()].claim_id.is_none());
            let wrong_dispatch = ToolApprovalService::new(&managed, &f.session, Uuid::new_v4());
            assert!(wrong_dispatch
                .decision_receipt(
                    &decision_id,
                    observed.revision,
                    &live,
                    live.identity_digest(),
                    ToolDecision::ApproveOnce,
                )
                .is_err());
            let changed_identity = if live.identity_digest() == "f".repeat(64) {
                "e".repeat(64)
            } else {
                "f".repeat(64)
            };
            for (revision, identity, choice) in [
                (
                    observed.revision,
                    changed_identity.as_str(),
                    ToolDecision::ApproveOnce,
                ),
                (
                    observed.revision + 1,
                    live.identity_digest(),
                    ToolDecision::ApproveOnce,
                ),
                (
                    observed.revision,
                    live.identity_digest(),
                    ToolDecision::Deny,
                ),
            ] {
                assert!(service
                    .decision_receipt(&decision_id, revision, &live, identity, choice)
                    .is_err());
            }
            stale_admission();
            assert_eq!(counts(), before);

            // A real Core replacement is a separate, intentional fixture write.
            // Neither the old fenced session nor the new session can recover
            // this decision as their own. Both negative reads must be read-only.
            let fresh = ExecutionAuthority::new(&f.store)
                .begin_core(
                    &id(),
                    ExecutionAuthority::new(&f.store)
                        .snapshot()
                        .unwrap()
                        .revision,
                )
                .unwrap()
                .session;
            let after_core_write = counts();
            assert!(service
                .decision_receipt(
                    &decision_id,
                    observed.revision,
                    &live,
                    live.identity_digest(),
                    ToolDecision::ApproveOnce,
                )
                .is_err());
            let restarted = ToolApprovalService::new(&managed, &fresh, request.dispatch_id);
            assert!(restarted
                .decision_receipt(
                    &decision_id,
                    observed.revision,
                    &live,
                    live.identity_digest(),
                    ToolDecision::ApproveOnce,
                )
                .is_err());
            assert_eq!(counts(), after_core_write);
        }
    }
}
#[test]
fn desktop_navigation_and_conversation_rename_do_not_revoke_original_worker_scope() {
    use codeswitch_orchestrator::{conversations::*, service::projects::*};
    let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new_tool_scoped(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, _) = synthetic_command(&f, workspace.root(), "hang");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (mut protocol, approval) = pending(&f, &p, &managed, &request);
    qualify(&f, &p, "echo synthetic approval", 0);
    let service = ToolApprovalService::new(&managed, &f.session, request.dispatch_id);
    // The synthetic pending callback has a real original approval deadline,
    // but no NativeTransport runtime. Fixed metadata is emitted only after
    // live work or on unwind, never between pages or ordinary UI operations.
    struct NavigationTrace {
        started: Instant,
        deadline_ms: Option<u64>,
        entries: [Option<(&'static str, u128, Option<u64>)>; 32],
        used: usize,
        censuses: [[Option<super::census_allowance::FixtureCensusTiming>; 2]; 2],
    }
    impl NavigationTrace {
        fn mark(&mut self, stage: &'static str) {
            self.entries[self.used] = Some((
                stage,
                self.started.elapsed().as_micros(),
                // This is only the original wall-clock deadline component,
                // not remaining monotonic approval time or runner lifetime.
                self.deadline_ms
                    .map(|deadline| deadline.saturating_sub(now())),
            ));
            self.used += 1;
        }
    }
    impl Drop for NavigationTrace {
        fn drop(&mut self) {
            for (stage, elapsed_us, wall_remaining_ms) in self.entries.iter().flatten() {
                eprintln!(
                    "navigation-approval phase={stage} elapsed_us={elapsed_us} original_wall_remaining_ms={wall_remaining_ms:?}"
                );
            }
            for (index, reports) in self.censuses.iter().enumerate() {
                for report in reports.iter().flatten() {
                    report.emit(index + 1);
                }
            }
        }
    }
    let mut trace = NavigationTrace {
        started: Instant::now(),
        deadline_ms: None,
        entries: [None; 32],
        used: 0,
        censuses: [[None, None], [None, None]],
    };
    trace.mark("inspect-start");
    let live = service
        .inspect(&protocol, &approval, Duration::from_secs(20))
        .unwrap();
    trace.deadline_ms = Some(live.deadline_ms());
    trace.mark("inspect-complete");
    let observed = service.observe(&id(), &protocol, &live).unwrap();
    trace.mark("observation-complete");
    let coordinator = CoordinatorService::new(Store::open(f.path(), &KEY).unwrap());
    trace.mark("coordinator-open-complete");
    let project = coordinator.project_catalog(&f.session).unwrap();
    trace.mark("first-project-catalog-complete");
    let conversations = coordinator
        .conversation_catalog(
            &f.session,
            &ConversationListRequest {
                expected_project_id: f.project,
                expected_project_revision: project.project_revision,
            },
        )
        .unwrap();
    trace.mark("conversation-catalog-complete");
    coordinator
        .change_conversation(
            &f.session,
            &ConversationRequest {
                command_id: id(),
                expected_project_id: f.project,
                expected_project_revision: project.project_revision,
                expected_catalog_revision: conversations.revision,
                expected_selection_revision: conversations.selection_revision,
                expected_conversation_id: Some(f.conversation),
                operation: ConversationOperation::Rename {
                    conversation_id: f.conversation,
                    title: "Renamed while original worker waits".into(),
                },
            },
        )
        .unwrap();
    trace.mark("rename-complete");
    trace.mark("first-refresh-start");
    inspect_after_independent_fixture_write_with_timing(&f, Some(&mut trace.censuses[0]));
    trace.mark("first-refresh-complete");
    trace.mark("first-availability-start");
    assert!(service.approve_once_available(&protocol, &live).unwrap());
    trace.mark("first-availability-complete");
    let other = f.directory.path().join("another-project");
    trace.mark("repository-init-start");
    git2::Repository::init(&other).unwrap();
    trace.mark("repository-init-complete");
    let catalog = coordinator.project_catalog(&f.session).unwrap();
    trace.mark("second-project-catalog-complete");
    trace.mark("project-open-start");
    coordinator
        .open_project_fixture(
            &f.session,
            &OpenProjectRequest {
                command_id: id(),
                expected_project_id: Some(f.project),
                expected_project_revision: catalog.project_revision,
                expected_catalog_revision: catalog.revision,
                operation: ProjectOpenOperation::Register {
                    name: "Other selected project".into(),
                    root_path: other.to_str().unwrap().into(),
                },
            },
        )
        .unwrap();
    trace.mark("project-open-complete");
    trace.mark("second-refresh-start");
    inspect_after_independent_fixture_write_with_timing(&f, Some(&mut trace.censuses[1]));
    trace.mark("second-refresh-complete");
    trace.mark("second-availability-start");
    assert!(service.approve_once_available(&protocol, &live).unwrap());
    trace.mark("second-availability-complete");
    trace.mark("decision-start");
    service
        .decide(
            &id(),
            observed.revision,
            &Actor::User,
            &protocol,
            &live,
            live.identity_digest(),
            ToolDecision::ApproveOnce,
        )
        .unwrap();
    trace.mark("decision-complete");
    trace.mark("prepare-response-start");
    assert!(service.prepare_response(&mut protocol, &live).is_ok());
    trace.mark("prepare-response-complete");
    trace.mark("stop-start");
    f.plan(PlanOperation::Stop);
    trace.mark("stop-complete");
    trace.mark("post-stop-availability-start");
    assert!(service.approve_once_available(&protocol, &live).is_err());
    trace.mark("post-stop-availability-complete");
}

#[test]
fn user_scope_revocation_blocks_actual_queue_and_preserves_unknown_reply() {
    let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new_tool_scoped(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, _) = synthetic_command(&f, workspace.root(), "approval_transport");
    let p = h.run_with_launch(&workspace, &command, &policy);
    // Fixed metadata only. Emit after the live work or during failure unwind,
    // so diagnostic output cannot stall the original transport heartbeat.
    struct PhaseTrace {
        started: Instant,
        entries: [Option<(&'static str, u128, Option<u128>)>; 16],
        used: usize,
    }
    impl PhaseTrace {
        fn mark(&mut self, stage: &'static str, transport: Option<&NativeTransport>) {
            self.entries[self.used] = Some((
                stage,
                self.started.elapsed().as_millis(),
                transport.map(|value| value.remaining_runtime().as_millis()),
            ));
            self.used += 1;
        }
    }
    impl Drop for PhaseTrace {
        fn drop(&mut self) {
            for (stage, elapsed_ms, runtime_remaining_ms) in self.entries.iter().flatten() {
                eprintln!(
                    "queue-revocation phase={stage} elapsed_ms={elapsed_ms} runtime_remaining_ms={runtime_remaining_ms:?}"
                );
            }
        }
    }
    let mut trace = PhaseTrace {
        started: Instant::now(),
        entries: [None; 16],
        used: 0,
    };
    trace.mark("qualification-start", None);
    // The same independent scope/ceiling prerequisite belongs before launch;
    // it must not consume the original runner lifetime or starve heartbeats.
    qualify(&f, &p, "echo synthetic approval", 0);
    trace.mark("qualification-complete", None);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    trace.mark("launch-start", None);
    let (mut transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
    trace.mark("launch-complete", Some(&transport));
    let admitted = managed.admit(&f.session, &request, &frame).unwrap();
    managed
        .submit_once(&f.session, admitted.permit.unwrap(), &frame, |_| {
            transport
                .queue_turn(&frame)
                .map_err(|e| Error::InvalidState(e.to_string()))
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut approval = None;
    while approval.is_none() {
        transport
            .write_next_chunk(|_| {
                managed
                    .claimed_write_guard(&f.session, request.dispatch_id)
                    .map_err(|_| TransportError::AuthorityRevoked)
            })
            .unwrap();
        for event in transport.poll() {
            if let TransportEvent::Session {
                event: SessionEvent::ApprovalRequested(request),
                ..
            } = event
            {
                approval = Some(request);
            }
        }
        assert!(Instant::now() < deadline);
    }
    trace.mark("approval-observed", Some(&transport));
    let service = ToolApprovalService::new(&managed, &f.session, request.dispatch_id);
    let live = service
        .inspect(
            codex(&mut transport),
            &approval.unwrap(),
            Duration::from_secs(4),
        )
        .unwrap();
    service
        .observe(&id(), codex(&mut transport), &live)
        .unwrap();
    trace.mark("decision-start", Some(&transport));
    service
        .decide(
            &id(),
            1,
            &Actor::User,
            codex(&mut transport),
            &live,
            live.identity_digest(),
            ToolDecision::ApproveOnce,
        )
        .unwrap();
    trace.mark("decision-complete", Some(&transport));
    let reply = service
        .prepare_response(codex(&mut transport), &live)
        .unwrap();
    trace.mark("claim-start", Some(&transport));
    let mut claim = service
        .claim_response(&id(), codex(&mut transport), &live, &reply)
        .unwrap()
        .unwrap();
    trace.mark("claim-complete", Some(&transport));
    trace.mark("revocation-start", Some(&transport));
    change_scope(&f, true);
    trace.mark("revocation-complete", Some(&transport));
    assert!(service
        .queue_response(&live, &mut claim, &reply, &mut transport)
        .is_err());
    trace.mark("cancel-start", Some(&transport));
    let cancelled = transport.cancel();
    trace.mark("cancel-returned", Some(&transport));
    cancelled.unwrap();
    let stopped = service.invalidate(&id(), &live, false).unwrap();
    assert_eq!(
        stopped.requests[&live.id()].response,
        ResponseState::Uncertain
    );
    assert!(stopped.requests[&live.id()].written.is_none());
    while Instant::now() < deadline {
        if transport
            .poll()
            .iter()
            .any(|e| matches!(e, TransportEvent::Terminal(_)))
        {
            break;
        }
    }
    assert!(!workspace.root().join("approval-replies.jsonl").exists());
    assert!(!workspace.root().join("approval-tool-effect").exists());
}

#[test]
fn user_scope_revocation_blocks_actual_write_and_preserves_unknown_reply() {
    let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new_tool_scoped(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, _) = synthetic_command(&f, workspace.root(), "approval_transport");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (mut transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
    let admitted = managed.admit(&f.session, &request, &frame).unwrap();
    managed
        .submit_once(&f.session, admitted.permit.unwrap(), &frame, |_| {
            transport
                .queue_turn(&frame)
                .map_err(|e| Error::InvalidState(e.to_string()))
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut approval = None;
    while approval.is_none() {
        transport
            .write_next_chunk(|_| {
                managed
                    .claimed_write_guard(&f.session, request.dispatch_id)
                    .map_err(|_| TransportError::AuthorityRevoked)
            })
            .unwrap();
        for event in transport.poll() {
            if let TransportEvent::Session {
                event: SessionEvent::ApprovalRequested(request),
                ..
            } = event
            {
                approval = Some(request);
            }
        }
        assert!(Instant::now() < deadline);
    }
    qualify(&f, &p, "echo synthetic approval", 0);
    let service = ToolApprovalService::new(&managed, &f.session, request.dispatch_id);
    let live = service
        .inspect(
            codex(&mut transport),
            &approval.unwrap(),
            Duration::from_secs(4),
        )
        .unwrap();
    service
        .observe(&id(), codex(&mut transport), &live)
        .unwrap();
    service
        .decide(
            &id(),
            1,
            &Actor::User,
            codex(&mut transport),
            &live,
            live.identity_digest(),
            ToolDecision::ApproveOnce,
        )
        .unwrap();
    let reply = service
        .prepare_response(codex(&mut transport), &live)
        .unwrap();
    let mut claim = service
        .claim_response(&id(), codex(&mut transport), &live, &reply)
        .unwrap()
        .unwrap();
    while !service
        .queue_response(&live, &mut claim, &reply, &mut transport)
        .unwrap()
    {
        transport.poll();
        assert!(Instant::now() < deadline);
    }
    change_scope(&f, true);
    assert_eq!(
        transport.write_next_chunk(|chunk| service
            .write_guard(&live, &claim, chunk)
            .map_err(|_| TransportError::AuthorityRevoked)),
        Err(TransportError::AuthorityRevoked)
    );
    let stopped = service.invalidate(&id(), &live, false).unwrap();
    assert_eq!(
        stopped.requests[&live.id()].response,
        ResponseState::Uncertain
    );
    assert!(stopped.requests[&live.id()].written.is_none());
    while Instant::now() < deadline {
        if transport
            .poll()
            .iter()
            .any(|e| matches!(e, TransportEvent::Terminal(_)))
        {
            break;
        }
    }
    assert!(!workspace.root().join("approval-replies.jsonl").exists());
    assert!(!workspace.root().join("approval-tool-effect").exists());
}
#[test]
fn real_user_rule_bound_intersects_even_a_qualified_exact_effect() {
    use codeswitch_orchestrator::worker_tool_scope::*;
    let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new_tool_scoped(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, _) = synthetic_command(&f, workspace.root(), "hang");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (protocol, approval) = pending(&f, &p, &managed, &request);
    qualify(&f, &p, "echo synthetic approval", 0);
    let service = ToolApprovalService::new(&managed, &f.session, request.dispatch_id);
    let live = service
        .inspect(&protocol, &approval, Duration::from_secs(20))
        .unwrap();
    let observed = service.observe(&id(), &protocol, &live).unwrap();
    assert!(service.approve_once_available(&protocol, &live).unwrap());
    let coordinator = CoordinatorService::new(Store::open(f.path(), &KEY).unwrap());
    let old = save_scope(&f, true);
    let mut narrow = old.record.request.clone();
    narrow.command_id = Uuid::new_v4();
    narrow.expected_revision = old.record.revision;
    narrow.operation = WorkerToolScopeOperation::Set {
        rules: WorkerToolScopeRules {
            commands: Some(WorkspaceCommandCapability {
                max_command_bytes: 5,
            }),
            file_changes: None,
        },
    };
    inspect_positive_scope_context(&f, &coordinator);
    coordinator
        .worker_tool_scope()
        .set_user(&f.session, &narrow)
        .unwrap();
    // Test the actual narrowed rule after authenticating the changed source,
    // rather than accepting refusal merely because the proof became stale.
    inspect_after_independent_fixture_write(&f);
    assert!(!service.approve_once_available(&protocol, &live).unwrap());
    assert!(service
        .decide(
            &id(),
            observed.revision,
            &Actor::User,
            &protocol,
            &live,
            live.identity_digest(),
            ToolDecision::ApproveOnce
        )
        .is_err());
    let denied = service
        .decide(
            &id(),
            observed.revision,
            &Actor::User,
            &protocol,
            &live,
            live.identity_digest(),
            ToolDecision::Deny,
        )
        .unwrap();
    assert!(denied.requests[&live.id()].user_scope.is_none());
}

// Negative-only projection corruption: all positive requests, User decisions and
// replacement scopes below come from the original real service operations.
fn original_decision_proof_refusal(corruption: &str) {
    for boundary in ["prepare", "claim"] {
        let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
        let h = ManagedHarness::new_tool_scoped(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let (command, policy, _) = synthetic_command(&f, workspace.root(), "hang");
        let p = h.run_with_launch(&workspace, &command, &policy);
        let managed = h.wrapper(&workspace);
        let request = f.request(&p);
        let (mut protocol, approval) = pending(&f, &p, &managed, &request);
        qualify(&f, &p, "echo synthetic approval", 0);
        let service = ToolApprovalService::new(&managed, &f.session, request.dispatch_id);
        let live = service
            .inspect(&protocol, &approval, Duration::from_secs(20))
            .unwrap();
        let observe_command = id();
        let observed = service.observe(&observe_command, &protocol, &live).unwrap();
        let decision_command = id();
        let approved = service
            .decide(
                &decision_command,
                observed.revision,
                &Actor::User,
                &protocol,
                &live,
                live.identity_digest(),
                ToolDecision::ApproveOnce,
            )
            .unwrap();
        assert_eq!(
            approved.requests[&live.id()].user_scope_command.as_deref(),
            Some(decision_command.as_str())
        );
        let frame =
            (boundary == "claim").then(|| service.prepare_response(&mut protocol, &live).unwrap());
        let key = format!("native.tool.requests.v1:{}", request.dispatch_id);
        let original_proof = f
            .store
            .load_command_evidence(&key, &decision_command)
            .unwrap()
            .unwrap();
        let mut changed = serde_json::to_value(&approved).unwrap();
        changed["revision"] = json!(approved.revision + 1);
        let row = &mut changed["requests"][live.id().to_string()];
        match corruption {
            "missing" => row["userScopeCommand"] = json!(id()),
            "mismatched" => row["userScopeCommand"] = json!(observe_command),
            "later_scope" => {
                let later = change_scope(&f, false);
                assert!(
                    later.record.revision
                        > approved.requests[&live.id()]
                            .user_scope
                            .as_ref()
                            .unwrap()
                            .revision
                );
                row["userScope"] = json!({"scopeId":later.record.scope_id,
                    "revision":later.record.revision,"digest":later.digest,"source":later.source});
                // Keep the original command: copying a genuine replacement pin
                // must not change what that older User decision authorized.
                assert_eq!(row["userScopeCommand"], json!(decision_command));
            }
            _ => unreachable!(),
        }
        f.store
            .commit(&key, approved.revision, &id(), &changed, &[])
            .unwrap();
        // This deliberately malformed current row is a refusal fixture, not
        // an authenticated snapshot. Preserve exact bytes and all write counts
        // across both refusal and original-decision recovery.
        let damaged = f.store.load_projection(&key).unwrap().unwrap();
        assert_eq!(damaged.value, changed);
        let database = rusqlite::Connection::open(f.path()).unwrap();
        database
            .pragma_update(None, "key", format!("x'{}'", "61".repeat(32)))
            .unwrap();
        let counts = || {
            database
                .query_row(
                    "SELECT (SELECT COUNT(*) FROM commands), \
                     (SELECT COUNT(*) FROM events), (SELECT COUNT(*) FROM outbox)",
                    [],
                    |r| {
                        Ok((
                            r.get::<_, u64>(0)?,
                            r.get::<_, u64>(1)?,
                            r.get::<_, u64>(2)?,
                        ))
                    },
                )
                .unwrap()
        };
        let before = counts();
        let refused_claim = id();
        if let Some(frame) = frame {
            assert!(
                service
                    .claim_response(&refused_claim, &protocol, &live, &frame)
                    .is_err(),
                "{corruption}"
            );
        } else {
            assert!(
                service.prepare_response(&mut protocol, &live).is_err(),
                "{corruption}"
            );
        }
        let unchanged = f
            .store
            .load_command_evidence(&key, &decision_command)
            .unwrap()
            .unwrap();
        assert_eq!(unchanged, original_proof);
        let ack = service
            .decision_receipt(
                &decision_command,
                observed.revision,
                &live,
                live.identity_digest(),
                ToolDecision::ApproveOnce,
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::to_value(ack).unwrap(),
            serde_json::to_value(approved).unwrap()
        );
        assert!(matches!(
            service.snapshot(),
            Err(Error::Persistence(message)) if message == "storage integrity check failed"
        ));
        assert_eq!(counts(), before);
        assert_eq!(f.store.load_projection(&key).unwrap().unwrap(), damaged);
        assert!(f
            .store
            .load_command_evidence(&key, &refused_claim)
            .unwrap()
            .is_none());
        // These are the deliberately injected bytes only. Their equality above
        // proves refusal did not add a claim; they grant no execution authority.
        let unchanged: ToolApprovalSnapshot = serde_json::from_value(damaged.value).unwrap();
        assert_eq!(
            unchanged.requests[&live.id()].response,
            ResponseState::Intent
        );
        assert!(unchanged.requests[&live.id()].claim_id.is_none());
    }
}
#[test]
fn missing_original_user_decision_proof_refuses_prepare_and_claim_without_new_authority() {
    original_decision_proof_refusal("missing");
}
#[test]
fn mismatched_original_user_decision_proof_refuses_prepare_and_claim_without_new_authority() {
    original_decision_proof_refusal("mismatched");
}
#[test]
fn later_genuine_user_scope_cannot_be_substituted_into_an_older_immutable_decision() {
    original_decision_proof_refusal("later_scope");
}

fn assert_tool_original_ownership(
    store: &Store,
    key: &str,
    command: &str,
    project: Uuid,
    application: bool,
) {
    let original = store
        .authenticated_command_projection(key, command)
        .unwrap()
        .unwrap();
    let owner = codeswitch_storage::InventoryOwnership {
        application,
        projects: if application {
            vec![]
        } else {
            vec![project.to_string()]
        },
    };
    assert_eq!(original.ownership, owner);
    assert_eq!(
        store.projection_revision_with_ownership(key).unwrap(),
        Some((original.result.revision, owner))
    );
    let evidence = store.load_command_evidence(key, command).unwrap().unwrap();
    assert_eq!(evidence.events.len(), 1);
    assert_eq!(
        store.event_ownership(evidence.events[0].sequence).unwrap(),
        Some(codeswitch_storage::InventoryOwnership::project(
            project.to_string()
        ))
    );
}

#[test]
fn forged_tool_request_project_never_becomes_fresh_or_recovery_inventory() {
    let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new_tool_scoped(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, _) = synthetic_command(&f, workspace.root(), "hang");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (protocol, approval) = pending(&f, &p, &managed, &request);
    let service = ToolApprovalService::new(&managed, &f.session, request.dispatch_id);
    let live = service
        .inspect(&protocol, &approval, Duration::from_secs(20))
        .unwrap();
    let observation = id();
    let original = service.observe(&observation, &protocol, &live).unwrap();
    let key = format!("native.tool.requests.v1:{}", request.dispatch_id);
    let database = rusqlite::Connection::open(f.path()).unwrap();
    database
        .pragma_update(None, "key", format!("x'{}'", "61".repeat(32)))
        .unwrap();
    let count = || {
        database
            .query_row("SELECT COUNT(*) FROM commands", [], |r| r.get::<_, u64>(0))
            .unwrap()
    };
    let mut forged = serde_json::to_value(&original).unwrap();
    forged["attempt"]["projectId"] = json!(Uuid::new_v4());
    assert_eq!(
        database
            .execute(
                "UPDATE projections SET value_json=?1 WHERE projection_key=?2",
                rusqlite::params![serde_json::to_string(&forged).unwrap(), key]
            )
            .unwrap(),
        1
    );
    let before = count();
    // The exact retained original remains historical; it does not lend the
    // altered current row a new project attribution or response claim.
    assert_eq!(
        f.store
            .read_native_tool_request_original(request.dispatch_id, &observation)
            .unwrap()
            .unwrap()
            .projection,
        serde_json::to_value(&original).unwrap()
    );
    assert!(service.invalidate(&id(), &live, false).is_err());
    assert_eq!(count(), before);
    let fresh = ExecutionAuthority::new(&f.store)
        .begin_core(
            &id(),
            ExecutionAuthority::new(&f.store)
                .snapshot()
                .unwrap()
                .revision,
        )
        .unwrap()
        .session;
    let before = count();
    assert!(recover_fenced_requests(&f.store, &fresh, request.dispatch_id, &id()).is_err());
    assert_eq!(count(), before);
    assert_eq!(
        f.store.load_projection(&key).unwrap().unwrap().value,
        forged
    );
}
