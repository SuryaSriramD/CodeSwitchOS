use super::*;
use std::{
    cell::RefCell,
    os::unix::fs::{symlink, PermissionsExt},
};
type Hook = Box<dyn FnMut(&VolumeCancellation, &'static str)>;
thread_local! {static HOOK:RefCell<Option<Hook>>=const{RefCell::new(None)};}
pub(super) fn checkpoint(stop: &VolumeCancellation, point: &'static str) {
    HOOK.with_borrow_mut(|h| {
        if let Some(h) = h {
            h(stop, point)
        }
    });
}
struct At;
impl At {
    fn new(h: impl FnMut(&VolumeCancellation, &'static str) + 'static) -> Self {
        HOOK.with_borrow_mut(|v| *v = Some(Box::new(h)));
        Self
    }
}
impl Drop for At {
    fn drop(&mut self) {
        HOOK.with_borrow_mut(|v| *v = None);
    }
}
struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    base: Snapshot,
}
fn commit(root: &Path) -> String {
    let repo = Repository::open(root).unwrap();
    let mut index = repo.index().unwrap();
    index
        .add_all(["*"], git2::IndexAddOption::DEFAULT, None)
        .unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let sig = Signature::now("Test", "test@example.invalid").unwrap();
    let parent = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
    let parents: Vec<_> = parent.iter().collect();
    repo.commit(Some("HEAD"), &sig, &sig, "fixture", &tree, &parents)
        .unwrap()
        .to_string()
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        Repository::init(&root).unwrap();
        for (p, b) in [
            ("app.txt", b"original\n".as_slice()),
            ("delete.txt", b"delete\n"),
            ("mode", b"mode\n"),
        ] {
            fs::write(root.join(p), b).unwrap();
        }
        commit(&root);
        let base = capture(&root, &[], SnapshotLimits::default()).unwrap();
        Self {
            _temp: temp,
            root,
            base,
        }
    }
    fn merge(&self, edits: &[(&str, Option<&[u8]>, bool)]) -> SnapshotMerge {
        merge(&self.base, edits)
    }
    fn observe(&self, m: &SnapshotMerge) -> Result<CandidateDestinationObservation> {
        observe_candidate_destination(&self.base, m, &VolumeOperationOptions::default())
    }
}
fn merge(base: &Snapshot, edits: &[(&str, Option<&[u8]>, bool)]) -> SnapshotMerge {
    let mut changed = base.clone();
    let mut files: BTreeMap<_, _> = changed
        .entries
        .into_iter()
        .map(|e| (e.path.clone(), e))
        .collect();
    for (p, b, x) in edits {
        match b {
            Some(b) => {
                files.insert(
                    p.to_string(),
                    Entry {
                        path: p.to_string(),
                        data: b.to_vec(),
                        executable: *x,
                    },
                );
            }
            None => {
                files.remove(*p);
            }
        }
    }
    changed.entries = files.into_values().collect();
    changed.id = content_id(&changed.source_head, &changed.entries).unwrap();
    merge_snapshots(
        base,
        &changed,
        base,
        SnapshotMergeLimits::default(),
        &VolumeCancellation::default(),
    )
    .unwrap()
}
fn entry<'a>(o: &'a CandidateDestinationObservation, p: &str) -> &'a CandidateDestinationEntry {
    o.record().entries.iter().find(|e| e.path == p).unwrap()
}
fn inventory(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn visit(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for p in fs::read_dir(dir).unwrap() {
            let p = p.unwrap().path();
            let m = fs::symlink_metadata(&p).unwrap();
            if m.is_dir() {
                visit(root, &p, out);
            } else if m.is_file() {
                out.insert(p.strip_prefix(root).unwrap().into(), fs::read(p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    visit(root, root, &mut out);
    out
}
#[test]
fn real_checkout_add_modify_delete_mode_and_binary_preview_has_exact_fingerprints_and_no_writes() {
    let f = Fixture::new();
    let m = f.merge(&[
        ("app.txt", Some(b"updated\n"), false),
        ("delete.txt", None, false),
        ("mode", Some(b"mode\n"), true),
        ("new.bin", Some(&[0, 255]), false),
    ]);
    let before = inventory(&f.root);
    let o = f.observe(&m).unwrap();
    assert_eq!(inventory(&f.root), before);
    assert_eq!(o.record().entries.len(), 4);
    assert_eq!(
        entry(&o, "app.txt").change,
        CandidateDestinationChange::Modified
    );
    assert_eq!(
        entry(&o, "delete.txt").change,
        CandidateDestinationChange::Deleted
    );
    assert_eq!(
        entry(&o, "mode").change,
        CandidateDestinationChange::ModeOnly
    );
    let new = entry(&o, "new.bin");
    assert_eq!(new.destination_kind, CandidateDestinationKind::Absent);
    assert!(!new.captured_working_observed);
    assert_eq!(new.changed_since_capture, None);
    assert!(new.issues.is_empty());
    assert_eq!(
        new.candidate.as_ref().unwrap().content_hash,
        hex::encode(Sha256::digest([0, 255]))
    );
    assert!(!o.record().index_compared_to_capture);
    assert_eq!(o.record().index_entry_count, 3);
}
#[test]
fn unchanged_candidate_still_observes_current_head_and_index() {
    let f = Fixture::new();
    let o = f.observe(&f.merge(&[])).unwrap();
    assert!(o.record().entries.is_empty());
    assert_eq!(o.record().source_head, o.record().observed_head);
    assert!(o.record().index_hash.is_some());
}
#[test]
fn unrelated_dirty_untracked_and_staged_paths_are_preserved_and_not_worktree_read() {
    let f = Fixture::new();
    fs::write(f.root.join("unrelated"), b"staged").unwrap();
    let repo = Repository::open(&f.root).unwrap();
    let mut idx = repo.index().unwrap();
    idx.add_path(Path::new("unrelated")).unwrap();
    idx.write().unwrap();
    fs::write(f.root.join("unrelated"), b"working change").unwrap();
    fs::write(f.root.join("untracked"), b"private").unwrap();
    let before = inventory(&f.root);
    let o = f
        .observe(&f.merge(&[("app.txt", Some(b"candidate"), false)]))
        .unwrap();
    assert_eq!(before, inventory(&f.root));
    assert_eq!(o.record().entries.len(), 1);
    assert_eq!(o.record().index_entry_count, 4);
    assert!(!o.record().index_compared_to_capture);
}
#[test]
fn selected_dirty_bytes_are_the_baseline_without_inventing_old_index_state() {
    let mut f = Fixture::new();
    fs::write(f.root.join("app.txt"), b"selected dirty").unwrap();
    f.base = capture(&f.root, &["app.txt".into()], SnapshotLimits::default()).unwrap();
    let o = f
        .observe(&f.merge(&[("app.txt", Some(b"candidate"), false)]))
        .unwrap();
    let e = entry(&o, "app.txt");
    assert_eq!(e.changed_since_capture, Some(false));
    assert_eq!(e.destination, e.baseline);
    assert_eq!(
        e.issues,
        vec![CandidateDestinationIssue::IndexDiffersFromBaseline]
    );
}
#[test]
fn unselected_dirty_at_capture_is_visible_even_when_original_capture_drift_is_clean() {
    let mut f = Fixture::new();
    fs::write(f.root.join("app.txt"), b"unselected dirty").unwrap();
    f.base = capture(&f.root, &[], SnapshotLimits::default()).unwrap();
    assert!(f.base.verify_source().unwrap().is_clean());
    let o = f
        .observe(&f.merge(&[("app.txt", Some(b"candidate"), false)]))
        .unwrap();
    let e = entry(&o, "app.txt");
    assert_eq!(e.changed_since_capture, Some(false));
    assert_eq!(
        e.issues,
        vec![
            CandidateDestinationIssue::WorkingDiffersFromBaseline,
            CandidateDestinationIssue::UnselectedDirtyAtCapture
        ]
    );
}
#[test]
fn later_working_and_mode_changes_report_exact_capture_drift() {
    let f = Fixture::new();
    fs::write(f.root.join("app.txt"), b"later").unwrap();
    fs::set_permissions(f.root.join("app.txt"), fs::Permissions::from_mode(0o755)).unwrap();
    let o = f
        .observe(&f.merge(&[("app.txt", Some(b"candidate"), false)]))
        .unwrap();
    let e = entry(&o, "app.txt");
    assert_eq!(e.changed_since_capture, Some(true));
    assert!(e.destination.as_ref().unwrap().executable);
    assert_eq!(
        e.issues,
        vec![
            CandidateDestinationIssue::WorkingDiffersFromBaseline,
            CandidateDestinationIssue::ChangedSinceCapture
        ]
    );
}
#[test]
fn candidate_addition_colliding_with_unobserved_file_is_not_capture_absence() {
    let f = Fixture::new();
    fs::write(f.root.join("new"), b"local").unwrap();
    let o = f
        .observe(&f.merge(&[("new", Some(b"candidate"), false)]))
        .unwrap();
    let e = entry(&o, "new");
    assert!(!e.captured_working_observed);
    assert_eq!(e.changed_since_capture, None);
    assert_eq!(
        e.issues,
        vec![
            CandidateDestinationIssue::WorkingDiffersFromBaseline,
            CandidateDestinationIssue::PathCollision
        ]
    );
}
#[test]
fn selected_deletion_retains_captured_absence_separately_from_unknown_path() {
    let mut f = Fixture::new();
    fs::remove_file(f.root.join("delete.txt")).unwrap();
    f.base = capture(&f.root, &["delete.txt".into()], SnapshotLimits::default()).unwrap();
    let o = f
        .observe(&f.merge(&[("delete.txt", Some(b"restored"), false)]))
        .unwrap();
    let e = entry(&o, "delete.txt");
    assert!(e.captured_working_observed);
    assert!(e.captured_working_fingerprint.is_none());
    assert_eq!(e.changed_since_capture, Some(false));
}
#[test]
fn directory_symlink_fifo_and_ancestor_obstructions_are_reported_without_following() {
    let f = Fixture::new();
    fs::create_dir(f.root.join("dir")).unwrap();
    symlink("/unreadable-destination-fixture", f.root.join("link")).unwrap();
    let fifo = CString::new(f.root.join("fifo").to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let o = f
        .observe(&f.merge(&[
            ("dir", Some(b"x"), false),
            ("link", Some(b"x"), false),
            ("fifo", Some(b"x"), false),
            ("app.txt/child", Some(b"x"), false),
            ("app.txt", None, false),
        ]))
        .unwrap();
    assert_eq!(
        entry(&o, "dir").destination_kind,
        CandidateDestinationKind::Directory
    );
    for p in ["link", "fifo"] {
        assert_eq!(
            entry(&o, p).destination_kind,
            CandidateDestinationKind::Unsupported
        );
        assert!(entry(&o, p).destination.is_none());
    }
    let e = entry(&o, "app.txt/child");
    assert_eq!(e.destination_kind, CandidateDestinationKind::Blocked);
    assert_eq!(e.obstruction_path.as_deref(), Some("app.txt"));
}
#[test]
fn missing_parent_is_absence_and_head_change_is_explicit() {
    let f = Fixture::new();
    fs::write(f.root.join("unrelated"), b"commit").unwrap();
    let head = commit(&f.root);
    let o = f
        .observe(&f.merge(&[("new/child", Some(b"x"), false)]))
        .unwrap();
    assert!(o.record().head_changed);
    assert_eq!(o.record().observed_head, Some(head));
    assert_eq!(
        entry(&o, "new/child").destination_kind,
        CandidateDestinationKind::Absent
    );
}
#[test]
fn packed_refs_are_bounded_and_need_no_object_database_reads() {
    let f = Fixture::new();
    let head = fs::read(f.root.join(".git/HEAD")).unwrap();
    let branch = std::str::from_utf8(&head)
        .unwrap()
        .trim()
        .strip_prefix("ref: ")
        .unwrap();
    let id = fs::read_to_string(f.root.join(".git").join(branch)).unwrap();
    fs::write(
        f.root.join(".git/packed-refs"),
        format!(
            "# pack-refs with: peeled fully-peeled sorted \n{} {}\n",
            id.trim(),
            branch
        ),
    )
    .unwrap();
    fs::remove_file(f.root.join(".git").join(branch)).unwrap();
    fs::rename(
        f.root.join(".git/objects"),
        f.root.join("unrelated-objects"),
    )
    .unwrap();
    let o = f.observe(&f.merge(&[])).unwrap();
    assert_eq!(o.record().observed_head, f.base.source_head);
}
#[test]
fn affected_staged_bytes_are_reported_without_reading_index_objects() {
    let f = Fixture::new();
    fs::write(f.root.join("app.txt"), b"staged").unwrap();
    let repo = Repository::open(&f.root).unwrap();
    let mut idx = repo.index().unwrap();
    idx.add_path(Path::new("app.txt")).unwrap();
    idx.write().unwrap();
    let oid = idx
        .get_path(Path::new("app.txt"), 0)
        .unwrap()
        .id
        .to_string();
    fs::write(f.root.join("app.txt"), b"original\n").unwrap();
    let o = f
        .observe(&f.merge(&[("app.txt", Some(b"candidate"), false)]))
        .unwrap();
    let e = entry(&o, "app.txt");
    assert_eq!(e.index[0].git_object_id, oid);
    assert_eq!(
        e.issues,
        vec![CandidateDestinationIssue::IndexDiffersFromBaseline]
    );
}
fn index_bytes(items: &[(&str, u8, u32)]) -> Vec<u8> {
    let mut out = b"DIRC".to_vec();
    out.extend(2u32.to_be_bytes());
    out.extend((items.len() as u32).to_be_bytes());
    for (path, stage, mode) in items {
        let start = out.len();
        out.extend([0; 24]);
        out.extend(mode.to_be_bytes());
        out.extend([0; 12]);
        out.extend([17; 20]);
        out.extend((((u16::from(*stage)) << 12) | path.len() as u16).to_be_bytes());
        out.extend(path.as_bytes());
        out.push(0);
        while !(out.len() - start).is_multiple_of(8) {
            out.push(0);
        }
    }
    let checksum = sha1::Sha1::digest(&out);
    out.extend(checksum);
    out
}
#[test]
fn conflict_stages_are_preserved_and_counted_without_fake_regular_stage_zero() {
    let f = Fixture::new();
    fs::write(
        f.root.join(".git/index"),
        index_bytes(&[
            ("app.txt", 1, 0o100644),
            ("app.txt", 2, 0o100755),
            ("app.txt", 3, 0o100644),
        ]),
    )
    .unwrap();
    let o = f
        .observe(&f.merge(&[("app.txt", Some(b"candidate"), false)]))
        .unwrap();
    assert_eq!(o.record().index_entry_count, 3);
    assert_eq!(o.record().index_conflict_path_count, 1);
    assert_eq!(
        entry(&o, "app.txt")
            .index
            .iter()
            .map(|e| e.stage)
            .collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert!(entry(&o, "app.txt")
        .issues
        .contains(&CandidateDestinationIssue::IndexConflict));
}
#[test]
fn unsupported_index_symlink_gitlink_flags_versions_and_checksum_fail_closed() {
    let f = Fixture::new();
    let c = Control::new(&VolumeOperationOptions::default()).unwrap();
    for mode in [0o120000, 0o160000, 0o040000] {
        assert!(matches!(
            git::index(&index_bytes(&[("app.txt", 0, mode)]), &c),
            Err(Error::Unsupported(_))
        ));
    }
    let valid = index_bytes(&[("app.txt", 0, 0o100644)]);
    for at in [4, 12] {
        let mut b = valid.clone();
        b[at] ^= 1;
        assert!(git::index(&b, &c).is_err());
    }
    let mut b = valid.clone();
    b[8..12].copy_from_slice(&150001u32.to_be_bytes());
    assert!(matches!(git::index(&b, &c), Err(Error::SizeLimit)));
    let mut b = valid;
    b[72] |= 0x40;
    let n = b.len() - 20;
    let h = sha1::Sha1::digest(&b[..n]);
    b[n..].copy_from_slice(&h);
    assert!(git::index(&b, &c).is_err());
    drop(f);
}
#[test]
fn redirected_git_directory_and_metadata_symlinks_are_not_followed() {
    let f = Fixture::new();
    let m = f.merge(&[]);
    fs::rename(f.root.join(".git/index"), f.root.join("real-index")).unwrap();
    symlink("../real-index", f.root.join(".git/index")).unwrap();
    assert!(matches!(f.observe(&m), Err(Error::Unsupported(_))));
    fs::remove_file(f.root.join(".git/index")).unwrap();
    fs::rename(f.root.join(".git"), f.root.join("metadata")).unwrap();
    fs::write(f.root.join(".git"), b"gitdir: metadata\n").unwrap();
    assert!(f.observe(&m).is_err());
}
#[test]
fn root_replacement_rejects_before_any_affected_content_read() {
    let f = Fixture::new();
    let m = f.merge(&[("app.txt", Some(b"candidate"), false)]);
    let old = f.root.with_extension("moved-destination-fixture");
    fs::rename(&f.root, &old).unwrap();
    fs::create_dir(&f.root).unwrap();
    let _hook = At::new(|_, p| assert_ne!(p, "read"));
    assert!(matches!(f.observe(&m), Err(Error::SourceChanged)));
    fs::remove_dir(&f.root).unwrap();
    fs::rename(old, &f.root).unwrap();
}
#[test]
fn between_pass_content_and_index_drift_return_no_sample() {
    for index in [false, true] {
        let f = Fixture::new();
        let m = f.merge(&[("app.txt", Some(b"candidate"), false)]);
        let root = f.root.clone();
        let _hook = At::new(move |_, p| {
            if p == "betweenPasses" {
                if index {
                    fs::write(
                        root.join(".git/index"),
                        index_bytes(&[("app.txt", 0, 0o100755)]),
                    )
                    .unwrap();
                } else {
                    fs::write(root.join("app.txt"), b"concurrent").unwrap();
                }
            }
        });
        assert!(matches!(f.observe(&m), Err(Error::SourceChanged)));
    }
}
#[test]
fn cancellation_before_start_during_read_and_before_return_never_returns_sample() {
    for point in ["begin", "read", "return"] {
        let f = Fixture::new();
        let m = f.merge(&[("app.txt", Some(b"candidate"), false)]);
        let _hook = At::new(move |s, p| {
            if p == point {
                s.cancel();
            }
        });
        assert!(matches!(f.observe(&m), Err(Error::HelperInterrupted(_))));
    }
}
#[test]
fn original_deadline_and_requested_zero_budget_fail_closed() {
    let f = Fixture::new();
    let m = f.merge(&[]);
    for timeout in [Duration::ZERO, Duration::from_nanos(1)] {
        assert!(observe_candidate_destination(
            &f.base,
            &m,
            &VolumeOperationOptions {
                timeout,
                ..VolumeOperationOptions::default()
            }
        )
        .is_err());
    }
}
#[test]
fn file_and_index_limits_are_enforced_before_oversized_reads() {
    let f = Fixture::new();
    let m = f.merge(&[("app.txt", Some(b"candidate"), false)]);
    File::create(f.root.join("app.txt"))
        .unwrap()
        .set_len(FILE_BYTES + 1)
        .unwrap();
    assert!(matches!(f.observe(&m), Err(Error::SizeLimit)));
    File::create(f.root.join(".git/index"))
        .unwrap()
        .set_len(INDEX_BYTES as u64 + 1)
        .unwrap();
    assert!(matches!(f.observe(&f.merge(&[])), Err(Error::SizeLimit)));
}
#[test]
fn corrupt_or_mismatched_snapshot_merge_rejects_before_source_content() {
    let f = Fixture::new();
    let m = f.merge(&[]);
    let mut other = f.base.clone();
    other.id = "0".repeat(64);
    assert!(matches!(
        observe_candidate_destination(&other, &m, &VolumeOperationOptions::default()),
        Err(Error::Integrity)
    ));
    other = f.base.clone();
    other.selected_paths.push("new".into());
    assert!(matches!(
        observe_candidate_destination(&other, &m, &VolumeOperationOptions::default()),
        Err(Error::Integrity)
    ));
}
#[test]
fn observation_digest_binds_current_index_without_historical_index_claim() {
    let f = Fixture::new();
    let m = f.merge(&[]);
    let first = f.observe(&m).unwrap();
    fs::write(
        f.root.join(".git/index"),
        index_bytes(&[("app.txt", 0, 0o100755)]),
    )
    .unwrap();
    let next = f.observe(&m).unwrap();
    assert_ne!(first.digest(), next.digest());
    assert!(!next.record().index_compared_to_capture);
}

#[test]
fn oversized_snapshot_metadata_is_bounded_before_validation_or_source_reads() {
    let f = Fixture::new();
    let m = f.merge(&[]);
    for case in 0..3 {
        let mut invalid = f.base.clone();
        let path = "x".repeat(4097);
        match case {
            0 => invalid.entries[0].path = path,
            1 => invalid.selected_paths = vec![path],
            _ => {
                invalid.observed.insert(path, None);
            }
        };
        assert!(matches!(
            observe_candidate_destination(&invalid, &m, &VolumeOperationOptions::default()),
            Err(Error::SizeLimit)
        ));
    }
    let mut invalid = f.base.clone();
    invalid.selected_paths = (0..4100)
        .map(|n| format!("{n:04}{}", "x".repeat(4090)))
        .collect();
    assert!(matches!(
        observe_candidate_destination(&invalid, &m, &VolumeOperationOptions::default()),
        Err(Error::SizeLimit)
    ));
}
#[test]
fn snapshot_metadata_preflight_honors_original_cancellation() {
    let f = Fixture::new();
    let m = f.merge(&[]);
    let _hook = At::new(|s, p| {
        if p == "inputPath" {
            s.cancel();
        }
    });
    assert!(matches!(f.observe(&m), Err(Error::HelperInterrupted(_))));
}
#[test]
fn unsupported_node_substitution_between_passes_returns_no_sample() {
    let f = Fixture::new();
    symlink("first-target", f.root.join("new-link")).unwrap();
    let m = f.merge(&[("new-link", Some(b"candidate"), false)]);
    let root = f.root.clone();
    let _hook = At::new(move |_, p| {
        if p == "betweenPasses" {
            fs::remove_file(root.join("new-link")).unwrap();
            symlink("other-target", root.join("new-link")).unwrap();
        }
    });
    assert!(matches!(f.observe(&m), Err(Error::SourceChanged)));
}

#[test]
fn actual_application_git_binding_retains_nested_deadline_and_refuses_untracked_overflow() {
    let f = Fixture::new();
    let root = Root::open(&f.root).unwrap();
    let owner = crate::NativeReviewTimers::new();
    let scope = owner.enter().unwrap();
    let options = VolumeOperationOptions::default();
    let expected = application_git_binding(&root, &options).unwrap();
    assert_eq!(owner.retained_timer_count(), 1);
    assert_eq!(expected.len(), 64);
    assert!(!owner.join_finished().unwrap());
    // Each finished nested read still has its exact original timer handle in
    // this collector; capacity never falls back to an untracked spawn.
    for count in 2..=64 {
        assert_eq!(application_git_binding(&root, &options).unwrap(), expected);
        assert_eq!(owner.retained_timer_count(), count);
    }
    assert!(application_git_binding(&root, &options).is_err());
    assert_eq!(owner.retained_timer_count(), 64);
    drop(scope);
    let end = Instant::now() + Duration::from_secs(3);
    while !owner.join_finished().unwrap() {
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
    assert!(!options.cancellation.is_cancelled());
}
