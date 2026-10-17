//! Real encrypted fixtures. Expected references never assert blob existence.
use super::*;
use codeswitch_storage::{
    BlobRef, InventoryDisposition, InventoryRecordKind, InventoryResourceKind, NewEvent,
    ProjectDeletionInventory, ProjectionGuard,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

fn id(c: &ObservationCommand) -> Uuid {
    let hash = Sha256::digest(format!(
        "CodeSwitchOS/workspace-observation/v1/{}/{}",
        c.workspace_id, c.command_id
    ));
    Uuid::from_bytes(hash[..16].try_into().unwrap())
}
fn digest(v: &impl serde::Serialize) -> String {
    format!("{:x}", Sha256::digest(serde_json::to_vec(v).unwrap()))
}
fn head(c: &ObservationCommand) -> String {
    format!("workspace.observation.v1.{}", c.workspace_id)
}
fn intent(c: &ObservationCommand) -> String {
    format!("workspace.observation-intent.v1.{}", id(c))
}
fn expected(c: &ObservationCommand) -> String {
    format!("workspace.observation-evidence.v1.{}", id(c))
}
fn receipt_id(c: &ObservationCommand) -> String {
    format!("observe-commit-{}", id(c))
}
fn stage_id(c: &ObservationCommand) -> String {
    format!("observe-evidence-{}", id(c))
}
fn view(f: &Fixture) -> ProjectDeletionInventory {
    f.store
        .project_deletion_inventory(&f.binding.project_id)
        .unwrap()
}
fn reference(f: &Fixture, c: &ObservationCommand) -> BlobRef {
    serde_json::from_value(
        f.store
            .load_projection(&expected(c))
            .unwrap()
            .unwrap()
            .value["observation"]["record"]["evidence"]
            .clone(),
    )
    .unwrap()
}
fn edges(f: &Fixture, reference: &BlobRef) -> BTreeSet<(InventoryRecordKind, String)> {
    let mut scan = f
        .store
        .begin_deletion_inventory(&f.binding.project_id)
        .unwrap();
    let mut found = BTreeSet::new();
    loop {
        let page = scan.next_page(7).unwrap();
        for edge in page.resource_references {
            if edge.resource.identity == reference.hash {
                assert_eq!(edge.resource.kind, InventoryResourceKind::Blob);
                assert_eq!(edge.resource.bytes, Some(reference.size));
                assert!(found.insert((edge.record_kind, edge.record_id)));
            }
        }
        if page.complete {
            break;
        }
    }
    let inventory = view(f);
    let resource = inventory
        .resources
        .iter()
        .find(|r| r.resource.identity == reference.hash)
        .unwrap();
    assert_eq!(resource.reference_count, found.len());
    assert_eq!(
        resource.referenced_by_projects.as_slice(),
        std::slice::from_ref(&f.binding.project_id)
    );
    assert!(!resource.referenced_by_application && !resource.physical_state_verified);
    found
}
fn triple(f: &Fixture, key: &str, command: &str) -> BTreeSet<(InventoryRecordKind, String)> {
    let receipt = f
        .store
        .load_command_evidence(key, command)
        .unwrap()
        .unwrap();
    assert_eq!(receipt.events.len(), 1);
    BTreeSet::from([
        (InventoryRecordKind::Projection, key.into()),
        (InventoryRecordKind::Command, command.into()),
        (
            InventoryRecordKind::Event,
            receipt.events[0].sequence.to_string(),
        ),
    ])
}
fn assert_owned(f: &Fixture, rows: &BTreeSet<(InventoryRecordKind, String)>) {
    let inventory = view(f);
    for (kind, id) in rows {
        let row = inventory
            .records
            .iter()
            .find(|r| r.kind == *kind && r.id == *id)
            .unwrap();
        assert_eq!(row.disposition, InventoryDisposition::ProjectExclusive);
        assert_eq!(
            row.ownership.as_ref().unwrap().projects.as_slice(),
            std::slice::from_ref(&f.binding.project_id)
        );
        assert!(!row.ownership.as_ref().unwrap().application);
    }
    assert!(
        !inventory.confirmation_available
            && !inventory.live_work_settled
            && !inventory.physical_blob_inventory_complete
            && !inventory.domain_coverage_complete
    );
}
fn commit(
    f: &Fixture,
    staged: &PreparedWorkspaceObservation<'_>,
    workspace: &dyn WorkspaceObservationAccess,
) -> ObservationReceipt {
    WorkspaceObservationService::new(&f.store)
        .commit(
            &f.core,
            staged,
            workspace,
            &VolumeOperationOptions::default(),
        )
        .unwrap()
}
fn overwrite(f: &Fixture, key: &str, label: &str) {
    let p = f.store.load_projection(key).unwrap().unwrap();
    f.store
        .commit(key, p.revision, label, &p.value, &[])
        .unwrap();
}

#[test]
fn exact_intent_stage_and_final_rows_have_only_original_project_and_direct_blob() {
    let f = Fixture::new();
    f.with_workspace(|workspace| {
        let c = f.command("inventory-phases");
        let staged = f.stage(&c, workspace);
        let ref_ = staged.record().evidence.clone();
        let expected_rows = triple(&f, &expected(&c), &stage_id(&c));
        assert_eq!(edges(&f, &ref_), expected_rows);
        let intents = triple(&f, &intent(&c), &format!("observe-intent-{}", id(&c)));
        assert_owned(&f, &intents);
        assert_owned(&f, &expected_rows);
        assert!(f.store.load_projection(&head(&c)).unwrap().is_none());
        assert!(staged.record().open(&f.blobs).is_ok());
        let r = commit(&f, &staged, workspace);
        assert!(!r.duplicate && !r.record.execution_available);
        let final_rows = triple(&f, &head(&c), &receipt_id(&c));
        let all = expected_rows.union(&final_rows).cloned().collect();
        assert_eq!(edges(&f, &ref_), all);
        assert_owned(&f, &final_rows);
    });
}

#[test]
fn replaced_latest_head_removes_only_its_old_resource_edge() {
    let f = Fixture::new();
    f.with_workspace(|workspace| {
        let a = f.command("inventory-history-a");
        let sa = f.stage(&a, workspace);
        let ra = commit(&f, &sa, workspace);
        let mut expected_a = triple(&f, &expected(&a), &stage_id(&a));
        expected_a.extend(triple(&f, &head(&a), &receipt_id(&a)));
        let mut b = f.command("inventory-history-b");
        b.expected_revision = 1;
        let sb = f.stage(&b, workspace);
        let rb = commit(&f, &sb, workspace);
        assert_ne!(ra.record.evidence.hash, rb.record.evidence.hash);
        assert!(expected_a.remove(&(InventoryRecordKind::Projection, head(&a))));
        assert_eq!(edges(&f, &ra.record.evidence), expected_a);
        let mut expected_b = triple(&f, &expected(&b), &stage_id(&b));
        expected_b.extend(triple(&f, &head(&b), &receipt_id(&b)));
        assert_eq!(edges(&f, &rb.record.evidence), expected_b);
        assert_eq!(expected_a.len(), 5);
        assert_eq!(expected_b.len(), 6);
        assert_eq!(
            WorkspaceObservationService::new(&f.store)
                .receipt(&a)
                .unwrap()
                .unwrap()
                .record
                .tree_digest,
            ra.record.tree_digest
        );
    });
}

#[test]
fn failed_blob_write_retains_expected_reference_and_blocks_reobservation() {
    let f = Fixture::new();
    f.with_workspace(|workspace| {
        let c = f.command("inventory-blob-failure");
        let root = f.directory.path().join("blobs");
        struct Restore(PathBuf);
        impl Drop for Restore {
            fn drop(&mut self) {
                fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700)).unwrap();
            }
        }
        let restore = Restore(root.clone());
        // Existing baseline blobs remain readable; only new publication is denied.
        fs::set_permissions(&root, fs::Permissions::from_mode(0o500)).unwrap();
        let service = WorkspaceObservationService::new(&f.store);
        assert!(service
            .prepare(
                &f.core,
                &c,
                workspace,
                &f.blobs,
                &VolumeOperationOptions::default()
            )
            .is_err());
        drop(restore);
        let ref_ = reference(&f, &c);
        assert!(f.blobs.get(&ref_).is_err());
        assert_eq!(edges(&f, &ref_), triple(&f, &expected(&c), &stage_id(&c)));
        assert!(service.receipt(&c).unwrap().is_none());
        let before = view(&f);
        assert!(service
            .prepare(
                &f.core,
                &c,
                workspace,
                &f.blobs,
                &VolumeOperationOptions::default()
            )
            .is_err());
        assert_eq!(view(&f), before);
        assert!(f.blobs.get(&ref_).is_err());
    });
}

