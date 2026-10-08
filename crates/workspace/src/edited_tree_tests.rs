use super::*;
use std::os::{fd::AsFd, unix::fs::symlink};

struct Fixture {
    _temporary: tempfile::TempDir,
    snapshot: Snapshot,
    baseline: ManagedRepository,
    held: File,
}
impl Fixture {
    fn new() -> Self {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("source");
        fs::create_dir(&source).unwrap();
        let repository = Repository::init(&source).unwrap();
        let entries = [
            ("tracked.txt", b"original\n".as_slice()),
            ("remove.txt", b"remove\n".as_slice()),
            ("nested/file.txt", b"nested\n".as_slice()),
        ]
        .into_iter()
        .map(|(path, data)| {
            fs::create_dir_all(source.join(path).parent().unwrap()).unwrap();
            fs::write(source.join(path), data).unwrap();
            Entry {
                path: path.into(),
                executable: false,
                data: data.to_vec(),
            }
        })
        .collect::<Vec<_>>();
        let tree_id = build_tree(&repository, &entries, "").unwrap();
        let tree = repository.find_tree(tree_id).unwrap();
        let signature =
            Signature::new("fixture", "fixture@invalid", &git2::Time::new(0, 0)).unwrap();
        repository
            .commit(Some("HEAD"), &signature, &signature, "baseline", &tree, &[])
            .unwrap();
        let mut index = repository.index().unwrap();
        index.read_tree(&tree).unwrap();
        index.write().unwrap();
        let snapshot = capture(&source, &[], SnapshotLimits::default()).unwrap();
        let baseline = materialize(&snapshot, &temporary.path().join("managed")).unwrap();
        let held = File::open(&baseline.root).unwrap();
        Self {
            _temporary: temporary,
            snapshot,
            baseline,
            held,
        }
    }
    fn observe(&self) -> Result<EditedTreeObservation> {
        observe_edited_tree(
            &self.snapshot,
            &self.baseline,
            self.held.as_fd(),
            EditedTreeLimits::default(),
        )
    }
    fn repository(&self) -> Repository {
        Repository::open(&self.baseline.root).unwrap()
    }
    fn write(&self, path: &str, bytes: &[u8]) {
        fs::write(self.baseline.root.join(path), bytes).unwrap();
    }
    fn stage(&self, path: &str, bytes: &[u8], executable: bool) {
        let repository = self.repository();
        let mut index = repository.index().unwrap();
        let mut entry = index.get_path(Path::new(path), 0).unwrap();
        entry.id = repository.blob(bytes).unwrap();
        entry.mode = if executable { 0o100755 } else { 0o100644 };
        entry.file_size = bytes.len() as u32;
        index.add(&entry).unwrap();
        index.write().unwrap();
    }
}

fn path<'a>(observation: &'a EditedTreeObservation, name: &str) -> &'a ObservedPath {
    observation
        .record()
        .paths
        .iter()
        .find(|p| p.path == name)
        .unwrap()
}

fn physical_digest(root: &Path) -> String {
    fn walk(root: &Path, relative: &Path, digest: &mut Sha256) {
        let mut entries = fs::read_dir(root.join(relative))
            .unwrap()
            .map(|e| e.unwrap())
            .collect::<Vec<_>>();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = relative.join(entry.file_name());
            let metadata = entry.metadata().unwrap();
            digest.update(path.as_os_str().as_encoded_bytes());
            digest.update(metadata.ino().to_le_bytes());
            digest.update(metadata.mode().to_le_bytes());
            if metadata.is_dir() {
                walk(root, &path, digest);
            } else {
                digest.update(fs::read(entry.path()).unwrap());
            }
        }
    }
    let mut digest = Sha256::new();
    walk(root, Path::new(""), &mut digest);
    hex::encode(digest.finalize())
}

// Produces Git's real v2 index wire format, including conflict stages and a
// checksum, without asking a Git process to resolve conflicts or touch files.
fn index_bytes(entries: &[(&str, u8, git2::Oid)], extension: Option<([u8; 4], &[u8])>) -> Vec<u8> {
    let mut bytes = b"DIRC".to_vec();
    bytes.extend(2u32.to_be_bytes());
    bytes.extend((entries.len() as u32).to_be_bytes());
    for (path, stage, oid) in entries {
        let start = bytes.len();
        bytes.resize(start + 62, 0);
        bytes[start + 24..start + 28].copy_from_slice(&0o100644u32.to_be_bytes());
        bytes[start + 40..start + 60].copy_from_slice(oid.as_bytes());
        let flags = (u16::from(*stage) << 12) | path.len() as u16;
        bytes[start + 60..start + 62].copy_from_slice(&flags.to_be_bytes());
        bytes.extend(path.as_bytes());
        bytes.push(0);
        while !(bytes.len() - start).is_multiple_of(8) {
            bytes.push(0);
        }
    }
    if let Some((name, body)) = extension {
        bytes.extend(name);
        bytes.extend((body.len() as u32).to_be_bytes());
        bytes.extend(body);
    }
    let checksum = sha1::Sha1::digest(&bytes);
    bytes.extend(checksum);
    bytes
}

