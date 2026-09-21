use super::*;

fn merged_owner(f: &Fixture) -> RetainedMergedSnapshotMaterializer {
    RetainedMergedSnapshotMaterializer::from_held_parent(
        &f.parent,
        File::open(&f.parent).unwrap().as_fd(),
        f.id,
        SnapshotMaterializationPolicy::default(),
    )
    .unwrap()
}
fn destination(f: &Fixture) -> PathBuf {
    f.parent.join(format!("integration-{}", f.id))
}
fn merge(base: &Snapshot, left: &Snapshot, right: &Snapshot) -> SnapshotMerge {
    merge_snapshots(
        base,
        left,
        right,
        SnapshotMergeLimits::default(),
        &VolumeCancellation::default(),
    )
    .unwrap()
}
fn clean() -> SnapshotMerge {
    let base = snapshot(&[("app", b"old", false), ("deleted", b"gone", false)]);
    let left = snapshot(&[("app", b"new", false)]);
    let right = snapshot(&[
        ("app", b"old", true),
        ("deleted", b"gone", false),
        ("nested/binary", b"\0\xffdata", false),
    ]);
    merge(&base, &left, &right)
}

#[test]
fn clean_merge_materializes_exact_bytes_modes_deletions_and_clean_git_index() {
    let f = Fixture::new();
    let m = clean();
    let mut owner = merged_owner(&f);
    let opts = options();
    let out = owner.materialize(&m, &opts).unwrap().clone();
    assert_eq!(out.repository.root, destination(&f));
    assert_eq!(out.merge_digest, m.digest());
    assert_eq!(&out.candidate, m.candidate().unwrap().record());
    assert_eq!(out.repository.snapshot_id, out.candidate.content_digest);
    assert!(out.repository.source_head.is_none());
    assert!(!out.execution_available);
    assert!(!destination(&f).join("deleted").exists());
    let index = git2::Index::open(&destination(&f).join(".git/index")).unwrap();
    let repo = Repository::open(destination(&f)).unwrap();
    for (path, bytes, executable) in m.candidate().unwrap().files() {
        assert_eq!(fs::read(destination(&f).join(path)).unwrap(), bytes);
        let entry = index.get_path(Path::new(path), 0).unwrap();
        assert_eq!(entry.mode, if executable { 0o100755 } else { 0o100644 });
        assert_eq!(repo.find_blob(entry.id).unwrap().content(), bytes);
    }
    assert_eq!(index.len(), out.candidate.file_count);
    let mut status = git2::StatusOptions::new();
    status.include_untracked(true).update_index(false);
    assert!(repo.statuses(Some(&mut status)).unwrap().is_empty());
    assert_eq!(
        repo.head()
            .unwrap()
            .peel_to_commit()
            .unwrap()
            .tree_id()
            .to_string(),
        out.repository.baseline_tree
    );
    owner.verify(&m, &opts).unwrap();
    assert!(owner.retention().completed);
    assert!(owner.inner.observation().is_none());
}

#[test]
fn provenance_is_exact_without_fabricated_capture_and_roundtrips_as_data_only() {
    let f = Fixture::new();
    let m = clean();
    let mut owner = merged_owner(&f);
    let out = owner.materialize(&m, &options()).unwrap();
    let manifest = fs::read(destination(&f).join(".git/codeswitch-merge.json")).unwrap();
    assert_eq!(
        manifest,
        serde_json::to_vec(&("codeswitchMergedBaselineV1", m.digest(), m.record())).unwrap()
    );
    let encoded = serde_json::to_value(out).unwrap();
    assert!(encoded.get("captureDigest").is_none());
    assert!(encoded.get("sourceRoot").is_none());
    let decoded: MergedSnapshotMaterializationObservation =
        serde_json::from_value(encoded.clone()).unwrap();
    assert_eq!(decoded.merge_digest, m.digest());
    let mut extra = encoded;
    extra["candidate"]["captureDigest"] = serde_json::json!("invented");
    assert!(serde_json::from_value::<MergedSnapshotMaterializationObservation>(extra).is_err());
}

#[test]
fn two_destinations_have_independent_git_objects_and_worktree_inodes() {
    let a = Fixture::new();
    let b = Fixture::new();
    let m = clean();
    let mut first = merged_owner(&a);
    let mut second = merged_owner(&b);
    let x = first.materialize(&m, &options()).unwrap().clone();
    let y = second.materialize(&m, &options()).unwrap().clone();
    assert_eq!(x.repository.baseline_tree, y.repository.baseline_tree);
    for path in ["app", ".git/index", ".git/config"] {
        let ma = fs::metadata(destination(&a).join(path)).unwrap();
        let mb = fs::metadata(destination(&b).join(path)).unwrap();
        assert_ne!(ma.ino(), mb.ino());
        assert_eq!(ma.nlink(), 1);
        assert_eq!(mb.nlink(), 1);
    }
    for f in [&a, &b] {
        assert!(!destination(f).join(".git/objects/info/alternates").exists());
    }
    fs::write(destination(&a).join("app"), b"local change").unwrap();
    second.verify(&m, &options()).unwrap();
}

