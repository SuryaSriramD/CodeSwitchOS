use super::*;
use std::cell::Cell;

#[derive(Clone, Copy)]
enum Change {
    Delete,
    ActiveGeneration,
    Core,
}
thread_local! { static CHANGE: Cell<Option<Change>> = const { Cell::new(None) }; }
pub(in crate::learning_evaluation) fn before_materialization(
    service: &CoordinatorService,
    project: Uuid,
) -> Result<()> {
    match CHANGE.take() {
        None => (),
        Some(Change::Core) => {
            service.begin_execution_lifecycle()?;
        }
        Some(change) => {
            service
                .store
                .commit_with_inventory(
                    &crate::project_lifecycle::project_lifecycle_key(project),
                    0,
                    &Uuid::new_v4().to_string(),
                    &serde_json::json!({"schema_version":1,"project_id":project,"generation":1,
                    "state":if matches!(change, Change::Delete) {"deleting"} else {"active"}}),
                    &[],
                    &[],
                    &[],
                    &codeswitch_storage::CommitInventory::project(&project.to_string(), 0),
                )
                .map_err(fail)?;
        }
    }
    Ok(())
}
fn completed() -> (Fixture, LearningEvaluationView) {
    let f = Fixture::new();
    let view = f.prepare();
    f.complete(&view, EvaluationArm::Baseline, Some("fixture-model"));
    f.complete(&view, EvaluationArm::Candidate, Some("fixture-model"));
    (f, view)
}
fn begin(f: &Fixture, view: &LearningEvaluationView) -> Result<PreparedLearningChecks> {
    f.service.begin_learning_evaluation_checks(
        &f.session,
        &f.blobs,
        f.project,
        view.id,
        EvaluationArm::Baseline,
        &f.dir.path().join("checks"),
    )
}

#[test]
fn actual_learning_checks_use_original_retained_copy_and_cannot_begin_twice() {
    let (f, view) = completed();
    let owner = begin(&f, &view).unwrap();
    assert!(owner
        .root
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with("worker-input-"));
    assert_eq!(
        std::fs::read(owner.root.join("task.txt")).unwrap(),
        b"Baseline output\n"
    );
    assert_ne!(
        owner.root,
        f.service
            .resolve_working_copy(&f.session, f.project, "original")
            .unwrap()
            .root
    );
    let repo = git2::Repository::open(&owner.root).unwrap();
    assert_eq!(
        repo.head().unwrap().target().unwrap().to_string(),
        owner.baseline_commit
    );
    assert!(repo.statuses(None).unwrap().is_empty());
    let before = f
        .service
        .managed_agent_copies(&f.session, f.project)
        .unwrap();
    assert!(before
        .iter()
        .any(|copy| copy.root == owner.root && copy.state == "ready"));
    assert!(begin(&f, &view).is_err());
    assert_eq!(
        f.service
            .managed_agent_copies(&f.session, f.project)
            .unwrap()
            .len(),
        before.len()
    );
    for check in &owner.checks {
        f.service
            .learning_evaluation_check_preflight(&f.session, &owner, check)
            .unwrap();
    }
}

#[test]
fn deletion_after_check_intent_prevents_parent_and_copy_effects() {
    let (f, view) = completed();
    let before = f
        .service
        .managed_agent_copies(&f.session, f.project)
        .unwrap()
        .len();
    CHANGE.set(Some(Change::Delete));
    assert!(begin(&f, &view).is_err());
    assert!(!f.dir.path().join("checks").exists());
    assert_eq!(
        f.service
            .managed_agent_copies(&f.session, f.project)
            .unwrap()
            .len(),
        before
    );
    let saved = load(&f.service, &f.session, f.project).unwrap();
    assert_eq!(
        record(&saved, view.id).unwrap().view.arms[0].phase,
        "checking"
    );
    assert!(begin(&f, &view).is_err());
}

#[test]
fn active_generation_change_cannot_rebind_original_check_materialization() {
    let (f, view) = completed();
    let before = f
        .service
        .managed_agent_copies(&f.session, f.project)
        .unwrap()
        .len();
    CHANGE.set(Some(Change::ActiveGeneration));
    assert!(begin(&f, &view).is_err());
    assert!(!f.dir.path().join("checks").exists());
    assert_eq!(
        f.service
            .managed_agent_copies(&f.session, f.project)
            .unwrap()
            .len(),
        before
    );
    // Even a diagnostic replacement write cannot adopt the new lifecycle.
    let saved = load(&f.service, &f.session, f.project).unwrap();
    assert_eq!(
        record(&saved, view.id).unwrap().view.arms[0].phase,
        "checking"
    );
}

#[test]
fn replacement_core_cannot_materialize_the_previous_check_owner() {
    let (f, view) = completed();
    CHANGE.set(Some(Change::Core));
    assert!(begin(&f, &view).is_err());
    assert!(!f.dir.path().join("checks").exists());
}
