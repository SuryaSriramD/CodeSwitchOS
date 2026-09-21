//! Encrypted temporary Stores only. Definitions are inert; no program or provider is opened.
use super::*;
use codeswitch_storage::{InventoryDisposition, InventoryRecordKind, ProjectDeletionInventory};
use serde_json::{json, Value};

fn inventory(f: &Fixture, project: Uuid) -> ProjectDeletionInventory {
    f.service
        .store
        .project_deletion_inventory(&project.to_string())
        .unwrap()
}
fn owned(inv: &ProjectDeletionInventory, kind: InventoryRecordKind, id: &str, project: Uuid) {
    let row = inv
        .records
        .iter()
        .find(|r| r.kind == kind && r.id == id)
        .unwrap();
    assert_eq!(row.disposition, InventoryDisposition::ProjectExclusive);
    assert_eq!(
        row.ownership.as_ref().unwrap().projects,
        vec![project.to_string()]
    );
    assert!(!row.ownership.as_ref().unwrap().application);
}
fn mapped(f: &Fixture, request: &ProjectCheckMutationRequest) {
    let inv = inventory(f, request.expected_project_id);
    let evidence = f
        .service
        .store
        .load_command_evidence(
            &catalog_key(request.expected_project_id),
            &command_key(request.command_id),
        )
        .unwrap()
        .unwrap();
    owned(
        &inv,
        InventoryRecordKind::Projection,
        &catalog_key(request.expected_project_id),
        request.expected_project_id,
    );
    owned(
        &inv,
        InventoryRecordKind::Command,
        &command_key(request.command_id),
        request.expected_project_id,
    );
    assert_eq!(evidence.events.len(), 1);
    owned(
        &inv,
        InventoryRecordKind::Event,
        &evidence.events[0].sequence.to_string(),
        request.expected_project_id,
    );
    assert_eq!(
        evidence.events[0].project_id,
        event_domain(request.expected_project_id)
    );
    if let ProjectCheckOperation::Propose {
        check_id,
        expected_definition_revision,
        ..
    } = request.operation
    {
        owned(
            &inv,
            InventoryRecordKind::Projection,
            &definition_key(
                request.expected_project_id,
                check_id,
                expected_definition_revision + 1,
            ),
            request.expected_project_id,
        );
    }
    // Project navigation has its own excluded repository references. Check
    // records must not add references from their inert definition strings.
    let mut scan = f
        .service
        .store
        .begin_deletion_inventory(&request.expected_project_id.to_string())
        .unwrap();
    loop {
        let page = scan.next_page(128).unwrap();
        for reference in page.resource_references {
            assert!(
                !reference.record_id.starts_with("project.check.")
                    && !reference.record_id.starts_with("project-check:")
            );
            assert!(
                !(reference.record_kind == InventoryRecordKind::Event
                    && reference.record_id == evidence.events[0].sequence.to_string())
            );
        }
        if page.complete {
            break;
        }
    }
    assert!(!inv.confirmation_available && !inv.domain_coverage_complete && !inv.live_work_settled);
}
fn mutate(f: &Fixture, request: &ProjectCheckMutationRequest) -> ProjectCheckReceipt {
    let result = f.send(request);
    mapped(f, request);
    result
}
fn exact_operation(
    f: &Fixture,
    check: Uuid,
    kind: CheckOperationKind,
) -> ProjectCheckMutationRequest {
    let view = f.view();
    let h = view.checks.iter().find(|h| h.check_id == check).unwrap();
    let (definition_revision, definition_hash) = (h.version.revision, h.version.hash.clone());
    let operation = match kind {
        CheckOperationKind::Approve => ProjectCheckOperation::Approve {
            check_id: check,
            definition_revision,
            definition_hash,
        },
        CheckOperationKind::Disable => ProjectCheckOperation::Disable {
            check_id: check,
            definition_revision,
            definition_hash,
        },
        CheckOperationKind::Revoke => ProjectCheckOperation::Revoke {
            check_id: check,
            definition_revision,
            definition_hash,
        },
        _ => panic!("explicit operation fixture"),
    };
    f.request(operation)
}
/// Independently construct the previous serialized first-proposal format.
fn old_proposal(f: &Fixture, request: &ProjectCheckMutationRequest) -> (Value, Value, NewEvent) {
    let ProjectCheckOperation::Propose {
        check_id,
        expected_definition_revision: 0,
        definition,
    } = &request.operation
    else {
        panic!("first proposal fixture")
    };
    let provenance = json!({"actor":"user","coreInstance":f.session.instance(),"coreGeneration":f.session.generation()});
    let hash = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&(
                "project-check-definition-v1",
                f.project,
                *check_id,
                1u64,
                definition
            ))
            .unwrap()
        )
    );
    let request_digest = format!("{:x}", Sha256::digest(serde_json::to_vec(request).unwrap()));
    let head = json!({"definitionRevision":1,"definitionHash":hash,"proposalCommandId":request.command_id,"authorizationGeneration":1,"status":"draft","approval":null,"revokedVersions":[]});
    let catalog = json!({"revision":1,"projectId":f.project,"checks":{check_id.to_string():head},"commandId":request.command_id,"requestDigest":request_digest,"operation":"propose","checkId":check_id,"provenance":provenance});
    let stored = json!({"projectId":f.project,"checkId":check_id,"revision":1,"hash":hash,"definition":definition,"proposedBy":provenance,"commandId":request.command_id});
    let event = NewEvent::new(
        event_domain(f.project),
        "projectCheckCatalogChanged",
        json!({"projectId":f.project,"catalogRevision":1,"commandId":request.command_id,"requestDigest":request_digest,"checkId":check_id,"definitionRevision":1,"definitionHash":hash,"authorizationGeneration":1,"status":"draft","operation":"propose","provenance":provenance}),
    );
    (catalog, stored, event)
}
fn write_legacy(f: &Fixture, request: &ProjectCheckMutationRequest, wrong_event: bool) {
    let (catalog, definition, mut event) = old_proposal(f, request);
    if wrong_event {
        event.project_id = event_domain(Uuid::new_v4());
    }
    let ProjectCheckOperation::Propose { check_id, .. } = request.operation else {
        unreachable!()
    };
    f.service
        .store
        .commit_with_updates(
            &catalog_key(f.project),
            0,
            &command_key(request.command_id),
            &catalog,
            &[event],
            &[ProjectionUpdate {
                key: definition_key(f.project, check_id, 1),
                expected_revision: 0,
                value: definition,
            }],
            &selected(
                &f.service,
                &f.session,
                f.project,
                request.expected_project_revision,
            )
            .unwrap(),
        )
        .unwrap();
}
struct FaultReset;
impl Drop for FaultReset {
    fn drop(&mut self) {
        LOST_ACK.set(false);
        ROLLBACK.with_borrow_mut(|v| *v = None);
    }
}

