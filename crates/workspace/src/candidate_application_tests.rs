use super::*;
use std::{
    cell::RefCell,
    os::unix::fs::{symlink, PermissionsExt},
    time::Duration,
};
type Hook = Box<dyn FnMut(&VolumeCancellation, &'static str) -> Result<()>>;
thread_local! {
    static HOOK:RefCell<Option<Hook>>=const{RefCell::new(None)};
    static NAMESPACE_GATE:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
}
pub(super) fn metadata_payload_read() -> Result<()> {
    if NAMESPACE_GATE.with(|v| v.get()) {
        return Err(Error::Integrity);
    }
    Ok(())
}
pub(super) fn checkpoint(stop: &VolumeCancellation, point: &'static str) -> Result<()> {
    if point.starts_with("xattr-") || point == "directory-metadata" {
        metadata_payload_read()?;
    }
    HOOK.with_borrow_mut(|h| match h {
        Some(h) => h(stop, point),
        None => Ok(()),
    })
}
struct At;
impl At {
    fn new(h: impl FnMut(&VolumeCancellation, &'static str) -> Result<()> + 'static) -> Self {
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
            fs::set_permissions(root.join(p), fs::Permissions::from_mode(0o644)).unwrap();
        }
        let repo = Repository::open(&root).unwrap();
        let mut index = repo.index().unwrap();
        index
            .add_all(["*"], git2::IndexAddOption::DEFAULT, None)
            .unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = Signature::now("Test", "test@example.invalid").unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "fixture", &tree, &[])
            .unwrap();
        let base = capture(&root, &[], SnapshotLimits::default()).unwrap();
        Self {
            _temp: temp,
            root,
            base,
        }
    }
    fn merge(&self, edits: &[(&str, Option<&[u8]>, bool)]) -> SnapshotMerge {
        make_merge(&self.base, edits)
    }
}
fn make_merge(base: &Snapshot, edits: &[(&str, Option<&[u8]>, bool)]) -> SnapshotMerge {
    let mut changed = base.clone();
    let mut files: BTreeMap<_, _> = changed
        .entries
        .into_iter()
        .map(|e| (e.path.clone(), e))
        .collect();
    for (p, b, x) in edits {
        if let Some(b) = b {
            files.insert(
                (*p).into(),
                Entry {
                    path: (*p).into(),
                    data: b.to_vec(),
                    executable: *x,
                },
            );
        } else {
            files.remove(*p);
        }
    }
    changed.entries = files.into_values().collect();
    changed.id = content_id(&changed.source_head, &changed.entries).unwrap();
    merge_snapshots(
        base,
        &changed,
        base,
        SnapshotMergeLimits {
            snapshot: base.limits,
            ..SnapshotMergeLimits::default()
        },
        &VolumeCancellation::default(),
    )
    .unwrap()
}
#[derive(Default)]
struct Journal {
    claims: Vec<ApplicationClaim>,
    observations: Vec<ApplicationObservation>,
    before: bool,
    after: bool,
    ack: bool,
    duplicate: bool,
    omit: bool,
    panic_before: bool,
    panic_after: bool,
    panic_ack: bool,
}
impl ApplicationJournal for Journal {
    fn with_claim(
        &mut self,
        c: &ApplicationClaim,
        e: &mut ClaimedApplicationEffect<'_>,
    ) -> Result<()> {
        self.claims.push(c.clone());
        if self.panic_before {
            panic!("before token");
        }
        if self.before {
            return Err(Error::ReconciliationRequired);
        }
        if self.omit {
            return Ok(());
        }
        e.run()?;
        if self.duplicate {
            assert!(e.run().is_err());
        }
        if self.panic_after {
            panic!("after token");
        }
        if self.after {
            return Err(Error::ReconciliationRequired);
        }
        Ok(())
    }
    fn record_observation(&mut self, o: &ApplicationObservation) -> Result<()> {
        self.observations.push(o.clone());
        if self.panic_ack {
            panic!("ack");
        }
        if self.ack {
            Err(Error::ReconciliationRequired)
        } else {
            Ok(())
        }
    }
}
fn finish(owner: &mut RetainedCandidateApplication<'_>, journal: &mut Journal) {
    for _ in 0..100 {
        match owner.advance(journal).unwrap() {
            ApplicationProgress::Complete => return,
            ApplicationProgress::ReconciliationRequired => {
                panic!("unexpected uncertainty: {:?}", journal.observations)
            }
            _ => {}
        }
    }
    panic!("did not complete");
}
fn prepare<'a>(f: &'a Fixture, m: &'a SnapshotMerge) -> RetainedCandidateApplication<'a> {
    prepare_candidate_application(&f.base, m, &VolumeOperationOptions::default()).unwrap()
}
fn retained(root: &Path, c: &ApplicationChange) -> PathBuf {
    root.join(Path::new(&c.path).parent().unwrap())
        .join(&c.retained_name)
}

