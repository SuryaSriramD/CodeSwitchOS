use super::*;
use std::os::unix::fs::{symlink, MetadataExt};

fn fixture(root: &Path) -> Repository {
    fs::create_dir(root).unwrap();
    let repository = Repository::init(root).unwrap();
    for (path, bytes) in [
        ("tracked.txt", b"committed\n".as_slice()),
        ("omit.txt", b"original\n".as_slice()),
        ("remove.txt", b"remove\n".as_slice()),
        (
            ".gitattributes",
            b"*.txt filter=trap diff=trap\n".as_slice(),
        ),
    ] {
        fs::write(root.join(path), bytes).unwrap();
    }
    let entries: Vec<_> = ["tracked.txt", "omit.txt", "remove.txt", ".gitattributes"]
        .iter()
        .map(|path| Entry {
            path: path.to_string(),
            data: fs::read(root.join(path)).unwrap(),
            executable: false,
        })
        .collect();
    let oid = build_tree(&repository, &entries, "").unwrap();
    let tree = repository.find_tree(oid).unwrap();
    let signature = Signature::new("fixture", "fixture@invalid", &git2::Time::new(0, 0)).unwrap();
    repository
        .commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[])
        .unwrap();
    let mut index = repository.index().unwrap();
    index.read_tree(&tree).unwrap();
    index.write().unwrap();
    drop(index);
    drop(tree);
    repository
}

fn tree_digest(root: &Path) -> String {
    fn collect(root: &Path, relative: &Path, hash: &mut Sha256) {
        let mut entries: Vec<_> = fs::read_dir(root.join(relative))
            .unwrap()
            .map(|entry| entry.unwrap())
            .collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = relative.join(entry.file_name());
            hash.update(path.as_os_str().as_encoded_bytes());
            if entry.file_type().unwrap().is_dir() {
                collect(root, &path, hash);
            } else {
                hash.update(fs::read(entry.path()).unwrap());
                hash.update(entry.metadata().unwrap().ino().to_le_bytes());
            }
        }
    }
    let mut hash = Sha256::new();
    collect(root, Path::new(""), &mut hash);
    hex::encode(hash.finalize())
}

