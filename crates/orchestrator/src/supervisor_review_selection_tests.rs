//! Real encrypted read APIs with explicitly synthetic runtime evidence only.
//! No provider, native owner, credential or filesystem application is invoked.
use super::*;
use crate::{
    admission::{AdmissionSetting, ProjectAdmissionPolicy},
    execution::ObservedOutcome,
    plan_desktop::{
        ApproveProductionPlanRequest, CreateProductionTeamRequest, SaveProductionDraftRequest,
        UserAuthoredWorker,
    },
    plans::PlanOperation,
    service::projects::{OpenProjectRequest, ProjectOpenOperation},
    supervisor_instructions::tests::Fixture,
    supervisor_triggers::CoalesceSupervisorTriggers,
};
use codeswitch_providers::{ChargeExposure, ProviderKind};
use codeswitch_storage::Store;
use std::collections::BTreeSet;
struct Desktop {
    fixture: Fixture,
    service: CoordinatorService,
    request: SupervisorReviewSelectionRequest,
}
impl Desktop {
    fn new() -> Self {
        Self::with_catalog_selection(false)
    }
    fn with_catalog_selection(catalog: bool) -> Self {
        let mut fixture = Fixture::new(ChargeExposure::SubscriptionOnly, 4);
        let service = CoordinatorService::new(Store::open(fixture.path(), &[97; 32]).unwrap());
        let project = service
            .open_project_fixture(
                &fixture.session,
                &OpenProjectRequest {
                    command_id: "selected-project".into(),
                    expected_project_id: None,
                    expected_project_revision: 0,
                    expected_catalog_revision: 0,
                    operation: ProjectOpenOperation::Register {
                        name: "Trigger discovery fixture".into(),
                        root_path: fixture.directory.path().to_str().unwrap().into(),
                    },
                },
            )
            .unwrap()
            .project_id;
        let created = if catalog {
            change_review_conversation(
                &service,
                &fixture.session,
                project,
                crate::conversations::ConversationOperation::Create {
                    title: "First supervisor conversation".into(),
                    objective: "Review exact saved evidence".into(),
                    supervisor_provider: ProviderKind::Codex,
                },
            );
            service.production_plan_snapshot().unwrap()
        } else {
            service
                .create_production_team(
                    &fixture.session,
                    &CreateProductionTeamRequest {
                        command_id: "selected-team".into(),
                        expected_project_id: project,
                        expected_selection_revision: 0,
                        objective: "Review exact saved evidence".into(),
                        supervisor_provider: ProviderKind::Codex,
                    },
                )
                .unwrap()
        };
        let selected = created.selection.unwrap();
        let team = created.team.unwrap();
        fixture.project = project;
        fixture.team = selected.team_id;
        fixture.conversation = selected.conversation_id;
        fixture.supervisor = selected.supervisor_id;
        // The separate service committed real project/selection records. Warm
        // this original Store only after those successful setup transactions.
        fixture.refresh_current();
        fixture.setting(AdmissionSetting::SetProjectPolicy(ProjectAdmissionPolicy {
            project_id: project,
            revision: 1,
            allowed_profiles: BTreeSet::from([
                fixture.worker_profile,
                fixture.second_worker_profile,
                fixture.supervisor_profile,
            ]),
            allow_unattended: true,
            max_active_attempts: 4,
            max_total_attempts: 20,
        }));
        let selection = ProductionSelectionRequest {
            expected_project_id: project,
            expected_selection_revision: selected.revision,
            expected_team_id: selected.team_id,
        };
        let drafted = service
            .save_production_draft(
                &fixture.session,
                &SaveProductionDraftRequest {
                    command_id: "selected-draft".into(),
                    selection: selection.clone(),
                    expected_revision: team.revision,
                    expected_draft_revision: team.draft_revision,
                    workers: ["Server café", "Client 雪"]
                        .into_iter()
                        .map(|name| UserAuthoredWorker {
                            provider: ProviderKind::Codex,
                            title: name.into(),
                            scope: vec!["src".into()],
                            deliverables: vec!["Implementation".into()],
                            acceptance_checks: vec!["Review".into()],
                            depends_on: vec![],
                        })
                        .collect(),
                },
            )
            .unwrap()
            .team
            .unwrap();
        let draft = drafted.draft.unwrap();
        let approved = service
            .approve_production_plan(
                &fixture.session,
                &ApproveProductionPlanRequest {
                    command_id: "selected-approve".into(),
                    selection: selection.clone(),
                    expected_revision: drafted.revision,
                    draft_revision: draft.revision,
                    content_hash: draft.content_hash,
                },
            )
            .unwrap()
            .team
            .unwrap();
        // Draft/approval setup also committed through the second Store. Keep
        // current-proof preparation outside every later corruption/read oracle.
        fixture.refresh_current();
        Self {
            fixture,
            service,
            request: SupervisorReviewSelectionRequest {
                selection,
                expected_team_revision: approved.revision,
                cursor: None,
                limit: 16,
            },
        }
    }
    fn read(&self) -> Result<SupervisorReviewSelectionPage> {
        self.service
            .supervisor_review_selection(&self.fixture.session, &self.request)
    }
    fn recipient(&self) -> InboxRecipient {
        TeamInboxService::new(&self.fixture.store)
            .recipients(&self.fixture.session, self.fixture.team)
            .unwrap()
            .recipients
            .into_iter()
            .find(|r| r.role == InboxRole::Supervisor)
            .unwrap()
    }
    fn coalesce(&self, max_scan: u64) {
        let recipient = self.recipient();
        let triggers = SupervisorTriggerService::new(&self.fixture.store);
        triggers
            .coalesce(
                &self.fixture.session,
                &CoalesceSupervisorTriggers {
                    command_id: Uuid::new_v4().to_string(),
                    expected_revision: triggers.progress(&recipient).unwrap().revision,
                    expected_team_revision: self.request.expected_team_revision,
                    recipient,
                    max_scan,
                },
            )
            .unwrap();
    }
    fn evidence(&self, count: usize, per_scan: u64) {
        self.fixture.add_observations(
            &(0..count)
                .map(|_| {
                    (
                        "requestFailed".into(),
                        serde_json::json!({"synthetic":"fixture-only"}),
                    )
                })
                .collect::<Vec<_>>(),
        );
        loop {
            let recipient = self.recipient();
            let progress = SupervisorTriggerService::new(&self.fixture.store)
                .progress(&recipient)
                .unwrap();
            let queued = TeamInboxService::new(&self.fixture.store)
                .context_queued(&recipient)
                .unwrap();
            if progress.scanned_through >= queued {
                break;
            }
            self.coalesce(per_scan);
        }
    }
}
#[test]
fn selected_trigger_discovery_is_read_only_even_with_real_encrypted_evidence() {
    let f = Desktop::new();
    f.evidence(2, 64);
    let before = serde_json::to_value(
        ExecutionAuthority::new(&f.fixture.store)
            .snapshot()
            .unwrap(),
    )
    .unwrap();
    let admission = serde_json::to_value(f.fixture.admission().snapshot().unwrap()).unwrap();
    let events = f
        .fixture
        .store
        .replay(&f.fixture.project.to_string(), 0, 1000)
        .unwrap();
    let page = f.read().unwrap();
    assert_eq!(page.entries.len(), 1);
    assert_eq!(page.entries[0].evidence.len(), 2);
    assert_eq!(page.entries[0].unresolved_sequences.len(), 2);
    assert!(page.read_only && !page.execution_available);
    assert!(page.next_cursor.is_none());
    assert!(page.entries[0].latest_attempt.is_none());
    assert_eq!(
        serde_json::to_value(
            ExecutionAuthority::new(&f.fixture.store)
                .snapshot()
                .unwrap()
        )
        .unwrap(),
        before
    );
    assert_eq!(
        serde_json::to_value(f.fixture.admission().snapshot().unwrap()).unwrap(),
        admission
    );
    assert_eq!(
        f.fixture
            .store
            .replay(&f.fixture.project.to_string(), 0, 1000)
            .unwrap(),
        events
    );
    if let Ok(path) = std::env::var("CODESWITCH_SUPERVISOR_SELECTION_WIRE") {
        use std::io::Write;
        let bytes=serde_json::to_vec_pretty(&serde_json::json!({"syntheticRuntimeEvidence":true,"plan":f.service.production_plan_snapshot().unwrap(),"request":f.request,"page":page})).unwrap();
        let mut output = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        output.write_all(&bytes).unwrap();
        output.sync_all().unwrap();
    }
}
#[test]
fn empty_current_selection_returns_no_default_trigger() {
    let f = Desktop::new();
    let page = f.read().unwrap();
    assert!(page.entries.is_empty());
    assert!(page.next_cursor.is_none());
    assert_eq!(page.trigger_progress.trigger_count, 0);
    assert_eq!(page.decision_progress.revision, 0);
}
#[test]
fn trigger_paging_preserves_exact_current_bindings_and_all_rows() {
    let mut f = Desktop::new();
    f.evidence(18, 1);
    f.request.limit = 16;
    let first = f.read().unwrap();
    assert_eq!(first.entries.len(), 16);
    assert_eq!(first.trigger_progress.trigger_count, 18);
    f.request.cursor = first.next_cursor;
    let second = f.read().unwrap();
    assert_eq!(second.entries.len(), 2);
    assert_eq!(
        second.entries.iter().map(|e| e.ordinal).collect::<Vec<_>>(),
        vec![17, 18]
    );
    assert!(second.next_cursor.is_none());
}
#[test]
fn cursor_rejects_changed_core_selection_team_trigger_decision_and_position_pins() {
    let mut f = Desktop::new();
    f.evidence(2, 1);
    f.request.limit = 1;
    let cursor = f.read().unwrap().next_cursor.unwrap();
    for field in 0..9 {
        let mut c = cursor.clone();
        match field {
            0 => c.core_instance = Uuid::new_v4(),
            1 => c.core_generation += 1,
            2 => c.selection_revision += 1,
            3 => c.team_revision += 1,
            4 => c.trigger_revision += 1,
            5 => c.decision_revision += 1,
            6 => c.registered_through += 1,
            7 => c.after = 0,
            _ => c.after = c.registered_through,
        };
        f.request.cursor = Some(c);
        assert!(f.read().is_err(), "field {field}");
    }
}
#[test]
fn fresh_trigger_scan_invalidates_an_existing_page_cursor() {
    let mut f = Desktop::new();
    f.fixture.add_observations(
        &(0..3)
            .map(|_| {
                (
                    "requestFailed".into(),
                    serde_json::json!({"synthetic":"fixture-only"}),
                )
            })
            .collect::<Vec<_>>(),
    );
    while SupervisorTriggerService::new(&f.fixture.store)
        .progress(&f.recipient())
        .unwrap()
        .trigger_count
        < 2
    {
        f.coalesce(1);
    }
    f.request.limit = 1;
    let first = f.read().unwrap();
    assert_eq!(first.trigger_progress.trigger_count, 2);
    f.coalesce(1);
    f.request.cursor = first.next_cursor;
    assert!(f.read().is_err());
    f.request.cursor = None;
    assert_eq!(f.read().unwrap().trigger_progress.trigger_count, 3);
}
#[test]
fn changed_decision_revision_invalidates_previous_trigger_cursor() {
    let mut f = Desktop::new();
    f.evidence(2, 1);
    f.request.limit = 1;
    let first = f.read().unwrap();
    let (_, command) = f
        .fixture
        .review(true, true, Some(ObservedOutcome::Succeeded));
    f.fixture
        .instruction_service()
        .record_decision(&f.fixture.session, &command)
        .unwrap();
    f.request.cursor = first.next_cursor;
    assert!(f.read().is_err());
    f.request.cursor = None;
    let fresh = f.read().unwrap();
    assert_eq!(fresh.decision_progress.revision, 1);
}
#[test]
fn navigation_and_same_core_plan_stop_reject_old_selection() {
    let f = Desktop::new();
    f.fixture.plan(PlanOperation::Stop);
    assert!(f.read().is_err());
    let f = Desktop::new();
    let catalog = f.service.project_catalog(&f.fixture.session).unwrap();
    let other = f.fixture.directory.path().join("other");
    std::fs::create_dir(&other).unwrap();
    f.service
        .open_project_fixture(
            &f.fixture.session,
            &OpenProjectRequest {
                command_id: "navigation".into(),
                expected_project_id: catalog.selected_project_id,
                expected_project_revision: catalog.project_revision,
                expected_catalog_revision: catalog.revision,
                operation: ProjectOpenOperation::Register {
                    name: "Other".into(),
                    root_path: other.to_str().unwrap().into(),
                },
            },
        )
        .unwrap();
    assert!(f.read().is_err());
}
#[test]
fn restarted_core_rejects_old_session_and_old_cursor_with_new_session() {
    let mut f = Desktop::new();
    f.evidence(2, 1);
    f.request.limit = 1;
    f.request.cursor = f.read().unwrap().next_cursor;
    let current = f.service.begin_execution_lifecycle().unwrap();
    assert!(f.read().is_err());
    assert!(f
        .service
        .supervisor_review_selection(&current, &f.request)
        .is_err());
}
#[test]
fn original_project_proof_is_checked_before_trigger_discovery() {
    let f = Desktop::new();
    let key = "desktop.active-project.v1";
    let saved = f.fixture.store.load_projection(key).unwrap().unwrap();
    let mut tampered = saved.value;
    tampered["snapshot"]["project"]["name"] = serde_json::json!("Rewritten origin");
    tampered["snapshot"]["revision"] = serde_json::json!(saved.revision + 1);
    f.fixture
        .store
        .commit(
            key,
            saved.revision,
            "unverified-project-head",
            &tampered,
            &[],
        )
        .unwrap();
    assert!(f
        .service
        .selected_plan_bounded(&f.request.selection)
        .is_ok());
    assert!(f.read().is_err());
}
#[test]
fn altered_trigger_projection_cannot_replace_immutable_source_evidence() {
    let f = Desktop::new();
    f.evidence(1, 64);
    let page = f.read().unwrap();
    let key = format!("supervisor.trigger.v1:{}", page.entries[0].trigger_id);
    let saved = f.fixture.store.load_projection(&key).unwrap().unwrap();
    let mut tampered = saved.value;
    tampered["commandId"] = serde_json::json!("missing-original-scan-command");
    f.fixture
        .store
        .commit(&key, saved.revision, "altered-trigger", &tampered, &[])
        .unwrap();
    assert!(f.read().is_err());
}
#[test]
fn unknown_authority_fields_and_out_of_domain_limits_are_rejected() {
    let f = Desktop::new();
    let mut value = serde_json::to_value(&f.request).unwrap();
    value["recipient"] = serde_json::to_value(f.recipient()).unwrap();
    assert!(serde_json::from_value::<SupervisorReviewSelectionRequest>(value).is_err());
    for limit in [0, 17, usize::MAX] {
        let request = SupervisorReviewSelectionRequest {
            limit,
            ..f.request.clone()
        };
        assert!(f
            .service
            .supervisor_review_selection(&f.fixture.session, &request)
            .is_err());
    }
}
#[test]
fn output_size_limit_counts_escaped_bytes_without_payload_buffer() {
    assert!(bound_output(&"x".repeat(OUTPUT_LIMIT)).is_err());
    assert!(bound_output(&"\0".repeat(OUTPUT_LIMIT / 2)).is_err());
    assert!(bound_output(&"ordinary bounded metadata").is_ok());
}
#[test]
fn prior_attempt_reference_is_authenticated_history_without_a_new_turn() {
    let f = Desktop::new();
    f.evidence(1, 64);
    let page = f.read().unwrap();
    let trigger = &page.entries[0];
    let prepared = f
        .fixture
        .supervisor_selection(Some(&trigger.unresolved_sequences));
    let request = f.fixture.request(&prepared);
    let frame = f.fixture.frame(&prepared, &request);
    let triggers = SupervisorTriggerService::new(&f.fixture.store);
    let selected = triggers
        .select_review(
            &f.fixture.session,
            &trigger.trigger_id,
            prepared.subject.run_id(),
            prepared.subject.action_id(),
        )
        .unwrap();
    let admitted = f
        .fixture
        .admission()
        .admit_triggered_review(&f.fixture.session, &request, &frame, &selected)
        .unwrap();
    let before = serde_json::to_value(f.fixture.admission().snapshot().unwrap()).unwrap();
    let reread = f.read().unwrap();
    let reference = reread.entries[0].latest_attempt.as_ref().unwrap();
    assert_eq!(reference.attempt, 1);
    assert_eq!(reference.dispatch_id, admitted.record.dispatch_id);
    assert_eq!(reference.admission_command_id, request.command_id);
    assert_eq!(
        reread.entries[0].unresolved_sequences,
        trigger.unresolved_sequences
    );
    assert_eq!(
        serde_json::to_value(f.fixture.admission().snapshot().unwrap()).unwrap(),
        before
    );
}

