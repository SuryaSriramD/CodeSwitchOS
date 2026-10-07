use super::*;
use std::{
    cell::RefCell,
    fs,
    os::unix::fs::{symlink, PermissionsExt},
};
const CONFIG: &[u8] = b"default_permissions = \"synthetic\"\n";
struct Fixture {
    root: tempfile::TempDir,
    parent: HeldQualificationParent,
    pristine: MaterializedQualificationFixture,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let directory = File::open(&path).unwrap();
        let parent = HeldQualificationParent::from_held_directory(&path, &directory).unwrap();
        let child = parent
            .create_private_child(&VolumeCancellation::default())
            .unwrap();
        let pristine = BoundaryCanariesV1::fixed().materialize(&child).unwrap();
        Self {
            root,
            parent,
            pristine,
        }
    }
    fn stager(&self) -> HeldExperimentConfiguration {
        HeldExperimentConfiguration::from_held_parent(&self.parent).unwrap()
    }
}
thread_local! {static HOOK:RefCell<Option<(&'static str,VolumeCancellation)>>=const{RefCell::new(None)};}
fn stop_at(stage: &'static str) {
    HOOK.with(|hook| {
        if hook.borrow().as_ref().is_some_and(|(at, _)| *at == stage) {
            let (_, stop) = hook.borrow_mut().take().unwrap();
            stop.cancel();
        }
    });
}

#[test]
fn fixed_sibling_layout_preserves_pristine_fixture_and_has_exact_private_nodes() {
    let f = Fixture::new();
    let mut stager = f.stager();
    let stop = VolumeCancellation::default();
    let record = stager.stage(CONFIG, &stop).unwrap().clone();
    assert_eq!(record.nodes.len(), 5);
    assert!(!record.execution_available);
    assert_eq!(record.configuration_sha256, hash(CONFIG));
    assert_eq!(
        fs::read(stager.root_path().join("provider-home/config.toml")).unwrap(),
        CONFIG
    );
    for name in DIRECTORIES {
        assert_eq!(
            fs::metadata(stager.root_path().join(name)).unwrap().mode() & 0o7777,
            0o700
        );
    }
    assert_eq!(
        fs::metadata(stager.root_path().join("provider-home/config.toml"))
            .unwrap()
            .mode()
            & 0o7777,
        0o600
    );
    stager.verify(&stop).unwrap();
    f.pristine.verify_pristine().unwrap();
    assert!(stager.stage(CONFIG, &stop).is_err());
    assert_eq!(stager.observation(), Some(&record));
}
#[test]
fn parent_may_be_nonempty_but_configuration_child_is_always_exclusive() {
    let f = Fixture::new();
    fs::write(f.root.path().join("unrelated"), b"unchanged").unwrap();
    fs::create_dir(f.parent.root().join(EXPERIMENT_CONFIGURATION_CHILD)).unwrap();
    let mut stager = f.stager();
    assert!(matches!(
        stager.stage(CONFIG, &VolumeCancellation::default()),
        Err(Error::DestinationExists)
    ));
    assert!(stager.directories.is_empty());
    assert_eq!(
        fs::read(f.root.path().join("unrelated")).unwrap(),
        b"unchanged"
    );
    f.pristine.verify_pristine().unwrap();
}

#[test]
fn metadata_sibling_keeps_original_configuration_and_descriptor_identity() {
    let f = Fixture::new();
    let stop = VolumeCancellation::default();
    let mut original = f.stager();
    let saved = original.stage(CONFIG, &stop).unwrap().clone();
    let mut metadata = HeldMetadataConfiguration::from_held_parent(&f.parent).unwrap();
    assert!(metadata.synthetic_home_fd(&stop).is_err());
    assert_eq!(
        metadata.root_path(),
        f.parent.root().join(METADATA_CONFIGURATION_CHILD)
    );
    metadata
        .stage(b"model_provider = \"openai\"\n", &stop)
        .unwrap();
    let held = metadata.synthetic_home_fd(&stop).unwrap();
    let named = fs::metadata(metadata.root_path().join("home")).unwrap();
    assert_eq!(held.metadata().unwrap().ino(), named.ino());
    original.verify(&stop).unwrap();
    assert_eq!(original.observation(), Some(&saved));
    f.pristine.verify_pristine().unwrap();
    assert!(metadata.stage(CONFIG, &stop).is_err());
    let mut duplicate = HeldMetadataConfiguration::from_held_parent(&f.parent).unwrap();
    assert!(matches!(
        duplicate.stage(CONFIG, &stop),
        Err(Error::DestinationExists)
    ));
    assert!(duplicate.synthetic_home_fd(&stop).is_err());
}

#[test]
fn metadata_anchor_cannot_be_reopened_from_replaced_path_or_dirty_home() {
    let f = Fixture::new();
    let stop = VolumeCancellation::default();
    let mut metadata = HeldMetadataConfiguration::from_held_parent(&f.parent).unwrap();
    metadata.stage(CONFIG, &stop).unwrap();
    let home = metadata.root_path().join("home");
    fs::write(home.join("unexpected"), b"x").unwrap();
    assert!(metadata.synthetic_home_fd(&stop).is_err());
    fs::remove_file(home.join("unexpected")).unwrap();
    // Recreating the same pathname cannot replace the retained original inode.
    fs::rename(&home, metadata.root_path().join("moved-home")).unwrap();
    fs::create_dir(&home).unwrap();
    fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(metadata.synthetic_home_fd(&stop).is_err());
}
#[test]
fn config_size_and_stop_checks_precede_mutation() {
    for bytes in [
        Vec::new(),
        vec![b'x'; EXPERIMENT_CONFIGURATION_MAX_BYTES + 1],
    ] {
        let f = Fixture::new();
        let mut stager = f.stager();
        assert!(matches!(
            stager.stage(&bytes, &VolumeCancellation::default()),
            Err(Error::SizeLimit)
        ));
        assert!(!stager.root_path().exists());
    }
    let f = Fixture::new();
    let mut stager = f.stager();
    let stop = VolumeCancellation::default();
    stop.cancel();
    assert!(stager.stage(CONFIG, &stop).is_err());
    assert!(!stager.root_path().exists());
}
#[test]
fn cancellation_retains_obtained_directory_and_file_descriptors_without_retry() {
    for at in [
        "configurationDirectoryHeld",
        "configurationFileHeld",
        "configurationSyncFile",
        "configurationComplete",
    ] {
        let f = Fixture::new();
        let mut stager = f.stager();
        let stop = VolumeCancellation::default();
        HOOK.with(|h| *h.borrow_mut() = Some((at, stop.clone())));
        let control = Control {
            cancellation: &stop,
            before_check: Some(&stop_at),
        };
        assert!(stager.stage_controlled(CONFIG, &control).is_err());
        assert!(stop.is_cancelled());
        assert!(!stager.directories.is_empty());
        if at != "configurationDirectoryHeld" {
            assert!(stager.file.is_some());
        }
        if at == "configurationFileHeld" {
            assert_eq!(stager.file.as_ref().unwrap().metadata().unwrap().len(), 0);
        }
        assert!(stager.observation().is_none());
        assert!(stager
            .stage(CONFIG, &VolumeCancellation::default())
            .is_err());
        let path = stager.root_path();
        drop(stager);
        assert!(path.is_dir());
        f.pristine.verify_pristine().unwrap();
    }
}
#[test]
fn symlink_child_and_substituted_original_parent_are_rejected() {
    let f = Fixture::new();
    symlink(
        f.pristine.root(),
        f.parent.root().join(EXPERIMENT_CONFIGURATION_CHILD),
    )
    .unwrap();
    let mut stager = f.stager();
    assert!(stager
        .stage(CONFIG, &VolumeCancellation::default())
        .is_err());
    f.pristine.verify_pristine().unwrap();
    let f = Fixture::new();
    let mut stager = f.stager();
    let path = f.parent.root().to_owned();
    let moved = path.with_extension("configuration-original");
    fs::rename(&path, &moved).unwrap();
    fs::create_dir(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(stager
        .stage(CONFIG, &VolumeCancellation::default())
        .is_err());
    assert!(!path.join(EXPERIMENT_CONFIGURATION_CHILD).exists());
    fs::remove_dir(path).unwrap();
    fs::rename(moved, f.parent.root()).unwrap();
}
#[test]
fn same_byte_file_replacement_hardlink_mode_or_bytes_change_invalidates_seal() {
    for change in 0..4 {
        let f = Fixture::new();
        let mut stager = f.stager();
        let stop = VolumeCancellation::default();
        stager.stage(CONFIG, &stop).unwrap();
        let path = stager.root_path().join("provider-home/config.toml");
        match change {
            0 => {
                fs::rename(&path, path.with_extension("old")).unwrap();
                fs::write(&path, CONFIG).unwrap();
                fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            }
            1 => fs::hard_link(&path, path.with_extension("alias")).unwrap(),
            2 => fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap(),
            _ => fs::write(&path, vec![b'x'; CONFIG.len()]).unwrap(),
        }
        assert!(stager.verify(&stop).is_err());
        f.pristine.verify_pristine().unwrap();
    }
}
#[test]
fn directory_symlink_to_original_is_not_accepted_by_held_relation_checks() {
    let f = Fixture::new();
    let mut stager = f.stager();
    let stop = VolumeCancellation::default();
    stager.stage(CONFIG, &stop).unwrap();
    let root = stager.root_path();
    fs::rename(root.join("provider-home"), root.join("old-provider")).unwrap();
    symlink("old-provider", root.join("provider-home")).unwrap();
    assert!(stager.verify(&stop).is_err());
}
#[test]
fn extra_nodes_empty_directory_changes_and_owner_drop_never_remove_effects() {
    let f = Fixture::new();
    let mut stager = f.stager();
    let stop = VolumeCancellation::default();
    stager.stage(CONFIG, &stop).unwrap();
    let path = stager.root_path();
    fs::write(path.join("runtime-tmp/extra"), b"external change").unwrap();
    assert!(stager.verify(&stop).is_err());
    drop(stager);
    assert_eq!(
        fs::read(path.join("provider-home/config.toml")).unwrap(),
        CONFIG
    );
    f.pristine.verify_pristine().unwrap();
}
