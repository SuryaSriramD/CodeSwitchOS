//! Explicit opt-in account-backed journeys. Every project, store and working
//! copy is disposable; the normal application catalogue is never opened.
use super::*;
use codeswitch_orchestrator::{
    peer_integration::PeerIntegrationView,
    project_activity::{ActivityKind, RunPhase},
    project_checks::*,
};

fn wait_live(
    f: &Fixture,
    service: &Arc<ChatService>,
    id: &str,
    provider: ChatProvider,
) -> Conversation {
    let deadline = Instant::now() + Duration::from_secs(240);
    loop {
        let chat = service
            .snapshot(&StatusRequest {
                project_id: f.project.clone(),
                conversation_id: Some(id.into()),
                command_id: None,
                provider,
            })
            .unwrap()
            .conversation
            .unwrap();
        let turn = chat.turns.last().unwrap();
        if !turn.phase.active() && !service.inner.lock().unwrap().active.contains_key(&turn.id) {
            return chat;
        }
        if Instant::now() >= deadline {
            service.lifecycle.shutdown();
            panic!("Live qualification timed out: {turn:?}");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn reopen(f: &Fixture) -> Arc<ChatService> {
    Arc::new(
        ChatService::open(
            Backend {
                service: Arc::clone(&f.service.backend.service),
                session: Arc::clone(&f.service.backend.session),
                _application_lock: File::open(f._temp.path().join("application.lock"))
                    .unwrap()
                    .into(),
                workspace_root: f._temp.path().join("workspaces"),
                blobs: Arc::clone(&f.service.backend.blobs),
            },
            Tools::discover(),
            Arc::default(),
        )
        .unwrap(),
    )
}

fn approve_check(f: &Fixture, program: &str, args: Vec<String>) {
    let native = &f.service.backend;
    let project = uuid(&f.project).unwrap();
    let catalog = || {
        native
            .service
            .project_check_catalog(
                &native.session,
                &ProjectCheckCatalogRequest {
                    expected_project_id: project,
                    expected_project_revision: native.service.snapshot().unwrap().revision,
                },
            )
            .unwrap()
    };
    let mutate = |operation| {
        let current = catalog();
        native
            .service
            .change_project_check_catalog(
                &native.session,
                &ProjectCheckMutationRequest {
                    command_id: Uuid::new_v4(),
                    expected_project_id: project,
                    expected_project_revision: current.project_revision,
                    expected_catalog_revision: current.catalog_revision,
                    operation,
                },
            )
            .unwrap();
    };
    let check_id = Uuid::new_v4();
    mutate(ProjectCheckOperation::Propose {
        check_id,
        expected_definition_revision: 0,
        definition: CheckDefinition {
            title: "Verify actual helper files".into(),
            purpose: "Check the reviewed combined output".into(),
            kind: CheckKind::Test,
            program: program.into(),
            args,
            relative_cwd: ".".into(),
            timeout_ms: 10_000,
            target: CheckTarget::Integration,
            required_environment_names: vec![],
            network: CheckNetwork::Denied,
        },
    });
    let check = catalog()
        .checks
        .into_iter()
        .find(|c| c.check_id == check_id)
        .unwrap();
    mutate(ProjectCheckOperation::Approve {
        check_id,
        definition_revision: check.version.revision,
        definition_hash: check.version.hash,
    });
}

fn check_review(f: &Fixture, review: &PeerIntegrationView) -> PeerIntegrationView {
    let native = &f.service.backend;
    let owner = native
        .service
        .begin_peer_integration_checks(
            &native.session,
            &native.blobs,
            uuid(&f.project).unwrap(),
            review.id,
            review.digest.as_deref().unwrap(),
            &f._temp.path().join("review-checks"),
        )
        .unwrap();
    let stop = AtomicBool::new(false);
    let results = owner
        .checks
        .iter()
        .map(|check| {
            crate::peer_integration::run_reviewed_check(check, &owner.root, &stop, || {
                native
                    .service
                    .peer_integration_check_preflight(&native.session, &owner, check)
                    .map_err(|e| e.to_string())
            })
        })
        .collect::<Vec<_>>();
    assert!(
        results.iter().all(|r| r.passed && r.exit_code == Some(0)),
        "{}",
        serde_json::to_string(&results).unwrap()
    );
    native
        .service
        .finish_peer_integration_checks(&native.session, &owner, results, true)
        .unwrap()
}

#[test]
#[ignore = "controlled installed Codex helper/integration verification; set CODESWITCH_VERIFY_LIVE_CODEX=1"]
fn installed_helpers_integrate_reviewed_results_preserving_user_edits() {
    assert_eq!(
        std::env::var("CODESWITCH_VERIFY_LIVE_CODEX").as_deref(),
        Ok("1")
    );
    let mut f = Fixture::new("unused");
    init_git(&f.root);
    fs::write(
        f.root.join("README.md"),
        "Preexisting staged user content.\n",
    )
    .unwrap();
    assert!(std::process::Command::new("/usr/bin/git")
        .current_dir(&f.root)
        .args(["add", "README.md"])
        .status()
        .unwrap()
        .success());
    fs::write(
        f.root.join("user-notes.txt"),
        "Preexisting untracked user content.\n",
    )
    .unwrap();
    let index_before = fs::read(f.root.join(".git/index")).unwrap();
    let head_before = fs::read(f.root.join(".git/HEAD")).unwrap();
    Arc::get_mut(&mut f.service).unwrap().tools = Tools::discover();
    let skill = import_conversation_skill(&f);
    approve_skill(&f, &skill, true);
    approve_check(&f, "/usr/bin/python3", vec!["-c".into(), "from pathlib import Path; assert Path('alpha.txt').read_text().strip() == 'ALPHA'; assert Path('beta.txt').read_text().strip() == 'BETA'; print('ACTUAL_HELPER_RESULTS_OK')".into()]);
    let mut request = f.request(concat!(
        "This is a disposable native orchestration acceptance task. Do not edit any files yourself. ",
        "Call the CodeSwitchOS propose_parallel_tasks tool exactly once with exactly two tasks. ",
        "Use id alpha with objective: Create alpha.txt containing exactly ALPHA and a newline; run a Python assertion checking it; read_project_activity once; change no other files; no network, commits or helper agents. ",
        "Use id beta with dependsOn [alpha] and objective: Create beta.txt containing exactly BETA and a newline; run a Python assertion checking it; read_project_activity once and mention alpha's completion in the final response; change no other files; no network, commits or helper agents. ",
        "After the native proposal receipt, report the accepted task IDs and finish. Do not wait for helpers or use other delegation tools."
    ), None);
    request.parallel_enabled = true;
    request.selected_skill = Some(skill.clone());
    let parent = f.service.send(request).unwrap().conversation.unwrap();
    let parent = wait_live(&f, &f.service, &parent.id, ChatProvider::Codex);
    assert_eq!(
        parent.turns[0].phase,
        Phase::Completed,
        "{:?}",
        parent.turns[0].error
    );
    assert_eq!(
        parent.turns[0].skill_delivery.as_ref().unwrap().state,
        "acknowledged"
    );
    let native = &f.service.backend;
    let project = uuid(&f.project).unwrap();
    let parent_id = uuid(&parent.turns[0].id).unwrap();
    let activity = native
        .service
        .project_activity(&native.session, project)
        .unwrap();
    let helpers = activity
        .runs
        .iter()
        .filter(|r| r.parent_run_id == Some(parent_id))
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(
        helpers.len(),
        2,
        "Actual native proposal did not admit two helpers: {activity:?}"
    );
    let mut chats = vec![];
    for helper in &helpers {
        let chat = wait_live(&f, &f.service, &helper.conversation_id, ChatProvider::Codex);
        assert_eq!(
            chat.turns[0].phase,
            Phase::Completed,
            "{:?}",
            chat.turns[0].error
        );
        assert!(chat.turns[0]
            .events
            .iter()
            .any(|e| e.kind == DemoEventKind::Command
                && e.text.starts_with("Observed command exit: 0\n")));
        assert!(!chat.turns[0].parallel_enabled);
        assert_ne!(
            chat.working_copy.as_ref().unwrap().working_copy_id,
            "original"
        );
        chats.push(chat);
    }
    let activity = native
        .service
        .project_activity(&native.session, project)
        .unwrap();
    let alpha = activity
        .runs
        .iter()
        .find(|r| r.parent_run_id == Some(parent_id) && r.depends_on.is_empty())
        .unwrap();
    let beta = activity
        .runs
        .iter()
        .find(|r| r.parent_run_id == Some(parent_id) && !r.depends_on.is_empty())
        .unwrap();
    assert_eq!(beta.depends_on, [alpha.run_id]);
    assert_eq!(alpha.phase, RunPhase::Completed);
    assert_eq!(beta.phase, RunPhase::Completed);
    assert_ne!(alpha.working_copy, beta.working_copy);
    assert_eq!(alpha.baseline_id, beta.baseline_id);
    for (run, own, other, expected) in [
        (alpha, "alpha.txt", "beta.txt", "ALPHA"),
        (beta, "beta.txt", "alpha.txt", "BETA"),
    ] {
        let root = native
            .service
            .verify_working_copy(&native.session, &run.working_copy)
            .unwrap();
        assert_eq!(fs::read_to_string(root.join(own)).unwrap().trim(), expected);
        assert!(
            !root.join(other).exists(),
            "A helper inherited another helper's output"
        );
    }
    let event = |run, kind| {
        activity
            .events
            .iter()
            .find(|e| e.run_id == Some(run) && e.kind == kind)
            .unwrap()
            .sequence
    };
    assert!(
        event(alpha.run_id, ActivityKind::Result) < event(beta.run_id, ActivityKind::Started),
        "Dependency launched before the actual prerequisite finished"
    );
    assert!(beta.acknowledged_through_sequence >= event(alpha.run_id, ActivityKind::Result));
    for run in [alpha, beta] {
        // Startup is acknowledged, but a later peer update can remain merely
        // delivered when this turn ends before accepting turn/steer. Preserve
        // that distinction instead of claiming every latest update was read.
        assert!(run.acknowledged_through_sequence > 0);
        assert!(run.acknowledged_through_sequence <= run.delivered_through_sequence);
        println!("Helper {} context: acknowledged through {}, delivered through {}, latest manifest {:?}.",
            run.run_id, run.acknowledged_through_sequence, run.delivered_through_sequence,
            run.delivery.as_ref().map(|d| &d.state));
    }
    assert!(!f.root.join("alpha.txt").exists() && !f.root.join("beta.txt").exists());

    let runs = vec![alpha.run_id, beta.run_id];
    let prepare = || {
        native
            .service
            .prepare_peer_integration(
                &native.session,
                &native.blobs,
                project,
                &runs,
                &f._temp.path().join("integrations"),
            )
            .unwrap()
    };
    let apply = |review: &PeerIntegrationView| {
        native.service.apply_peer_integration(
            &native.session,
            &native.blobs,
            project,
            review.id,
            review.digest.as_deref().unwrap(),
        )
    };
    let review = prepare();
    assert_eq!(review.phase, "ready", "{review:?}");
    assert!(
        apply(&review).is_err(),
        "Required checks must precede apply"
    );
    for (path, content) in [("alpha.txt", "ALPHA"), ("beta.txt", "BETA")] {
        let diff = native
            .service
            .peer_integration_file(&native.session, &native.blobs, project, review.id, path)
            .unwrap();
        assert!(diff.before.is_none());
        assert_eq!(diff.after.as_deref().unwrap().trim(), content);
    }
    let review = check_review(&f, &review);
    assert!(review
        .checks
        .iter()
        .any(|r| r.contains("ACTUAL_HELPER_RESULTS_OK")));
    fs::write(
        f.root.join("later-user-edit.txt"),
        "Preserve this post-review edit.\n",
    )
    .unwrap();
    assert!(
        apply(&review).is_err(),
        "Destination drift must invalidate a completed review"
    );
    assert!(!f.root.join("alpha.txt").exists());
    fs::write(
        f.root.join("alpha.txt"),
        "Conflicting current user content.\n",
    )
    .unwrap();
    let conflict = prepare();
    assert_eq!(conflict.phase, "conflicts");
    assert!(conflict.conflicts.iter().any(|c| c.contains("alpha.txt")));
    assert_eq!(
        fs::read_to_string(f.root.join("alpha.txt")).unwrap(),
        "Conflicting current user content.\n"
    );
    fs::remove_file(f.root.join("alpha.txt")).unwrap();
    let reviewed = check_review(&f, &prepare());
    let reopened = reopen(&f);
    let restored = reopened
        .backend
        .service
        .peer_integrations(&reopened.backend.session, project)
        .unwrap();
    assert!(restored
        .iter()
        .any(|r| r.id == reviewed.id && r.digest == reviewed.digest));
    let applied = apply(&reviewed).unwrap();
    assert_eq!(applied.phase, "applied");
    assert_eq!(
        fs::read_to_string(f.root.join("alpha.txt")).unwrap().trim(),
        "ALPHA"
    );
    assert_eq!(
        fs::read_to_string(f.root.join("beta.txt")).unwrap().trim(),
        "BETA"
    );
    for (file, expected) in [
        ("README.md", "Preexisting staged user content.\n"),
        ("user-notes.txt", "Preexisting untracked user content.\n"),
        ("later-user-edit.txt", "Preserve this post-review edit.\n"),
    ] {
        assert_eq!(fs::read_to_string(f.root.join(file)).unwrap(), expected);
    }
    assert_eq!(fs::read(f.root.join(".git/index")).unwrap(), index_before);
    assert_eq!(fs::read(f.root.join(".git/HEAD")).unwrap(), head_before);
    fs::write(f.root.join("alpha.txt"), "Later user edit after apply.\n").unwrap();
    assert_eq!(apply(&reviewed).unwrap().phase, "applied");
    assert_eq!(
        fs::read_to_string(f.root.join("alpha.txt")).unwrap(),
        "Later user edit after apply.\n"
    );

    let preview = reopened
        .continuation_preview(continuation::PreviewRequest {
            project_id: f.project.clone(),
            conversation_id: parent.id.clone(),
            target_provider: ChatProvider::Claude,
        })
        .unwrap();
    let continued = reopened
        .create_continuation(continuation::CreateRequest {
            project_id: f.project.clone(),
            conversation_id: parent.id.clone(),
            target_provider: ChatProvider::Claude,
            digest: preview.digest,
            command_id: Uuid::new_v4().to_string(),
        })
        .unwrap()
        .conversation
        .unwrap();
    assert!(continued.turns.is_empty() && continued.native_session.is_none());
    assert_eq!(continued.working_copy, parent.working_copy);
    assert_eq!(
        native
            .service
            .project_activity(&native.session, project)
            .unwrap()
            .runs
            .len(),
        3
    );
    approve_skill(&f, &skill, false);
    assert!(f
        .service
        .conversation_skills(skills::ListRequest {
            project_id: f.project.clone(),
            provider: ChatProvider::Codex
        })
        .unwrap()
        .iter()
        .all(|s| s.reference != skill));
    let mut revoked = f.request("This revoked Skill must not reach the provider.", None);
    revoked.selected_skill = Some(skill);
    let rejected = reopened.send(revoked).unwrap().conversation.unwrap();
    let rejected = wait_live(&f, &reopened, &rejected.id, ChatProvider::Codex);
    assert_eq!(rejected.turns[0].phase, Phase::Failed);
    assert!(rejected.native_session.is_none());
    assert!(rejected.turns[0].skill_delivery.is_none());
    println!("Installed helper integration: parent {}, helpers {:?}; explicit dependency ordered native events; actual sandboxed checks; post-review drift rejected; refreshed review survived broker reopen; staged/untracked/later user edits, branch and index preserved; duplicate apply did not overwrite newer content; reviewed cross-provider checkpoint did not launch; approved Skill acknowledged then revoked.", parent.native_session.as_ref().unwrap().id, chats.iter().map(|c| c.native_session.as_ref().unwrap().id.as_str()).collect::<Vec<_>>());
    reopened.lifecycle.shutdown();
}

#[test]
#[ignore = "controlled installed Codex paired learning verification; set CODESWITCH_VERIFY_LIVE_CODEX=1"]
fn installed_paired_learning_has_actual_checks_reviewed_promotion_and_rollback() {
    use codeswitch_orchestrator::learning_evaluation::*;
    assert_eq!(
        std::env::var("CODESWITCH_VERIFY_LIVE_CODEX").as_deref(),
        Ok("1")
    );
    let mut f = Fixture::new("unused");
    init_git(&f.root);
    Arc::get_mut(&mut f.service).unwrap().tools = Tools::discover();
    let native = &f.service.backend;
    let project = uuid(&f.project).unwrap();
    let fixture = super::evaluation_admission_tests::LearningFixture {
        service: &native.service,
        session: &native.session,
        blobs: &native.blobs,
        project,
    };
    let candidate = fixture.stage(None);
    approve_check(&f, "/usr/bin/python3", vec!["-c".into(), "from pathlib import Path; assert Path('result.txt').read_text() == 'EVALUATED\\n'; print('ACTUAL_LEARNING_CHECK_OK')".into()]);
    let original_index = fs::read(f.root.join(".git/index")).unwrap();
    let original_readme = fs::read(f.root.join("README.md")).unwrap();
    let view = native.service.prepare_learning_evaluation(&native.session, &native.blobs, &PrepareLearningEvaluation {
        id: Uuid::new_v4(), candidate, provider: codeswitch_orchestrator::Provider::Codex,
        objective: "In this disposable evaluation copy, create result.txt containing exactly EVALUATED followed by a newline. Verify the file using a Python assertion. Read read_project_activity once to inspect your frozen context. Do not edit other files, start helpers, use network or commit. Report the actual check result.".into(),
    }, &f._temp.path().join("evaluations")).unwrap();
    native
        .service
        .publish_project_decision(
            &native.session,
            project,
            "LATE-PEER-DECISION-EXCLUDED-FROM-EVALUATION",
        )
        .unwrap();
    let mut started = vec![];
    for arm in [EvaluationArm::Baseline, EvaluationArm::Candidate] {
        let grant = native
            .service
            .evaluation_run_grant(&native.session, project, view.id, arm)
            .unwrap();
        let chat = f
            .service
            .start_evaluation(grant)
            .unwrap()
            .conversation
            .unwrap();
        started.push((arm, chat.id));
    }
    let mut sessions = vec![];
    for (arm, id) in started {
        let chat = wait_live(&f, &f.service, &id, ChatProvider::Codex);
        assert_eq!(
            chat.turns[0].phase,
            Phase::Completed,
            "{:?}",
            chat.turns[0].error
        );
        assert!(chat.turns[0]
            .events
            .iter()
            .any(|e| e.kind == DemoEventKind::Command
                && e.text.starts_with("Observed command exit: 0\n")));
        let root = chat.working_copy_root.as_ref().unwrap();
        assert_eq!(
            fs::read_to_string(root.join("result.txt")).unwrap(),
            "EVALUATED\n"
        );
        let session = chat.native_session.as_ref().unwrap();
        assert!(session.model.as_ref().is_some_and(|m| !m.is_empty()));
        sessions.push((session.id.clone(), session.model.clone()));
        let grant = native
            .service
            .evaluation_run_grant(&native.session, project, view.id, arm)
            .unwrap();
        native
            .service
            .record_evaluation_provider_evidence(
                &native.session,
                &native.blobs,
                &grant,
                EvaluationProviderEvidence {
                    runtime: Some(session.runtime_version.clone()),
                    model: session.model.clone(),
                    output: chat.turns[0]
                        .events
                        .iter()
                        .map(|e| e.text.as_str())
                        .collect::<Vec<_>>()
                        .join("\n"),
                },
            )
            .unwrap();
        let duplicate = f
            .service
            .start_evaluation(grant)
            .unwrap()
            .conversation
            .unwrap();
        assert_eq!(duplicate.id, id);
        assert_eq!(duplicate.turns.len(), 1);
    }
    assert_eq!(sessions[0].1, sessions[1].1);
    for arm in [EvaluationArm::Baseline, EvaluationArm::Candidate] {
        let owner = native
            .service
            .begin_learning_evaluation_checks(
                &native.session,
                &native.blobs,
                project,
                view.id,
                arm,
                &f._temp.path().join("evaluation-checks"),
            )
            .unwrap();
        let stop = AtomicBool::new(false);
        let results = owner
            .checks
            .iter()
            .map(|check| {
                crate::peer_integration::run_reviewed_check(check, &owner.root, &stop, || {
                    native
                        .service
                        .learning_evaluation_check_preflight(&native.session, &owner, check)
                        .map_err(|e| e.to_string())
                })
            })
            .collect::<Vec<_>>();
        assert!(
            results.iter().all(|r| r.passed
                && r.exit_code == Some(0)
                && r.output.contains("ACTUAL_LEARNING_CHECK_OK")),
            "{}",
            serde_json::to_string(&results).unwrap()
        );
        let result = native
            .service
            .finish_learning_evaluation_checks(&native.session, &owner, results, true)
            .unwrap();
        if arm == EvaluationArm::Candidate {
            assert_eq!(
                result.phase,
                "evaluated",
                "{}",
                serde_json::to_string(&result).unwrap()
            );
        }
    }
    assert!(native
        .service
        .active_learning_context(&native.session, project, &native.blobs)
        .unwrap()
        .is_empty());
    assert!(native
        .service
        .promote_learning_evaluation(&native.session, project, view.id, "stale-review")
        .is_err());
    let selected = native
        .service
        .promote_learning_evaluation(&native.session, project, view.id, &view.review_digest)
        .unwrap();
    assert!(selected.selected.is_some());
    assert!(native
        .service
        .active_learning_context(&native.session, project, &native.blobs)
        .unwrap()
        .contains("exact expected task output"));
    let rolled_back = native
        .service
        .rollback_learning_evaluation(&native.session, project, selected.revision)
        .unwrap();
    assert!(rolled_back.selected.is_none());
    assert!(native
        .service
        .active_learning_context(&native.session, project, &native.blobs)
        .unwrap()
        .is_empty());
    assert_eq!(fs::read(f.root.join(".git/index")).unwrap(), original_index);
    assert_eq!(fs::read(f.root.join("README.md")).unwrap(), original_readme);
    assert!(!f.root.join("result.txt").exists());
    assert_eq!(
        native
            .service
            .project_activity(&native.session, project)
            .unwrap()
            .runs
            .len(),
        2
    );
    println!("Actual paired learning sessions {sessions:?}: separate frozen copies, actual output checks, observed matching runtime/model, no automatic promotion, exact reviewed promotion and rollback. This qualifies the comparison mechanism for this task; it does not establish a general quality improvement.");
}
