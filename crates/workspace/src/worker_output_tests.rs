use super::*;
use std::os::{
    fd::AsFd,
    unix::fs::{symlink, MetadataExt},
};

struct Fixture {
    temporary: tempfile::TempDir,
    baseline: Snapshot,
    managed: ManagedRepository,
    held: File,
}
impl Fixture {
    fn new() -> Self {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("source");
        fs::create_dir(&source).unwrap();
        let repo = Repository::init(&source).unwrap();
        let entries = [
            ("kept.txt", b"original\n".as_slice()),
            ("removed.txt", b"removed\n".as_slice()),
        ]
        .into_iter()
        .map(|(path, data)| {
            fs::write(source.join(path), data).unwrap();
            Entry {
                path: path.into(),
                executable: false,
                data: data.to_vec(),
            }
        })
        .collect::<Vec<_>>();
        let tree_id = build_tree(&repo, &entries, "").unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let signature =
            Signature::new("fixture", "fixture@invalid", &git2::Time::new(0, 0)).unwrap();
        repo.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
            .unwrap();
        let mut index = repo.index().unwrap();
        index.read_tree(&tree).unwrap();
        index.write().unwrap();
        let baseline = capture(&source, &[], SnapshotLimits::default()).unwrap();
        let managed = materialize(&baseline, &temporary.path().join("managed")).unwrap();
        let held = File::open(&managed.root).unwrap();
        Self {
            temporary,
            baseline,
            managed,
            held,
        }
    }
    fn write(&self, path: &str, data: &[u8]) {
        let path = self.managed.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
    fn observe(&self) -> EditedTreeObservation {
        observe_edited_tree(
            &self.baseline,
            &self.managed,
            self.held.as_fd(),
            EditedTreeLimits::default(),
        )
        .unwrap()
    }
    fn output(&self, expected: &EditedTreeObservation) -> Result<CapturedWorkerOutput> {
        capture_worker_output(
            &self.baseline,
            &self.managed,
            self.held.as_fd(),
            expected,
            EditedTreeLimits::default(),
            &crate::VolumeCancellation::default(),
        )
    }
    fn during(
        &self,
        expected: &EditedTreeObservation,
        mut change: impl FnMut(),
    ) -> Result<CapturedWorkerOutput> {
        capture_inner(
            &self.baseline,
            &self.managed,
            self.held.as_fd(),
            expected,
            EditedTreeLimits::default(),
            &mut change,
            &crate::VolumeCancellation::default(),
        )
    }
    fn stage(&self, data: &[u8]) {
        let repo = Repository::open(&self.managed.root).unwrap();
        let mut index = repo.index().unwrap();
        let mut entry = index.get_path(Path::new("kept.txt"), 0).unwrap();
        entry.id = repo.blob(data).unwrap();
        entry.file_size = data.len() as u32;
        index.add(&entry).unwrap();
        index.write().unwrap();
    }
}

fn archive(output: &CapturedWorkerOutput) -> Vec<u8> {
    let mut bytes = Vec::new();
    output.snapshot().write_archive(&mut bytes).unwrap();
    bytes
}
fn physical_digest(root: &Path) -> Vec<(PathBuf, u64, u32, Vec<u8>)> {
    fn walk(root: &Path, at: &Path, values: &mut Vec<(PathBuf, u64, u32, Vec<u8>)>) {
        let mut entries = fs::read_dir(at)
            .unwrap()
            .map(|e| e.unwrap())
            .collect::<Vec<_>>();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let m = fs::symlink_metadata(&path).unwrap();
            values.push((
                path.strip_prefix(root).unwrap().into(),
                m.ino(),
                m.mode(),
                if m.is_file() {
                    fs::read(&path).unwrap()
                } else {
                    vec![]
                },
            ));
            if m.is_dir() {
                walk(root, &path, values);
            }
        }
    }
    let mut result = vec![];
    walk(root, root, &mut result);
    result
}