#[test]
fn lost_prepared_owner_keeps_real_blob_reference_without_publication_or_restart_authority() {
    let f = Fixture::new();
    let c = f.with_workspace(|workspace| {
        let c = f.command("inventory-drop-stage");
        let stage = f.stage(&c, workspace);
        assert!(stage.record().open(&f.blobs).is_ok());
        drop(stage);
        c
    });
    let ref_ = reference(&f, &c);
    let before = view(&f);
    assert_eq!(edges(&f, &ref_), triple(&f, &expected(&c), &stage_id(&c)));
    let Fixture {
        directory,
        store,
        blobs,
        ..
    } = f;
    let database = directory.path().join("store.db");
    drop(store);
    let store = Store::open(database, &KEY).unwrap();
    assert!(WorkspaceObservationService::new(&store)
        .receipt(&c)
        .unwrap()
        .is_none());
    assert_eq!(
        store
            .project_deletion_inventory(&before.project_id)
            .unwrap(),
        before
    );
    assert!(blobs.get(&ref_).is_ok());
}

#[test]
fn authentic_historical_receipt_and_reference_inventory_survive_real_reopen() {
    let f = Fixture::new();
    let (c, r) = f.with_workspace(|workspace| {
        let c = f.command("inventory-reopen");
        let stage = f.stage(&c, workspace);
        (c, commit(&f, &stage, workspace))
    });
    let before = view(&f);
    let Fixture {
        directory,
        store,
        blobs,
        ..
    } = f;
    drop(store);
    let store = Store::open(directory.path().join("store.db"), &KEY).unwrap();
    let recovered = WorkspaceObservationService::new(&store)
        .receipt(&c)
        .unwrap()
        .unwrap();
    assert!(recovered.duplicate && !recovered.record.execution_available);
    assert_eq!(
        serde_json::to_value(&recovered.record).unwrap(),
        serde_json::to_value(&r.record).unwrap()
    );
    assert!(recovered.record.open(&blobs).is_ok());
    assert_eq!(
        store
            .project_deletion_inventory(&before.project_id)
            .unwrap(),
        before
    );
}