#[test]
fn application_real_add_replace_delete_mode_unicode_binary_preserves_originals_and_git() {
    let f = Fixture::new();
    fs::write(f.root.join("unrelated"), b"editor scratch").unwrap();
    let git_index = fs::read(f.root.join(".git/index")).unwrap();
    let head = fs::read(f.root.join(".git/HEAD")).unwrap();
    let original = fs::metadata(f.root.join("app.txt")).unwrap().ino();
    let m = f.merge(&[
        ("app.txt", Some(b"replacement"), false),
        ("delete.txt", None, false),
        ("mode", Some(b"mode\n"), true),
        ("caf\u{e9}-\u{96ea}.bin", Some(&[0, 255, 1]), false),
        ("empty", Some(b""), false),
    ]);
    let mut owner = prepare(&f, &m);
    let manifest = owner.manifest().clone();
    assert!(!manifest.production_authorized);
    assert_eq!(
        owner.before_image("app.txt"),
        Some(b"original\n".as_slice())
    );
    let mut j = Journal::default();
    finish(&mut owner, &mut j);
    assert_eq!(fs::read(f.root.join("app.txt")).unwrap(), b"replacement");
    assert!(!f.root.join("delete.txt").exists());
    assert_eq!(
        fs::metadata(f.root.join("mode")).unwrap().mode() & 0o777,
        0o744
    );
    assert_eq!(
        fs::read(f.root.join("caf\u{e9}-\u{96ea}.bin")).unwrap(),
        [0, 255, 1]
    );
    assert_eq!(fs::metadata(f.root.join("empty")).unwrap().len(), 0);
    let c = manifest
        .changes
        .iter()
        .find(|c| c.path == "app.txt")
        .unwrap();
    assert_eq!(fs::metadata(retained(&f.root, c)).unwrap().ino(), original);
    assert_eq!(fs::read(retained(&f.root, c)).unwrap(), b"original\n");
    assert_eq!(
        fs::read(f.root.join("unrelated")).unwrap(),
        b"editor scratch"
    );
    assert_eq!(fs::read(f.root.join(".git/index")).unwrap(), git_index);
    assert_eq!(fs::read(f.root.join(".git/HEAD")).unwrap(), head);
    assert!(j.observations.iter().all(|o| o.completed));
    assert_eq!(j.claims.len(), j.observations.len());
    let recovery =
        classify_candidate_application(&f.base, &m, &manifest, &VolumeOperationOptions::default())
            .unwrap();
    assert!(recovery.git_unchanged);
    assert!(!recovery.can_resume);
    assert!(!recovery.proves_effect_execution);
    for entry in &recovery.entries {
        let change = manifest
            .changes
            .iter()
            .find(|c| c.path == entry.path)
            .unwrap();
        let expected = if change.before.is_none() {
            ApplicationRecoveryKind::Unknown // no authenticated creation journal supplied
        } else if change.after.is_none() {
            ApplicationRecoveryKind::Displaced
        } else {
            ApplicationRecoveryKind::After
        };
        assert_eq!(entry.kind, expected);
    }
}
#[test]
fn application_new_parent_records_mkdir_and_open_separately_without_chmod() {
    let f = Fixture::new();
    let m = f.merge(&[("one/two/new", Some(b"new"), false)]);
    let mut owner = prepare(&f, &m);
    let mut j = Journal::default();
    finish(&mut owner, &mut j);
    assert_eq!(fs::read(f.root.join("one/two/new")).unwrap(), b"new");
    let parents: Vec<_> = j
        .observations
        .iter()
        .filter(|o| o.claim.kind == ApplicationEffectKind::CreateParent)
        .collect();
    assert_eq!(parents.len(), 2);
    assert!(parents
        .iter()
        .all(|o| o.namespace_returned_success == Some(true) && o.opened_directory.is_some()));
}
#[test]
fn application_before_claim_failure_reuses_exact_claim_and_performs_no_effect() {
    let f = Fixture::new();
    let m = f.merge(&[("new", Some(b"new"), false)]);
    let mut o = prepare(&f, &m);
    let c = o.manifest().changes[0].clone();
    let mut j = Journal {
        before: true,
        ..Journal::default()
    };
    assert!(o.advance(&mut j).is_err());
    assert_eq!(o.progress(), ApplicationProgress::ClaimPending);
    assert!(!retained(&f.root, &c).exists());
    assert!(!f.root.join("new").exists());
    j.before = false;
    finish(&mut o, &mut j);
    assert_eq!(j.claims[0], j.claims[1]);
}
#[test]
fn application_ok_without_token_is_not_completion() {
    let f = Fixture::new();
    let m = f.merge(&[("new", Some(b"new"), false)]);
    let mut o = prepare(&f, &m);
    let mut j = Journal {
        omit: true,
        ..Journal::default()
    };
    assert!(o.advance(&mut j).is_err());
    assert_eq!(o.progress(), ApplicationProgress::ClaimPending);
    assert!(!f.root.join("new").exists());
    j.omit = false;
    finish(&mut o, &mut j);
}
#[test]
fn application_after_effect_claim_failure_retains_stage_and_never_replays() {
    let f = Fixture::new();
    let m = f.merge(&[("new", Some(b"new"), false)]);
    let mut o = prepare(&f, &m);
    let c = o.manifest().changes[0].clone();
    let mut j = Journal {
        after: true,
        ..Journal::default()
    };
    assert_eq!(
        o.advance(&mut j).unwrap(),
        ApplicationProgress::ReconciliationRequired
    );
    assert_eq!(fs::read(retained(&f.root, &c)).unwrap(), b"new");
    assert!(!f.root.join("new").exists());
    j.after = false;
    assert!(o.advance(&mut j).is_err());
    assert_eq!(j.claims.len(), 1);
    assert_eq!(o.progress(), ApplicationProgress::ReconciliationRequired);
}
#[test]
fn application_lost_observation_ack_retries_identical_bytes_after_stop() {
    let f = Fixture::new();
    let m = f.merge(&[("new", Some(b"new"), false)]);
    let mut o = prepare(&f, &m);
    let mut j = Journal {
        ack: true,
        ..Journal::default()
    };
    assert!(o.advance(&mut j).is_err());
    let expected = serde_json::to_vec(o.pending_observation().unwrap()).unwrap();
    o.stop_token().cancel();
    j.ack = false;
    assert!(o.advance(&mut j).is_ok());
    assert_eq!(j.claims.len(), 1);
    assert_eq!(serde_json::to_vec(&j.observations[1]).unwrap(), expected);
    assert!(o.advance(&mut j).is_err());
    assert!(!f.root.join("new").exists());
}
#[test]
fn application_duplicate_token_attempt_poisoned_despite_ignored_error() {
    let f = Fixture::new();
    let m = f.merge(&[("new", Some(b"new"), false)]);
    let mut o = prepare(&f, &m);
    let mut j = Journal {
        duplicate: true,
        ..Journal::default()
    };
    assert_eq!(
        o.advance(&mut j).unwrap(),
        ApplicationProgress::ReconciliationRequired
    );
    assert!(j.observations[0].duplicate_token_attempt);
    assert!(!j.observations[0].completed);
    assert!(o.advance(&mut j).is_err());
}
#[test]
fn application_callback_panics_before_and_after_entry_remain_distinct() {
    let f = Fixture::new();
    let m = f.merge(&[("new", Some(b"new"), false)]);
    let mut o = prepare(&f, &m);
    let mut j = Journal {
        panic_before: true,
        ..Journal::default()
    };
    assert!(o.advance(&mut j).is_err());
    assert_eq!(o.progress(), ApplicationProgress::ClaimPending);
    j.panic_before = false;
    j.panic_after = true;
    assert_eq!(
        o.advance(&mut j).unwrap(),
        ApplicationProgress::ReconciliationRequired
    );
    assert!(j.observations[0].entered);
    assert_eq!(
        j.observations[0].failure.as_deref(),
        Some("callbackUnwound")
    );
}
#[test]
fn application_ack_panic_retains_original_observation() {
    let f = Fixture::new();
    let m = f.merge(&[("new", Some(b"new"), false)]);
    let mut o = prepare(&f, &m);
    let mut j = Journal {
        panic_ack: true,
        ..Journal::default()
    };
    assert!(o.advance(&mut j).is_err());
    let saved = o.pending_observation().unwrap().clone();
    j.panic_ack = false;
    o.advance(&mut j).unwrap();
    assert_eq!(j.observations[1], saved);
    assert_eq!(j.claims.len(), 1);
}
#[test]
fn application_stop_before_first_claim_has_no_filesystem_effect() {
    let f = Fixture::new();
    let m = f.merge(&[("new", Some(b"new"), false)]);
    let mut o = prepare(&f, &m);
    o.stop_token().cancel();
    let mut j = Journal::default();
    assert!(o.advance(&mut j).is_err());
    assert!(j.claims.is_empty());
    assert!(!f.root.join("new").exists());
}
#[test]
fn application_stop_after_creation_preserves_partial_stage_without_install() {
    let f = Fixture::new();
    let m = f.merge(&[("new", Some(b"new"), false)]);
    let mut o = prepare(&f, &m);
    let c = o.manifest().changes[0].clone();
    let _hook = At::new(|stop, p| {
        if p == "stage-created" {
            stop.cancel();
        }
        Ok(())
    });
    let mut j = Journal::default();
    assert_eq!(
        o.advance(&mut j).unwrap(),
        ApplicationProgress::ReconciliationRequired
    );
    assert!(retained(&f.root, &c).exists());
    assert_eq!(fs::metadata(retained(&f.root, &c)).unwrap().len(), 0);
    assert!(!f.root.join("new").exists());
    assert!(!j.observations[0].completed);
}
#[test]
fn application_injected_write_failure_retains_created_inode() {
    let f = Fixture::new();
    let m = f.merge(&[("new", Some(b"new"), false)]);
    let mut o = prepare(&f, &m);
    let c = o.manifest().changes[0].clone();
    let _hook = At::new(|_, p| {
        if p == "stage-write" {
            return Err(std::io::Error::from_raw_os_error(libc::ENOSPC).into());
        }
        Ok(())
    });
    let mut j = Journal::default();
    assert_eq!(
        o.advance(&mut j).unwrap(),
        ApplicationProgress::ReconciliationRequired
    );
    assert!(retained(&f.root, &c).exists());
    assert!(!f.root.join("new").exists());
    assert!(j.observations[0].failure.as_deref().unwrap().contains("28"));
}
#[test]
fn application_injected_sync_boundary_failure_never_installs() {
    let f = Fixture::new();
    let m = f.merge(&[("new", Some(b"new"), false)]);
    let mut o = prepare(&f, &m);
    let c = o.manifest().changes[0].clone();
    let _hook = At::new(|_, p| {
        if p == "stage-synced" {
            return Err(std::io::Error::from_raw_os_error(libc::EIO).into());
        }
        Ok(())
    });
    let mut j = Journal::default();
    assert_eq!(
        o.advance(&mut j).unwrap(),
        ApplicationProgress::ReconciliationRequired
    );
    assert_eq!(fs::read(retained(&f.root, &c)).unwrap(), b"new");
    assert!(!f.root.join("new").exists());
}
#[test]
fn application_deadline_is_original_and_cannot_rearm_after_claim_wait() {
    let f = Fixture::new();
    let m = f.merge(&[("new", Some(b"new"), false)]);
    let mut o = prepare(&f, &m);
    let mut j = Journal {
        before: true,
        ..Journal::default()
    };
    assert!(o.advance(&mut j).is_err());
    o.control.deadline = Instant::now() - Duration::from_millis(1);
    j.before = false;
    assert!(o.advance(&mut j).is_err());
    assert!(o.stop_token().is_cancelled());
    assert_eq!(j.claims.len(), 1);
    assert!(!f.root.join("new").exists());
}
#[test]
fn application_exchange_race_retains_unexpected_displaced_inode_without_restore() {
    let f = Fixture::new();
    let m = f.merge(&[("app.txt", Some(b"candidate"), false)]);
    let mut o = prepare(&f, &m);
    let c = o.manifest().changes[0].clone();
    let mut j = Journal::default();
    o.advance(&mut j).unwrap();
    let root = f.root.clone();
    let _hook = At::new(move |_, p| {
        if p == "namespace-gap" {
            fs::rename(root.join("app.txt"), root.join("editor-held-original")).unwrap();
            fs::write(root.join("app.txt"), b"racing editor").unwrap();
        }
        Ok(())
    });
    assert_eq!(
        o.advance(&mut j).unwrap(),
        ApplicationProgress::ReconciliationRequired
    );
    assert_eq!(fs::read(f.root.join("app.txt")).unwrap(), b"candidate");
    assert_eq!(fs::read(retained(&f.root, &c)).unwrap(), b"racing editor");
    assert_eq!(
        fs::read(f.root.join("editor-held-original")).unwrap(),
        b"original\n"
    );
    assert!(o.pending.as_ref().unwrap().original.is_some());
    assert!(!j.observations.last().unwrap().completed);
    assert!(o.advance(&mut j).is_err());
}
#[test]
fn application_exclusive_add_collision_preserves_editor_and_stage() {
    let f = Fixture::new();
    let m = f.merge(&[("new", Some(b"candidate"), false)]);
    let mut o = prepare(&f, &m);
    let c = o.manifest().changes[0].clone();
    let mut j = Journal::default();
    o.advance(&mut j).unwrap();
    let root = f.root.clone();
    let _hook = At::new(move |_, p| {
        if p == "namespace-gap" {
            fs::write(root.join("new"), b"editor").unwrap();
        }
        Ok(())
    });
    assert_eq!(
        o.advance(&mut j).unwrap(),
        ApplicationProgress::ReconciliationRequired
    );
    assert_eq!(fs::read(f.root.join("new")).unwrap(), b"editor");
    assert_eq!(fs::read(retained(&f.root, &c)).unwrap(), b"candidate");
}
#[test]
fn application_open_displaced_fd_can_change_later_and_recovery_reports_diverged() {
    let f = Fixture::new();
    let m = f.merge(&[("app.txt", Some(b"candidate"), false)]);
    let mut writer = OpenOptions::new()
        .write(true)
        .open(f.root.join("app.txt"))
        .unwrap();
    let mut o = prepare(&f, &m);
    let manifest = o.manifest().clone();
    let mut j = Journal::default();
    finish(&mut o, &mut j);
    writer.seek(SeekFrom::Start(0)).unwrap();
    writer.write_all(b"changed!\n").unwrap();
    writer.sync_all().unwrap();
    let result =
        classify_candidate_application(&f.base, &m, &manifest, &VolumeOperationOptions::default())
            .unwrap();
    assert_eq!(result.entries[0].kind, ApplicationRecoveryKind::Diverged);
    assert_eq!(fs::read(f.root.join("app.txt")).unwrap(), b"candidate");
}
#[test]
fn application_directory_replacement_after_mkdir_is_never_chmodded() {
    let f = Fixture::new();
    let m = f.merge(&[("newdir/file", Some(b"new"), false)]);
    let mut o = prepare(&f, &m);
    let root = f.root.clone();
    let _hook = At::new(move |_, p| {
        if p == "mkdir-returned" {
            fs::rename(root.join("newdir"), root.join("ours-moved")).unwrap();
            fs::create_dir(root.join("newdir")).unwrap();
            fs::set_permissions(root.join("newdir"), fs::Permissions::from_mode(0o500)).unwrap();
        }
        Ok(())
    });
    let mut j = Journal::default();
    assert_eq!(
        o.advance(&mut j).unwrap(),
        ApplicationProgress::ReconciliationRequired
    );
    assert_eq!(
        fs::metadata(f.root.join("newdir")).unwrap().mode() & 0o777,
        0o500
    );
    assert!(!f.root.join("newdir/file").exists());
    assert!(j.observations[0].opened_directory.is_some());
    assert_eq!(j.observations[0].namespace_returned_success, Some(true));
}
#[test]
fn application_parent_replacement_between_stage_and_install_is_refused() {
    let f = Fixture::new();
    fs::create_dir(f.root.join("dir")).unwrap();
    let m = f.merge(&[("dir/new", Some(b"new"), false)]);
    let mut o = prepare(&f, &m);
    let mut j = Journal::default();
    o.advance(&mut j).unwrap();
    fs::rename(f.root.join("dir"), f.root.join("old-dir")).unwrap();
    fs::create_dir(f.root.join("dir")).unwrap();
    assert!(o.advance(&mut j).is_err());
    assert!(!f.root.join("dir/new").exists());
    assert_eq!(j.claims.len(), 1);
}
#[test]
fn application_root_replacement_prevents_next_effect() {
    let f = Fixture::new();
    let m = f.merge(&[("new", Some(b"new"), false)]);
    let mut o = prepare(&f, &m);
    let alternate = f.root.with_file_name(format!(
        "{}-moved",
        f.root.file_name().unwrap().to_str().unwrap()
    ));
    fs::rename(&f.root, &alternate).unwrap();
    fs::create_dir(&f.root).unwrap();
    let mut j = Journal::default();
    assert!(o.advance(&mut j).is_err());
    assert!(j.claims.is_empty());
    fs::remove_dir(&f.root).unwrap();
    fs::rename(alternate, &f.root).unwrap();
}
#[test]
fn application_git_index_change_after_stage_blocks_install() {
    let f = Fixture::new();
    let m = f.merge(&[("new", Some(b"new"), false)]);
    let mut o = prepare(&f, &m);
    let mut j = Journal::default();
    o.advance(&mut j).unwrap();
    let mut index = OpenOptions::new()
        .append(true)
        .open(f.root.join(".git/index"))
        .unwrap();
    index.write_all(b"drift").unwrap();
    assert!(o.advance(&mut j).is_err());
    assert!(!f.root.join("new").exists());
    assert_eq!(j.claims.len(), 1);
}
#[test]
fn application_dirty_affected_file_is_rejected_before_staging() {
    let f = Fixture::new();
    let m = f.merge(&[("app.txt", Some(b"new"), false)]);
    fs::write(f.root.join("app.txt"), b"editor").unwrap();
    assert!(
        prepare_candidate_application(&f.base, &m, &VolumeOperationOptions::default()).is_err()
    );
    assert_eq!(fs::read(f.root.join("app.txt")).unwrap(), b"editor");
}
#[test]
fn application_existing_directory_to_file_is_explicitly_unsupported() {
    let f = Fixture::new();
    fs::create_dir(f.root.join("dir")).unwrap();
    let m = f.merge(&[("dir", Some(b"new"), false)]);
    assert!(
        prepare_candidate_application(&f.base, &m, &VolumeOperationOptions::default()).is_err()
    );
    assert!(f.root.join("dir").is_dir());
}
#[test]
fn application_symlink_and_hardlinked_affected_files_are_rejected() {
    let f = Fixture::new();
    let m = f.merge(&[("app.txt", Some(b"new"), false)]);
    fs::hard_link(f.root.join("app.txt"), f.root.join("hardlink")).unwrap();
    assert!(
        prepare_candidate_application(&f.base, &m, &VolumeOperationOptions::default()).is_err()
    );
    fs::remove_file(f.root.join("hardlink")).unwrap();
    fs::rename(f.root.join("app.txt"), f.root.join("original")).unwrap();
    symlink("original", f.root.join("app.txt")).unwrap();
    assert!(
        prepare_candidate_application(&f.base, &m, &VolumeOperationOptions::default()).is_err()
    );
}
#[test]
fn application_unequal_xattrs_block_install_and_special_modes_block_preparation() {
    let f = Fixture::new();
    let m = f.merge(&[("app.txt", Some(b"new"), false)]);
    let file = File::open(f.root.join("app.txt")).unwrap();
    set_test_xattr(&file, b"exact before metadata");
    let mut owner = prepare(&f, &m);
    let raw = owner.before_xattrs("app.txt").unwrap().to_vec();
    assert!(raw
        .windows(b"exact before metadata".len())
        .any(|w| w == b"exact before metadata"));
    let before_summary = &owner.manifest().changes[0]
        .before
        .as_ref()
        .unwrap()
        .caller_accessible_xattrs;
    assert_eq!(before_summary.sha256, hex::encode(Sha256::digest(&raw)));
    assert_eq!(owner.manifest().before_xattr_bytes, raw.len());
    let stage = retained(&f.root, &owner.manifest().changes[0]);
    let mut journal = Journal::default();
    assert_eq!(
        owner.advance(&mut journal).unwrap(),
        ApplicationProgress::ReconciliationRequired
    );
    assert_eq!(journal.claims.len(), 1);
    assert_eq!(journal.claims[0].kind, ApplicationEffectKind::StageFile);
    assert_eq!(fs::read(f.root.join("app.txt")).unwrap(), b"original\n");
    assert!(stage.exists());
    assert_eq!(owner.before_xattrs("app.txt"), Some(raw.as_slice()));
    assert!(!serde_json::to_string(&journal.observations)
        .unwrap()
        .contains("exact before metadata"));
    assert!(owner.advance(&mut journal).is_err());
    assert_eq!(journal.claims.len(), 1);

    let special = Fixture::new();
    let special_merge = special.merge(&[("app.txt", Some(b"new"), false)]);
    fs::set_permissions(
        special.root.join("app.txt"),
        fs::Permissions::from_mode(0o1644),
    )
    .unwrap();
    assert!(prepare_candidate_application(
        &special.base,
        &special_merge,
        &VolumeOperationOptions::default()
    )
    .is_err());
}
#[test]
fn application_stage_metadata_drift_after_birth_blocks_install() {
    let f = Fixture::new();
    let m = f.merge(&[("new", Some(b"new"), false)]);
    let mut o = prepare(&f, &m);
    let path = retained(&f.root, &o.manifest().changes[0]);
    let _hook = At::new(move |_, p| {
        if p == "stage-metadata-bound" {
            let file = File::open(&path).unwrap();
            assert_eq!(
                unsafe {
                    libc::fsetxattr(
                        file.as_raw_fd(),
                        c"user.codeswitch.test".as_ptr(),
                        b"x".as_ptr().cast(),
                        1,
                        0,
                        0,
                    )
                },
                0
            );
        }
        Ok(())
    });
    let mut j = Journal::default();
    assert_eq!(
        o.advance(&mut j).unwrap(),
        ApplicationProgress::ReconciliationRequired
    );
    assert!(!f.root.join("new").exists());
}
#[test]
fn application_known_case_aliases_are_rejected_before_effects() {
    let f = Fixture::new();
    let m = f.merge(&[("App.txt", Some(b"new"), false)]);
    assert!(
        prepare_candidate_application(&f.base, &m, &VolumeOperationOptions::default()).is_err()
    );
}
#[test]
fn application_mode_removal_clears_all_execute_bits_without_changing_rw_bits() {
    let mut f = Fixture::new();
    fs::set_permissions(f.root.join("mode"), fs::Permissions::from_mode(0o751)).unwrap();
    f.base = capture(&f.root, &["mode".into()], SnapshotLimits::default()).unwrap();
    let m = f.merge(&[("mode", Some(b"mode\n"), false)]);
    let mut o = prepare(&f, &m);
    let mut j = Journal::default();
    finish(&mut o, &mut j);
    assert_eq!(
        fs::metadata(f.root.join("mode")).unwrap().mode() & 0o777,
        0o640
    );
}
#[test]
fn application_recovery_is_read_only_and_rejects_retargeted_auxiliary_names() {
    let f = Fixture::new();
    let m = f.merge(&[("app.txt", Some(b"new"), false)]);
    let mut o = prepare(&f, &m);
    let mut manifest = o.manifest().clone();
    let mut j = Journal::default();
    o.advance(&mut j).unwrap();
    let c = manifest.changes[0].clone();
    let inode = fs::metadata(retained(&f.root, &c)).unwrap().ino();
    let r =
        classify_candidate_application(&f.base, &m, &manifest, &VolumeOperationOptions::default())
            .unwrap();
    assert_eq!(r.entries[0].kind, ApplicationRecoveryKind::Staged);
    assert_eq!(fs::metadata(retained(&f.root, &c)).unwrap().ino(), inode);
    assert_eq!(fs::read(f.root.join("app.txt")).unwrap(), b"original\n");
    manifest.changes[0].retained_name = "unrelated".into();
    assert!(classify_candidate_application(
        &f.base,
        &m,
        &manifest,
        &VolumeOperationOptions::default()
    )
    .is_err());
}
#[test]
fn application_drop_preserves_staged_files_and_latches_original_stop() {
    let f = Fixture::new();
    let m = f.merge(&[("new", Some(b"new"), false)]);
    let mut o = prepare(&f, &m);
    let c = o.manifest().changes[0].clone();
    let stop = o.stop_token();
    o.advance(&mut Journal::default()).unwrap();
    drop(o);
    assert!(stop.is_cancelled());
    assert_eq!(fs::read(retained(&f.root, &c)).unwrap(), b"new");
    assert!(!f.root.join("new").exists());
}
#[test]
fn application_derived_delta_does_not_inherit_preview_fifty_thousand_path_cap() {
    let mut base = Fixture::new().base;
    base.entries = (0..50_001)
        .map(|i| Entry {
            path: format!("old-{i:05}"),
            data: vec![],
            executable: false,
        })
        .collect();
    base.observed.clear();
    base.selected_paths.clear();
    base.limits.max_files = 100_000;
    base.id = content_id(&base.source_head, &base.entries).unwrap();
    let mut changed = base.clone();
    changed.entries.clear();
    changed.id = content_id(&changed.source_head, &changed.entries).unwrap();
    let m = merge_snapshots(
        &base,
        &changed,
        &base,
        SnapshotMergeLimits {
            snapshot: base.limits,
            ..SnapshotMergeLimits::default()
        },
        &VolumeCancellation::default(),
    )
    .unwrap();
    let c = Control::new(&VolumeOperationOptions::default()).unwrap();
    assert_eq!(derive_delta(&base, &m, &c).unwrap().len(), 50_001);
}
#[test]
fn application_stop_during_recovery_does_not_create_or_remove_files() {
    let f = Fixture::new();
    let m = f.merge(&[("new", Some(b"new"), false)]);
    let o = prepare(&f, &m);
    let options = VolumeOperationOptions::default();
    options.cancellation.cancel();
    assert!(classify_candidate_application(&f.base, &m, o.manifest(), &options).is_err());
    assert!(!f.root.join("new").exists());
    assert!(!retained(&f.root, &o.manifest().changes[0]).exists());
}
#[test]
fn application_stop_after_exchange_keeps_both_names_for_reconciliation() {
    let f = Fixture::new();
    let m = f.merge(&[("app.txt", Some(b"new"), false)]);
    let mut o = prepare(&f, &m);
    let c = o.manifest().changes[0].clone();
    let mut j = Journal::default();
    o.advance(&mut j).unwrap();
    let _hook = At::new(|stop, p| {
        if p == "rename-returned" {
            stop.cancel();
        }
        Ok(())
    });
    assert_eq!(
        o.advance(&mut j).unwrap(),
        ApplicationProgress::ReconciliationRequired
    );
    assert_eq!(fs::read(f.root.join("app.txt")).unwrap(), b"new");
    assert_eq!(fs::read(retained(&f.root, &c)).unwrap(), b"original\n");
    assert_eq!(
        j.observations.last().unwrap().namespace_returned_success,
        Some(true)
    );
    assert!(o.advance(&mut j).is_err());
}