#[test]
fn well_shaped_team_head_still_requires_its_latest_immutable_event() {
    for mismatched_event in [false, true] {
        let mut f = Desktop::new();
        let key = crate::plans::projection_key(f.fixture.team);
        let saved = f.fixture.store.load_projection(&key).unwrap().unwrap();
        let original = f.fixture.store.latest_command_id(&key).unwrap().unwrap();
        let proof = f
            .fixture
            .store
            .load_command_evidence(&key, &original)
            .unwrap()
            .unwrap();
        let mut changed = saved.value;
        changed["snapshot"]["revision"] = serde_json::json!(saved.revision + 1);
        let events = if mismatched_event {
            // Real prior event bytes are not proof for a newly committed revision.
            vec![codeswitch_storage::NewEvent::new(
                proof.events[0].project_id.clone(),
                proof.events[0].kind.clone(),
                proof.events[0].payload.clone(),
            )]
        } else {
            vec![]
        };
        f.fixture
            .store
            .commit(
                &key,
                saved.revision,
                "unverified-latest-team",
                &changed,
                &events,
            )
            .unwrap();
        f.request.expected_team_revision += 1;
        let shape_only = PlanRegistry::new(&f.fixture.store)
            .snapshot(f.fixture.team)
            .unwrap()
            .unwrap();
        assert_eq!(shape_only.revision, f.request.expected_team_revision);
        assert_eq!(shape_only.status, TeamPlanStatus::Approved);
        assert_eq!(
            f.fixture
                .store
                .load_command_evidence(&key, &original)
                .unwrap()
                .unwrap()
                .projection,
            proof.projection
        );
        assert!(f.read().is_err());
    }
}

