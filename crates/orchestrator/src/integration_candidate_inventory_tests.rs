//! Real encrypted candidates and original source receipts; synthetic workspaces only.
use super::*;
use codeswitch_storage::{
    InventoryDisposition, InventoryRecordKind, InventoryResource, NewEvent, ProjectionGuard,
    ProjectionUpdate,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

fn stage_key(r: &IntegrationCandidateRequest) -> String {
    format!(
        "integration.candidate-publication.v1.{}.{}",
        r.selection.expected_project_id, r.command_id
    )
}
fn stage_command(r: &IntegrationCandidateRequest) -> String {
    format!(
        "integration-candidate-publication:{}:{}",
        r.selection.expected_project_id, r.command_id
    )
}
fn final_command(r: &IntegrationCandidateRequest) -> String {
    format!(
        "integration-candidate:{}:{}",
        r.selection.expected_project_id, r.command_id
    )
}
fn inspect(
    f: &Fixture,
    r: &IntegrationCandidateRequest,
) -> IntegrationCandidatePublicationInspection {
    f.service
        .integration_candidates()
        .publication_inspection(&f.session, r, &f.blobs)
        .unwrap()
        .unwrap()
}
fn snapshot(
    f: &Fixture,
    r: &IntegrationCandidateRequest,
) -> codeswitch_storage::ProjectDeletionInventory {
    f.service
        .store
        .project_deletion_inventory(&r.selection.expected_project_id.to_string())
        .unwrap()
}
fn blob_path(f: &Fixture, value: &IntegrationCandidatePublicationInspection) -> PathBuf {
    f._temp
        .path()
        .join("blobs")
        .join(format!("{}.blob", value.record.frozen_record.hash))
}
fn missing_publication(f: &Fixture, r: &IntegrationCandidateRequest) {
    assert!(f
        .service
        .integration_candidates()
        .receipt(&f.session, r)
        .unwrap()
        .is_none());
    assert!(f
        .service
        .store
        .load_projection(&record_key(r))
        .unwrap()
        .is_none());
}

#[test]
fn clean_publication_maps_eight_rows_and_six_exact_blob_edges() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let prior_rows: BTreeSet<_> = snapshot(&f, &r)
        .records
        .into_iter()
        .map(|v| (v.kind, v.id))
        .collect();
    let saved = publish(&f, &r);
    let view = inspect(&f, &r);
    assert_eq!(view.bytes, IntegrationCandidatePublicationBytes::Intact);
    assert!(view.historical_data_only && view.non_atomic && !view.execution_available);
    assert_eq!(
        json(&view.published.unwrap().record).unwrap(),
        json(&saved.record).unwrap()
    );
    let store = &f.service.store;
    let stage = store
        .load_command_evidence(&stage_key(&r), &stage_command(&r))
        .unwrap()
        .unwrap();
    let final_proof = store
        .load_command_evidence(&record_key(&r), &final_command(&r))
        .unwrap()
        .unwrap();
    assert_eq!(stage.events.len(), 1);
    assert_eq!(final_proof.events.len(), 2);
    let expected = BTreeSet::from([
        (InventoryRecordKind::Projection, stage_key(&r)),
        (InventoryRecordKind::Command, stage_command(&r)),
        (
            InventoryRecordKind::Event,
            stage.events[0].sequence.to_string(),
        ),
        (InventoryRecordKind::Projection, record_key(&r)),
        (InventoryRecordKind::Command, final_command(&r)),
        (
            InventoryRecordKind::Event,
            final_proof.events[0].sequence.to_string(),
        ),
        (InventoryRecordKind::Projection, index_key(&r)),
        (
            InventoryRecordKind::Event,
            final_proof.events[1].sequence.to_string(),
        ),
    ]);
    let inventory = snapshot(&f, &r);
    let new_rows: BTreeSet<_> = inventory
        .records
        .iter()
        .map(|v| (v.kind, v.id.clone()))
        .filter(|v| !prior_rows.contains(v))
        .collect();
    // Schema 9 adds exactly one protected receipt and private footprint pair
    // per original commit. They remain application-owned; they do not expand
    // the candidate's eight project rows or six direct blob references.
    let mut protected = BTreeSet::new();
    for original in [stage_command(&r), final_command(&r)] {
        let suffix = format!("{:x}", Sha256::digest(original.as_bytes()));
        protected.extend([
            (
                InventoryRecordKind::Command,
                format!("execution-continuity:receipt:v1:{suffix}"),
            ),
            (
                InventoryRecordKind::Command,
                format!("execution-continuity:footprint:v1:{suffix}"),
            ),
            (
                InventoryRecordKind::Projection,
                format!("execution.continuity.footprint.v1.{suffix}"),
            ),
        ]);
    }
    let expected_rows = expected.union(&protected).cloned().collect::<BTreeSet<_>>();
    assert_eq!(new_rows, expected_rows);
    for (kind, id) in &protected {
        let row = inventory
            .records
            .iter()
            .find(|v| v.kind == *kind && &v.id == id)
            .unwrap();
        assert_eq!(row.disposition, InventoryDisposition::Application);
        assert_eq!(
            row.ownership.as_ref(),
            Some(&codeswitch_storage::InventoryOwnership {
                application: true,
                projects: vec![],
            })
        );
    }
    for (kind, id) in &expected {
        let row = inventory
            .records
            .iter()
            .find(|v| v.kind == *kind && &v.id == id)
            .unwrap();
        assert_eq!(row.disposition, InventoryDisposition::ProjectExclusive);
        let owner = row.ownership.as_ref().unwrap();
        assert!(!owner.application);
        assert_eq!(
            owner.projects,
            vec![r.selection.expected_project_id.to_string()]
        );
    }
    let mut scan = store
        .begin_deletion_inventory(&r.selection.expected_project_id.to_string())
        .unwrap();
    let mut edges = BTreeSet::new();
    loop {
        let page = scan.next_page(7).unwrap();
        for edge in page.resource_references {
            let id = (edge.record_kind, edge.record_id);
            if expected.contains(&id) {
                assert_eq!(
                    edge.resource,
                    InventoryResource::blob(&saved.record.frozen_record)
                );
                assert!(edges.insert(id));
            }
        }
        if page.complete {
            break;
        }
    }
    let mut expected_edges = expected;
    expected_edges.remove(&(InventoryRecordKind::Projection, index_key(&r)));
    expected_edges.remove(&(
        InventoryRecordKind::Event,
        final_proof.events[1].sequence.to_string(),
    ));
    assert_eq!(edges, expected_edges);
    assert_eq!(edges.len(), 6);
    assert!(!inventory.domain_coverage_complete && !inventory.confirmation_available);
}