#[test]
fn unchanged_observations_are_stable_and_preserve_pristine_reopen() {
    let fixture = Fixture::new();
    let before = physical_digest(&fixture.baseline.root);
    let first = fixture.observe().unwrap();
    let second = fixture.observe().unwrap();
    assert_eq!(first.digest(), second.digest());
    assert_eq!(first.record().working_file_count, 3);
    assert_eq!(first.record().working_raw_bytes, 23);
    assert!(!first.record().head_changed);
    assert!(!first.record().index_has_conflicts);
    assert!(first
        .record()
        .paths
        .iter()
        .all(|p| p.staged == PathChange::Unchanged
            && p.unstaged == PathChange::Unchanged
            && !p.baseline_changed));
    reopen_baseline(&fixture.snapshot, &fixture.baseline.root).unwrap();
    assert_eq!(before, physical_digest(&fixture.baseline.root));
    let serialized = serde_json::to_string(&first).unwrap();
    assert!(!serialized.contains("original\\n"));
    assert_eq!(first.digest(), json_hash(first.record()).unwrap());
}

#[test]
fn staged_unstaged_deleted_untracked_and_executable_edits_remain_untouched() {
    let fixture = Fixture::new();
    fixture.stage("tracked.txt", b"staged\n", false);
    fixture.write("tracked.txt", b"working after stage\n");
    fs::remove_file(fixture.baseline.root.join("remove.txt")).unwrap();
    fixture.write("new.bin", &[0, 255, 12, 0]);
    fs::set_permissions(
        fixture.baseline.root.join("nested/file.txt"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    let before = physical_digest(&fixture.baseline.root);
    let observation = fixture.observe().unwrap();
    let tracked = path(&observation, "tracked.txt");
    assert_eq!(tracked.staged, PathChange::Modified);
    assert_eq!(tracked.unstaged, PathChange::Modified);
    assert_ne!(
        tracked.baseline,
        tracked.head.as_ref().map(|_| tracked.index[0].file.clone())
    );
    assert_eq!(
        path(&observation, "remove.txt").unstaged,
        PathChange::Deleted
    );
    assert!(path(&observation, "new.bin").untracked);
    assert_eq!(
        path(&observation, "new.bin")
            .working
            .as_ref()
            .unwrap()
            .bytes,
        4
    );
    assert_eq!(
        path(&observation, "nested/file.txt").unstaged,
        PathChange::Modified
    );
    assert!(reopen_baseline(&fixture.snapshot, &fixture.baseline.root).is_err());
    assert_eq!(before, physical_digest(&fixture.baseline.root));
}

#[test]
fn changed_detached_head_is_reported_with_original_baseline_provenance() {
    let fixture = Fixture::new();
    let repository = fixture.repository();
    let entries = vec![Entry {
        path: "committed.txt".into(),
        executable: false,
        data: b"new commit\n".to_vec(),
    }];
    let tree_id = build_tree(&repository, &entries, "").unwrap();
    let tree = repository.find_tree(tree_id).unwrap();
    let parent = repository
        .find_commit(git2::Oid::from_str(&fixture.baseline.baseline_commit).unwrap())
        .unwrap();
    let signature = Signature::new("fixture", "fixture@invalid", &git2::Time::new(1, 0)).unwrap();
    let commit = repository
        .commit(None, &signature, &signature, "changed", &tree, &[&parent])
        .unwrap();
    repository.set_head_detached(commit).unwrap();
    let before = physical_digest(&fixture.baseline.root);
    let observation = fixture.observe().unwrap();
    assert!(observation.record().head_changed);
    assert_eq!(
        observation.record().head.commit.as_deref(),
        Some(commit.to_string().as_str())
    );
    assert_eq!(observation.record().head.symbolic_ref, None);
    assert_eq!(
        observation.record().baseline_commit,
        fixture.baseline.baseline_commit
    );
    assert_eq!(
        path(&observation, "committed.txt").staged,
        PathChange::Deleted
    );
    assert_eq!(path(&observation, "tracked.txt").staged, PathChange::Added);
    assert_eq!(before, physical_digest(&fixture.baseline.root));
}

#[test]
fn conflict_stages_and_unborn_head_are_observed_without_resolution() {
    let fixture = Fixture::new();
    let repository = fixture.repository();
    let base = repository.blob(b"base\n").unwrap();
    let ours = repository.blob(b"ours\n").unwrap();
    let theirs = repository.blob(b"theirs\n").unwrap();
    fixture.write(
        ".git/index",
        &index_bytes(
            &[
                ("tracked.txt", 1, base),
                ("tracked.txt", 2, ours),
                ("tracked.txt", 3, theirs),
            ],
            None,
        ),
    );
    fixture.write(".git/HEAD", b"ref: refs/heads/new-branch\n");
    let before = physical_digest(&fixture.baseline.root);
    let observation = fixture.observe().unwrap();
    assert_eq!(observation.record().head.commit, None);
    assert!(observation.record().head_changed);
    assert!(observation.record().index_has_conflicts);
    let tracked = path(&observation, "tracked.txt");
    assert!(tracked.conflicted);
    assert_eq!(tracked.staged, PathChange::Conflicted);
    assert_eq!(tracked.unstaged, PathChange::Conflicted);
    assert_eq!(
        tracked.index.iter().map(|e| e.stage).collect::<Vec<_>>(),
        [1, 2, 3]
    );
    assert_eq!(before, physical_digest(&fixture.baseline.root));
}

#[test]
fn staged_deletion_and_recreated_working_file_are_distinct() {
    let fixture = Fixture::new();
    let repository = fixture.repository();
    let mut index = repository.index().unwrap();
    index.remove_path(Path::new("tracked.txt")).unwrap();
    index.write().unwrap();
    fixture.write("tracked.txt", b"recreated\n");
    let observation = fixture.observe().unwrap();
    let tracked = path(&observation, "tracked.txt");
    assert_eq!(tracked.staged, PathChange::Deleted);
    assert_eq!(tracked.unstaged, PathChange::Added);
    assert!(tracked.untracked);
}

#[test]
fn hooks_filters_and_attributes_are_data_and_never_executed() {
    let fixture = Fixture::new();
    let marker = fixture._temporary.path().join("executed");
    let script = format!("#!/bin/sh\n: > '{}'\nexit 97\n", marker.display());
    let hook = fixture.baseline.root.join(".git/hooks/post-checkout");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, &script).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o700)).unwrap();
    let config = fixture.baseline.root.join(".git/config");
    let mut config_bytes = fs::read_to_string(&config).unwrap();
    config_bytes.push_str(&format!(
        "\n[filter \"trap\"]\n clean = {}\n smudge = {}\n required = true\n",
        hook.display(),
        hook.display()
    ));
    fs::write(config, config_bytes).unwrap();
    fixture.write(".gitattributes", b"*.txt filter=trap\n");
    fixture.write("tracked.txt", b"dirty\n");
    let before = physical_digest(&fixture.baseline.root);
    fixture.observe().unwrap();
    assert!(!marker.exists());
    assert_eq!(before, physical_digest(&fixture.baseline.root));
}

