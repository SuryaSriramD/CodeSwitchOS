//! Fresh ownership and exact legacy recovery through the real dependency writer.
use super::*;
use codeswitch_storage::{
    CommitInventory, InventoryDisposition, InventoryOwnership, InventoryRecordKind,
    InventoryResourceKind, NativeNamespaceSelection,
};

fn readonly_connection(f: &Fixture) -> rusqlite::Connection {
    let c = rusqlite::Connection::open_with_flags(
        &f.database,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "13".repeat(32)))
        .unwrap();
    c
}

fn counts(f: &Fixture) -> [u64; 5] {
    let c = readonly_connection(f);
    [
        "commands",
        "events",
        "outbox",
        "data_inventory_commits",
        "data_inventory_records",
    ]
    .map(|table| {
        c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    })
}

fn assert_owned(f: &Fixture, receipts: &[DependencyVersionReceipt]) {
    let store = &f.service.store;
    let last = receipts.last().unwrap();
    let project = last
        .record
        .command
        .scope
        .selection
        .expected_project_id
        .to_string();
    let ownership = InventoryOwnership::project(&project);
    let inventory = store.project_deletion_inventory(&project).unwrap();
    for receipt in receipts {
        let original = store
            .authenticated_command_projection(
                &dependencies::edge_key(receipt.record.edge_id),
                &receipt.source.command_id,
            )
            .unwrap()
            .unwrap();
        assert_eq!(original.ownership, ownership);
        assert_eq!(
            original.projection,
            serde_json::to_value(&receipt.record).unwrap()
        );
        // The exact original above authenticates this retained inventory. Check
        // its own references so unrelated writers cannot satisfy the assertion.
        let inventory_json: String = readonly_connection(f)
            .query_row(
                "SELECT inventory_json FROM data_inventory_commits WHERE command_id=?1",
                [&receipt.source.command_id],
                |r| r.get(0),
            )
            .unwrap();
        let original_inventory: CommitInventory = serde_json::from_str(&inventory_json).unwrap();
        assert!(original_inventory.companions.is_empty());
        assert_eq!(original_inventory.primary, original_inventory.command);
        assert_eq!(
            original_inventory.events,
            vec![original_inventory.command.clone()]
        );
        assert_eq!(original_inventory.command.ownership, ownership);
        let mut expected = vec![
            format!(
                "worker.artifact.journal.v1.{}",
                receipt.record.selection.artifact.artifact_id
            ),
            format!(
                "workspace.managed.repository.v1:{}",
                receipt.record.artifact_source.workspace_id
            ),
            format!(
                "workspace.capture.v1.{}",
                receipt.record.artifact_source.baseline.capture_id
            ),
            format!(
                "workspace.preparation.v1.{}",
                receipt.record.artifact_source.job_id
            ),
        ];
        expected.sort();
        assert_eq!(original_inventory.command.resources.len(), expected.len());
        for (resource, identity) in original_inventory.command.resources.iter().zip(expected) {
            assert_eq!(resource.identity, identity);
            assert_eq!(resource.kind, InventoryResourceKind::ManagedResource);
            assert_eq!(resource.bytes, None);
        }
        assert_eq!(
            store
                .event_ownership(receipt.source.event_sequence)
                .unwrap(),
            Some(ownership.clone())
        );
        for (kind, id) in [
            (
                InventoryRecordKind::Command,
                receipt.source.command_id.clone(),
            ),
            (
                InventoryRecordKind::Event,
                receipt.source.event_sequence.to_string(),
            ),
        ] {
            let row = inventory
                .records
                .iter()
                .find(|r| r.kind == kind && r.id == id)
                .unwrap();
            assert_eq!(row.ownership.as_ref(), Some(&ownership));
            assert_eq!(row.disposition, InventoryDisposition::ProjectExclusive);
        }
        let before = counts(f);
        let duplicate = f
            .service
            .artifact_dependencies()
            .change_user(&f.session, &receipt.record.command)
            .unwrap();
        assert!(duplicate.duplicate);
        assert_eq!(
            serde_json::to_value(duplicate.record).unwrap(),
            serde_json::to_value(&receipt.record).unwrap()
        );
        assert_eq!(counts(f), before);
    }
    let head = store
        .authenticated_latest_projection(&dependencies::edge_key(last.record.edge_id))
        .unwrap()
        .unwrap();
    assert_eq!(head.command_id, last.source.command_id);
    assert_eq!(head.ownership, ownership);
    for identity in [
        format!(
            "worker.artifact.journal.v1.{}",
            last.record.selection.artifact.artifact_id
        ),
        format!(
            "workspace.managed.repository.v1:{}",
            last.record.artifact_source.workspace_id
        ),
        format!(
            "workspace.capture.v1.{}",
            last.record.artifact_source.baseline.capture_id
        ),
        format!(
            "workspace.preparation.v1.{}",
            last.record.artifact_source.job_id
        ),
    ] {
        let resource = inventory
            .resources
            .iter()
            .find(|r| r.resource.identity == identity)
            .unwrap();
        assert_eq!(
            resource.resource.kind,
            InventoryResourceKind::ManagedResource
        );
        assert_eq!(resource.resource.bytes, None);
        assert!(resource.referenced_by_projects.contains(&project));
        assert!(!resource.physical_state_verified);
    }
    assert!(!inventory.confirmation_available);
}