#[test]
fn conflict_candidate_keeps_expected_bytes_and_published_result_distinct() {
    fn conflict(root: &Path) {
        fs::write(root.join("app.txt"), "different right edit\n").unwrap();
    }
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, conflict]);
    let r = request(&f, &artifacts);
    let saved = publish(&f, &r);
    assert_eq!(saved.record.outcome, IntegrationCandidateOutcome::Conflicts);
    let view = inspect(&f, &r);
    assert_eq!(view.bytes, IntegrationCandidatePublicationBytes::Intact);
    assert!(view.record.candidate.is_none());
    assert!(view.published.is_some() && view.record.conflict_count > 0);
}

#[test]
fn durable_stage_precedes_blob_write_and_failure_retains_only_expected_bytes() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let mut owner = prepare(&f, &r, &VolumeCancellation::default());
    api::hooks::FAIL_BEFORE_BLOB.replace(true);
    assert!(owner.publish(&f.blobs).is_err());
    let before = inspect(&f, &r);
    assert_eq!(before.bytes, IntegrationCandidatePublicationBytes::Missing);
    assert!(before.published.is_none());
    assert!(!blob_path(&f, &before).exists());
    missing_publication(&f, &r);
    let expected = snapshot(&f, &r);
    let resource = expected
        .resources
        .iter()
        .find(|v| v.resource.identity == before.record.frozen_record.hash)
        .unwrap();
    assert_eq!(resource.reference_count, 3);
    owner.publish(&f.blobs).unwrap();
    let after = inspect(&f, &r);
    assert_eq!(after.stage_source, before.stage_source);
    assert_eq!(after.bytes, IntegrationCandidatePublicationBytes::Intact);
    assert!(after.published.is_some());
}

#[test]
fn lost_stage_ack_reuses_original_bytes_without_recomputing_or_duplicate_events() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let mut owner = prepare(&f, &r, &VolumeCancellation::default());
    api::hooks::COMPUTES.replace(0);
    api::hooks::LOST_STAGE_ACK.replace(true);
    assert!(owner.publish(&f.blobs).is_err());
    let before = inspect(&f, &r);
    assert_eq!(before.bytes, IntegrationCandidatePublicationBytes::Missing);
    owner.publish(&f.blobs).unwrap();
    assert_eq!(api::hooks::COMPUTES.with_borrow(|v| *v), 1);
    assert_eq!(inspect(&f, &r).stage_source, before.stage_source);
    assert_eq!(
        f.service
            .store
            .replay(
                &format!("integration-candidate-publication:{}", r.command_id),
                0,
                2
            )
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn stop_after_blob_preserves_unpublished_expectation_and_does_not_resume_on_reopen() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let stop = VolumeCancellation::default();
    let mut owner = prepare(&f, &r, &stop);
    api::hooks::STOP_AFTER_BLOB.replace(true);
    assert!(owner.publish(&f.blobs).is_err());
    let before = inspect(&f, &r);
    assert!(before.published.is_none());
    assert_eq!(before.bytes, IntegrationCandidatePublicationBytes::Intact);
    assert!(owner.publish(&f.blobs).is_err());
    drop(owner);
    let reopened = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
    let session = reopened.begin_execution_lifecycle().unwrap();
    let after = reopened
        .integration_candidates()
        .publication_inspection(&session, &r, &f.blobs)
        .unwrap()
        .unwrap();
    assert_eq!(after.stage_source, before.stage_source);
    assert!(after.published.is_none() && !after.execution_available);
    let IntegrationCandidatePreparation::Prepared(mut fresh) = reopened
        .integration_candidates()
        .prepare_user(&session, &r, &VolumeCancellation::default())
        .unwrap()
    else {
        panic!("only fresh computation is available")
    };
    assert!(fresh.publish(&f.blobs).is_err());
    assert!(reopened
        .integration_candidates()
        .receipt(&session, &r)
        .unwrap()
        .is_none());
}

