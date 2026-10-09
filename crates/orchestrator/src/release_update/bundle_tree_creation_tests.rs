use super::*;
use crate::release_update::bundle::EffectGate;
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
};

struct Fixture {
    _temp: tempfile::TempDir,
    parent: ArtifactStagingDirectory,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let path = temp.path().canonicalize().unwrap();
        let parent =
            ArtifactStagingDirectory::from_private_directory(&path, File::open(&path).unwrap())
                .unwrap();
        Self {
            _temp: temp,
            parent,
        }
    }
}
fn identity(path: &std::path::Path) -> (u64, u64) {
    let m = fs::metadata(path).unwrap();
    (m.dev(), m.ino())
}
fn refuse(_: Boundary, _: &std::path::Path) -> Result<()> {
    Err(refusal("fixture post-effect refusal"))
}

#[test]
fn completed_original_transfers_exact_fd_and_cannot_create_again() {
    let f = Fixture::new();
    let request = Uuid::new_v4();
    let mut original = None;
    let mut tree = None;
    PreparedTree::create_retained(&f.parent, request, &mut original, &mut tree).unwrap();
    let owner = original.as_ref().unwrap();
    assert!(owner.attempted && owner.created);
    assert_eq!(owner.request, request);
    assert_eq!(owner.observed, Some(identity(&owner.path)));
    assert!(owner.root.is_none());
    let ready = tree.as_ref().unwrap();
    assert_eq!(ready.identity, owner.observed.unwrap());
    ready.verify_root(&f.parent).unwrap();
    for next in [request, Uuid::new_v4()] {
        assert!(PreparedTree::create_retained(&f.parent, next, &mut original, &mut tree).is_err());
    }
    assert_eq!(
        fs::read_dir(&f.parent.observation().path).unwrap().count(),
        1
    );
}

#[test]
fn every_post_create_refusal_preserves_original_path_and_any_acquired_fd() {
    for boundary in [
        Boundary::Created,
        Boundary::Observed,
        Boundary::Opened,
        Boundary::BeforeRootSync,
        Boundary::BeforeParentSync,
        Boundary::Installed,
    ] {
        let f = Fixture::new();
        let request = Uuid::new_v4();
        let mut original = None;
        let mut tree = None;
        let result = with_hook(
            move |at, path| {
                if at == boundary {
                    refuse(at, path)
                } else {
                    Ok(())
                }
            },
            || PreparedTree::create_retained(&f.parent, request, &mut original, &mut tree),
        );
        assert!(result.is_err());
        let retained = original.as_ref().unwrap();
        assert!(retained.attempted && retained.created);
        assert_eq!(retained.request, request);
        retained.parent.verify().unwrap();
        let actual = identity(&retained.path);
        match boundary {
            Boundary::Created | Boundary::Observed => {
                assert!(retained.root.is_none() && tree.is_none())
            }
            Boundary::Installed => assert_eq!(tree.as_ref().unwrap().identity, actual),
            _ => assert_eq!(retained.held_identity(), Some(actual)),
        }
        assert!(
            PreparedTree::create_retained(&f.parent, request, &mut original, &mut tree).is_err()
        );
        assert_eq!(
            fs::read_dir(&f.parent.observation().path).unwrap().count(),
            1
        );
    }
}