#[test]
fn application_created_parent_branch_reuse_is_bounded_and_exact() {
    let f = Fixture::new();
    let m = f.merge(&[
        ("one/a", Some(b"a"), false),
        ("one/deep/b", Some(b"b"), false),
        ("one/z", Some(b"z"), false),
        ("two/c", Some(b"c"), false),
    ]);
    let mut owner = prepare(&f, &m);
    let mut journal = Journal::default();
    finish(&mut owner, &mut journal);
    assert_eq!(
        journal
            .claims
            .iter()
            .filter(|c| c.kind == ApplicationEffectKind::CreateParent)
            .count(),
        3
    );
    assert!(owner.active_ancestors.len() <= MAX_DEPTH);
    for (path, bytes) in [
        ("one/a", b"a"),
        ("one/deep/b", b"b"),
        ("one/z", b"z"),
        ("two/c", b"c"),
    ] {
        assert_eq!(fs::read(f.root.join(path)).unwrap(), bytes);
    }
}
#[test]
fn application_chunk_hashes_match_existing_fingerprint_and_stop_between_chunks() {
    let bytes = vec![0x7f; CHUNK * 3 + 1];
    let control = Control::new(&VolumeOperationOptions::default()).unwrap();
    assert_eq!(
        fingerprint_bytes(&bytes, true, &control).unwrap(),
        FileFingerprint::from_bytes(&bytes, true).unwrap()
    );
    let mut calls = 0;
    let _hook = At::new(move |stop, p| {
        if p == "fingerprint-input" {
            calls += 1;
            if calls == 2 {
                stop.cancel();
            }
        }
        Ok(())
    });
    assert!(fingerprint_bytes(&bytes, false, &control).is_err());
}

