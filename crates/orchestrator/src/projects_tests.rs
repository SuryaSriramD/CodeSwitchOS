use super::*;
use crate::{Actor, Command, Operation, Provider};
use codeswitch_storage::Store;

struct Fixture {
    dir: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let service =
            CoordinatorService::new(Store::open(dir.path().join("history.db"), &[41; 32]).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        Self {
            dir,
            service,
            session,
        }
    }
    fn register(&self, name: &str) -> OpenProjectRequest {
        let path = self.dir.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
        let catalog = self.service.project_catalog(&self.session).unwrap();
        OpenProjectRequest {
            command_id: Uuid::new_v4().to_string(),
            expected_project_id: catalog.selected_project_id,
            expected_project_revision: catalog.project_revision,
            expected_catalog_revision: catalog.revision,
            operation: ProjectOpenOperation::Register {
                name: name.into(),
                root_path: path.to_str().unwrap().into(),
            },
        }
    }
    fn select(&self, id: Uuid) -> OpenProjectRequest {
        let catalog = self.service.project_catalog(&self.session).unwrap();
        OpenProjectRequest {
            command_id: Uuid::new_v4().to_string(),
            expected_project_id: catalog.selected_project_id,
            expected_project_revision: catalog.project_revision,
            expected_catalog_revision: catalog.revision,
            operation: ProjectOpenOperation::Select { project_id: id },
        }
    }
    fn remove(&self, id: Uuid) -> OpenProjectRequest {
        let mut request = self.select(id);
        request.operation = ProjectOpenOperation::Remove { project_id: id };
        request
    }
    fn simulate(&self, objective: &str) -> AppSnapshot {
        crate::simulation_commands::tests::execute_fixture(
            &self.service,
            &self.session,
            Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: self.service.snapshot().unwrap().revision,
                actor: Actor::User,
                operation: Operation::ProposeDemoPlan {
                    objective: objective.into(),
                    supervisor_provider: Provider::Claude,
                    worker_providers: [Provider::Codex; 2],
                },
            },
        )
        .unwrap()
    }
}

#[test]
fn removal_preserves_files_history_and_restores_identity_when_folder_reopens() {
    let f = Fixture::new();
    let first_request = f.register("First");
    let first = f
        .service
        .open_project_fixture(&f.session, &first_request)
        .unwrap();
    let before = f.simulate("Keep the original project conversation");
    let root = f.dir.path().join("First");
    std::fs::write(root.join("keep.txt"), "User source remains intact").unwrap();
    let second = f
        .service
        .open_project_fixture(&f.session, &f.register("Second"))
        .unwrap();
    let request = f.remove(first.project_id);
    let removed = f
        .service
        .open_project_fixture(&f.session, &request)
        .unwrap();
    assert_eq!(removed.project_id, second.project_id);
    let catalog = f.service.project_catalog(&f.session).unwrap();
    assert_eq!(catalog.projects.len(), 1);
    assert_eq!(catalog.selected_project_id, Some(second.project_id));
    assert_eq!(
        std::fs::read_to_string(root.join("keep.txt")).unwrap(),
        "User source remains intact"
    );
    assert!(f
        .service
        .open_project_fixture(&f.session, &f.select(first.project_id))
        .is_err());
    // A current authority check still works after the no-selection-change write.
    assert!(authenticated_current_project(&f.service.store, second.project_id).is_ok());
    let restored = f
        .service
        .open_project_fixture(&f.session, &f.register("First"))
        .unwrap();
    assert_eq!(restored.project_id, first.project_id);
    let after = f.service.snapshot().unwrap();
    assert_eq!(json(&after.team).unwrap(), json(&before.team).unwrap());
    assert_eq!(json(&after.events).unwrap(), json(&before.events).unwrap());
    assert_eq!(
        f.service
            .project_catalog(&f.session)
            .unwrap()
            .projects
            .len(),
        2
    );
    // Retrying the original removal acknowledges its saved result; it must not
    // remove the restored project or navigate away from it.
    assert!(
        f.service
            .open_project_fixture(&f.session, &request)
            .unwrap()
            .duplicate
    );
    assert!(
        f.service
            .project_open_receipt(&f.session, &request)
            .unwrap()
            .unwrap()
            .duplicate
    );
    assert_eq!(
        f.service.snapshot().unwrap().revision,
        restored.project_revision
    );
    assert_eq!(
        f.service
            .project_catalog(&f.session)
            .unwrap()
            .projects
            .len(),
        2
    );
}

