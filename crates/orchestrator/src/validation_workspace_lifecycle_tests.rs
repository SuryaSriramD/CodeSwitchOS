use super::*;
use crate::project_lifecycle::project_lifecycle_key;
fn deletion(store: &Store, project: Uuid, state: &str) {
    store.commit_with_inventory(&project_lifecycle_key(project),0,&Uuid::new_v4().to_string(),
        &serde_json::json!({"schema_version":1,"project_id":project,"generation":1,"state":state}),
        &[],&[],&[],&codeswitch_storage::CommitInventory::project(&project.to_string(),0)).unwrap();
}
#[test]
fn project_deletion_before_original_intent_writes_neither_reservation_nor_copy() {
    for state in ["deleting", "deleted"] {
        let f = Fixture::new();
        let r = input(&f);
        let c = command(&r);
        let (volume, _) = destination(&f);
        deletion(&f.service.store, r.selection.expected_project_id, state);
        let mut original = owner(&f, &c, &volume, VolumeOperationOptions::default());
        assert!(original.advance().is_err());
        assert!(original.progress().record.is_none());
        assert!(f
            .service
            .artifact_validation_workspace_history(&f.session, r.command_id)
            .unwrap()
            .is_none());
        assert!(original.advance().is_err());
    }
}
#[test]
fn lifecycle_change_after_intent_or_decode_preserves_original_history_without_later_effects() {
    for steps in [1, 2] {
        for state in ["active", "deleting", "deleted"] {
            let f = Fixture::new();
            let r = input(&f);
            let c = command(&r);
            let (volume, _) = destination(&f);
            let mut original = owner(&f, &c, &volume, VolumeOperationOptions::default());
            for _ in 0..steps {
                original.advance().unwrap();
            }
            let before = history(&f, &r).record;
            deletion(&f.service.store, r.selection.expected_project_id, state);
            assert!(original.advance().is_err());
            assert!(original.advance().is_err());
            assert!(!child(&before).exists());
            assert_eq!(history(&f, &r).record.revision, before.revision);
            assert!(original.prepared().is_err());
        }
    }
}
#[test]
fn deletion_after_materialization_blocks_publication_but_keeps_tree_and_original_fence() {
    let f = Fixture::new();
    let r = input(&f);
    let c = command(&r);
    let (volume, _) = destination(&f);
    let mut original = owner(&f, &c, &volume, VolumeOperationOptions::default());
    let reserved = original.advance().unwrap().record.unwrap();
    original.advance().unwrap();
    let db = f.database.clone();
    let project = r.selection.expected_project_id;
    validation_hooks::AFTER_MATERIALIZE.replace(Some(Box::new(move || {
        deletion(&Store::open(db, &KEY).unwrap(), project, "deleting");
    })));
    assert!(original.advance().is_err());
    assert!(child(&reserved).exists());
    assert!(original.progress().retention.unwrap().root_held);
    assert!(original.prepared().is_err());
    assert_eq!(
        history(&f, &r).record.phase,
        ValidationPreparationPhase::PreparationEntering
    );
    assert!(original.advance().is_err());
}