#[test]
fn independent_repositories_preserve_selected_dirty_baseline_without_executing_scripts() {
    let temporary = tempfile::tempdir().unwrap();
    let source = temporary.path().join("source");
    let repository = fixture(&source);
    let marker = temporary.path().join("script-ran");
    let trap = format!("#!/bin/sh\n: > '{}'\nexit 97\n", marker.display());
    let trap_path = temporary.path().join("trap.sh");
    fs::write(&trap_path, trap.as_bytes()).unwrap();
    fs::set_permissions(&trap_path, fs::Permissions::from_mode(0o700)).unwrap();
    let mut config = repository.config().unwrap();
    for name in [
        "core.fsmonitor",
        "filter.trap.clean",
        "filter.trap.smudge",
        "diff.trap.textconv",
        "credential.helper",
    ] {
        config.set_str(name, trap_path.to_str().unwrap()).unwrap();
    }
    config.set_bool("filter.trap.required", true).unwrap();
    let hooks = repository.path().join("hooks");
    fs::create_dir_all(&hooks).unwrap();
    for name in [
        "pre-commit",
        "post-checkout",
        "post-commit",
        "reference-transaction",
    ] {
        fs::write(hooks.join(name), trap.as_bytes()).unwrap();
        fs::set_permissions(hooks.join(name), fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::write(source.join("tracked.txt"), b"selected dirty\n").unwrap();
    fs::write(source.join("new.txt"), b"selected untracked\n").unwrap();
    fs::write(source.join("omit.txt"), b"unselected dirty\n").unwrap();
    fs::remove_file(source.join("remove.txt")).unwrap();
    let before = tree_digest(&source);
    let snapshot = capture(
        &source,
        &["tracked.txt".into(), "new.txt".into(), "remove.txt".into()],
        SnapshotLimits::default(),
    )
    .unwrap();
    let first = materialize(&snapshot, &temporary.path().join("builder-one")).unwrap();
    let second = materialize(&snapshot, &temporary.path().join("builder-two")).unwrap();
    assert_eq!(first.baseline_commit, second.baseline_commit);
    assert_eq!(first.baseline_tree, second.baseline_tree);
    for managed in [&first, &second] {
        assert_eq!(
            fs::read(managed.root.join("tracked.txt")).unwrap(),
            b"selected dirty\n"
        );
        assert_eq!(
            fs::read(managed.root.join("new.txt")).unwrap(),
            b"selected untracked\n"
        );
        assert_eq!(
            fs::read(managed.root.join("omit.txt")).unwrap(),
            b"original\n"
        );
        assert!(!managed.root.join("remove.txt").exists());
        assert!(managed.root.join(".git").is_dir());
        assert!(!managed.root.join(".git/objects/info/alternates").exists());
        let repo = Repository::open(&managed.root).unwrap();
        assert_eq!(
            repo.head()
                .unwrap()
                .peel_to_commit()
                .unwrap()
                .parent_count(),
            0
        );
        assert_eq!(
            repo.index().unwrap().write_tree().unwrap().to_string(),
            managed.baseline_tree
        );
        assert!(repo.remotes().unwrap().is_empty());
        assert_eq!(
            repo.config().unwrap().get_string("core.hooksPath").unwrap(),
            ".git/disabled-hooks"
        );
        fn check_files(path: &Path, other: &Path) {
            for entry in fs::read_dir(path).unwrap() {
                let entry = entry.unwrap();
                let other = other.join(entry.file_name());
                if entry.file_type().unwrap().is_dir() {
                    check_files(&entry.path(), &other);
                } else {
                    assert_eq!(entry.metadata().unwrap().nlink(), 1);
                    if let Ok(metadata) = fs::metadata(&other) {
                        assert_ne!(
                            safe_fs::identity(&entry.metadata().unwrap()),
                            safe_fs::identity(&metadata)
                        );
                    }
                }
            }
        }
        check_files(
            &managed.root.join(".git/objects"),
            &source.join(".git/objects"),
        );
    }
    assert_ne!(
        fs::metadata(first.root.join("tracked.txt")).unwrap().ino(),
        fs::metadata(second.root.join("tracked.txt")).unwrap().ino()
    );
    assert!(!marker.exists());
    assert_eq!(before, tree_digest(&source));
    assert!(snapshot.verify_source().unwrap().is_clean());
}

#[test]
fn dirty_drift_and_replaced_source_roots_are_detected() {
    let temporary = tempfile::tempdir().unwrap();
    let source = temporary.path().join("source");
    fixture(&source);
    let snapshot = capture(&source, &[], SnapshotLimits::default()).unwrap();
    fs::write(source.join("omit.txt"), "new external edit").unwrap();
    assert_eq!(
        snapshot.verify_source().unwrap().changed_paths,
        vec!["omit.txt"]
    );
    fs::rename(&source, temporary.path().join("previous-source")).unwrap();
    fs::create_dir(&source).unwrap();
    assert!(snapshot.verify_source().unwrap().root_replaced);
}

#[test]
fn traversal_symlinks_and_existing_destinations_fail_without_external_writes() {
    let temporary = tempfile::tempdir().unwrap();
    let source = temporary.path().join("source");
    fixture(&source);
    let outside = temporary.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret.txt"), "outside fixture").unwrap();
    symlink(&outside, source.join("linked")).unwrap();
    symlink(outside.join("secret.txt"), source.join("link.txt")).unwrap();
    for path in [
        "../outside/secret.txt",
        "/tmp/arbitrary",
        "linked/secret.txt",
        "link.txt",
        ".git/config",
        ".GIT/config",
        "a/../b",
        "a//b",
    ] {
        assert!(
            capture(&source, &[path.into()], SnapshotLimits::default()).is_err(),
            "accepted {path}"
        );
    }
    let snapshot = capture(&source, &[], SnapshotLimits::default()).unwrap();
    let destination = temporary.path().join("builder");
    symlink(&outside, &destination).unwrap();
    assert!(matches!(
        materialize(&snapshot, &destination),
        Err(Error::DestinationExists)
    ));
    assert_eq!(
        fs::read_to_string(outside.join("secret.txt")).unwrap(),
        "outside fixture"
    );
    assert!(!outside.join(".git").exists());
    let parent_alias = temporary.path().join("parent-alias");
    symlink(&outside, &parent_alias).unwrap();
    assert!(materialize(&snapshot, &parent_alias.join("builder")).is_err());
}

#[test]
fn untrusted_snapshot_paths_and_content_are_validated_before_publication() {
    let temporary = tempfile::tempdir().unwrap();
    let source = temporary.path().join("source");
    fixture(&source);
    let mut snapshot = capture(&source, &[], SnapshotLimits::default()).unwrap();
    snapshot.entries[0].data.push(1);
    assert!(matches!(
        materialize(&snapshot, &temporary.path().join("bad")),
        Err(Error::Integrity)
    ));
    snapshot.entries[0].path = "../escape".into();
    snapshot.id = content_id(&snapshot.source_head, &snapshot.entries).unwrap();
    assert!(materialize(&snapshot, &temporary.path().join("bad")).is_err());
    assert!(!temporary.path().join("escape").exists());
    assert!(!temporary.path().join("bad").exists());
}

#[test]
fn tracked_symlinks_and_size_limit_overflow_are_rejected() {
    let temporary = tempfile::tempdir().unwrap();
    let source = temporary.path().join("source");
    let repository = fixture(&source);
    let mut tree = repository.treebuilder(None).unwrap();
    tree.insert("link", repository.blob(b"../outside").unwrap(), 0o120000)
        .unwrap();
    let tree = repository.find_tree(tree.write().unwrap()).unwrap();
    let signature = Signature::new("fixture", "fixture@invalid", &git2::Time::new(0, 0)).unwrap();
    let parent = repository.head().unwrap().peel_to_commit().unwrap();
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "symlink",
            &tree,
            &[&parent],
        )
        .unwrap();
    assert!(matches!(
        capture(&source, &[], SnapshotLimits::default()),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(
        capture(
            &source,
            &[],
            SnapshotLimits {
                max_file_bytes: u64::MAX,
                ..SnapshotLimits::default()
            }
        ),
        Err(Error::SizeLimit)
    ));
}

#[test]
fn unborn_repository_and_selected_executable_file_are_supported() {
    let temporary = tempfile::tempdir().unwrap();
    let source = temporary.path().join("source");
    fs::create_dir(&source).unwrap();
    Repository::init(&source).unwrap();
    fs::write(source.join("script.sh"), "#!/bin/sh\nexit 97\n").unwrap();
    fs::set_permissions(source.join("script.sh"), fs::Permissions::from_mode(0o700)).unwrap();
    let snapshot = capture(&source, &["script.sh".into()], SnapshotLimits::default()).unwrap();
    assert!(snapshot.source_head().is_none());
    let managed = materialize(&snapshot, &temporary.path().join("builder")).unwrap();
    assert_eq!(
        fs::metadata(managed.root.join("script.sh")).unwrap().mode() & 0o111,
        0o100
    );
}

#[test]
fn streaming_snapshot_hash_preserves_existing_baseline_ids() {
    let temporary = tempfile::tempdir().unwrap();
    let source = temporary.path().join("source");
    fixture(&source);
    let snapshot = capture(&source, &[], SnapshotLimits::default()).unwrap();
    let original = hex::encode(Sha256::digest(
        serde_json::to_vec(&(1, &snapshot.source_head, &snapshot.entries)).unwrap(),
    ));
    assert_eq!(snapshot.id(), original);
    assert!(matches!(
        capture(
            &source,
            &["a".into(), "b".into()],
            SnapshotLimits {
                max_files: 1,
                ..Default::default()
            }
        ),
        Err(Error::SizeLimit)
    ));
}