#[test]
fn removal_of_missing_folder_is_allowed_but_current_or_stale_removal_is_rejected() {
    let f = Fixture::new();
    let first = f
        .service
        .open_project_fixture(&f.session, &f.register("First"))
        .unwrap();
    assert!(f
        .service
        .open_project_fixture(&f.session, &f.remove(first.project_id))
        .is_err());
    let second = f
        .service
        .open_project_fixture(&f.session, &f.register("Second"))
        .unwrap();
    let stale = f.remove(first.project_id);
    f.service
        .open_project_fixture(&f.session, &f.select(second.project_id))
        .unwrap();
    assert!(f.service.open_project_fixture(&f.session, &stale).is_err());
    std::fs::remove_dir(f.dir.path().join("First")).unwrap();
    f.service
        .open_project_fixture(&f.session, &f.remove(first.project_id))
        .unwrap();
    assert_eq!(
        f.service
            .project_catalog(&f.session)
            .unwrap()
            .projects
            .len(),
        1
    );
}

#[test]
fn removal_requires_background_terminal_or_agent_writer_to_release_ownership() {
    let f = Fixture::new();
    let first = f
        .service
        .open_project_fixture(&f.session, &f.register("First"))
        .unwrap();
    git2::Repository::init(f.dir.path().join("First")).unwrap();
    let writer = f
        .service
        .reserve_direct_chat_writer(
            &f.session,
            first.project_id,
            first.project_revision,
            Uuid::new_v4(),
        )
        .unwrap();
    f.service
        .open_project_fixture(&f.session, &f.register("Second"))
        .unwrap();
    let error = f
        .service
        .open_project_fixture(&f.session, &f.remove(first.project_id))
        .unwrap_err();
    assert!(error
        .to_string()
        .contains("Stop this project's terminal or agent"));
    assert_eq!(
        f.service
            .project_catalog(&f.session)
            .unwrap()
            .projects
            .len(),
        2
    );
    f.service
        .finish_direct_chat_writer(&f.session, &writer, true)
        .unwrap();
    f.service
        .open_project_fixture(&f.session, &f.remove(first.project_id))
        .unwrap();
    assert_eq!(
        f.service
            .project_catalog(&f.session)
            .unwrap()
            .projects
            .len(),
        1
    );
}

#[test]
fn external_worker_ownership_is_bound_to_its_project_even_after_the_team_stops() {
    use crate::execution::{
        ConnectionBinding, ExecutionCommand, ExecutionOperation, RunBindings, SupervisorBinding,
    };
    use crate::plans::{PlanActor, PlanCommand, PlanOperation, PlanRegistry};
    use codeswitch_providers::ProviderKind;
    let f = Fixture::new();
    let first = f
        .service
        .open_project_fixture(&f.session, &f.register("First"))
        .unwrap();
    let second = f
        .service
        .open_project_fixture(&f.session, &f.register("Second"))
        .unwrap();
    let reserve = |project, name: &str| {
        let team = Uuid::new_v4();
        let plans = PlanRegistry::new(&f.service.store);
        plans
            .execute(
                &f.session,
                &PlanCommand {
                    command_id: Uuid::new_v4().to_string(),
                    expected_revision: 0,
                    team_id: team,
                    actor: PlanActor::User,
                    operation: PlanOperation::Register {
                        project_id: project,
                        conversation_id: Uuid::new_v4(),
                        supervisor_id: Uuid::new_v4(),
                        supervisor_provider: ProviderKind::Codex,
                        objective: "External worker ownership".into(),
                    },
                },
            )
            .unwrap();
        let root = f.dir.path().join(name);
        std::fs::create_dir(&root).unwrap();
        let core = ExecutionAuthority::new(&f.service.store);
        core.execute(
            &f.session,
            &ExecutionCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: core.snapshot().unwrap().revision,
                operation: ExecutionOperation::ReserveWriter {
                    run_id: Uuid::new_v4(),
                    root,
                    bindings: RunBindings {
                        assignment_id: Uuid::new_v4(),
                        assignment_generation: 1,
                        policy_revision: 1,
                        runner_instance: Uuid::new_v4(),
                        connection: ConnectionBinding {
                            id: Uuid::new_v4(),
                            generation: 1,
                            provider: ProviderKind::Codex,
                            account_fingerprint: "a".repeat(64),
                            runtime_version: "test".into(),
                            configuration_digest: "b".repeat(64),
                        },
                        supervisor: Some(SupervisorBinding {
                            team_id: team,
                            generation: 1,
                            approved_plan_revision: 1,
                        }),
                    },
                },
            },
        )
        .unwrap();
        plans
            .execute(
                &f.session,
                &PlanCommand {
                    command_id: Uuid::new_v4().to_string(),
                    expected_revision: 1,
                    team_id: team,
                    actor: PlanActor::User,
                    operation: PlanOperation::Stop,
                },
            )
            .unwrap();
    };
    // A writer in another project's external working copy is not a blocker.
    reserve(second.project_id, "external-second-worker");
    f.service
        .open_project_fixture(&f.session, &f.remove(first.project_id))
        .unwrap();
    f.service
        .open_project_fixture(&f.session, &f.register("First"))
        .unwrap();
    f.service
        .open_project_fixture(&f.session, &f.select(second.project_id))
        .unwrap();
    // Stopping a team does not settle its already-held writer reservation.
    reserve(first.project_id, "external-first-worker");
    let error = f
        .service
        .open_project_fixture(&f.session, &f.remove(first.project_id))
        .unwrap_err();
    assert!(error
        .to_string()
        .contains("Stop this project's terminal or agent"));
    assert_eq!(
        f.service
            .project_catalog(&f.session)
            .unwrap()
            .projects
            .len(),
        2
    );
}

