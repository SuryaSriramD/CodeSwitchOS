//! Actual encrypted filesystem/lock tests; key callbacks use only the fixed synthetic key.
use super::*;

fn access(f: &Fixture) -> OfflineBackupAccess {
    OfflineBackupAccess::open_existing_key(&f.app, BackupOptions::default(), || {
        Ok(Zeroizing::new(KEY))
    })
    .unwrap()
}
fn lock_file(path: &Path) -> File {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path.join("application.lock"))
        .unwrap();
    assert_eq!(
        unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    file
}
fn no_attempt(parent: &Path, request: Uuid, destination: &Path) {
    assert!(!destination.exists());
    assert!(!fs::read_dir(parent).unwrap().any(|entry| entry
        .unwrap()
        .file_name()
        .to_string_lossy()
        .contains(&request.to_string())));
}

#[test]
fn access_real_lock_and_last_clone_exclude_key_callback_before_any_database_access() {
    let f = Fixture::new();
    let lock = lock_file(&f.app);
    let last = lock.try_clone().unwrap();
    drop(lock);
    let calls = Cell::new(0);
    assert!(matches!(
        OfflineBackupAccess::open_existing_key(&f.app, BackupOptions::default(), || {
            calls.set(calls.get() + 1);
            Ok(Zeroizing::new(KEY))
        }),
        Err(BackupError::Busy)
    ));
    assert_eq!(calls.get(), 0);
    drop(last);
    let owner = OfflineBackupAccess::open_existing_key(&f.app, BackupOptions::default(), || {
        calls.set(calls.get() + 1);
        Ok(Zeroizing::new(KEY))
    })
    .unwrap();
    assert_eq!(calls.get(), 1);
    assert!(owner.source.is_none());
    assert!(matches!(
        OfflineBackupSource::open_existing(&f.app, &KEY, BackupOptions::default()),
        Err(BackupError::Busy)
    ));
    drop(owner);
    drop(f.owner());
}

#[test]
fn access_missing_root_prior_stop_and_invalid_options_never_call_key_or_initialize_root() {
    let f = Fixture::new();
    let missing = f.base.join("missing");
    let calls = Cell::new(0);
    assert!(
        OfflineBackupAccess::open_existing_key(&missing, BackupOptions::default(), || {
            calls.set(calls.get() + 1);
            Ok(Zeroizing::new(KEY))
        })
        .is_err()
    );
    assert!(!missing.exists());
    let stop = BackupStop::new();
    stop.cancel();
    assert!(matches!(
        OfflineBackupAccess::open_existing_key(
            &f.app,
            BackupOptions {
                stop,
                ..Default::default()
            },
            || {
                calls.set(calls.get() + 1);
                Ok(Zeroizing::new(KEY))
            }
        ),
        Err(BackupError::Interrupted)
    ));
    assert!(matches!(
        OfflineBackupAccess::open_existing_key(
            &f.app,
            BackupOptions {
                timeout: Duration::ZERO,
                ..Default::default()
            },
            || {
                calls.set(calls.get() + 1);
                Ok(Zeroizing::new(KEY))
            }
        ),
        Err(BackupError::LimitExceeded)
    ));
    assert_eq!(calls.get(), 0);
    assert!(!f.app.join("application.lock").exists());
}

#[test]
fn access_blocked_key_callback_retains_actual_lock_and_sticky_stop_until_real_return() {
    let f = Fixture::new();
    let path = f.app.clone();
    let stop = BackupStop::new();
    let original_stop = stop.clone();
    let (entered, waiting) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        matches!(
            OfflineBackupAccess::open_existing_key(
                path,
                BackupOptions {
                    stop: original_stop,
                    ..Default::default()
                },
                || {
                    entered.send(()).unwrap();
                    resume.recv_timeout(Duration::from_secs(5)).unwrap();
                    Ok(Zeroizing::new(KEY))
                }
            ),
            Err(BackupError::Interrupted)
        )
    });
    waiting.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(matches!(
        OfflineBackupSource::open_existing(&f.app, &KEY, BackupOptions::default()),
        Err(BackupError::Busy)
    ));
    stop.cancel();
    assert!(stop.is_cancelled());
    assert!(matches!(
        OfflineBackupAccess::open_existing_key(&f.app, BackupOptions::default(), || panic!(
            "busy owner must not call key"
        )),
        Err(BackupError::Busy)
    ));
    release.send(()).unwrap();
    assert!(worker.join().unwrap());
    drop(f.owner());
}

