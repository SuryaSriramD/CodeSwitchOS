use super::*;
fn head(f: &Fixture) -> String {
    f.repo().head().unwrap().target().unwrap().to_string()
}
fn raw_commit(repo: &Repository, tree: git2::Oid, parents: &[git2::Oid]) -> String {
    let mut raw = format!("tree {tree}\n");
    for p in parents {
        raw.push_str(&format!("parent {p}\n"));
    }
    raw.push_str("author Read <read@example.invalid> 1 +0000\ncommitter Read <read@example.invalid> 1 +0000\n\nraw fixture\n");
    repo.odb()
        .unwrap()
        .write(git2::ObjectType::Commit, raw.as_bytes())
        .unwrap()
        .to_string()
}
#[test]
fn immutable_commit_detail_preserves_literal_text_modes_and_has_no_launch_or_write() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    f.write("literal [x]*.txt", "before\n");
    f.stage("literal [x]*.txt");
    f.commit();
    let first = head(&f);
    f.write("literal [x]*.txt", "after\n");
    fs::set_permissions(
        f.root.join("literal [x]*.txt"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    f.stage("literal [x]*.txt");
    f.commit();
    let last = head(&f);
    let repository = f.native();
    let before = files(&f.root);
    let interval = GitLaunchObservation::begin();
    let detail = NativeGitRead
        .commit_files(&repository, &last, None)
        .unwrap();
    assert_eq!(detail.parent.as_deref(), Some(first.as_str()));
    assert_eq!(detail.files.len(), 1);
    assert_eq!(detail.files[0].status, "M");
    let diff = NativeGitRead
        .commit_diff(&repository, &last, None, "literal [x]*.txt")
        .unwrap();
    assert_eq!(diff.before.as_deref(), Some("before\n"));
    assert_eq!(diff.after.as_deref(), Some("after\n"));
    assert!(diff.patch.contains("old mode 100644\nnew mode 100755"));
    assert!(diff.patch.contains("-before\n+after"));
    assert!(!diff.binary);
    assert!(!diff.truncated);
    let root = NativeGitRead
        .commit_diff(&repository, &first, None, "literal [x]*.txt")
        .unwrap();
    assert!(root.before.is_none());
    assert!(root.patch.contains("--- /dev/null"));
    assert!(interval.finish().is_some());
    assert_eq!(files(&f.root), before);
}
#[test]
fn exact_rename_requires_unique_pair_and_preserves_ambiguous_additions_and_deletions() {
    let f = Fixture::new();
    f.write("old", "same\n");
    f.stage("old");
    f.commit();
    fs::rename(f.root.join("old"), f.root.join("new")).unwrap();
    let repo = f.repo();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new("old")).unwrap();
    index.add_path(Path::new("new")).unwrap();
    index.write().unwrap();
    f.commit();
    let detail = NativeGitRead
        .commit_files(&f.native(), &head(&f), None)
        .unwrap();
    assert_eq!(detail.files.len(), 1);
    assert_eq!(detail.files[0].status, "R100");
    assert_eq!(detail.files[0].old_path.as_deref(), Some("old"));
    let diff = NativeGitRead
        .commit_diff(&f.native(), &head(&f), None, "new")
        .unwrap();
    assert_eq!(diff.before, diff.after);
    assert!(diff.patch.contains("rename from"));
    fs::remove_file(f.root.join("new")).unwrap();
    f.write("a", "same\n");
    f.write("b", "same\n");
    index.remove_path(Path::new("new")).unwrap();
    index.add_path(Path::new("a")).unwrap();
    index.add_path(Path::new("b")).unwrap();
    index.write().unwrap();
    f.commit();
    let detail = NativeGitRead
        .commit_files(&f.native(), &head(&f), None)
        .unwrap();
    assert_eq!(detail.files.len(), 3);
    assert!(detail.files.iter().all(|v| v.old_path.is_none()));
}
#[test]
fn selected_parent_is_exact_and_shallow_replacement_or_graft_semantics_are_refused() {
    let f = Fixture::new();
    f.write("one", "a");
    f.stage("one");
    f.commit();
    let first = head(&f);
    f.write("one", "b");
    f.stage("one");
    f.commit();
    let last = head(&f);
    let repository = f.native();
    assert!(NativeGitRead
        .commit_files(&repository, &last[..12], None)
        .is_err());
    assert!(NativeGitRead
        .commit_files(&repository, &last, Some(&last))
        .is_err());
    assert!(NativeGitRead
        .commit_files(&repository, &last, Some(&first))
        .is_ok());
    fs::write(f.root.join(".git/shallow"), format!("{last}\n")).unwrap();
    assert!(NativeGitRead
        .commit_files(&repository, &last, None)
        .is_err());
    fs::remove_file(f.root.join(".git/shallow")).unwrap();
    fs::write(f.root.join(".git/info/grafts"), "").unwrap();
    assert!(NativeGitRead
        .commit_files(&repository, &last, None)
        .is_err());
    fs::remove_file(f.root.join(".git/info/grafts")).unwrap();
    f.repo()
        .reference(
            &format!("refs/replace/{last}"),
            git2::Oid::from_str(&first).unwrap(),
            false,
            "fixture",
        )
        .unwrap();
    assert!(NativeGitRead
        .commit_files(&repository, &last, None)
        .is_err());
}
#[test]
fn malformed_hash_valid_tree_and_wrong_object_types_cannot_supply_file_content() {
    let f = Fixture::new();
    let repo = f.repo();
    let blob = repo.blob(b"content\n").unwrap();
    for entries in [
        vec![("100644", "z"), ("100644", "a")],
        vec![("100644", "a"), ("100644", "a")],
        vec![("0100644", "a")],
        vec![("100644", "../a")],
    ] {
        let mut raw = Vec::new();
        for (mode, name) in entries {
            raw.extend_from_slice(format!("{mode} {name}\0").as_bytes());
            raw.extend_from_slice(blob.as_bytes());
        }
        let tree = repo
            .odb()
            .unwrap()
            .write(git2::ObjectType::Tree, &raw)
            .unwrap();
        let commit = raw_commit(&repo, tree, &[]);
        assert!(NativeGitRead
            .commit_files(&f.native(), &commit, None)
            .is_err());
    }
    let fake_tree = raw_commit(&repo, blob, &[]);
    assert!(NativeGitRead
        .commit_files(&f.native(), &fake_tree, None)
        .is_err());
    let empty_tree = repo.treebuilder(None).unwrap().write().unwrap();
    let mut raw = b"100644 a\0".to_vec();
    raw.extend_from_slice(empty_tree.as_bytes());
    let tree = repo
        .odb()
        .unwrap()
        .write(git2::ObjectType::Tree, &raw)
        .unwrap();
    let commit = raw_commit(&repo, tree, &[]);
    assert!(NativeGitRead
        .commit_diff(&f.native(), &commit, None, "a")
        .is_err());
}
#[test]
fn binary_submodule_and_large_content_keep_truthful_results_and_bounds() {
    let f = Fixture::new();
    f.write("binary", [0, 255, 1]);
    f.stage("binary");
    f.commit();
    let diff = NativeGitRead
        .commit_diff(&f.native(), &head(&f), None, "binary")
        .unwrap();
    assert!(diff.binary);
    assert!(diff.before.is_none());
    assert!(diff.after.is_none());
    f.write("large", vec![b'x'; MAX_PREVIEW + 1]);
    f.stage("large");
    f.commit();
    let diff = NativeGitRead
        .commit_diff(&f.native(), &head(&f), None, "large")
        .unwrap();
    assert!(diff.truncated);
    assert!(diff.patch.len() < 1024);
    let repo = f.repo();
    let mut tree = repo.treebuilder(None).unwrap();
    tree.insert("module", git2::Oid::from_str(&head(&f)).unwrap(), 0o160000)
        .unwrap();
    let commit = raw_commit(&repo, tree.write().unwrap(), &[]);
    let detail = NativeGitRead
        .commit_files(&f.native(), &commit, None)
        .unwrap();
    assert_eq!(detail.files[0].path, "module");
    assert!(NativeGitRead
        .commit_diff(&f.native(), &commit, None, "module")
        .is_err());
}
#[test]
fn private_worktree_journals_revalidate_physical_phases_and_refuse_forged_or_symlinked_rows() {
    let f = Fixture::new();
    let destination = f.temp.path().join("linked");
    fs::create_dir(&destination).unwrap();
    let meta = fs::metadata(&destination).unwrap();
    let record = ManagedWorktree {
        path: destination.to_str().unwrap().into(),
        branch: "topic".into(),
        base: "1".repeat(40),
        phase: "ready".into(),
        device: Some(meta.dev()),
        inode: Some(meta.ino()),
    };
    let path = f.root.join(".git").join(format!(
        "codeswitchos-worktree-{:x}.json",
        Sha256::digest(destination.as_os_str().as_bytes())
    ));
    fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    let before = files(&f.root);
    let interval = GitLaunchObservation::begin();
    assert_eq!(
        NativeGitRead.managed_worktrees(&f.native()).unwrap(),
        vec![record.clone()]
    );
    assert!(interval.finish().is_some());
    assert_eq!(files(&f.root), before);
    fs::remove_dir(&destination).unwrap();
    assert_eq!(
        NativeGitRead.managed_worktrees(&f.native()).unwrap()[0].phase,
        "missing"
    );
    fs::create_dir(&destination).unwrap();
    fs::write(destination.join("marker"), "new identity").unwrap();
    let mut forged = record.clone();
    forged.device = Some(meta.dev().wrapping_add(1));
    fs::write(&path, serde_json::to_vec(&forged).unwrap()).unwrap();
    assert_eq!(
        NativeGitRead.managed_worktrees(&f.native()).unwrap()[0].phase,
        "needsInspection"
    );
    forged.path.push('x');
    fs::write(&path, serde_json::to_vec(&forged).unwrap()).unwrap();
    assert!(NativeGitRead.managed_worktrees(&f.native()).is_err());
    fs::remove_file(&path).unwrap();
    let target = f.temp.path().join("receipt");
    fs::write(&target, serde_json::to_vec(&record).unwrap()).unwrap();
    std::os::unix::fs::symlink(target, &path).unwrap();
    assert!(NativeGitRead.managed_worktrees(&f.native()).is_err());
}