#[test]
fn exact_legacy_final_ack_bypasses_new_source_authentication_and_never_backfills() {
    let f = Fixture::new();
    f.with_workspace(|workspace| {
        let c = f.command("inventory-legacy-ack");
        let stage = f.stage(&c, workspace);
        // Exact old producer bytes, committed through the unchanged old Store API.
        let stored = json!({"record":stage.record(),"requestDigest":digest(&c)});
        let binding = &stage.record().binding;
        let mut guards = binding
            .workspace_guards
            .iter()
            .map(|g| (g.key.clone(), g.expected_revision))
            .collect::<BTreeMap<_, _>>();
        let lifecycle = WorkspaceLifecycleService::new(&f.store);
        let operation = lifecycle
            .operation(binding.lifecycle_operation_id)
            .unwrap()
            .unwrap();
        guards.insert(
            format!(
                "workspace.lifecycle-operation.v1.{}",
                operation.operation_id
            ),
            operation.revision,
        );
        guards.insert("workspace.lifecycle.v1".into(), binding.lifecycle_revision);
        guards.insert("execution.authority.v1".into(), binding.execution_revision);
        guards.insert(
            format!("workspace.capture.v1.{}", binding.allocation.capture_id),
            binding.capture_revision,
        );
        let mut guards = guards
            .into_iter()
            .map(|(key, expected_revision)| ProjectionGuard {
                key,
                expected_revision,
            })
            .collect::<Vec<_>>();
        // The original producer appended only its intent after sorted source/fence guards.
        guards.push(ProjectionGuard {
            key: intent(&c),
            expected_revision: 1,
        });
        f.store
            .commit_guarded(
                &head(&c),
                0,
                &receipt_id(&c),
                &stored,
                &[NewEvent::new(
                    &f.binding.project_id,
                    "workspaceEditedObserved",
                    serde_json::to_value(stage.record()).unwrap(),
                )],
                &guards,
            )
            .unwrap();
        overwrite(
            &f,
            &format!("workspace.capture.v1.{}", f.capture_id),
            "inventory-unavailable-capture",
        );
        fs::remove_file(workspace.root().join(".git/index")).unwrap();
        let before = view(&f);
        let references = || {
            let mut scan = f
                .store
                .begin_deletion_inventory(&f.binding.project_id)
                .unwrap();
            let mut references = Vec::new();
            loop {
                let page = scan.next_page(7).unwrap();
                references.extend(page.resource_references);
                if page.complete {
                    break;
                }
            }
            references
        };
        let before_references = references();
        let lifecycle_key = "workspace.lifecycle.v1";
        let operation_key = format!(
            "workspace.lifecycle-operation.v1.{}",
            operation.operation_id
        );
        let before_lifecycle = lifecycle.snapshot().unwrap();
        let mut expected_lifecycle = before_lifecycle.clone();
        expected_lifecycle.revision += 1;
        let removed = expected_lifecycle
            .active
            .remove(&operation.operation_id)
            .unwrap();
        assert_eq!(removed.operation_id, operation.operation_id);
        assert_eq!(removed.target, operation.target);
        let before_operation = f.store.load_projection(&operation_key).unwrap().unwrap();
        assert_eq!(before_operation.revision, operation.revision);
        assert_eq!(
            before_operation.value,
            serde_json::to_value(&operation).unwrap()
        );
        let continuity_key = "execution.continuity.head.v1";
        let before_continuity = f.store.load_projection(continuity_key).unwrap().unwrap();
        let mut observation_rows = triple(&f, &intent(&c), &format!("observe-intent-{}", id(&c)));
        observation_rows.extend(triple(&f, &expected(&c), &stage_id(&c)));
        observation_rows.extend(triple(&f, &head(&c), &receipt_id(&c)));
        assert_eq!(
            operation.phase,
            codeswitch_orchestrator::workspace_lifecycle::LifecyclePhase::Started
        );
        let service = WorkspaceObservationService::new(&f.store);
        let r = service
            .commit(
                &f.core,
                &stage,
                workspace,
                &VolumeOperationOptions {
                    cancellation: {
                        let stop = codeswitch_workspace::VolumeCancellation::default();
                        stop.cancel();
                        stop
                    },
                    ..VolumeOperationOptions::default()
                },
            )
            .unwrap();
        assert!(r.duplicate);
        assert_eq!(r.record.tree_digest, stage.record().tree_digest);
        let after = view(&f);
        // The first ACK settles the original read-only lifecycle exactly once.
        // Its operation, aggregate and continuity projections change exactly;
        // every other preexisting row and ownership attribution is unchanged.
        let after_continuity = f.store.load_projection(continuity_key).unwrap().unwrap();
        assert_eq!(after_continuity.revision, before_continuity.revision + 1);
        assert_eq!(
            after_continuity.value["original"]["primaryKey"],
            format!(
                "workspace.lifecycle-operation.v1.{}",
                operation.operation_id
            )
        );
        let operation_identity = serde_json::to_value(&operation).unwrap();
        let settlement_command = format!(
            "lifecycle-{}-{}-Settled",
            operation.operation_id,
            operation_identity["claimId"].as_str().unwrap()
        );
        assert_eq!(
            after_continuity.value["original"]["commandId"],
            settlement_command
        );
        let changed_projections =
            BTreeSet::from([continuity_key, lifecycle_key, operation_key.as_str()]);
        assert!(observation_rows.iter().all(|(kind, id)| {
            *kind != InventoryRecordKind::Projection || !changed_projections.contains(id.as_str())
        }));
        let mut observed_changes = BTreeSet::new();
        for row in &before.records {
            let updated = after
                .records
                .iter()
                .find(|candidate| candidate.kind == row.kind && candidate.id == row.id)
                .unwrap();
            if row.kind == InventoryRecordKind::Projection
                && changed_projections.contains(row.id.as_str())
            {
                assert_eq!(row.disposition, InventoryDisposition::Application);
                assert_eq!(updated.disposition, row.disposition);
                assert_eq!(updated.ownership, row.ownership);
                assert_ne!(updated.content_hash, row.content_hash);
                assert!(observed_changes.insert(row.id.as_str()));
            } else {
                assert_eq!(updated, row);
            }
        }
        assert_eq!(observed_changes, changed_projections);
        // Settlement adds only its original command and event references.
        let original = f
            .store
            .authenticated_command_projection(&operation_key, &settlement_command)
            .unwrap()
            .unwrap();
        let settlement = f
            .store
            .load_command_evidence(&operation_key, &settlement_command)
            .unwrap()
            .unwrap();
        let application_owner = codeswitch_storage::InventoryOwnership {
            application: true,
            projects: vec![],
        };
        assert_eq!(original.ownership, application_owner);
        assert_eq!(settlement.projection, original.projection);
        assert_eq!(settlement.result, original.result);
        assert_eq!(original.result.revision, operation.revision + 1);
        assert!(!original.result.duplicate);
        assert_eq!(settlement.events.len(), 1);
        let settlement_event = &settlement.events[0];
        assert_eq!(
            original.result.first_sequence,
            Some(settlement_event.sequence)
        );
        assert_eq!(
            original.result.last_sequence,
            Some(settlement_event.sequence)
        );
        assert_eq!(settlement_event.project_id, "application:workspace");
        assert_eq!(settlement_event.kind, "lifecycleObserved");
        assert_eq!(settlement_event.payload, original.projection);
        assert_eq!(
            f.store.event_ownership(settlement_event.sequence).unwrap(),
            Some(application_owner.clone())
        );
        assert_eq!(
            operation.target,
            LifecycleTarget::Workspace {
                workspace_id: c.workspace_id
            }
        );
        let managed_resource = codeswitch_storage::InventoryResource {
            kind: InventoryResourceKind::ManagedResource,
            identity: format!("workspace.managed.repository.v1:{}", c.workspace_id),
            bytes: None,
        };
        let mut expected_resources = before.resources.clone();
        assert_eq!(
            expected_resources
                .iter()
                .filter(|summary| summary.resource == managed_resource)
                .count(),
            1
        );
        let expected_managed = expected_resources
            .iter_mut()
            .find(|summary| summary.resource == managed_resource)
            .unwrap();
        expected_managed.reference_count = expected_managed.reference_count.checked_add(2).unwrap();
        assert_eq!(after.resources, expected_resources);
        let mut expected_references = before_references.clone();
        for (kind, record_id) in [
            (InventoryRecordKind::Command, settlement_command.clone()),
            (
                InventoryRecordKind::Event,
                settlement_event.sequence.to_string(),
            ),
        ] {
            assert!(!before
                .records
                .iter()
                .any(|row| row.kind == kind && row.id == record_id));
            let row = after
                .records
                .iter()
                .find(|row| row.kind == kind && row.id == record_id)
                .unwrap();
            assert_eq!(row.disposition, InventoryDisposition::Application);
            assert_eq!(row.ownership, Some(application_owner.clone()));
            assert!(!expected_references
                .iter()
                .any(|edge| edge.record_kind == kind && edge.record_id == record_id));
            expected_references.push(codeswitch_storage::InventoryResourceReference {
                resource: managed_resource.clone(),
                record_kind: kind,
                record_id,
                ownership: Some(application_owner.clone()),
            });
        }
        let after_references = references();
        let mut sorted_after_references = after_references.clone();
        let reference_key = |edge: &codeswitch_storage::InventoryResourceReference| {
            (
                edge.resource.kind,
                edge.resource.identity.clone(),
                edge.record_kind,
                edge.record_id.clone(),
            )
        };
        expected_references.sort_by_key(reference_key);
        sorted_after_references.sort_by_key(reference_key);
        assert_eq!(sorted_after_references, expected_references);
        // The original settlement, its private footprint and its continuity
        // receipt are three inventoried commits in the same transaction.
        let suffix = format!("{:x}", Sha256::digest(settlement_command.as_bytes()));
        let footprint_key = format!("execution.continuity.footprint.v1.{suffix}");
        let footprint_command = format!("execution-continuity:footprint:v1:{suffix}");
        let continuity_command = format!("execution-continuity:receipt:v1:{suffix}");
        assert_eq!(after_continuity.value["footprint"]["key"], footprint_key);
        assert_eq!(
            after_continuity.value["footprint"]["command"],
            footprint_command
        );
        assert!(after_continuity.value["content"].is_null());
        assert_eq!(
            after_continuity.value["before"],
            after_continuity.value["after"]
        );
        let continuity = f
            .store
            .authenticated_command_projection(continuity_key, &continuity_command)
            .unwrap()
            .unwrap();
        assert_eq!(continuity.projection, after_continuity.value);
        let footprint = f
            .store
            .authenticated_command_projection(&footprint_key, &footprint_command)
            .unwrap()
            .unwrap();
        assert_eq!(footprint.projection["receiptCommand"], continuity_command);
        for (proof, revision) in [(&continuity, after_continuity.revision), (&footprint, 1)] {
            assert_eq!(proof.ownership, application_owner);
            assert_eq!(proof.result.revision, revision);
            assert_eq!(proof.result.first_sequence, None);
            assert_eq!(proof.result.last_sequence, None);
            assert!(!proof.result.duplicate);
        }
        let expected_new_rows = BTreeSet::from([
            (InventoryRecordKind::Command, settlement_command),
            (
                InventoryRecordKind::Event,
                settlement_event.sequence.to_string(),
            ),
            (InventoryRecordKind::Projection, footprint_key),
            (InventoryRecordKind::Command, footprint_command),
            (InventoryRecordKind::Command, continuity_command),
        ]);
        let before_row_ids = before
            .records
            .iter()
            .map(|row| (row.kind, row.id.clone()))
            .collect::<BTreeSet<_>>();
        assert!(expected_new_rows.is_disjoint(&before_row_ids));
        let mut new_rows = BTreeSet::new();
        for row in &after.records {
            let identity = (row.kind, row.id.clone());
            if !before_row_ids.contains(&identity) {
                assert_eq!(row.disposition, InventoryDisposition::Application);
                assert_eq!(row.ownership, Some(application_owner.clone()));
                assert!(new_rows.insert(identity));
            }
        }
        assert_eq!(new_rows, expected_new_rows);
        assert_eq!(
            after.records.len(),
            before.records.len() + expected_new_rows.len()
        );
        assert_eq!(
            after.inventory_commit_records,
            before.inventory_commit_records + 3
        );
        assert_eq!(after.stale_records, before.stale_records);
        assert_eq!(
            after.orphan_inventory_records,
            before.orphan_inventory_records
        );
        let settled = lifecycle
            .operation(operation.operation_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            settled.phase,
            codeswitch_orchestrator::workspace_lifecycle::LifecyclePhase::Settled
        );
        assert_eq!(settled.revision, operation.revision + 1);
        let mut expected_operation = operation.clone();
        expected_operation.revision += 1;
        expected_operation.phase =
            codeswitch_orchestrator::workspace_lifecycle::LifecyclePhase::Settled;
        expected_operation.evidence_digest = Some(stage.record().tree_digest.clone());
        assert_eq!(
            serde_json::to_value(&settled).unwrap(),
            serde_json::to_value(&expected_operation).unwrap()
        );
        assert_eq!(
            original.projection,
            serde_json::to_value(&expected_operation).unwrap()
        );
        let after_operation = f.store.load_projection(&operation_key).unwrap().unwrap();
        assert_eq!(after_operation.revision, before_operation.revision + 1);
        assert_eq!(
            after_operation.value,
            serde_json::to_value(&expected_operation).unwrap()
        );
        let after_lifecycle = lifecycle.snapshot().unwrap();
        assert_eq!(after_lifecycle.revision, before_lifecycle.revision + 1);
        assert_eq!(
            serde_json::to_value(&after_lifecycle).unwrap(),
            serde_json::to_value(&expected_lifecycle).unwrap()
        );
        let aggregate = f.store.load_projection(lifecycle_key).unwrap().unwrap();
        assert_eq!(aggregate.revision, after_lifecycle.revision);
        assert_eq!(
            aggregate.value,
            serde_json::to_value(&expected_lifecycle).unwrap()
        );
        let settled_value = serde_json::to_value(&settled).unwrap();
        let original_value = serde_json::to_value(&operation).unwrap();
        let settled_claim: Uuid = settled_value["claimId"].as_str().unwrap().parse().unwrap();
        let original_claim: Uuid = original_value["claimId"].as_str().unwrap().parse().unwrap();
        assert_eq!(settled_claim, original_claim);
        assert!(settled.observation_only && !settled.requires_quiescence);
        assert!(!lifecycle
            .snapshot()
            .unwrap()
            .active
            .contains_key(&operation.operation_id));
        assert!(commit(&f, &stage, workspace).duplicate);
        assert_eq!(view(&f), after);
        assert_eq!(references(), after_references);
        for (kind, row_id) in triple(&f, &head(&c), &receipt_id(&c)) {
            assert_eq!(
                before
                    .records
                    .iter()
                    .find(|r| r.kind == kind && r.id == row_id)
                    .unwrap()
                    .disposition,
                InventoryDisposition::Unmapped
            );
        }
        let mut changed = c.clone();
        changed.expected_revision += 1;
        assert!(service.receipt(&changed).is_err());
        assert_eq!(view(&f), after);
    });
}

