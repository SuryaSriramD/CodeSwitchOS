use super::*;
use std::{
    cell::Cell,
    fs,
    io::{Seek, SeekFrom},
    os::unix::{
        fs::{symlink, PermissionsExt},
        net::UnixListener,
    },
};

const CONFIG: &[u8] = b"default_permissions = \"synthetic\"\n";
struct Fixture {
    temp: tempfile::TempDir,
    held: HeldExperimentConfiguration,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let directory = File::open(&path).unwrap();
        let parent = HeldQualificationParent::from_held_directory(&path, &directory).unwrap();
        let mut held = HeldExperimentConfiguration::from_held_parent(&parent).unwrap();
        held.stage(CONFIG, &VolumeCancellation::default()).unwrap();
        Self { temp, held }
    }
    fn path(&self, name: &str) -> PathBuf {
        self.held.root_path().join(name)
    }
    fn options(&self) -> VolumeOperationOptions {
        VolumeOperationOptions::default()
    }
    fn observe(&self) -> Result<ExperimentConfigurationRuntimeObservation> {
        self.held.observe_runtime_state(&self.options())
    }
}
fn mode(path: &Path, value: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(value)).unwrap();
}

#[test]
fn empty_runtime_preserves_original_seal_and_returns_data_only() {
    let f = Fixture::new();
    let baseline = f.held.observation().unwrap().clone();
    let record = f.observe().unwrap();
    assert_eq!(
        record.baseline_observation_digest,
        baseline.observation_digest
    );
    assert_eq!(record.parent_identity, baseline.parent_identity);
    assert_eq!(record.fixed_nodes, baseline.nodes);
    assert_eq!(record.configuration_sha256, hash(CONFIG));
    assert_eq!(record.configuration_bytes, CONFIG.len() as u64);
    assert!(record.generated_nodes.is_empty());
    assert_eq!(record.generated_path_bytes, 0);
    assert_eq!(record.generated_declared_file_bytes, 0);
    assert!(record.metadata_coverage_complete);
    assert!(
        !record.generated_contents_observed
            && !record.execution_available
            && !record.quiescence_verified
    );
    f.held.verify(&VolumeCancellation::default()).unwrap();
    assert_eq!(f.held.observation(), Some(&baseline));
    assert_eq!(f.observe().unwrap(), record);
}

#[test]
fn ordinary_runtime_permissions_and_contents_are_metadata_only() {
    let f = Fixture::new();
    fs::create_dir(f.path("home/cache")).unwrap();
    mode(&f.path("home/cache"), 0o755);
    fs::write(
        f.path("home/cache/state.json"),
        b"private-content-never-in-receipt",
    )
    .unwrap();
    mode(&f.path("home/cache/state.json"), 0o644);
    fs::write(f.path("provider-home/state.sqlite"), b"state").unwrap();
    mode(&f.path("provider-home/state.sqlite"), 0o600);
    fs::create_dir(f.path("runtime-tmp/shared")).unwrap();
    mode(&f.path("runtime-tmp/shared"), 0o1777);
    let record = f.observe().unwrap();
    assert_eq!(record.generated_directory_count, 2);
    assert_eq!(record.generated_file_count, 2);
    assert_eq!(record.generated_declared_file_bytes, 37);
    assert_eq!(record.generated_nodes[0].relative_path, "home/cache");
    assert_eq!(record.generated_nodes[0].mode, 0o755);
    assert_eq!(record.generated_nodes[1].mode, 0o644);
    assert!(!serde_json::to_string(&record)
        .unwrap()
        .contains("private-content-never-in-receipt"));
    f.held.verify_fixed_configuration(&f.options()).unwrap();
    assert!(matches!(
        f.held.verify(&VolumeCancellation::default()),
        Err(Error::SourceChanged)
    ));
}

#[test]
fn config_checks_do_not_change_the_original_descriptor_offset() {
    let f = Fixture::new();
    let mut shared = f.held.file.as_ref().unwrap().try_clone().unwrap();
    shared.seek(SeekFrom::Start(7)).unwrap();
    f.held.verify_fixed_configuration(&f.options()).unwrap();
    f.observe().unwrap();
    assert_eq!(shared.stream_position().unwrap(), 7);
}

#[test]
fn original_fixed_anchor_timestamps_may_change_before_observation() {
    let f = Fixture::new();
    fs::create_dir(f.path("home/new")).unwrap();
    fs::remove_dir(f.path("home/new")).unwrap();
    f.held.verify_fixed_configuration(&f.options()).unwrap();
    assert!(f.observe().unwrap().generated_nodes.is_empty());
}