#[test]
fn application_recovery_rejects_replaced_original_parent_even_with_same_file_inodes() {
    for applied in [false, true] {
        let mut f = Fixture::new();
        fs::create_dir(f.root.join("dir")).unwrap();
        fs::write(f.root.join("dir/item"), b"before").unwrap();
        f.base = capture(
            &f.root,
            &[PathBuf::from("dir/item")],
            SnapshotLimits::default(),
        )
        .unwrap();
        let m = f.merge(&[("dir/item", Some(b"after"), false)]);
        let mut owner = prepare(&f, &m);
        let manifest = owner.manifest().clone();
        if applied {
            finish(&mut owner, &mut Journal::default());
        }
        let expected = fs::metadata(f.root.join("dir/item")).unwrap().ino();
        fs::rename(f.root.join("dir"), f.root.join("original-dir")).unwrap();
        fs::create_dir(f.root.join("dir")).unwrap();
        for entry in fs::read_dir(f.root.join("original-dir")).unwrap() {
            let entry = entry.unwrap();
            fs::rename(entry.path(), f.root.join("dir").join(entry.file_name())).unwrap();
        }
        assert_eq!(
            fs::metadata(f.root.join("dir/item")).unwrap().ino(),
            expected
        );
        let recovered = classify_candidate_application(
            &f.base,
            &m,
            &manifest,
            &VolumeOperationOptions::default(),
        )
        .unwrap();
        assert_eq!(recovered.entries[0].kind, ApplicationRecoveryKind::Unknown);
        assert!(!recovered.can_resume);
    }
}
#[test]
fn application_existing_depth_limit_accepts_128_components_and_rejects_129() {
    let f = Fixture::new();
    let path = std::iter::repeat_n("x", 128).collect::<Vec<_>>().join("/");
    let m = f.merge(&[(&path, Some(b"deep"), false)]);
    let control = Control::new(&VolumeOperationOptions::default()).unwrap();
    let delta = derive_delta(&f.base, &m, &control).unwrap();
    assert_eq!(delta.len(), 1);
    assert_eq!(delta[0].0.split('/').count(), 128);
    let mut invalid = f.base.clone();
    invalid.entries.push(Entry {
        path: format!("{path}/x"),
        data: b"invalid".to_vec(),
        executable: false,
    });
    invalid.entries.sort_by(|a, b| a.path.cmp(&b.path));
    invalid.id = content_id(&invalid.source_head, &invalid.entries).unwrap();
    assert!(matches!(
        derive_delta(&invalid, &m, &control),
        Err(Error::UnsafePath(_))
    ));
}
#[test]
fn application_deserialized_hash_fields_are_bounded_before_snapshot_hashing() {
    let f = Fixture::new();
    let m = f.merge(&[("new", Some(b"new"), false)]);
    let control = Control::new(&VolumeOperationOptions::default()).unwrap();
    for variant in 0..3 {
        let mut bad = f.base.clone();
        match variant {
            0 => bad.id = "a".repeat(65),
            1 => bad.source_head = Some("b".repeat(41)),
            _ => {
                bad.observed.insert("app.txt".into(), Some("c".repeat(65)));
            }
        }
        assert!(matches!(
            derive_delta(&bad, &m, &control),
            Err(Error::SizeLimit)
        ));
    }
    let mut bad = f.base.clone();
    bad.observed.insert("app.txt".into(), Some("short".into()));
    assert!(matches!(
        derive_delta(&bad, &m, &control),
        Err(Error::SizeLimit)
    ));
}
#[test]
fn application_deadline_wakeup_cancels_original_stop_while_digest_sink_is_waiting() {
    let options = VolumeOperationOptions {
        timeout: Duration::from_millis(40),
        ..VolumeOperationOptions::default()
    };
    let control = Control::new(&options).unwrap();
    let original = options.cancellation.clone();
    let mut entered = false;
    let _hook = At::new(move |stop, point| {
        if point == "digest-write" && !entered {
            entered = true;
            let give_up = Instant::now() + Duration::from_secs(2);
            while !stop.is_cancelled() && Instant::now() < give_up {
                std::thread::sleep(Duration::from_millis(1));
            }
            // No Control::check can run while this write hook is waiting. Only
            // the original nonrenewing wakeup propagates expiry into this token.
            assert!(stop.is_cancelled());
        }
        Ok(())
    });
    assert!(digest(&vec!["bounded"; 64], &control).is_err());
    assert!(original.is_cancelled());
}

