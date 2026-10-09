use super::*;
use std::{
    cell::{Cell, RefCell},
    os::fd::AsFd,
    os::unix::fs::symlink,
};
type CheckHook = Box<dyn FnMut(usize)>;
type EffectHook = Box<dyn FnMut(&str) -> Result<()>>;
thread_local! {
    static CHECKS: Cell<usize> = const { Cell::new(0) };
    static HOOK: RefCell<Option<CheckHook>> = const { RefCell::new(None) };
    static EFFECT: RefCell<Option<EffectHook>> = const { RefCell::new(None) };
    static SPACE: Cell<Option<(u64,u64)>> = const { Cell::new(None) };
}
pub(super) fn checkpoint() {
    let n = CHECKS.get() + 1;
    CHECKS.set(n);
    HOOK.with_borrow_mut(|hook| {
        if let Some(hook) = hook {
            hook(n);
        }
    });
}
pub(super) fn effect(stage: &str) -> Result<()> {
    EFFECT.with_borrow_mut(|hook| hook.as_mut().map_or(Ok(()), |hook| hook(stage)))
}
pub(super) fn space_override() -> Option<(u64, u64)> {
    SPACE.get()
}
struct Hooks;
impl Hooks {
    fn check(hook: impl FnMut(usize) + 'static) -> Self {
        HOOK.with_borrow_mut(|h| *h = Some(Box::new(hook)));
        Self
    }
    fn effect(hook: impl FnMut(&str) -> Result<()> + 'static) -> Self {
        EFFECT.with_borrow_mut(|h| *h = Some(Box::new(hook)));
        Self
    }
    fn space(unit: u64, blocks: u64) -> Self {
        SPACE.set(Some((unit, blocks)));
        Self
    }
}
impl Drop for Hooks {
    fn drop(&mut self) {
        HOOK.with_borrow_mut(|h| *h = None);
        EFFECT.with_borrow_mut(|h| *h = None);
        SPACE.set(None);
        CHECKS.set(0);
    }
}
struct Fixture {
    _temp: tempfile::TempDir,
    parent: PathBuf,
    id: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path().canonicalize().unwrap();
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
        Self {
            _temp: temp,
            parent,
            id: Uuid::new_v4(),
        }
    }
    fn owner(&self) -> RetainedSnapshotMaterializer {
        self.owner_policy(SnapshotMaterializationPolicy::default())
    }
    fn owner_policy(&self, policy: SnapshotMaterializationPolicy) -> RetainedSnapshotMaterializer {
        RetainedSnapshotMaterializer::from_held_parent(
            &self.parent,
            File::open(&self.parent).unwrap().as_fd(),
            self.id,
            policy,
        )
        .unwrap()
    }
    fn destination(&self) -> PathBuf {
        self.parent.join(format!("validation-{}", self.id))
    }
}
fn snapshot(files: &[(&str, &[u8], bool)]) -> Snapshot {
    let mut entries = files
        .iter()
        .map(|(p, b, x)| Entry {
            path: (*p).into(),
            data: b.to_vec(),
            executable: *x,
        })
        .collect::<Vec<_>>();
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Snapshot {
        version: 1,
        id: content_id(&None, &entries).unwrap(),
        source_root: "/unused-source".into(),
        source_identity: (0, 0),
        source_head: None,
        selected_paths: entries.iter().map(|e| e.path.clone()).collect(),
        observed: entries.iter().map(|e| (e.path.clone(), None)).collect(),
        entries,
        limits: SnapshotLimits::default(),
    }
}
fn options() -> VolumeOperationOptions {
    VolumeOperationOptions {
        timeout: Duration::from_secs(30),
        ..Default::default()
    }
}