#[test]
fn final_ack_after_stop_ignores_later_stage_damage_without_backfill() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let stop = VolumeCancellation::default();
    let mut owner = prepare(&f, &r, &stop);
    api::hooks::LOST_ACK.replace(true);
    assert!(owner.publish(&f.blobs).is_err());
    let saved = f
        .service
        .integration_candidates()
        .receipt(&f.session, &r)
        .unwrap()
        .unwrap();
    f.service
        .store
        .commit(
            &stage_key(&r),
            1,
            "damage-expected-stage",
            &json!({"damaged":true}),
            &[],
        )
        .unwrap();
    stop.cancel();
    stop_plan(&f, &r);
    let before = snapshot(&f, &r);
    let ack = owner.publish(&f.blobs).unwrap();
    assert!(ack.duplicate);
    assert_eq!(json(&ack.record).unwrap(), json(&saved.record).unwrap());
    assert_eq!(snapshot(&f, &r), before);
    assert!(f
        .service
        .integration_candidates()
        .publication_inspection(&f.session, &r, &f.blobs)
        .is_err());
}

#[test]
fn inspector_rejects_missing_and_rolled_back_final_index_with_intact_candidate() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    publish(&f, &r);
    let original_index = f
        .service
        .store
        .load_projection(&index_key(&r))
        .unwrap()
        .unwrap();
    let later = request(&f, &artifacts);
    publish(&f, &later);
    assert!(inspect(&f, &r).published.is_some());
    assert!(f
        .service
        .store
        .load_command_evidence(&record_key(&later), &final_command(&later))
        .unwrap()
        .is_some());
    // Only the observed advisory head is replaced. Later real encrypted
    // command/event rows remain intact; this is not a physical SQL rollback.
    for damaged in [None, Some(original_index)] {
        let _override = Override::set(index_key(&r), damaged);
        assert!(f
            .service
            .integration_candidates()
            .publication_inspection(&f.session, &r, &f.blobs)
            .is_err());
    }
    assert!(inspect(&f, &r).published.is_some());
}

#[test]
fn blob_missing_and_corruption_do_not_change_original_published_facts() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let saved = publish(&f, &r);
    let original = inspect(&f, &r);
    let path = blob_path(&f, &original);
    fs::write(&path, b"corrupt encrypted object").unwrap();
    let corrupt = inspect(&f, &r);
    assert_eq!(
        corrupt.bytes,
        IntegrationCandidatePublicationBytes::Unverifiable
    );
    assert_eq!(
        json(&corrupt.published.unwrap().record).unwrap(),
        json(&saved.record).unwrap()
    );
    fs::remove_file(path).unwrap();
    let missing = inspect(&f, &r);
    assert_eq!(missing.bytes, IntegrationCandidatePublicationBytes::Missing);
    assert_eq!(missing.stage_source, original.stage_source);
    assert!(missing.published.is_some());
}

#[test]
fn changed_original_capture_rejects_new_stage_before_any_blob_publication() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let mut owner = prepare(&f, &r, &VolumeCancellation::default());
    let capture = format!(
        "workspace.capture.v1.{}",
        artifacts[0].source.job.capture_id
    );
    let revision = f
        .service
        .store
        .load_projection(&capture)
        .unwrap()
        .unwrap()
        .revision;
    f.service
        .store
        .commit(
            &capture,
            revision,
            "changed-original-capture",
            &json!({"missing":"original"}),
            &[],
        )
        .unwrap();
    let before = snapshot(&f, &r);
    let files = fs::read_dir(f._temp.path().join("blobs")).unwrap().count();
    assert!(owner.publish(&f.blobs).is_err());
    assert_eq!(snapshot(&f, &r), before);
    assert_eq!(
        fs::read_dir(f._temp.path().join("blobs")).unwrap().count(),
        files
    );
    assert!(f
        .service
        .store
        .load_projection(&stage_key(&r))
        .unwrap()
        .is_none());
}