#[test]
fn unavailable_original_capture_refuses_new_final_inventory_but_keeps_staged_ref() {
    let f = Fixture::new();
    f.with_workspace(|workspace| {
        let c = f.command("inventory-source-drift");
        let stage = f.stage(&c, workspace);
        overwrite(
            &f,
            &format!("workspace.capture.v1.{}", f.capture_id),
            "inventory-capture-drift",
        );
        let before = view(&f);
        assert!(WorkspaceObservationService::new(&f.store)
            .commit(
                &f.core,
                &stage,
                workspace,
                &VolumeOperationOptions::default()
            )
            .is_err());
        assert_eq!(view(&f), before);
        assert!(WorkspaceObservationService::new(&f.store)
            .receipt(&c)
            .unwrap()
            .is_none());
        assert_eq!(
            edges(&f, &stage.record().evidence),
            triple(&f, &expected(&c), &stage_id(&c))
        );
    });
}

#[test]
fn substituted_expected_or_intent_row_rejects_final_mapping() {
    for which in ["expected", "intent"] {
        let f = Fixture::new();
        f.with_workspace(|workspace| {
            let c = f.command("inventory-row-drift");
            let stage = f.stage(&c, workspace);
            overwrite(
                &f,
                &if which == "expected" {
                    expected(&c)
                } else {
                    intent(&c)
                },
                "inventory-foreign-row",
            );
            let before = view(&f);
            assert!(WorkspaceObservationService::new(&f.store)
                .commit(
                    &f.core,
                    &stage,
                    workspace,
                    &VolumeOperationOptions::default()
                )
                .is_err());
            assert_eq!(view(&f), before);
            assert!(WorkspaceObservationService::new(&f.store)
                .receipt(&c)
                .unwrap()
                .is_none());
        });
    }
}

