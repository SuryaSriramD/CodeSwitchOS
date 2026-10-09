use super::*;
use codeswitch_storage::{
    InventoryDisposition, InventoryRecordKind, InventoryResourceKind, ProjectDeletionInventory,
};

fn inventory(f: &Fixture) -> ProjectDeletionInventory {
    f.service
        .store
        .project_deletion_inventory(&f.project.to_string())
        .unwrap()
}
fn head(f: &Fixture) -> Head {
    read_head(&f.service.store, f.project)
        .unwrap()
        .unwrap()
        .head
}
fn assert_owned(
    inv: &ProjectDeletionInventory,
    kind: InventoryRecordKind,
    id: &str,
    project: Uuid,
) {
    let r = inv
        .records
        .iter()
        .find(|r| r.kind == kind && r.id == id)
        .unwrap();
    assert_eq!(r.disposition, InventoryDisposition::ProjectExclusive);
    let ownership = r.ownership.as_ref().unwrap();
    assert_eq!(ownership.projects, vec![project.to_string()]);
    assert!(!ownership.application);
}

#[test]
fn import_attributes_exact_registry_command_event_and_complete_bundle_blob() {
    let f = Fixture::new();
    let (reference, receipt) = f.import(&package("owned"));
    let saved = head(&f);
    let blob = &saved.versions[&reference.bundle_hash].blob;
    let inv = inventory(&f);
    assert_owned(
        &inv,
        InventoryRecordKind::Projection,
        &format!("skill-registry:{}", f.project),
        f.project,
    );
    assert_owned(
        &inv,
        InventoryRecordKind::Command,
        &receipt.source.command_id,
        f.project,
    );
    assert_owned(
        &inv,
        InventoryRecordKind::Event,
        &receipt.source.event_sequence.to_string(),
        f.project,
    );
    let resource = inv
        .resources
        .iter()
        .find(|r| r.resource.identity == blob.hash)
        .unwrap();
    assert_eq!(resource.resource.kind, InventoryResourceKind::Blob);
    assert_eq!(resource.resource.bytes, Some(blob.size));
    assert_eq!(resource.reference_count, 6); // expected intent + final registry, three each
    let expected_key = format!(
        "project.skills.blob-intent.v1.{}.{}",
        f.project, receipt.command_id
    );
    let expected_command = format!(
        "project-skills-blob-intent:v1:{}:{}",
        f.project, receipt.command_id
    );
    let expected = f
        .service
        .store
        .authenticated_command_projection(&expected_key, &expected_command)
        .unwrap()
        .unwrap();
    for (kind, id) in [
        (InventoryRecordKind::Projection, expected_key),
        (InventoryRecordKind::Command, expected_command),
        (
            InventoryRecordKind::Event,
            expected.result.first_sequence.unwrap().to_string(),
        ),
    ] {
        assert_owned(&inv, kind, &id, f.project);
    }
    assert_eq!(resource.referenced_by_projects, vec![f.project.to_string()]);
    assert!(!resource.shared);
    assert!(!resource.physical_state_verified);
    assert_eq!(f.blobs.get(blob).unwrap().len() as u64, blob.size);
    assert!(!inv.confirmation_available);
    assert!(!inv.domain_coverage_complete);
    assert!(!inv.physical_blob_inventory_complete);
}

#[test]
fn disabling_and_rolling_back_retains_both_bundle_versions_and_immutable_references() {
    let f = Fixture::new();
    let (first, _) = f.import(&package("versioned"));
    let mut next = package("versioned");
    next.sidecar.version = "2.0.0".into();
    let (second, _) = f.import(&next);
    for (reference, enabled) in [(&second, true), (&second, false), (&first, true)] {
        let mut request = f.scope_request(reference);
        request.desired_enabled = enabled;
        let receipt = f
            .service
            .skills()
            .change_scope(&f.session, &request)
            .unwrap();
        let inv = inventory(&f);
        assert_owned(
            &inv,
            InventoryRecordKind::Command,
            &receipt.source.command_id,
            f.project,
        );
        assert_owned(
            &inv,
            InventoryRecordKind::Event,
            &receipt.source.event_sequence.to_string(),
            f.project,
        );
        for version in head(&f).versions.values() {
            let resource = inv
                .resources
                .iter()
                .find(|r| r.resource.identity == version.blob.hash)
                .unwrap();
            assert_eq!(resource.resource.bytes, Some(version.blob.size));
            assert!(!resource.shared);
            assert!(resource.reference_count >= 3);
            assert_eq!(
                f.blobs.get(&version.blob).unwrap().len() as u64,
                version.blob.size
            );
        }
    }
    let saved = head(&f);
    let inv = inventory(&f);
    let first_blob = &saved.versions[&first.bundle_hash].blob;
    let second_blob = &saved.versions[&second.bundle_hash].blob;
    assert_eq!(
        inv.resources
            .iter()
            .find(|r| r.resource.identity == first_blob.hash)
            .unwrap()
            .reference_count,
        14 // original expected intent adds three retained references
    );
    assert_eq!(
        inv.resources
            .iter()
            .find(|r| r.resource.identity == second_blob.hash)
            .unwrap()
            .reference_count,
        12 // original expected intent adds three retained references
    );
    assert!(!inv.confirmation_available);
}

