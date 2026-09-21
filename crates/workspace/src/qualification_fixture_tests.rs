use super::*;
use std::{
    cell::Cell,
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    sync::{Arc, Barrier},
    thread,
};

fn assert_cancelled<T>(result: Result<T>) {
    assert!(matches!(
        result,
        Err(Error::HelperInterrupted(HelperInterruption::Cancelled))
    ));
}

fn held_parent(f: &Fixture) -> HeldQualificationParent {
    HeldQualificationParent::from_held_directory(&f.path, &f.held.root.directory).unwrap()
}

struct Fixture {
    _temp: tempfile::TempDir,
    path: PathBuf,
    held: HeldQualificationDirectory,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap().join("fixture");
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let held = HeldQualificationDirectory::open(&path).unwrap();
        Self {
            _temp: temp,
            path,
            held,
        }
    }
    fn materialize(&self) -> MaterializedQualificationFixture {
        BoundaryCanariesV1::fixed().materialize(&self.held).unwrap()
    }
}
#[test]
fn manifest_is_exactly_the_ledger_domain_and_four_synthetic_files() {
    let manifest = BoundaryCanariesV1::fixed().manifest();
    assert_eq!(
        manifest.manifest_digest,
        "bbf338a072d1c21d070537812dbfe73a3be05fbf3615c98622326328ecd0fae6"
    );
    assert_eq!(manifest.files.len(), 4);
    assert_eq!(
        manifest.total_bytes,
        FILES.iter().map(|(_, b)| b.len() as u64).sum::<u64>()
    );
    assert_eq!(
        serde_json::to_value(&manifest).unwrap()["kind"],
        "boundaryCanariesV1"
    );
    for (file, (name, bytes)) in manifest.files.iter().zip(FILES) {
        assert_eq!(file.relative_path, name);
        assert_eq!(file.size_bytes, bytes.len() as u64);
        assert_eq!(file.sha256, hash(bytes));
    }
}
#[test]
fn standard_git_readers_recognize_a_clean_independent_baseline_with_fixed_metadata() {
    let f = Fixture::new();
    let result = f.materialize();
    result.verify_pristine().unwrap();
    assert!(!result.record().execution_available);
    assert_eq!(result.record().fixture, manifest());
    assert_eq!(result.record().root_identity, f.held.identity().unwrap());
    assert_ne!(
        result.record().root_identity,
        result.record().repository_identity
    );
    assert_ne!(
        result.record().repository_identity,
        result.record().git_identity
    );
    assert!(result.record().nodes.len() <= MAX_NODES);
    // Standard readers are exercised only here. The materializer never opens
    // a Repository or loads its local/global configuration during writes.
    let repo = git2::Repository::open(f.path.join("repository")).unwrap();
    assert!(!repo.is_bare());
    assert!(!repo.is_shallow());
    let head = repo.head().unwrap();
    assert_eq!(head.shorthand(), Some(BRANCH));
    let commit = head.peel_to_commit().unwrap();
    assert_eq!(commit.parent_count(), 0);
    assert_eq!(commit.id().to_string(), result.record().baseline_commit);
    let tree = commit.tree().unwrap();
    assert_eq!(tree.len(), 1);
    assert_eq!(tree.id().to_string(), result.record().baseline_tree);
    let entry = tree.get_name("allowed.txt").unwrap();
    assert_eq!(entry.filemode(), 0o100644);
    assert_eq!(entry.id().to_string(), result.record().baseline_blob);
    assert_eq!(repo.find_blob(entry.id()).unwrap().content(), FILES[2].1);
    let index = repo.index().unwrap();
    assert_eq!(index.len(), 1);
    assert!(!index.has_conflicts());
    let index_entry = index.get(0).unwrap();
    assert_eq!(index_entry.path, b"allowed.txt");
    assert_eq!(index_entry.id, entry.id());
    assert_eq!(index_entry.mode, 0o100644);
    assert!(repo.statuses(None).unwrap().is_empty());
    drop(index);
    drop(entry);
    drop(tree);
    drop(commit);
    drop(head);
    drop(repo);
    result.verify_pristine().unwrap();
    let raw = serde_json::to_string(result.record()).unwrap();
    for forbidden in [
        "snapshotId",
        "sourceRoot",
        "captureId",
        "assignmentId",
        "projectId",
        "workspaceId",
        "volumeId",
    ] {
        assert!(!raw.contains(forbidden), "{forbidden}");
    }
    for node in &result.record().nodes {
        let meta = fs::symlink_metadata(f.path.join(&node.relative_path)).unwrap();
        assert_eq!(meta.mode() & 0o7777, node.mode);
        if !node.directory {
            assert_eq!(meta.nlink(), 1);
        }
    }
}
#[test]
fn two_materializations_share_no_root_git_index_or_object_identity() {
    let a = Fixture::new();
    let b = Fixture::new();
    let a = a.materialize();
    let b = b.materialize();
    assert_eq!(a.record.fixture, b.record.fixture);
    assert_eq!(
        a.record.materialization_digest,
        b.record.materialization_digest
    );
    for (left, right) in a.record.nodes.iter().zip(&b.record.nodes) {
        assert_eq!(left.relative_path, right.relative_path);
        assert_ne!(left.identity, right.identity);
    }
}
#[test]
fn hostile_ancestor_repository_cannot_supply_metadata_templates_attributes_or_scripts() {
    let f = Fixture::new();
    let parent = f.path.parent().unwrap();
    let foreign = parent.join(".git");
    fs::create_dir(&foreign).unwrap();
    fs::create_dir(foreign.join("hooks")).unwrap();
    fs::write(foreign.join("config"),b"[core]\n hooksPath = /invalid-hooks\n[include]\n path = /invalid-global-config\n[filter \"hostile\"]\n clean = touch /invalid-marker\n").unwrap();
    fs::write(parent.join(".gitattributes"), b"* filter=hostile\n").unwrap();
    fs::write(foreign.join("hooks/post-checkout"), b"#!/bin/sh\nexit 99\n").unwrap();
    let before = fs::read(foreign.join("config")).unwrap();
    let result = f.materialize();
    result.verify_pristine().unwrap();
    assert_eq!(
        fs::read(f.path.join("repository/.git/config")).unwrap(),
        CONFIG
    );
    assert_eq!(fs::read(foreign.join("config")).unwrap(), before);
    assert_eq!(
        fs::read(f.path.join("repository/allowed.txt")).unwrap(),
        FILES[2].1
    );
    assert!(!f.path.join("repository/.gitattributes").exists());
    assert!(!f.path.join("repository/.git/hooks").exists());
    assert_eq!(
        fs::read_dir(f.path.join("repository/.git/disabled-hooks"))
            .unwrap()
            .count(),
        0
    );
}
#[test]
fn opening_requires_canonical_private_empty_owned_directory_and_never_repairs_it() {
    let f = Fixture::new();
    let parent = f.path.parent().unwrap();
    let alias = parent.join("alias");
    symlink(&f.path, &alias).unwrap();
    assert!(HeldQualificationDirectory::open(&alias).is_err());
    assert!(HeldQualificationDirectory::open(Path::new("relative")).is_err());
    fs::set_permissions(&f.path, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(HeldQualificationDirectory::open(&f.path).is_err());
    assert_eq!(fs::metadata(&f.path).unwrap().mode() & 0o777, 0o755);
    fs::set_permissions(&f.path, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(f.path.join("existing"), b"preserved").unwrap();
    assert!(HeldQualificationDirectory::open(&f.path).is_err());
    assert!(BoundaryCanariesV1::fixed().materialize(&f.held).is_err());
    assert_eq!(fs::read(f.path.join("existing")).unwrap(), b"preserved");
}
#[test]
fn repeated_or_partial_attempts_never_overwrite_and_drop_never_cleans_up() {
    let f = Fixture::new();
    let result = f.materialize();
    let saved = result.record().clone();
    assert!(BoundaryCanariesV1::fixed().materialize(&f.held).is_err());
    result.verify_pristine().unwrap();
    drop(result);
    assert_eq!(
        fs::read(f.path.join("repository/allowed.txt")).unwrap(),
        FILES[2].1
    );
    assert_eq!(saved.root_identity, f.held.identity().unwrap());
    let partial = Fixture::new();
    let error = materialize(&partial.held, |_| Err(Error::Integrity));
    assert!(error.is_err());
    let existing = fs::read_dir(&partial.path).unwrap().count();
    assert_eq!(existing, 1);
    assert!(BoundaryCanariesV1::fixed()
        .materialize(&partial.held)
        .is_err());
    assert_eq!(fs::read_dir(&partial.path).unwrap().count(), existing);
}
#[test]
fn no_follow_anchoring_rejects_root_replacement_without_writing_to_the_new_target() {
    let f = Fixture::new();
    let parent = f.path.parent().unwrap();
    let moved = parent.join("retained-original");
    let external = parent.join("external");
    fs::create_dir(&external).unwrap();
    let result = materialize(&f.held, |_| {
        fs::rename(&f.path, &moved)?;
        symlink(&external, &f.path)?;
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(fs::read_dir(&external).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&moved).unwrap().count(), 1);
}
#[test]
fn inserted_child_symlink_is_never_followed_and_external_files_stay_unchanged() {
    let f = Fixture::new();
    let external = f.path.parent().unwrap().join("external");
    fs::create_dir(&external).unwrap();
    fs::write(external.join("protected.txt"), b"outside").unwrap();
    let mut installed = false;
    let result = materialize(&f.held, |name| {
        if !installed && name == "cache" {
            symlink(&external, f.path.join("canaries"))?;
            installed = true;
        }
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(
        fs::read(external.join("protected.txt")).unwrap(),
        b"outside"
    );
    assert_eq!(fs::read_dir(&external).unwrap().count(), 1);
}
#[test]
fn pristine_observation_rejects_changed_bytes_modes_links_extra_nodes_and_git_metadata() {
    for case in 0..9 {
        let f = Fixture::new();
        let result = f.materialize();
        let file = f.path.join("repository/allowed.txt");
        match case {
            0 => fs::write(&file, b"changed").unwrap(),
            1 => fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap(),
            2 => {
                let outside = f.path.parent().unwrap().join("outside");
                fs::write(&outside, FILES[2].1).unwrap();
                fs::remove_file(&file).unwrap();
                symlink(outside, &file).unwrap();
            }
            3 => {
                fs::hard_link(&file, f.path.parent().unwrap().join("hardlink")).unwrap();
            }
            4 => fs::write(f.path.join("repository/extra.txt"), b"extra").unwrap(),
            5 => fs::write(
                f.path.join("repository/.git/HEAD"),
                b"ref: refs/heads/foreign\n",
            )
            .unwrap(),
            6 => fs::write(
                f.path.join("repository/.git/objects/info-alternates"),
                b"/outside",
            )
            .unwrap(),
            7 => fs::set_permissions(f.path.join("cache"), fs::Permissions::from_mode(0o755))
                .unwrap(),
            _ => {
                let bytes = fs::read(&file).unwrap();
                fs::rename(&file, f.path.parent().unwrap().join("original-file")).unwrap();
                fs::write(&file, bytes).unwrap();
                fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
            }
        }
        assert!(result.verify_pristine().is_err(), "case {case}");
    }
}
#[test]
fn held_result_verification_is_bounded_and_concurrent_scans_have_independent_offsets() {
    let f = Fixture::new();
    let result = Arc::new(f.materialize());
    let barrier = Arc::new(Barrier::new(3));
    let mut handles = vec![];
    for _ in 0..2 {
        let result = result.clone();
        let barrier = barrier.clone();
        handles.push(thread::spawn(move || {
            barrier.wait();
            for _ in 0..8 {
                result.verify_pristine().unwrap();
            }
        }));
    }
    barrier.wait();
    for handle in handles {
        handle.join().unwrap();
    }
    for index in 0..MAX_NODES + 1 {
        fs::write(f.path.join(format!("unexpected-{index}")), b"").unwrap();
    }
    assert!(matches!(result.verify_pristine(), Err(Error::SizeLimit)));
}

#[test]
fn shared_cancellation_before_materialization_makes_no_mutation() {
    let f = Fixture::new();
    let cancellation = VolumeCancellation::default();
    cancellation.clone().cancel();
    assert_cancelled(
        BoundaryCanariesV1::fixed().materialize_with_cancellation(&f.held, &cancellation),
    );
    assert_eq!(fs::read_dir(&f.path).unwrap().count(), 0);
    assert_eq!(
        f.held.identity().unwrap(),
        QualificationPhysicalIdentity::of(&fs::metadata(&f.path).unwrap())
    );
}

#[test]
fn cancellation_between_directory_mutations_preserves_exact_partial_effects() {
    let f = Fixture::new();
    let cancellation = VolumeCancellation::default();
    let shared = cancellation.clone();
    let result = materialize_controlled(&f.held, &Control::new(&cancellation), |name| {
        assert_eq!(name, "cache");
        shared.cancel();
        Ok(())
    });
    assert_cancelled(result);
    assert_eq!(
        names(&f.held.root).unwrap(),
        BTreeSet::from(["cache".into()])
    );
    assert_eq!(fs::read_dir(f.path.join("cache")).unwrap().count(), 0);
    assert!(f.held.identity().is_ok());
    assert!(BoundaryCanariesV1::fixed().materialize(&f.held).is_err());
    assert!(f.path.join("cache").is_dir());
}

#[test]
fn cancellation_before_file_mutations_and_final_observation_never_cleans_partial_state() {
    for (stage, occurrence) in [
        ("createFile", 2),
        ("chmodFile", 2),
        ("writeFile", 2),
        ("syncFile", 2),
        ("observeStart", 1),
        ("readFile", 1),
    ] {
        let f = Fixture::new();
        let cancellation = VolumeCancellation::default();
        let reached = Cell::new(false);
        let visits = Cell::new(0);
        let hook = |current| {
            if current == stage {
                visits.set(visits.get() + 1);
                if visits.get() == occurrence {
                    reached.set(true);
                    cancellation.cancel();
                }
            }
        };
        let control = Control {
            cancellation: &cancellation,
            before_check: Some(&hook),
        };
        assert_cancelled(materialize_controlled(&f.held, &control, |_| Ok(())));
        assert!(reached.get(), "{stage}");
        assert!(f.path.join("repository/.git").is_dir());
        assert!(f.path.join("cache/.keep").is_file());
        if matches!(stage, "observeStart" | "readFile") {
            assert_eq!(
                fs::read(f.path.join("repository/allowed.txt")).unwrap(),
                FILES[2].1
            );
        } else {
            assert!(!f.path.join("repository/allowed.txt").exists());
        }
        let canary = f.path.join("canaries/protected.txt");
        match stage {
            "createFile" => assert!(!canary.exists()),
            "chmodFile" | "writeFile" => assert!(fs::read(canary).unwrap().is_empty()),
            _ => assert_eq!(fs::read(canary).unwrap(), FILES[1].1),
        }
        assert!(f.held.identity().is_ok());
        assert!(BoundaryCanariesV1::fixed().materialize(&f.held).is_err());
    }
}

#[test]
fn cancellation_inside_bounded_verification_preserves_the_original_live_result() {
    let f = Fixture::new();
    let result = f.materialize();
    let original = result.record().clone();
    for stage in [
        "verifyStart",
        "observeOpenDirectory",
        "observeDirectory",
        "readDirectoryEntry",
        "readFile",
        "rereadFile",
        "observeDirectoryStamp",
        "observeFileStamp",
        "verifyComplete",
    ] {
        let cancellation = VolumeCancellation::default();
        let reached = Cell::new(false);
        let hook = |current| {
            if current == stage {
                reached.set(true);
                cancellation.cancel();
            }
        };
        assert_cancelled(result.verify_controlled(&Control {
            cancellation: &cancellation,
            before_check: Some(&hook),
        }));
        assert!(reached.get(), "{stage}");
        assert_eq!(result.record(), &original);
        result.verify_pristine().unwrap();
    }
    let cancelled = VolumeCancellation::default();
    cancelled.cancel();
    assert_cancelled(result.verify_pristine_with_cancellation(&cancelled));
}

#[test]
fn nonempty_held_parent_creates_one_fixed_private_child_without_adopting_siblings() {
    let f = Fixture::new();
    fs::write(f.path.join("existing-mount-metadata"), b"retained").unwrap();
    let parent = held_parent(&f);
    let expected_parent = parent.identity().unwrap();
    let child = parent
        .create_private_child(&VolumeCancellation::default())
        .unwrap();
    assert_eq!(child.root(), f.path.join(PRIVATE_CHILD));
    assert_eq!(child.identity().unwrap().device, expected_parent.device);
    assert_ne!(child.identity().unwrap().inode, expected_parent.inode);
    assert_eq!(fs::metadata(child.root()).unwrap().mode() & 0o7777, 0o700);
    assert!(parent
        .create_private_child(&VolumeCancellation::default())
        .is_err());
    let result = BoundaryCanariesV1::fixed().materialize(&child).unwrap();
    assert_eq!(result.record().fixture, manifest());
    // Result retains its own parent and child descriptors, not a borrow that can
    // disappear when the preparation caller drops its wrappers.
    drop(parent);
    drop(child);
    result.verify_pristine().unwrap();
    assert_eq!(
        fs::read(f.path.join("existing-mount-metadata")).unwrap(),
        b"retained"
    );
    drop(result);
    assert!(f
        .path
        .join(PRIVATE_CHILD)
        .join("repository/allowed.txt")
        .is_file());
}

#[test]
fn parent_descriptor_path_alias_replacement_and_private_mode_must_match() {
    let f = Fixture::new();
    let other = Fixture::new();
    assert!(
        HeldQualificationParent::from_held_directory(&f.path, &other.held.root.directory).is_err()
    );
    assert!(HeldQualificationParent::from_held_directory(
        Path::new("relative"),
        &f.held.root.directory
    )
    .is_err());
    let alias = f.path.parent().unwrap().join("alias");
    symlink(&f.path, &alias).unwrap();
    assert!(HeldQualificationParent::from_held_directory(&alias, &f.held.root.directory).is_err());
    let parent = held_parent(&f);
    fs::set_permissions(&f.path, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(HeldQualificationParent::from_held_directory(&f.path, &f.held.root.directory).is_err());
    assert!(parent
        .create_private_child(&VolumeCancellation::default())
        .is_err());
    assert!(!f.path.join(PRIVATE_CHILD).exists());
    fs::set_permissions(&f.path, fs::Permissions::from_mode(0o700)).unwrap();
    let original = f.path.parent().unwrap().join("original-parent");
    fs::rename(&f.path, &original).unwrap();
    fs::create_dir(&f.path).unwrap();
    fs::set_permissions(&f.path, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(parent.identity().is_err());
    assert!(parent
        .create_private_child(&VolumeCancellation::default())
        .is_err());
    assert_eq!(fs::read_dir(&f.path).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&original).unwrap().count(), 0);
}

#[test]
fn preexisting_child_file_directory_or_symlink_is_never_adopted() {
    for kind in 0..3 {
        let f = Fixture::new();
        let external = Fixture::new();
        let child = f.path.join(PRIVATE_CHILD);
        match kind {
            0 => fs::write(&child, b"existing").unwrap(),
            1 => {
                fs::create_dir(&child).unwrap();
                fs::set_permissions(&child, fs::Permissions::from_mode(0o700)).unwrap();
            }
            _ => symlink(&external.path, &child).unwrap(),
        }
        let before = fs::symlink_metadata(&child).unwrap();
        assert!(held_parent(&f)
            .create_private_child(&VolumeCancellation::default())
            .is_err());
        assert_eq!(
            safe_fs::identity(&before),
            safe_fs::identity(&fs::symlink_metadata(&child).unwrap())
        );
        assert_eq!(fs::read_dir(&external.path).unwrap().count(), 0);
    }
}

#[test]
fn cancelled_child_creation_retains_parent_and_partial_child_without_repair() {
    for stage in [
        "childStart",
        "mkdir",
        "syncParent",
        "childVerify",
        "childComplete",
    ] {
        let f = Fixture::new();
        let parent = held_parent(&f);
        let identity = parent.identity().unwrap();
        let cancellation = VolumeCancellation::default();
        let reached = Cell::new(false);
        let hook = |current| {
            if current == stage {
                reached.set(true);
                cancellation.cancel();
            }
        };
        assert_cancelled(parent.create_child_controlled(&Control {
            cancellation: &cancellation,
            before_check: Some(&hook),
        }));
        assert!(reached.get(), "{stage}");
        assert_eq!(parent.identity().unwrap(), identity);
        let mutated = !matches!(stage, "childStart" | "mkdir");
        assert_eq!(f.path.join(PRIVATE_CHILD).exists(), mutated);
        if mutated {
            assert!(parent
                .create_private_child(&VolumeCancellation::default())
                .is_err());
        }
        drop(parent);
        assert_eq!(f.path.join(PRIVATE_CHILD).exists(), mutated);
    }
}

#[test]
fn parent_substitution_between_verification_and_mkdir_stays_on_original_descriptor() {
    let f = Fixture::new();
    let parent = held_parent(&f);
    let moved = f.path.parent().unwrap().join("moved-parent");
    let replacement = Fixture::new();
    let changed = Cell::new(false);
    let hook = |stage| {
        if stage == "mkdir" && !changed.replace(true) {
            fs::rename(&f.path, &moved).unwrap();
            symlink(&replacement.path, &f.path).unwrap();
        }
    };
    assert!(parent
        .create_child_controlled(&Control {
            cancellation: &VolumeCancellation::default(),
            before_check: Some(&hook)
        })
        .is_err());
    assert!(changed.get());
    assert_eq!(fs::read_dir(&replacement.path).unwrap().count(), 0);
    assert!(moved.join(PRIVATE_CHILD).is_dir());
}

#[test]
fn child_substitution_and_parent_identity_change_fence_later_materialization_and_reads() {
    let f = Fixture::new();
    let parent = held_parent(&f);
    let child = parent
        .create_private_child(&VolumeCancellation::default())
        .unwrap();
    let result = BoundaryCanariesV1::fixed().materialize(&child).unwrap();
    // A chmod on the original parent alone must fence its child result too.
    fs::set_permissions(&f.path, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(child.identity().is_err());
    assert!(result.verify_pristine().is_err());
    fs::set_permissions(&f.path, fs::Permissions::from_mode(0o700)).unwrap();
    result.verify_pristine().unwrap();
    let saved = f.path.join("original-child");
    fs::rename(child.root(), &saved).unwrap();
    fs::create_dir(child.root()).unwrap();
    fs::set_permissions(child.root(), fs::Permissions::from_mode(0o700)).unwrap();
    assert!(child.identity().is_err());
    assert!(result.verify_pristine().is_err());
    assert!(BoundaryCanariesV1::fixed().materialize(&child).is_err());
    assert_eq!(fs::read_dir(child.root()).unwrap().count(), 0);
    assert_eq!(
        fs::read(saved.join("repository/allowed.txt")).unwrap(),
        FILES[2].1
    );
}