#[test]
fn exact_working_bytes_modes_untracked_ignored_and_deletions_roundtrip_without_source_writes() {
    let f = Fixture::new();
    f.stage(b"staged version\n");
    f.write("kept.txt", b"unstaged version\n");
    fs::remove_file(f.managed.root.join("removed.txt")).unwrap();
    f.write(".gitignore", b"ignored.bin\n");
    f.write("ignored.bin", &[0, 255, 128, 10]);
    f.write("new/script.sh", b"#!/bin/sh\nexit 0\n");
    fs::set_permissions(
        f.managed.root.join("new/script.sh"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    let expected = f.observe();
    let before = physical_digest(&f.managed.root);
    let output = f.output(&expected).unwrap();
    assert_eq!(output.observation(), &expected);
    assert_eq!(
        output.working_tree_digest(),
        expected.record().working_tree_digest
    );
    assert_eq!(before, physical_digest(&f.managed.root));
    let bytes = archive(&output);
    let decoded = Snapshot::read_archive(&mut bytes.as_slice(), SnapshotLimits::default()).unwrap();
    assert_eq!(decoded.entries, output.snapshot().entries);
    assert_eq!(decoded.entries.len(), 4);
    assert!(decoded.entries.iter().all(|e| !e.path.starts_with(".git/")));
    assert!(!decoded.entries.iter().any(|e| e.path == "removed.txt"));
    assert_eq!(
        decoded
            .entries
            .iter()
            .find(|e| e.path == "kept.txt")
            .unwrap()
            .data,
        b"unstaged version\n"
    );
    assert_eq!(
        decoded
            .entries
            .iter()
            .find(|e| e.path == "ignored.bin")
            .unwrap()
            .data,
        [0, 255, 128, 10]
    );
    assert!(
        decoded
            .entries
            .iter()
            .find(|e| e.path == "new/script.sh")
            .unwrap()
            .executable
    );
    let copy = materialize(&decoded, &f.temporary.path().join("archive-copy")).unwrap();
    assert_eq!(
        fs::read(copy.root.join("kept.txt")).unwrap(),
        b"unstaged version\n"
    );
    assert!(!copy.root.join("removed.txt").exists());
    assert_ne!(
        fs::metadata(copy.root.join("new/script.sh"))
            .unwrap()
            .mode()
            & 0o111,
        0
    );
    assert_eq!(before, physical_digest(&f.managed.root));
}

#[test]
fn archive_stays_immutable_after_later_edits_and_original_observation_cannot_recapture() {
    let f = Fixture::new();
    let expected = f.observe();
    let output = f.output(&expected).unwrap();
    let before = archive(&output);
    f.write("kept.txt", b"later external edit\n");
    assert_eq!(before, archive(&output));
    assert!(matches!(f.output(&expected), Err(Error::SourceChanged)));
    let fresh = f.observe();
    let next = f.output(&fresh).unwrap();
    assert_ne!(output.working_tree_digest(), next.working_tree_digest());
    assert_ne!(output.snapshot().id(), next.snapshot().id());
}

#[test]
fn all_working_files_deleted_is_an_exact_empty_tree_not_head_fallback() {
    let f = Fixture::new();
    for name in ["kept.txt", "removed.txt"] {
        fs::remove_file(f.managed.root.join(name)).unwrap();
    }
    let output = f.output(&f.observe()).unwrap();
    assert_eq!(output.snapshot().file_count(), 0);
    assert_eq!(output.snapshot().total_bytes(), 0);
    assert_eq!(
        output.snapshot().selected_paths(),
        ["kept.txt", "removed.txt"]
    );
    assert!(output.snapshot().observed.values().all(Option::is_none));
    assert_eq!(
        Snapshot::read_archive(&mut archive(&output).as_slice(), SnapshotLimits::default())
            .unwrap()
            .file_count(),
        0
    );
}

#[test]
fn expected_observation_is_bound_to_entire_repository_identity_not_only_file_tree() {
    let first = Fixture::new();
    let second = Fixture::new();
    let expected = first.observe();
    assert_eq!(
        expected.record().working_tree_digest,
        second.observe().record().working_tree_digest
    );
    assert!(second.output(&expected).is_err());
    assert!(capture_worker_output(
        &first.baseline,
        &first.managed,
        second.held.as_fd(),
        &expected,
        EditedTreeLimits::default(),
        &crate::VolumeCancellation::default(),
    )
    .is_err());
}

#[test]
fn replacing_root_path_or_git_identity_cannot_rebind_a_retained_observation() {
    for replace_git in [false, true] {
        let f = Fixture::new();
        let expected = f.observe();
        if replace_git {
            fs::rename(
                f.managed.root.join(".git"),
                f.managed.root.join("saved-git"),
            )
            .unwrap();
            fs::create_dir(f.managed.root.join(".git")).unwrap();
        } else {
            fs::rename(&f.managed.root, f.temporary.path().join("old-managed")).unwrap();
            fs::create_dir(&f.managed.root).unwrap();
        }
        assert!(f.output(&expected).is_err());
    }
}

#[test]
fn working_content_membership_and_mode_drift_between_passes_discard_all_output() {
    for case in 0..4 {
        let f = Fixture::new();
        let expected = f.observe();
        let result = f.during(&expected, || match case {
            0 => f.write("kept.txt", b"changed inside capture"),
            1 => f.write("new.txt", b"new inside capture"),
            2 => fs::remove_file(f.managed.root.join("removed.txt")).unwrap(),
            _ => fs::set_permissions(
                f.managed.root.join("kept.txt"),
                fs::Permissions::from_mode(0o700),
            )
            .unwrap(),
        });
        assert!(matches!(result, Err(Error::SourceChanged)), "case {case}");
    }
}

#[test]
fn head_index_metadata_and_root_drift_between_passes_discard_all_output() {
    for case in 0..4 {
        let f = Fixture::new();
        let expected = f.observe();
        let result = f.during(&expected, || match case {
            0 => f.write(".git/HEAD", b"ref: refs/heads/unborn\n"),
            1 => f.stage(b"changed index"),
            2 => f.write(".git/description", b"changed metadata"),
            _ => {
                fs::rename(&f.managed.root, f.temporary.path().join("moved")).unwrap();
                fs::create_dir(&f.managed.root).unwrap();
            }
        });
        assert!(result.is_err(), "case {case}");
    }
}

#[test]
fn changed_head_is_provenance_while_archive_contains_current_working_bytes() {
    let f = Fixture::new();
    f.write(".git/HEAD", b"ref: refs/heads/unborn\n");
    f.write("kept.txt", b"working without a HEAD commit");
    let expected = f.observe();
    assert!(expected.record().head_changed);
    let output = f.output(&expected).unwrap();
    assert_eq!(output.snapshot().source_head(), None);
    assert_eq!(
        output
            .snapshot()
            .entries
            .iter()
            .find(|e| e.path == "kept.txt")
            .unwrap()
            .data,
        b"working without a HEAD commit"
    );
    assert!(output
        .snapshot()
        .entries
        .iter()
        .all(|e| !e.path.starts_with(".git/")));
}

#[test]
fn conflicts_remain_observable_but_cannot_be_sealed_as_worker_output() {
    let f = Fixture::new();
    let repo = Repository::open(&f.managed.root).unwrap();
    let oid = repo.blob(b"conflict version").unwrap();
    let mut bytes = b"DIRC".to_vec();
    bytes.extend(2u32.to_be_bytes());
    bytes.extend(3u32.to_be_bytes());
    for stage in 1u16..=3 {
        let start = bytes.len();
        bytes.resize(start + 62, 0);
        bytes[start + 24..start + 28].copy_from_slice(&0o100644u32.to_be_bytes());
        bytes[start + 40..start + 60].copy_from_slice(oid.as_bytes());
        bytes[start + 60..start + 62].copy_from_slice(&((stage << 12) | 8).to_be_bytes());
        bytes.extend(b"kept.txt\0");
        while !(bytes.len() - start).is_multiple_of(8) {
            bytes.push(0);
        }
    }
    bytes.extend(sha1::Sha1::digest(&bytes).to_vec());
    f.write(".git/index", &bytes);
    let expected = f.observe();
    assert!(expected.record().index_has_conflicts);
    assert!(matches!(f.output(&expected), Err(Error::Unsupported(_))));
    assert_eq!(fs::read(f.managed.root.join(".git/index")).unwrap(), bytes);
}

#[test]
fn symlink_hardlink_and_nonregular_entries_never_supply_output_bytes() {
    for case in 0..3 {
        let f = Fixture::new();
        let expected = f.observe();
        let outside = f.temporary.path().join("outside");
        fs::write(&outside, b"outside data").unwrap();
        let target = f.managed.root.join("unsafe");
        match case {
            0 => symlink(&outside, &target).unwrap(),
            1 => fs::hard_link(&outside, &target).unwrap(),
            _ => {
                let name = std::ffi::CString::new(target.as_os_str().as_encoded_bytes()).unwrap();
                assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
            }
        }
        assert!(f.output(&expected).is_err());
        assert_eq!(fs::read(outside).unwrap(), b"outside data");
    }
}

#[test]
fn fixed_caps_cannot_be_raised_and_lower_file_metadata_or_index_caps_fail() {
    let f = Fixture::new();
    let expected = f.observe();
    let cases = [
        EditedTreeLimits {
            max_files: 1,
            ..EditedTreeLimits::default()
        },
        EditedTreeLimits {
            max_file_bytes: 1,
            ..EditedTreeLimits::default()
        },
        EditedTreeLimits {
            max_total_bytes: 1,
            ..EditedTreeLimits::default()
        },
        EditedTreeLimits {
            max_git_file_bytes: 1,
            ..EditedTreeLimits::default()
        },
        EditedTreeLimits {
            max_git_bytes: 1,
            ..EditedTreeLimits::default()
        },
        EditedTreeLimits {
            max_index_bytes: 1,
            ..EditedTreeLimits::default()
        },
        EditedTreeLimits {
            max_files: 50_001,
            ..EditedTreeLimits::default()
        },
        EditedTreeLimits {
            max_file_bytes: 0,
            ..EditedTreeLimits::default()
        },
    ];
    for limits in cases {
        assert!(matches!(
            capture_worker_output(
                &f.baseline,
                &f.managed,
                f.held.as_fd(),
                &expected,
                limits,
                &crate::VolumeCancellation::default()
            ),
            Err(Error::SizeLimit)
        ));
    }
}

#[test]
fn packed_or_case_redirected_git_metadata_is_rejected_before_object_decoding() {
    for path in [
        "objects/pack/pack-fixture.pack",
        "objects/Pack/pack-fixture.pack",
        "objects/info/Alternates",
    ] {
        let f = Fixture::new();
        let expected = f.observe();
        f.write(&format!(".git/{path}"), b"not decoded or followed");
        assert!(matches!(f.output(&expected), Err(Error::Unsupported(_))));
    }
}

#[test]
fn reserved_metadata_spellings_allow_canonical_head_and_reject_case_variants() {
    let fingerprint = FileFingerprint {
        git_object_id: String::new(),
        content_hash: String::new(),
        bytes: 0,
        executable: false,
    };
    for name in ["HEAD", "index", "config", "codeswitch-baseline.json"] {
        let files = BTreeMap::from([(name.to_owned(), fingerprint.clone())]);
        validate_output_metadata(&files).unwrap();
    }
    for name in [
        "head",
        "Head",
        "INDEX",
        "Config",
        "CodeSwitch-Baseline.json",
    ] {
        let files = BTreeMap::from([(name.to_owned(), fingerprint.clone())]);
        assert!(matches!(
            validate_output_metadata(&files),
            Err(Error::Unsupported(_))
        ));
    }
}

#[test]
fn archive_tampering_fails_and_capture_encoding_is_deterministic() {
    let f = Fixture::new();
    let expected = f.observe();
    let first = f.output(&expected).unwrap();
    let second = f.output(&expected).unwrap();
    assert_eq!(archive(&first), archive(&second));
    let cancellation = crate::VolumeCancellation::default();
    assert_eq!(
        first.snapshot().capture_digest().unwrap(),
        first
            .snapshot()
            .capture_digest_cancellable(Some(&cancellation))
            .unwrap()
    );
    cancellation.cancel();
    assert!(matches!(
        first
            .snapshot()
            .capture_digest_cancellable(Some(&cancellation)),
        Err(Error::HelperInterrupted(
            crate::HelperInterruption::Cancelled
        ))
    ));
    let mut damaged = archive(&first);
    *damaged.last_mut().unwrap() ^= 1;
    assert!(Snapshot::read_archive(&mut damaged.as_slice(), SnapshotLimits::default()).is_err());
}

#[test]
fn prestart_cancellation_never_reads_a_removed_source_or_returns_output() {
    let f = Fixture::new();
    let expected = f.observe();
    let cancellation = crate::VolumeCancellation::default();
    cancellation.clone().cancel();
    fs::rename(&f.managed.root, f.temporary.path().join("not-opened")).unwrap();
    let result = capture_worker_output(
        &f.baseline,
        &f.managed,
        f.held.as_fd(),
        &expected,
        EditedTreeLimits::default(),
        &cancellation,
    );
    assert!(matches!(
        result,
        Err(Error::HelperInterrupted(
            crate::HelperInterruption::Cancelled
        ))
    ));
}

#[test]
fn shared_stop_after_first_retained_pass_discards_output_without_source_writes() {
    let f = Fixture::new();
    let expected = f.observe();
    let before = physical_digest(&f.managed.root);
    let cancellation = crate::VolumeCancellation::default();
    let stop = cancellation.clone();
    let mut reached = false;
    let result = capture_inner(
        &f.baseline,
        &f.managed,
        f.held.as_fd(),
        &expected,
        EditedTreeLimits::default(),
        &mut || {
            reached = true;
            stop.cancel();
        },
        &cancellation,
    );
    assert!(reached);
    assert!(matches!(
        result,
        Err(Error::HelperInterrupted(
            crate::HelperInterruption::Cancelled
        ))
    ));
    assert_eq!(before, physical_digest(&f.managed.root));
    // No cancelled token can be reset/reused; a distinct explicit read may use
    // a new token. This pure primitive makes no durable retry-authority claim.
    assert!(f.output(&expected).is_ok());
}

#[test]
fn cancellation_during_archive_chunk_writes_aborts_before_remaining_bytes() {
    let f = Fixture::new();
    f.write("large.bin", &vec![42; 256 * 1024]);
    let output = f.output(&f.observe()).unwrap();
    struct StopWriter {
        stop: crate::VolumeCancellation,
        count: usize,
    }
    impl Write for StopWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.count += bytes.len();
            if bytes.len() == 64 * 1024 {
                self.stop.cancel();
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let cancellation = crate::VolumeCancellation::default();
    let mut writer = StopWriter {
        stop: cancellation.clone(),
        count: 0,
    };
    let result = output
        .snapshot()
        .write_archive_cancellable(&mut writer, Some(&cancellation));
    assert!(matches!(
        result,
        Err(Error::HelperInterrupted(
            crate::HelperInterruption::Cancelled
        ))
    ));
    assert!(writer.count < output.snapshot().total_bytes() as usize);
}