#[test]
fn legacy_project_is_read_without_migration_and_roundtrip_preserves_its_history() {
    let f = Fixture::new();
    f.service
        .execute(Command {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: 0,
            actor: Actor::User,
            operation: Operation::CreateProject {
                name: "Original".into(),
                root_path: f.dir.path().to_str().unwrap().into(),
            },
        })
        .unwrap();
    let before = f.simulate("Original scoped objective");
    let a = parse_id(&before.project.as_ref().unwrap().id).unwrap();
    let catalog = f.service.project_catalog(&f.session).unwrap();
    assert_eq!(catalog.revision, 0);
    assert_eq!(catalog.projects.len(), 1);
    assert!(f.service.store.load_projection(KEY).unwrap().is_none());
    let b = f
        .service
        .open_project_fixture(&f.session, &f.register("Second"))
        .unwrap();
    let empty = f.service.snapshot().unwrap();
    assert!(empty.team.is_none());
    assert!(empty.events.is_empty());
    assert!(empty.deliveries.is_empty());
    let b_state = f.simulate("Second separate objective");
    f.service
        .open_project_fixture(&f.session, &f.select(a))
        .unwrap();
    let restored = f.service.snapshot().unwrap();
    assert_eq!(json(&restored.team).unwrap(), json(&before.team).unwrap());
    assert_eq!(
        json(&restored.events).unwrap(),
        json(&before.events).unwrap()
    );
    assert_eq!(
        json(&restored.deliveries).unwrap(),
        json(&before.deliveries).unwrap()
    );
    assert!(restored.revision > b_state.revision);
    f.service
        .open_project_fixture(&f.session, &f.select(b.project_id))
        .unwrap();
    assert_eq!(
        json(&f.service.snapshot().unwrap().events).unwrap(),
        json(&b_state.events).unwrap()
    );
    assert_eq!(
        f.service
            .project_catalog(&f.session)
            .unwrap()
            .projects
            .len(),
        2
    );
}

#[test]
fn saved_command_reconciliation_never_reselects_or_rereads_an_old_directory() {
    let f = Fixture::new();
    let first = f.register("First");
    let saved = f.service.open_project_fixture(&f.session, &first).unwrap();
    let second = f
        .service
        .open_project_fixture(&f.session, &f.register("Second"))
        .unwrap();
    if let ProjectOpenOperation::Register { root_path, .. } = &first.operation {
        std::fs::remove_dir(root_path).unwrap();
    }
    let recovered = f
        .service
        .project_open_receipt(&f.session, &first)
        .unwrap()
        .unwrap();
    assert!(recovered.duplicate);
    assert_eq!(recovered.project_id, saved.project_id);
    assert!(
        f.service
            .open_project_fixture(&f.session, &first)
            .unwrap()
            .duplicate
    );
    assert_eq!(
        f.service
            .project_catalog(&f.session)
            .unwrap()
            .selected_project_id,
        Some(second.project_id)
    );
    assert_eq!(
        f.service.snapshot().unwrap().revision,
        second.project_revision
    );
    let mut changed = first.clone();
    changed.operation = ProjectOpenOperation::Select {
        project_id: saved.project_id,
    };
    assert!(f
        .service
        .project_open_receipt(&f.session, &changed)
        .is_err());
    assert!(f
        .service
        .open_project_fixture(&f.session, &changed)
        .is_err());
}

