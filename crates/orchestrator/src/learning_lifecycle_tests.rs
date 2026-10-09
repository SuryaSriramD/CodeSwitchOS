use super::*;
use crate::project_lifecycle::{project_lifecycle_key, ProjectLifecycle, ProjectLifecycleState};
thread_local! {
    static CHANGE: RefCell<Option<(&'static str, Uuid, u64, ProjectLifecycleState)>> = const { RefCell::new(None) };
}
fn fence(
    service: &CoordinatorService,
    project: Uuid,
    generation: u64,
    state: ProjectLifecycleState,
) -> Result<()> {
    let key = project_lifecycle_key(project);
    let revision = service
        .store
        .load_projection(&key)
        .map_err(persist)?
        .map_or(0, |p| p.revision);
    let gate = service.store.dispatch_guard().map_err(persist)?;
    service
        .store
        .commit_with_inventory_with_dispatch(
            &gate,
            &key,
            revision,
            &Uuid::new_v4().to_string(),
            &serde_json::to_value(ProjectLifecycle {
                schema_version: 1,
                project_id: project,
                generation,
                state,
            })
            .map_err(persist)?,
            &[],
            &[],
            &[],
            &codeswitch_storage::CommitInventory::project(&project.to_string(), 0),
        )
        .map_err(persist)?;
    Ok(())
}
pub(super) fn after_work(service: &CoordinatorService, point: &str) -> Result<()> {
    let change = CHANGE.with_borrow_mut(|value| {
        if value.as_ref().is_some_and(|(at, ..)| *at == point) {
            value.take()
        } else {
            None
        }
    });
    if let Some((_, project, generation, state)) = change {
        fence(service, project, generation, state)?;
    }
    Ok(())
}
#[test]
fn deletion_during_preparation_or_before_content_write_blocks_original_proposal() {
    for point in ["afterPrepareBytes", "beforePut"] {
        let f = Fixture::new();
        let draft = f.draft();
        if point == "afterPrepareBytes" {
            CHANGE.with_borrow_mut(|v| {
                *v = Some((point, f.project, 1, ProjectLifecycleState::Deleting))
            });
            assert!(f
                .service
                .learning()
                .prepare_user(&f.session, &draft, None, &f.blobs)
                .is_err());
        } else {
            let prepared = f.prepare(&draft);
            CHANGE.with_borrow_mut(|v| {
                *v = Some((point, f.project, 1, ProjectLifecycleState::Deleting))
            });
            assert!(f
                .service
                .learning()
                .stage_user(&f.session, &f.request(&prepared), Some(&prepared), &f.blobs)
                .is_err());
            assert!(f.blobs.get(&prepared.view.metadata).is_err());
        }
        assert!(
            ledger::read_head(&f.service.store, f.project, draft.proposal_id)
                .unwrap()
                .is_none()
        );
    }
}
#[test]
fn changed_active_generation_or_revision_requires_fresh_preview() {
    let f = Fixture::new();
    let draft = f.draft();
    fence(&f.service, f.project, 1, ProjectLifecycleState::Active).unwrap();
    let old = f.prepare(&draft);
    fence(&f.service, f.project, 2, ProjectLifecycleState::Active).unwrap();
    assert!(f
        .service
        .learning()
        .stage_user(&f.session, &f.request(&old), Some(&old), &f.blobs)
        .is_err());
    assert!(f.blobs.get(&old.view.metadata).is_err());
    let revised = f.prepare(&draft);
    fence(&f.service, f.project, 2, ProjectLifecycleState::Active).unwrap();
    assert!(f
        .service
        .learning()
        .stage_user(&f.session, &f.request(&revised), Some(&revised), &f.blobs)
        .is_err());
    assert!(f.blobs.get(&revised.view.metadata).is_err());
    let fresh = f.prepare(&draft);
    assert!(!f.stage(&fresh).duplicate);
}
#[test]
fn deletion_after_blob_write_preserves_unlinked_bytes_and_refuses_publication() {
    let f = Fixture::new();
    let prepared = f.prepare(&f.draft());
    let request = f.request(&prepared);
    CHANGE.with_borrow_mut(|v| {
        *v = Some(("afterPut", f.project, 1, ProjectLifecycleState::Deleting))
    });
    assert!(f
        .service
        .learning()
        .stage_user(&f.session, &request, Some(&prepared), &f.blobs)
        .is_err());
    assert!(f.blobs.get(&prepared.view.metadata).is_ok());
    assert!(f
        .service
        .learning()
        .receipt(&f.session, &request)
        .unwrap()
        .is_none());
    assert!(
        ledger::read_head(&f.service.store, f.project, request.reference.proposal_id)
            .unwrap()
            .is_none()
    );
}
#[test]
fn exact_committed_proposal_ack_is_recoverable_after_deletion_fence_without_blob_writes() {
    let f = Fixture::new();
    let receipt = f.stage(&f.prepare(&f.draft()));
    fence(&f.service, f.project, 1, ProjectLifecycleState::Deleting).unwrap();
    f.remove_blob(&receipt.metadata);
    let recovered = f
        .service
        .learning()
        .stage_user(&f.session, &receipt.request, None, &f.blobs)
        .unwrap();
    assert!(recovered.duplicate);
    assert_eq!(recovered.source, receipt.source);
    assert!(f.blobs.get(&receipt.metadata).is_err());
}
