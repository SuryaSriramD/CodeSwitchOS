use super::*;
fn commit(repo: &git2::Repository, root: &Path, body: &[u8], message: &str) -> String {
    std::fs::create_dir_all(root.join("nested")).unwrap();
    std::fs::write(root.join("nested/file"), body).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("nested/file")).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let author = git2::Signature::new(
        "Actual author",
        "author@example.invalid",
        &git2::Time::new(1_700_000_001, 330),
    )
    .unwrap();
    let committer = git2::Signature::new(
        "Actual committer",
        "committer@example.invalid",
        &git2::Time::new(1_700_000_002, -420),
    )
    .unwrap();
    let parent = repo.head().ok().map(|head| head.peel_to_commit().unwrap());
    repo.commit(
        Some("HEAD"),
        &author,
        &committer,
        message,
        &tree,
        &parent.iter().collect::<Vec<_>>(),
    )
    .unwrap()
    .to_string()
}
#[test]
fn actual_linear_closure_round_trips_every_git_object_without_process_or_network() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path()).unwrap();
    let base = commit(&repo, directory.path(), b"before\n", "Base");
    let first = commit(
        &repo,
        directory.path(),
        b"intermediate\n",
        "First\n\nDetails\n",
    );
    let head = commit(&repo, directory.path(), &[0, 1, 255, 2], "Second");
    let launches = GitLaunchObservation::begin();
    let repository = NativeGitRead.open(directory.path()).unwrap();
    let capture = NativeGitRead
        .capture_publication(&repository, &base)
        .unwrap();
    let bundle = capture.materialize_git_data().unwrap();
    let manifest = bundle.manifest();
    assert_eq!(
        manifest.commits.iter().map(|c| &c.oid).collect::<Vec<_>>(),
        [&first, &head]
    );
    assert_eq!(manifest.commits[0].parents, [base]);
    assert_eq!(manifest.commits[1].parents, [first]);
    assert_eq!(manifest.commits[0].author.offset_minutes, 330);
    assert_eq!(manifest.commits[0].committer.offset_minutes, -420);
    assert_eq!(manifest.commits[0].message, "First\n\nDetails\n");
    assert_eq!(manifest.blob_count, 2);
    assert_eq!(manifest.tree_count, 4);
    assert_eq!(
        manifest.digest,
        capture.materialize_git_data().unwrap().manifest().digest
    );
    let output = tempfile::tempdir().unwrap();
    let copy = git2::Repository::init_bare(output.path()).unwrap();
    let odb = copy.odb().unwrap();
    let mut seen = BTreeSet::new();
    for object in bundle.objects() {
        let (id, kind, bytes) = match object {
            PublicationGitObject::Blob { oid, bytes } => {
                (oid, git2::ObjectType::Blob, bytes.clone())
            }
            PublicationGitObject::Tree { oid, entries } => {
                let mut bytes = Vec::new();
                for entry in entries {
                    assert!(seen.contains(&entry.oid));
                    bytes
                        .extend_from_slice(format!("{:o} {}\0", entry.mode, entry.name).as_bytes());
                    bytes.extend_from_slice(git2::Oid::from_str(&entry.oid).unwrap().as_bytes());
                }
                (oid, git2::ObjectType::Tree, bytes)
            }
            PublicationGitObject::Commit(commit) => {
                assert!(seen.contains(&commit.tree));
                (
                    &commit.oid,
                    git2::ObjectType::Commit,
                    commit_bytes_exact(commit),
                )
            }
        };
        assert_eq!(odb.write(kind, &bytes).unwrap().to_string(), *id);
        seen.insert(id.clone());
    }
    assert_eq!(
        copy.find_commit(git2::Oid::from_str(&head).unwrap())
            .unwrap()
            .tree_id()
            .to_string(),
        capture.snapshot().tree
    );
    assert!(launches.finish().is_some());
    std::fs::write(directory.path().join("nested/file"), b"dirty").unwrap();
    assert!(capture.materialize_git_data().is_err());
}
#[test]
fn unsupported_or_noncanonical_commit_headers_are_never_rewritten() {
    let tree = "1".repeat(40);
    let parent = "2".repeat(40);
    let header = format!("tree {tree}\nparent {parent}\nauthor A <a@example.invalid> 1700000000 +0530\ncommitter C <c@example.invalid> 1700000001 -0700");
    let valid = format!("{header}\n\nMessage\n");
    let id = git2::Oid::hash_object(git2::ObjectType::Commit, valid.as_bytes()).unwrap();
    assert_eq!(
        commit_bytes_exact(&parse_commit(id, valid.as_bytes()).unwrap()),
        valid.as_bytes()
    );
    for raw in [
        format!("{header}\nencoding UTF-8\n\nMessage\n"),
        format!("{header}\ngpgsig ignored\n continuation\n\nMessage\n"),
        valid.replace("1700000000", "01700000000"),
        valid.replace("+0530", "-0000"),
        valid.replace("+0530", "+2460"),
        valid.replace("Message", "Message\0"),
    ] {
        let id = git2::Oid::hash_object(git2::ObjectType::Commit, raw.as_bytes()).unwrap();
        assert!(parse_commit(id, raw.as_bytes()).is_err());
    }
    assert!(parse_commit(git2::Oid::zero(), valid.as_bytes()).is_err());
}
#[test]
fn an_oversized_intermediate_blob_is_refused_even_when_head_and_base_are_small() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path()).unwrap();
    let base = commit(&repo, directory.path(), b"before", "Base");
    commit(
        &repo,
        directory.path(),
        &vec![b'x'; MAX_BLOB_OBJECT + 1],
        "Large intermediate",
    );
    commit(&repo, directory.path(), b"after", "Small head");
    let repository = NativeGitRead.open(directory.path()).unwrap();
    let capture = NativeGitRead
        .capture_publication(&repository, &base)
        .unwrap();
    assert!(matches!(
        capture.materialize_git_data(),
        Err(ScmError::OutputLimit)
    ));
}