#[test]
fn identical_imports_in_two_projects_are_shared_with_exact_owner_ids() {
    let mut f = Fixture::new();
    let original = f.project;
    let bundle = package("shared");
    let (reference, first) = f.import(&bundle);
    let blob = head(&f).versions[&reference.bundle_hash].blob.clone();
    f.project = f.register("two");
    let (same, second) = f.import(&bundle);
    assert_eq!(same, reference);
    assert_eq!(head(&f).versions[&same.bundle_hash].blob, blob);
    let inv = inventory(&f);
    let resource = inv
        .resources
        .iter()
        .find(|r| r.resource.identity == blob.hash)
        .unwrap();
    let mut owners = vec![original.to_string(), f.project.to_string()];
    owners.sort();
    assert_eq!(resource.referenced_by_projects, owners);
    assert!(resource.referenced_projects_complete);
    assert!(resource.shared);
    assert_eq!(resource.reference_count, 12); // expected + final references for each project
    assert_owned(
        &inv,
        InventoryRecordKind::Command,
        &second.source.command_id,
        f.project,
    );
    assert_eq!(
        inv.records
            .iter()
            .find(|r| r.kind == InventoryRecordKind::Command && r.id == first.source.command_id)
            .unwrap()
            .disposition,
        InventoryDisposition::OtherProject
    );
    assert!(!inv.confirmation_available);
}

#[test]
fn lost_ack_and_actual_reopen_recover_original_ownership_without_another_write() {
    let f = Fixture::new();
    let preview = f.preview(&package("reopen"));
    let request = f.request(&preview);
    LOST.set(true);
    assert!(matches!(
        f.service
            .skills()
            .commit_import(&f.session, &request, Some(&preview), &f.blobs),
        Err(Error::Persistence(_))
    ));
    let before = inventory(&f);
    let saved = f
        .service
        .skills()
        .receipt(&f.session, f.project, request.command_id)
        .unwrap()
        .unwrap();
    let Fixture {
        dir,
        service,
        session: _,
        blobs,
        project,
    } = f;
    drop(service);
    let service =
        CoordinatorService::new(Store::open(dir.path().join("skills.db"), &[86; 32]).unwrap());
    let session = service.begin_execution_lifecycle().unwrap();
    let f = Fixture {
        dir,
        service,
        session,
        blobs,
        project,
    };
    let after_reopen = inventory(&f);
    let recovered = f
        .service
        .skills()
        .commit_import(&f.session, &request, None, &f.blobs)
        .unwrap();
    assert!(recovered.duplicate);
    assert_eq!(recovered.source, saved.source);
    assert_eq!(recovered.core_instance, saved.core_instance);
    assert_eq!(inventory(&f), after_reopen);
    let before_skill: Vec<_> = before
        .records
        .iter()
        .filter(|r| {
            r.id.starts_with("skill-registry:")
                || (r.kind == InventoryRecordKind::Event
                    && r.id == saved.source.event_sequence.to_string())
        })
        .cloned()
        .collect();
    let after_skill: Vec<_> = after_reopen
        .records
        .iter()
        .filter(|r| {
            r.id.starts_with("skill-registry:")
                || (r.kind == InventoryRecordKind::Event
                    && r.id == saved.source.event_sequence.to_string())
        })
        .cloned()
        .collect();
    assert_eq!(before_skill, after_skill);
}

#[test]
fn failure_before_final_commit_keeps_expected_ownership_without_registry_receipt() {
    let f = Fixture::new();
    let preview = f.preview(&package("retry"));
    let request = f.request(&preview);
    let blob = BlobRef {
        hash: sha(&preview.decoded.canonical),
        size: preview.decoded.canonical.len() as u64,
    };
    FAIL.set(true);
    assert!(matches!(
        f.service
            .skills()
            .commit_import(&f.session, &request, Some(&preview), &f.blobs),
        Err(Error::Persistence(_))
    ));
    let expected = inventory(&f);
    let resource = expected
        .resources
        .iter()
        .find(|r| r.resource.identity == blob.hash)
        .unwrap();
    assert_eq!(resource.reference_count, 3);
    assert_eq!(resource.referenced_by_projects, vec![f.project.to_string()]);
    let intent = format!(
        "project.skills.blob-intent.v1.{}.{}",
        f.project, request.command_id
    );
    assert_owned(
        &expected,
        InventoryRecordKind::Projection,
        &intent,
        f.project,
    );
    assert!(!expected
        .records
        .iter()
        .any(|record| record.kind == InventoryRecordKind::Projection
            && record.id == format!("skill-registry:{}", f.project)));
    assert!(!expected.confirmation_available && !expected.physical_blob_inventory_complete);
    assert_eq!(f.blobs.get(&blob).unwrap(), preview.decoded.canonical);
    assert!(f
        .service
        .skills()
        .receipt(&f.session, f.project, request.command_id)
        .unwrap()
        .is_none());
    f.service
        .skills()
        .commit_import(&f.session, &request, Some(&preview), &f.blobs)
        .unwrap();
    assert!(inventory(&f)
        .resources
        .iter()
        .any(|r| r.resource.identity == blob.hash));
}