#[test]
fn access_key_wait_uses_original_deadline_and_never_renews_after_callback() {
    let f = Fixture::new();
    let calls = Cell::new(0);
    assert!(matches!(
        OfflineBackupAccess::open_existing_key(
            &f.app,
            BackupOptions {
                timeout: Duration::from_secs(1),
                ..Default::default()
            },
            || {
                calls.set(calls.get() + 1);
                std::thread::sleep(Duration::from_millis(1100));
                Ok(Zeroizing::new(KEY))
            }
        ),
        Err(BackupError::Interrupted)
    ));
    assert_eq!(calls.get(), 1);
    drop(f.owner());
}

#[test]
fn access_missing_key_callback_error_and_panic_release_lock_without_creating_data() {
    let f = Fixture::new();
    let before = fs::read(f.app.join("projects.db")).unwrap();
    assert!(matches!(
        OfflineBackupAccess::open_existing_key(&f.app, BackupOptions::default(), || Err(
            BackupError::Storage(Error::KeyMissing)
        )),
        Err(BackupError::Storage(Error::KeyMissing))
    ));
    drop(f.owner());
    assert!(
        catch_unwind(AssertUnwindSafe(|| OfflineBackupAccess::open_existing_key(
            &f.app,
            BackupOptions::default(),
            || panic!("synthetic key callback panic")
        )))
        .is_err()
    );
    drop(f.owner());
    assert_eq!(fs::read(f.app.join("projects.db")).unwrap(), before);
    assert_eq!(fs::read_dir(&f.base).unwrap().count(), 1);
}

#[test]
fn access_replaced_lock_during_key_callback_is_refused_before_lazy_database_open() {
    let f = Fixture::new();
    let lock = f.app.join("application.lock");
    let result = OfflineBackupAccess::open_existing_key(&f.app, BackupOptions::default(), || {
        fs::rename(&lock, f.app.join("old-lock")).unwrap();
        OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&lock)
            .unwrap();
        Ok(Zeroizing::new(KEY))
    });
    assert!(matches!(result, Err(BackupError::Drift)));
    drop(f.owner());
}

#[test]
fn access_wrong_key_fails_lazy_source_without_destination_effect_or_key_replacement() {
    let f = Fixture::new();
    let request = Uuid::new_v4();
    let destination = f.base.join("wrong");
    let before = fs::read(f.app.join("projects.db")).unwrap();
    let mut owner =
        OfflineBackupAccess::open_existing_key(&f.app, BackupOptions::default(), || {
            Ok(Zeroizing::new([1; 32]))
        })
        .unwrap();
    assert!(owner.source.is_none());
    assert!(matches!(
        owner.write_package(request, &destination),
        Err(BackupError::Storage(Error::UnlockFailed))
    ));
    no_attempt(&f.base, request, &destination);
    drop(owner);
    assert_eq!(fs::read(f.app.join("projects.db")).unwrap(), before);
    drop(f.owner());
}