#[test]
fn generated_repository_interoperates_with_existing_baseline_and_has_exact_tree_commit_index() {
    let f = Fixture::new();
    let snap = snapshot(&[
        ("a.txt", b"alpha\n", false),
        ("a/sub", b"nested", false),
        ("empty", b"", false),
        ("script.sh", b"#!/bin/sh\nexit 0\n", true),
        ("utf8/é.txt", b"\x00\xffbinary", false),
    ]);
    let legacy = f.parent.join("legacy");
    let expected = materialize(&snap, &legacy).unwrap();
    let mut owner = f.owner();
    let options = options();
    let observed = owner.materialize(&snap, &options).unwrap().clone();
    let reopened = reopen_baseline(&snap, &f.destination()).unwrap();
    assert_eq!(reopened.baseline_tree, expected.baseline_tree);
    assert_eq!(reopened.baseline_commit, expected.baseline_commit);
    assert_eq!(observed.repository.baseline_tree, expected.baseline_tree);
    assert_eq!(observed.capture_digest, snap.capture_digest().unwrap());
    assert_eq!(observed.worktree_files, snap.file_count());
    assert!(!observed.execution_available);
    assert!(observed.charged_bytes <= observed.estimated_charged_bytes);
    assert!(observed.written_bytes < observed.charged_bytes);
    let old = git2::Index::open(&legacy.join(".git/index")).unwrap();
    let new = git2::Index::open(&f.destination().join(".git/index")).unwrap();
    assert_eq!(old.len(), new.len());
    for (a, b) in old.iter().zip(new.iter()) {
        assert_eq!((a.path, a.id, a.mode), (b.path, b.id, b.mode));
    }
    let repo = Repository::open(f.destination()).unwrap();
    let mut status = git2::StatusOptions::new();
    status.include_untracked(true).update_index(false);
    assert!(repo.statuses(Some(&mut status)).unwrap().is_empty());
    owner.verify(&snap, &options).unwrap();
    let encoded = serde_json::to_value(&observed).unwrap();
    let _data: SnapshotMaterializationObservation = serde_json::from_value(encoded).unwrap();
}
#[test]
fn captured_untracked_files_become_tracked_and_selected_deletions_stay_absent() {
    let f = Fixture::new();
    let base = snapshot(&[("app", b"old", false), ("deleted", b"gone", false)]);
    let source = f.parent.join("source");
    materialize(&base, &source).unwrap();
    fs::write(source.join("app"), b"edited exact bytes").unwrap();
    fs::remove_file(source.join("deleted")).unwrap();
    fs::write(source.join("untracked"), b"new file").unwrap();
    fs::set_permissions(source.join("untracked"), fs::Permissions::from_mode(0o700)).unwrap();
    let snap = capture(
        &source,
        &["app".into(), "deleted".into(), "untracked".into()],
        SnapshotLimits::default(),
    )
    .unwrap();
    let mut owner = f.owner();
    owner.materialize(&snap, &options()).unwrap();
    let root = f.destination();
    assert!(!root.join("deleted").exists());
    assert_eq!(fs::read(root.join("app")).unwrap(), b"edited exact bytes");
    let index = git2::Index::open(&root.join(".git/index")).unwrap();
    assert_eq!(index.len(), 2);
    assert_eq!(
        index.get_path(Path::new("untracked"), 0).unwrap().mode,
        0o100755
    );
    reopen_baseline(&snap, &root).unwrap();
}
#[test]
fn empty_snapshot_is_a_valid_independent_clean_repository() {
    let f = Fixture::new();
    let snap = snapshot(&[]);
    let mut owner = f.owner();
    owner.materialize(&snap, &options()).unwrap();
    let reopened = reopen_baseline(&snap, &f.destination()).unwrap();
    assert_eq!(
        reopened.baseline_tree,
        "4b825dc642cb6eb9a060e54bf8d69288fbee4904"
    );
    assert_eq!(
        git2::Index::open(&f.destination().join(".git/index"))
            .unwrap()
            .len(),
        0
    );
}
#[test]
fn duplicate_blob_storage_is_shared_without_dropping_worktree_paths() {
    let f = Fixture::new();
    let snap = snapshot(&[("a", b"same", false), ("b", b"same", true)]);
    let mut owner = f.owner();
    owner.materialize(&snap, &options()).unwrap();
    assert_eq!(
        owner
            .files
            .keys()
            .filter(|p| p.starts_with(".git/objects/"))
            .count(),
        3
    );
    assert_eq!(
        fs::read(f.destination().join("a")).unwrap(),
        fs::read(f.destination().join("b")).unwrap()
    );
    reopen_baseline(&snap, &f.destination()).unwrap();
}
#[test]
fn wrong_parent_fd_noncanonical_path_and_nonprivate_parent_are_rejected_without_effects() {
    let f = Fixture::new();
    let other = Fixture::new();
    let fd = File::open(&other.parent).unwrap();
    assert!(RetainedSnapshotMaterializer::from_held_parent(
        &f.parent,
        fd.as_fd(),
        f.id,
        SnapshotMaterializationPolicy::default()
    )
    .is_err());
    let fd = File::open(&f.parent).unwrap();
    assert!(RetainedSnapshotMaterializer::from_held_parent(
        &f.parent.join("."),
        fd.as_fd(),
        f.id,
        SnapshotMaterializationPolicy::default()
    )
    .is_err());
    fs::set_permissions(&f.parent, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(RetainedSnapshotMaterializer::from_held_parent(
        &f.parent,
        fd.as_fd(),
        f.id,
        SnapshotMaterializationPolicy::default()
    )
    .is_err());
    assert!(!f.destination().exists());
}
#[test]
fn parent_replacement_after_construction_is_not_reopened_or_adopted() {
    let f = Fixture::new();
    let mut owner = f.owner();
    let original = owner.parent.directory.metadata().unwrap().ino();
    let moved = f.parent.with_extension("held-original");
    fs::rename(&f.parent, &moved).unwrap();
    fs::create_dir(&f.parent).unwrap();
    fs::set_permissions(&f.parent, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(owner
        .materialize(&snapshot(&[("a", b"a", false)]), &options())
        .is_err());
    assert_eq!(owner.parent.directory.metadata().unwrap().ino(), original);
    assert!(!owner.retention().mutation_attempted);
    assert!(!f.destination().exists());
    fs::remove_dir(&f.parent).unwrap();
    fs::rename(moved, &f.parent).unwrap();
}
#[test]
fn existing_destination_is_preserved_and_never_grants_a_live_result() {
    let f = Fixture::new();
    fs::create_dir(f.destination()).unwrap();
    fs::write(f.destination().join("existing"), b"keep").unwrap();
    let mut owner = f.owner();
    assert!(matches!(
        owner.materialize(&snapshot(&[]), &options()),
        Err(Error::DestinationExists)
    ));
    assert!(owner.retention().mutation_attempted);
    assert!(!owner.retention().root_held);
    assert_eq!(fs::read(f.destination().join("existing")).unwrap(), b"keep");
    assert!(matches!(
        owner.materialize(&snapshot(&[]), &options()),
        Err(Error::ReconciliationRequired)
    ));
}
#[test]
fn root_creation_failure_retains_parent_and_partial_tree_without_cleanup_or_retry() {
    for opened in [false, true] {
        let f = Fixture::new();
        let mut owner = f.owner();
        let _hooks = Hooks::effect(move |stage| {
            if stage == if opened { "rootOpened" } else { "rootCreated" } {
                Err(Error::Integrity)
            } else {
                Ok(())
            }
        });
        assert!(owner.materialize(&snapshot(&[]), &options()).is_err());
        assert!(f.destination().is_dir());
        assert_eq!(owner.retention().root_held, opened);
        assert!(owner.observation().is_none());
        drop(owner);
        assert!(f.destination().is_dir());
    }
}
#[test]
fn file_creation_failure_retains_original_file_fd_and_drop_does_not_cleanup() {
    let f = Fixture::new();
    let mut owner = f.owner();
    let _hooks = Hooks::effect(|stage| {
        if stage == "fileOpened" {
            Err(Error::Integrity)
        } else {
            Ok(())
        }
    });
    assert!(owner
        .materialize(&snapshot(&[("a", b"bytes", false)]), &options())
        .is_err());
    assert!(owner.retention().root_held && owner.retention().partial_file_held);
    assert!(owner
        .partial_file
        .as_ref()
        .unwrap()
        .metadata()
        .unwrap()
        .is_file());
    drop(owner);
    assert!(f.destination().join("a").exists());
}
#[test]
fn panic_after_open_keeps_partial_handles_and_never_publishes_success() {
    let f = Fixture::new();
    let mut owner = f.owner();
    let _hooks = Hooks::effect(|stage| {
        if stage == "fileOpened" {
            panic!("synthetic write-boundary panic")
        };
        Ok(())
    });
    assert!(owner
        .materialize(&snapshot(&[("a", b"bytes", false)]), &options())
        .is_err());
    assert!(owner.retention().partial_file_held);
    assert!(owner.observation().is_none());
}
#[test]
fn root_replacement_cannot_redirect_writes_to_an_outside_tree() {
    let f = Fixture::new();
    let outside = Fixture::new();
    let original = f.destination();
    let moved = f.parent.join("moved-root");
    let outside_path = outside.parent.clone();
    let _hooks = Hooks::effect(move |stage| {
        if stage == "rootOpened" {
            fs::rename(&original, &moved)?;
            symlink(&outside_path, &original)?;
        }
        Ok(())
    });
    let mut owner = f.owner();
    assert!(owner
        .materialize(&snapshot(&[("a", b"bytes", false)]), &options())
        .is_err());
    assert!(owner.retention().root_held);
    assert!(!outside.parent.join("a").exists());
    assert!(owner.observation().is_none());
}
#[test]
fn cancellation_before_start_and_mid_file_has_no_result_and_no_replay() {
    let f = Fixture::new();
    let mut owner = f.owner();
    let opts = options();
    opts.cancellation.cancel();
    assert!(owner.materialize(&snapshot(&[]), &opts).is_err());
    assert!(!owner.retention().mutation_attempted);
    assert!(!f.destination().exists());
    let f = Fixture::new();
    let mut owner = f.owner();
    let opts = options();
    let stop = opts.cancellation.clone();
    let path = f.destination().join("large");
    let _hooks = Hooks::check(move |_| {
        if fs::metadata(&path).is_ok_and(|m| m.len() >= CHUNK as u64) {
            stop.cancel();
        }
    });
    let bytes = vec![9; CHUNK * 4];
    assert!(owner
        .materialize(&snapshot(&[("large", &bytes, false)]), &opts)
        .is_err());
    assert!(owner.retention().partial_file_held);
    assert!(fs::metadata(f.destination().join("large")).unwrap().len() < (CHUNK * 4) as u64);
    assert!(owner.observation().is_none());
    assert!(matches!(
        owner.materialize(&snapshot(&[]), &options()),
        Err(Error::ReconciliationRequired)
    ));
}
#[test]
fn expired_original_budget_cannot_be_reset_by_materialize_or_verify() {
    let f = Fixture::new();
    let mut owner = f.owner();
    let snap = snapshot(&[("a", b"a", false)]);
    let opts = options();
    owner.materialize(&snap, &opts).unwrap();
    owner.control.as_mut().unwrap().deadline = Instant::now() - Duration::from_secs(1);
    assert!(owner.verify(&snap, &options()).is_err());
    assert!(opts.cancellation.is_cancelled());
    assert!(matches!(
        owner.materialize(&snap, &options()),
        Err(Error::ReconciliationRequired)
    ));
    let f = Fixture::new();
    let mut owner = f.owner();
    let opts = VolumeOperationOptions {
        timeout: Duration::ZERO,
        ..options()
    };
    assert!(owner.materialize(&snap, &opts).is_err());
    assert!(!f.destination().exists());
    assert!(opts.cancellation.is_cancelled());
}
#[test]
fn secondary_stop_propagates_during_existing_snapshot_hashing_phase() {
    let original = VolumeCancellation::default();
    let secondary = VolumeCancellation::default();
    let control = Control {
        stop: original.clone(),
        secondary_stop: Some(secondary.clone()),
        deadline: Instant::now() + Duration::from_secs(5),
    };
    let _wake = DeadlineWake::start(&control).unwrap();
    secondary.cancel();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !original.is_cancelled() && Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert!(original.is_cancelled());
}
#[test]
fn fresh_verification_rejects_changed_bytes_modes_extra_files_index_and_root() {
    for mode in 0..5 {
        let f = Fixture::new();
        let mut owner = f.owner();
        let snap = snapshot(&[("a", b"exact", false)]);
        let opts = options();
        owner.materialize(&snap, &opts).unwrap();
        match mode {
            0 => fs::write(f.destination().join("a"), b"other").unwrap(),
            1 => fs::set_permissions(f.destination().join("a"), fs::Permissions::from_mode(0o700))
                .unwrap(),
            2 => fs::write(f.destination().join("extra"), b"x").unwrap(),
            3 => fs::write(f.destination().join(".git/index"), b"wrong").unwrap(),
            _ => {
                fs::rename(f.destination(), f.parent.join("original")).unwrap();
                fs::create_dir(f.destination()).unwrap();
            }
        }
        assert!(owner.verify(&snap, &opts).is_err(), "mutation {mode}");
    }
}
#[test]
fn policy_and_available_space_are_checked_before_any_mutation() {
    for limited_space in [false, true] {
        let f = Fixture::new();
        let _hooks = limited_space.then(|| Hooks::space(4096, MIN_RESERVE / 4096));
        let policy = if limited_space {
            SnapshotMaterializationPolicy::default()
        } else {
            SnapshotMaterializationPolicy {
                max_charged_bytes: 1,
                ..Default::default()
            }
        };
        let mut owner = f.owner_policy(policy);
        assert!(owner
            .materialize(&snapshot(&[("a", b"a", false)]), &options())
            .is_err());
        assert!(!owner.retention().mutation_attempted);
        assert!(!f.destination().exists());
    }
}
#[test]
fn reserve_loss_between_preflight_and_write_retains_uncertainty_and_stops_writes() {
    let f = Fixture::new();
    let _hooks = Hooks::effect(|stage| {
        if stage == "rootOpened" {
            SPACE.set(Some((4096, MIN_RESERVE / 4096)));
        }
        Ok(())
    });
    let mut owner = f.owner();
    assert!(owner
        .materialize(&snapshot(&[("a", b"a", false)]), &options())
        .is_err());
    assert!(owner.retention().root_held);
    assert!(owner.observation().is_none());
    assert!(!f.destination().join("a").exists());
}
#[test]
fn accounting_uses_fundamental_units_and_checks_every_arithmetic_boundary() {
    let apfs = space_from_units(4096, 1_048_576, 100).unwrap();
    assert_eq!((apfs.block, apfs.bytes), (4096, 409600));
    let external = space_from_units(131072, 1_048_576, 100).unwrap();
    assert_eq!((external.block, external.bytes), (131072, 13107200));
    assert!(space_from_units(4096, 1_048_576, u64::MAX).is_err());
    assert!(space_from_units(0, 1_048_576, 100).is_err());
    assert!(space_from_units(513, 1_048_576, 100).is_err());
    assert!(round(u64::MAX, 4096).is_err());
    assert!(add(u64::MAX, 1).is_err());
    let control = Control::new(&options()).unwrap();
    let original = snapshot(&[("a", b"a", false)]);
    let tree = MaterializationInput::Captured(&original).tree().unwrap();
    let plan = Plan::build(&tree, "/unused".into(), &control).unwrap();
    assert!(plan.estimate(u64::MAX).is_err());
}
#[test]
fn write_enforcement_cannot_exceed_charged_policy_even_if_preflight_were_larger() {
    let f = Fixture::new();
    let mut file = File::create(f.parent.join("bounded")).unwrap();
    let control = Control::new(&options()).unwrap();
    let mut account = Accounting {
        charged: 0,
        written: 0,
        block: 4096,
        estimate: 64 * 1024,
        before: 0,
    };
    let mut output = Output {
        gate: None,
        failed: false,
        file: &mut file,
        control: &control,
        account: &mut account,
        policy: SnapshotMaterializationPolicy {
            max_charged_bytes: 4096,
            ..Default::default()
        },
        size: 0,
        digest: Sha256::new(),
    };
    output.bytes(&[1; 4096]).unwrap();
    assert!(output.bytes(&[2; 1]).is_err());
    assert_eq!(file.metadata().unwrap().len(), 4096);
    assert_eq!(account.charged, 4096);
}
#[test]
fn invalid_snapshot_paths_and_hashes_never_create_a_destination() {
    for invalid in [false, true] {
        let f = Fixture::new();
        let mut snap = snapshot(&[("a", b"a", false)]);
        if invalid {
            snap.entries[0].path = "../escape".into();
            snap.id = content_id(&None, &snap.entries).unwrap();
        } else {
            snap.id = "0".repeat(64);
        }
        let mut owner = f.owner();
        assert!(owner.materialize(&snap, &options()).is_err());
        assert!(!owner.retention().mutation_attempted);
        assert!(!f.destination().exists());
    }
}
#[test]
fn filesystem_alias_collision_fails_closed_without_successful_partial_adoption() {
    let f = Fixture::new();
    let snap = snapshot(&[("Case/a", b"a", false), ("case/b", b"b", false)]);
    let mut owner = f.owner();
    let result = owner.materialize(&snap, &options());
    if result.is_ok() {
        reopen_baseline(&snap, &f.destination()).unwrap();
    } else {
        assert!(owner.observation().is_none());
        assert!(owner.retention().root_held);
    }
}

#[path = "snapshot_merged_materialization_tests.rs"]
mod merged_tests;

#[path = "snapshot_materialization_gate_tests.rs"]
mod mutation_gate_tests;
