use super::*;
use crate::project_lifecycle::{active_project_fence, project_lifecycle_key};

fn fence_project(f: &Fixture, project: Uuid, state: &str) {
    f.service.store.commit_with_inventory(
        &project_lifecycle_key(project), 0, &Uuid::new_v4().to_string(),
        &serde_json::json!({"schema_version":1,"project_id":project,"generation":1,"state":state}),
        &[], &[], &[], &codeswitch_storage::CommitInventory::project(&project.to_string(), 0),
    ).unwrap();
}

#[test]
fn deleting_and_deleted_projects_refuse_every_retained_activity_write() {
    for phase in ["deleting", "deleted"] {
        let f = Fixture::new();
        let (_, run) = f.run("original");
        assert!(f.service.try_start_project_run(&f.session, &run).unwrap());
        let brief = f
            .service
            .prepare_project_brief(&f.session, &run, "original-turn")
            .unwrap();
        f.service
            .publish_project_decision_once(&f.session, f.project, "original-decision", "kept")
            .unwrap();
        fence_project(&f, f.project, phase);
        let before = activity_persistence_snapshot(&f);
        assert!(f.service.try_start_project_run(&f.session, &run).is_err());
        assert!(f
            .service
            .publish_project_activity(
                &f.session,
                &run,
                progress(ActivityKind::Progress, "late observation")
            )
            .is_err());
        assert!(f
            .service
            .finish_project_run(&f.session, &run, RunOutcome::Completed, "late completion")
            .is_err());
        assert!(f
            .service
            .confirm_project_delivery(&f.session, &run, brief.manifest_id, true)
            .is_err());
        assert!(f
            .service
            .prepare_project_brief(&f.session, &run, "new-turn")
            .is_err());
        assert!(f
            .service
            .publish_project_decision(&f.session, f.project, "late decision")
            .is_err());
        assert!(f
            .service
            .publish_project_decision_once(&f.session, f.project, "original-decision", "kept")
            .is_err());
        assert_eq!(activity_persistence_snapshot(&f), before);
        assert_eq!(
            f.service
                .inspect_project_run(&f.session, &run)
                .unwrap()
                .phase,
            RunPhase::Running
        );
    }
}

#[test]
fn queued_run_cannot_be_started_after_its_project_fence() {
    let f = Fixture::new();
    let (_, run) = f.run("queued");
    fence_project(&f, f.project, "deleting");
    let before = activity_persistence_snapshot(&f);
    assert!(f.service.try_start_project_run(&f.session, &run).is_err());
    assert_eq!(activity_persistence_snapshot(&f), before);
    assert_eq!(
        f.service
            .inspect_project_run(&f.session, &run)
            .unwrap()
            .phase,
        RunPhase::Queued
    );
}

#[test]
fn shared_registry_preserves_unchanged_fenced_project_and_blocks_cross_project_writes() {
    let f = Fixture::new();
    let other = Uuid::new_v4();
    mutate(&f.service, &f.session, |state| {
        append(
            state,
            other,
            None,
            progress(ActivityKind::Decision, "other private history"),
        )
    })
    .unwrap();
    fence_project(&f, other, "deleting");
    let original_other = load(&f.service).unwrap().projects[&other].clone();
    f.service
        .publish_project_decision(&f.session, f.project, "permitted project decision")
        .unwrap();
    assert_eq!(load(&f.service).unwrap().projects[&other], original_other);
    let before = activity_persistence_snapshot(&f);
    assert!(mutate_project(&f.service, &f.session, f.project, |state| {
        append(
            state,
            other,
            None,
            progress(ActivityKind::Progress, "must not cross scope"),
        )
    })
    .is_err());
    assert!(mutate(&f.service, &f.session, |state| {
        state.projects.remove(&other);
        Ok(())
    })
    .is_err());
    assert_eq!(activity_persistence_snapshot(&f), before);
    assert_eq!(load(&f.service).unwrap().projects[&other], original_other);
}

#[test]
fn moved_run_requires_both_original_and_destination_project_fences() {
    for delete_original in [true, false] {
        let f = Fixture::new();
        let (_, run) = f.run("original");
        let other = Uuid::new_v4();
        fence_project(
            &f,
            if delete_original { f.project } else { other },
            "deleting",
        );
        let before = activity_persistence_snapshot(&f);
        assert!(mutate(&f.service, &f.session, |state| {
            state.runs.get_mut(&run.run_id).unwrap().project_id = other;
            Ok(())
        })
        .is_err());
        assert_eq!(activity_persistence_snapshot(&f), before);
    }
}

#[test]
fn original_lifecycle_revision_is_checked_in_actual_activity_commit() {
    let f = Fixture::new();
    let mut prepared = load(&f.service).unwrap();
    let previous = prepared.revision;
    let core_revision = working_copy::check_session(&f.service, &f.session).unwrap();
    let original = active_project_fence(&f.service.store, f.project).unwrap();
    prepared.revision += 1;
    append(
        &mut prepared,
        f.project,
        None,
        progress(ActivityKind::Decision, "stale request"),
    )
    .unwrap();
    let events = activity_events(&prepared);
    fence_project(&f, f.project, "deleting");
    let before = activity_persistence_snapshot(&f);
    let gate = f.service.store.dispatch_guard().unwrap();
    assert!(persist_activity(
        &f.service.store,
        &gate,
        previous,
        core_revision,
        &prepared,
        &events,
        &[original.projection_guard]
    )
    .is_err());
    drop(gate);
    assert_eq!(activity_persistence_snapshot(&f), before);
}

#[test]
fn restart_bookkeeping_cannot_rewrite_fenced_original_owners() {
    let f = Fixture::new();
    let (_, run) = f.run("original");
    assert!(f.service.try_start_project_run(&f.session, &run).unwrap());
    fence_project(&f, f.project, "deleting");
    let restarted = f.service.begin_execution_lifecycle().unwrap();
    let before = activity_persistence_snapshot(&f);
    assert!(f
        .service
        .set_project_concurrency_limit(&restarted, 2)
        .is_err());
    assert_eq!(activity_persistence_snapshot(&f), before);
    assert_eq!(
        load(&f.service).unwrap().runs[&run.run_id].phase,
        RunPhase::Running
    );
}