#[test]
fn occupied_evidence_key_refuses_before_blob_write() {
    let f = Fixture::new();
    f.with_workspace(|workspace| {
        let c = f.command("inventory-stage-collision");
        f.store
            .commit(
                &expected(&c),
                0,
                "inventory-foreign-stage",
                &json!({"foreign":true}),
                &[],
            )
            .unwrap();
        let blobs_before = fs::read_dir(f.directory.path().join("blobs"))
            .unwrap()
            .count();
        assert!(WorkspaceObservationService::new(&f.store)
            .prepare(
                &f.core,
                &c,
                workspace,
                &f.blobs,
                &VolumeOperationOptions::default()
            )
            .is_err());
        assert_eq!(
            fs::read_dir(f.directory.path().join("blobs"))
                .unwrap()
                .count(),
            blobs_before
        );
        assert!(f
            .store
            .load_command_evidence(&expected(&c), &stage_id(&c))
            .unwrap()
            .is_none());
        assert!(WorkspaceObservationService::new(&f.store)
            .receipt(&c)
            .unwrap()
            .is_none());
        assert_owned(
            &f,
            &triple(&f, &intent(&c), &format!("observe-intent-{}", id(&c))),
        );
    });
}

#[test]
fn unclassified_existing_intent_is_not_backfilled_or_reobserved() {
    let f = Fixture::new();
    f.with_workspace(|workspace| {
        let c = f.command("inventory-legacy-intent");
        f.store
            .commit(
                &intent(&c),
                0,
                &format!("observe-intent-{}", id(&c)),
                &json!({"legacyInterrupted":true}),
                &[],
            )
            .unwrap();
        let before = view(&f);
        let blobs_before = fs::read_dir(f.directory.path().join("blobs"))
            .unwrap()
            .count();
        assert!(WorkspaceObservationService::new(&f.store)
            .prepare(
                &f.core,
                &c,
                workspace,
                &f.blobs,
                &VolumeOperationOptions::default()
            )
            .is_err());
        assert_eq!(view(&f), before);
        assert_eq!(
            fs::read_dir(f.directory.path().join("blobs"))
                .unwrap()
                .count(),
            blobs_before
        );
        assert!(f.store.load_projection(&expected(&c)).unwrap().is_none());
    });
}