#[test]
fn fresh_dependency_select_withdraw_and_invalidate_have_exact_owned_originals() {
    let f = Fixture::with_dependency(true);
    let artifact = producer(&f, 1).remove(0);
    let selected = select(&f, &artifact);
    let withdrawn = change(&f, &selected, false);
    let mut again = select_command(&f, &artifact);
    again.expected_revision = withdrawn.record.revision;
    let reselected = f
        .service
        .artifact_dependencies()
        .change_user(&f.session, &again)
        .unwrap();
    let invalidated = change(&f, &reselected, true);
    assert_eq!(invalidated.record.revision, 4);
    assert_owned(&f, &[selected, withdrawn, reselected, invalidated]);
}

// Replay the exact former writer recipe, with real source/selected guards and
// protected continuity. This creates legacy evidence, never deletes ownership
// from a new record or fabricates a source/currentness proof.
fn legacy_withdraw(f: &Fixture, selected: &DependencyVersionReceipt) -> DependencyVersionCommand {
    let mut command = selected.record.command.clone();
    command.command_id = Uuid::new_v4();
    command.expected_revision = selected.record.revision;
    command.operation = DependencyVersionOperation::Withdraw {
        expected: selected.record.selection.clone(),
    };
    let mut record = selected.record.clone();
    record.revision += 1;
    record.command = command.clone();
    record.state = DependencyVersionState::Withdrawn;
    let store = &f.service.store;
    let gate = store.dispatch_guard().unwrap();
    let guards = crate::worker_repository_input::unique_guards(
        dependencies::selected(&f.service, &f.session, &command.scope).unwrap(),
    )
    .unwrap();
    let value = serde_json::to_value(&record).unwrap();
    store
        .commit_guarded_with_dispatch(
            &gate,
            &dependencies::edge_key(record.edge_id),
            command.expected_revision,
            &format!("artifact-dependency-command:{}", command.command_id),
            &value,
            &[codeswitch_storage::NewEvent::new(
                dependencies::event_domain(record.edge_id),
                "artifactDependencyChanged",
                value.clone(),
            )],
            &guards,
        )
        .unwrap();
    command
}

#[test]
fn legacy_dependency_retry_after_owned_successor_never_backfills_or_hides_cold_blocker() {
    let f = Fixture::with_dependency(true);
    let artifact = producer(&f, 1).remove(0);
    let selected = select(&f, &artifact);
    let legacy = legacy_withdraw(&f, &selected);
    let service = f.service.artifact_dependencies();
    let old = service.receipt(&f.session, &legacy).unwrap().unwrap();
    let key = dependencies::edge_key(old.record.edge_id);
    let original = f
        .service
        .store
        .load_command_evidence(&key, &old.source.command_id)
        .unwrap()
        .unwrap();
    let before = counts(&f);
    assert!(service.change_user(&f.session, &legacy).unwrap().duplicate);
    assert_eq!(counts(&f), before);
    let mut successor = select_command(&f, &artifact);
    successor.expected_revision = old.record.revision;
    let current = service.change_user(&f.session, &successor).unwrap();
    assert_owned(&f, std::slice::from_ref(&current));
    let before = counts(&f);
    let recovered = service.change_user(&f.session, &legacy).unwrap();
    assert!(recovered.duplicate);
    assert_eq!(
        serde_json::to_value(recovered.record).unwrap(),
        serde_json::to_value(&old.record).unwrap()
    );
    let mut changed = legacy.clone();
    changed.operation = DependencyVersionOperation::Invalidate {
        expected: old.record.selection.clone(),
        reason: DependencyInvalidationReason::ContractChanged,
    };
    assert!(service.change_user(&f.session, &changed).is_err());
    assert_eq!(
        f.service
            .store
            .load_command_evidence(&key, &old.source.command_id)
            .unwrap()
            .unwrap(),
        original
    );
    assert_eq!(counts(&f), before);
    assert!(f
        .service
        .store
        .authenticated_command_projection(&key, &old.source.command_id)
        .is_err());
    let inventory = f
        .service
        .store
        .project_deletion_inventory(
            &old.record
                .command
                .scope
                .selection
                .expected_project_id
                .to_string(),
        )
        .unwrap();
    for (kind, id) in [
        (InventoryRecordKind::Command, old.source.command_id),
        (
            InventoryRecordKind::Event,
            old.source.event_sequence.to_string(),
        ),
    ] {
        let row = inventory
            .records
            .iter()
            .find(|r| r.kind == kind && r.id == id)
            .unwrap();
        assert_eq!(row.disposition, InventoryDisposition::Unmapped);
        assert!(row.ownership.is_none());
    }
    assert!(!inventory.sql_mapping_complete);
    assert!(!inventory.confirmation_available);
    let cold = Store::open(&f.database, &KEY).unwrap();
    let gate = cold.dispatch_guard().unwrap();
    let mut inspection = cold
        .prepare_native_namespace_current_with_dispatch(&gate, NativeNamespaceSelection::Admission)
        .unwrap()
        .unwrap();
    let mut rejection = None;
    for _ in 0..4096 {
        if inspection.progress().complete {
            break;
        }
        if let Err(error) =
            cold.advance_native_namespace_current_with_dispatch(&gate, &mut inspection)
        {
            rejection = Some(error);
            break;
        }
    }
    assert!(matches!(
        rejection,
        Some(codeswitch_storage::Error::IntegrityFailed)
    ));
    assert!(inspection.progress().interrupted);
    assert!(!inspection.progress().complete);
    assert_eq!(counts(&f), before);
}
