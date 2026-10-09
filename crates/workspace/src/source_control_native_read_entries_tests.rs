use super::*;

fn conflict(f: &Fixture, path: &str, stages: u8) {
    let repo = f.repo();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new(path)).unwrap();
    for stage in 1..=3 {
        if stages & (1 << (stage - 1)) == 0 {
            continue;
        }
        let data = format!("stage {stage}\n");
        index
            .add(&git2::IndexEntry {
                ctime: git2::IndexTime::new(0, 0),
                mtime: git2::IndexTime::new(0, 0),
                dev: 0,
                ino: 0,
                mode: 0o100644,
                uid: 0,
                gid: 0,
                file_size: data.len() as u32,
                id: repo.blob(data.as_bytes()).unwrap(),
                flags: (stage << 12) | path.len() as u16,
                flags_extended: 0,
                path: path.as_bytes().to_vec(),
            })
            .unwrap();
    }
    index.write().unwrap();
}

#[test]
fn all_real_index_stage_tuples_preserve_conflicts_and_unrelated_file_reads() {
    let f = Fixture::new();
    let expected = [
        (1, "DD"),
        (2, "AU"),
        (3, "UD"),
        (4, "UA"),
        (5, "DU"),
        (6, "AA"),
        (7, "UU"),
    ];
    for (stages, _) in expected {
        let path = format!("conflict-{stages}");
        f.write(&path, "base\n");
        f.stage(&path);
    }
    f.write("ordinary", "before\n");
    f.stage("ordinary");
    f.commit();
    for (stages, _) in expected {
        conflict(&f, &format!("conflict-{stages}"), stages);
    }
    f.write("ordinary", "after\n");
    let before = files(&f.root);
    let interval = GitLaunchObservation::begin();
    let repository = f.native();
    let status = NativeGitRead.status(&repository).unwrap();
    for (stages, codes) in expected {
        let path = format!("conflict-{stages}");
        let entry = status.entries.iter().find(|e| e.path == path).unwrap();
        assert!(entry.conflicted);
        assert_eq!(
            format!("{}{}", entry.index_status, entry.worktree_status),
            codes
        );
        assert!(entry.old_path.is_none());
        assert!(
            matches!(NativeGitRead.diff(&repository, &status.state_token, &path, ScmLayer::Working), Err(ScmError::Invalid(message)) if message == "Resolve the index conflict before opening a two-sided diff")
        );
    }
    let diff = NativeGitRead
        .diff(
            &repository,
            &status.state_token,
            "ordinary",
            ScmLayer::Working,
        )
        .unwrap();
    assert_eq!(diff.before.as_deref(), Some("before\n"));
    assert_eq!(diff.after.as_deref(), Some("after\n"));
    assert!(interval.finish().is_some());
    assert_eq!(files(&f.root), before);
    // Independent existing porcelain interpretation must agree on every tuple.
    // The native contract sorts paths; porcelain groups ordinary records
    // before unmerged records. UI partitions those groups before display.
    // Keep an independent ordering assertion and compare every tuple field.
    assert!(status.entries.windows(2).all(|v| v[0].path < v[1].path));
    let mut cli = GitEngine::discover().unwrap().status(&repository).unwrap();
    cli.entries.sort_by(|a, b| a.path.cmp(&b.path));
    assert_eq!(status.entries, cli.entries);
}

#[test]
fn human_resolution_uses_native_token_and_stale_conflict_tuple_cannot_authorize_stage() {
    let f = Fixture::new();
    f.write("conflict", "base\n");
    f.stage("conflict");
    f.commit();
    conflict(&f, "conflict", 7);
    let repository = f.native();
    let observed = NativeGitRead.status(&repository).unwrap();
    conflict(&f, "conflict", 3);
    let entered = AtomicBool::new(false);
    let engine = GitEngine::discover().unwrap();
    assert!(matches!(
        engine.execute_with_preflight(
            &repository,
            &observed.state_token,
            &ScmAction::Stage {
                paths: vec!["conflict".into()]
            },
            || {
                entered.store(true, Ordering::SeqCst);
                Ok(())
            }
        ),
        Err(ScmError::Changed)
    ));
    assert!(!entered.load(Ordering::SeqCst));
    f.write("conflict", "human resolution\n");
    let resolved = NativeGitRead.status(&repository).unwrap();
    assert!(resolved.entries[0].conflicted);
    let outcome = engine
        .execute(
            &repository,
            &resolved.state_token,
            &ScmAction::Stage {
                paths: vec!["conflict".into()],
            },
        )
        .unwrap();
    assert!(outcome.succeeded && !outcome.unknown);
    let staged = NativeGitRead.status(&repository).unwrap();
    assert!(!staged.entries[0].conflicted);
    let interval = GitLaunchObservation::begin();
    let diff = NativeGitRead
        .diff(
            &repository,
            &staged.state_token,
            "conflict",
            ScmLayer::Staged,
        )
        .unwrap();
    assert_eq!(diff.after.as_deref(), Some("human resolution\n"));
    assert!(interval.finish().is_some());
}

