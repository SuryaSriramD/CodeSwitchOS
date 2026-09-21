use super::*;
use std::cell::RefCell;
use std::os::fd::AsFd;

thread_local! { static CANCEL: RefCell<Option<(&'static str, usize)>> = const { RefCell::new(None) }; }
pub(super) fn checkpoint(stop: &VolumeCancellation, point: &str) {
    CANCEL.with(|c| {
        let mut c = c.borrow_mut();
        if let Some((expected, count)) = c.as_mut() {
            if *expected == point {
                *count -= 1;
                if *count == 0 {
                    stop.cancel();
                    *c = None;
                }
            }
        }
    });
}
struct CancelAt;
impl CancelAt {
    fn new(point: &'static str, count: usize) -> Self {
        CANCEL.with(|c| *c.borrow_mut() = Some((point, count)));
        Self
    }
}
impl Drop for CancelAt {
    fn drop(&mut self) {
        CANCEL.with(|c| *c.borrow_mut() = None);
    }
}

fn snapshot(files: &[(&str, &[u8], bool)]) -> Snapshot {
    let mut entries: Vec<_> = files
        .iter()
        .map(|(path, data, executable)| Entry {
            path: (*path).into(),
            data: data.to_vec(),
            executable: *executable,
        })
        .collect();
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Snapshot {
        version: 1,
        id: content_id(&None, &entries).unwrap(),
        source_root: PathBuf::from("/never-open-a-source-for-pure-merge"),
        source_identity: (91, 92),
        source_head: None,
        selected_paths: entries.iter().map(|e| e.path.clone()).collect(),
        observed: entries
            .iter()
            .map(|e| (e.path.clone(), Some(entry_fingerprint(e))))
            .collect(),
        entries,
        limits: SnapshotLimits::default(),
    }
}
fn run(base: &Snapshot, left: &Snapshot, right: &Snapshot) -> SnapshotMerge {
    merge_snapshots(
        base,
        left,
        right,
        SnapshotMergeLimits::default(),
        &VolumeCancellation::default(),
    )
    .unwrap()
}
fn files(result: &SnapshotMerge) -> BTreeMap<String, (Vec<u8>, bool)> {
    result
        .candidate()
        .unwrap()
        .files()
        .map(|(path, data, mode)| (path.into(), (data.to_vec(), mode)))
        .collect()
}
fn expected(values: &[(&str, &[u8], bool)]) -> BTreeMap<String, (Vec<u8>, bool)> {
    values
        .iter()
        .map(|(path, data, mode)| ((*path).into(), (data.to_vec(), *mode)))
        .collect()
}
fn one_conflict(result: &SnapshotMerge, path: &str, kinds: &[SnapshotMergeConflictKind]) {
    assert!(result.candidate().is_none());
    assert!(result.record().candidate.is_none());
    assert_eq!(result.record().conflicts.len(), 1);
    assert_eq!(result.record().conflicts[0].path, path);
    assert_eq!(result.record().conflicts[0].reasons, kinds);
}

#[test]
fn empty_and_unchanged_file_sets_are_complete_clean_candidates() {
    let empty = snapshot(&[]);
    let result = run(&empty, &empty, &empty);
    assert!(files(&result).is_empty());
    assert_eq!(result.candidate().unwrap().record().raw_bytes, 0);
    let base = snapshot(&[("empty", b"", false), ("run", b"#!/bin/sh\n", true)]);
    let result = run(&base, &base, &base);
    assert_eq!(
        files(&result),
        expected(&[("empty", b"", false), ("run", b"#!/bin/sh\n", true)])
    );
    assert!(result.record().conflicts.is_empty());
    assert!(!result.record().execution_available);
}

#[test]
fn one_sided_add_edit_delete_and_mode_changes_compose_across_paths() {
    let base = snapshot(&[
        ("delete", b"old", false),
        ("edit", b"old", false),
        ("mode", b"same", false),
    ]);
    let left = snapshot(&[
        ("add", b"new", false),
        ("edit", b"new", false),
        ("mode", b"same", false),
    ]);
    let right = snapshot(&[
        ("delete", b"old", false),
        ("edit", b"old", false),
        ("mode", b"same", true),
    ]);
    let result = run(&base, &left, &right);
    assert_eq!(
        files(&result),
        expected(&[
            ("add", b"new", false),
            ("edit", b"new", false),
            ("mode", b"same", true)
        ])
    );
    assert_eq!(files(&run(&base, &right, &left)), files(&result));
}

#[test]
fn equal_edits_equal_additions_and_shared_deletions_merge_once() {
    let base = snapshot(&[("deleted", b"old", false), ("edited", b"old", false)]);
    let side = snapshot(&[("added", b"same", true), ("edited", b"same", true)]);
    let result = run(&base, &side, &side);
    assert_eq!(
        files(&result),
        expected(&[("added", b"same", true), ("edited", b"same", true)])
    );
}

#[test]
fn independent_content_and_executable_changes_merge_in_both_directions() {
    for original_mode in [false, true] {
        let base = snapshot(&[("file", b"old", original_mode)]);
        let content = snapshot(&[("file", b"new", original_mode)]);
        let mode = snapshot(&[("file", b"old", !original_mode)]);
        for (left, right) in [(&content, &mode), (&mode, &content)] {
            assert_eq!(
                files(&run(&base, left, right)),
                expected(&[("file", b"new", !original_mode)])
            );
        }
    }
}

#[test]
fn divergent_content_edits_are_explicit_without_conflict_markers() {
    let base = snapshot(&[("file", b"a\nb\nc\n", false)]);
    let left = snapshot(&[("file", b"left\nb\nc\n", false)]);
    let right = snapshot(&[("file", b"a\nb\nright\n", false)]);
    let before = [&base, &left, &right].map(|s| serde_json::to_vec(s).unwrap());
    let result = run(&base, &left, &right);
    one_conflict(&result, "file", &[SnapshotMergeConflictKind::Content]);
    assert_eq!(
        before,
        [&base, &left, &right].map(|s| serde_json::to_vec(s).unwrap())
    );
    assert_eq!(
        result.record().conflicts[0]
            .left
            .as_ref()
            .unwrap()
            .content_hash,
        hex::encode(Sha256::digest(b"left\nb\nc\n"))
    );
}

#[test]
fn binary_bytes_and_nuls_remain_exact_without_text_decoding() {
    let base = snapshot(&[("binary", &[0xff, 0, 0x81, 0], false)]);
    let left = snapshot(&[("binary", &[0xff, 0, 0x82, 0], false)]);
    let right = snapshot(&[("binary", &[0xff, 0, 0x81, 0], true)]);
    assert_eq!(
        files(&run(&base, &left, &right)),
        expected(&[("binary", &[0xff, 0, 0x82, 0], true)])
    );
    let divergent = snapshot(&[("binary", &[0xff, 0, 0x83, 0], false)]);
    one_conflict(
        &run(&base, &left, &divergent),
        "binary",
        &[SnapshotMergeConflictKind::Content],
    );
}

#[test]
fn additions_report_content_and_mode_conflicts_independently() {
    let base = snapshot(&[]);
    let left = snapshot(&[("file", b"left", false)]);
    for (data, mode, kinds) in [
        (
            b"right".as_slice(),
            false,
            vec![SnapshotMergeConflictKind::Content],
        ),
        (
            b"left".as_slice(),
            true,
            vec![SnapshotMergeConflictKind::ExecutableMode],
        ),
        (
            b"right".as_slice(),
            true,
            vec![
                SnapshotMergeConflictKind::Content,
                SnapshotMergeConflictKind::ExecutableMode,
            ],
        ),
    ] {
        one_conflict(
            &run(&base, &left, &snapshot(&[("file", data, mode)])),
            "file",
            &kinds,
        );
    }
}

#[test]
fn deletion_conflicts_with_either_content_or_executable_modification() {
    let base = snapshot(&[("file", b"old", false)]);
    let deleted = snapshot(&[]);
    for modified in [
        snapshot(&[("file", b"new", false)]),
        snapshot(&[("file", b"old", true)]),
    ] {
        for (left, right) in [(&modified, &deleted), (&deleted, &modified)] {
            one_conflict(
                &run(&base, left, right),
                "file",
                &[SnapshotMergeConflictKind::DeleteModify],
            );
        }
    }
    assert!(files(&run(&base, &base, &deleted)).is_empty());
    assert!(files(&run(&base, &deleted, &base)).is_empty());
}

#[test]
fn every_resolved_directory_file_collision_participant_is_reported() {
    let base = snapshot(&[]);
    let left = snapshot(&[("node", b"file", false)]);
    let right = snapshot(&[
        ("node/a", b"a", false),
        ("node/deep/b", b"b", true),
        ("safe", b"safe", false),
    ]);
    let result = run(&base, &left, &right);
    assert!(result.candidate().is_none());
    assert_eq!(
        result
            .record()
            .conflicts
            .iter()
            .map(|c| c.path.as_str())
            .collect::<Vec<_>>(),
        ["node", "node/a", "node/deep/b"]
    );
    for c in &result.record().conflicts {
        assert_eq!(c.reasons, [SnapshotMergeConflictKind::DirectoryFile]);
        assert_eq!(c.collision_root.as_deref(), Some("node"));
    }
    assert_eq!(
        run(&base, &right, &left)
            .record()
            .conflicts
            .iter()
            .map(|c| &c.path)
            .collect::<Vec<_>>(),
        result
            .record()
            .conflicts
            .iter()
            .map(|c| &c.path)
            .collect::<Vec<_>>()
    );
}

#[test]
fn one_sided_file_directory_replacement_is_not_an_automatic_conflict() {
    let file = snapshot(&[("node", b"file", false)]);
    let directory = snapshot(&[("node/child", b"child", true)]);
    assert_eq!(
        files(&run(&file, &directory, &file)),
        expected(&[("node/child", b"child", true)])
    );
    assert_eq!(
        files(&run(&directory, &directory, &file)),
        expected(&[("node", b"file", false)])
    );
}

#[test]
fn sibling_names_and_case_distinct_paths_are_literal_data_not_destination_claims() {
    let base = snapshot(&[]);
    let left = snapshot(&[("a", b"a", false), ("Name", b"upper", false)]);
    let right = snapshot(&[("a.b", b"sibling", false), ("name", b"lower", false)]);
    assert_eq!(files(&run(&base, &left, &right)).len(), 4);
}

#[test]
fn candidate_hashes_match_existing_snapshot_and_observer_conventions() {
    let base = snapshot(&[]);
    let output = snapshot(&[("a", &[0, 255, 3], false), ("sub/run", b"run\n", true)]);
    let result = run(&base, &output, &base);
    let candidate = result.candidate().unwrap();
    let fingerprints = output
        .entries
        .iter()
        .map(|e| {
            (
                e.path.as_str(),
                FileFingerprint::new(&e.data, e.executable).unwrap(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let expected_tree = hex::encode(Sha256::digest(serde_json::to_vec(&fingerprints).unwrap()));
    assert_eq!(candidate.record().working_tree_digest, expected_tree);
    assert_eq!(candidate.record().content_digest, output.id());
    assert_eq!(candidate.record().raw_bytes, 7);
    assert_eq!(candidate.record().file_count, 2);
    assert_eq!(
        result.record().left.capture_digest,
        output.capture_digest().unwrap()
    );
    assert_eq!(
        result.digest(),
        hex::encode(Sha256::digest(
            serde_json::to_vec(&("snapshotMergeV1", result.record())).unwrap()
        ))
    );
    assert_eq!(result.digest(), run(&base, &output, &base).digest());
}

#[test]
fn candidate_iterator_matches_the_actual_held_repository_observer() {
    let base = snapshot(&[
        ("deleted", b"old", false),
        ("nested/binary", &[0, 255, 1], false),
        ("run", b"old", false),
    ]);
    let left = snapshot(&[
        ("nested/binary", &[0, 255, 2], false),
        ("run", b"new", false),
    ]);
    let right = snapshot(&[
        ("deleted", b"old", false),
        ("nested/binary", &[0, 255, 1], false),
        ("run", b"old", true),
    ]);
    let result = run(&base, &left, &right);
    let candidate = result.candidate().unwrap();
    let empty = snapshot(&[]);
    let temporary = tempfile::tempdir().unwrap();
    let managed = materialize(&empty, &temporary.path().join("candidate")).unwrap();
    let held = File::open(&managed.root).unwrap();
    for (path, bytes, executable) in candidate.files() {
        let path = managed.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        fs::set_permissions(
            &path,
            fs::Permissions::from_mode(if executable { 0o700 } else { 0o600 }),
        )
        .unwrap();
    }
    assert!(!managed.root.join("deleted").exists());
    assert_eq!(
        fs::read(managed.root.join("nested/binary")).unwrap(),
        [0, 255, 2]
    );
    let observed = observe_worker_output_tree(
        &empty,
        &managed,
        held.as_fd(),
        EditedTreeLimits::default(),
        &VolumeCancellation::default(),
    )
    .unwrap();
    assert_eq!(
        observed.record().working_tree_digest,
        candidate.record().working_tree_digest
    );
    assert_eq!(
        observed.record().working_file_count,
        candidate.record().file_count
    );
    assert_eq!(
        observed.record().working_raw_bytes,
        candidate.record().raw_bytes
    );
}

#[test]
fn source_metadata_changes_bind_exact_inputs_but_never_fabricate_candidate_provenance() {
    let base = snapshot(&[]);
    let left = snapshot(&[("file", b"data", false)]);
    let mut moved = left.clone();
    moved.source_root = PathBuf::from("/different-unopened-origin");
    moved.source_identity = (11, 12);
    let original = run(&base, &left, &base);
    let changed = run(&base, &moved, &base);
    assert_eq!(left.id(), moved.id());
    assert_ne!(
        original.record().left.capture_digest,
        changed.record().left.capture_digest
    );
    assert_ne!(original.digest(), changed.digest());
    assert_eq!(
        original.candidate().unwrap().record(),
        changed.candidate().unwrap().record()
    );
    assert!(!serde_json::to_string(changed.record())
        .unwrap()
        .contains("unopened-origin"));
}

#[test]
fn archive_roundtrip_inputs_yield_identical_merge_and_leave_all_inputs_unchanged() {
    let base = snapshot(&[("file", b"old", false)]);
    let left = snapshot(&[("file", b"new", false)]);
    let right = snapshot(&[("file", b"old", true)]);
    let before = [&base, &left, &right].map(|s| serde_json::to_vec(s).unwrap());
    let reopened = [&base, &left, &right].map(|s| {
        let mut bytes = Vec::new();
        s.write_archive(&mut bytes).unwrap();
        Snapshot::read_archive(&mut bytes.as_slice(), SnapshotLimits::default()).unwrap()
    });
    assert_eq!(
        run(&base, &left, &right).digest(),
        run(&reopened[0], &reopened[1], &reopened[2]).digest()
    );
    assert_eq!(
        before,
        [&base, &left, &right].map(|s| serde_json::to_vec(s).unwrap())
    );
}

#[test]
fn malformed_snapshot_identity_paths_duplicates_and_internal_collisions_fail_closed() {
    let valid = snapshot(&[("file", b"old", false)]);
    let empty = snapshot(&[]);
    let mut tampered = valid.clone();
    tampered.entries[0].data[0] = b'x';
    assert!(matches!(
        merge_snapshots(
            &empty,
            &tampered,
            &empty,
            SnapshotMergeLimits::default(),
            &VolumeCancellation::default()
        ),
        Err(Error::Integrity)
    ));
    for bad in [
        snapshot(&[("../outside", b"x", false)]),
        snapshot(&[(".git/HEAD", b"x", false)]),
        snapshot(&[("a//b", b"x", false)]),
        snapshot(&[("same", b"a", false), ("same", b"b", false)]),
        snapshot(&[("a", b"a", false), ("a/b", b"b", false)]),
    ] {
        assert!(merge_snapshots(
            &empty,
            &bad,
            &empty,
            SnapshotMergeLimits::default(),
            &VolumeCancellation::default()
        )
        .is_err());
    }
    let mut bad = valid;
    bad.source_root = PathBuf::from("relative");
    assert!(matches!(
        merge_snapshots(
            &empty,
            &bad,
            &empty,
            SnapshotMergeLimits::default(),
            &VolumeCancellation::default()
        ),
        Err(Error::Integrity)
    ));
}

#[test]
fn oversized_entry_selected_and_observed_paths_are_rejected_before_path_errors() {
    let empty = snapshot(&[]);
    let oversized = "x".repeat(4097);
    for field in 0..3 {
        let mut bad = snapshot(&[("file", b"bytes", false)]);
        match field {
            0 => bad.entries[0].path = oversized.clone(),
            1 => bad.selected_paths[0] = oversized.clone(),
            _ => {
                bad.observed.clear();
                bad.observed.insert(oversized.clone(), None);
            }
        }
        assert!(matches!(
            merge_snapshots(
                &empty,
                &bad,
                &empty,
                SnapshotMergeLimits::default(),
                &VolumeCancellation::default()
            ),
            Err(Error::SizeLimit)
        ));
    }
    // The aggregate limit also wins before an invalid spelling can be copied
    // into an UnsafePath diagnostic.
    let bad = snapshot(&[("../outside", b"bytes", false)]);
    assert!(matches!(
        merge_snapshots(
            &empty,
            &bad,
            &empty,
            SnapshotMergeLimits {
                max_path_bytes: 1,
                ..Default::default()
            },
            &VolumeCancellation::default()
        ),
        Err(Error::SizeLimit)
    ));
}

#[test]
fn input_and_candidate_raw_file_count_and_union_limits_are_independent() {
    let empty = snapshot(&[]);
    let left = snapshot(&[("a", b"aaa", false)]);
    let right = snapshot(&[("b", b"bbb", false)]);
    for limits in [
        SnapshotMergeLimits {
            snapshot: SnapshotLimits {
                max_file_bytes: 2,
                ..SnapshotLimits::default()
            },
            ..Default::default()
        },
        SnapshotMergeLimits {
            snapshot: SnapshotLimits {
                max_total_bytes: 2,
                ..SnapshotLimits::default()
            },
            ..Default::default()
        },
        SnapshotMergeLimits {
            snapshot: SnapshotLimits {
                max_files: 0,
                ..SnapshotLimits::default()
            },
            ..Default::default()
        },
        SnapshotMergeLimits {
            snapshot: SnapshotLimits {
                max_total_bytes: 5,
                ..SnapshotLimits::default()
            },
            ..Default::default()
        },
        SnapshotMergeLimits {
            snapshot: SnapshotLimits {
                max_files: 1,
                ..SnapshotLimits::default()
            },
            ..Default::default()
        },
        SnapshotMergeLimits {
            max_union_paths: 1,
            ..Default::default()
        },
        SnapshotMergeLimits {
            max_path_bytes: 0,
            ..Default::default()
        },
        SnapshotMergeLimits {
            max_metadata_bytes: 1,
            ..Default::default()
        },
    ] {
        assert!(matches!(
            merge_snapshots(
                &empty,
                &left,
                &right,
                limits,
                &VolumeCancellation::default()
            ),
            Err(Error::SizeLimit)
        ));
    }
    let limits = SnapshotMergeLimits {
        snapshot: SnapshotLimits {
            max_file_bytes: 3,
            max_total_bytes: 6,
            max_files: 2,
        },
        max_union_paths: 2,
        ..Default::default()
    };
    assert_eq!(
        merge_snapshots(
            &empty,
            &left,
            &right,
            limits,
            &VolumeCancellation::default()
        )
        .unwrap()
        .candidate()
        .unwrap()
        .record()
        .raw_bytes,
        6
    );
}

#[test]
fn hard_limits_reject_oversized_policies_even_for_empty_inputs() {
    let empty = snapshot(&[]);
    for limits in [
        SnapshotMergeLimits {
            max_union_paths: MAX_PATHS + 1,
            ..Default::default()
        },
        SnapshotMergeLimits {
            max_path_bytes: MAX_METADATA + 1,
            ..Default::default()
        },
        SnapshotMergeLimits {
            max_metadata_bytes: MAX_METADATA + 1,
            ..Default::default()
        },
        SnapshotMergeLimits {
            snapshot: SnapshotLimits {
                max_file_bytes: u64::MAX,
                ..Default::default()
            },
            ..Default::default()
        },
    ] {
        assert!(matches!(
            merge_snapshots(
                &empty,
                &empty,
                &empty,
                limits,
                &VolumeCancellation::default()
            ),
            Err(Error::SizeLimit)
        ));
    }
}

#[test]
fn conflict_metadata_budget_never_returns_a_truncated_success_or_partial_candidate() {
    let base = snapshot(&[("file", b"old", false)]);
    let left = snapshot(&[("file", b"left", false)]);
    let right = snapshot(&[("file", b"right", false)]);
    let result = run(&base, &left, &right);
    let exact = serde_json::to_vec(&("snapshotMergeV1", result.record()))
        .unwrap()
        .len();
    // The record includes its policy, so use a conservative cap well above a
    // single input tree fingerprint yet below this complete conflict record.
    let limits = SnapshotMergeLimits {
        max_metadata_bytes: exact / 2,
        ..Default::default()
    };
    assert!(matches!(
        merge_snapshots(&base, &left, &right, limits, &VolumeCancellation::default()),
        Err(Error::SizeLimit)
    ));
}

#[test]
fn cancellation_before_validation_and_between_inputs_returns_no_result() {
    let empty = snapshot(&[]);
    let stop = VolumeCancellation::default();
    stop.cancel();
    assert!(matches!(
        merge_snapshots(
            &empty,
            &empty,
            &empty,
            SnapshotMergeLimits::default(),
            &stop
        ),
        Err(Error::HelperInterrupted(
            crate::HelperInterruption::Cancelled
        ))
    ));
    let _hook = CancelAt::new("input", 2);
    let stop = VolumeCancellation::default();
    let mut bad = empty.clone();
    bad.id = "invalid".into();
    assert!(matches!(
        merge_snapshots(&empty, &empty, &bad, SnapshotMergeLimits::default(), &stop),
        Err(Error::HelperInterrupted(
            crate::HelperInterruption::Cancelled
        ))
    ));
}

#[test]
fn cancellation_during_comparison_copy_conflict_and_final_seal_preserves_inputs() {
    let data = vec![0xa5; CHUNK * 3];
    let base = snapshot(&[]);
    let side = snapshot(&[("file", &data, false)]);
    let original = side.capture_digest().unwrap();
    for (point, count) in [("compare", 2), ("copy", 2), ("seal", 1), ("sealed", 1)] {
        let _hook = CancelAt::new(point, count);
        let stop = VolumeCancellation::default();
        assert!(
            matches!(
                merge_snapshots(&base, &side, &side, SnapshotMergeLimits::default(), &stop),
                Err(Error::HelperInterrupted(
                    crate::HelperInterruption::Cancelled
                ))
            ),
            "{point}"
        );
        assert_eq!(side.capture_digest().unwrap(), original);
    }
    let left = snapshot(&[("file", b"left", false)]);
    let right = snapshot(&[("file", b"right", false)]);
    let _hook = CancelAt::new("conflict", 1);
    assert!(matches!(
        merge_snapshots(
            &base,
            &left,
            &right,
            SnapshotMergeLimits::default(),
            &VolumeCancellation::default()
        ),
        Err(Error::HelperInterrupted(
            crate::HelperInterruption::Cancelled
        ))
    ));
}

#[test]
fn git_attributes_and_hooks_are_only_uninterpreted_file_bytes() {
    let empty = snapshot(&[]);
    let side = snapshot(&[
        (".gitattributes", b"* filter=never-run\n", false),
        ("hooks/run", b"#!/bin/sh\nexit 99\n", true),
    ]);
    let result = run(&empty, &side, &empty);
    assert_eq!(
        files(&result),
        expected(&[
            (".gitattributes", b"* filter=never-run\n", false),
            ("hooks/run", b"#!/bin/sh\nexit 99\n", true)
        ])
    );
}