#[test]
fn storage_failure_retry_maps_original_bytes_once_without_tree_read() {
    let f = Fixture::new();
    f.with_workspace(|workspace| {
        let c = f.command("inventory-store-failure");
        let stage = f.stage(&c, workspace);
        let before = view(&f);
        let hidden = f.database().with_extension("held-inventory");
        fs::rename(f.database(), &hidden).unwrap();
        let result = WorkspaceObservationService::new(&f.store).commit(
            &f.core,
            &stage,
            workspace,
            &VolumeOperationOptions::default(),
        );
        fs::rename(hidden, f.database()).unwrap();
        assert!(result.is_err());
        assert_eq!(view(&f), before);
        fs::write(
            workspace.root().join("file.txt"),
            b"later edit, never recaptured\n",
        )
        .unwrap();
        let r = commit(&f, &stage, workspace);
        assert_eq!(r.record.tree_digest, stage.record().tree_digest);
        assert_eq!(r.record.changed_path_count, 0);
        let mapped = view(&f);
        assert!(commit(&f, &stage, workspace).duplicate);
        assert_eq!(view(&f), mapped);
    });
}

#[test]
fn navigating_to_another_project_does_not_relabel_prepared_observation() {
    let f = Fixture::new();
    f.with_workspace(|workspace| {
        let c = f.command("inventory-navigation");
        let stage = f.stage(&c, workspace);
        let other_root = f.directory.path().join("other-project");
        git2::Repository::init(&other_root).unwrap();
        let projects = CoordinatorService::new(Store::open(f.database(), &KEY).unwrap());
        let catalog = projects.project_catalog(&f.core).unwrap();
        assert_eq!(
            catalog.selected_project_id.unwrap().to_string(),
            f.binding.project_id
        );
        let other = projects
            .open_project_fixture(
                &f.core,
                &codeswitch_orchestrator::service::projects::OpenProjectRequest {
                    command_id: "inventory-other-project".into(),
                    expected_project_id: catalog.selected_project_id,
                    expected_project_revision: catalog.project_revision,
                    expected_catalog_revision: catalog.revision,
                    operation:
                        codeswitch_orchestrator::service::projects::ProjectOpenOperation::Register {
                            name: "Other project".into(),
                            root_path: other_root.to_str().unwrap().into(),
                        },
                },
            )
            .unwrap();
        assert_ne!(other.project_id.to_string(), f.binding.project_id);
        assert_eq!(
            projects
                .project_catalog(&f.core)
                .unwrap()
                .selected_project_id,
            Some(other.project_id)
        );
        let r = commit(&f, &stage, workspace);
        assert_eq!(
            r.record.binding.allocation.binding.project_id,
            f.binding.project_id
        );
        let rows = edges(&f, &r.record.evidence);
        assert_owned(&f, &rows);
        let other_inventory = f
            .store
            .project_deletion_inventory(&other.project_id.to_string())
            .unwrap();
        for (kind, id) in rows {
            assert_eq!(
                other_inventory
                    .records
                    .iter()
                    .find(|r| r.kind == kind && r.id == id)
                    .unwrap()
                    .disposition,
                InventoryDisposition::OtherProject
            );
        }
    });
}