#[test]
fn existing_leaf_is_never_adopted_removed_or_retried() {
    let f = Fixture::new();
    let request = Uuid::new_v4();
    let path = f.parent.observation().path.join(leaf(request));
    fs::create_dir(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(path.join("occupied"), b"pre-existing, never owned").unwrap();
    let before = identity(&path);
    let mut original = None;
    let mut tree = None;
    assert!(PreparedTree::create_retained(&f.parent, request, &mut original, &mut tree).is_err());
    let owner = original.as_ref().unwrap();
    assert!(owner.attempted && !owner.created && owner.root.is_none());
    assert!(tree.is_none());
    assert_eq!(identity(&path), before);
    assert_eq!(
        fs::read(path.join("occupied")).unwrap(),
        b"pre-existing, never owned"
    );
    assert!(
        PreparedTree::create_retained(&f.parent, Uuid::new_v4(), &mut original, &mut tree).is_err()
    );
}

#[test]
fn replacement_between_observation_and_open_is_refused_without_adoption() {
    for link in [false, true] {
        let f = Fixture::new();
        let request = Uuid::new_v4();
        let mut original = None;
        let mut tree = None;
        let result = with_hook(
            move |at, path| {
                if at == Boundary::Observed {
                    let moved = path.with_extension("original");
                    fs::rename(path, &moved).unwrap();
                    if link {
                        symlink(&moved, path).unwrap();
                    } else {
                        fs::create_dir(path).unwrap();
                        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
                    }
                }
                Ok(())
            },
            || PreparedTree::create_retained(&f.parent, request, &mut original, &mut tree),
        );
        assert!(result.is_err());
        let owner = original.as_ref().unwrap();
        assert_eq!(
            owner.observed,
            Some(identity(&owner.path.with_extension("original")))
        );
        assert_eq!(owner.root.is_none(), link);
        assert!(tree.is_none());
        if !link {
            assert_ne!(owner.held_identity(), owner.observed);
        }
        assert!(
            PreparedTree::create_retained(&f.parent, request, &mut original, &mut tree).is_err()
        );
        assert_eq!(
            fs::read_dir(&f.parent.observation().path).unwrap().count(),
            2
        );
    }
}

#[test]
fn visible_replacement_after_open_keeps_the_actual_original_descriptor() {
    let f = Fixture::new();
    let request = Uuid::new_v4();
    let mut original = None;
    let mut tree = None;
    let result = with_hook(
        |at, path| {
            if at == Boundary::Opened {
                fs::rename(path, path.with_extension("original")).unwrap();
                fs::create_dir(path).unwrap();
                fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
            }
            Ok(())
        },
        || PreparedTree::create_retained(&f.parent, request, &mut original, &mut tree),
    );
    assert!(result.is_err());
    let owner = original.as_ref().unwrap();
    let held = tree.as_ref().unwrap();
    assert_eq!(
        held.identity,
        identity(&owner.path.with_extension("original"))
    );
    assert_ne!(held.identity, identity(&owner.path));
    assert!(held.verify_root(&f.parent).is_err());
    assert!(PreparedTree::create_retained(&f.parent, request, &mut original, &mut tree).is_err());
}

#[test]
fn unwind_after_open_keeps_fd_and_spent_attempt() {
    let f = Fixture::new();
    let request = Uuid::new_v4();
    let mut original = None;
    let mut tree = None;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        with_hook(
            |at, _| {
                assert_ne!(at, Boundary::Opened, "fixture unwind after actual open");
                Ok(())
            },
            || PreparedTree::create_retained(&f.parent, request, &mut original, &mut tree),
        )
    }));
    assert!(result.is_err());
    let owner = original.as_ref().unwrap();
    assert_eq!(owner.held_identity(), Some(identity(&owner.path)));
    assert!(owner.attempted && owner.created && tree.is_none());
    assert!(PreparedTree::create_retained(&f.parent, request, &mut original, &mut tree).is_err());
}

#[test]
fn failed_outer_gate_postcheck_cannot_discard_completed_tree() {
    struct Postcheck;
    impl EffectGate for Postcheck {
        fn run<T>(&self, effect: impl FnOnce() -> Result<T>) -> Result<T> {
            let _ = effect()?;
            Err(refusal("fixture final gate revoked"))
        }
    }
    let f = Fixture::new();
    let request = Uuid::new_v4();
    let mut original = None;
    let mut tree = None;
    assert!(Postcheck
        .run(|| PreparedTree::create_retained(&f.parent, request, &mut original, &mut tree))
        .is_err());
    let owner = original.as_ref().unwrap();
    assert!(owner.attempted && owner.created);
    let retained = tree.as_ref().unwrap();
    assert_eq!(retained.identity, identity(&owner.path));
    retained.verify_root(&f.parent).unwrap();
    assert!(PreparedTree::create_retained(&f.parent, request, &mut original, &mut tree).is_err());
}
