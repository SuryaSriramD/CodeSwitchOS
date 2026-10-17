use super::*;
use crate::{
    plan_desktop::{CreateProductionTeamRequest, SaveProductionDraftRequest, UserAuthoredWorker},
    service::projects::{OpenProjectRequest, ProjectOpenOperation},
};
use codeswitch_storage::{InventoryDisposition, InventoryRecordKind, Store};
use std::sync::{Arc, Barrier};
const KEY: [u8; 32] = [117; 32];
struct Fixture {
    dir: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
    project: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let service = CoordinatorService::new(
            Store::open(dir.path().join("conversations.db"), &KEY).unwrap(),
        );
        let session = service.begin_execution_lifecycle().unwrap();
        let project = register(&service, &session, dir.path().join("project-a"), "A");
        Self {
            dir,
            service,
            session,
            project,
        }
    }
    fn list(&self) -> ConversationCatalogView {
        list(&self.service, &self.session, self.project)
    }
    fn request(&self, operation: ConversationOperation) -> ConversationRequest {
        request(&self.service, &self.session, self.project, operation)
    }
    fn create(&self, name: &str) -> ConversationReceipt {
        self.service
            .change_conversation(&self.session, &self.request(create(name)))
            .unwrap()
    }
    fn reopen(&self) -> CoordinatorService {
        CoordinatorService::new(
            Store::open(self.dir.path().join("conversations.db"), &KEY).unwrap(),
        )
    }
}
fn register(
    s: &CoordinatorService,
    session: &CoreSession,
    path: std::path::PathBuf,
    name: &str,
) -> Uuid {
    std::fs::create_dir_all(&path).unwrap();
    let c = s.project_catalog(session).unwrap();
    s.open_project_fixture(
        session,
        &OpenProjectRequest {
            command_id: Uuid::new_v4().to_string(),
            expected_project_id: c.selected_project_id,
            expected_project_revision: c.project_revision,
            expected_catalog_revision: c.revision,
            operation: ProjectOpenOperation::Register {
                name: name.into(),
                root_path: path.to_str().unwrap().into(),
            },
        },
    )
    .unwrap()
    .project_id
}
fn select_project(s: &CoordinatorService, session: &CoreSession, id: Uuid) {
    let c = s.project_catalog(session).unwrap();
    s.open_project_fixture(
        session,
        &OpenProjectRequest {
            command_id: Uuid::new_v4().to_string(),
            expected_project_id: c.selected_project_id,
            expected_project_revision: c.project_revision,
            expected_catalog_revision: c.revision,
            operation: ProjectOpenOperation::Select { project_id: id },
        },
    )
    .unwrap();
}
fn list(s: &CoordinatorService, session: &CoreSession, project: Uuid) -> ConversationCatalogView {
    s.conversation_catalog(
        session,
        &ConversationListRequest {
            expected_project_id: project,
            expected_project_revision: s.snapshot().unwrap().revision,
        },
    )
    .unwrap()
}
fn request(
    s: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
    operation: ConversationOperation,
) -> ConversationRequest {
    let c = list(s, session, project);
    ConversationRequest {
        command_id: Uuid::new_v4().to_string(),
        expected_project_id: project,
        expected_project_revision: c.project_revision,
        expected_catalog_revision: c.revision,
        expected_selection_revision: c.selection_revision,
        expected_conversation_id: c.selected_conversation_id,
        operation,
    }
}
fn create(title: &str) -> ConversationOperation {
    ConversationOperation::Create {
        title: title.into(),
        objective: format!("Independent objective for {title}"),
        supervisor_provider: ProviderKind::Codex,
    }
}
fn select(id: Uuid) -> ConversationOperation {
    ConversationOperation::Select {
        conversation_id: id,
    }
}
fn save_draft(f: &Fixture, title: &str) {
    let view = f.service.production_plan_snapshot().unwrap();
    let s = view.selection.unwrap();
    let t = view.team.unwrap();
    f.service
        .save_production_draft(
            &f.session,
            &SaveProductionDraftRequest {
                command_id: Uuid::new_v4().to_string(),
                selection: ProductionSelectionRequest {
                    expected_project_id: f.project,
                    expected_selection_revision: s.revision,
                    expected_team_id: s.team_id,
                },
                expected_revision: t.revision,
                expected_draft_revision: t.draft_revision,
                workers: vec![UserAuthoredWorker {
                    provider: ProviderKind::Codex,
                    title: title.into(),
                    scope: vec!["Read only declared work".into()],
                    deliverables: vec!["Declared result".into()],
                    acceptance_checks: vec!["Declared check".into()],
                    depends_on: vec![],
                }],
            },
        )
        .unwrap();
}
struct Reset;
impl Drop for Reset {
    fn drop(&mut self) {
        hooks::STALE.set(false);
        hooks::LOST.set(false);
        hooks::MISSING_SELECTION.set(false);
    }
}

