use super::*;
use serde_json::{json, Value};

type Step = Option<(Value, Option<Value>)>;
fn steps(j: &Journal) -> Vec<Step> {
    j.claims
        .iter()
        .map(|c| {
            Some((
                serde_json::to_value(c).unwrap(),
                j.observations
                    .iter()
                    .find(|o| o.claim.sequence == c.sequence)
                    .map(|o| serde_json::to_value(o).unwrap()),
            ))
        })
        .collect()
}
fn classify(
    f: &Fixture,
    m: &SnapshotMerge,
    manifest: &ApplicationManifest,
    history: &[Step],
) -> ApplicationRecovery {
    let mut next = 0;
    let result = classify_candidate_application_with_journal(
        &f.base,
        m,
        manifest,
        history.len() as u64,
        &mut |sequence| {
            assert_eq!(sequence, next);
            next += 1;
            Ok(history[sequence as usize].clone())
        },
        &VolumeOperationOptions::default(),
    )
    .unwrap();
    assert_eq!(next, history.len() as u64);
    assert!(!result.can_resume && !result.proves_effect_execution);
    result
}
fn state(result: &ApplicationRecovery, path: &str) -> ApplicationRecoveryKind {
    result.entries.iter().find(|e| e.path == path).unwrap().kind
}
fn add(f: &Fixture) -> SnapshotMerge {
    f.merge(&[("new", Some(b"added content"), false)])
}