#[test]
fn held_root_replacement_and_in_pass_drift_fail_closed_without_reset() {
    let fixture = Fixture::new();
    let result = observe_inner(
        &fixture.snapshot,
        &fixture.baseline,
        fixture.held.as_fd(),
        EditedTreeLimits::default(),
        &mut || fixture.write("tracked.txt", b"concurrent edit\n"),
    );
    assert!(matches!(result, Err(Error::SourceChanged)));
    assert_eq!(
        fs::read(fixture.baseline.root.join("tracked.txt")).unwrap(),
        b"concurrent edit\n"
    );
    let moved = fixture._temporary.path().join("old-managed");
    fs::rename(&fixture.baseline.root, &moved).unwrap();
    materialize(&fixture.snapshot, &fixture.baseline.root).unwrap();
    assert!(matches!(fixture.observe(), Err(Error::SourceChanged)));
    assert_eq!(
        fs::read(moved.join("tracked.txt")).unwrap(),
        b"concurrent edit\n"
    );
}

#[test]
fn unsafe_links_git_redirects_and_corrupt_baseline_are_rejected() {
    for bad in [
        "symlink",
        "hardlink",
        "alternates",
        "include",
        "extra-ref",
        "baseline",
    ] {
        let fixture = Fixture::new();
        let outside = fixture._temporary.path().join("outside");
        fs::write(&outside, b"outside unchanged").unwrap();
        match bad {
            "symlink" => symlink(&outside, fixture.baseline.root.join("redirect")).unwrap(),
            "hardlink" => fs::hard_link(&outside, fixture.baseline.root.join("redirect")).unwrap(),
            "alternates" => {
                fs::create_dir_all(fixture.baseline.root.join(".git/objects/info")).unwrap();
                fixture.write(
                    ".git/objects/info/alternates",
                    outside.to_str().unwrap().as_bytes(),
                );
            }
            "include" => {
                let config = fixture.baseline.root.join(".git/config");
                let mut text = fs::read_to_string(&config).unwrap();
                text.push_str("\n[includeIf.foo]\n path = /not/read\n");
                fs::write(config, text).unwrap();
            }
            "extra-ref" => {
                fs::create_dir_all(fixture.baseline.root.join(".git/refs/tags")).unwrap();
                fixture.write(
                    ".git/refs/tags/tag",
                    fixture.baseline.baseline_commit.as_bytes(),
                );
            }
            "baseline" => fixture.write(".git/codeswitch-baseline.json", b"{}"),
            _ => unreachable!(),
        }
        assert!(fixture.observe().is_err(), "accepted {bad}");
        assert_eq!(fs::read(&outside).unwrap(), b"outside unchanged");
    }
}

