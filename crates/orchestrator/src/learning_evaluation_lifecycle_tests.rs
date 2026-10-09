use super::*;
use crate::project_lifecycle::{project_lifecycle_key, ProjectLifecycle, ProjectLifecycleState};
fn fence(f: &Fixture, state: ProjectLifecycleState) {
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
}
#[test]
fn every_evaluation_ledger_write_obeys_deleting_and_deleted_fences() {
    let f = Fixture::new();
    let mut ledger = Ledger::default();
    save(&f.service, &f.session, f.project, &mut ledger).unwrap();
    let prior = f
        .service
        .store
        .authenticated_latest_projection(&key(f.project))
        .unwrap()
        .unwrap();
    for state in [
        ProjectLifecycleState::Deleting,
        ProjectLifecycleState::Deleted,
    ] {
        fence(&f, state);
        assert!(save(&f.service, &f.session, f.project, &mut ledger).is_err());
        assert_eq!(ledger.revision, prior.result.revision);
        let after = f
            .service
            .store
            .authenticated_latest_projection(&key(f.project))
            .unwrap()
            .unwrap();
        assert_eq!(after.projection, prior.projection);
        assert_eq!(after.result, prior.result);
        // Original history remains available; no second mutation is fabricated.
        assert_eq!(
            load(&f.service, &f.session, f.project).unwrap().revision,
            ledger.revision
        );
    }
}
#[test]
fn evaluation_output_generation_binding_still_refuses_changed_active_generation() {
    let f = Fixture::new();
    let mut ledger = Ledger::default();
    fence(&f, ProjectLifecycleState::Active);
    assert!(
        save_with_output_fence(&f.service, &f.session, f.project, &mut ledger, Some(0)).is_err()
    );
    assert_eq!(ledger.revision, 0);
    assert!(f
        .service
        .store
        .load_projection(&key(f.project))
        .unwrap()
        .is_none());
    save_with_output_fence(&f.service, &f.session, f.project, &mut ledger, Some(1)).unwrap();
    assert_eq!(ledger.revision, 1);
}