#[test]
fn access_missing_live_database_still_inspects_and_restores_original_encrypted_history() {
    let f = Fixture::new();
    let package = f.package();
    let missing = f.base.join("lost-live-data");
    private(&missing);
    let mut owner =
        OfflineBackupAccess::open_existing_key(&missing, BackupOptions::default(), || {
            Ok(Zeroizing::new(KEY))
        })
        .unwrap();
    let failed_request = Uuid::new_v4();
    let failed_destination = f.base.join("no-db-backup");
    assert!(owner
        .write_package(failed_request, &failed_destination)
        .is_err());
    no_attempt(&f.base, failed_request, &failed_destination);
    drop(owner);
    let mut owner =
        OfflineBackupAccess::open_existing_key(&missing, BackupOptions::default(), || {
            Ok(Zeroizing::new(KEY))
        })
        .unwrap();
    let pin = owner.inspect(&package).unwrap();
    let destination = f.base.join("recovered");
    let request = Uuid::new_v4();
    let result = owner.restore_to_new(&pin, &destination, request).unwrap();
    assert_eq!(&result.backup, pin.summary());
    assert!(!result.execution_available);
    let observed = owner
        .inspect_request_attempt(request, &destination, true)
        .unwrap();
    assert!(observed.published);
    assert_eq!(observed.backup.as_ref(), Some(pin.summary()));
    assert!(!missing.join("projects.db").exists() && !missing.join("blobs").exists());
    let restored = Store::open(destination.join("projects.db"), &KEY).unwrap();
    let projection = restored.load_projection("saved").unwrap().unwrap();
    assert_eq!(projection.revision, 1);
    assert_eq!(projection.value, json!({"status":"unknown","stop":true}));
    assert!(restored
        .load_command_evidence("saved", "original")
        .unwrap()
        .is_some());
    assert_eq!(
        fs::read(only_blob(&destination)).unwrap(),
        fs::read(only_blob(&f.app)).unwrap()
    );
}

#[test]
fn access_real_backup_retains_one_deadline_and_exact_success_ack_after_stop() {
    let f = Fixture::new();
    let stop = BackupStop::new();
    let calls = Cell::new(0);
    let mut owner = OfflineBackupAccess::open_existing_key(
        &f.app,
        BackupOptions {
            stop: stop.clone(),
            ..Default::default()
        },
        || {
            calls.set(calls.get() + 1);
            Ok(Zeroizing::new(KEY))
        },
    )
    .unwrap();
    let original_deadline = owner.budget.deadline;
    let destination = f.base.join("backup");
    let request = Uuid::new_v4();
    let token = BackupDestination::open_existing_parent(&destination).unwrap();
    let result = owner.write_package_to(request, &token).unwrap();
    assert_eq!(
        owner.source.as_ref().unwrap().budget.deadline,
        original_deadline
    );
    assert_eq!(owner.budget.deadline, original_deadline);
    assert_eq!(calls.get(), 1);
    assert_eq!(result.blob_count, 1);
    assert!(
        !result.managed_workspace_contents_included
            && !result.key_recovery_included
            && !result.execution_available
    );
    assert_eq!(
        fs::read(only_blob(&destination)).unwrap(),
        fs::read(only_blob(&f.app)).unwrap()
    );
    stop.cancel();
    assert_eq!(owner.write_package_to(request, &token).unwrap(), result);
    assert!(matches!(
        owner.write_package_to(Uuid::new_v4(), &token),
        Err(BackupError::InvalidPackage)
    ));
    drop(owner);
    drop(f.owner());
}

#[test]
fn access_inspected_pin_crosses_access_lifetimes_and_restore_ack_is_historical_after_stop() {
    let f = Fixture::new();
    let package = f.package();
    let owner = access(&f);
    let pin = owner.inspect(&package).unwrap();
    drop(owner);
    let stop = BackupStop::new();
    let mut owner = OfflineBackupAccess::open_existing_key(
        &f.app,
        BackupOptions {
            stop: stop.clone(),
            ..Default::default()
        },
        || Ok(Zeroizing::new(KEY)),
    )
    .unwrap();
    let request = Uuid::new_v4();
    let destination = f.base.join("restored");
    let token = BackupDestination::open_existing_parent(&destination).unwrap();
    let result = owner.restore_to_destination(&pin, &token, request).unwrap();
    stop.cancel();
    fs::remove_dir_all(&package).unwrap();
    assert_eq!(
        owner.restore_to_destination(&pin, &token, request).unwrap(),
        result
    );
    assert!(matches!(
        owner.restore_to_destination(&pin, &token, Uuid::new_v4()),
        Err(BackupError::InvalidPackage)
    ));
}