#[test]
fn fresh_proposal_preserves_exact_old_payloads_and_maps_only_sql_records() {
    let f = Fixture::new();
    let mut request = f.propose(Uuid::new_v4(), 0);
    if let ProjectCheckOperation::Propose { definition, .. } = &mut request.operation {
        definition.program = "/original/repository/provider-owned-store".into();
        definition.args = vec![
            "blob:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            "HOME=/private/provider".into(),
        ];
        definition.relative_cwd = "relative/generated".into();
        definition.required_environment_names = vec!["HOME".into(), "PROVIDER_HOME".into()];
    }
    let before = inventory(&f, f.project).resources;
    let (old_catalog, old_definition, old_event) = old_proposal(&f, &request);
    let result = mutate(&f, &request);
    let proof = f
        .service
        .store
        .load_command_evidence(&catalog_key(f.project), &command_key(request.command_id))
        .unwrap()
        .unwrap();
    assert_eq!(proof.projection, old_catalog);
    assert_eq!(proof.events[0].payload, old_event.payload);
    assert_eq!(proof.events[0].project_id, old_event.project_id);
    assert_eq!(
        f.service
            .store
            .load_projection(&definition_key(f.project, result.check_id, 1))
            .unwrap()
            .unwrap()
            .value,
        old_definition
    );
    assert_eq!(inventory(&f, f.project).resources, before);
    assert!(!result.execution_available);
}

#[test]
fn proposal_update_approval_disable_reapproval_revoke_and_history_keep_exact_ownership() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    let mut commands = vec![];
    commands.push(f.propose(id, 0));
    mutate(&f, commands.last().unwrap());
    for kind in [
        CheckOperationKind::Approve,
        CheckOperationKind::Disable,
        CheckOperationKind::Approve,
    ] {
        commands.push(exact_operation(&f, id, kind));
        mutate(&f, commands.last().unwrap());
    }
    commands.push(f.propose(id, 1));
    mutate(&f, commands.last().unwrap());
    for kind in [CheckOperationKind::Approve, CheckOperationKind::Revoke] {
        commands.push(exact_operation(&f, id, kind));
        mutate(&f, commands.last().unwrap());
    }
    let before = inventory(&f, f.project);
    let history = f
        .service
        .project_check_history(
            &f.session,
            &ProjectCheckHistoryRequest {
                project_id: f.project,
                check_id: id,
                before_revision: None,
                limit: 16,
            },
        )
        .unwrap();
    assert_eq!(history.items.len(), 2);
    assert!(history.items[0].revoked);
    assert!(!history.execution_available);
    for request in commands {
        let saved = f
            .service
            .project_check_receipt(
                &f.session,
                &ProjectCheckReceiptRequest {
                    project_id: f.project,
                    command_id: request.command_id,
                },
            )
            .unwrap()
            .unwrap();
        assert!(saved.duplicate);
        assert!(!saved.execution_available);
        mapped(&f, &request);
    }
    assert_eq!(inventory(&f, f.project), before);
}