#[test]
fn conflicted_merge_is_rejected_before_mutation_and_attempt_cannot_be_reused() {
    let f = Fixture::new();
    let mut owner = merged_owner(&f);
    let conflict = merge(
        &snapshot(&[("app", b"base", false)]),
        &snapshot(&[("app", b"left", false)]),
        &snapshot(&[("app", b"right", false)]),
    );
    assert!(conflict.candidate().is_none());
    assert!(owner.materialize(&conflict, &options()).is_err());
    assert!(!owner.retention().mutation_attempted);
    assert!(!destination(&f).exists());
    assert!(matches!(
        owner.materialize(&clean(), &options()),
        Err(Error::ReconciliationRequired)
    ));
    assert!(owner.observation().is_none());
}

#[test]
fn empty_clean_merge_creates_an_independent_empty_git_tree() {
    let f = Fixture::new();
    let s = snapshot(&[]);
    let m = merge(&s, &s, &s);
    let mut owner = merged_owner(&f);
    let out = owner.materialize(&m, &options()).unwrap();
    assert_eq!(
        out.repository.baseline_tree,
        "4b825dc642cb6eb9a060e54bf8d69288fbee4904"
    );
    assert_eq!(out.worktree_files, 0);
    owner.verify(&m, &options()).unwrap();
}

#[test]
fn equal_tree_with_different_ordered_provenance_cannot_verify_original_output() {
    let f = Fixture::new();
    let s = snapshot(&[]);
    let a = snapshot(&[("a", b"a", false)]);
    let b = snapshot(&[("b", b"b", false)]);
    let first = merge(&s, &a, &b);
    let swapped = merge(&s, &b, &a);
    let mut owner = merged_owner(&f);
    assert_eq!(
        first.candidate().unwrap().record(),
        swapped.candidate().unwrap().record()
    );
    assert_ne!(first.digest(), swapped.digest());
    owner.materialize(&first, &options()).unwrap();
    assert!(owner.verify(&swapped, &options()).is_err());
    owner.verify(&first, &options()).unwrap();
}

#[test]
fn output_and_merge_manifest_drift_and_root_substitution_are_rejected() {
    for change in 0..6 {
        let f = Fixture::new();
        let m = clean();
        let mut owner = merged_owner(&f);
        let opts = options();
        owner.materialize(&m, &opts).unwrap();
        let root = destination(&f);
        match change {
            0 => fs::write(root.join("app"), b"different").unwrap(),
            1 => fs::set_permissions(root.join("app"), fs::Permissions::from_mode(0o600)).unwrap(),
            2 => fs::write(root.join(".git/codeswitch-merge.json"), b"{}").unwrap(),
            3 => fs::write(root.join(".git/index"), b"different").unwrap(),
            4 => fs::write(root.join("extra"), b"new").unwrap(),
            _ => {
                fs::rename(&root, f.parent.join("original")).unwrap();
                fs::create_dir(&root).unwrap();
            }
        }
        assert!(owner.verify(&m, &opts).is_err(), "change {change}");
    }
}

#[test]
fn cancellation_and_expired_budget_before_start_make_no_destination() {
    for cancelled in [false, true] {
        let f = Fixture::new();
        let mut owner = merged_owner(&f);
        let mut opts = options();
        if cancelled {
            opts.cancellation.cancel();
        } else {
            opts.timeout = Duration::ZERO;
        }
        assert!(owner.materialize(&clean(), &opts).is_err());
        assert!(!owner.retention().mutation_attempted);
        assert!(!destination(&f).exists());
        assert!(matches!(
            owner.materialize(&clean(), &options()),
            Err(Error::ReconciliationRequired)
        ));
    }
}

#[test]
fn cancellation_during_a_write_retains_partial_resources_and_no_retry() {
    let f = Fixture::new();
    let opts = options();
    let stop = opts.cancellation.clone();
    let hooks = Hooks::effect(move |stage| {
        if stage == "fileOpened" {
            stop.cancel();
        }
        Ok(())
    });
    let mut owner = merged_owner(&f);
    assert!(owner.materialize(&clean(), &opts).is_err());
    drop(hooks);
    assert!(owner.retention().root_held);
    assert!(owner.retention().partial_file_held);
    assert!(owner.observation().is_none());
    assert!(matches!(
        owner.materialize(&clean(), &options()),
        Err(Error::ReconciliationRequired)
    ));
    drop(owner);
    assert!(destination(&f).exists());
}

#[test]
fn injected_effect_failures_keep_uncertainty_without_publishing_success() {
    for point in ["rootCreated", "rootOpened", "fileOpened"] {
        let f = Fixture::new();
        let mut owner = merged_owner(&f);
        let hooks = Hooks::effect(move |stage| {
            if stage == point {
                Err(Error::Integrity)
            } else {
                Ok(())
            }
        });
        assert!(owner.materialize(&clean(), &options()).is_err());
        drop(hooks);
        assert!(owner.retention().mutation_attempted);
        assert!(owner.observation().is_none());
        assert!(matches!(
            owner.materialize(&clean(), &options()),
            Err(Error::ReconciliationRequired)
        ));
        drop(owner);
        assert!(destination(&f).exists());
    }
}