#[test]
fn corrupted_or_unsupported_index_cannot_be_misreported_as_clean() {
    for bad in ["checksum", "v4", "split", "unsafe-path", "prefix-collision"] {
        let fixture = Fixture::new();
        let oid = fixture.repository().blob(b"blob\n").unwrap();
        let mut bytes = match bad {
            "split" => index_bytes(&[("tracked.txt", 0, oid)], Some((*b"link", &[0; 20]))),
            "unsafe-path" => index_bytes(&[("../escape", 0, oid)], None),
            "prefix-collision" => index_bytes(&[("a", 0, oid), ("a/b", 0, oid)], None),
            _ => index_bytes(&[("tracked.txt", 0, oid)], None),
        };
        if bad == "checksum" {
            bytes[13] ^= 1;
        }
        if bad == "v4" {
            bytes[4..8].copy_from_slice(&4u32.to_be_bytes());
            let end = bytes.len() - 20;
            let sum = sha1::Sha1::digest(&bytes[..end]);
            bytes[end..].copy_from_slice(&sum);
        }
        fixture.write(".git/index", &bytes);
        assert!(fixture.observe().is_err(), "accepted {bad}");
    }
}

#[test]
fn observation_bounds_include_untracked_bytes_index_and_metadata() {
    let fixture = Fixture::new();
    fixture.write("large.bin", &[1; 64]);
    let defaults = EditedTreeLimits::default();
    for limits in [
        EditedTreeLimits {
            max_files: 3,
            ..defaults
        },
        EditedTreeLimits {
            max_file_bytes: 32,
            ..defaults
        },
        EditedTreeLimits {
            max_total_bytes: 32,
            ..defaults
        },
        EditedTreeLimits {
            max_index_bytes: 32,
            ..defaults
        },
        EditedTreeLimits {
            max_git_bytes: 32,
            ..defaults
        },
        EditedTreeLimits {
            max_files: defaults.max_files + 1,
            ..defaults
        },
    ] {
        assert!(matches!(
            observe_edited_tree(
                &fixture.snapshot,
                &fixture.baseline,
                fixture.held.as_fd(),
                limits
            ),
            Err(Error::SizeLimit)
        ));
    }
}

#[test]
fn output_preliminary_observation_preserves_bytes_and_cancels_between_passes() {
    let f = Fixture::new();
    let stop = crate::VolumeCancellation::default();
    let regular = f.observe().unwrap();
    let output = observe_worker_output_tree(
        &f.snapshot,
        &f.baseline,
        f.held.as_fd(),
        EditedTreeLimits::default(),
        &stop,
    )
    .unwrap();
    assert_eq!(regular, output);
    let before = physical_digest(&f.baseline.root);
    let mut retained = None;
    let result = observe_collect(
        &f.snapshot,
        &f.baseline,
        f.held.as_fd(),
        EditedTreeLimits::default(),
        &mut || stop.cancel(),
        &mut retained,
        Some(&stop),
    );
    assert!(matches!(
        result,
        Err(Error::HelperInterrupted(
            crate::HelperInterruption::Cancelled
        ))
    ));
    assert!(retained.is_none());
    assert_eq!(before, physical_digest(&f.baseline.root));
}

#[test]
fn output_preliminary_layout_rejects_unsafe_metadata_before_object_reads() {
    for path in [
        "objects/pack/pack-invalid.pack",
        "objects/Pack/pack-invalid.pack",
        "objects/info/Alternates",
    ] {
        let f = Fixture::new();
        let at = f.baseline.root.join(".git").join(path);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(
            &at,
            b"invalid packed bytes or external redirect must never be opened",
        )
        .unwrap();
        let before = physical_digest(&f.baseline.root);
        assert!(matches!(
            observe_worker_output_tree(
                &f.snapshot,
                &f.baseline,
                f.held.as_fd(),
                EditedTreeLimits::default(),
                &crate::VolumeCancellation::default()
            ),
            Err(Error::Unsupported(_))
        ));
        assert_eq!(before, physical_digest(&f.baseline.root));
    }
}