#[test]
fn exact_legacy_candidate_ack_stays_unmapped_without_creating_a_stage() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let backup = f._temp.path().join("before-candidate.db");
    f.service.store.backup_to(&backup).unwrap();
    let original = publish(&f, &r);
    // Reproduce the previous ordinary Store commit with genuinely computed
    // candidate bytes and the complete original source database snapshot.
    let store = Store::restore_from(&backup, f._temp.path().join("legacy.db"), &KEY).unwrap();
    let index = json!({"revision":1,"ids":[r.command_id]});
    store
        .commit_with_updates(
            &record_key(&r),
            0,
            &final_command(&r),
            &json(&original.record).unwrap(),
            &[
                NewEvent::new(
                    format!("integration-candidate:{}", r.command_id),
                    "integrationCandidateFrozen",
                    json(&original.record).unwrap(),
                ),
                NewEvent::new(
                    format!(
                        "integration-candidate-index:{}",
                        r.selection.expected_project_id
                    ),
                    "integrationCandidateIndexChanged",
                    index.clone(),
                ),
            ],
            &[ProjectionUpdate {
                key: index_key(&r),
                expected_revision: 0,
                value: index,
            }],
            &[],
        )
        .unwrap();
    let service = CoordinatorService::new(store);
    let before = service
        .store
        .project_deletion_inventory(&r.selection.expected_project_id.to_string())
        .unwrap();
    let IntegrationCandidatePreparation::Existing(ack) = service
        .integration_candidates()
        .prepare_user(&f.session, &r, &VolumeCancellation::default())
        .unwrap()
    else {
        panic!("exact legacy ACK")
    };
    assert_eq!(json(&ack.record).unwrap(), json(&original.record).unwrap());
    assert!(ack.duplicate);
    assert!(service
        .integration_candidates()
        .publication_inspection(&f.session, &r, &f.blobs)
        .unwrap()
        .is_none());
    let after = service
        .store
        .project_deletion_inventory(&r.selection.expected_project_id.to_string())
        .unwrap();
    assert_eq!(before, after);
    assert_eq!(
        after
            .records
            .iter()
            .find(|v| v.kind == InventoryRecordKind::Command && v.id == final_command(&r))
            .unwrap()
            .disposition,
        InventoryDisposition::Unmapped
    );
    assert!(service
        .store
        .load_projection(&stage_key(&r))
        .unwrap()
        .is_none());
}

// Test hooks only alter observed data or append an extra refusing guard. Reset
// them during unwinding so a failing case cannot alter another test's behavior.
struct HookReset;
impl Drop for HookReset {
    fn drop(&mut self) {
        api::hooks::STAGE_GUARD.take();
        api::hooks::SELECTION_PROOF.take();
        api::hooks::FAIL_BEFORE_BLOB.replace(false);
        api::hooks::LOST_STAGE_ACK.replace(false);
        api::hooks::LOST_ACK.replace(false);
        api::hooks::STOP_AFTER_BLOB.replace(false);
    }
}
fn encrypted_blob_files(f: &Fixture) -> std::collections::BTreeMap<String, Vec<u8>> {
    fs::read_dir(f._temp.path().join("blobs"))
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (
                entry.file_name().into_string().unwrap(),
                fs::read(entry.path()).unwrap(),
            )
        })
        .collect()
}
fn absent_stage_and_final(f: &Fixture, r: &IntegrationCandidateRequest) {
    missing_publication(f, r);
    assert!(f
        .service
        .store
        .load_projection(&stage_key(r))
        .unwrap()
        .is_none());
    assert!(f
        .service
        .store
        .load_command_evidence(&stage_key(r), &stage_command(r))
        .unwrap()
        .is_none());
    assert!(f
        .service
        .store
        .replay(
            &format!("integration-candidate-publication:{}", r.command_id),
            0,
            2
        )
        .unwrap()
        .is_empty());
}

#[test]
fn persisted_shape_valid_project_without_original_event_cannot_attribute_a_stage() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let mut r = request(&f, &artifacts);
    let key = crate::service::PROJECTION_KEY;
    let old = f.service.store.load_projection(key).unwrap().unwrap();
    let original_command = f.service.store.latest_command_id(key).unwrap().unwrap();
    let original_proof = f
        .service
        .store
        .load_command_evidence(key, &original_command)
        .unwrap()
        .unwrap();
    let mut forged = old.value.clone();
    forged["snapshot"]["revision"] = json!(old.revision + 1);
    f.service
        .store
        .commit(
            key,
            old.revision,
            "forged-current-project-no-original-event",
            &forged,
            &[],
        )
        .unwrap();
    r.expected_project_revision = old.revision + 1;
    // Old mutable current-input shape checks pass. Fresh attribution must still
    // reject the real persisted primary response with no original project event.
    let mut owner = prepare(&f, &r, &VolumeCancellation::default());
    let inventory = snapshot(&f, &r);
    let blobs = encrypted_blob_files(&f);
    assert!(matches!(
        owner.publish(&f.blobs),
        Err(Error::InvalidInput(_))
    ));
    assert_eq!(snapshot(&f, &r), inventory);
    assert_eq!(encrypted_blob_files(&f), blobs);
    absent_stage_and_final(&f, &r);
    assert_eq!(
        f.service
            .store
            .load_command_evidence(key, &original_command)
            .unwrap()
            .unwrap(),
        original_proof
    );
    assert!(f
        .service
        .store
        .load_command_evidence(key, "forged-current-project-no-original-event")
        .unwrap()
        .unwrap()
        .events
        .is_empty());
}