#[test]
fn canonical_duplicate_keeps_identity_and_does_not_rename_or_duplicate_project() {
    let f = Fixture::new();
    let first = f.register("First");
    let saved = f.service.open_project_fixture(&f.session, &first).unwrap();
    let mut alias = f.register("Other");
    if let ProjectOpenOperation::Register { root_path, name } = &mut alias.operation {
        *root_path = f
            .dir
            .path()
            .join("First")
            .join(".")
            .to_str()
            .unwrap()
            .into();
        *name = "Different name".into();
    }
    assert_eq!(
        f.service
            .open_project_fixture(&f.session, &alias)
            .unwrap()
            .project_id,
        saved.project_id
    );
    let catalog = f.service.project_catalog(&f.session).unwrap();
    assert_eq!(catalog.projects.len(), 1);
    assert_eq!(catalog.projects[0].name, "First");
}

#[test]
fn current_core_selection_and_catalog_revisions_fence_mutation() {
    let f = Fixture::new();
    let stale = f.register("First");
    f.service
        .open_project_fixture(&f.session, &f.register("Second"))
        .unwrap();
    assert!(f.service.open_project_fixture(&f.session, &stale).is_err());
    let mut request = f.register("Third");
    request.expected_catalog_revision = 0;
    assert!(f
        .service
        .open_project_fixture(&f.session, &request)
        .is_err());
    request = f.register("Fourth");
    request.expected_project_id = None;
    assert!(f
        .service
        .open_project_fixture(&f.session, &request)
        .is_err());
    let execution_before = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap()
        .revision;
    f.service
        .open_project_fixture(&f.session, &f.register("Fifth"))
        .unwrap();
    assert_eq!(
        ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap()
            .revision,
        execution_before
    );
    let fresh = f.service.begin_execution_lifecycle().unwrap();
    assert!(f.service.project_catalog(&f.session).is_err());
    assert!(f.service.open_project_fixture(&f.session, &stale).is_err());
    assert_eq!(f.service.project_catalog(&fresh).unwrap().projects.len(), 2);
}

#[test]
fn encrypted_reopen_preserves_catalog_and_saved_project_without_replaying_selection() {
    let f = Fixture::new();
    let a_request = f.register("First");
    let a = f
        .service
        .open_project_fixture(&f.session, &a_request)
        .unwrap();
    let original = f.simulate("Encrypted original objective");
    f.service
        .open_project_fixture(&f.session, &f.register("Second"))
        .unwrap();
    let directory = f.dir;
    drop(f.service);
    let service = CoordinatorService::new(
        Store::open(directory.path().join("history.db"), &[41; 32]).unwrap(),
    );
    let session = service.begin_execution_lifecycle().unwrap();
    let catalog = service.project_catalog(&session).unwrap();
    assert_ne!(catalog.selected_project_id, Some(a.project_id));
    assert!(service
        .project_open_receipt(&session, &a_request)
        .unwrap()
        .is_some());
    service
        .open_project_fixture(
            &session,
            &OpenProjectRequest {
                command_id: Uuid::new_v4().to_string(),
                expected_project_id: catalog.selected_project_id,
                expected_project_revision: catalog.project_revision,
                expected_catalog_revision: catalog.revision,
                operation: ProjectOpenOperation::Select {
                    project_id: a.project_id,
                },
            },
        )
        .unwrap();
    assert_eq!(
        json(&service.snapshot().unwrap().events).unwrap(),
        json(&original.events).unwrap()
    );
}

#[test]
fn changed_archived_metadata_is_not_restored_from_an_unauthenticated_projection() {
    let f = Fixture::new();
    let a = f
        .service
        .open_project_fixture(&f.session, &f.register("First"))
        .unwrap();
    f.service
        .open_project_fixture(&f.session, &f.register("Second"))
        .unwrap();
    let key = archive_key(&a.project_id.to_string());
    let mut archived = f.service.store.load_projection(&key).unwrap().unwrap();
    archived.value["state"]["eventWatermark"] = serde_json::json!(123456);
    f.service
        .store
        .commit(
            &key,
            archived.revision,
            "tamper-archive",
            &archived.value,
            &[],
        )
        .unwrap();
    assert!(f
        .service
        .open_project_fixture(&f.session, &f.select(a.project_id))
        .is_err());
}