fn set_test_xattr(file: &File, value: &[u8]) {
    assert_eq!(
        unsafe {
            libc::fsetxattr(
                file.as_raw_fd(),
                c"user.codeswitch.test".as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
                0,
            )
        },
        0
    );
}
struct FakeXattrs {
    list: Vec<u8>,
    length: usize,
    read_length: Option<usize>,
    list_length: Option<usize>,
    reads: std::cell::Cell<usize>,
    drift: bool,
    fail_read: bool,
}
impl FakeXattrs {
    fn new(list: &[u8], length: usize) -> Self {
        Self {
            list: list.to_vec(),
            length,
            read_length: None,
            list_length: None,
            reads: std::cell::Cell::new(0),
            drift: false,
            fail_read: false,
        }
    }
}
impl XattrReader for FakeXattrs {
    fn list(&self, output: Option<&mut [u8]>) -> Result<usize> {
        if let Some(output) = output {
            if output.len() == self.list.len() {
                output.copy_from_slice(&self.list);
            }
            Ok(self.list_length.unwrap_or(self.list.len()))
        } else {
            Ok(self.list.len())
        }
    }
    fn value(&self, name: &CStr, output: Option<&mut [u8]>) -> Result<usize> {
        if let Some(output) = output {
            let read = self.reads.get();
            self.reads.set(read + 1);
            if self.fail_read {
                return Err(Error::SourceChanged);
            }
            output.fill(name.to_bytes()[0].wrapping_add(if self.drift { read as u8 } else { 0 }));
            Ok(self.read_length.unwrap_or(self.length))
        } else {
            Ok(self.length)
        }
    }
}
fn metadata_control() -> Control {
    Control::new(&VolumeOperationOptions::default()).unwrap()
}

