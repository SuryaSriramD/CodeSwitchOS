use super::*;
fn check(
    f: &Fixture,
    before: Option<&ScmPreimage>,
    action: &ScmAction,
    area: &str,
    result: &str,
) -> ScmReconciliationFindings {
    let evidence = inspect_scm_reconciliation(before, action, f.repo.id());
    assert!(!evidence.settlement_verified);
    assert_eq!(evidence.evidence_digest.len(), 64);
    assert!(
        evidence
            .findings
            .iter()
            .any(|v| v.area == area && v.result == result),
        "{evidence:?}"
    );
    assert!(evidence
        .findings
        .iter()
        .any(|v| v.area == "settlement" && v.result == "unavailable"));
    evidence
}
#[test]
fn reconciliation_unstage_checks_original_head_and_unselected_index() {
    let f = Fixture::new();
    f.write("a", "base");
    f.write("b", "base");
    f.commit();
    f.write("a", "changed");
    f.succeed(ScmAction::Stage { paths: paths("a") });
    let action = ScmAction::Unstage { paths: paths("a") };
    let before = capture_scm_preimage(&f.repo, &f.status(), &action);
    check(&f, Some(&before), &action, "index", "differs");
    f.succeed(action.clone());
    check(&f, Some(&before), &action, "index", "matches");
    f.write("b", "unrelated");
    f.succeed(ScmAction::Stage { paths: paths("b") });
    check(&f, Some(&before), &action, "index", "differs");
}
#[test]
fn reconciliation_unborn_unstage_observes_absent_head_entries() {
    let f = Fixture::new();
    f.write("a", "new");
    f.succeed(ScmAction::Stage { paths: paths("a") });
    let action = ScmAction::Unstage { paths: paths("a") };
    let before = capture_scm_preimage(&f.repo, &f.status(), &action);
    f.succeed(action.clone());
    check(&f, Some(&before), &action, "index", "matches");
}
#[test]
fn reconciliation_commit_requires_original_parent_tree_message_and_ref() {
    let f = Fixture::new();
    f.write("a", "base");
    f.commit();
    f.write("a", "changed");
    f.succeed(ScmAction::Stage { paths: paths("a") });
    let action = ScmAction::Commit {
        message: "exact message".into(),
    };
    let before = capture_scm_preimage(&f.repo, &f.status(), &action);
    f.succeed(action.clone());
    check(&f, Some(&before), &action, "commit", "matches");
    git(&f.root, &["commit", "--allow-empty", "-m", "exact message"]);
    check(&f, Some(&before), &action, "commit", "differs");
}
#[test]
fn reconciliation_branch_create_and_switch_use_captured_refs() {
    let f = Fixture::new();
    f.write("a", "base");
    f.commit();
    let create = ScmAction::CreateBranch {
        name: "feature".into(),
    };
    let before = capture_scm_preimage(&f.repo, &f.status(), &create);
    f.succeed(create.clone());
    check(&f, Some(&before), &create, "reference", "matches");
    let switch = ScmAction::SwitchBranch {
        name: "feature".into(),
    };
    let before = capture_scm_preimage(&f.repo, &f.status(), &switch);
    f.succeed(switch.clone());
    check(&f, Some(&before), &switch, "reference", "matches");
    f.write("a", "different");
    f.commit();
    check(&f, Some(&before), &switch, "reference", "differs");
}
#[test]
fn reconciliation_stage_observes_index_without_executing_hooks_or_filters() {
    let f = Fixture::new();
    f.write("a", "base");
    f.commit();
    f.write("a", "changed");
    let action = ScmAction::Stage { paths: paths("a") };
    let status = f.status();
    f.hook("touch forbidden-hook");
    git(
        &f.root,
        &["config", "filter.fixture.clean", "touch forbidden-filter"],
    );
    f.write(".gitattributes", "a filter=fixture\n");
    let before = capture_scm_preimage(&f.repo, &status, &action);
    check(&f, Some(&before), &action, "selectedIndex", "observed");
    check(&f, Some(&before), &action, "stageTarget", "unavailable");
    assert!(!f.root.join("forbidden-filter").exists());
    assert!(!f.root.join("forbidden-hook").exists());
}
#[test]
fn reconciliation_missing_historical_preimage_remote_and_packed_are_unavailable() {
    let f = Fixture::new();
    f.write("a", "base");
    f.commit();
    let action = ScmAction::Stage { paths: paths("a") };
    check(&f, None, &action, "preimage", "unavailable");
    let remote = ScmAction::Push {
        remote: "never-contact.invalid".into(),
        branch: "main".into(),
        set_upstream: false,
    };
    let before = capture_scm_preimage(&f.repo, &f.status(), &remote);
    check(&f, Some(&before), &remote, "remote", "unavailable");
    let before = capture_scm_preimage(&f.repo, &f.status(), &action);
    git(&f.root, &["repack", "-ad"]);
    check(&f, Some(&before), &action, "inspection", "unavailable");
}
#[test]
fn reconciliation_replaced_root_is_unavailable() {
    let f = Fixture::new();
    f.write("a", "base");
    f.commit();
    let action = ScmAction::Stage { paths: paths("a") };
    let before = capture_scm_preimage(&f.repo, &f.status(), &action);
    let original = f.root.with_extension("original");
    fs::rename(&f.root, &original).unwrap();
    fs::create_dir(&f.root).unwrap();
    check(&f, Some(&before), &action, "inspection", "unavailable");
}
#[test]
fn reconciliation_worktree_create_remove_tracks_private_receipt_and_branch() {
    let f = Fixture::new();
    f.write("a", "base");
    f.commit();
    let destination = f._temp.path().join("linked").to_string_lossy().into_owned();
    let create = ScmAction::CreateWorktree {
        name: "feature".into(),
        base: f.status().head.unwrap(),
        path: destination.clone(),
    };
    let before = capture_scm_preimage(&f.repo, &f.status(), &create);
    f.succeed(create.clone());
    check(&f, Some(&before), &create, "worktree", "matches");
    let remove = ScmAction::RemoveWorktree {
        path: destination.clone(),
    };
    let before = capture_scm_preimage(&f.repo, &f.status(), &remove);
    f.succeed(remove.clone());
    check(&f, Some(&before), &remove, "worktree", "matches");
    fs::create_dir(&destination).unwrap();
    check(&f, Some(&before), &remove, "inspection", "unavailable");
}

