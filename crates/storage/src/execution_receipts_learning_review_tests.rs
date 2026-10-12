//! Exact original metadata tests, not reviewer activation or permission fixtures.
use super::*;
use serde_json::json;
#[test]
fn submission_original_survives_later_head_and_missing_public_original_refuses() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("state.db"), &[91; 32]).unwrap();
    let project = Uuid::new_v4();
    let attempt = Uuid::new_v4();
    let name = format!("learning.review.submission.v1.{attempt}");
    let gate = store.dispatch_guard().unwrap();
    assert!(store
        .read_learning_review_submission_original_with_dispatch(&gate, project, attempt, 1)
        .unwrap()
        .is_none());
    let first = json!({"project":project,"attempt":attempt,"revision":1,"phase":"claimed","fixture":"metadata only"});
    for (revision, value) in [
        (1, first.clone()),
        (
            2,
            json!({"project":project,"attempt":attempt,"revision":2,"phase":"unknown","fixture":"metadata only"}),
        ),
    ] {
        store
            .commit_with_inventory_with_dispatch(
                &gate,
                &name,
                revision - 1,
                &format!("learning-review-submission:{attempt}:{revision}"),
                &value,
                &[],
                &[],
                &[],
                &CommitInventory::project(&project.to_string(), 0),
            )
            .unwrap();
    }
    let original = store
        .read_learning_review_submission_original_with_dispatch(&gate, project, attempt, 1)
        .unwrap()
        .unwrap();
    assert_eq!(original.value, first);
    assert!(store
        .read_learning_review_submission_original_with_dispatch(&gate, Uuid::new_v4(), attempt, 1)
        .is_err());
    assert!(store
        .read_learning_review_submission_original_with_dispatch(&gate, project, attempt, 3)
        .unwrap()
        .is_none());
    let command = format!("learning-review-submission:{attempt}:1");
    let c = store.lock().unwrap();
    c.pragma_update(None, "foreign_keys", false).unwrap();
    assert_eq!(
        c.execute("DELETE FROM commands WHERE command_id=?1", [&command])
            .unwrap(),
        1
    );
    drop(c);
    assert!(store
        .read_learning_review_submission_original_with_dispatch(&gate, project, attempt, 1)
        .is_err());
}
#[test]
fn submission_original_private_receipt_damage_is_not_valid_history_or_unused() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("state.db"), &[92; 32]).unwrap();
    let project = Uuid::new_v4();
    let attempt = Uuid::new_v4();
    let name = format!("learning.review.submission.v1.{attempt}");
    let command = format!("learning-review-submission:{attempt}:1");
    let gate = store.dispatch_guard().unwrap();
    store
        .commit_with_inventory_with_dispatch(
            &gate,
            &name,
            0,
            &command,
            &json!({"project":project,"attempt":attempt,"revision":1}),
            &[],
            &[],
            &[],
            &CommitInventory::project(&project.to_string(), 0),
        )
        .unwrap();
    let c = store.lock().unwrap();
    c.pragma_update(None, "foreign_keys", false).unwrap();
    assert_eq!(
        c.execute(
            "DELETE FROM projections WHERE projection_key=?1",
            [footprint::key(&command)]
        )
        .unwrap(),
        1
    );
    drop(c);
    assert!(store
        .read_learning_review_submission_original_with_dispatch(&gate, project, attempt, 1)
        .is_err());
}

#[test]
fn submission_payload_revision_mismatch_refuses_without_publishing_a_repair() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("state.db"), &[93; 32]).unwrap();
    let project = Uuid::new_v4();
    let attempt = Uuid::new_v4();
    let name = format!("learning.review.submission.v1.{attempt}");
    let command = format!("learning-review-submission:{attempt}:1");
    let gate = store.dispatch_guard().unwrap();
    store
        .commit_with_inventory_with_dispatch(
            &gate,
            &name,
            0,
            &command,
            &json!({"project":project,"attempt":attempt,"revision":2}),
            &[],
            &[],
            &[],
            &CommitInventory::project(&project.to_string(), 0),
        )
        .unwrap();
    let count = || {
        store
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM commands", [], |r| r.get::<_, u64>(0))
            .unwrap()
    };
    let before = count();
    assert!(store
        .read_learning_review_submission_original_with_dispatch(&gate, project, attempt, 1)
        .is_err());
    assert_eq!(count(), before);
}