fn move_staged(f: &Fixture, old: &str, new: &str) {
    fs::rename(f.root.join(old), f.root.join(new)).unwrap();
    let repo = f.repo();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new(old)).unwrap();
    index.add_path(Path::new(new)).unwrap();
    index.write().unwrap();
}

#[test]
fn exact_rename_both_layers_and_canonical_unstage_keep_original_paths() {
    let f = Fixture::new();
    f.write("old [x]*", "original\n");
    f.stage("old [x]*");
    f.commit();
    move_staged(&f, "old [x]*", "new [y]*");
    f.write("new [y]*", "working\n");
    let before = files(&f.root);
    let interval = GitLaunchObservation::begin();
    let repository = f.native();
    let status = NativeGitRead.status(&repository).unwrap();
    assert_eq!(status.entries.len(), 1);
    assert_eq!(status.entries[0].old_path.as_deref(), Some("old [x]*"));
    assert_eq!(status.entries[0].index_status, "R");
    assert_eq!(status.entries[0].worktree_status, "M");
    let staged = NativeGitRead
        .diff(
            &repository,
            &status.state_token,
            "new [y]*",
            ScmLayer::Staged,
        )
        .unwrap();
    assert_eq!(staged.before.as_deref(), Some("original\n"));
    assert_eq!(staged.after, staged.before);
    assert!(staged.patch.contains("rename from old [x]*"));
    assert!(staged.patch.contains("rename to new [y]*"));
    let working = NativeGitRead
        .diff(
            &repository,
            &status.state_token,
            "new [y]*",
            ScmLayer::Working,
        )
        .unwrap();
    assert_eq!(working.before.as_deref(), Some("original\n"));
    assert_eq!(working.after.as_deref(), Some("working\n"));
    assert!(interval.finish().is_some());
    assert_eq!(files(&f.root), before);
    let outcome = GitEngine::discover()
        .unwrap()
        .execute(
            &repository,
            &status.state_token,
            &ScmAction::Unstage {
                paths: vec!["new [y]*".into()],
            },
        )
        .unwrap();
    assert!(outcome.succeeded && !outcome.unknown);
    let index = f.repo().index().unwrap();
    assert!(index.get_path(Path::new("old [x]*"), 0).is_some());
    assert!(index.get_path(Path::new("new [y]*"), 0).is_none());
}

#[test]
fn edited_and_ambiguous_pairs_remain_independent_truthful_entries_and_diffs() {
    for ambiguous in [false, true] {
        let f = Fixture::new();
        f.write("old", "base\n");
        f.stage("old");
        if ambiguous {
            f.write("other-old", "base\n");
            f.stage("other-old");
        }
        f.commit();
        move_staged(&f, "old", "new");
        if ambiguous {
            move_staged(&f, "other-old", "other-new");
        } else {
            f.write("new", "different contents\n");
            f.stage("new");
        }
        let before = files(&f.root);
        let interval = GitLaunchObservation::begin();
        let repository = f.native();
        let status = NativeGitRead.status(&repository).unwrap();
        assert!(status
            .entries
            .iter()
            .all(|e| e.old_path.is_none() && !e.conflicted));
        let added = status.entries.iter().find(|e| e.path == "new").unwrap();
        let deleted = status.entries.iter().find(|e| e.path == "old").unwrap();
        assert_eq!(added.index_status, "A");
        assert_eq!(deleted.index_status, "D");
        let addition = NativeGitRead
            .diff(&repository, &status.state_token, "new", ScmLayer::Staged)
            .unwrap();
        assert!(addition.before.is_none());
        assert!(addition.after.is_some());
        let deletion = NativeGitRead
            .diff(&repository, &status.state_token, "old", ScmLayer::Staged)
            .unwrap();
        assert!(deletion.before.is_some());
        assert!(deletion.after.is_none());
        assert!(interval.finish().is_some());
        assert_eq!(files(&f.root), before);
    }
}