// Construct a valid pre-inventory command through the old public Store API.
// It has the exact domain payload of a genuine import, without an ownership claim.
fn legacy_import(f: &Fixture) -> (SkillImportRequest, SkillReceipt) {
    let p = f.preview(&package("legacy"));
    let request = f.request(&p);
    let mut h = next_head(None, SkillMutation::Import(request.clone()), &f.session).unwrap();
    let blob = f.blobs.put(&p.decoded.canonical).unwrap();
    h.versions.insert(
        request.reference.bundle_hash.clone(),
        StoredVersion {
            reference: request.reference.clone(),
            sidecar: p.decoded.bundle.sidecar.clone(),
            blob,
            file_count: p.decoded.files.len(),
            raw_bytes: p.decoded.raw_bytes,
            classes: p.decoded.files.iter().map(|f| f.class).collect(),
            unverified_path_portability: p
                .decoded
                .files
                .iter()
                .any(|f| bundle::path_portability_unverified(&f.path)),
            import_command: request.command_id,
            import_revision: h.revision,
        },
    );
    validate_head(&h).unwrap();
    let key = format!("skill-registry:{}", f.project);
    let command = format!("{key}:{}", request.command_id);
    let value = json(&h).unwrap();
    let gate = f.service.store.dispatch_guard().unwrap();
    f.service
        .store
        .commit_guarded_with_dispatch(
            &gate,
            &key,
            0,
            &command,
            &value,
            &[NewEvent::new(
                key.clone(),
                "skillRegistryChanged",
                value.clone(),
            )],
            &[],
        )
        .unwrap();
    drop(gate);
    let receipt = f
        .service
        .skills()
        .receipt(&f.session, f.project, request.command_id)
        .unwrap()
        .unwrap();
    (request, receipt)
}

#[test]
fn legacy_retry_preserves_unmapped_original_receipt_and_new_scope_maps_only_new_records() {
    let f = Fixture::new();
    let (request, original) = legacy_import(&f);
    let before = inventory(&f);
    let retry = f
        .service
        .skills()
        .commit_import(&f.session, &request, None, &f.blobs)
        .unwrap();
    assert!(retry.duplicate);
    assert_eq!(retry.source, original.source);
    assert_eq!(inventory(&f), before);
    let scope = f.scope_request(&request.reference);
    let next = f.service.skills().change_scope(&f.session, &scope).unwrap();
    let after = inventory(&f);
    for (kind, id) in [
        (
            InventoryRecordKind::Command,
            original.source.command_id.clone(),
        ),
        (
            InventoryRecordKind::Event,
            original.source.event_sequence.to_string(),
        ),
    ] {
        let r = after
            .records
            .iter()
            .find(|r| r.kind == kind && r.id == id)
            .unwrap();
        assert_eq!(r.disposition, InventoryDisposition::Unmapped);
        assert!(r.ownership.is_none());
    }
    assert_owned(
        &after,
        InventoryRecordKind::Projection,
        &format!("skill-registry:{}", f.project),
        f.project,
    );
    assert_owned(
        &after,
        InventoryRecordKind::Command,
        &next.source.command_id,
        f.project,
    );
    assert_owned(
        &after,
        InventoryRecordKind::Event,
        &next.source.event_sequence.to_string(),
        f.project,
    );
    assert!(!after.sql_mapping_complete);
    assert!(!after.confirmation_available);
}

#[test]
fn changed_replay_request_cannot_relabel_saved_ownership() {
    let f = Fixture::new();
    let preview = f.preview(&package("unchanged"));
    let mut request = f.request(&preview);
    f.service
        .skills()
        .commit_import(&f.session, &request, Some(&preview), &f.blobs)
        .unwrap();
    let before = inventory(&f);
    request.reference.version = "9.0.0".into();
    assert!(f
        .service
        .skills()
        .commit_import(&f.session, &request, None, &f.blobs)
        .is_err());
    assert_eq!(inventory(&f), before);
}
