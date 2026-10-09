use super::*;
fn deleting(f: &Fixture, state: &str) {
    f.service.store.commit_with_inventory(
        &crate::project_lifecycle::project_lifecycle_key(f.project), 0, &Uuid::new_v4().to_string(),
        &serde_json::json!({"schema_version":1,"project_id":f.project,"generation":1,"state":state}),
        &[], &[], &[], &codeswitch_storage::CommitInventory::project(&f.project.to_string(), 0),
    ).unwrap();
}
#[test]
fn deletion_blocks_every_new_agent_human_and_file_writer_identity() {
    for state in ["deleting", "deleted"] {
        let f = Fixture::new(false);
        let binding = f
            .service
            .resolve_working_copy(&f.session, f.project, "original")
            .unwrap()
            .binding;
        deleting(&f, state);
        let before = serde_json::to_value(
            ExecutionAuthority::new(&f.service.store)
                .snapshot()
                .unwrap(),
        )
        .unwrap();
        assert!(f
            .service
            .reserve_direct_chat_writer(&f.session, f.project, f.revision, Uuid::new_v4())
            .is_err());
        assert!(f
            .service
            .reserve_human_workspace_writer(&f.session, f.project, f.revision, Uuid::new_v4())
            .is_err());
        assert!(f
            .service
            .reserve_human_working_copy_writer(&f.session, &binding, Uuid::new_v4())
            .is_err());
        assert!(f
            .service
            .reserve_working_copy_writer(&f.session, &binding, Uuid::new_v4())
            .is_err());
        assert!(f
            .service
            .reserve_native_file_writer(&f.session, &binding, Uuid::new_v4())
            .is_err());
        assert_eq!(
            serde_json::to_value(
                ExecutionAuthority::new(&f.service.store)
                    .snapshot()
                    .unwrap()
            )
            .unwrap(),
            before
        );
        assert!(f
            .service
            .with_working_copy_file_write(&f.session, &binding, |_| -> Result<()> {
                panic!("fenced write callback ran")
            })
            .is_err());
    }
}
#[test]
fn deletion_keeps_original_uncertain_owner_and_its_negative_recovery_path() {
    let f = Fixture::new(false);
    let owner = f.reserve().unwrap();
    deleting(&f, "deleting");
    f.service
        .finish_direct_chat_writer(&f.session, &owner, false)
        .unwrap();
    let state = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    let original = state.direct_chat_runs.get(&owner.run_id).unwrap();
    assert!(original.unknown && !original.finished);
    assert!(!original.leases.is_empty());
    assert!(original
        .leases
        .iter()
        .all(|lease| lease.state != LeaseState::Released));
    assert!(original.leases.iter().all(|lease| state
        .unreleased_writer_leases()
        .any(|held| std::ptr::eq(held, lease))));
    assert!(f.reserve().is_err());
}