#[test]
fn application_xattr_canonical_order_raw_names_and_zero_values_are_exact() {
    let control = metadata_control();
    let first = read_xattr_image(&FakeXattrs::new(b"z\0\xff\0a\0", 0), &control).unwrap();
    let second = read_xattr_image(&FakeXattrs::new(b"a\0z\0\xff\0", 0), &control).unwrap();
    assert!(images_equal(Some(&first), Some(&second), &control).unwrap());
    assert_eq!(first.summary.count, 3);
    assert_eq!(first.summary.value_bytes, 0);
    assert!(valid_xattr_summary(&first.summary));
    assert_eq!(
        first.summary.sha256,
        hex::encode(Sha256::digest(&first.bytes))
    );
    let empty = read_xattr_image(&FakeXattrs::new(b"", 0), &control).unwrap();
    assert_ne!(empty.summary.sha256, first.summary.sha256);
    assert_eq!(empty.bytes.len(), XATTR_DOMAIN.len() + 4);
}
#[test]
fn application_xattr_decoder_rejects_malformed_duplicate_and_excess_names() {
    let control = metadata_control();
    for list in [b"a".as_slice(), b"\0", b"a\0a\0"] {
        let reader = FakeXattrs::new(list, 0);
        assert!(read_xattr_image(&reader, &control).is_err());
        assert_eq!(reader.reads.get(), 0);
    }
    let mut long = vec![b'a'; XATTR_NAME_BYTES + 1];
    long.push(0);
    assert!(read_xattr_image(&FakeXattrs::new(&long, 0), &control).is_err());
    let names = (0..65)
        .flat_map(|n| format!("n{n}\0").into_bytes())
        .collect::<Vec<_>>();
    assert!(read_xattr_image(&FakeXattrs::new(&names, 0), &control).is_err());
    assert!(read_xattr_image(
        &FakeXattrs::new(&vec![0; XATTR_LIST_BYTES + 1], 0),
        &control
    )
    .is_err());
}
#[test]
fn application_xattr_value_and_aggregate_caps_refuse_before_excess_payload_read() {
    let control = metadata_control();
    let oversized = FakeXattrs::new(b"a\0", XATTR_VALUE_BYTES + 1);
    assert!(read_xattr_image(&oversized, &control).is_err());
    assert_eq!(oversized.reads.get(), 0);
    let aggregate = FakeXattrs::new(b"a\0b\0c\0d\0e\0", XATTR_VALUE_BYTES);
    assert!(read_xattr_image(&aggregate, &control).is_err());
    assert_eq!(aggregate.reads.get(), 4);
    let edge = read_xattr_image(
        &FakeXattrs::new(b"a\0b\0c\0d\0", XATTR_VALUE_BYTES),
        &control,
    )
    .unwrap();
    assert_eq!(edge.summary.value_bytes, XATTR_VALUES_BYTES);
    assert!(valid_xattr_summary(&edge.summary));
}
#[test]
fn application_xattr_query_read_length_errors_and_second_pass_drift_are_rejected() {
    let control = metadata_control();
    let mut list = FakeXattrs::new(b"a\0", 1);
    list.list_length = Some(1);
    assert!(read_xattr_image(&list, &control).is_err());
    let mut value = FakeXattrs::new(b"a\0", 1);
    value.read_length = Some(0);
    assert!(read_xattr_image(&value, &control).is_err());
    let mut error = FakeXattrs::new(b"a\0", 1);
    error.fail_read = true;
    assert!(read_xattr_image(&error, &control).is_err());
    let mut drift = FakeXattrs::new(b"a\0", 1);
    drift.drift = true;
    assert!(observe_xattr_reader(&drift, &control).is_err());
    assert_eq!(drift.reads.get(), 2);
}
#[test]
fn application_xattr_retention_and_deserialized_summary_bounds_are_enforced() {
    assert_eq!(
        retained_xattr_total(XATTR_RETAINED_BYTES - 43, 43).unwrap(),
        XATTR_RETAINED_BYTES
    );
    assert!(retained_xattr_total(XATTR_RETAINED_BYTES - 42, 43).is_err());
    assert!(retained_xattr_total(usize::MAX, 43).is_err());
    assert!(retained_xattr_total(0, XATTR_IMAGE_BYTES + 1).is_err());
    let control = metadata_control();
    let mut summary = read_xattr_image(&FakeXattrs::new(b"a\0", 1), &control)
        .unwrap()
        .summary;
    summary.count = usize::MAX;
    assert!(!valid_xattr_summary(&summary));
    summary.count = 1;
    summary.sha256 = "a".repeat(100_000);
    assert!(!valid_xattr_summary(&summary));
}
#[test]
fn application_original_metadata_change_after_prepare_blocks_first_effect() {
    let f = Fixture::new();
    let m = f.merge(&[("app.txt", Some(b"new"), false)]);
    let mut owner = prepare(&f, &m);
    set_test_xattr(&File::open(f.root.join("app.txt")).unwrap(), b"changed");
    let mut journal = Journal::default();
    assert!(owner.advance(&mut journal).is_err());
    assert!(journal.claims.is_empty());
    assert!(!retained(&f.root, &owner.manifest().changes[0]).exists());
    assert_eq!(fs::read(f.root.join("app.txt")).unwrap(), b"original\n");
}
#[test]
fn application_original_parent_metadata_change_blocks_effect_and_recovery() {
    let f = Fixture::new();
    let m = f.merge(&[("app.txt", Some(b"new"), false)]);
    let mut owner = prepare(&f, &m);
    let manifest = owner.manifest().clone();
    set_test_xattr(&File::open(&f.root).unwrap(), b"directory drift");
    let mut journal = Journal::default();
    assert!(owner.advance(&mut journal).is_err());
    assert!(journal.claims.is_empty());
    let recovery =
        classify_candidate_application(&f.base, &m, &manifest, &VolumeOperationOptions::default())
            .unwrap();
    assert_eq!(recovery.entries[0].kind, ApplicationRecoveryKind::Unknown);
}
#[test]
fn application_stage_metadata_change_after_ack_is_rejected_before_install_claim() {
    let f = Fixture::new();
    let m = f.merge(&[("new", Some(b"new"), false)]);
    let mut owner = prepare(&f, &m);
    let stage = retained(&f.root, &owner.manifest().changes[0]);
    let mut journal = Journal::default();
    assert_eq!(
        owner.advance(&mut journal).unwrap(),
        ApplicationProgress::Advancing
    );
    set_test_xattr(&File::open(stage).unwrap(), b"changed after ack");
    assert!(owner.advance(&mut journal).is_err());
    assert_eq!(journal.claims.len(), 1);
    assert!(!f.root.join("new").exists());
}
#[test]
fn application_namespace_claim_gate_never_performs_full_metadata_io() {
    struct Gate {
        journal: Journal,
    }
    impl ApplicationJournal for Gate {
        fn with_claim(
            &mut self,
            c: &ApplicationClaim,
            e: &mut ClaimedApplicationEffect<'_>,
        ) -> Result<()> {
            self.journal.claims.push(c.clone());
            NAMESPACE_GATE.with(|v| v.set(c.kind != ApplicationEffectKind::StageFile));
            let result = e.run();
            NAMESPACE_GATE.with(|v| v.set(false));
            result
        }
        fn record_observation(&mut self, o: &ApplicationObservation) -> Result<()> {
            self.journal.observations.push(o.clone());
            Ok(())
        }
    }
    let f = Fixture::new();
    let m = f.merge(&[
        ("app.txt", Some(b"new"), false),
        ("created/dir/file", Some(b"added"), false),
        ("delete.txt", None, false),
    ]);
    let mut owner = prepare(&f, &m);
    let mut gate = Gate {
        journal: Journal::default(),
    };
    let mut completed = false;
    for _ in 0..20 {
        let status = owner.advance(&mut gate).unwrap();
        assert_ne!(status, ApplicationProgress::ReconciliationRequired);
        if status == ApplicationProgress::Complete {
            completed = true;
            break;
        }
    }
    assert!(completed);
    assert!(gate
        .journal
        .observations
        .iter()
        .filter(|o| o.claim.kind == ApplicationEffectKind::CreateParent)
        .all(|o| o.opened_directory_metadata.is_some() && !o.directory_creation_identity_proven));
    assert!(gate
        .journal
        .claims
        .iter()
        .any(|c| c.kind == ApplicationEffectKind::CreateParent));
}
#[test]
fn application_created_metadata_needs_authenticated_observations_for_recovery() {
    let f = Fixture::new();
    let m = f.merge(&[
        ("new", Some(b"new"), false),
        ("newdir/file", Some(b"nested"), false),
    ]);
    let mut owner = prepare(&f, &m);
    let manifest = owner.manifest().clone();
    let before =
        classify_candidate_application(&f.base, &m, &manifest, &VolumeOperationOptions::default())
            .unwrap();
    assert_eq!(
        before
            .entries
            .iter()
            .find(|e| e.path == "new")
            .unwrap()
            .kind,
        ApplicationRecoveryKind::Before
    );
    let mut journal = Journal::default();
    finish(&mut owner, &mut journal);
    let recovery =
        classify_candidate_application(&f.base, &m, &manifest, &VolumeOperationOptions::default())
            .unwrap();
    assert!(recovery
        .entries
        .iter()
        .all(|e| e.kind == ApplicationRecoveryKind::Unknown && e.target.is_some()));
    assert!(!recovery.can_resume && !recovery.proves_effect_execution);
}
#[test]
fn application_xattr_stop_during_payload_observation_prevents_effects() {
    let f = Fixture::new();
    let m = f.merge(&[("app.txt", Some(b"new"), false)]);
    let _hook = At::new(|stop, point| {
        if point == "xattr-value-read" {
            stop.cancel();
        }
        Ok(())
    });
    let result = prepare_candidate_application(&f.base, &m, &VolumeOperationOptions::default());
    assert!(matches!(result, Err(Error::HelperInterrupted(_))));
    assert_eq!(fs::read(f.root.join("app.txt")).unwrap(), b"original\n");
    assert!(!fs::read_dir(&f.root).unwrap().any(|e| e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(".codeswitch-application-")));
}
#[test]
fn application_xattr_absolute_expiry_interrupts_second_observation_without_retry() {
    let options = VolumeOperationOptions {
        timeout: Duration::from_millis(100),
        ..VolumeOperationOptions::default()
    };
    let control = Control::new(&options).unwrap();
    let mut sized = 0;
    let _hook = At::new(move |stop, point| {
        if point == "xattr-value-sized" {
            sized += 1;
        }
        if point == "xattr-value-sized" && sized == 2 {
            let until = Instant::now() + Duration::from_secs(1);
            while !stop.is_cancelled() && Instant::now() < until {
                std::thread::yield_now();
            }
        }
        Ok(())
    });
    let reader = FakeXattrs::new(b"a\0", 1);
    assert!(matches!(
        observe_xattr_reader(&reader, &control),
        Err(Error::HelperInterrupted(_))
    ));
    assert_eq!(reader.reads.get(), 1);
}

