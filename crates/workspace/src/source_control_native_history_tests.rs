use super::*;
fn commit(
    f: &Fixture,
    label: &str,
    parents: &[git2::Oid],
    when: i64,
    update: Option<&str>,
) -> git2::Oid {
    let repo = f.repo();
    let tree = repo
        .find_tree(repo.treebuilder(None).unwrap().write().unwrap())
        .unwrap();
    let signature = git2::Signature::new(
        "History author",
        "history@example.invalid",
        &git2::Time::new(when, 330),
    )
    .unwrap();
    let parents = parents
        .iter()
        .map(|id| repo.find_commit(*id).unwrap())
        .collect::<Vec<_>>();
    repo.commit(
        update,
        &signature,
        &signature,
        label,
        &tree,
        &parents.iter().collect::<Vec<_>>(),
    )
    .unwrap()
}
#[test]
fn native_pages_are_metadata_only_exact_once_and_reject_old_cli_cursor_domain() {
    let f = Fixture::new();
    let mut parent = None;
    for n in 0..102 {
        parent = Some(commit(
            &f,
            &format!("Commit {n}"),
            &parent.into_iter().collect::<Vec<_>>(),
            1_700_000_000 + n,
            Some("HEAD"),
        ));
    }
    let repo = f.native();
    std::fs::File::create(f.root.join("large-untracked.bin"))
        .unwrap()
        .set_len(65 * 1024 * 1024)
        .unwrap();
    let metadata = fs::read(f.root.join(".git/config")).unwrap();
    let interval = GitLaunchObservation::begin();
    let first = NativeGitRead.history_page(&repo, None, 100).unwrap();
    assert_eq!(first.commits.len(), 100);
    assert_eq!(first.commits[0].subject, "Commit 101");
    assert_eq!(first.next_cursor.as_ref().unwrap().offset, 100);
    let second = NativeGitRead
        .history_page(&repo, first.next_cursor.as_ref(), 100)
        .unwrap();
    assert_eq!(
        second
            .commits
            .iter()
            .map(|v| v.subject.as_str())
            .collect::<Vec<_>>(),
        ["Commit 1", "Commit 0"]
    );
    assert!(second.next_cursor.is_none());
    assert_eq!(first.refs_token, second.refs_token);
    assert!(interval.finish().is_some());
    assert_eq!(fs::read(f.root.join(".git/config")).unwrap(), metadata);
    let legacy = GitEngine::discover()
        .unwrap()
        .history_page(&repo, None, 100)
        .unwrap();
    assert_ne!(first.refs_token, legacy.refs_token);
    assert!(matches!(
        NativeGitRead.history_page(&repo, legacy.next_cursor.as_ref(), 100),
        Err(ScmError::Changed)
    ));
    for (native, old) in first.commits.iter().zip(legacy.commits) {
        assert_eq!(native.id, old.id);
        assert_eq!(native.parents, old.parents);
        assert_eq!(native.author, old.author);
        assert_eq!(native.subject, old.subject);
        assert_eq!(native.authored_at, old.authored_at);
    }
}
#[test]
fn merge_all_refs_detached_and_unborn_keep_children_before_parents() {
    let f = Fixture::new();
    let base = commit(&f, "base", &[], 20, None);
    let a = commit(&f, "branch a", &[base], 10, None);
    let b = commit(&f, "branch b", &[base], 30, None);
    let merge = commit(&f, "merge", &[a, b], 5, None);
    let repo = f.repo();
    repo.reference("refs/heads/main", merge, true, "fixture")
        .unwrap();
    repo.reference("refs/heads/side", b, true, "fixture")
        .unwrap();
    let sig = git2::Signature::now("Tag fixture", "tag@example.invalid").unwrap();
    repo.tag(
        "v1",
        repo.find_commit(base).unwrap().as_object(),
        &sig,
        "annotated",
        false,
    )
    .unwrap();
    let interval = GitLaunchObservation::begin();
    let page = NativeGitRead.history_page(&f.native(), None, 100).unwrap();
    let positions: BTreeMap<_, _> = page
        .commits
        .iter()
        .enumerate()
        .map(|(n, c)| (c.id.clone(), n))
        .collect();
    assert_eq!(positions.len(), 4);
    assert_eq!(page.commits[0].id, merge.to_string());
    for (n, c) in page.commits.iter().enumerate() {
        for p in &c.parents {
            assert!(n < positions[p]);
        }
    }
    assert!(page
        .commits
        .iter()
        .find(|c| c.id == base.to_string())
        .unwrap()
        .refs
        .contains(&"tag: v1".into()));
    assert!(interval.finish().is_some());
    repo.set_head_detached(a).unwrap();
    let detached = NativeGitRead.history_page(&f.native(), None, 100).unwrap();
    assert!(detached
        .commits
        .iter()
        .find(|c| c.id == a.to_string())
        .unwrap()
        .refs
        .contains(&"HEAD".into()));
    repo.set_head("refs/heads/unborn").unwrap();
    assert_eq!(
        NativeGitRead
            .history_page(&f.native(), None, 100)
            .unwrap()
            .commits
            .len(),
        4
    );
}
#[test]
fn shallow_and_exact_ref_change_are_bound_to_the_cursor() {
    let f = Fixture::new();
    let first = commit(&f, "first", &[], 0, Some("HEAD"));
    let last = commit(&f, "last", &[first], 1, Some("HEAD"));
    let repo = f.native();
    let before = NativeGitRead.history_page(&repo, None, 1).unwrap();
    fs::write(f.root.join(".git/shallow"), format!("{last}\n")).unwrap();
    assert!(matches!(
        NativeGitRead.history_page(&repo, before.next_cursor.as_ref(), 1),
        Err(ScmError::Changed)
    ));
    let shallow = NativeGitRead.history_page(&repo, None, 100).unwrap();
    assert_eq!(shallow.commits.len(), 1);
    assert!(shallow.commits[0].parents.is_empty());
    assert!(shallow.next_cursor.is_none());
    fs::remove_file(f.root.join(".git/shallow")).unwrap();
    f.repo()
        .reference("refs/heads/extra", first, true, "fixture")
        .unwrap();
    assert!(matches!(
        NativeGitRead.history_page(&repo, before.next_cursor.as_ref(), 1),
        Err(ScmError::Changed)
    ));
}
#[test]
fn unsupported_ancestry_and_oversized_object_refuse_without_fallback_or_mutation() {
    for mode in 0..3 {
        let f = Fixture::new();
        let first = commit(&f, "first", &[], 0, Some("HEAD"));
        match mode {
            0 => {
                fs::create_dir_all(f.root.join(".git/info")).unwrap();
                fs::write(f.root.join(".git/info/grafts"), format!("{first}\n")).unwrap();
            }
            1 => {
                f.repo()
                    .reference(&format!("refs/replace/{first}"), first, true, "fixture")
                    .unwrap();
            }
            _ => {
                commit(&f, &"x".repeat(300 * 1024), &[first], 1, Some("HEAD"));
            }
        }
        let before = files(&f.root);
        let interval = GitLaunchObservation::begin();
        assert!(NativeGitRead.history_page(&f.native(), None, 100).is_err());
        assert!(interval.finish().is_some());
        assert_eq!(files(&f.root), before);
    }
}
#[test]
fn original_budget_and_calendar_limits_do_not_become_partial_success() {
    let f = Fixture::new();
    commit(&f, "first", &[], 0, Some("HEAD"));
    let repo = f.repo();
    let native = f.native();
    assert!(matches!(
        history::exhausted_graph(&repo, &native),
        Err(ScmError::OutputLimit)
    ));
    assert_eq!(
        history::date(git2::Time::new(-1, 0)).unwrap(),
        "1969-12-31T23:59:59+00:00"
    );
    assert_eq!(
        history::date(git2::Time::new(951_782_400, 330)).unwrap(),
        "2000-02-29T05:30:00+05:30"
    );
    assert!(history::date(git2::Time::new(i64::MAX, 0)).is_err());
    assert!(NativeGitRead.history_page(&native, None, 101).is_err());
}