#[test]
fn selection_original_evidence_corruption_views_cannot_attribute_a_stage() {
    let _reset = HookReset;
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let selection_key = format!(
        "desktop.plan-selection.v1.{}",
        r.selection.expected_project_id
    );
    let command = f
        .service
        .store
        .latest_command_id(&selection_key)
        .unwrap()
        .unwrap();
    let original = f
        .service
        .store
        .load_command_evidence(&selection_key, &command)
        .unwrap()
        .unwrap();
    let mut wrong_payload = original.clone();
    wrong_payload.events[0].payload["actor"] = json!("system");
    let mut wrong_project = original.clone();
    wrong_project.events[0].project_id = Uuid::new_v4().to_string();
    let mut old_revision = original.clone();
    old_revision.result.revision = 0;
    let mut wrong_head = original.clone();
    wrong_head.projection["registrationDigest"] = json!("f".repeat(64));
    let inventory = snapshot(&f, &r);
    let blobs = encrypted_blob_files(&f);
    // These are explicit negative read-view substitutions at the new source
    // reader, not physical SQL mutation or synthetic positive authority.
    for corrupt in [
        None,
        Some(wrong_payload),
        Some(wrong_project),
        Some(old_revision),
        Some(wrong_head),
    ] {
        let mut owner = prepare(&f, &r, &VolumeCancellation::default());
        api::hooks::SELECTION_PROOF.replace(Some(corrupt));
        assert!(matches!(
            owner.publish(&f.blobs),
            Err(Error::InvalidState(_))
        ));
        api::hooks::SELECTION_PROOF.take();
        absent_stage_and_final(&f, &r);
        assert_eq!(snapshot(&f, &r), inventory);
        assert_eq!(encrypted_blob_files(&f), blobs);
        assert_eq!(
            f.service
                .store
                .load_command_evidence(&selection_key, &command)
                .unwrap()
                .unwrap(),
            original
        );
    }
    assert!(!publish(&f, &r).duplicate);
}

#[test]
fn real_stale_guard_refuses_expected_stage_atomically_before_blob_io() {
    let _reset = HookReset;
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let stale_key = "candidate-inventory-test-stale-guard";
    f.service
        .store
        .commit(
            stale_key,
            0,
            "candidate-inventory-test-stale-guard-command",
            &json!({"revision":1}),
            &[],
        )
        .unwrap();
    let inventory = snapshot(&f, &r);
    let blobs = encrypted_blob_files(&f);
    let mut owner = prepare(&f, &r, &VolumeCancellation::default());
    api::hooks::STAGE_GUARD.replace(Some(ProjectionGuard {
        key: stale_key.into(),
        expected_revision: 0,
    }));
    api::hooks::COMPUTES.replace(0);
    assert!(matches!(
        owner.publish(&f.blobs),
        Err(Error::Persistence(_))
    ));
    assert!(
        api::hooks::STAGE_GUARD.with_borrow(|v| v.is_none()),
        "actual commit boundary reached"
    );
    assert_eq!(snapshot(&f, &r), inventory);
    assert_eq!(encrypted_blob_files(&f), blobs);
    absent_stage_and_final(&f, &r);
    assert!(!owner.publish(&f.blobs).unwrap().duplicate);
    assert_eq!(api::hooks::COMPUTES.with_borrow(|v| *v), 1);
    assert_eq!(
        inspect(&f, &r).bytes,
        IntegrationCandidatePublicationBytes::Intact
    );
}

#[test]
fn different_retained_result_cannot_replace_original_expected_stage() {
    let _reset = HookReset;
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let mut changed = r.clone();
    changed.artifacts.swap(0, 1);
    let mut original = prepare(&f, &r, &VolumeCancellation::default());
    let mut other = prepare(&f, &changed, &VolumeCancellation::default());
    api::hooks::FAIL_BEFORE_BLOB.replace(true);
    assert!(matches!(
        original.publish(&f.blobs),
        Err(Error::Persistence(_))
    ));
    let expected = inspect(&f, &r);
    let inventory = snapshot(&f, &r);
    let blobs = encrypted_blob_files(&f);
    assert!(matches!(
        other.publish(&f.blobs),
        Err(Error::InvalidState(_))
    ));
    assert_eq!(snapshot(&f, &r), inventory);
    assert_eq!(encrypted_blob_files(&f), blobs);
    assert_eq!(inspect(&f, &r).stage_source, expected.stage_source);
    missing_publication(&f, &r);
    let saved = original.publish(&f.blobs).unwrap();
    assert_eq!(saved.record.frozen_record, expected.record.frozen_record);
}

#[test]
fn two_actual_candidate_ids_share_exact_blob_without_collapsing_reference_edges() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let a = request(&f, &artifacts);
    let b = request(&f, &artifacts);
    let first = publish(&f, &a);
    let bytes = encrypted_blob_files(&f);
    let second = publish(&f, &b);
    assert_ne!(a.command_id, b.command_id);
    assert_eq!(first.record.frozen_record, second.record.frozen_record);
    assert_eq!(
        encrypted_blob_files(&f),
        bytes,
        "existing encrypted content is not rewritten"
    );
    let inventory = snapshot(&f, &a);
    let resource = inventory
        .resources
        .iter()
        .find(|v| v.resource == InventoryResource::blob(&first.record.frozen_record))
        .unwrap();
    assert_eq!(resource.reference_count, 12);
    assert_eq!(
        resource.referenced_by_projects,
        vec![a.selection.expected_project_id.to_string()]
    );
    assert!(!resource.referenced_by_application && !resource.shared);
    assert_ne!(
        inspect(&f, &a).stage_source.command_id,
        inspect(&f, &b).stage_source.command_id
    );
}