#[test]
fn application_delete_preserves_arbitrary_accessible_xattrs_and_original_fd() {
    let f = Fixture::new();
    let m = f.merge(&[("delete.txt", None, false)]);
    let original = File::open(f.root.join("delete.txt")).unwrap();
    set_test_xattr(&original, b"arbitrary original metadata");
    let original_id = identity(&original.metadata().unwrap());
    let control = metadata_control();
    let exact = observe_xattrs(&original, &control).unwrap();
    let mut owner = prepare(&f, &m);
    let manifest = owner.manifest().clone();
    assert_eq!(
        owner.before_xattrs("delete.txt"),
        Some(exact.bytes.as_slice())
    );
    assert_eq!(
        owner.before_xattrs("delete.txt").unwrap().as_ptr(),
        owner.before_xattrs("delete.txt").unwrap().as_ptr()
    );
    let mut journal = Journal::default();
    finish(&mut owner, &mut journal);
    let displaced = File::open(retained(&f.root, &manifest.changes[0])).unwrap();
    assert_eq!(identity(&displaced.metadata().unwrap()), original_id);
    let actual = observe_xattrs(&displaced, &control).unwrap();
    assert!(images_equal(Some(&exact), Some(&actual), &control).unwrap());
    let recovery =
        classify_candidate_application(&f.base, &m, &manifest, &VolumeOperationOptions::default())
            .unwrap();
    assert_eq!(recovery.entries[0].kind, ApplicationRecoveryKind::Displaced);
    set_test_xattr(&original, b"later external edit");
    let changed =
        classify_candidate_application(&f.base, &m, &manifest, &VolumeOperationOptions::default())
            .unwrap();
    assert_eq!(changed.entries[0].kind, ApplicationRecoveryKind::Diverged);
    assert!(retained(&f.root, &manifest.changes[0]).exists());
}
#[test]
fn application_created_parent_metadata_drift_after_ack_prevents_next_effect() {
    let f = Fixture::new();
    let m = f.merge(&[("created/file", Some(b"added"), false)]);
    let mut owner = prepare(&f, &m);
    let mut journal = Journal::default();
    assert_eq!(
        owner.advance(&mut journal).unwrap(),
        ApplicationProgress::Advancing
    );
    assert_eq!(journal.claims[0].kind, ApplicationEffectKind::CreateParent);
    assert!(journal.observations[0].opened_directory_metadata.is_some());
    set_test_xattr(
        &File::open(f.root.join("created")).unwrap(),
        b"changed after creation",
    );
    assert!(owner.advance(&mut journal).is_err());
    assert_eq!(journal.claims.len(), 1);
    assert!(!f.root.join("created/file").exists());
    assert!(f.root.join("created").exists());
}