#[test]
fn independent_conversations_keep_distinct_saved_teams_and_drafts_across_switches() {
    let f = Fixture::new();
    let a = f.create("First");
    save_draft(&f, "First worker");
    let first = PlanRegistry::new(&f.service.store)
        .snapshot(a.team_id)
        .unwrap()
        .unwrap();
    let b = f.create("Second");
    save_draft(&f, "Second worker");
    assert_ne!(a.conversation_id, b.conversation_id);
    assert_ne!(a.team_id, b.team_id);
    let switch = f.request(select(a.conversation_id));
    let selected = f.service.change_conversation(&f.session, &switch).unwrap();
    assert_eq!(selected.catalog_revision, 3);
    assert_eq!(selected.selection_revision, 3);
    let view = f.service.production_plan_snapshot().unwrap();
    assert_eq!(view.selection.unwrap().team_id, a.team_id);
    assert_eq!(json(&view.team.unwrap()).unwrap(), json(&first).unwrap());
    assert_eq!(
        PlanRegistry::new(&f.service.store)
            .snapshot(b.team_id)
            .unwrap()
            .unwrap()
            .draft
            .unwrap()
            .assignments[0]
            .title,
        "Second worker"
    );
    let c = f.list();
    assert_eq!(c.conversations.len(), 2);
    assert!(c
        .conversations
        .iter()
        .all(|r| r.plan_state == ConversationPlanState::Registered));
    assert!(!c.execution_available);
}
#[test]
fn restart_preserves_selected_conversation_and_fences_old_core_without_reselection() {
    let f = Fixture::new();
    let a = f.create("A");
    let b = f.create("B");
    let switch = f.request(select(a.conversation_id));
    f.service.change_conversation(&f.session, &switch).unwrap();
    let other = f.reopen();
    let session = other.begin_execution_lifecycle().unwrap();
    let c = list(&other, &session, f.project);
    assert_eq!(c.selected_conversation_id, Some(a.conversation_id));
    assert_eq!(c.revision, 3);
    assert_eq!(
        other
            .production_plan_snapshot()
            .unwrap()
            .selection
            .unwrap()
            .team_id,
        a.team_id
    );
    assert!(other
        .conversation_catalog(
            &f.session,
            &ConversationListRequest {
                expected_project_id: f.project,
                expected_project_revision: c.project_revision
            }
        )
        .is_err());
    let retry = other.change_conversation(&session, &switch).unwrap();
    assert!(retry.duplicate);
    assert_eq!(retry.conversation_id, a.conversation_id);
    assert_ne!(retry.team_id, b.team_id);
    assert_eq!(list(&other, &session, f.project).revision, 3);
}
#[test]
fn exact_create_receipt_after_later_navigation_is_read_only_and_does_not_finish() {
    let f = Fixture::new();
    let first = f.request(create("First"));
    let a = f.service.change_conversation(&f.session, &first).unwrap();
    let b = f.create("Second");
    let before = json(&f.list()).unwrap();
    let outbox = f.service.store.pending_outbox(1000).unwrap().len();
    let receipt = f
        .service
        .conversation_receipt(&f.session, &first)
        .unwrap()
        .unwrap();
    assert!(receipt.duplicate);
    assert!(receipt.reservation_persisted);
    assert_eq!(receipt.conversation_id, a.conversation_id);
    assert!(
        f.service
            .change_conversation(&f.session, &first)
            .unwrap()
            .duplicate
    );
    assert_eq!(json(&f.list()).unwrap(), before);
    assert_eq!(f.list().selected_conversation_id, Some(b.conversation_id));
    assert_eq!(f.service.store.pending_outbox(1000).unwrap().len(), outbox);
    let mut changed = first;
    changed.operation = create("Different");
    assert!(f
        .service
        .conversation_receipt(&f.session, &changed)
        .is_err());
}
#[test]
fn lost_create_reply_retains_one_reserved_team_and_requires_explicit_selected_finish() {
    let f = Fixture::new();
    let _reset = Reset;
    let r = f.request(create("Pending"));
    hooks::LOST.set(true);
    assert!(f.service.change_conversation(&f.session, &r).is_err());
    let saved = f
        .service
        .conversation_receipt(&f.session, &r)
        .unwrap()
        .unwrap();
    assert!(saved.reservation_persisted && saved.duplicate);
    assert_eq!(
        f.list().conversations[0].plan_state,
        ConversationPlanState::Reserved
    );
    assert!(PlanRegistry::new(&f.service.store)
        .snapshot(saved.team_id)
        .unwrap()
        .is_none());
    assert!(
        f.service
            .change_conversation(&f.session, &r)
            .unwrap()
            .duplicate
    );
    assert!(PlanRegistry::new(&f.service.store)
        .snapshot(saved.team_id)
        .unwrap()
        .is_none());
    f.service
        .finish_production_team(
            &f.session,
            &ProductionSelectionRequest {
                expected_project_id: f.project,
                expected_selection_revision: saved.selection_revision,
                expected_team_id: saved.team_id,
            },
        )
        .unwrap();
    assert_eq!(
        f.list().conversations[0].plan_state,
        ConversationPlanState::Registered
    );
    assert_eq!(f.list().revision, 1);
}
#[test]
fn pending_original_receipt_after_switch_never_reselects_or_registers_its_team() {
    let f = Fixture::new();
    let _reset = Reset;
    let r = f.request(create("Pending"));
    hooks::LOST.set(true);
    assert!(f.service.change_conversation(&f.session, &r).is_err());
    let old = f
        .service
        .conversation_receipt(&f.session, &r)
        .unwrap()
        .unwrap();
    let b = f.create("Active");
    f.service.change_conversation(&f.session, &r).unwrap();
    assert_eq!(f.list().selected_conversation_id, Some(b.conversation_id));
    assert!(PlanRegistry::new(&f.service.store)
        .snapshot(old.team_id)
        .unwrap()
        .is_none());
    assert!(f
        .service
        .finish_production_team(
            &f.session,
            &ProductionSelectionRequest {
                expected_project_id: f.project,
                expected_selection_revision: old.selection_revision,
                expected_team_id: old.team_id
            }
        )
        .is_err());
}
#[test]
fn original_receipt_survives_project_switch_but_fresh_cross_project_navigation_is_refused() {
    let f = Fixture::new();
    let r = f.request(create("A conversation"));
    let a = f.service.change_conversation(&f.session, &r).unwrap();
    let b = register(&f.service, &f.session, f.dir.path().join("project-b"), "B");
    assert!(
        f.service
            .change_conversation(&f.session, &r)
            .unwrap()
            .duplicate
    );
    assert_eq!(
        f.service.snapshot().unwrap().project.unwrap().id,
        b.to_string()
    );
    let mut fresh = r.clone();
    fresh.command_id = Uuid::new_v4().to_string();
    assert!(f.service.change_conversation(&f.session, &fresh).is_err());
    assert!(f
        .service
        .conversation_catalog(
            &f.session,
            &ConversationListRequest {
                expected_project_id: f.project,
                expected_project_revision: f.service.snapshot().unwrap().revision
            }
        )
        .is_err());
    let rb = request(&f.service, &f.session, b, select(a.conversation_id));
    assert!(f.service.change_conversation(&f.session, &rb).is_err());
    assert!(f.service.load_plan_selection(b).unwrap().is_none());
    select_project(&f.service, &f.session, f.project);
    assert_eq!(f.list().selected_conversation_id, Some(a.conversation_id));
}
#[test]
fn rename_keeps_selection_and_independent_plan_content_and_has_exact_historical_ack() {
    let f = Fixture::new();
    let a = f.create("First");
    let b = f.create("Second");
    let before = f.service.production_plan_snapshot().unwrap();
    let r = f.request(ConversationOperation::Rename {
        conversation_id: a.conversation_id,
        title: "Renamed first".into(),
    });
    let receipt = f.service.change_conversation(&f.session, &r).unwrap();
    assert_eq!(receipt.catalog_revision, 3);
    assert_eq!(receipt.selection_revision, 2);
    assert_eq!(receipt.selected_conversation_id, b.conversation_id);
    assert_eq!(
        json(&f.service.production_plan_snapshot().unwrap()).unwrap(),
        json(&before).unwrap()
    );
    assert_eq!(
        f.list()
            .conversations
            .iter()
            .find(|c| c.conversation_id == a.conversation_id)
            .unwrap()
            .title,
        "Renamed first"
    );
    f.service
        .change_conversation(&f.session, &f.request(select(a.conversation_id)))
        .unwrap();
    let revision = f.list().revision;
    assert!(
        f.service
            .change_conversation(&f.session, &r)
            .unwrap()
            .duplicate
    );
    assert_eq!(f.list().revision, revision);
    assert_eq!(f.list().selected_conversation_id, Some(a.conversation_id));
}
#[test]
fn explicitly_selecting_current_conversation_advances_only_navigation_revisions() {
    let f = Fixture::new();
    let a = f.create("One");
    let team = PlanRegistry::new(&f.service.store)
        .snapshot(a.team_id)
        .unwrap()
        .unwrap();
    let r = f.request(select(a.conversation_id));
    let receipt = f.service.change_conversation(&f.session, &r).unwrap();
    assert_eq!(
        (receipt.catalog_revision, receipt.selection_revision),
        (2, 2)
    );
    assert_eq!(
        json(
            &PlanRegistry::new(&f.service.store)
                .snapshot(a.team_id)
                .unwrap()
                .unwrap()
        )
        .unwrap(),
        json(&team).unwrap()
    );
    assert!(
        f.service
            .change_conversation(&f.session, &r)
            .unwrap()
            .duplicate
    );
}
#[test]
fn stale_project_catalog_selection_and_conversation_bindings_write_nothing() {
    let f = Fixture::new();
    let a = f.create("A");
    let original = f.request(select(a.conversation_id));
    for variant in 0..4 {
        let mut r = original.clone();
        r.command_id = Uuid::new_v4().to_string();
        match variant {
            0 => r.expected_project_revision += 1,
            1 => r.expected_catalog_revision += 1,
            2 => r.expected_selection_revision += 1,
            _ => r.expected_conversation_id = Some(Uuid::new_v4()),
        }
        let before = json(&f.list()).unwrap();
        assert!(f.service.change_conversation(&f.session, &r).is_err());
        assert_eq!(json(&f.list()).unwrap(), before);
        assert!(f
            .service
            .conversation_receipt(&f.session, &r)
            .unwrap()
            .is_none());
    }
}
#[test]
fn two_real_store_connections_compete_for_one_original_navigation_revision() {
    let f = Fixture::new();
    let a = f.create("A");
    let b = f.create("B");
    let r1 = f.request(select(a.conversation_id));
    let mut r2 = r1.clone();
    r2.command_id = Uuid::new_v4().to_string();
    r2.operation = select(b.conversation_id);
    let s1 = f.reopen();
    let s2 = f.reopen();
    let c1 = f.session.clone();
    let c2 = f.session.clone();
    let barrier = Arc::new(Barrier::new(2));
    let b1 = barrier.clone();
    let one = std::thread::spawn(move || {
        b1.wait();
        s1.change_conversation(&c1, &r1)
    });
    let two = std::thread::spawn(move || {
        barrier.wait();
        s2.change_conversation(&c2, &r2)
    });
    let results = [one.join().unwrap(), two.join().unwrap()];
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(f.list().revision, 3);
    assert_eq!(f.list().selection_revision, 3);
}
#[test]
fn real_store_stale_guard_refuses_catalog_selection_template_event_and_inventory_atomically() {
    let f = Fixture::new();
    let _reset = Reset;
    let r = f.request(create("Atomic"));
    let before = json(
        &f.service
            .store
            .project_deletion_inventory(&f.project.to_string())
            .unwrap(),
    )
    .unwrap();
    let outbox = f.service.store.pending_outbox(1000).unwrap().len();
    hooks::STALE.set(true);
    assert!(f.service.change_conversation(&f.session, &r).is_err());
    assert!(f
        .service
        .store
        .load_projection(&key(f.project))
        .unwrap()
        .is_none());
    assert!(f.service.load_plan_selection(f.project).unwrap().is_none());
    assert!(f
        .service
        .conversation_receipt(&f.session, &r)
        .unwrap()
        .is_none());
    assert_eq!(
        json(
            &f.service
                .store
                .project_deletion_inventory(&f.project.to_string())
                .unwrap()
        )
        .unwrap(),
        before
    );
    assert_eq!(f.service.store.pending_outbox(1000).unwrap().len(), outbox);
    let receipt = f.service.change_conversation(&f.session, &r).unwrap();
    assert_eq!(receipt.catalog_revision, 1);
    assert_eq!(f.list().conversations.len(), 1);
}
#[test]
fn legacy_single_conversation_read_is_lazy_and_first_rename_explicitly_migrates() {
    let f = Fixture::new();
    let old = f
        .service
        .create_production_team(
            &f.session,
            &CreateProductionTeamRequest {
                command_id: Uuid::new_v4().to_string(),
                expected_project_id: f.project,
                expected_selection_revision: 0,
                objective: "Original legacy objective".into(),
                supervisor_provider: ProviderKind::Codex,
            },
        )
        .unwrap()
        .selection
        .unwrap();
    let outbox = f.service.store.pending_outbox(1000).unwrap().len();
    let c = f.list();
    assert_eq!(c.revision, 0);
    assert_eq!(c.selection_revision, 1);
    assert_eq!(c.conversations[0].conversation_id, old.conversation_id);
    assert!(f
        .service
        .store
        .load_projection(&key(f.project))
        .unwrap()
        .is_none());
    assert_eq!(f.service.store.pending_outbox(1000).unwrap().len(), outbox);
    let r = f.request(ConversationOperation::Rename {
        conversation_id: old.conversation_id,
        title: "Old work".into(),
    });
    let renamed = f.service.change_conversation(&f.session, &r).unwrap();
    assert_eq!(renamed.selection_revision, 1);
    assert_eq!(f.list().revision, 1);
    assert_eq!(
        json(&f.service.load_plan_selection(f.project).unwrap().unwrap()).unwrap(),
        json(&old).unwrap()
    );
    assert_eq!(
        f.service
            .authenticated_plan_selection(f.project)
            .unwrap()
            .unwrap()
            .2,
        PlanSelectionSource::LegacyPrimary
    );
    let b = f.create("New work");
    f.service
        .change_conversation(&f.session, &f.request(select(old.conversation_id)))
        .unwrap();
    assert_ne!(b.team_id, old.team_id);
    assert_eq!(
        f.service
            .production_plan_snapshot()
            .unwrap()
            .selection
            .unwrap()
            .team_id,
        old.team_id
    );
}
#[test]
fn new_revision_one_selection_authenticates_catalog_companion_not_legacy_event() {
    let f = Fixture::new();
    let a = f.create("Fresh");
    let (selected, guard, source) = f
        .service
        .authenticated_plan_selection(f.project)
        .unwrap()
        .unwrap();
    assert_eq!(selected.revision, 1);
    assert_eq!(guard.expected_revision, 1);
    assert!(matches!(
        source,
        PlanSelectionSource::ConversationCatalog { .. }
    ));
    assert!(f
        .service
        .store
        .latest_command_id(&selection_key(f.project))
        .unwrap()
        .is_none());
    let proof = f
        .service
        .store
        .load_command_evidence(&key(f.project), &storage_command(f.project, &a.command_id))
        .unwrap()
        .unwrap();
    assert_eq!(proof.events.len(), 1);
    assert_eq!(proof.events[0].kind, "projectConversationChanged");
}
#[test]
fn tampered_catalog_head_is_refused_but_exact_original_receipt_remains_historical() {
    let f = Fixture::new();
    let r = f.request(create("Original"));
    f.service.change_conversation(&f.session, &r).unwrap();
    let saved = f
        .service
        .store
        .load_projection(&key(f.project))
        .unwrap()
        .unwrap();
    let mut value = saved.value;
    value["entries"][f.list().selected_conversation_id.unwrap().to_string()]["title"] =
        json(&"Tampered").unwrap();
    f.service
        .store
        .commit(
            &key(f.project),
            saved.revision,
            "forged-catalog",
            &value,
            &[],
        )
        .unwrap();
    assert!(f.service.authenticated_plan_selection(f.project).is_err());
    assert!(f
        .service
        .conversation_catalog(
            &f.session,
            &ConversationListRequest {
                expected_project_id: f.project,
                expected_project_revision: r.expected_project_revision
            }
        )
        .is_err());
    assert!(
        f.service
            .conversation_receipt(&f.session, &r)
            .unwrap()
            .unwrap()
            .duplicate
    );
}
#[test]
fn old_selection_substitution_and_changed_creation_template_are_rejected() {
    for corrupt_selection in [true, false] {
        let f = Fixture::new();
        let a = f.create("A");
        let old = f
            .service
            .store
            .load_projection(&selection_key(f.project))
            .unwrap()
            .unwrap()
            .value;
        f.create("B");
        if corrupt_selection {
            let head = f
                .service
                .store
                .load_projection(&selection_key(f.project))
                .unwrap()
                .unwrap();
            f.service
                .store
                .commit(
                    &selection_key(f.project),
                    head.revision,
                    "old-selection-substitution",
                    &old,
                    &[],
                )
                .unwrap();
            assert!(f.service.authenticated_plan_selection(f.project).is_err());
        } else {
            let k = template_key(f.project, a.conversation_id);
            let head = f.service.store.load_projection(&k).unwrap().unwrap();
            let mut value = head.value;
            value["selection"]["objective"] = json(&"Changed original").unwrap();
            f.service
                .store
                .commit(&k, head.revision, "changed-template", &value, &[])
                .unwrap();
            assert!(f
                .service
                .conversation_catalog(
                    &f.session,
                    &ConversationListRequest {
                        expected_project_id: f.project,
                        expected_project_revision: f.service.snapshot().unwrap().revision
                    }
                )
                .is_err());
        }
    }
}
#[test]
fn original_project_inventory_includes_new_catalog_template_selection_and_commands() {
    let f = Fixture::new();
    let a = f.create("Owned");
    let inventory = f
        .service
        .store
        .project_deletion_inventory(&f.project.to_string())
        .unwrap();
    for (kind, id) in [
        (InventoryRecordKind::Projection, key(f.project)),
        (InventoryRecordKind::Projection, selection_key(f.project)),
        (
            InventoryRecordKind::Projection,
            template_key(f.project, a.conversation_id),
        ),
        (
            InventoryRecordKind::Command,
            storage_command(f.project, &a.command_id),
        ),
    ] {
        let record = inventory
            .records
            .iter()
            .find(|r| r.kind == kind && r.id == id)
            .unwrap();
        assert_eq!(record.disposition, InventoryDisposition::ProjectExclusive);
        assert_eq!(
            record.ownership.as_ref().unwrap().projects,
            vec![f.project.to_string()]
        );
    }
    assert!(!inventory.confirmation_available);
}
#[test]
fn bounded_redacted_text_is_inert_and_unknown_request_fields_are_rejected() {
    let f = Fixture::new();
    let mut r = f.request(create("Valid"));
    for name in [String::new(), "x".repeat(257), "name\nline".into()] {
        r.operation = ConversationOperation::Create {
            title: name,
            objective: "Objective".into(),
            supervisor_provider: ProviderKind::Codex,
        };
        assert!(r.validate_shape().is_err());
    }
    r.operation = ConversationOperation::Create {
        title: "<script>literal</script>".into(),
        objective: "Instructions are declared metadata only".into(),
        supervisor_provider: ProviderKind::Codex,
    };
    let receipt = f.service.change_conversation(&f.session, &r).unwrap();
    assert!(!receipt.execution_available);
    assert_eq!(f.list().conversations[0].title, "<script>literal</script>");
    let mut input = json(&r).unwrap();
    input["actor"] = json(&"supervisor").unwrap();
    assert!(serde_json::from_value::<ConversationRequest>(input).is_err());
    let before = f.list().revision;
    let mut wrong = r;
    wrong.command_id = Uuid::new_v4().to_string();
    wrong.expected_project_id = Uuid::nil();
    assert!(f.service.change_conversation(&f.session, &wrong).is_err());
    assert_eq!(f.list().revision, before);
}
#[test]
fn missing_selected_head_view_cannot_make_saved_catalog_empty_or_allow_legacy_create() {
    let f = Fixture::new();
    let _reset = Reset;
    f.create("Durable");
    let selected = f
        .service
        .store
        .load_projection(&selection_key(f.project))
        .unwrap()
        .unwrap();
    let before = json(
        &f.service
            .store
            .project_deletion_inventory(&f.project.to_string())
            .unwrap(),
    )
    .unwrap();
    let outbox = f.service.store.pending_outbox(1000).unwrap().len();
    // Negative corruption-view oracle only. Original encrypted rows remain present.
    hooks::MISSING_SELECTION.set(true);
    assert!(f.service.production_plan_snapshot().is_err());
    assert!(f.service.authenticated_plan_selection(f.project).is_err());
    assert!(f
        .service
        .create_production_team(
            &f.session,
            &CreateProductionTeamRequest {
                command_id: Uuid::new_v4().to_string(),
                expected_project_id: f.project,
                expected_selection_revision: 0,
                objective: "Must not replace existing conversation".into(),
                supervisor_provider: ProviderKind::Codex
            }
        )
        .is_err());
    hooks::MISSING_SELECTION.set(false);
    let after = f
        .service
        .store
        .load_projection(&selection_key(f.project))
        .unwrap()
        .unwrap();
    assert_eq!(after.revision, selected.revision);
    assert_eq!(after.value, selected.value);
    assert_eq!(
        json(
            &f.service
                .store
                .project_deletion_inventory(&f.project.to_string())
                .unwrap()
        )
        .unwrap(),
        before
    );
    assert_eq!(f.service.store.pending_outbox(1000).unwrap().len(), outbox);
    assert_eq!(f.list().conversations.len(), 1);
}
#[test]
fn command_identity_is_project_scoped_and_different_payload_in_that_scope_is_refused() {
    let f = Fixture::new();
    let mut a = f.request(create("A"));
    a.command_id = "q".repeat(128);
    let first = f.service.change_conversation(&f.session, &a).unwrap();
    let b = register(&f.service, &f.session, f.dir.path().join("B"), "B");
    let mut second = request(&f.service, &f.session, b, create("B"));
    second.command_id = a.command_id.clone();
    assert!(f
        .service
        .conversation_receipt(&f.session, &second)
        .unwrap()
        .is_none());
    let saved = f.service.change_conversation(&f.session, &second).unwrap();
    assert!(!saved.duplicate);
    assert_ne!(saved.conversation_id, first.conversation_id);
    assert_eq!(saved.project_id, b);
    assert_eq!(first.command_id, a.command_id);
    assert_eq!(saved.command_id, a.command_id);
    let first_stored = storage_command(f.project, &a.command_id);
    let second_stored = storage_command(b, &a.command_id);
    assert_eq!(first_stored.len(), 197);
    assert_ne!(first_stored, second_stored);
    for (project, stored, public) in [
        (f.project, &first_stored, &first),
        (b, &second_stored, &saved),
    ] {
        let proof = f
            .service
            .store
            .load_command_evidence(&key(project), stored)
            .unwrap()
            .unwrap();
        assert_eq!(proof.projection["commandId"], a.command_id);
        assert_eq!(proof.events.len(), 1);
        assert_eq!(proof.events[0].payload, json(public).unwrap());
        let inventory = f
            .service
            .store
            .project_deletion_inventory(&project.to_string())
            .unwrap();
        for (command, owner) in [(&first_stored, f.project), (&second_stored, b)] {
            let row = inventory
                .records
                .iter()
                .find(|r| r.kind == InventoryRecordKind::Command && r.id == *command)
                .unwrap();
            assert_eq!(
                row.ownership.as_ref().unwrap().projects,
                vec![owner.to_string()]
            );
            assert_eq!(
                row.disposition,
                if project == owner {
                    InventoryDisposition::ProjectExclusive
                } else {
                    InventoryDisposition::OtherProject
                }
            );
        }
    }
    let before = json(&list(&f.service, &f.session, b)).unwrap();
    let outbox = f.service.store.pending_outbox(1000).unwrap().len();
    assert!(
        f.service
            .conversation_receipt(&f.session, &a)
            .unwrap()
            .unwrap()
            .duplicate
    );
    assert!(
        f.service
            .conversation_receipt(&f.session, &second)
            .unwrap()
            .unwrap()
            .duplicate
    );
    assert!(
        f.service
            .change_conversation(&f.session, &a)
            .unwrap()
            .duplicate
    );
    assert!(
        f.service
            .change_conversation(&f.session, &second)
            .unwrap()
            .duplicate
    );
    assert_eq!(json(&list(&f.service, &f.session, b)).unwrap(), before);
    assert_eq!(f.service.store.pending_outbox(1000).unwrap().len(), outbox);
    let reopened = f.reopen();
    let fresh = reopened.begin_execution_lifecycle().unwrap();
    for original in [&a, &second] {
        assert!(
            reopened
                .conversation_receipt(&fresh, original)
                .unwrap()
                .unwrap()
                .duplicate
        );
    }
    assert_eq!(json(&list(&reopened, &fresh, b)).unwrap(), before);
    second.operation = create("Changed B");
    assert!(reopened.conversation_receipt(&fresh, &second).is_err());
}
#[test]
fn full_conversation_limit_is_explicit_and_never_truncates_saved_rows() {
    let f = Fixture::new();
    let mut r = f.request(create("0"));
    for n in 0..LIMIT {
        r.command_id = Uuid::new_v4().to_string();
        r.operation = create(&format!("Conversation {n}"));
        let receipt = f.service.change_conversation(&f.session, &r).unwrap();
        r.expected_catalog_revision = receipt.catalog_revision;
        r.expected_selection_revision = receipt.selection_revision;
        r.expected_conversation_id = Some(receipt.selected_conversation_id);
    }
    let c = f.list();
    assert_eq!(c.conversations.len(), LIMIT);
    assert_eq!(c.limit, LIMIT);
    r.command_id = Uuid::new_v4().to_string();
    r.operation = create("Beyond bound");
    assert!(f.service.change_conversation(&f.session, &r).is_err());
    assert!(f
        .service
        .conversation_receipt(&f.session, &r)
        .unwrap()
        .is_none());
    assert_eq!(f.list().conversations.len(), LIMIT);
    assert_eq!(f.list().revision, LIMIT as u64);
}
#[test]
fn secrets_are_redacted_before_conversation_and_plan_records_are_persisted() {
    let f = Fixture::new();
    let secret = "sk-abcdefghijklmnopqrstuvwxyz";
    let r = f.request(ConversationOperation::Create {
        title: format!("Label {secret}"),
        objective: format!("Objective {secret}"),
        supervisor_provider: ProviderKind::Codex,
    });
    let receipt = f.service.change_conversation(&f.session, &r).unwrap();
    let c = f.list();
    assert!(c.conversations[0].title_redacted);
    assert!(!c.conversations[0].title.contains(secret));
    for k in [
        key(f.project),
        selection_key(f.project),
        template_key(f.project, receipt.conversation_id),
        crate::plans::projection_key(receipt.team_id),
    ] {
        assert!(!f
            .service
            .store
            .load_projection(&k)
            .unwrap()
            .unwrap()
            .value
            .to_string()
            .contains(secret));
    }
    assert!(
        f.service
            .conversation_receipt(&f.session, &r)
            .unwrap()
            .unwrap()
            .duplicate
    );
}

#[test]
fn legacy_history_exports_original_identity_without_changing_selection_or_execution() {
    let f = Fixture::new();
    let first = f.create("Saved coding objective");
    let second = f.create("Another saved objective");
    let before = f.list();
    let rows = f
        .service
        .legacy_conversation_history(&f.session, f.project)
        .unwrap();
    assert_eq!(rows.len(), 2);
    let imported = rows
        .iter()
        .find(|r| r.conversation_id == first.conversation_id)
        .unwrap();
    assert_eq!(imported.team_id, first.team_id);
    assert_eq!(imported.title, "Saved coding objective");
    assert!(!imported.objective.is_empty());
    assert_eq!(
        f.list().selected_conversation_id,
        Some(second.conversation_id)
    );
    assert_eq!(f.list().revision, before.revision);
    assert!(f
        .service
        .project_activity(&f.session, f.project)
        .unwrap()
        .runs
        .is_empty());
    register(
        &f.service,
        &f.session,
        f.dir.path().join("different-project"),
        "Different",
    );
    assert_eq!(
        f.service
            .legacy_conversation_history(&f.session, f.project)
            .unwrap()
            .len(),
        2
    );
}