#[test]
fn existing_destination_is_never_adopted_or_modified_and_validation_path_is_distinct() {
    let f = Fixture::new();
    fs::create_dir(destination(&f)).unwrap();
    fs::write(destination(&f).join("user"), b"preserve").unwrap();
    let mut owner = merged_owner(&f);
    assert!(owner.materialize(&clean(), &options()).is_err());
    assert_eq!(fs::read(destination(&f).join("user")).unwrap(), b"preserve");
    assert!(owner.observation().is_none());
    assert_ne!(destination(&f), f.destination());
}

#[test]
fn verification_cannot_extend_original_deadline_or_clear_original_stop() {
    for stop in [false, true] {
        let f = Fixture::new();
        let m = clean();
        let mut owner = merged_owner(&f);
        let opts = options();
        owner.materialize(&m, &opts).unwrap();
        if stop {
            opts.cancellation.cancel();
        } else {
            owner.inner.control.as_mut().unwrap().deadline = Instant::now();
        }
        assert!(owner.verify(&m, &options()).is_err());
    }
}

#[test]
fn policy_limit_prevents_all_mutation() {
    let f = Fixture::new();
    let mut owner = RetainedMergedSnapshotMaterializer::from_held_parent(
        &f.parent,
        File::open(&f.parent).unwrap().as_fd(),
        f.id,
        SnapshotMaterializationPolicy {
            max_charged_bytes: 1,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(owner.materialize(&clean(), &options()).is_err());
    assert!(!owner.retention().mutation_attempted);
    assert!(!destination(&f).exists());
}

#[test]
fn check_handoff_has_separate_budget_and_cannot_rearm_or_use_preparation_verifier() {
    let f = Fixture::new();
    let m = clean();
    let mut owner = merged_owner(&f);
    let opts = options();
    owner.materialize(&m, &opts).unwrap();
    let phase = owner
        .begin_check_phase(&m, &opts, Duration::from_secs(3600))
        .unwrap();
    // Expire only the old retained primitive timer; the one-shot new phase is
    // independently bounded and holds the same exact original descriptors.
    owner.inner.control.as_mut().unwrap().deadline = Instant::now() - Duration::from_secs(1);
    owner.verify_check_phase(&m, &phase).unwrap();
    assert!(phase.remaining().unwrap() > Duration::from_secs(3500));
    assert!(owner.verify(&m, &opts).is_err());
    assert!(owner
        .begin_check_phase(&m, &opts, Duration::from_secs(1))
        .is_err());
    assert!(owner.verified_check_directory_fd(&m, &phase).is_ok());
}
#[test]
fn check_phase_keeps_original_stop_and_rejects_another_materializer_token() {
    let f = Fixture::new();
    let m = clean();
    let mut owner = merged_owner(&f);
    let opts = options();
    owner.materialize(&m, &opts).unwrap();
    let phase = owner
        .begin_check_phase(&m, &opts, Duration::from_secs(10))
        .unwrap();
    let other_f = Fixture::new();
    let mut other = merged_owner(&other_f);
    let other_opts = options();
    other.materialize(&m, &other_opts).unwrap();
    let other_phase = other
        .begin_check_phase(&m, &other_opts, Duration::from_secs(10))
        .unwrap();
    assert!(owner.verify_check_phase(&m, &other_phase).is_err());
    opts.cancellation.cancel();
    assert!(phase.check().is_err());
    assert!(owner.verify_check_phase(&m, &phase).is_err());
    other.verify_check_phase(&m, &other_phase).unwrap();
}
#[test]
fn check_handoff_rejects_changed_tree_and_expired_preparation() {
    let f = Fixture::new();
    let m = clean();
    let mut owner = merged_owner(&f);
    let opts = options();
    owner.materialize(&m, &opts).unwrap();
    fs::write(destination(&f).join("app"), b"changed").unwrap();
    assert!(owner
        .begin_check_phase(&m, &opts, Duration::from_secs(10))
        .is_err());
    assert!(owner.retention().root_held);
    assert!(destination(&f).exists());
    let f = Fixture::new();
    let mut owner = merged_owner(&f);
    owner.materialize(&m, &opts).unwrap();
    owner.inner.control.as_mut().unwrap().deadline = Instant::now() - Duration::from_secs(1);
    assert!(owner
        .begin_check_phase(&m, &opts, Duration::from_secs(3600))
        .is_err());
}
#[test]
fn check_phase_rejects_new_files_and_preserves_partial_effects() {
    let f = Fixture::new();
    let m = clean();
    let mut owner = merged_owner(&f);
    let opts = options();
    owner.materialize(&m, &opts).unwrap();
    let phase = owner
        .begin_check_phase(&m, &opts, Duration::from_secs(10))
        .unwrap();
    fs::write(destination(&f).join("build-output"), b"retained").unwrap();
    assert!(owner.verify_check_phase(&m, &phase).is_err());
    assert!(owner.verified_check_directory_fd(&m, &phase).is_err());
    drop(owner);
    assert_eq!(
        fs::read(destination(&f).join("build-output")).unwrap(),
        b"retained"
    );
}
