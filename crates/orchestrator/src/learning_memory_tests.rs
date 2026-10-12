use super::*;
use crate::learning::memory::*;
use codeswitch_storage::{NativeMemoryStatus, NativeNamespaceSelection};
fn scope(f: &Fixture) -> LearningScope {
    LearningScope {
        expected_project_id: f.project,
        expected_project_revision: f.service.snapshot().unwrap().revision,
    }
}
pub(super) fn inspect(f: &Fixture) -> LearningMemoryInspection {
    let mut owner = f
        .service
        .prepare_learning_memory_inspection(&f.session, &scope(f), &f.candidate)
        .unwrap();
    for _ in 0..5000 {
        if owner.progress().complete {
            return owner;
        }
        f.service
            .advance_learning_memory_inspection(&f.session, &mut owner)
            .unwrap();
    }
    panic!("bounded fixture inspection did not finish");
}
fn prepare(f: &Fixture, operation: LearningMemoryOperation) -> PreparedLearningMemoryControl {
    let inspection = inspect(f);
    let observed = f
        .service
        .inspect_learning_memory_control(&f.session, &inspection)
        .unwrap();
    let revision = f
        .service
        .active_learning(&f.session, f.project)
        .unwrap()
        .revision;
    let request = LearningMemoryRequest {
        original: Uuid::new_v4(),
        scope: scope(f),
        candidate: f.candidate.clone(),
        expected_revision: observed.record.map_or(0, |r| r.revision),
        expected_selection_revision: revision,
        operation,
    };
    let mut prepared = f
        .service
        .prepare_learning_memory_control(&f.session, &f.blobs, &request, inspection)
        .unwrap();
    for _ in 0..5000 {
        if prepared.ready().unwrap() {
            return prepared;
        }
        f.service
            .advance_learning_memory_control(&f.session, &mut prepared)
            .unwrap();
    }
    panic!("bounded fixture first-control census did not finish");
}
pub(super) fn apply(f: &Fixture, operation: LearningMemoryOperation) -> LearningMemoryView {
    let mut prepared = prepare(f, operation);
    let mut submission = f
        .service
        .prepare_learning_memory_submission(&f.session, &f.blobs, &mut prepared)
        .unwrap();
    let view = submission.execute().unwrap();
    assert!(submission.execute().is_err());
    view
}
#[test]
fn restrictive_control_has_original_recovery_and_does_not_enable_unevaluated_memory() {
    let f = Fixture::new();
    let disabled = apply(&f, LearningMemoryOperation::Disable);
    let record = disabled.record.unwrap();
    assert_eq!(record.state.status, NativeMemoryStatus::Disabled);
    assert!(!disabled.inference_available);
    assert_eq!(
        f.service
            .read_original_learning_memory_control(
                &f.session,
                &scope(&f),
                f.candidate.proposal_id,
                record.original
            )
            .unwrap()
            .record,
        Some(record.clone())
    );
    let inspection = inspect(&f);
    let request = LearningMemoryRequest {
        original: Uuid::new_v4(),
        scope: scope(&f),
        candidate: f.candidate.clone(),
        expected_revision: 1,
        expected_selection_revision: f
            .service
            .active_learning(&f.session, f.project)
            .unwrap()
            .revision,
        operation: LearningMemoryOperation::Enable,
    };
    assert!(f
        .service
        .prepare_learning_memory_control(&f.session, &f.blobs, &request, inspection)
        .is_err());
    assert_eq!(
        f.service
            .inspect_learning_memory_control(&f.session, &inspect(&f))
            .unwrap()
            .record,
        Some(record)
    );
}
#[test]
fn exact_promoted_memory_controls_keep_evaluation_lineage_and_support_versioned_rollback() {
    let f = Fixture::new();
    let evaluation = context_delivery::promote(&f);
    let before = f.service.active_learning(&f.session, f.project).unwrap();
    let enabled = apply(&f, LearningMemoryOperation::Enable).record.unwrap();
    let pinned = apply(&f, LearningMemoryOperation::Pin).record.unwrap();
    assert!(pinned.state.pinned);
    let disabled = apply(&f, LearningMemoryOperation::Disable).record.unwrap();
    let restored = apply(
        &f,
        LearningMemoryOperation::Rollback {
            revision: enabled.revision,
        },
    )
    .record
    .unwrap();
    assert_eq!(restored.state.status, NativeMemoryStatus::Enabled);
    assert_eq!(restored.revision, disabled.revision + 1);
    let inspection = inspect(&f);
    let page = f
        .service
        .learning_memory_control_history(&f.session, &inspection, None, 2)
        .unwrap();
    assert_eq!(page.records.len(), 2);
    assert_eq!(page.next_before, Some(3));
    let next = f
        .service
        .learning_memory_control_history(&f.session, &inspection, page.next_before, 2)
        .unwrap();
    assert_eq!(next.records.len(), 2);
    assert!(next.next_before.is_none());
    let after = f.service.active_learning(&f.session, f.project).unwrap();
    assert_eq!(before.revision, after.revision);
    assert!(before.selected == after.selected);
    assert_eq!(after.selected.unwrap().evaluation_id, evaluation.id);
}
#[test]
fn changed_selection_after_preparation_refuses_memory_write() {
    let f = Fixture::new();
    context_delivery::promote(&f);
    let mut prepared = prepare(&f, LearningMemoryOperation::Enable);
    let before = f.service.active_learning(&f.session, f.project).unwrap();
    f.service
        .rollback_learning_evaluation(&f.session, f.project, before.revision)
        .unwrap();
    assert!(f
        .service
        .prepare_learning_memory_submission(&f.session, &f.blobs, &mut prepared)
        .is_err());
    assert!(f
        .service
        .read_original_learning_memory_control(
            &f.session,
            &scope(&f),
            f.candidate.proposal_id,
            prepared.original()
        )
        .unwrap()
        .record
        .is_none());
}
#[test]
fn new_evaluation_saves_keep_current_owned_resource_evidence_and_refuse_raw_base_repair() {
    let f = Fixture::new();
    let view = f.prepare();
    let selected = NativeNamespaceSelection::LearningEvaluation { project: f.project };
    let projection = f
        .service
        .store
        .read_native_namespace_current(selected.clone())
        .unwrap()
        .unwrap();
    assert_eq!(
        projection.value["records"][0]["view"]["id"],
        view.id.to_string()
    );
    assert_eq!(
        f.service
            .store
            .projection_revision_with_ownership(&key(f.project))
            .unwrap()
            .unwrap()
            .1,
        codeswitch_storage::InventoryOwnership::project(f.project.to_string())
    );
    let db = context_delivery::db(&f);
    let before: String = db
        .query_row(
            "SELECT value_json FROM projections WHERE projection_key=?1",
            [key(f.project)],
            |row| row.get(0),
        )
        .unwrap();
    // SQLite may optimize UPDATE value_json=value_json without writing a page
    // or advancing data_version. Change actual bytes while preserving the JSON
    // value so this tests raw-source drift independently of semantic mismatch.
    assert_eq!(
        db.execute(
            "UPDATE projections SET value_json=value_json || ' ' WHERE projection_key=?1",
            [key(f.project)],
        )
        .unwrap(),
        1
    );
    let after: String = db
        .query_row(
            "SELECT value_json FROM projections WHERE projection_key=?1",
            [key(f.project)],
            |row| row.get(0),
        )
        .unwrap();
    assert_ne!(before, after);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&before).unwrap(),
        serde_json::from_str::<serde_json::Value>(&after).unwrap()
    );
    assert!(f
        .service
        .store
        .read_native_namespace_current(selected)
        .is_err());
    assert!(f
        .service
        .rollback_learning_evaluation(&f.session, f.project, projection.revision)
        .is_err());
}