#[test]
fn an_intact_older_archive_cannot_replace_newer_authenticated_project_history() {
    let f = Fixture::new();
    let a = f
        .service
        .open_project_fixture(&f.session, &f.register("First"))
        .unwrap();
    f.simulate("Original history");
    let b = f
        .service
        .open_project_fixture(&f.session, &f.register("Second"))
        .unwrap();
    let key = archive_key(&a.project_id.to_string());
    let original = f.service.store.load_projection(&key).unwrap().unwrap();
    f.service
        .open_project_fixture(&f.session, &f.select(a.project_id))
        .unwrap();
    f.simulate("Newer history must survive");
    f.service
        .open_project_fixture(&f.session, &f.select(b.project_id))
        .unwrap();
    let latest = f.service.store.load_projection(&key).unwrap().unwrap();
    assert!(latest.revision > original.revision);
    f.service
        .store
        .commit(
            &key,
            latest.revision,
            "replay-old-archive",
            &original.value,
            &[],
        )
        .unwrap();
    assert!(f
        .service
        .open_project_fixture(&f.session, &f.select(a.project_id))
        .is_err());
    assert_eq!(
        f.service
            .project_catalog(&f.session)
            .unwrap()
            .selected_project_id,
        Some(b.project_id)
    );
}

#[test]
fn scoped_search_rejects_old_project_and_old_revision_after_navigation() {
    let f = Fixture::new();
    let a = f
        .service
        .open_project_fixture(&f.session, &f.register("First"))
        .unwrap();
    let state = f.simulate("Original searchable objective");
    let query = ProjectEvidenceRequest {
        expected_project_id: a.project_id,
        expected_project_revision: state.revision,
        query: "deterministic".into(),
    };
    assert!(!f
        .service
        .project_evidence(&f.session, &query)
        .unwrap()
        .events
        .is_empty());
    let b = f
        .service
        .open_project_fixture(&f.session, &f.register("Second"))
        .unwrap();
    assert!(f.service.project_evidence(&f.session, &query).is_err());
    let response = f
        .service
        .project_evidence(
            &f.session,
            &ProjectEvidenceRequest {
                expected_project_id: b.project_id,
                expected_project_revision: b.project_revision,
                query: "deterministic".into(),
            },
        )
        .unwrap();
    assert!(response.events.is_empty());
    assert_eq!(response.project_id, b.project_id);
}

#[test]
fn registration_validates_directory_and_capacity_without_creating_files() {
    let f = Fixture::new();
    let mut invalid_request = f.register("First");
    invalid_request.operation = ProjectOpenOperation::Register {
        name: "Wrong".into(),
        root_path: "relative".into(),
    };
    assert!(f
        .service
        .open_project_fixture(&f.session, &invalid_request)
        .is_err());
    for n in 0..MAX_PROJECTS {
        f.service
            .open_project_fixture(&f.session, &f.register(&format!("Project{n}")))
            .inspect_err(|_| {
                let _ = std::io::Write::write_fmt(
                    &mut std::io::stderr(),
                    format_args!("project capacity fixture failed: zero_based_ordinal={n}\n"),
                );
            })
            .unwrap();
    }
    assert!(f
        .service
        .open_project_fixture(&f.session, &f.register("OverLimit"))
        .is_err());
    assert_eq!(
        f.service
            .project_catalog(&f.session)
            .unwrap()
            .projects
            .len(),
        MAX_PROJECTS
    );
}

#[test]
fn concurrent_commands_with_one_revision_commit_only_one_selection() {
    use std::sync::{Arc, Barrier};
    let f = Fixture::new();
    let a = f.register("First");
    let b = f.register("Second");
    let service = Arc::new(f.service);
    let session = Arc::new(f.session);
    let barrier = Arc::new(Barrier::new(3));
    let handles: Vec<_> = [a, b]
        .into_iter()
        .map(|request| {
            let service = Arc::clone(&service);
            let session = Arc::clone(&session);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                service.open_project_fixture(&session, &request).is_ok()
            })
        })
        .collect();
    barrier.wait();
    assert_eq!(
        handles
            .into_iter()
            .map(|h| h.join().unwrap() as usize)
            .sum::<usize>(),
        1
    );
    assert_eq!(service.project_catalog(&session).unwrap().projects.len(), 1);
}