#[test]
fn reconciliation_create_branch_observes_packed_absence_then_exact_packed_target() {
    let f = Fixture::new();
    f.write("a", "base");
    f.commit();
    git(&f.root, &["pack-refs", "--all"]);
    let action = ScmAction::CreateBranch {
        name: "packed-feature".into(),
    };
    let status = f.status();
    let no_launch = GitLaunchObservation::begin();
    let before = capture_scm_preimage(&f.repo, &status, &action);
    check(&f, Some(&before), &action, "reference", "differs");
    assert!(no_launch.finish().is_some());
    f.succeed(action.clone());
    git(&f.root, &["pack-refs", "--all"]);
    assert!(!f.repo.git_dir().join("refs/heads/packed-feature").exists());
    let no_launch = GitLaunchObservation::begin();
    check(&f, Some(&before), &action, "reference", "matches");
    assert!(no_launch.finish().is_some());
}

#[test]
fn reconciliation_switch_uses_packed_target_then_observes_newer_loose_override() {
    let f = Fixture::new();
    f.write("a", "base");
    f.commit();
    f.succeed(ScmAction::CreateBranch {
        name: "packed-feature".into(),
    });
    git(&f.root, &["pack-refs", "--all"]);
    let action = ScmAction::SwitchBranch {
        name: "packed-feature".into(),
    };
    let before = capture_scm_preimage(&f.repo, &f.status(), &action);
    f.succeed(action.clone());
    check(&f, Some(&before), &action, "reference", "matches");
    f.write("a", "changed");
    f.commit();
    assert!(f.repo.git_dir().join("refs/heads/packed-feature").is_file());
    let no_launch = GitLaunchObservation::begin();
    check(&f, Some(&before), &action, "reference", "differs");
    assert!(no_launch.finish().is_some());
}

#[test]
fn reconciliation_worktree_create_remove_observes_packed_branch_without_process_settlement() {
    let f = Fixture::new();
    f.write("a", "base");
    f.commit();
    let destination = f
        ._temp
        .path()
        .join("packed-linked")
        .to_string_lossy()
        .into_owned();
    let create = ScmAction::CreateWorktree {
        name: "packed-linked".into(),
        base: f.status().head.unwrap(),
        path: destination.clone(),
    };
    let before = capture_scm_preimage(&f.repo, &f.status(), &create);
    f.succeed(create.clone());
    git(&f.root, &["pack-refs", "--all"]);
    let no_launch = GitLaunchObservation::begin();
    check(&f, Some(&before), &create, "worktree", "matches");
    assert!(no_launch.finish().is_some());
    let remove = ScmAction::RemoveWorktree { path: destination };
    let before = capture_scm_preimage(&f.repo, &f.status(), &remove);
    f.succeed(remove.clone());
    let no_launch = GitLaunchObservation::begin();
    check(&f, Some(&before), &remove, "worktree", "matches");
    assert!(no_launch.finish().is_some());
}

#[test]
fn corrupt_packed_tail_cannot_satisfy_original_branch_reconciliation() {
    let f = Fixture::new();
    f.write("a", "base");
    f.commit();
    let action = ScmAction::CreateBranch {
        name: "feature".into(),
    };
    let before = capture_scm_preimage(&f.repo, &f.status(), &action);
    f.succeed(action.clone());
    git(&f.root, &["pack-refs", "--all"]);
    let path = f.repo.git_dir().join("packed-refs");
    let mut bytes = fs::read(&path).unwrap();
    bytes.extend_from_slice(b"bad unrelated trailing record\n");
    fs::write(path, bytes).unwrap();
    let no_launch = GitLaunchObservation::begin();
    check(&f, Some(&before), &action, "inspection", "unavailable");
    assert!(no_launch.finish().is_some());
}
