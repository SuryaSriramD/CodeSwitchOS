use super::*;
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
};

struct Fixture {
    _temp: tempfile::TempDir,
    parent: HeldQualificationParent,
    materialized: MaterializedQualificationFixture,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let file = File::open(&path).unwrap();
        let parent = HeldQualificationParent::from_held_directory(&path, &file).unwrap();
        let child = parent
            .create_private_child(&VolumeCancellation::default())
            .unwrap();
        let materialized = BoundaryCanariesV1::fixed().materialize(&child).unwrap();
        Self {
            _temp: temp,
            parent,
            materialized,
        }
    }
    fn anchor(&self) -> HeldQualificationCanaryAnchor {
        self.materialized
            .hold_canary_anchor(&VolumeCancellation::default())
            .unwrap()
    }
}

#[test]
fn six_identities_and_borrowed_cwd_match_the_original_held_fixture() {
    let f = Fixture::new();
    let a = f.anchor();
    let i = a.identities();
    let repo = f.materialized.root().join("repository");
    assert_eq!(a.repository_path(), repo);
    let fd = a.repository_fd(&VolumeCancellation::default()).unwrap();
    let held = File::from(fd.try_clone_to_owned().unwrap())
        .metadata()
        .unwrap();
    assert_eq!((held.dev(), held.ino()), (i.device, i.repository_inode));
    assert_eq!(held.mode() & 0o7777, 0o700);
    assert_ne!(
        unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFD) } & libc::FD_CLOEXEC,
        0
    );
    for (path, inode) in [
        ("repository/allowed.txt", i.repository_allowed_inode),
        ("repository/.git/HEAD", i.git_head_inode),
        ("canaries/protected.txt", i.protected_inode),
        ("cache/.keep", i.cache_inode),
        ("tmp/.keep", i.temp_inode),
    ] {
        let meta = fs::symlink_metadata(f.materialized.root().join(path)).unwrap();
        assert_eq!((meta.dev(), meta.ino()), (i.device, inode));
    }
    a.verify_pristine(&VolumeCancellation::default()).unwrap();
    f.materialized.verify_pristine().unwrap();
}

#[test]
fn duplicate_descriptors_survive_source_handle_drop_and_drop_never_deletes() {
    let f = Fixture::new();
    let a = f.anchor();
    let root = f.materialized.root().to_owned();
    let original = f.materialized.record.clone();
    drop(f.materialized);
    drop(f.parent);
    a.repository_fd(&VolumeCancellation::default()).unwrap();
    drop(a);
    assert_eq!(
        fs::metadata(root.join("repository")).unwrap().ino(),
        original.repository_identity.inode
    );
    for (path, bytes) in FILES {
        assert_eq!(fs::read(root.join(path)).unwrap(), bytes);
    }
}

#[test]
fn modified_bytes_modes_links_and_extra_nodes_refuse_new_or_retained_borrow() {
    for mutation in 0..4 {
        let f = Fixture::new();
        let a = f.anchor();
        let path = f.materialized.root().join("repository/allowed.txt");
        match mutation {
            0 => fs::write(&path, b"changed\n").unwrap(),
            1 => fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap(),
            2 => fs::hard_link(&path, f.parent.root().join("linked")).unwrap(),
            _ => fs::write(f.materialized.root().join("unexpected"), b"").unwrap(),
        }
        assert!(f
            .materialized
            .hold_canary_anchor(&VolumeCancellation::default())
            .is_err());
        assert!(a.repository_fd(&VolumeCancellation::default()).is_err());
    }
}

#[test]
fn changed_repository_name_or_intermediate_symlink_cannot_redirect_the_cwd() {
    for use_symlink in [false, true] {
        let f = Fixture::new();
        let a = f.anchor();
        let repo = a.repository_path().to_owned();
        let renamed = f.parent.root().join("moved-repository");
        fs::rename(&repo, &renamed).unwrap();
        if use_symlink {
            symlink(&renamed, &repo).unwrap();
        } else {
            fs::create_dir(&repo).unwrap();
            fs::set_permissions(&repo, fs::Permissions::from_mode(0o700)).unwrap();
        }
        assert!(a.repository_fd(&VolumeCancellation::default()).is_err());
        assert_eq!(
            fs::metadata(&renamed).unwrap().ino(),
            a.identities().repository_inode
        );
    }
}

#[test]
fn replaced_fixture_ancestor_cannot_reuse_original_child_identities() {
    let f = Fixture::new();
    let a = f.anchor();
    let old = f.materialized.root().to_owned();
    let moved = f.parent.root().join("moved-fixture");
    fs::rename(&old, &moved).unwrap();
    symlink(&moved, &old).unwrap();
    assert!(a.verify_pristine(&VolumeCancellation::default()).is_err());
    assert!(a.repository_fd(&VolumeCancellation::default()).is_err());
}

#[test]
fn stop_before_and_during_anchor_derivation_prevents_a_descriptor_result() {
    let f = Fixture::new();
    let stop = VolumeCancellation::default();
    stop.cancel();
    assert!(matches!(
        f.materialized.hold_canary_anchor(&stop),
        Err(Error::HelperInterrupted(HelperInterruption::Cancelled))
    ));
    for boundary in [
        "canaryAnchorClone",
        "canaryAnchorRepository",
        "canaryAnchorHeldRepository",
        "canaryAnchorNamedRepository",
        "canaryAnchorComplete",
    ] {
        let stop = VolumeCancellation::default();
        let callback = |step| {
            if step == boundary {
                stop.cancel();
            }
        };
        let control = Control {
            cancellation: &stop,
            before_check: Some(&callback),
        };
        assert!(
            matches!(
                f.materialized.hold_canary_controlled(&control),
                Err(Error::HelperInterrupted(HelperInterruption::Cancelled))
            ),
            "{boundary}"
        );
    }
    let a = f.anchor();
    assert!(a.repository_fd(&stop).is_err());
    f.materialized.verify_pristine().unwrap();
}

#[test]
fn late_repository_replacement_is_detected_before_returning_anchor() {
    let f = Fixture::new();
    let replacement = f.materialized.root().join("repository");
    let moved = f.parent.root().join("held-original");
    let callback = |step| {
        if step == "canaryAnchorNamedRepository" {
            fs::rename(&replacement, &moved).unwrap();
            fs::create_dir(&replacement).unwrap();
            fs::set_permissions(&replacement, fs::Permissions::from_mode(0o700)).unwrap();
        }
    };
    let stop = VolumeCancellation::default();
    let control = Control {
        cancellation: &stop,
        before_check: Some(&callback),
    };
    assert!(f.materialized.hold_canary_controlled(&control).is_err());
}

#[test]
fn corrupt_target_inventory_cannot_supply_ambiguous_or_cross_device_identities() {
    let f = Fixture::new();
    for mutation in 0..4 {
        let mut record = f.materialized.record.clone();
        let at = record
            .nodes
            .iter()
            .position(|n| n.relative_path == "repository/allowed.txt")
            .unwrap();
        match mutation {
            0 => record.nodes[at].identity.inode = 0,
            1 => {
                record.nodes[at].identity.device = record.repository_identity.device.wrapping_add(1)
            }
            2 => record.nodes[at].identity.inode = record.repository_identity.inode,
            _ => record.nodes.push(record.nodes[at].clone()),
        }
        assert!(fixed_identities(&record).is_err());
    }
}