#[test]
fn actual_project_navigation_does_not_reassign_saved_or_pending_candidates() {
    use crate::service::projects::{OpenProjectRequest, ProjectOpenOperation};
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let a = request(&f, &artifacts);
    let pending = request(&f, &artifacts);
    let saved = publish(&f, &a);
    let mut owner = prepare(&f, &pending, &VolumeCancellation::default());
    let next_root = f._temp.path().join("second-project");
    fs::create_dir(&next_root).unwrap();
    let catalog = f.service.project_catalog(&f.session).unwrap();
    let opened = f
        .service
        .open_project_fixture(
            &f.session,
            &OpenProjectRequest {
                command_id: "candidate-inventory-second-project".into(),
                expected_project_id: catalog.selected_project_id,
                expected_project_revision: catalog.project_revision,
                expected_catalog_revision: catalog.revision,
                operation: ProjectOpenOperation::Register {
                    name: "Second actual project".into(),
                    root_path: next_root.to_str().unwrap().into(),
                },
            },
        )
        .unwrap();
    assert_ne!(opened.project_id, a.selection.expected_project_id);
    let before = snapshot(&f, &a);
    let blobs = encrypted_blob_files(&f);
    assert!(owner.publish(&f.blobs).is_err());
    absent_stage_and_final(&f, &pending);
    assert_eq!(snapshot(&f, &a), before);
    assert_eq!(encrypted_blob_files(&f), blobs);
    assert_eq!(
        inspect(&f, &a).record.frozen_record,
        saved.record.frozen_record
    );
    let other = f
        .service
        .store
        .project_deletion_inventory(&opened.project_id.to_string())
        .unwrap();
    for (kind, id) in [
        (InventoryRecordKind::Projection, stage_key(&a)),
        (InventoryRecordKind::Command, stage_command(&a)),
        (InventoryRecordKind::Projection, record_key(&a)),
        (InventoryRecordKind::Command, final_command(&a)),
        (InventoryRecordKind::Projection, index_key(&a)),
    ] {
        let row = other
            .records
            .iter()
            .find(|v| v.kind == kind && v.id == id)
            .unwrap();
        assert_eq!(row.disposition, InventoryDisposition::OtherProject);
        assert_eq!(
            row.ownership.as_ref().unwrap().projects,
            vec![a.selection.expected_project_id.to_string()]
        );
    }
    assert!(!other
        .resources
        .iter()
        .any(|v| v.resource == InventoryResource::blob(&saved.record.frozen_record)));
    let original = snapshot(&f, &a);
    let resource = original
        .resources
        .iter()
        .find(|v| v.resource == InventoryResource::blob(&saved.record.frozen_record))
        .unwrap();
    assert_eq!(
        resource.referenced_by_projects,
        vec![a.selection.expected_project_id.to_string()]
    );
    assert_eq!(resource.reference_count, 6);
    let mut wrong_project = a.clone();
    wrong_project.selection.expected_project_id = opened.project_id;
    assert!(matches!(
        f.service.integration_candidates().publication_inspection(
            &f.session,
            &wrong_project,
            &f.blobs
        ),
        Err(Error::InvalidState(message))
            if message == "Integration candidate inputs or immutable evidence could not be authenticated"
    ));
}

#[test]
fn distinct_candidate_publishers_preserve_both_index_entries_and_atomic_mappings() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let a = request(&f, &artifacts);
    let b = request(&f, &artifacts);
    let first = prepare(&f, &a, &VolumeCancellation::default());
    let second = prepare(&f, &b, &VolumeCancellation::default());
    let barrier = std::sync::Barrier::new(2);
    let (one, two) = std::thread::scope(|scope| {
        let run = |mut owner: Box<PreparedIntegrationCandidate<'_>>| {
            barrier.wait();
            owner.publish(&f.blobs).unwrap()
        };
        let left = scope.spawn(move || run(first));
        let right = scope.spawn(move || run(second));
        (left.join().unwrap(), right.join().unwrap())
    });
    assert!(!one.duplicate && !two.duplicate);
    let index = f
        .service
        .store
        .load_projection(&index_key(&a))
        .unwrap()
        .unwrap();
    assert_eq!(index.revision, 2);
    let ids: BTreeSet<Uuid> = serde_json::from_value(index.value["ids"].clone()).unwrap();
    assert_eq!(ids, BTreeSet::from([a.command_id, b.command_id]));
    assert!(inspect(&f, &a).published.is_some() && inspect(&f, &b).published.is_some());
    let inventory = snapshot(&f, &a);
    for r in [&a, &b] {
        let proof = f
            .service
            .store
            .load_command_evidence(&record_key(r), &final_command(r))
            .unwrap()
            .unwrap();
        assert_eq!(proof.events.len(), 2);
        for (kind, id) in [
            (InventoryRecordKind::Projection, record_key(r)),
            (InventoryRecordKind::Command, final_command(r)),
            (
                InventoryRecordKind::Event,
                proof.events[0].sequence.to_string(),
            ),
            (
                InventoryRecordKind::Event,
                proof.events[1].sequence.to_string(),
            ),
        ] {
            let row = inventory
                .records
                .iter()
                .find(|v| v.kind == kind && v.id == id)
                .unwrap();
            assert_eq!(row.disposition, InventoryDisposition::ProjectExclusive);
        }
    }
    let resource = inventory
        .resources
        .iter()
        .find(|v| v.resource == InventoryResource::blob(&one.record.frozen_record))
        .unwrap();
    assert_eq!(resource.reference_count, 12);
}