#[test]
fn access_lost_backup_ack_recovers_original_destination_and_rejects_mismatched_lookup() {
    let f = Fixture::new();
    let request = Uuid::new_v4();
    let destination = f.base.join("lost-backup");
    let token = BackupDestination::open_existing_parent(&destination).unwrap();
    let stop = BackupStop::new();
    let mut owner = OfflineBackupAccess::open_existing_key(
        &f.app,
        BackupOptions {
            stop: stop.clone(),
            ..Default::default()
        },
        || Ok(Zeroizing::new(KEY)),
    )
    .unwrap();
    let hook = once_at("published", move || stop.cancel());
    assert!(matches!(
        owner.write_package_to(request, &token),
        Err(BackupError::Interrupted)
    ));
    hook.assert_ran();
    drop(hook);
    drop(owner);
    let owner = access(&f);
    let observed = owner
        .inspect_destination_attempt(request, &token, false)
        .unwrap();
    assert!(observed.published);
    assert_eq!(observed.request_id, request);
    assert!(owner
        .inspect_destination_attempt(request, &token, true)
        .is_err());
    assert!(owner
        .inspect_destination_attempt(Uuid::new_v4(), &token, false)
        .is_err());
    assert!(owner
        .inspect_request_attempt(request, f.base.join("other"), false)
        .is_err());
}

#[test]
fn access_lost_restore_ack_remains_inspectable_after_source_package_loss() {
    let f = Fixture::new();
    let package = f.package();
    let stop = BackupStop::new();
    let mut owner = OfflineBackupAccess::open_existing_key(
        &f.app,
        BackupOptions {
            stop: stop.clone(),
            ..Default::default()
        },
        || Ok(Zeroizing::new(KEY)),
    )
    .unwrap();
    let pin = owner.inspect(&package).unwrap();
    let request = Uuid::new_v4();
    let destination = f.base.join("lost-restore");
    let hook = once_at("published", move || stop.cancel());
    assert!(matches!(
        owner.restore_to_new(&pin, &destination, request),
        Err(BackupError::Interrupted)
    ));
    hook.assert_ran();
    drop(hook);
    assert!(owner.restore_to_new(&pin, &destination, request).is_err());
    drop(owner);
    fs::remove_dir_all(package).unwrap();
    let owner = access(&f);
    let status = owner
        .inspect_request_attempt(request, &destination, true)
        .unwrap();
    assert!(status.published && status.restoration);
    assert_eq!(status.backup.as_ref(), Some(pin.summary()));
}

#[test]
fn access_incomplete_original_attempt_is_data_only_and_missing_or_damaged_proof_is_error() {
    let f = Fixture::new();
    let request = Uuid::new_v4();
    let destination = f.base.join("incomplete");
    let stop = BackupStop::new();
    let mut owner = OfflineBackupAccess::open_existing_key(
        &f.app,
        BackupOptions {
            stop: stop.clone(),
            ..Default::default()
        },
        || Ok(Zeroizing::new(KEY)),
    )
    .unwrap();
    let hook = once_at("database_copied", move || stop.cancel());
    assert!(matches!(
        owner.write_package(request, &destination),
        Err(BackupError::Interrupted)
    ));
    hook.assert_ran();
    drop(hook);
    drop(owner);
    let owner = access(&f);
    let status = owner
        .inspect_request_attempt(request, &destination, false)
        .unwrap();
    assert!(!status.published && status.backup.is_none());
    let anchor = f.anchor(request);
    assert_eq!(owner.inspect_attempt(&anchor).unwrap(), status);
    mutate(&anchor.join("attempt.enc"));
    assert!(owner
        .inspect_request_attempt(request, &destination, false)
        .is_err());
    fs::remove_file(anchor.join("attempt.enc")).unwrap();
    assert!(owner.inspect_attempt(&anchor).is_err());
    assert!(!destination.exists());
}