#[test]
fn well_shaped_original_selection_requires_exact_reserved_source_event() {
    for mismatched_event in [false, true] {
        let mut f = Desktop::new();
        let original_selection = f
            .service
            .production_plan_snapshot()
            .unwrap()
            .selection
            .unwrap();
        let catalog = f.service.project_catalog(&f.fixture.session).unwrap();
        let path = f.fixture.directory.path().join("unverified-selection");
        std::fs::create_dir(&path).unwrap();
        let project = f
            .service
            .open_project_fixture(
                &f.fixture.session,
                &OpenProjectRequest {
                    command_id: "second-original-project".into(),
                    expected_project_id: catalog.selected_project_id,
                    expected_project_revision: catalog.project_revision,
                    expected_catalog_revision: catalog.revision,
                    operation: ProjectOpenOperation::Register {
                        name: "Second real project".into(),
                        root_path: path.to_str().unwrap().into(),
                    },
                },
            )
            .unwrap()
            .project_id;
        f.fixture.project = project;
        f.fixture.team = Uuid::new_v4();
        f.fixture.conversation = Uuid::new_v4();
        f.fixture.plan(PlanOperation::Register {
            project_id: project,
            conversation_id: f.fixture.conversation,
            supervisor_id: f.fixture.supervisor,
            supervisor_provider: ProviderKind::Codex,
            objective: "Real team without authenticated desktop selection".into(),
        });
        let approved = f.fixture.approved();
        let mut selection = serde_json::to_value(&original_selection).unwrap();
        selection["projectId"] = serde_json::json!(project);
        selection["teamId"] = serde_json::json!(f.fixture.team);
        selection["conversationId"] = serde_json::json!(f.fixture.conversation);
        let events = if mismatched_event {
            vec![codeswitch_storage::NewEvent::new(
                project.to_string(),
                "productionPlanSelectionReserved",
                serde_json::json!({"teamId":original_selection.team_id,"conversationId":f.fixture.conversation,"actor":"user"}),
            )]
        } else {
            vec![]
        };
        let key = format!("desktop.plan-selection.v1.{project}");
        f.fixture
            .store
            .commit(&key, 0, "unverified-selection-origin", &selection, &events)
            .unwrap();
        f.request.selection = ProductionSelectionRequest {
            expected_project_id: project,
            expected_selection_revision: 1,
            expected_team_id: f.fixture.team,
        };
        f.request.expected_team_revision = approved.revision;
        // Existing shape/current-project/current-team reads all accept this fixture.
        // The new immutable selection proof must be the rejecting boundary.
        assert!(f
            .service
            .selected_plan_bounded(&f.request.selection)
            .is_ok());
        assert!(PlanRegistry::new(&f.fixture.store)
            .authenticated_snapshot(f.fixture.team)
            .unwrap()
            .is_some());
        assert!(f.read().is_err());
    }
}

