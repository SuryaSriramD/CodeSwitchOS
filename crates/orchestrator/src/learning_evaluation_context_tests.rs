use super::*;
use crate::connections::ProviderSubmissionBinding;
use crate::project_lifecycle::{project_lifecycle_key, ProjectLifecycle, ProjectLifecycleState};
use std::cell::Cell;

fn fixture() -> Fixture {
    // Keep the actual current-creation Store/Core/lease through all later
    // source writes; reopening a bare legacy store cannot initialize providers.
    Fixture::with_provider_current()
}
pub(super) fn promote(f: &Fixture) -> LearningEvaluationView {
    let view = f.prepare();
    f.complete(&view, EvaluationArm::Baseline, Some("fixture"));
    f.complete(&view, EvaluationArm::Candidate, Some("fixture"));
    f.check(&view, EvaluationArm::Baseline, false);
    assert_eq!(
        f.check(&view, EvaluationArm::Candidate, true).phase,
        "evaluated"
    );
    f.service
        .promote_learning_evaluation(&f.session, f.project, view.id, &view.review_digest)
        .unwrap();
    view
}
fn binding(f: &Fixture, request: Uuid) -> ProviderSubmissionBinding {
    use std::os::unix::fs::PermissionsExt;
    // Legitimate compound format activation can invalidate the private cache.
    // Recollect the actual provider namespace before this new native binding.
    crate::connections::current::tests::warm(&f.service, &f.session);
    let path = f
        .dir
        .path()
        .canonicalize()
        .unwrap()
        .join("context-fixture-runtime");
    if !path.exists() {
        std::fs::write(&path, b"#!/bin/sh\nexit 99\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let runtime = codeswitch_providers::qualification::measure_runtime_file(&path).unwrap();
    f.service
        .prepare_provider_submission(
            &f.session,
            codeswitch_providers::ProviderKind::Codex,
            request,
            f.project,
            "fixture-runtime",
            &runtime,
        )
        .unwrap()
}
fn prepare(f: &Fixture) -> PreparedLearningContext {
    f.service
        .prepare_active_learning_context(&f.session, f.project, &f.blobs)
        .unwrap()
}
fn bind(f: &Fixture, binding: &ProviderSubmissionBinding, context: &PreparedLearningContext) {
    f.service
        .bind_provider_learning_context(&f.session, binding, context, &f.blobs)
        .unwrap();
}
fn refused(f: &Fixture, binding: &ProviderSubmissionBinding, context: &PreparedLearningContext) {
    let writes = Cell::new(0);
    assert!(f
        .service
        .with_provider_submission_learning(&f.session, binding, context, &f.blobs, || {
            writes.set(writes.get() + 1);
            Ok(())
        })
        .is_err());
    assert_eq!(
        writes.get(),
        0,
        "invalidated sources must not reach the actual outbound closure"
    );
}
pub(super) fn db(f: &Fixture) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(&f.database_path).unwrap();
    db.pragma_update(None, "key", format!("x'{}'", "51".repeat(32)))
        .unwrap();
    db.pragma_update(None, "foreign_keys", "OFF").unwrap();
    db
}
fn history_source(f: &Fixture) -> (BlobRef, u64) {
    let candidate = f
        .service
        .learning()
        .inspect(&f.session, &f.candidate, &f.blobs)
        .unwrap()
        .candidate
        .unwrap();
    let LearningEvidence::ImportedHistorySection {
        blob,
        section_event_sequence,
        ..
    } = &candidate.evidence[0]
    else {
        panic!("real imported source expected")
    };
    (blob.clone(), *section_event_sequence)
}

#[test]
fn ordinary_empty_selection_is_bound_without_inference_or_restore_authority() {
    let f = fixture();
    let request = Uuid::new_v4();
    let original = binding(&f, request);
    let context = prepare(&f);
    assert!(context.text().is_empty());
    assert!(context.manifest().sources.is_empty());
    assert_eq!(context.manifest().selection_revision, Some(1));
    assert!(context.manifest().omissions.is_empty());
    assert!(!context.manifest().execution_available);
    bind(&f, &original, &context);
    let key = format!("provider-learning-context.v1.{request}");
    let proof = f
        .service
        .store
        .authenticated_latest_projection(&key)
        .unwrap()
        .unwrap();
    assert_eq!(proof.result.revision, 1);
    assert_eq!(
        proof.projection,
        serde_json::to_value(context.manifest()).unwrap()
    );
    let writes = Cell::new(0);
    f.service
        .with_provider_submission_learning(&f.session, &original, &context, &f.blobs, || {
            writes.set(writes.get() + 1);
            Ok(())
        })
        .unwrap();
    assert_eq!(writes.get(), 1);
    // Re-observing original provider provenance retains the existing manifest.
    let observed = binding(&f, request);
    bind(&f, &observed, &context);
    assert_eq!(
        f.service.store.latest_command_id(&key).unwrap().as_deref(),
        Some(proof.command_id.as_str())
    );
    assert!(f
        .service
        .with_provider_submission::<()>(&f.session, &observed, || panic!("context-free bypass"))
        .is_err());
    // A retained manifest supplies no new Core capability after restart.
    f.service.begin_execution_lifecycle().unwrap();
    refused(&f, &original, &context);
}

#[test]
fn missing_or_changed_supporting_blob_blocks_preparation_and_outbound_write() {
    for corrupt in [false, true] {
        let f = fixture();
        promote(&f);
        let (blob, _) = history_source(&f);
        let original = binding(&f, Uuid::new_v4());
        let context = prepare(&f);
        bind(&f, &original, &context);
        let path = f
            .dir
            .path()
            .join("blobs")
            .join(format!("{}.blob", blob.hash));
        if corrupt {
            std::fs::write(path, b"changed encrypted evidence").unwrap();
        } else {
            std::fs::remove_file(path).unwrap();
        }
        assert!(f
            .service
            .prepare_active_learning_context(&f.session, f.project, &f.blobs)
            .is_err());
        refused(&f, &original, &context);
    }
}

#[test]
fn missing_or_changed_original_evidence_cannot_be_replaced_by_candidate_copy() {
    for missing in [false, true] {
        let f = fixture();
        promote(&f);
        let (_, sequence) = history_source(&f);
        let original = binding(&f, Uuid::new_v4());
        let context = prepare(&f);
        bind(&f, &original, &context);
        let sql = if missing {
            "DELETE FROM events WHERE sequence=?1"
        } else {
            "UPDATE events SET payload_json='{}' WHERE sequence=?1"
        };
        assert_eq!(db(&f).execute(sql, [sequence]).unwrap(), 1);
        assert!(f
            .service
            .prepare_active_learning_context(&f.session, f.project, &f.blobs)
            .is_err());
        refused(&f, &original, &context);
    }
}

#[test]
fn superseded_prior_promotion_invalidates_complete_lineage_not_just_latest_item() {
    let mut f = fixture();
    let first = f.candidate.clone();
    promote(&f);
    f.candidate = f.stage(None);
    promote(&f);
    let context = prepare(&f);
    assert_eq!(context.manifest().sources.len(), 2);
    assert_eq!(context.manifest().sources[0].source.candidate, first);
    assert_eq!(context.manifest().sources[1].source.candidate, f.candidate);
    let original = binding(&f, Uuid::new_v4());
    bind(&f, &original, &context);
    f.stage(Some(first));
    assert!(f
        .service
        .prepare_active_learning_context(&f.session, f.project, &f.blobs)
        .is_err());
    refused(&f, &original, &context);
}

#[test]
fn selection_and_lifecycle_changes_invalidate_prepared_context_without_blocking_new_empty_turn() {
    let f = fixture();
    let view = promote(&f);
    let original = binding(&f, Uuid::new_v4());
    let context = prepare(&f);
    bind(&f, &original, &context);
    let selected = f.service.active_learning(&f.session, f.project).unwrap();
    f.service
        .rollback_learning_evaluation(&f.session, f.project, selected.revision)
        .unwrap();
    refused(&f, &original, &context);
    let empty = prepare(&f);
    assert!(empty.text().is_empty());
    // Even selection ABA invalidates an old preparation through its revision.
    f.service
        .promote_learning_evaluation(&f.session, f.project, view.id, &view.review_digest)
        .unwrap();
    refused(&f, &original, &context);
    for state in [
        ProjectLifecycleState::Deleting,
        ProjectLifecycleState::Deleted,
    ] {
        let key = project_lifecycle_key(f.project);
        let revision = f
            .service
            .store
            .load_projection(&key)
            .unwrap()
            .map_or(0, |p| p.revision);
        f.service
            .store
            .commit_with_inventory(
                &key,
                revision,
                &Uuid::new_v4().to_string(),
                &serde_json::to_value(ProjectLifecycle {
                    schema_version: 1,
                    project_id: f.project,
                    generation: revision + 1,
                    state,
                })
                .unwrap(),
                &[],
                &[],
                &[],
                &codeswitch_storage::CommitInventory::project(&f.project.to_string(), 0),
            )
            .unwrap();
        assert!(f
            .service
            .prepare_active_learning_context(&f.session, f.project, &f.blobs)
            .is_err());
        refused(&f, &original, &context);
    }
}

#[test]
fn missing_manifest_is_not_recreated_at_outbound_boundary() {
    let f = fixture();
    let request = Uuid::new_v4();
    let original = binding(&f, request);
    let context = prepare(&f);
    bind(&f, &original, &context);
    let key = format!("provider-learning-context.v1.{request}");
    assert_eq!(
        db(&f)
            .execute("DELETE FROM projections WHERE projection_key=?1", [&key])
            .unwrap(),
        1
    );
    refused(&f, &original, &context);
    assert!(f.service.store.load_projection(&key).unwrap().is_none());
}

#[test]
fn evaluation_arms_validate_exact_sources_and_ignore_unrelated_arm_receipt_changes() {
    let f = fixture();
    let view = f.prepare();
    let (grant, _) = f.complete_without_publication(&view, EvaluationArm::Baseline);
    let baseline = f
        .service
        .prepare_evaluation_run_context(&f.session, grant.run_id(), &f.blobs)
        .unwrap()
        .unwrap();
    assert!(!baseline
        .text()
        .contains("Explicit candidate instructions under evaluation"));
    assert!(!baseline.manifest().sources[0].included);
    f.complete_without_publication(&view, EvaluationArm::Candidate);
    let again = f
        .service
        .prepare_evaluation_run_context(&f.session, grant.run_id(), &f.blobs)
        .unwrap()
        .unwrap();
    assert_eq!(baseline.manifest(), again.manifest());
    let (blob, _) = history_source(&f);
    std::fs::remove_file(
        f.dir
            .path()
            .join("blobs")
            .join(format!("{}.blob", blob.hash)),
    )
    .unwrap();
    assert!(f
        .service
        .evaluation_run_context(&f.session, grant.run_id(), &f.blobs)
        .is_err());
    assert!(f
        .service
        .is_learning_evaluation_run(&f.session, grant.run_id())
        .unwrap());
}

#[test]
fn catalogue_revision_drift_requires_fresh_preparation_even_when_selected_text_is_unchanged() {
    let f = fixture();
    promote(&f);
    let original = binding(&f, Uuid::new_v4());
    let context = prepare(&f);
    bind(&f, &original, &context);
    f.stage(None); // A genuine source catalogue update; the active proposal remains unchanged.
    refused(&f, &original, &context);
    let fresh = prepare(&f);
    assert_eq!(fresh.text(), context.text());
    assert_ne!(fresh.manifest().sources, context.manifest().sources);
    assert!(f
        .service
        .bind_provider_learning_context(&f.session, &original, &fresh, &f.blobs)
        .is_err());
    let new_request = binding(&f, Uuid::new_v4());
    bind(&f, &new_request, &fresh);
}

#[test]
fn evaluation_context_cannot_bind_another_original_request() {
    let f = fixture();
    let view = f.prepare();
    let (grant, _) = f.complete_without_publication(&view, EvaluationArm::Candidate);
    let context = f
        .service
        .prepare_evaluation_run_context(&f.session, grant.run_id(), &f.blobs)
        .unwrap()
        .unwrap();
    assert_eq!(
        context.manifest().evaluation_request,
        Some(grant.command_id())
    );
    let wrong = binding(&f, Uuid::new_v4());
    assert!(f
        .service
        .bind_provider_learning_context(&f.session, &wrong, &context, &f.blobs)
        .is_err());
    let original = binding(&f, grant.command_id());
    bind(&f, &original, &context);
}

#[test]
fn missing_original_protected_receipt_or_private_footprint_refuses_rebind_and_outbound() {
    for removal in 0..3 {
        let f = fixture();
        let request = Uuid::new_v4();
        let original = binding(&f, request);
        let context = prepare(&f);
        bind(&f, &original, &context);
        let key = format!("provider-learning-context.v1.{request}");
        let command = format!("provider-learning-context:{request}");
        let before = f.service.store.load_projection(&key).unwrap().unwrap();
        let db = db(&f);
        let removed: String = match removal {
            0 => command.clone(),
            1 => db.query_row("SELECT command_id FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')=?1", [&command], |r| r.get(0)).unwrap(),
            _ => db.query_row("SELECT json_extract(projection_json,'$.footprint.command') FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')=?1", [&command], |r| r.get(0)).unwrap(),
        };
        assert_eq!(
            db.execute("DELETE FROM commands WHERE command_id=?1", [&removed])
                .unwrap(),
            1
        );
        drop(db);
        // Public manifest bytes remain equal; they cannot substitute for any
        // missing part of the original protected write.
        assert_eq!(
            f.service.store.load_projection(&key).unwrap().unwrap(),
            before
        );
        assert!(f
            .service
            .bind_provider_learning_context(&f.session, &original, &context, &f.blobs)
            .is_err());
        refused(&f, &original, &context);
        assert_eq!(
            f.service.store.load_projection(&key).unwrap().unwrap(),
            before
        );
    }
}

#[test]
fn missing_evaluation_heads_and_originals_never_erase_a_retained_selection() {
    for remove_originals in [false, true] {
        let f = fixture();
        promote(&f);
        let original = binding(&f, Uuid::new_v4());
        let context = prepare(&f);
        bind(&f, &original, &context);
        let name = key(f.project);
        let db = db(&f);
        assert_eq!(
            db.execute("DELETE FROM projections WHERE projection_key=?1", [&name])
                .unwrap(),
            1
        );
        if remove_originals {
            assert!(
                db.execute("DELETE FROM commands WHERE projection_key=?1", [&name])
                    .unwrap()
                    > 0
            );
        }
        let retained: u64 = db.query_row("SELECT COUNT(*) FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.primaryKey')=?1", [&name], |r| r.get(0)).unwrap();
        assert!(
            retained > 0,
            "protected original evidence survives the lost public head"
        );
        drop(db);
        let missing = f
            .service
            .prepare_active_learning_context(&f.session, f.project, &f.blobs);
        if remove_originals {
            let omitted = missing.unwrap();
            assert!(omitted.text().is_empty());
            assert!(omitted.manifest().sources.is_empty());
            assert_eq!(omitted.manifest().selection_revision, None);
            assert_eq!(omitted.manifest().omissions.len(), 1);
            assert_ne!(omitted.manifest(), context.manifest());
        } else {
            assert!(missing.is_err());
        }
        refused(&f, &original, &context);
    }
}

#[test]
fn equal_modified_public_learning_head_and_original_do_not_replace_protected_evidence() {
    let f = fixture();
    promote(&f);
    let original = binding(&f, Uuid::new_v4());
    let context = prepare(&f);
    bind(&f, &original, &context);
    let name = key(f.project);
    let command = f.service.store.latest_command_id(&name).unwrap().unwrap();
    let mut changed = f
        .service
        .store
        .load_projection(&name)
        .unwrap()
        .unwrap()
        .value;
    changed["records"][0]["view"]["message"] =
        serde_json::json!("Untrusted replacement of original evaluation metadata");
    let bytes = serde_json::to_string(&changed).unwrap();
    let db = db(&f);
    assert_eq!(
        db.execute(
            "UPDATE projections SET value_json=?1 WHERE projection_key=?2",
            rusqlite::params![bytes, name]
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.execute(
            "UPDATE commands SET projection_json=?1 WHERE command_id=?2",
            rusqlite::params![bytes, command]
        )
        .unwrap(),
        1
    );
    drop(db);
    assert_eq!(
        f.service
            .store
            .load_projection(&name)
            .unwrap()
            .unwrap()
            .value,
        f.service
            .store
            .load_command_evidence(&name, &command)
            .unwrap()
            .unwrap()
            .projection
    );
    assert!(f
        .service
        .prepare_active_learning_context(&f.session, f.project, &f.blobs)
        .is_err());
    refused(&f, &original, &context);
}

#[test]
fn unavailable_legacy_selection_is_an_explicit_rechecked_omission_not_empty_authority() {
    let f = fixture();
    let positive = prepare(&f);
    let request = binding(&f, Uuid::new_v4());
    // Remove only the current initialization companion. Its original protected
    // registration remains. No empty-selection/absence proof is manufactured.
    assert_eq!(
        db(&f)
            .execute(
                "DELETE FROM projections WHERE projection_key=?1",
                [key(f.project)]
            )
            .unwrap(),
        1
    );
    let omitted = prepare(&f);
    assert!(omitted.text().is_empty() && omitted.manifest().sources.is_empty());
    assert_eq!(omitted.manifest().selection_revision, None);
    assert_eq!(omitted.manifest().omissions.len(), 1);
    assert_ne!(
        omitted.manifest().selection_digest,
        positive.manifest().selection_digest
    );
    {
        let gate = f.service.store.dispatch_guard().unwrap();
        context::recheck(&f.service, &f.session, f.project, &omitted, &f.blobs, &gate).unwrap();
    }
    // The learning omission is valid read evidence, but external database
    // corruption also invalidates the independently required provider-current
    // proof. It cannot authorize any new provider input or repair that proof.
    assert!(f
        .service
        .bind_provider_learning_context(&f.session, &request, &omitted, &f.blobs)
        .is_err());
    refused(&f, &request, &omitted);
    assert!(f
        .service
        .prepare_learning_evaluation(
            &f.session,
            &f.blobs,
            &PrepareLearningEvaluation {
                id: Uuid::new_v4(),
                candidate: f.candidate.clone(),
                objective: "Compare fixture".into(),
                provider: Provider::Codex,
            },
            &f.dir.path().join("unavailable-evaluation")
        )
        .is_err());
    // Restoring the authentic exact companion changes availability; the old
    // omission cannot authorize newly available selected context.
    db(&f)
        .execute(
            "INSERT INTO projections(projection_key,revision,value_json) VALUES(?1,1,?2)",
            rusqlite::params![
                key(f.project),
                serde_json::to_string(&fresh_project_selection(f.project).value).unwrap()
            ],
        )
        .unwrap();
    refused(&f, &request, &omitted);
    {
        let gate = f.service.store.dispatch_guard().unwrap();
        assert!(
            context::recheck(&f.service, &f.session, f.project, &omitted, &f.blobs, &gate).is_err()
        );
    }
    assert_eq!(prepare(&f).manifest().selection_revision, Some(1));
}

#[test]
fn fresh_project_registration_companion_is_atomic_owned_and_never_resets_existing_learning() {
    use crate::service::projects::{OpenProjectRequest, ProjectOpenOperation};
    let f = fixture();
    let name = key(f.project);
    let gate = f.service.store.dispatch_guard().unwrap();
    assert_eq!(
        f.service
            .store
            .read_learning_evaluation_projection_with_dispatch(&gate, f.project)
            .unwrap()
            .unwrap()
            .value,
        fresh_project_selection(f.project).value
    );
    assert_eq!(
        f.service
            .store
            .projection_revision_with_ownership(&name)
            .unwrap(),
        Some((
            1,
            codeswitch_storage::InventoryOwnership::project(f.project.to_string())
        ))
    );
    drop(gate);
    promote(&f);
    let before = f.service.store.load_projection(&name).unwrap();
    let catalog = f.service.project_catalog(&f.session).unwrap();
    let request = OpenProjectRequest {
        command_id: Uuid::new_v4().to_string(),
        expected_project_id: Some(f.project),
        expected_project_revision: catalog.project_revision,
        expected_catalog_revision: catalog.revision,
        operation: ProjectOpenOperation::Register {
            name: "Existing directory".into(),
            root_path: f.root.to_string_lossy().into(),
        },
    };
    f.service
        .open_project_fixture(&f.session, &request)
        .unwrap();
    assert_eq!(f.service.store.load_projection(&name).unwrap(), before);
    assert!(
        f.service
            .open_project_fixture(&f.session, &request)
            .unwrap()
            .duplicate
    );
    assert_eq!(f.service.store.load_projection(&name).unwrap(), before);
    let other = f.dir.path().join("new-project");
    std::fs::create_dir(&other).unwrap();
    let catalog = f.service.project_catalog(&f.session).unwrap();
    let receipt = f
        .service
        .open_project_fixture(
            &f.session,
            &OpenProjectRequest {
                command_id: Uuid::new_v4().to_string(),
                expected_project_id: Some(f.project),
                expected_project_revision: catalog.project_revision,
                expected_catalog_revision: catalog.revision,
                operation: ProjectOpenOperation::Register {
                    name: "New directory".into(),
                    root_path: other.to_string_lossy().into(),
                },
            },
        )
        .unwrap();
    let gate = f.service.store.dispatch_guard().unwrap();
    let initialized = f
        .service
        .store
        .read_learning_evaluation_projection_with_dispatch(&gate, receipt.project_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        initialized.value,
        fresh_project_selection(receipt.project_id).value
    );
    assert_eq!(f.service.store.load_projection(&name).unwrap(), before);
}

#[test]
fn missing_protected_learning_receipt_or_private_source_blocks_existing_selection() {
    for private in [false, true] {
        let f = fixture();
        promote(&f);
        let original = binding(&f, Uuid::new_v4());
        let context = prepare(&f);
        bind(&f, &original, &context);
        let name = key(f.project);
        let command = f.service.store.latest_command_id(&name).unwrap().unwrap();
        let db = db(&f);
        let sql = if private {
            "SELECT json_extract(projection_json,'$.footprint.command') FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')=?1"
        } else {
            "SELECT command_id FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')=?1"
        };
        let removed: String = db.query_row(sql, [&command], |row| row.get(0)).unwrap();
        assert_eq!(
            db.execute("DELETE FROM commands WHERE command_id=?1", [&removed])
                .unwrap(),
            1
        );
        drop(db);
        assert!(f
            .service
            .prepare_active_learning_context(&f.session, f.project, &f.blobs)
            .is_err());
        refused(&f, &original, &context);
    }
}

#[test]
fn missing_all_public_learning_manifest_keeps_protected_omission_fence() {
    let f = fixture();
    let request = Uuid::new_v4();
    let original = binding(&f, request);
    // An independent live binding has no in-memory learning-presence flag.
    // It is prepared before corruption while provider currentness is genuine.
    let reconstructed = binding(&f, request);
    let context = prepare(&f);
    bind(&f, &original, &context);
    let name = format!("provider-learning-context.v1.{request}");
    let command = format!("provider-learning-context:{request}");
    let db = db(&f);
    db.execute(
        "DELETE FROM data_inventory_references WHERE record_id IN (?1,?2)",
        rusqlite::params![name, command],
    )
    .unwrap();
    db.execute(
        "DELETE FROM data_inventory_records WHERE record_id IN (?1,?2)",
        rusqlite::params![name, command],
    )
    .unwrap();
    db.execute(
        "DELETE FROM data_inventory_commits WHERE command_id=?1",
        [&command],
    )
    .unwrap();
    db.execute("DELETE FROM projections WHERE projection_key=?1", [&name])
        .unwrap();
    db.execute("DELETE FROM commands WHERE command_id=?1", [&command])
        .unwrap();
    drop(db);
    let writes = Cell::new(0);
    assert!(f
        .service
        .with_provider_submission(&f.session, &original.clone(), || {
            writes.set(writes.get() + 1);
            Ok(())
        })
        .is_err());
    {
        let gate = f.service.store.dispatch_guard().unwrap();
        assert!(context::verify_retained(&f.service, request, None, &gate).is_err());
    }
    assert!(f
        .service
        .with_provider_submission(&f.session, &reconstructed, || {
            writes.set(writes.get() + 1);
            Ok(())
        })
        .is_err());
    assert_eq!(
        writes.get(),
        0,
        "neither live clones nor public absence permit context downgrade"
    );
}

#[test]
fn versioned_memory_restrictions_change_actual_context_and_stop_prepared_outbound() {
    use crate::learning::memory::LearningMemoryOperation;
    let f = fixture();
    promote(&f);
    let before = prepare(&f);
    assert!(!before.text().is_empty());
    let original = binding(&f, Uuid::new_v4());
    bind(&f, &original, &before);
    super::memory_controls::apply(&f, LearningMemoryOperation::Disable);
    // The first compatibility transaction invalidates prior current caches;
    // the same real inspection used by the desktop warms each selected source.
    super::memory_controls::inspect(&f);
    let disabled = prepare(&f);
    assert!(disabled.text().is_empty());
    assert!(!disabled.manifest().sources[0].included);
    assert!(!disabled.manifest().omissions.is_empty());
    refused(&f, &original, &before);
    super::memory_controls::apply(&f, LearningMemoryOperation::Enable);
    let enabled = prepare(&f);
    assert_eq!(enabled.text(), before.text());
    assert!(enabled.manifest().sources[0].included);
    let selected = binding(&f, Uuid::new_v4());
    bind(&f, &selected, &enabled);
    super::memory_controls::apply(&f, LearningMemoryOperation::Delete);
    assert!(prepare(&f).text().is_empty());
    refused(&f, &selected, &enabled);
    // Delete is a restriction tombstone, not fabricated physical erasure.
    assert!(f
        .service
        .learning()
        .inspect(&f.session, &f.candidate, &f.blobs)
        .unwrap()
        .candidate
        .is_some());
}
#[test]
fn memory_control_drift_invalidates_an_already_frozen_evaluation_baseline() {
    use crate::learning::memory::LearningMemoryOperation;
    let f = fixture();
    promote(&f);
    super::memory_controls::apply(&f, LearningMemoryOperation::Enable);
    let compared = f.prepare();
    let (grant, _) = f.complete_without_publication(&compared, EvaluationArm::Baseline);
    let frozen = f
        .service
        .prepare_evaluation_run_context(&f.session, grant.run_id(), &f.blobs)
        .unwrap()
        .unwrap();
    assert_eq!(frozen.manifest().memory_controls_format, Some(2));
    super::memory_controls::apply(&f, LearningMemoryOperation::Expire);
    assert!(f
        .service
        .prepare_evaluation_run_context(&f.session, grant.run_id(), &f.blobs)
        .is_err());
}

#[test]
fn cold_memory_context_is_warmed_by_a_bounded_original_read_without_dispatch() {
    use crate::learning::memory::LearningMemoryOperation;
    let f = fixture();
    promote(&f);
    super::memory_controls::apply(&f, LearningMemoryOperation::Enable);
    let reopened = CoordinatorService::new(Store::open(&f.database_path, &[81; 32]).unwrap());
    let session = reopened.begin_execution_lifecycle().unwrap();
    assert!(reopened
        .prepare_active_learning_context(&session, f.project, &f.blobs)
        .is_err());
    let before = reopened.store.load_projection(&key(f.project)).unwrap();
    let mut owner = reopened
        .prepare_learning_context_inspection(&session, f.project)
        .unwrap();
    for _ in 0..10_000 {
        if owner.complete() {
            break;
        }
        reopened
            .advance_learning_context_inspection(&session, &mut owner)
            .unwrap();
    }
    assert!(owner.complete());
    let prepared = reopened
        .prepare_active_learning_context(&session, f.project, &f.blobs)
        .unwrap();
    assert!(!prepared.text().is_empty());
    assert_eq!(prepared.manifest().memory_controls_format, Some(2));
    assert!(!prepared.manifest().execution_available);
    assert_eq!(
        reopened.store.load_projection(&key(f.project)).unwrap(),
        before
    );
    assert!(reopened
        .advance_learning_context_inspection(&session, &mut owner)
        .is_err());
}
#[test]
fn cold_learning_inspection_keeps_a_changed_core_original_interrupted() {
    use crate::learning::memory::LearningMemoryOperation;
    let f = fixture();
    promote(&f);
    super::memory_controls::apply(&f, LearningMemoryOperation::Disable);
    let reopened = CoordinatorService::new(Store::open(&f.database_path, &[81; 32]).unwrap());
    let original_session = reopened.begin_execution_lifecycle().unwrap();
    let mut owner = reopened
        .prepare_learning_context_inspection(&original_session, f.project)
        .unwrap();
    let replacement = reopened.begin_execution_lifecycle().unwrap();
    assert!(reopened
        .advance_learning_context_inspection(&replacement, &mut owner)
        .is_err());
    assert!(!owner.complete());
    assert!(reopened
        .advance_learning_context_inspection(&original_session, &mut owner)
        .is_err());
}