#[test]
fn access_inspected_exact_envelope_change_refuses_restore_before_destination_effects() {
    let f = Fixture::new();
    let package = f.package();
    let mut owner = access(&f);
    let pin = owner.inspect(&package).unwrap();
    owner.verify_inspected(&pin).unwrap();
    let original = fs::read(package.join("manifest.enc")).unwrap();
    let manifest = codec::decode_manifest(&KEY, &original, &mut || Ok(())).unwrap();
    let reencoded = codec::encode_manifest(&KEY, &manifest, &mut || Ok(())).unwrap();
    assert_ne!(original, reencoded);
    fs::write(package.join("manifest.enc"), reencoded).unwrap();
    assert_eq!(
        &inspect_backup(&package, &KEY, BackupOptions::default()).unwrap(),
        pin.summary()
    );
    assert!(matches!(
        owner.verify_inspected(&pin),
        Err(BackupError::Drift)
    ));
    let request = Uuid::new_v4();
    let destination = f.base.join("changed-envelope");
    assert!(matches!(
        owner.restore_to_new(&pin, &destination, request),
        Err(BackupError::Drift)
    ));
    no_attempt(&f.base, request, &destination);
}

#[test]
fn access_equal_summary_different_authenticated_blob_membership_cannot_replace_inspection() {
    let f = Fixture::new();
    let package = f.package();
    let mut owner = access(&f);
    let pin = owner.inspect(&package).unwrap();
    let page_path = package.join("pages/00000000.enc");
    let old_page = fs::read(&page_path).unwrap();
    let mut page = codec::decode_page(
        &KEY,
        &old_page,
        pin.summary().request_id,
        0,
        &codec::empty_digest(),
        &mut || Ok(()),
    )
    .unwrap();
    assert_eq!(page.records.len(), 1);
    let other = f.base.join("other-blobs");
    let blobs = BlobStore::open(&other, &KEY).unwrap();
    let replacement = blobs
        .put(&vec![b'x'; page.records[0].reference.size as usize])
        .unwrap();
    let bytes = fs::read(other.join(format!("{}.blob", replacement.hash))).unwrap();
    assert_eq!(bytes.len() as u64, page.records[0].ciphertext.bytes);
    fs::remove_file(only_blob(&package)).unwrap();
    fs::write(
        package
            .join("blobs")
            .join(format!("{}.blob", replacement.hash)),
        &bytes,
    )
    .unwrap();
    page.records[0] = BlobRecord {
        reference: replacement,
        ciphertext: FileRecord {
            bytes: bytes.len() as u64,
            sha256: hex::encode(Sha256::digest(&bytes)),
        },
    };
    let encoded = codec::encode_page(&KEY, &page, &mut || Ok(())).unwrap();
    fs::write(page_path, &encoded).unwrap();
    let manifest_path = package.join("manifest.enc");
    let mut manifest =
        codec::decode_manifest(&KEY, &fs::read(&manifest_path).unwrap(), &mut || Ok(())).unwrap();
    manifest.pages_digest = hex::encode(Sha256::digest(encoded));
    fs::write(
        manifest_path,
        codec::encode_manifest(&KEY, &manifest, &mut || Ok(())).unwrap(),
    )
    .unwrap();
    // The replacement authenticates completely with the same aggregate summary.
    // Its actual BlobStore bytes/page chain differ, so the retained pin must refuse it.
    assert_eq!(
        &inspect_backup(&package, &KEY, BackupOptions::default()).unwrap(),
        pin.summary()
    );
    let request = Uuid::new_v4();
    let destination = f.base.join("changed-membership");
    assert!(matches!(
        owner.restore_to_new(&pin, &destination, request),
        Err(BackupError::Drift)
    ));
    no_attempt(&f.base, request, &destination);
}

#[test]
fn access_original_package_directory_replacement_is_refused_before_restore_attempt() {
    let f = Fixture::new();
    let package = f.package();
    let mut owner = access(&f);
    let pin = owner.inspect(&package).unwrap();
    fs::rename(&package, f.base.join("retained-old-package")).unwrap();
    private(&package);
    let request = Uuid::new_v4();
    let destination = f.base.join("not-restored");
    assert!(matches!(
        owner.restore_to_new(&pin, &destination, request),
        Err(BackupError::Drift)
    ));
    no_attempt(&f.base, request, &destination);
}