#[test]
fn changed_expected_stage_head_blocks_new_bytes_and_retained_final_publication() {
    let _reset = HookReset;
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let mut owner = prepare(&f, &r, &VolumeCancellation::default());
    api::hooks::FAIL_BEFORE_BLOB.replace(true);
    assert!(matches!(
        owner.publish(&f.blobs),
        Err(Error::Persistence(_))
    ));
    let original = f
        .service
        .store
        .load_command_evidence(&stage_key(&r), &stage_command(&r))
        .unwrap()
        .unwrap();
    let mut changed = original.projection.clone();
    changed["candidate"]["frozenRecord"]["hash"] = json!("0".repeat(64));
    f.service
        .store
        .commit(
            &stage_key(&r),
            1,
            "replace-expected-stage-source",
            &changed,
            &[],
        )
        .unwrap();
    let inventory = snapshot(&f, &r);
    let blobs = encrypted_blob_files(&f);
    assert!(matches!(
        owner.publish(&f.blobs),
        Err(Error::InvalidState(_))
    ));
    assert!(f
        .service
        .integration_candidates()
        .publication_inspection(&f.session, &r, &f.blobs)
        .is_err());
    missing_publication(&f, &r);
    assert_eq!(snapshot(&f, &r), inventory);
    assert_eq!(encrypted_blob_files(&f), blobs);
    assert_eq!(
        f.service
            .store
            .load_command_evidence(&stage_key(&r), &stage_command(&r))
            .unwrap()
            .unwrap(),
        original
    );
}