#[test]
fn application_created_directory_durable_metadata_is_actual_and_ack_retry_is_exact() {
    let f = Fixture::new();
    let m = f.merge(&[("created/file", Some(b"added"), false)]);
    let mut owner = prepare(&f, &m);
    let created = f.root.join("created");
    let changed = created.clone();
    // An independent actor changes the synthetic directory before the no-follow
    // open. The observation must record this actual mode, not mkdir's 0755.
    let hook = At::new(move |_, point| {
        if point == "mkdir-returned" {
            fs::set_permissions(&changed, fs::Permissions::from_mode(0o700)).unwrap();
        }
        Ok(())
    });
    let mut journal = Journal {
        ack: true,
        ..Journal::default()
    };
    assert!(owner.advance(&mut journal).is_err());
    drop(hook);
    assert_eq!(owner.progress(), ApplicationProgress::ObservationPending);
    let observation = owner.pending_observation().unwrap().clone();
    assert!(observation.completed);
    assert_eq!(observation.claim.path, "created");
    assert!(!observation.directory_creation_identity_proven);
    let recorded = observation.opened_directory_metadata.as_ref().unwrap();
    let held = owner
        .pending
        .as_ref()
        .unwrap()
        .opened_directory
        .as_ref()
        .unwrap();
    let actual = held.metadata().unwrap();
    let xattrs = observe_xattrs(held, &metadata_control()).unwrap();
    assert_eq!(recorded.identity, identity(&actual));
    assert_eq!(recorded.mode, actual.mode() & 0o777);
    assert_eq!(recorded.mode, 0o700);
    assert_eq!((recorded.uid, recorded.gid), (actual.uid(), actual.gid()));
    assert_eq!(recorded.caller_accessible_xattrs, xattrs.summary);
    assert_eq!(
        observation.opened_directory.as_ref(),
        Some(&recorded.identity)
    );
    let serialized = serde_json::to_vec(&observation).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&serialized).unwrap();
    assert_eq!(
        json["openedDirectoryMetadata"]["mode"],
        serde_json::json!(0o700)
    );
    assert_eq!(
        json["openedDirectoryMetadata"]["uid"],
        serde_json::json!(actual.uid())
    );
    assert_eq!(
        json["openedDirectoryMetadata"]["gid"],
        serde_json::json!(actual.gid())
    );
    assert_eq!(
        json["openedDirectoryMetadata"]["callerAccessibleXattrs"]["sha256"],
        serde_json::json!(xattrs.summary.sha256)
    );
    // Lost-ACK retry is history-only, even when the actual directory changes and
    // Stop is sticky. It must not sample again or execute another mkdir.
    fs::set_permissions(&created, fs::Permissions::from_mode(0o750)).unwrap();
    owner.stop_token().cancel();
    journal.ack = false;
    owner.advance(&mut journal).unwrap();
    assert_eq!(journal.claims.len(), 1);
    assert_eq!(journal.observations.len(), 2);
    assert_eq!(
        serde_json::to_vec(&journal.observations[0]).unwrap(),
        serialized
    );
    assert_eq!(
        serde_json::to_vec(&journal.observations[1]).unwrap(),
        serialized
    );
    assert_eq!(fs::metadata(&created).unwrap().mode() & 0o777, 0o750);
    assert!(!created.join("file").exists());
}

#[path = "candidate_application_recovery_tests.rs"]
mod creation_recovery;