#[test]
fn deletion_inventory_preserves_shared_catalog_and_excluded_repository_references() {
    let f = Fixture::new();
    let a = f
        .service
        .open_project_fixture(&f.session, &f.register("inventory-a"))
        .unwrap();
    let b = f
        .service
        .open_project_fixture(&f.session, &f.register("inventory-b"))
        .unwrap();
    let before = f.service.project_catalog(&f.session).unwrap();
    let preview = f
        .service
        .store
        .project_deletion_inventory(&a.project_id.to_string())
        .unwrap();
    let catalog = preview
        .records
        .iter()
        .find(|r| r.kind == codeswitch_storage::InventoryRecordKind::Projection && r.id == KEY)
        .unwrap();
    assert_eq!(
        catalog.disposition,
        codeswitch_storage::InventoryDisposition::Shared
    );
    assert!(catalog
        .ownership
        .as_ref()
        .unwrap()
        .projects
        .contains(&b.project_id.to_string()));
    assert!(preview.resources.iter().all(|r| r.resource.kind
        == InventoryResourceKind::OriginalRepository
        && !r.physical_state_verified));
    assert!(!preview.confirmation_available);
    let after = f.service.project_catalog(&f.session).unwrap();
    assert_eq!(before.project_revision, after.project_revision);
    assert_eq!(before.selected_project_id, after.selected_project_id);
    assert!(f.dir.path().join("inventory-a").is_dir());
    assert!(f.dir.path().join("inventory-b").is_dir());
}

#[test]
fn pre_inventory_catalog_ack_recovers_unchanged_without_reclassifying_legacy_rows() {
    let f = Fixture::new();
    let request = f.register("legacy-inventory");
    let project = Project {
        id: Uuid::new_v4().to_string(),
        name: "legacy-inventory".into(),
        root_path: std::fs::canonicalize(f.dir.path().join("legacy-inventory"))
            .unwrap()
            .to_str()
            .unwrap()
            .into(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    let receipt = ProjectOpenReceipt {
        command_id: request.command_id.clone(),
        project_id: parse_id(&project.id).unwrap(),
        project_revision: 1,
        catalog_revision: 1,
        duplicate: false,
        execution_available: false,
    };
    let catalog = Catalog {
        revision: 1,
        command_id: request.command_id.clone(),
        request_digest: digest(&request).unwrap(),
        projects: BTreeMap::from([(project.id.clone(), project.clone())]),
        removed_projects: BTreeMap::new(),
        receipt: receipt.clone(),
        archived_digest: None,
    };
    let active = StoredState {
        snapshot: AppSnapshot {
            revision: 1,
            project: Some(project),
            ..AppSnapshot::default()
        },
        last_command_digest: digest(&request).unwrap(),
        event_watermark: 0,
    };
    // Deliberately use the pre-v3 commit API and original fingerprint shape.
    f.service
        .store
        .commit_with_updates(
            KEY,
            0,
            &request.command_id,
            &json(&catalog).unwrap(),
            &[NewEvent::new(
                "application:projects",
                "localProjectSelected",
                json(&receipt).unwrap(),
            )],
            &[ProjectionUpdate {
                key: PROJECTION_KEY.into(),
                expected_revision: 0,
                value: json(&active).unwrap(),
            }],
            &[ProjectionGuard {
                key: execution::KEY.into(),
                expected_revision: f.service.project_core(&f.session).unwrap(),
            }],
        )
        .unwrap();
    let before = f
        .service
        .store
        .project_deletion_inventory(&receipt.project_id.to_string())
        .unwrap();
    let original = f
        .service
        .store
        .load_command_evidence(KEY, &request.command_id)
        .unwrap();
    std::fs::rename(
        f.dir.path().join("legacy-inventory"),
        f.dir.path().join("moved-synthetic-root"),
    )
    .unwrap();
    assert!(
        f.service
            .open_project_fixture(&f.session, &request)
            .unwrap()
            .duplicate
    );
    assert_eq!(
        before,
        f.service
            .store
            .project_deletion_inventory(&receipt.project_id.to_string())
            .unwrap()
    );
    assert_eq!(
        original,
        f.service
            .store
            .load_command_evidence(KEY, &request.command_id)
            .unwrap()
    );
    let mut changed = request.clone();
    if let ProjectOpenOperation::Register { name, .. } = &mut changed.operation {
        *name = "changed".into();
    }
    assert!(f
        .service
        .open_project_fixture(&f.session, &changed)
        .is_err());
}

#[path = "projects_history_tests.rs"]
mod history_tests;