#[test]
fn creation_recovery_genuine_stage_and_add_use_same_original_inode_and_stay_read_only() {
    let f = Fixture::new();
    let m = add(&f);
    let mut owner = prepare(&f, &m);
    let manifest = owner.manifest().clone();
    let mut journal = Journal::default();
    owner.advance(&mut journal).unwrap();
    let auxiliary = retained(&f.root, &manifest.changes[0]);
    let held = File::open(&auxiliary).unwrap();
    let original = identity(&held.metadata().unwrap());
    let staged = classify(&f, &m, &manifest, &steps(&journal));
    assert_eq!(state(&staged, "new"), ApplicationRecoveryKind::Staged);
    assert_eq!(
        staged.entries[0].retained.as_ref().unwrap().identity,
        original
    );
    assert_eq!(fs::read(&auxiliary).unwrap(), b"added content");
    assert!(!f.root.join("new").exists());
    owner.advance(&mut journal).unwrap();
    drop(owner); // interruption/drop never cleans or grants resume authority
    let after = classify(&f, &m, &manifest, &steps(&journal));
    assert_eq!(state(&after, "new"), ApplicationRecoveryKind::After);
    assert_eq!(after.entries[0].target.as_ref().unwrap().identity, original);
    assert!(!auxiliary.exists());
    assert_eq!(fs::read(f.root.join("new")).unwrap(), b"added content");
    let legacy =
        classify_candidate_application(&f.base, &m, &manifest, &VolumeOperationOptions::default())
            .unwrap();
    assert_eq!(state(&legacy, "new"), ApplicationRecoveryKind::Unknown);
}
#[test]
fn creation_recovery_identical_bytes_in_replacement_inode_diverge_for_stage_and_add() {
    for installed in [false, true] {
        let f = Fixture::new();
        let m = add(&f);
        let mut owner = prepare(&f, &m);
        let manifest = owner.manifest().clone();
        let mut j = Journal::default();
        owner.advance(&mut j).unwrap();
        if installed {
            owner.advance(&mut j).unwrap();
        }
        drop(owner);
        let path = if installed {
            f.root.join("new")
        } else {
            retained(&f.root, &manifest.changes[0])
        };
        let old = File::open(&path).unwrap();
        let before = identity(&old.metadata().unwrap());
        fs::rename(&path, f.root.join("independent-old-inode")).unwrap();
        fs::write(&path, b"added content").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_ne!(identity(&fs::metadata(&path).unwrap()), before);
        assert_eq!(
            state(&classify(&f, &m, &manifest, &steps(&j)), "new"),
            ApplicationRecoveryKind::Diverged
        );
        assert_eq!(fs::read(&path).unwrap(), b"added content");
    }
}
#[test]
fn creation_recovery_same_inode_mode_and_accessible_xattr_drift_diverge() {
    for xattr in [false, true] {
        let f = Fixture::new();
        let m = add(&f);
        let mut owner = prepare(&f, &m);
        let manifest = owner.manifest().clone();
        let mut j = Journal::default();
        finish(&mut owner, &mut j);
        drop(owner);
        let path = f.root.join("new");
        let held = File::open(&path).unwrap();
        let before = identity(&held.metadata().unwrap());
        if xattr {
            set_test_xattr(&held, b"independent accessible attribute");
        } else {
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        assert_eq!(identity(&fs::metadata(&path).unwrap()), before);
        assert_eq!(
            state(&classify(&f, &m, &manifest, &steps(&j)), "new"),
            ApplicationRecoveryKind::Diverged
        );
    }
}
#[test]
fn creation_recovery_missing_claim_or_stage_or_add_observation_never_infers_effect() {
    let f = Fixture::new();
    let m = add(&f);
    let mut owner = prepare(&f, &m);
    let manifest = owner.manifest().clone();
    let mut j = Journal::default();
    finish(&mut owner, &mut j);
    drop(owner);
    for (index, missing_claim) in [(0, true), (0, false), (1, false)] {
        let mut history = steps(&j);
        if missing_claim {
            history[index] = None;
        } else {
            history[index].as_mut().unwrap().1 = None;
        }
        assert_eq!(
            state(&classify(&f, &m, &manifest, &history), "new"),
            ApplicationRecoveryKind::Unknown
        );
    }
}
#[test]
fn creation_recovery_mismatched_claim_sequence_parent_manifest_and_strict_shape_stay_unknown() {
    let f = Fixture::new();
    let m = add(&f);
    let mut owner = prepare(&f, &m);
    let manifest = owner.manifest().clone();
    let mut j = Journal::default();
    finish(&mut owner, &mut j);
    drop(owner);
    for field in [
        "sequence",
        "changeIndex",
        "parent",
        "manifestDigest",
        "retainedName",
        "nestedExtra",
        "missingNullable",
    ] {
        let mut history = steps(&j);
        let pair = history[0].as_mut().unwrap();
        match field {
            "sequence" => pair.0["sequence"] = json!(9),
            "changeIndex" => pair.0["changeIndex"] = json!(1),
            "parent" => pair.0["parent"]["inode"] = json!(0),
            "manifestDigest" => pair.0["manifestDigest"] = json!("f".repeat(64)),
            "retainedName" => pair.0["retainedName"] = json!("different"),
            "nestedExtra" => {
                pair.1.as_mut().unwrap()["retained"]["identity"]["extra"] = json!(true);
            }
            "missingNullable" => {
                pair.1
                    .as_mut()
                    .unwrap()
                    .as_object_mut()
                    .unwrap()
                    .remove("failure");
            }
            _ => unreachable!(),
        }
        if !matches!(field, "nestedExtra" | "missingNullable") {
            pair.1.as_mut().unwrap()["claim"] = pair.0.clone();
        }
        assert_eq!(
            state(&classify(&f, &m, &manifest, &history), "new"),
            ApplicationRecoveryKind::Unknown,
            "{field}"
        );
    }
    let mut duplicate = steps(&j);
    duplicate.insert(1, duplicate[0].clone());
    assert_eq!(
        state(&classify(&f, &m, &manifest, &duplicate), "new"),
        ApplicationRecoveryKind::Unknown
    );
}
#[test]
fn creation_recovery_unsampled_or_incomplete_observation_does_not_mean_absence() {
    let f = Fixture::new();
    let m = add(&f);
    let mut owner = prepare(&f, &m);
    let manifest = owner.manifest().clone();
    let mut j = Journal::default();
    finish(&mut owner, &mut j);
    drop(owner);
    for field in [
        "entered",
        "completed",
        "callbackReturnedSuccess",
        "targetSampled",
        "retainedSampled",
    ] {
        let mut history = steps(&j);
        history[1].as_mut().unwrap().1.as_mut().unwrap()[field] = json!(false);
        assert_eq!(
            state(&classify(&f, &m, &manifest, &history), "new"),
            ApplicationRecoveryKind::Unknown
        );
    }
}
#[test]
fn creation_recovery_actual_new_parent_observations_remain_unknown_and_other_adds_classify() {
    let f = Fixture::new();
    let m = f.merge(&[
        ("created/dir/file", Some(b"nested"), false),
        ("new", Some(b"added"), false),
    ]);
    let mut owner = prepare(&f, &m);
    let manifest = owner.manifest().clone();
    let mut j = Journal::default();
    finish(&mut owner, &mut j);
    drop(owner);
    assert!(j
        .observations
        .iter()
        .filter(|o| o.claim.kind == ApplicationEffectKind::CreateParent)
        .all(|o| o.completed
            && o.opened_directory_metadata.is_some()
            && !o.directory_creation_identity_proven));
    let result = classify(&f, &m, &manifest, &steps(&j));
    assert_eq!(
        state(&result, "created/dir/file"),
        ApplicationRecoveryKind::Unknown
    );
    assert_eq!(state(&result, "new"), ApplicationRecoveryKind::After);
    assert_eq!(
        fs::read(f.root.join("created/dir/file")).unwrap(),
        b"nested"
    );
}
#[test]
fn creation_recovery_real_post_effect_callback_failure_stays_unknown_without_cleanup() {
    let f = Fixture::new();
    let m = add(&f);
    let mut owner = prepare(&f, &m);
    let manifest = owner.manifest().clone();
    let mut j = Journal {
        after: true,
        ..Journal::default()
    };
    assert_eq!(
        owner.advance(&mut j).unwrap(),
        ApplicationProgress::ReconciliationRequired
    );
    assert!(
        j.observations[0].entered && j.observations[0].namespace_returned_success == Some(true)
    );
    assert!(!j.observations[0].completed);
    drop(owner);
    assert_eq!(
        state(&classify(&f, &m, &manifest, &steps(&j)), "new"),
        ApplicationRecoveryKind::Unknown
    );
    assert_eq!(
        fs::read(retained(&f.root, &manifest.changes[0])).unwrap(),
        b"added content"
    );
}
#[test]
fn creation_recovery_both_target_and_retained_names_diverge_without_removing_either() {
    let f = Fixture::new();
    let m = add(&f);
    let mut owner = prepare(&f, &m);
    let manifest = owner.manifest().clone();
    let mut j = Journal::default();
    finish(&mut owner, &mut j);
    drop(owner);
    let auxiliary = retained(&f.root, &manifest.changes[0]);
    fs::write(&auxiliary, b"foreign retained bytes").unwrap();
    assert_eq!(
        state(&classify(&f, &m, &manifest, &steps(&j)), "new"),
        ApplicationRecoveryKind::Diverged
    );
    assert_eq!(fs::read(auxiliary).unwrap(), b"foreign retained bytes");
    assert_eq!(fs::read(f.root.join("new")).unwrap(), b"added content");
}
#[test]
fn creation_recovery_streams_all_slots_and_preserves_original_stop_and_reader_failure() {
    let f = Fixture::new();
    let m = add(&f);
    let owner = prepare(&f, &m);
    let manifest = owner.manifest().clone();
    drop(owner);
    let options = VolumeOperationOptions::default();
    let mut calls = 0;
    let result = classify_candidate_application_with_journal(
        &f.base,
        &m,
        &manifest,
        13_000_000,
        &mut |sequence| {
            calls += 1;
            assert_eq!(sequence, 0);
            options.cancellation.cancel();
            Ok(None)
        },
        &options,
    );
    assert!(matches!(result, Err(Error::HelperInterrupted(_))));
    assert_eq!(calls, 1);
    let mut calls = 0;
    assert!(classify_candidate_application_with_journal(
        &f.base,
        &m,
        &manifest,
        2,
        &mut |sequence| {
            calls += 1;
            if sequence == 0 {
                Ok(None)
            } else {
                Err(Error::Integrity)
            }
        },
        &VolumeOperationOptions::default()
    )
    .is_err());
    assert_eq!(calls, 2);
    assert!(!f.root.join("new").exists());
    assert!(!retained(&f.root, &manifest.changes[0]).exists());
}