#[test]
fn different_projects_have_disjoint_catalog_definition_receipts_and_no_shared_check_resources() {
    let mut f = Fixture::new();
    let first = f.project;
    let a = f.propose(Uuid::new_v4(), 0);
    mutate(&f, &a);
    let second = f.register("second");
    f.project = second;
    let b = f.propose(Uuid::new_v4(), 0);
    mutate(&f, &b);
    let inv = inventory(&f, first);
    let other = inv
        .records
        .iter()
        .find(|r| r.kind == InventoryRecordKind::Command && r.id == command_key(b.command_id))
        .unwrap();
    assert_eq!(other.disposition, InventoryDisposition::OtherProject);
    assert_eq!(
        other.ownership.as_ref().unwrap().projects,
        vec![second.to_string()]
    );
    let before = inventory(&f, first);
    assert!(f
        .service
        .project_check_receipt(
            &f.session,
            &ProjectCheckReceiptRequest {
                project_id: first,
                command_id: a.command_id
            }
        )
        .unwrap()
        .is_some());
    assert_eq!(inventory(&f, first), before);
    f.select(first);
    f.project = first;
    mapped(&f, &a);
    mapped(&f, &b);
}

#[test]
fn legacy_exact_retry_stays_unmapped_then_only_new_approval_is_attributed() {
    let f = Fixture::new();
    let request = f.propose(Uuid::new_v4(), 0);
    write_legacy(&f, &request, false);
    let key = catalog_key(f.project);
    let command = command_key(request.command_id);
    let proof = f
        .service
        .store
        .load_command_evidence(&key, &command)
        .unwrap()
        .unwrap();
    let before = inventory(&f, f.project);
    assert!(f.send(&request).duplicate);
    assert_eq!(inventory(&f, f.project), before);
    let mut changed = request.clone();
    if let ProjectCheckOperation::Propose { definition, .. } = &mut changed.operation {
        definition.title = "Different".into();
    }
    assert!(f
        .service
        .change_project_check_catalog(&f.session, &changed)
        .is_err());
    assert_eq!(inventory(&f, f.project), before);
    let approval = f.approval(
        proof.events[0].payload["checkId"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap(),
    );
    mutate(&f, &approval);
    let after = inventory(&f, f.project);
    for (kind, id) in [
        (InventoryRecordKind::Command, command),
        (
            InventoryRecordKind::Event,
            proof.events[0].sequence.to_string(),
        ),
    ] {
        let row = after
            .records
            .iter()
            .find(|r| r.kind == kind && r.id == id)
            .unwrap();
        assert_eq!(row.disposition, InventoryDisposition::Unmapped);
    }
    let d = definition_key(
        f.project,
        proof.events[0].payload["checkId"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap(),
        1,
    );
    assert_eq!(
        after
            .records
            .iter()
            .find(|r| r.kind == InventoryRecordKind::Projection && r.id == d)
            .unwrap()
            .disposition,
        InventoryDisposition::Unmapped
    );
    assert_eq!(
        f.service
            .store
            .load_command_evidence(&key, &command_key(request.command_id))
            .unwrap()
            .unwrap(),
        proof
    );
}

#[test]
fn actual_post_commit_error_and_store_close_reopen_recover_one_immutable_inventory() {
    let f = Fixture::new();
    let _reset = FaultReset;
    let request = f.propose(Uuid::new_v4(), 0);
    LOST_ACK.set(true);
    assert!(matches!(
        f.service.change_project_check_catalog(&f.session, &request),
        Err(Error::Persistence(_))
    ));
    let before = inventory(&f, f.project);
    let proof = f
        .service
        .store
        .load_command_evidence(&catalog_key(f.project), &command_key(request.command_id))
        .unwrap()
        .unwrap();
    let Fixture {
        dir,
        service,
        session,
        project,
    } = f;
    drop(service);
    let f = Fixture {
        service: CoordinatorService::new(
            Store::open(dir.path().join("checks.db"), &[83; 32]).unwrap(),
        ),
        dir,
        session,
        project,
    };
    assert!(f.send(&request).duplicate);
    mapped(&f, &request);
    assert_eq!(inventory(&f, project), before);
    assert_eq!(
        f.service
            .store
            .load_command_evidence(&catalog_key(project), &command_key(request.command_id))
            .unwrap()
            .unwrap(),
        proof
    );
}

#[test]
fn immutable_companion_collision_fails_atomically_without_new_catalog_command_or_event() {
    let f = Fixture::new();
    mutate(&f, &f.propose(Uuid::new_v4(), 0));
    let id = Uuid::new_v4();
    let request = f.propose(id, 0);
    let original = f
        .service
        .store
        .load_projection(&catalog_key(f.project))
        .unwrap();
    f.service
        .store
        .commit(
            &definition_key(f.project, id, 1),
            0,
            "preexisting-definition",
            &json!({"occupied":true}),
            &[],
        )
        .unwrap();
    let before = inventory(&f, f.project);
    let outbox = f.facts();
    assert!(matches!(
        f.service.change_project_check_catalog(&f.session, &request),
        Err(Error::Persistence(_))
    ));
    assert_eq!(inventory(&f, f.project), before);
    assert_eq!(f.facts(), outbox);
    assert!(f
        .service
        .store
        .load_command_evidence(&catalog_key(f.project), &command_key(request.command_id))
        .unwrap()
        .is_none());
    assert_eq!(
        f.service
            .store
            .load_projection(&catalog_key(f.project))
            .unwrap(),
        original
    );
}

#[test]
fn stale_revision_actor_and_core_failures_add_no_ownership() {
    let f = Fixture::new();
    let first = f.propose(Uuid::new_v4(), 0);
    mutate(&f, &first);
    let before = inventory(&f, f.project);
    let mut stale = f.propose(Uuid::new_v4(), 0);
    stale.expected_catalog_revision = 0;
    assert!(f
        .service
        .change_project_check_catalog(&f.session, &stale)
        .is_err());
    let mut selected = f.propose(Uuid::new_v4(), 0);
    selected.expected_project_revision += 1;
    assert!(f
        .service
        .change_project_check_catalog(&f.session, &selected)
        .is_err());
    assert!(f
        .service
        .execute_project_check(
            &f.session,
            &ProjectCheckCommand {
                actor: Actor::Simulator,
                request: f.propose(Uuid::new_v4(), 0)
            }
        )
        .is_err());
    assert_eq!(inventory(&f, f.project), before);
    let request = f.propose(Uuid::new_v4(), 0);
    let _new = f.service.begin_execution_lifecycle().unwrap();
    let after_core = inventory(&f, f.project);
    assert!(f
        .service
        .change_project_check_catalog(&f.session, &request)
        .is_err());
    assert_eq!(inventory(&f, f.project), after_core);
}

#[test]
fn current_project_companion_without_original_source_cannot_attribute_a_fresh_check() {
    let f = Fixture::new();
    let mut request = f.propose(Uuid::new_v4(), 0);
    let current = f
        .service
        .store
        .load_projection(PROJECTION_KEY)
        .unwrap()
        .unwrap();
    let mut value = current.value;
    value["snapshot"]["revision"] = json!(current.revision + 1);
    value["lastCommandDigest"] = json!("f".repeat(64));
    f.service
        .store
        .commit_with_updates(
            "foreign-project-head",
            0,
            "foreign-project-command",
            &json!({}),
            &[],
            &[ProjectionUpdate {
                key: PROJECTION_KEY.into(),
                expected_revision: current.revision,
                value,
            }],
            &[],
        )
        .unwrap();
    request.expected_project_revision = current.revision + 1;
    // The ordinary selected-project guard can still observe this shape; the new
    // original source proof must refuse attributing its next command.
    assert!(selected(
        &f.service,
        &f.session,
        f.project,
        request.expected_project_revision
    )
    .is_ok());
    let before = inventory(&f, f.project);
    assert!(f
        .service
        .change_project_check_catalog(&f.session, &request)
        .is_err());
    assert_eq!(inventory(&f, f.project), before);
}

#[test]
fn forged_current_catalog_and_rollback_do_not_gain_new_inventory() {
    for rollback in [false, true] {
        let f = Fixture::new();
        let _reset = FaultReset;
        let id = Uuid::new_v4();
        let proposal = f.propose(id, 0);
        mutate(&f, &proposal);
        mutate(&f, &f.approval(id));
        let mut request = f.propose(Uuid::new_v4(), 0);
        if rollback {
            ROLLBACK.with_borrow_mut(|r| *r = Some((f.project, proposal.command_id)));
            request.expected_catalog_revision = 1;
        } else {
            let key = catalog_key(f.project);
            let mut value = f
                .service
                .store
                .load_projection(&key)
                .unwrap()
                .unwrap()
                .value;
            value["revision"] = json!(3);
            f.service
                .store
                .commit(&key, 2, "foreign-check-catalog", &value, &[])
                .unwrap();
            request.expected_catalog_revision = 3;
        }
        let before = inventory(&f, f.project);
        assert!(f
            .service
            .change_project_check_catalog(&f.session, &request)
            .is_err());
        assert_eq!(inventory(&f, f.project), before);
    }
}

#[test]
fn changed_definition_cannot_be_approved_or_reclassified_by_a_new_receipt() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    mutate(&f, &f.propose(id, 0));
    let approval = f.approval(id);
    let key = definition_key(f.project, id, 1);
    let mut value = f
        .service
        .store
        .load_projection(&key)
        .unwrap()
        .unwrap()
        .value;
    value["definition"]["program"] = json!("changed");
    f.service
        .store
        .commit(&key, 1, "definition-tamper", &value, &[])
        .unwrap();
    let before = inventory(&f, f.project);
    assert!(f
        .service
        .change_project_check_catalog(&f.session, &approval)
        .is_err());
    assert_eq!(inventory(&f, f.project), before);
}

#[test]
fn simultaneous_duplicate_proposal_has_one_event_and_one_exact_ownership_commit() {
    let f = Fixture::new();
    let request = f.propose(Uuid::new_v4(), 0);
    let other =
        CoordinatorService::new(Store::open(f.dir.path().join("checks.db"), &[83; 32]).unwrap());
    let barrier = std::sync::Barrier::new(2);
    let (a, b) = std::thread::scope(|s| {
        let one = s.spawn(|| {
            barrier.wait();
            f.service.change_project_check_catalog(&f.session, &request)
        });
        let two = s.spawn(|| {
            barrier.wait();
            other.change_project_check_catalog(&f.session, &request)
        });
        (one.join().unwrap().unwrap(), two.join().unwrap().unwrap())
    });
    assert_ne!(a.duplicate, b.duplicate);
    assert_eq!(a.source, b.source);
    assert_eq!(a.catalog_revision, 1);
    mapped(&f, &request);
    assert_eq!(
        f.service
            .store
            .replay(&event_domain(f.project), 0, 10)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn wrong_original_event_project_cannot_be_retried_or_used_as_new_catalog_source() {
    let f = Fixture::new();
    let request = f.propose(Uuid::new_v4(), 0);
    write_legacy(&f, &request, true);
    let before = inventory(&f, f.project);
    assert!(f
        .service
        .change_project_check_catalog(&f.session, &request)
        .is_err());
    let fresh = ProjectCheckMutationRequest {
        command_id: Uuid::new_v4(),
        expected_catalog_revision: 1,
        ..request
    };
    assert!(f
        .service
        .change_project_check_catalog(&f.session, &fresh)
        .is_err());
    assert_eq!(inventory(&f, f.project), before);
}

#[test]
fn original_coordinator_project_receipt_supports_new_check_mapping_without_project_backfill() {
    let dir = tempfile::tempdir().unwrap();
    let service =
        CoordinatorService::new(Store::open(dir.path().join("checks.db"), &[83; 32]).unwrap());
    let session = service.begin_execution_lifecycle().unwrap();
    let command = crate::Command {
        command_id: Uuid::new_v4().to_string(),
        expected_revision: 0,
        actor: Actor::User,
        operation: crate::Operation::CreateProject {
            name: "Original Coordinator project".into(),
            root_path: dir.path().to_str().unwrap().into(),
        },
    };
    let snapshot = service.execute(command.clone()).unwrap();
    let project = snapshot.project.unwrap().id.parse().unwrap();
    let f = Fixture {
        dir,
        service,
        session,
        project,
    };
    let original = f
        .service
        .store
        .load_command_evidence(PROJECTION_KEY, &command.command_id)
        .unwrap()
        .unwrap();
    let request = f.propose(Uuid::new_v4(), 0);
    mutate(&f, &request);
    let inv = inventory(&f, project);
    let row = inv
        .records
        .iter()
        .find(|r| r.kind == InventoryRecordKind::Command && r.id == command.command_id)
        .unwrap();
    assert_eq!(row.disposition, InventoryDisposition::Unmapped);
    assert_eq!(
        f.service
            .store
            .load_command_evidence(PROJECTION_KEY, &command.command_id)
            .unwrap()
            .unwrap(),
        original
    );
}
