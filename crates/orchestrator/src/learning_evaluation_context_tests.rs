use super::*;
use crate::connections::ProviderSubmissionBinding;
use crate::project_lifecycle::{project_lifecycle_key, ProjectLifecycle, ProjectLifecycleState};
use std::cell::Cell;

fn fixture() -> Fixture {
    let mut f = Fixture::new();
    f.service = crate::runtime_policy::tests::fixture_service(
        Store::open(f.dir.path().join("state.db"), &[81; 32]).unwrap(),
    );
    f
}
fn promote(f: &Fixture) -> LearningEvaluationView {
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
fn db(f: &Fixture) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(f.dir.path().join("state.db")).unwrap();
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