#[test]
fn unacknowledged_or_partial_configuration_cannot_be_observed() {
    let f = Fixture::new();
    let parent = HeldQualificationParent::from_held_directory(
        f.held.parent.path.as_path(),
        &f.held.parent.directory,
    )
    .unwrap();
    let held = HeldExperimentConfiguration::from_held_parent(&parent).unwrap();
    assert!(matches!(
        held.verify_fixed_configuration(&f.options()),
        Err(Error::Integrity)
    ));
    assert!(matches!(
        held.observe_runtime_state(&f.options()),
        Err(Error::Integrity)
    ));
}

#[test]
fn additional_root_entry_is_not_a_runtime_descendant() {
    let f = Fixture::new();
    fs::write(f.path("outside-approved-roots"), b"untouched").unwrap();
    assert!(f.held.verify_fixed_configuration(&f.options()).is_err());
    assert!(f.observe().is_err());
    assert_eq!(
        fs::read(f.path("outside-approved-roots")).unwrap(),
        b"untouched"
    );
}

#[test]
fn replaced_or_relaxed_fixed_directory_is_rejected() {
    for change in 0..3 {
        let f = Fixture::new();
        match change {
            0 => {
                fs::rename(f.path("home"), f.temp.path().join("old-home")).unwrap();
                fs::create_dir(f.path("home")).unwrap();
                mode(&f.path("home"), 0o700);
            }
            1 => mode(&f.path("runtime-tmp"), 0o755),
            _ => {
                fs::rename(f.path("home"), f.temp.path().join("old-home")).unwrap();
                symlink(f.temp.path().join("old-home"), f.path("home")).unwrap();
            }
        }
        assert!(f.held.verify_fixed_configuration(&f.options()).is_err());
        assert!(f.observe().is_err());
    }
}

#[test]
fn original_parent_path_substitution_is_rejected_without_adoption() {
    let f = Fixture::new();
    let parent = f.held.parent.path.clone();
    let moved = parent.with_extension("runtime-original");
    fs::rename(&parent, &moved).unwrap();
    fs::create_dir(&parent).unwrap();
    mode(&parent, 0o700);
    assert!(f.observe().is_err());
    assert!(fs::read_dir(&parent).unwrap().next().is_none());
    fs::remove_dir(&parent).unwrap();
    fs::rename(&moved, &parent).unwrap();
}

#[test]
fn exact_fixed_config_rejects_same_bytes_replacement_links_modes_and_content() {
    for change in 0..4 {
        let f = Fixture::new();
        let path = f.path("provider-home/config.toml");
        match change {
            0 => {
                fs::rename(&path, f.temp.path().join("old-config")).unwrap();
                fs::write(&path, CONFIG).unwrap();
                mode(&path, 0o600);
            }
            1 => fs::hard_link(&path, f.path("provider-home/config-link")).unwrap(),
            2 => mode(&path, 0o644),
            _ => fs::write(&path, vec![b'x'; CONFIG.len()]).unwrap(),
        }
        assert!(f.held.verify_fixed_configuration(&f.options()).is_err());
        assert!(f.observe().is_err());
    }
}

#[test]
fn original_config_literal_name_cannot_be_replaced_by_case_alias() {
    let f = Fixture::new();
    fs::rename(
        f.path("provider-home/config.toml"),
        f.path("provider-home/Config.toml"),
    )
    .unwrap();
    assert!(f.held.verify_fixed_configuration(&f.options()).is_err());
    assert!(f.observe().is_err());
}

#[test]
fn generated_symlinks_and_hardlinks_fail_without_reading_targets() {
    for change in 0..3 {
        let f = Fixture::new();
        let target = f.temp.path().join("external");
        fs::write(&target, b"not-read").unwrap();
        match change {
            0 => symlink(&target, f.path("home/alias")).unwrap(),
            1 => symlink(f.temp.path(), f.path("home/alias")).unwrap(),
            _ => fs::hard_link(&target, f.path("home/alias")).unwrap(),
        }
        f.held.verify_fixed_configuration(&f.options()).unwrap();
        assert!(matches!(f.observe(), Err(Error::Unsupported(_))));
        assert_eq!(fs::read(target).unwrap(), b"not-read");
    }
}