#[test]
fn malformed_tag_targets_and_declared_encoding_refuse_without_a_launch() {
    for mode in 0..3 {
        let f = Fixture::new();
        let original = commit(&f, "original", &[], 0, Some("HEAD"));
        let repo = f.repo();
        let odb = repo.odb().unwrap();
        let (kind, raw) = match mode {
            0 => (
                git2::ObjectType::Tag,
                format!("object {original}\ntype tag\ntag wrong-type\n\nfixture\n").into_bytes(),
            ),
            1 => (
                git2::ObjectType::Tag,
                format!("object {original}\ntype commit\ntag \n\nfixture\n").into_bytes(),
            ),
            _ => {
                let original_raw = odb.read(original).unwrap();
                let header_end = original_raw
                    .data()
                    .windows(2)
                    .position(|v| v == b"\n\n")
                    .unwrap();
                let mut raw = original_raw.data()[..header_end].to_vec();
                raw.extend_from_slice(b"\nencoding ISO-8859-1");
                raw.extend_from_slice(&original_raw.data()[header_end..]);
                (git2::ObjectType::Commit, raw)
            }
        };
        let id = odb.write(kind, &raw).unwrap();
        repo.reference("refs/tags/malformed", id, true, "fixture")
            .unwrap();
        let before = files(&f.root);
        let interval = GitLaunchObservation::begin();
        assert!(NativeGitRead.history_page(&f.native(), None, 100).is_err());
        assert!(interval.finish().is_some());
        assert_eq!(files(&f.root), before);
    }
}

#[test]
fn parsed_commit_metadata_requires_exact_verified_header_and_raw_message() {
    let f = Fixture::new();
    let first = commit(&f, "\n\nfirst paragraph\n\nbody\n", &[], 12, Some("HEAD"));
    let repo = f.repo();
    let odb = repo.odb().unwrap();
    let original = odb.read(first).unwrap();
    let parsed = repo.find_commit(first).unwrap();
    assert!(history::verify_parsed(&parsed, original.data()).is_ok());
    assert_ne!(
        parsed.message_bytes(),
        parsed.message_raw_bytes(),
        "fixture must exercise leading-newline preservation"
    );
    let next = commit(&f, "next", &[first], 13, Some("HEAD"));
    let other = odb.read(next).unwrap();
    assert!(matches!(
        history::verify_parsed(&parsed, other.data()),
        Err(ScmError::Changed)
    ));
    let mut changed_message = original.data().to_vec();
    changed_message.extend_from_slice(b"changed tail");
    let changed_id = odb
        .write(git2::ObjectType::Commit, &changed_message)
        .unwrap();
    let changed_object = odb.read(changed_id).unwrap();
    assert!(matches!(
        history::verify_parsed(&parsed, changed_object.data()),
        Err(ScmError::Changed)
    ));
    let mut nul = original.data().to_vec();
    nul.extend_from_slice(b"\0hidden tail");
    let nul_id = odb.write(git2::ObjectType::Commit, &nul).unwrap();
    repo.reference("refs/heads/nul", nul_id, false, "fixture")
        .unwrap();
    let before = files(&f.root);
    let interval = GitLaunchObservation::begin();
    assert!(NativeGitRead.history_page(&f.native(), None, 100).is_err());
    assert!(interval.finish().is_some());
    assert_eq!(files(&f.root), before);
}