#[test]
fn access_retained_destination_parent_replacement_blocks_backup_restore_and_attempt_reads() {
    let f = Fixture::new();
    let package = f.package();
    let mut owner = access(&f);
    let pin = owner.inspect(&package).unwrap();
    let parent = f.base.join("chosen");
    private(&parent);
    let original_file = File::open(&parent).unwrap();
    let token = BackupDestination::from_private_directory(original_file, &parent, "data").unwrap();
    assert_eq!(token.path(), parent.join("data"));
    let old = f.base.join("original-parent");
    fs::rename(&parent, &old).unwrap();
    private(&parent);
    let request = Uuid::new_v4();
    assert!(matches!(
        owner.write_package_to(request, &token),
        Err(BackupError::Drift)
    ));
    assert!(matches!(
        owner.restore_to_destination(&pin, &token, request),
        Err(BackupError::Drift)
    ));
    assert!(matches!(
        owner.inspect_destination_attempt(request, &token, false),
        Err(BackupError::Drift)
    ));
    assert_eq!(fs::read_dir(parent).unwrap().count(), 0);
    assert_eq!(fs::read_dir(old).unwrap().count(), 0);
}

#[test]
fn access_destination_descriptor_requires_exact_private_directory_namespace_and_leaf() {
    let f = Fixture::new();
    let first = f.base.join("first");
    let second = f.base.join("second");
    private(&first);
    private(&second);
    assert!(BackupDestination::from_private_directory(
        File::open(&first).unwrap(),
        &second,
        "data"
    )
    .is_err());
    for leaf in [".", "..", "", "a/b"] {
        assert!(BackupDestination::from_private_directory(
            File::open(&first).unwrap(),
            &first,
            leaf
        )
        .is_err());
    }
    fs::set_permissions(&first, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        BackupDestination::from_private_directory(File::open(&first).unwrap(), &first, "data")
            .is_err()
    );
    let alias = f.base.join("alias");
    symlink(&second, &alias).unwrap();
    assert!(
        BackupDestination::from_private_directory(File::open(&second).unwrap(), alias, "data")
            .is_err()
    );
    assert_eq!(fs::read_dir(second).unwrap().count(), 0);
}

#[test]
fn access_stop_after_inspection_does_not_reset_deadline_or_create_restore_attempt() {
    let f = Fixture::new();
    let package = f.package();
    let stop = BackupStop::new();
    let mut owner = OfflineBackupAccess::open_existing_key(
        &f.app,
        BackupOptions {
            stop: stop.clone(),
            ..Default::default()
        },
        || Ok(Zeroizing::new(KEY)),
    )
    .unwrap();
    let deadline = owner.budget.deadline;
    let pin = owner.inspect(&package).unwrap();
    assert_eq!(owner.budget.deadline, deadline);
    stop.cancel();
    let request = Uuid::new_v4();
    let destination = f.base.join("stopped");
    assert!(matches!(
        owner.restore_to_new(&pin, &destination, request),
        Err(BackupError::Interrupted)
    ));
    no_attempt(&f.base, request, &destination);
    assert_eq!(owner.budget.deadline, deadline);
}

#[test]
fn access_pin_change_after_restore_copy_is_rechecked_before_publication() {
    let f = Fixture::new();
    let package = f.package();
    let mut owner = access(&f);
    let pin = owner.inspect(&package).unwrap();
    let manifest_path = package.join("manifest.enc");
    let hook = once_at("restore_data_copied", move || {
        let original = fs::read(&manifest_path).unwrap();
        let manifest = codec::decode_manifest(&KEY, &original, &mut || Ok(())).unwrap();
        fs::write(
            &manifest_path,
            codec::encode_manifest(&KEY, &manifest, &mut || Ok(())).unwrap(),
        )
        .unwrap();
    });
    let request = Uuid::new_v4();
    let destination = f.base.join("late-change");
    assert!(matches!(
        owner.restore_to_new(&pin, &destination, request),
        Err(BackupError::Drift)
    ));
    hook.assert_ran();
    drop(hook);
    assert!(!destination.exists());
    let observed = owner
        .inspect_request_attempt(request, &destination, true)
        .unwrap();
    assert!(!observed.published);
}