#[test]
fn generated_special_files_are_not_opened_or_followed() {
    let f = Fixture::new();
    let fifo = CString::new(f.path("home/fifo").to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    assert!(matches!(f.observe(), Err(Error::Unsupported(_))));
    fs::remove_file(f.path("home/fifo")).unwrap();
    // Bind at the shorter temporary parent to respect macOS sun_path limits;
    // moving the inode does not open or exercise it during the observation.
    let socket = f.temp.path().join("s");
    let _socket = UnixListener::bind(&socket).unwrap();
    fs::rename(socket, f.path("home/socket")).unwrap();
    assert!(matches!(f.observe(), Err(Error::Unsupported(_))));
}

#[test]
fn generated_setid_and_special_file_modes_are_explicitly_unsupported() {
    for bits in [0o4644, 0o2644, 0o1644] {
        let f = Fixture::new();
        fs::write(f.path("home/file"), b"x").unwrap();
        mode(&f.path("home/file"), bits);
        assert!(matches!(f.observe(), Err(Error::Unsupported(_))));
    }
    let f = Fixture::new();
    fs::create_dir(f.path("home/directory")).unwrap();
    mode(&f.path("home/directory"), 0o2755);
    assert!(matches!(f.observe(), Err(Error::Unsupported(_))));
}

#[test]
fn generated_node_bound_is_global_and_exact() {
    let f = Fixture::new();
    for i in 0..EXPERIMENT_RUNTIME_MAX_NODES {
        fs::write(f.path(&format!("home/{i:03}")), []).unwrap();
    }
    assert_eq!(
        f.observe().unwrap().generated_nodes.len(),
        EXPERIMENT_RUNTIME_MAX_NODES
    );
    fs::write(f.path("runtime-tmp/one-more"), []).unwrap();
    assert!(matches!(f.observe(), Err(Error::SizeLimit)));
}

#[test]
fn generated_depth_bound_excludes_only_fixed_anchors() {
    let f = Fixture::new();
    let mut path = f.path("home");
    for _ in 0..EXPERIMENT_RUNTIME_MAX_DEPTH {
        path = path.join("d");
        fs::create_dir(&path).unwrap();
    }
    assert_eq!(
        f.observe().unwrap().generated_nodes.len(),
        EXPERIMENT_RUNTIME_MAX_DEPTH
    );
    fs::write(path.join("too-deep"), []).unwrap();
    assert!(matches!(f.observe(), Err(Error::SizeLimit)));
}

#[test]
fn declared_size_counts_sparse_files_without_reading_them() {
    let f = Fixture::new();
    let file = File::create(f.path("provider-home/sparse")).unwrap();
    file.set_len(EXPERIMENT_RUNTIME_MAX_DECLARED_BYTES).unwrap();
    assert_eq!(
        f.observe().unwrap().generated_declared_file_bytes,
        EXPERIMENT_RUNTIME_MAX_DECLARED_BYTES
    );
    fs::write(f.path("runtime-tmp/overflow"), [0]).unwrap();
    assert!(matches!(f.observe(), Err(Error::SizeLimit)));
}

#[test]
fn literal_path_text_bound_is_independent_of_node_bound() {
    let f = Fixture::new();
    // 252 * ("home/" + a 255-byte name) = 65,520, below 65,536.
    for i in 0..252 {
        fs::write(f.path(&format!("home/{i:03}{}", "x".repeat(252))), []).unwrap();
    }
    assert_eq!(f.observe().unwrap().generated_path_bytes, 65_520);
    fs::write(f.path(&format!("home/252{}", "x".repeat(252))), []).unwrap();
    assert!(matches!(f.observe(), Err(Error::SizeLimit)));
}

#[test]
fn checked_accounting_rejects_integer_overflow() {
    let mut pass = RuntimePass {
        path_bytes: usize::MAX,
        ..RuntimePass::default()
    };
    assert!(matches!(
        pass.account(1, 1, ExperimentRuntimeNodeKind::Directory, 0),
        Err(Error::SizeLimit)
    ));
    let mut pass = RuntimePass {
        declared_bytes: u64::MAX,
        ..RuntimePass::default()
    };
    assert!(matches!(
        pass.account(1, 1, ExperimentRuntimeNodeKind::RegularFile, 1),
        Err(Error::SizeLimit)
    ));
}

#[test]
fn non_utf8_and_control_names_fail_with_fixed_safe_diagnostic() {
    // APFS rejects non-UTF-8 names on creation. Exercise the exact directory
    // entry decoder directly, then the real filesystem for a control name.
    let raw = CString::new(vec![0xff]).unwrap();
    assert!(matches!(runtime_name(&raw), Err(Error::Unsupported(_))));
    let f = Fixture::new();
    fs::write(f.path("home/secret\nname"), []).unwrap();
    let error = f.observe().unwrap_err();
    assert!(matches!(error, Error::Unsupported(_)));
    assert!(!error.to_string().contains("secret"));
}

#[test]
fn stop_and_expired_remaining_budget_return_no_observation_and_keep_owner() {
    let f = Fixture::new();
    let options = f.options();
    options.cancellation.cancel();
    assert!(matches!(
        f.held.observe_runtime_state(&options),
        Err(Error::HelperInterrupted(HelperInterruption::Cancelled))
    ));
    let options = VolumeOperationOptions {
        timeout: Duration::ZERO,
        ..f.options()
    };
    assert!(matches!(
        f.held.verify_fixed_configuration(&options),
        Err(Error::HelperInterrupted(HelperInterruption::TimedOut))
    ));
    assert!(options.cancellation.is_cancelled());
    f.held.verify(&VolumeCancellation::default()).unwrap();
    assert!(f.held.file.is_some());
}

#[test]
fn cancellation_checkpoints_cover_config_reads_scan_and_final_return() {
    for stage in [
        "runtimeFixedRead",
        "runtimeNode",
        "runtimeBetweenPasses",
        "runtimeObservationComplete",
    ] {
        let f = Fixture::new();
        fs::write(f.path("home/file"), b"unchanged").unwrap();
        let options = f.options();
        let hook = |at| {
            if at == stage {
                options.cancellation.cancel();
            }
        };
        let mut control = ObservationControl::new(&options);
        control.hook = Some(&hook);
        assert!(matches!(
            f.held.observe_runtime_controlled(&control),
            Err(Error::HelperInterrupted(HelperInterruption::Cancelled))
        ));
        assert_eq!(fs::read(f.path("home/file")).unwrap(), b"unchanged");
        assert!(f.held.file.is_some());
    }
}

#[test]
fn in_read_content_metadata_and_between_pass_directory_changes_are_rejected() {
    for stage in ["runtimeNodeRecheck", "runtimeBetweenPasses"] {
        let f = Fixture::new();
        fs::write(f.path("home/file"), b"a").unwrap();
        let fired = Cell::new(false);
        let hook = |at| {
            if at == stage && !fired.replace(true) {
                fs::write(f.path("home/file"), b"different length").unwrap();
            }
        };
        let options = f.options();
        let mut control = ObservationControl::new(&options);
        control.hook = Some(&hook);
        assert!(matches!(
            f.held.observe_runtime_controlled(&control),
            Err(Error::SourceChanged)
        ));
    }
    let f = Fixture::new();
    let fired = Cell::new(false);
    let hook = |at| {
        if at == "runtimeBetweenPasses" && !fired.replace(true) {
            fs::create_dir(f.path("runtime-tmp/new")).unwrap();
        }
    };
    let options = f.options();
    let mut control = ObservationControl::new(&options);
    control.hook = Some(&hook);
    assert!(matches!(
        f.held.observe_runtime_controlled(&control),
        Err(Error::SourceChanged)
    ));
}

#[test]
fn local_deadline_clamps_to_caller_remaining_and_never_clears_stop() {
    let options = VolumeOperationOptions {
        timeout: Duration::MAX,
        ..VolumeOperationOptions::default()
    };
    let before = Instant::now();
    let control = ObservationControl::new(&options);
    assert!(control.deadline.duration_since(before) <= MAX_DURATION + Duration::from_millis(10));
    let options = VolumeOperationOptions {
        timeout: Duration::from_millis(25),
        ..VolumeOperationOptions::default()
    };
    let before = Instant::now();
    let control = ObservationControl::new(&options);
    assert!(control.deadline.duration_since(before) <= Duration::from_millis(35));
    options.cancellation.cancel();
    assert!(control.check("test").is_err());
    assert!(ObservationControl::new(&options).check("test").is_err());
}

#[test]
fn serialized_metadata_has_strict_schema_but_cannot_recreate_held_owner() {
    let f = Fixture::new();
    let observed = f.observe().unwrap();
    let encoded = serde_json::to_value(&observed).unwrap();
    assert_eq!(
        serde_json::from_value::<ExperimentConfigurationRuntimeObservation>(encoded.clone())
            .unwrap(),
        observed
    );
    let mut altered = encoded;
    altered["untrustedOwner"] = serde_json::json!(true);
    assert!(serde_json::from_value::<ExperimentConfigurationRuntimeObservation>(altered).is_err());
}

#[test]
fn failed_observation_and_drop_never_remove_configuration_or_runtime_effects() {
    let f = Fixture::new();
    let path = f.path("home/alias");
    symlink("missing-target", &path).unwrap();
    assert!(f.observe().is_err());
    let root = f.held.root_path();
    drop(f.held);
    assert!(fs::symlink_metadata(path).unwrap().file_type().is_symlink());
    assert_eq!(
        fs::read(root.join("provider-home/config.toml")).unwrap(),
        CONFIG
    );
}