#[test]
fn same_supervisor_identity_new_generation_requires_fresh_recipient_and_cursor() {
    let mut f = Desktop::new();
    f.evidence(2, 1);
    f.request.limit = 1;
    let before = f.read().unwrap();
    let old_cursor = before.next_cursor.unwrap();
    f.fixture.plan(PlanOperation::ReplaceSupervisor {
        supervisor_id: f.fixture.supervisor,
        provider: ProviderKind::Codex,
    });
    let approved = f.fixture.approved();
    assert!(f.read().is_err());
    f.request.expected_team_revision = approved.revision;
    f.request.cursor = Some(old_cursor);
    assert!(f.read().is_err());
    f.request.cursor = None;
    let after = f.read().unwrap();
    assert_eq!(after.recipient.agent_id, before.recipient.agent_id);
    assert_eq!(after.recipient.generation, before.recipient.generation + 1);
    assert_ne!(
        after.recipient.approved_plan_hash,
        before.recipient.approved_plan_hash
    );
    assert!(after.entries.is_empty());
    assert_eq!(after.trigger_progress.trigger_count, 0);
}

#[test]
fn different_supervisor_identity_remains_outside_original_desktop_selection() {
    let mut f = Desktop::new();
    let original = f.read().unwrap().recipient;
    let replacement = Uuid::new_v4();
    f.fixture.plan(PlanOperation::ReplaceSupervisor {
        supervisor_id: replacement,
        provider: ProviderKind::Codex,
    });
    f.fixture.supervisor = replacement;
    let approved = f.fixture.approved();
    f.request.expected_team_revision = approved.revision;
    assert_eq!(f.recipient().agent_id, replacement);
    assert_ne!(replacement, original.agent_id);
    // This is the existing preparer/selection compatibility limit, not proof
    // that a changed supervisor may reuse the immutable original selection.
    assert!(f.read().is_err());
}