// These fixtures use the real User conversation producer before creating any
// workspace/artifact pins. No old artifact's selection revision is rewritten.
pub(super) fn change_reader_conversation(
    service: &CoordinatorService,
    session: &CoreSession,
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
pub(super) fn catalog_reader_fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let source = temp.path().join("source");
    fs::create_dir(&source).unwrap();
    git2::Repository::init(&source).unwrap();
    fs::write(source.join("app.txt"), "original captured bytes\n").unwrap();
    let database = temp.path().join("projects.db");
    let (mut service, session, provider_lock) =
        crate::connections::current::tests::fixture_service(temp.path(), &KEY);
    service.runtime_policy_trust = crate::runtime_policy::PRODUCTION_TRUST;
    let service = Arc::new(service);
    let session = Arc::new(session);
    crate::admission::initialization::initialize_fixture(&service, &session);
    let blobs = BlobStore::open(temp.path().join("blobs"), &KEY).unwrap();
    let snapshot = service
        .execute(Command {
            command_id: "project".into(),
            expected_revision: 0,
            actor: Actor::User,
            operation: Operation::CreateProject {
                name: "Fixture".into(),
                root_path: source.to_str().unwrap().into(),
            },
        })
        .unwrap();
    let project = Uuid::parse_str(&snapshot.project.unwrap().id).unwrap();
    let created_conversation = change_reader_conversation(
        &service,
        &session,
        project,
        crate::conversations::ConversationOperation::Create {
            title: "First catalog conversation".into(),
            objective: "Build bounded fixture".into(),
            supervisor_provider: ProviderKind::Codex,
        },
    );
    assert_eq!(created_conversation.selection_revision, 1);
    let created = service.production_plan_snapshot().unwrap();
    let selection = created.selection.unwrap();
    let selected = ProductionSelectionRequest {
        expected_project_id: project,
        expected_selection_revision: selection.revision,
        expected_team_id: selection.team_id,
    };
    let team = created.team.unwrap();
    let providers = [ProviderKind::Codex, ProviderKind::Claude];
    let workers = providers
        .into_iter()
        .map(|provider| UserAuthoredWorker {
            provider,
            title: "Prepare workspace".into(),
            scope: vec!["app.txt".into()],
            deliverables: vec!["Working implementation".into()],
            acceptance_checks: vec!["Pass fixture".into()],
            depends_on: vec![],
        })
        .collect();
    let drafted = service
        .save_production_draft(
            &session,
            &SaveProductionDraftRequest {
                command_id: "draft".into(),
                selection: selected.clone(),
                expected_revision: team.revision,
                expected_draft_revision: team.draft_revision,
                workers,
            },
        )
        .unwrap()
        .team
        .unwrap();
    let draft = drafted.draft.unwrap();
    let approved = service
        .approve_production_plan(
            &session,
            &ApproveProductionPlanRequest {
                command_id: "approve".into(),
                selection: selected.clone(),
                expected_revision: drafted.revision,
                draft_revision: draft.revision,
                content_hash: draft.content_hash,
            },
        )
        .unwrap()
        .team
        .unwrap()
        .approved
        .unwrap();
    let published = service
        .prepare_project_baseline(
            &session,
            &CaptureProjectBaselineRequest {
                command_id: "capture".into(),
                expected_project_id: project,
                expected_selection_revision: 0,
                selected_paths: vec!["app.txt".into()],
            },
        )
        .unwrap()
        .publish(&blobs)
        .unwrap();
    service
        .commit_project_baseline(&session, &published, project)
        .unwrap();
    let assignments: Vec<_> = approved.assignments.iter().collect();
    let requests = assignments
        .into_iter()
        .enumerate()
        .map(|(i, a)| PrepareAssignmentWorkspaceRequest {
            command_id: format!("job-{i}"),
            selection: selected.clone(),
            approved_plan_revision: approved.revision,
            approved_plan_hash: approved.content_hash.clone(),
            assignment_id: a.id,
            assignment_generation: a.generation,
            expected_capture_selection_revision: 1,
            expected_revision: 0,
        })
        .collect();
    Fixture {
        root: temp.path().join("volumes"),
        _temp: temp,
        _provider_lock: provider_lock,
        service,
        session,
        blobs,
        source,
        database,
        requests,
    }
}
pub(super) fn migrated_legacy_reader_fixture() -> Fixture {
    use crate::conversations::{ConversationOperation, PlanSelectionSource};
    let mut f = Fixture::new();
    let project = f.requests[0].selection.expected_project_id;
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
    let renamed = change_reader_conversation(
        &f.service,
        &f.session,
        project,
        ConversationOperation::Rename {
            conversation_id: old.conversation_id,
            title: "Migrated original conversation".into(),
        },
    );
    assert_eq!(renamed.selection_revision, 1);
    assert_eq!(
        f.service
            .authenticated_plan_selection(project)
            .unwrap()
            .unwrap()
            .2,
        PlanSelectionSource::LegacyPrimary
    );
    let selected = change_reader_conversation(
        &f.service,
        &f.session,
        project,
        ConversationOperation::Select {
            conversation_id: old.conversation_id,
        },
    );
    assert_eq!(selected.selection_revision, 2);
    assert_eq!(selected.team_id, old.team_id);
    assert_eq!(
        f.service
            .store
            .load_command_evidence(&guard.key, &command)
            .unwrap()
            .unwrap(),
        original
    );
    for request in &mut f.requests {
        request.selection.expected_selection_revision = selected.selection_revision;
    }
    f
}
fn assert_candidate_reader_conversation(f: &Fixture, expected_revision: u64) {
    use crate::conversations::{ConversationOperation, PlanSelectionSource};
    let project = f.requests[0].selection.expected_project_id;
    let (selection, guard, source) = f
        .service
        .authenticated_plan_selection(project)
        .unwrap()
        .unwrap();
    assert_eq!(selection.revision, expected_revision);
    let PlanSelectionSource::ConversationCatalog { command_id } = source else {
        panic!("expected real catalog companion selection");
    };
    // Companion-backed revision 1 has no legacy primary selection command.
    if expected_revision == 1 {
        assert!(f
            .service
            .store
            .latest_command_id(&guard.key)
            .unwrap()
            .is_none());
    }
    let legacy_command = f.service.store.latest_command_id(&guard.key).unwrap();
    let legacy_proof = legacy_command.as_ref().map(|command| {
        f.service
            .store
            .load_command_evidence(&guard.key, command)
            .unwrap()
            .unwrap()
    });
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
    let artifacts = outputs(f, [left, right]);
    let r = request(f, &artifacts);
    let saved = publish(f, &r);
    let historical = serde_json::to_value(inspect(f, &r)).unwrap();
    assert_eq!(
        inspect(f, &r).record.candidate_id,
        saved.record.candidate_id
    );
    let mut pending_request = r.clone();
    pending_request.command_id = Uuid::new_v4();
    let mut pending = prepare(f, &pending_request, &VolumeCancellation::default());
    let switched = change_reader_conversation(
        &f.service,
        &f.session,
        project,
        ConversationOperation::Create {
            title: "Different selected conversation".into(),
            objective: "Separate user work".into(),
            supervisor_provider: ProviderKind::Codex,
        },
    );
    assert_ne!(switched.conversation_id, selection.conversation_id);
    assert!(pending.publish(&f.blobs).is_err());
    assert!(f
        .service
        .integration_candidates()
        .prepare_user(&f.session, &pending_request, &VolumeCancellation::default())
        .is_err());
    missing_publication(f, &pending_request);
    assert!(f
        .service
        .integration_candidates()
        .publication_inspection(&f.session, &pending_request, &f.blobs)
        .unwrap()
        .is_none());
    let IntegrationCandidatePreparation::Existing(ack) = f
        .service
        .integration_candidates()
        .prepare_user(&f.session, &r, &VolumeCancellation::default())
        .unwrap()
    else {
        panic!("exact original publication must remain historical");
    };
    assert_eq!(
        serde_json::to_value(&ack.record).unwrap(),
        serde_json::to_value(&saved.record).unwrap()
    );
    assert_eq!(ack.source, saved.source);
    assert_eq!(serde_json::to_value(inspect(f, &r)).unwrap(), historical);
    assert_eq!(
        f.service
            .store
            .load_command_evidence(&catalog_key, &stored_command)
            .unwrap()
            .unwrap(),
        selected_proof
    );
    assert_eq!(
        legacy_command.as_ref().map(|command| {
            f.service
                .store
                .load_command_evidence(&guard.key, command)
                .unwrap()
                .unwrap()
        }),
        legacy_proof
    );
}
#[test]
fn candidate_inventory_accepts_first_catalog_selection_and_fences_switched_owner() {
    assert_candidate_reader_conversation(&catalog_reader_fixture(), 1);
}
#[test]
fn candidate_inventory_accepts_reselected_migrated_legacy_and_keeps_original_history() {
    assert_candidate_reader_conversation(&migrated_legacy_reader_fixture(), 2);
}
