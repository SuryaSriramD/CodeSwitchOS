use super::*;
use std::cell::Cell;

#[test]
fn git_human_group_shares_control_and_editor_but_never_an_agent_or_unknown_owner() {
    let f = Fixture::new(true);
    let binding = f
        .service
        .resolve_working_copy(&f.session, f.project, "original")
        .unwrap()
        .binding;
    let first = f
        .service
        .reserve_human_working_copy_writer(&f.session, &binding, Uuid::new_v4())
        .unwrap();
    let second = f
        .service
        .reserve_human_working_copy_writer(&f.session, &binding, Uuid::new_v4())
        .unwrap();
    let callbacks = Cell::new(0);
    f.service
        .with_working_copy_file_write(&f.session, &binding, |_| {
            callbacks.set(callbacks.get() + 1);
            Ok(())
        })
        .unwrap();
    assert_eq!(callbacks.get(), 1);
    assert!(f.reserve().is_err());
    f.service
        .finish_direct_chat_writer(&f.session, &first, false)
        .unwrap();
    assert!(f
        .service
        .with_working_copy_file_write(&f.session, &binding, |_| {
            callbacks.set(callbacks.get() + 1);
            Ok(())
        })
        .is_err());
    assert_eq!(callbacks.get(), 1);
    assert!(f
        .service
        .reserve_human_working_copy_writer(&f.session, &binding, Uuid::new_v4())
        .is_err());
    let state = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    assert!(state.direct_chat_runs[&first.run_id].unknown);
    assert!(!state.direct_chat_runs[&second.run_id].finished);
}

#[test]
fn native_file_can_enter_git_human_group_but_its_held_or_unknown_owner_blocks_fresh_controls() {
    let f = Fixture::new(true);
    let binding = f
        .service
        .resolve_working_copy(&f.session, f.project, "original")
        .unwrap()
        .binding;
    let _human = f
        .service
        .reserve_human_working_copy_writer(&f.session, &binding, Uuid::new_v4())
        .unwrap();
    let file = f
        .service
        .reserve_native_file_writer(&f.session, &binding, Uuid::new_v4())
        .unwrap();
    let callbacks = Cell::new(0);
    assert!(f
        .service
        .with_working_copy_file_write(&f.session, &binding, |_| {
            callbacks.set(callbacks.get() + 1);
            Ok(())
        })
        .is_err());
    assert!(f
        .service
        .reserve_human_working_copy_writer(&f.session, &binding, Uuid::new_v4())
        .is_err());
    f.service
        .finish_direct_chat_writer(&f.session, &file, false)
        .unwrap();
    assert!(f
        .service
        .with_working_copy_file_write(&f.session, &binding, |_| {
            callbacks.set(callbacks.get() + 1);
            Ok(())
        })
        .is_err());
    assert_eq!(callbacks.get(), 0);
}

#[test]
fn same_git_root_foreign_project_cannot_join_an_original_human_group() {
    let f = Fixture::new(true);
    let binding = f
        .service
        .resolve_working_copy(&f.session, f.project, "original")
        .unwrap()
        .binding;
    let _human = f
        .service
        .reserve_human_working_copy_writer(&f.session, &binding, Uuid::new_v4())
        .unwrap();
    let state = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    let physical = scopes(&f.root).unwrap();
    let foreign =
        HumanWorkspaceGroup::observe(&state, &f.session, Uuid::new_v4(), &physical).unwrap();
    assert!(state
        .direct_chat_runs
        .values()
        .flat_map(|run| &run.leases)
        .all(|lease| !foreign.allows(lease)));
    assert!(scm::check_git_alias_with_human_group(
        &state,
        &PhysicalScope::observe(&f.root).unwrap(),
        &foreign
    )
    .is_err());
}

#[test]
fn linked_copy_added_after_original_human_admission_keeps_alias_fence() {
    let f = Fixture::new(true);
    let repo = git2::Repository::open(&f.root).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("sample.txt")).unwrap();
    index.write().unwrap();
    let tree_id = index.write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "Fixture", &tree, &[])
        .unwrap();
    let binding = f
        .service
        .resolve_working_copy(&f.session, f.project, "original")
        .unwrap()
        .binding;
    let _human = f
        .service
        .reserve_human_working_copy_writer(&f.session, &binding, Uuid::new_v4())
        .unwrap();
    repo.worktree("later", &f._dir.path().join("later"), None)
        .unwrap();
    let ran = Cell::new(false);
    assert!(f
        .service
        .with_working_copy_file_write(&f.session, &binding, |_| {
            ran.set(true);
            Ok(())
        })
        .is_err());
    assert!(!ran.get());
    assert!(f
        .service
        .reserve_human_working_copy_writer(&f.session, &binding, Uuid::new_v4())
        .is_err());
}

#[test]
fn human_group_view_cannot_substitute_another_snapshot_or_core() {
    let f = Fixture::new(true);
    let resolved = f
        .service
        .resolve_working_copy(&f.session, f.project, "original")
        .unwrap();
    let _human = f
        .service
        .reserve_human_working_copy_writer(&f.session, &resolved.binding, Uuid::new_v4())
        .unwrap();
    let state = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    // Match the canonical native root used by admission. A lexical tempfile
    // alias plus Git's canonical root would duplicate the same physical scope.
    let physical = scopes(&resolved.root).unwrap();
    let group = HumanWorkspaceGroup::observe(&state, &f.session, f.project, &physical).unwrap();
    let original = &state.direct_chat_runs[&_human.run_id].leases[0];
    assert!(group.allows(original));
    assert!(!group.allows(&original.clone()));
    let other = state.clone();
    assert!(scm::check_git_alias_with_human_group(
        &other,
        &PhysicalScope::observe(&f.root).unwrap(),
        &group
    )
    .is_err());
    let replacement = f.service.begin_execution_lifecycle().unwrap();
    assert!(HumanWorkspaceGroup::observe(&state, &replacement, f.project, &physical).is_err());
}
