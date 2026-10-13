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
    // The same bounded native inspection used before actual preparation; no
    // public ledger or archive marker is substituted for protected currentness.
    assert!(super::memory_controls::inspect(&f).progress().complete);
    let mut ledger = load(&f.service, &f.session, f.project).unwrap();
    save(&f.service, &f.session, f.project, &mut ledger).unwrap();
    // A fresh evaluation write now owns its exact project resources. Preserve
    // that authenticated original across both negative lifecycle fences.
    let original = f
        .service
        .store
        .latest_command_id(&key(f.project))
        .unwrap()
        .unwrap();
    let prior = f
        .service
        .store
        .load_command_evidence(&key(f.project), &original)
        .unwrap()
        .unwrap();
    let owned = f
        .service
        .store
        .authenticated_latest_projection(&key(f.project))
        .unwrap()
        .unwrap();
    assert_eq!(owned.command_id, original);
    assert_eq!(owned.projection, prior.projection);
    assert_eq!(owned.result.revision, prior.result.revision);
    assert_eq!(
        owned.ownership,
        codeswitch_storage::InventoryOwnership::project(f.project.to_string())
    );
    for state in [
        ProjectLifecycleState::Deleting,
        ProjectLifecycleState::Deleted,
    ] {
        fence(&f, state);
        assert!(save(&f.service, &f.session, f.project, &mut ledger).is_err());
        assert_eq!(ledger.revision, prior.result.revision);
        assert_eq!(
            f.service
                .store
                .latest_command_id(&key(f.project))
                .unwrap()
                .as_deref(),
            Some(original.as_str())
        );
        let after = f
            .service
            .store
            .load_command_evidence(&key(f.project), &original)
            .unwrap()
            .unwrap();
        assert_eq!(after, prior);
        let after_owned = f
            .service
            .store
            .authenticated_latest_projection(&key(f.project))
            .unwrap()
            .unwrap();
        assert_eq!(after_owned.command_id, owned.command_id);
        assert_eq!(after_owned.projection, owned.projection);
        assert_eq!(after_owned.result, owned.result);
        assert_eq!(after_owned.ownership, owned.ownership);
        let projection = f
            .service
            .store
            .load_projection(&key(f.project))
            .unwrap()
            .unwrap();
        assert_eq!(projection.value, prior.projection);
        assert_eq!(projection.revision, prior.result.revision);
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
    assert!(super::memory_controls::inspect(&f).progress().complete);
    let mut ledger = load(&f.service, &f.session, f.project).unwrap();
    fence(&f, ProjectLifecycleState::Active);
    assert!(
        save_with_output_fence(&f.service, &f.session, f.project, &mut ledger, Some(0)).is_err()
    );
    assert_eq!(ledger.revision, 1);
    assert_eq!(
        f.service
            .store
            .load_projection(&key(f.project))
            .unwrap()
            .unwrap()
            .value,
        fresh_project_selection(f.project).value
    );
    save_with_output_fence(&f.service, &f.session, f.project, &mut ledger, Some(1)).unwrap();
    assert_eq!(ledger.revision, 2);
}

#[test]
fn future_context_refuses_deletion_before_read_and_any_lifecycle_change_during_read() {
    for state in [
        ProjectLifecycleState::Active,
        ProjectLifecycleState::Deleting,
        ProjectLifecycleState::Deleted,
    ] {
        let f = Fixture::new();
        assert!(with_active_context(&f.service, &f.session, f.project, || {
            fence(&f, state);
            Ok("must not be supplied")
        })
        .is_err());
    }
    for state in [
        ProjectLifecycleState::Deleting,
        ProjectLifecycleState::Deleted,
    ] {
        let f = Fixture::new();
        fence(&f, state);
        assert!(
            with_active_context(&f.service, &f.session, f.project, || -> Result<()> {
                panic!("fenced context read ran")
            })
            .is_err()
        );
        assert!(f
            .service
            .active_learning_context(&f.session, f.project, &f.blobs)
            .is_err());
        assert!(f.service.active_learning(&f.session, f.project).is_ok());
    }
}
#[test]
fn future_context_refuses_core_replacement_but_an_unchanged_active_read_succeeds() {
    let f = Fixture::new();
    assert_eq!(
        with_active_context(&f.service, &f.session, f.project, || Ok("original context")).unwrap(),
        "original context"
    );
    assert!(with_active_context(&f.service, &f.session, f.project, || {
        f.service.begin_execution_lifecycle()?;
        Ok("old core context")
    })
    .is_err());
}