fn change_review_conversation(
    service: &CoordinatorService,
    session: &crate::execution::CoreSession,
    project: Uuid,
    operation: crate::conversations::ConversationOperation,
) -> crate::conversations::ConversationReceipt {
    let catalog = service
        .conversation_catalog(
            session,
            &crate::conversations::ConversationListRequest {
                expected_project_id: project,
                expected_project_revision: service
                    .project_catalog(session)
                    .unwrap()
                    .project_revision,
            },
        )
        .unwrap();
    service
        .change_conversation(
            session,
            &crate::conversations::ConversationRequest {
                command_id: Uuid::new_v4().to_string(),
                expected_project_id: project,
                expected_project_revision: catalog.project_revision,
                expected_catalog_revision: catalog.revision,
                expected_selection_revision: catalog.selection_revision,
                expected_conversation_id: catalog.selected_conversation_id,
                operation,
            },
        )
        .unwrap()
}
fn assert_supervisor_reader_conversation(f: &mut Desktop, expected_revision: u64) {
    use crate::conversations::{ConversationOperation, PlanSelectionSource};
    let project = f.fixture.project;
    let (selection, guard, source) = f
        .service
        .authenticated_plan_selection(project)
        .unwrap()
        .unwrap();
    assert_eq!(selection.revision, expected_revision);
    let PlanSelectionSource::ConversationCatalog { command_id } = source else {
        panic!("expected real catalog companion selection");
    };
    if expected_revision == 1 {
        assert!(f
            .service
            .store
            .latest_command_id(&guard.key)
            .unwrap()
            .is_none());
    }
    let catalog_key = format!("desktop.conversations.v1.{project}");
    let stored_command = f
        .service
        .store
        .latest_command_id(&catalog_key)
        .unwrap()
        .unwrap();
    let selected_proof = f
        .service
        .store
        .load_command_evidence(&catalog_key, &stored_command)
        .unwrap()
        .unwrap();
    assert_eq!(selected_proof.projection["commandId"], command_id);
    f.evidence(2, 1);
    f.request.limit = 1;
    let before = f.read().unwrap();
    assert_eq!(before.entries.len(), 1);
    assert_eq!(before.entries[0].evidence.len(), 1);
    assert_eq!(before.recipient, f.recipient());
    assert!(before.read_only && !before.execution_available);
    let cursor = before.next_cursor.unwrap();
    f.request.cursor = Some(cursor);
    let last = f.read().unwrap();
    assert_eq!(last.entries.len(), 1);
    assert_ne!(before.entries[0].trigger_id, last.entries[0].trigger_id);
    let recipient = f.recipient();
    let triggers = SupervisorTriggerService::new(&f.fixture.store)
        .list(&recipient, 0, 16)
        .unwrap();
    let switched = change_review_conversation(
        &f.service,
        &f.fixture.session,
        project,
        ConversationOperation::Create {
            title: "Other supervisor conversation".into(),
            objective: "Independent evidence boundary".into(),
            supervisor_provider: ProviderKind::Codex,
        },
    );
    assert_ne!(switched.conversation_id, selection.conversation_id);
    assert!(f.read().is_err());
    f.request.cursor = None;
    assert!(f.read().is_err());
    assert_eq!(
        f.service
            .store
            .load_command_evidence(&catalog_key, &stored_command)
            .unwrap()
            .unwrap(),
        selected_proof
    );
    assert_eq!(
        serde_json::to_value(
            SupervisorTriggerService::new(&f.fixture.store)
                .list(&recipient, 0, 16)
                .unwrap()
        )
        .unwrap(),
        serde_json::to_value(triggers).unwrap()
    );
}
#[test]
fn supervisor_reader_accepts_first_catalog_selection_and_rejects_switched_page() {
    let mut f = Desktop::with_catalog_selection(true);
    assert_supervisor_reader_conversation(&mut f, 1);
}
#[test]
fn supervisor_reader_accepts_reselected_migrated_legacy_with_unchanged_trigger_history() {
    use crate::conversations::{ConversationOperation, PlanSelectionSource};
    let mut f = Desktop::new();
    let project = f.fixture.project;
    let (old, guard, source) = f
        .service
        .authenticated_plan_selection(project)
        .unwrap()
        .unwrap();
    assert_eq!(source, PlanSelectionSource::LegacyPrimary);
    let command = f
        .service
        .store
        .latest_command_id(&guard.key)
        .unwrap()
        .unwrap();
    let original = f
        .service
        .store
        .load_command_evidence(&guard.key, &command)
        .unwrap()
        .unwrap();
    let rename = change_review_conversation(
        &f.service,
        &f.fixture.session,
        project,
        ConversationOperation::Rename {
            conversation_id: old.conversation_id,
            title: "Migrated supervisor work".into(),
        },
    );
    assert_eq!(rename.selection_revision, 1);
    assert_eq!(
        f.service
            .authenticated_plan_selection(project)
            .unwrap()
            .unwrap()
            .2,
        PlanSelectionSource::LegacyPrimary
    );
    assert!(f.read().unwrap().entries.is_empty());
    let selected = change_review_conversation(
        &f.service,
        &f.fixture.session,
        project,
        ConversationOperation::Select {
            conversation_id: old.conversation_id,
        },
    );
    assert_eq!(selected.selection_revision, 2);
    assert_eq!(selected.team_id, old.team_id);
    f.request.selection.expected_selection_revision = selected.selection_revision;
    // Reselection committed through the second Store. Refresh the original
    // native admission sources before generating the next real observation.
    f.fixture.refresh_current();
    assert_supervisor_reader_conversation(&mut f, 2);
    assert_eq!(
        f.service
            .store
            .load_command_evidence(&guard.key, &command)
            .unwrap()
            .unwrap(),
        original
    );
}
