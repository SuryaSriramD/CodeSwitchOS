use super::*;
#[path = "backup_access_tests.rs"]
mod access;
#[path = "backup_v3_tests.rs"]
mod v3;
use crate::{BlobStore, CommitInventory, NewEvent, Store};
use serde_json::json;
use std::{
    cell::Cell,
    os::unix::{
        ffi::OsStringExt,
        fs::{symlink, PermissionsExt},
    },
    panic::{catch_unwind, AssertUnwindSafe},
    rc::Rc,
};

const KEY: [u8; 32] = [94; 32];
const PROJECT: &str = "00000000-0000-4000-8000-000000000041";
struct Fixture {
    _temporary: tempfile::TempDir,
    base: PathBuf,
    app: PathBuf,
}
fn private(path: &Path) {
    fs::create_dir(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}
impl Fixture {
    fn new() -> Self {
        Self::at_schema(None)
    }
    fn at_schema(legacy: Option<i64>) -> Self {
        let temporary = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let base = temporary.path().canonicalize().unwrap();
        let app = base.join("application");
        private(&app);
        let value = json!({"status":"unknown","stop":true});
        let events = [NewEvent::new(
            PROJECT,
            "checkpoint",
            json!({"text":"verified original evidence"}),
        )];
        let store = if let Some(version) = legacy {
            let fixture = crate::commit_engine::legacy_fixture::LegacyFixture::new(
                &app.join("projects.db"),
                &KEY,
                version,
            );
            fixture.commit("saved", 0, "original", &value, &events);
            fixture.finish()
        } else {
            let store = Store::open(app.join("projects.db"), &KEY).unwrap();
            store
                .commit_with_inventory(
                    "saved",
                    0,
                    "original",
                    &value,
                    &events,
                    &[],
                    &[],
                    &CommitInventory::project(PROJECT, 1),
                )
                .unwrap();
            store
        };
        let blobs = BlobStore::open(app.join("blobs"), &KEY).unwrap();
        blobs.put(b"actual original encrypted payload").unwrap();
        drop(store);
        Self {
            _temporary: temporary,
            base,
            app,
        }
    }
    fn owner(&self) -> OfflineBackupSource {
        OfflineBackupSource::open_existing(&self.app, &KEY, BackupOptions::default()).unwrap()
    }
    fn package(&self) -> PathBuf {
        let path = self.base.join("package");
        self.owner().write_package(Uuid::new_v4(), &path).unwrap();
        path
    }
    fn anchor(&self, request: Uuid) -> PathBuf {
        attempt_anchor(&self.base, request)
    }
}
struct Hook {
    fired: Rc<Cell<bool>>,
}
impl Hook {
    fn assert_ran(&self) {
        assert!(
            self.fired.get(),
            "the intended failure boundary was not reached"
        );
    }
}
impl Drop for Hook {
    fn drop(&mut self) {
        TEST_HOOK.with(|h| {
            h.borrow_mut().take();
        });
    }
}
fn once_at(wanted: &'static str, mut action: impl FnMut() + 'static) -> Hook {
    let fired = Rc::new(Cell::new(false));
    let observed = fired.clone();
    TEST_HOOK.with(|h| {
        assert!(h.borrow().is_none());
        *h.borrow_mut() = Some(Box::new(move |stage| {
            if stage == wanted && !observed.replace(true) {
                action();
            }
        }));
    });
    Hook { fired }
}
fn attempt_anchor(base: &Path, request: Uuid) -> PathBuf {
    let prefix = format!(".codeswitch-backup-{request}-");
    let found: Vec<_> = fs::read_dir(base)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(&prefix))
        })
        .collect();
    assert_eq!(found.len(), 1, "one retained original attempt expected");
    found[0].clone()
}
fn mutate(path: &Path) {
    let mut data = fs::read(path).unwrap();
    let index = data.len() / 2;
    data[index] ^= 1;
    fs::write(path, data).unwrap();
}
fn exact_names(path: &Path) -> BTreeSet<String> {
    fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}
fn only_blob(path: &Path) -> PathBuf {
    fs::read_dir(path.join("blobs"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
}

#[test]
fn encrypted_package_restores_exact_sql_inventory_search_outbox_and_unindexed_ciphertext() {
    let f = Fixture::new();
    let original = Store::open(f.app.join("projects.db"), &KEY).unwrap();
    let projection = original.load_projection("saved").unwrap();
    assert_eq!(projection.as_ref().unwrap().revision, 1);
    let evidence = original.load_command_evidence("saved", "original").unwrap();
    assert!(evidence.is_some());
    let search = serde_json::to_value(original.search(PROJECT, "verified", 20).unwrap()).unwrap();
    let outbox = serde_json::to_value(original.pending_outbox(20).unwrap()).unwrap();
    assert!(!search.as_array().unwrap().is_empty());
    assert!(!outbox.as_array().unwrap().is_empty());
    let inventory =
        serde_json::to_value(original.project_deletion_inventory(PROJECT).unwrap()).unwrap();
    drop(original);
    let bytes = fs::read(only_blob(&f.app)).unwrap();
    let package = f.package();
    let summary = inspect_backup(&package, &KEY, BackupOptions::default()).unwrap();
    assert_eq!(summary.blob_count, 1);
    assert!(
        !summary.managed_workspace_contents_included
            && !summary.key_recovery_included
            && !summary.execution_available
    );
    let target = f.base.join("restored");
    let result = restore_backup_to_new(
        &package,
        &target,
        &KEY,
        Uuid::new_v4(),
        BackupOptions::default(),
    )
    .unwrap();
    assert_eq!(result.backup, summary);
    assert!(!result.execution_available);
    assert_eq!(fs::read(only_blob(&target)).unwrap(), bytes);
    let recovered = Store::open(target.join("projects.db"), &KEY).unwrap();
    assert_eq!(recovered.load_projection("saved").unwrap(), projection);
    assert_eq!(
        recovered
            .load_command_evidence("saved", "original")
            .unwrap(),
        evidence
    );
    assert_eq!(
        serde_json::to_value(recovered.search(PROJECT, "verified", 20).unwrap()).unwrap(),
        search
    );
    assert_eq!(
        serde_json::to_value(recovered.pending_outbox(20).unwrap()).unwrap(),
        outbox
    );
    assert_eq!(
        serde_json::to_value(recovered.project_deletion_inventory(PROJECT).unwrap()).unwrap(),
        inventory
    );
    assert!(
        recovered
            .commit_with_inventory(
                "saved",
                0,
                "original",
                &json!({"status":"unknown","stop":true}),
                &[NewEvent::new(
                    PROJECT,
                    "checkpoint",
                    json!({"text":"verified original evidence"})
                )],
                &[],
                &[],
                &CommitInventory::project(PROJECT, 1)
            )
            .unwrap()
            .duplicate
    );
}
#[test]
fn actual_application_lock_and_cloned_file_description_exclude_offline_source() {
    let f = Fixture::new();
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(f.app.join("application.lock"))
        .unwrap();
    assert_eq!(
        unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    let retained = lock.try_clone().unwrap();
    drop(lock);
    assert!(matches!(
        OfflineBackupSource::open_existing(&f.app, &KEY, BackupOptions::default()),
        Err(BackupError::Busy)
    ));
    drop(retained);
    let owner = f.owner();
    assert!(matches!(
        OfflineBackupSource::open_existing(&f.app, &KEY, BackupOptions::default()),
        Err(BackupError::Busy)
    ));
    drop(owner);
    drop(f.owner());
}
#[test]
fn wrong_key_constructor_releases_lock_without_creating_a_package_or_changing_logical_source() {
    let f = Fixture::new();
    assert!(matches!(
        OfflineBackupSource::open_existing(&f.app, &[1; 32], BackupOptions::default()),
        Err(BackupError::Storage(Error::UnlockFailed))
    ));
    let mut owner = f.owner();
    owner
        .write_package(Uuid::new_v4(), f.base.join("good"))
        .unwrap();
    let current = Store::open(f.app.join("projects.db"), &KEY).unwrap();
    assert_eq!(
        current.load_projection("saved").unwrap().unwrap().revision,
        1
    );
}
#[test]
fn committed_orphan_wal_without_shm_is_included_by_sqlite_backup() {
    let f = Fixture::new();
    let store = Store::open(f.app.join("projects.db"), &KEY).unwrap();
    store
        .connection
        .lock()
        .unwrap()
        .set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
            true,
        )
        .unwrap();
    store
        .commit(
            "saved",
            1,
            "wal-only",
            &json!({"state":"committed in WAL"}),
            &[],
        )
        .unwrap();
    drop(store);
    let wal = f.app.join("projects.db-wal");
    assert!(fs::metadata(&wal).unwrap().len() > 32);
    let shm = f.app.join("projects.db-shm");
    if shm.exists() {
        fs::remove_file(&shm).unwrap();
    }
    assert!(!shm.exists());
    let original_db = fs::read(f.app.join("projects.db")).unwrap();
    let original_wal = fs::read(&wal).unwrap();
    let mut owner = f.owner();
    let package = f.base.join("wal-package");
    owner.write_package(Uuid::new_v4(), &package).unwrap();
    let expected_names: BTreeSet<_> = [
        "attempt.enc",
        "projects.db",
        "pages",
        "blobs",
        "manifest.enc",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(exact_names(&package), expected_names);
    let copied = crate::open_keyed(&package.join("projects.db"), &KEY, true).unwrap();
    assert_eq!(
        copied
            .query_row("PRAGMA journal_mode", [], |row| row.get::<_, String>(0))
            .unwrap(),
        "delete"
    );
    drop(copied);
    let summary = inspect_backup(&package, &KEY, BackupOptions::default()).unwrap();
    assert_eq!(summary.blob_count, 1);
    assert_eq!(exact_names(&package), expected_names);
    // A genuine committed-WAL/no-SHM shape, constructed via SQLite's close
    // policy, not a claim that a process-kill or native lifecycle was exercised.
    assert_eq!(fs::read(f.app.join("projects.db")).unwrap(), original_db);
    assert_eq!(fs::read(&wal).unwrap(), original_wal);
    let target = f.base.join("wal-restored");
    restore_backup_to_new(
        &package,
        &target,
        &KEY,
        Uuid::new_v4(),
        BackupOptions::default(),
    )
    .unwrap();
    assert_eq!(
        Store::open(target.join("projects.db"), &KEY)
            .unwrap()
            .load_projection("saved")
            .unwrap()
            .unwrap()
            .value,
        json!({"state":"committed in WAL"})
    );
}
#[test]
fn cancellation_leaves_original_attempt_and_fresh_owner_cannot_recapture_newer_source() {
    let f = Fixture::new();
    let request = Uuid::new_v4();
    let stop = BackupStop::new();
    let mut owner = OfflineBackupSource::open_existing(
        &f.app,
        &KEY,
        BackupOptions {
            stop: stop.clone(),
            ..Default::default()
        },
    )
    .unwrap();
    let hook = once_at("database_copied", move || stop.cancel());
    let target = f.base.join("cancelled");
    assert!(matches!(
        owner.write_package(request, &target),
        Err(BackupError::Interrupted)
    ));
    hook.assert_ran();
    drop(hook);
    drop(owner);
    assert!(!target.exists());
    let anchor = f.anchor(request);
    let old_db = fs::read(anchor.join("payload/projects.db")).unwrap();
    let source = Store::open(f.app.join("projects.db"), &KEY).unwrap();
    source
        .commit("saved", 1, "newer", &json!({"newer":true}), &[])
        .unwrap();
    drop(source);
    assert!(matches!(
        f.owner().write_package(request, &target),
        Err(BackupError::IncompleteAttempt { .. })
    ));
    assert_eq!(
        fs::read(anchor.join("payload/projects.db")).unwrap(),
        old_db
    );
    let status = inspect_backup_attempt(&anchor, &KEY, BackupOptions::default()).unwrap();
    assert_eq!(status.request_id, request);
    assert!(!status.published && status.backup.is_none());
}
#[test]
fn lost_backup_publication_reply_is_recovered_without_recapturing() {
    let f = Fixture::new();
    let request = Uuid::new_v4();
    let target = f.base.join("lost-ack");
    let stop = BackupStop::new();
    let mut owner = OfflineBackupSource::open_existing(
        &f.app,
        &KEY,
        BackupOptions {
            stop: stop.clone(),
            ..Default::default()
        },
    )
    .unwrap();
    let hook = once_at("published", move || stop.cancel());
    assert!(matches!(
        owner.write_package(request, &target),
        Err(BackupError::Interrupted)
    ));
    hook.assert_ran();
    drop(hook);
    drop(owner);
    let status = inspect_backup_attempt(f.anchor(request), &KEY, BackupOptions::default()).unwrap();
    assert!(status.published);
    assert_eq!(status.backup.unwrap().request_id, request);
    assert!(matches!(
        f.owner().write_package(request, &target),
        Err(BackupError::DestinationExists)
    ));
}
#[test]
fn exact_retained_success_ack_precedes_sticky_stop_but_different_request_is_rejected() {
    let f = Fixture::new();
    let request = Uuid::new_v4();
    let target = f.base.join("ack");
    let stop = BackupStop::new();
    let mut owner = OfflineBackupSource::open_existing(
        &f.app,
        &KEY,
        BackupOptions {
            stop: stop.clone(),
            ..Default::default()
        },
    )
    .unwrap();
    let expected = owner.write_package(request, &target).unwrap();
    stop.cancel();
    assert_eq!(owner.write_package(request, &target).unwrap(), expected);
    assert!(matches!(
        owner.write_package(Uuid::new_v4(), &target),
        Err(BackupError::InvalidPackage)
    ));
}
#[test]
fn lost_restore_reply_is_inspectable_after_original_package_is_unavailable() {
    let f = Fixture::new();
    let package = f.package();
    let request = Uuid::new_v4();
    let summary = inspect_backup(&package, &KEY, BackupOptions::default()).unwrap();
    let stop = BackupStop::new();
    let signal = stop.clone();
    let hook = once_at("published", move || signal.cancel());
    let target = f.base.join("restored-lost-ack");
    assert!(matches!(
        restore_backup_to_new(
            &package,
            &target,
            &KEY,
            request,
            BackupOptions {
                stop,
                ..Default::default()
            }
        ),
        Err(BackupError::Interrupted)
    ));
    hook.assert_ran();
    drop(hook);
    fs::rename(&package, f.base.join("package-unavailable")).unwrap();
    let status = inspect_backup_attempt(f.anchor(request), &KEY, BackupOptions::default()).unwrap();
    assert_eq!(status.request_id, request);
    assert!(status.published && status.restoration);
    assert_eq!(status.backup.unwrap(), summary);
    assert_eq!(status.destination, target);
}
// The callback cannot unwind: it only sets a Cell and the original sticky atomic.
struct SqlProgress {
    stop: BackupStop,
    reached: Cell<bool>,
}
unsafe extern "C" fn cancel_from_sql_progress(data: *mut std::ffi::c_void) -> i32 {
    let progress = unsafe { &*data.cast::<SqlProgress>() };
    progress.reached.set(true);
    progress.stop.cancel();
    0 // The real scoped watcher, not this callback, must interrupt SQLite.
}
struct SqlProgressGuard<'a> {
    connection: &'a Connection,
    _progress: &'a SqlProgress,
}
impl<'a> SqlProgressGuard<'a> {
    fn install(connection: &'a Connection, progress: &'a SqlProgress) -> Self {
        // Both borrowed values outlive the registration, including unwind. SQL
        // uses this connection synchronously under the caller's original guard.
        unsafe {
            rusqlite::ffi::sqlite3_progress_handler(
                connection.handle(),
                100,
                Some(cancel_from_sql_progress),
                std::ptr::from_ref(progress).cast_mut().cast(),
            );
        }
        Self {
            connection,
            _progress: progress,
        }
    }
}
impl Drop for SqlProgressGuard<'_> {
    fn drop(&mut self) {
        unsafe {
            rusqlite::ffi::sqlite3_progress_handler(
                self.connection.handle(),
                0,
                None,
                std::ptr::null_mut(),
            );
        }
    }
}
#[test]
fn sqlite_interrupt_uses_original_stop_and_connection_remains_usable() {
    let f = Fixture::new();
    let store = Store::open(f.app.join("projects.db"), &KEY).unwrap();
    let stop = BackupStop::new();
    let progress = SqlProgress {
        stop: stop.clone(),
        reached: Cell::new(false),
    };
    let budget = Budget::new(BackupOptions {
        stop,
        ..Default::default()
    })
    .unwrap();
    let connection = store.connection.lock().unwrap();
    let guard = SqlProgressGuard::install(&connection, &progress);
    let result = sql(&connection, &budget, || {
        let _: i64 = connection.query_row("WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<1000000000) SELECT sum(x) FROM n", [], |row| row.get(0))?;
        Ok(())
    });
    assert!(
        progress.reached.get(),
        "the real SQLite VM must start before Stop"
    );
    assert!(matches!(result, Err(BackupError::Interrupted)));
    drop(guard);
    assert_eq!(
        connection
            .query_row("SELECT 1", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        1
    );
}
#[test]
fn sqlite_watcher_is_joined_promptly_during_panic_unwind() {
    let f = Fixture::new();
    let store = Store::open(f.app.join("projects.db"), &KEY).unwrap();
    let connection = store.connection.lock().unwrap();
    let budget = Budget::new(BackupOptions {
        timeout: Duration::from_secs(30),
        ..Default::default()
    })
    .unwrap();
    let start = Instant::now();
    assert!(catch_unwind(AssertUnwindSafe(|| sql::<()>(
        &connection,
        &budget,
        || panic!("synthetic caller unwind")
    )))
    .is_err());
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "watcher waited for original deadline instead of scope-local sender drop"
    );
    assert_eq!(
        connection
            .query_row("SELECT 1", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        1
    );
}
#[test]
fn expired_original_deadline_cannot_be_renewed_at_package_write() {
    let f = Fixture::new();
    let mut owner = f.owner();
    owner.budget.deadline = Instant::now();
    assert!(matches!(
        owner.write_package(Uuid::new_v4(), f.base.join("expired")),
        Err(BackupError::Interrupted)
    ));
    assert!(!f.base.join("expired").exists());
}
#[test]
fn external_source_commit_after_snapshot_refuses_completed_package() {
    let f = Fixture::new();
    let app = f.app.clone();
    let mut owner = f.owner();
    let hook = once_at("database_copied", move || {
        let s = Store::open(app.join("projects.db"), &KEY).unwrap();
        s.commit("saved", 1, "external", &json!({"new":true}), &[])
            .unwrap();
    });
    let target = f.base.join("drift");
    assert!(matches!(
        owner.write_package(Uuid::new_v4(), &target),
        Err(BackupError::Drift)
    ));
    hook.assert_ran();
    drop(hook);
    assert!(!target.exists());
}
#[test]
fn source_root_replacement_and_lock_replacement_refuse_publication() {
    for replace_root in [false, true] {
        let f = Fixture::new();
        let app = f.app.clone();
        let moved = f.base.join("held-original");
        let mut owner = f.owner();
        let hook = once_at("database_copied", move || {
            if replace_root {
                fs::rename(&app, &moved).unwrap();
                private(&app);
            } else {
                fs::rename(app.join("application.lock"), app.join("old.lock")).unwrap();
                fs::write(app.join("application.lock"), b"").unwrap();
            }
        });
        let target = f.base.join("replaced");
        assert!(matches!(
            owner.write_package(Uuid::new_v4(), &target),
            Err(BackupError::Drift)
        ));
        hook.assert_ran();
        drop(hook);
        assert!(!target.exists());
    }
}
#[test]
fn destination_race_never_clobbers_existing_directory() {
    let f = Fixture::new();
    let target = f.base.join("raced");
    let path = target.clone();
    let hook = once_at("before_publish", move || {
        private(&path);
        fs::write(path.join("sentinel"), b"owned elsewhere").unwrap();
    });
    assert!(matches!(
        f.owner().write_package(Uuid::new_v4(), &target),
        Err(BackupError::DestinationExists)
    ));
    hook.assert_ran();
    drop(hook);
    assert_eq!(
        fs::read(target.join("sentinel")).unwrap(),
        b"owned elsewhere"
    );
}
#[test]
fn malformed_temporary_symlink_and_hardlinked_blob_entries_never_disappear_from_coverage() {
    for mode in [0, 1, 2] {
        let f = Fixture::new();
        let path = only_blob(&f.app);
        match mode {
            0 => fs::write(f.app.join("blobs/unfinished.tmp"), b"partial").unwrap(),
            1 => {
                let original = f.base.join("actual-original");
                fs::rename(&path, &original).unwrap();
                symlink(original, &path).unwrap();
            }
            _ => fs::hard_link(&path, f.base.join("blob-hardlink")).unwrap(),
        }
        let target = f.base.join("invalid");
        assert!(f.owner().write_package(Uuid::new_v4(), &target).is_err());
        assert!(!target.exists());
    }
}
#[test]
fn preexisting_sqlite_sidecar_symlink_is_rejected_before_keyed_open() {
    let f = Fixture::new();
    let other = f.base.join("unrelated");
    fs::write(&other, b"must remain exact").unwrap();
    let wal = f.app.join("projects.db-wal");
    if wal.exists() {
        fs::remove_file(&wal).unwrap();
    }
    symlink(&other, &wal).unwrap();
    assert!(OfflineBackupSource::open_existing(&f.app, &KEY, BackupOptions::default()).is_err());
    assert_eq!(fs::read(&other).unwrap(), b"must remain exact");
}
#[test]
fn wrong_key_truncated_manifest_and_changed_ciphertext_refuse_restore_without_destination() {
    let f = Fixture::new();
    let package = f.package();
    let target = f.base.join("bad-key");
    assert!(restore_backup_to_new(
        &package,
        &target,
        &[9; 32],
        Uuid::new_v4(),
        BackupOptions::default()
    )
    .is_err());
    assert!(!target.exists());
    let manifest = package.join("manifest.enc");
    let original = fs::read(&manifest).unwrap();
    fs::write(&manifest, &original[..original.len() - 1]).unwrap();
    assert!(inspect_backup(&package, &KEY, BackupOptions::default()).is_err());
    fs::write(&manifest, original).unwrap();
    mutate(&only_blob(&package));
    assert!(restore_backup_to_new(
        &package,
        &target,
        &KEY,
        Uuid::new_v4(),
        BackupOptions::default()
    )
    .is_err());
    assert!(!target.exists());
}
#[test]
fn database_edit_after_sql_integrity_is_detected_by_final_retained_evidence() {
    let f = Fixture::new();
    let package = f.package();
    let db = package.join("projects.db");
    let hook = once_at("package_sql_verified", move || mutate(&db));
    assert!(matches!(
        inspect_backup(&package, &KEY, BackupOptions::default()),
        Err(BackupError::Drift)
    ));
    hook.assert_ran();
    drop(hook);
}
#[test]
fn extra_blob_added_after_catalog_read_refuses_successful_inspection() {
    let f = Fixture::new();
    let package = f.package();
    let root = package.join("blobs");
    let hook = once_at("records_read", move || {
        BlobStore::open(&root, &KEY)
            .unwrap()
            .put(b"new unlisted object")
            .unwrap();
    });
    assert!(matches!(
        inspect_backup(&package, &KEY, BackupOptions::default()),
        Err(BackupError::Drift) | Err(BackupError::LimitExceeded)
    ));
    hook.assert_ran();
    drop(hook);
}
#[test]
fn changed_page_after_decode_and_extra_page_are_detected_before_inspection_success() {
    for extra in [false, true] {
        let f = Fixture::new();
        let package = f.package();
        let pages = package.join("pages");
        let hook = once_at("records_read", move || {
            if extra {
                fs::write(pages.join("00000001.enc"), b"unlisted").unwrap();
            } else {
                mutate(&pages.join("00000000.enc"));
            }
        });
        assert!(matches!(
            inspect_backup(&package, &KEY, BackupOptions::default()),
            Err(BackupError::Drift) | Err(BackupError::LimitExceeded)
        ));
        hook.assert_ran();
        drop(hook);
    }
}
#[test]
fn staged_database_changed_at_last_publication_boundary_is_not_published() {
    let f = Fixture::new();
    let request = Uuid::new_v4();
    let base = f.base.clone();
    let hook = once_at("before_publish", move || {
        let anchor = attempt_anchor(&base, request);
        mutate(&anchor.join("payload/projects.db"));
    });
    let target = f.base.join("bad-staging");
    assert!(matches!(
        f.owner().write_package(request, &target),
        Err(BackupError::InvalidPackage)
    ));
    hook.assert_ran();
    drop(hook);
    assert!(!target.exists());
}
#[test]
fn restore_detects_source_drift_and_retains_original_incomplete_attempt() {
    let f = Fixture::new();
    let package = f.package();
    let db = package.join("projects.db");
    let request = Uuid::new_v4();
    let hook = once_at("restore_data_copied", move || mutate(&db));
    let target = f.base.join("bad-restore");
    assert!(
        restore_backup_to_new(&package, &target, &KEY, request, BackupOptions::default()).is_err()
    );
    hook.assert_ran();
    drop(hook);
    assert!(!target.exists());
    assert!(f.anchor(request).join("payload/projects.db").exists());
}
#[test]
fn multipage_physical_catalog_includes_all_unindexed_blobs_with_exact_counts() {
    let f = Fixture::new();
    let blobs = BlobStore::open(f.app.join("blobs"), &KEY).unwrap();
    for n in 0..128 {
        blobs
            .put(format!("unindexed physical object {n}").as_bytes())
            .unwrap();
    }
    let package = f.package();
    let summary = inspect_backup(&package, &KEY, BackupOptions::default()).unwrap();
    assert_eq!(summary.blob_count, 129);
    assert_eq!(fs::read_dir(package.join("pages")).unwrap().count(), 2);
    let recovered = f.base.join("many");
    restore_backup_to_new(
        &package,
        &recovered,
        &KEY,
        Uuid::new_v4(),
        BackupOptions::default(),
    )
    .unwrap();
    assert_eq!(fs::read_dir(recovered.join("blobs")).unwrap().count(), 129);
}
#[test]
fn explicit_operation_limits_refuse_without_truncating_physical_catalog() {
    let f = Fixture::new();
    let target = f.base.join("limited");
    let mut owner = OfflineBackupSource::open_existing(
        &f.app,
        &KEY,
        BackupOptions {
            limits: BackupLimits {
                max_blobs: 0,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    assert!(matches!(
        owner.write_package(Uuid::new_v4(), &target),
        Err(BackupError::LimitExceeded)
    ));
    assert!(!target.exists());
    assert_eq!(fs::read_dir(f.app.join("blobs")).unwrap().count(), 1);

    // The keyed SQLCipher page-size result is text. Its parsed size must enforce
    // the original database cap before creating even the staged destination DB.
    let f = Fixture::new();
    let original_database = fs::read(f.app.join("projects.db")).unwrap();
    let original_blob = fs::read(only_blob(&f.app)).unwrap();
    let target = f.base.join("database-limited");
    let request = Uuid::new_v4();
    let mut owner = OfflineBackupSource::open_existing(
        &f.app,
        &KEY,
        BackupOptions {
            limits: BackupLimits {
                max_database_bytes: 1,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    assert!(matches!(
        owner.write_package(request, &target),
        Err(BackupError::LimitExceeded)
    ));
    assert!(!target.exists());
    assert!(!f.anchor(request).join("payload/projects.db").exists());
    assert_eq!(
        fs::read(f.app.join("projects.db")).unwrap(),
        original_database
    );
    assert_eq!(fs::read(only_blob(&f.app)).unwrap(), original_blob);
}
#[test]
fn non_utf8_source_or_destination_ancestor_is_rejected_without_lossy_binding() {
    let f = Fixture::new();
    let bad = f
        .base
        .join(std::ffi::OsString::from_vec(b"invalid-\xff".to_vec()));
    // Exercise the path validator even on filesystems that cannot store this name.
    // The descriptor is a genuine existing private directory; only its path view
    // is deliberately invalid, and this must never become positive authority.
    for invalid_path in [bad.clone(), bad.join("application")] {
        assert!(matches!(
            Directory::from_file(invalid_path, File::open(&f.app).unwrap()),
            Err(BackupError::InvalidPackage)
        ));
    }
    let original_database = fs::read(f.app.join("projects.db")).unwrap();
    let original_blob = fs::read(only_blob(&f.app)).unwrap();
    match fs::create_dir(&bad) {
        Ok(()) => fs::set_permissions(&bad, fs::Permissions::from_mode(0o700)).unwrap(),
        Err(error) if error.raw_os_error() == Some(libc::EILSEQ) => {
            eprintln!("filesystem rejected invalid UTF-8 name with EILSEQ; direct held-directory path validation passed; source/destination/restore path-operation subcases are unsupported on this filesystem");
            assert!(!bad.exists());
            assert_eq!(
                fs::read(f.app.join("projects.db")).unwrap(),
                original_database
            );
            assert_eq!(fs::read(only_blob(&f.app)).unwrap(), original_blob);
            assert!(!f.app.join("application.lock").exists());
            assert_eq!(fs::read_dir(&f.base).unwrap().count(), 1);
            return;
        }
        Err(error) => panic!("unexpected invalid-name fixture creation failure: {error}"),
    }
    fs::rename(&f.app, bad.join("application")).unwrap();
    assert!(matches!(
        OfflineBackupSource::open_existing(bad.join("application"), &KEY, BackupOptions::default()),
        Err(BackupError::InvalidPackage)
    ));
    let f = Fixture::new();
    let bad = f
        .base
        .join(std::ffi::OsString::from_vec(b"invalid-\xff".to_vec()));
    private(&bad);
    assert!(matches!(
        f.owner().write_package(Uuid::new_v4(), bad.join("package")),
        Err(BackupError::InvalidPackage)
    ));
    assert!(fs::read_dir(&bad).unwrap().next().is_none());
    let package = f.package();
    assert!(matches!(
        restore_backup_to_new(
            &package,
            bad.join("restored"),
            &KEY,
            Uuid::new_v4(),
            BackupOptions::default()
        ),
        Err(BackupError::InvalidPackage)
    ));
    assert!(fs::read_dir(&bad).unwrap().next().is_none());
}
#[test]
fn legacy_schema_source_is_not_migrated_and_restored_store_migrates_only_on_later_open() {
    let f = Fixture::at_schema(Some(2));
    let package = f.package();
    let original = crate::open_keyed(&f.app.join("projects.db"), &KEY, true).unwrap();
    assert_eq!(
        original
            .query_row("PRAGMA user_version", [], |r| r.get::<_, u64>(0))
            .unwrap(),
        2
    );
    drop(original);
    let target = f.base.join("legacy");
    let recovered = restore_backup_to_new(
        &package,
        &target,
        &KEY,
        Uuid::new_v4(),
        BackupOptions::default(),
    )
    .unwrap();
    assert_eq!(recovered.backup.schema_version, 2);
    let before = crate::open_keyed(&target.join("projects.db"), &KEY, true).unwrap();
    assert_eq!(
        before
            .query_row("PRAGMA user_version", [], |r| r.get::<_, u64>(0))
            .unwrap(),
        2
    );
    drop(before);
    let later = Store::open(target.join("projects.db"), &KEY).unwrap();
    assert_eq!(
        later.load_projection("saved").unwrap().unwrap().value,
        json!({"status":"unknown","stop":true})
    );
    assert_eq!(
        later
            .connection
            .lock()
            .unwrap()
            .query_row("PRAGMA user_version", [], |r| r.get::<_, u64>(0))
            .unwrap(),
        crate::SCHEMA_VERSION as u64
    );
}
#[test]
fn cancelled_before_open_has_no_attempt_or_new_application_lock() {
    let f = Fixture::new();
    let stop = BackupStop::new();
    stop.cancel();
    assert!(matches!(
        OfflineBackupSource::open_existing(
            &f.app,
            &KEY,
            BackupOptions {
                stop,
                ..Default::default()
            }
        ),
        Err(BackupError::Interrupted)
    ));
    assert!(!f.app.join("application.lock").exists());
}

#[test]
fn empty_physical_catalog_roundtrips_zero_pages_and_preserves_sql_evidence() {
    let f = Fixture::new();
    fs::remove_file(only_blob(&f.app)).unwrap();
    let source = Store::open(f.app.join("projects.db"), &KEY).unwrap();
    let projection = source.load_projection("saved").unwrap().unwrap();
    let evidence = source
        .load_command_evidence("saved", "original")
        .unwrap()
        .unwrap();
    let search = serde_json::to_value(source.search(PROJECT, "verified", 20).unwrap()).unwrap();
    assert!(!search.as_array().unwrap().is_empty());
    drop(source);
    let package = f.package();
    let summary = inspect_backup(&package, &KEY, BackupOptions::default()).unwrap();
    assert_eq!(summary.blob_count, 0);
    assert_eq!(summary.ciphertext_bytes, 0);
    assert!(exact_names(&package.join("pages")).is_empty());
    assert!(exact_names(&package.join("blobs")).is_empty());
    let target = f.base.join("empty-restored");
    let restored = restore_backup_to_new(
        &package,
        &target,
        &KEY,
        Uuid::new_v4(),
        BackupOptions::default(),
    )
    .unwrap();
    assert_eq!(restored.backup, summary);
    assert!(exact_names(&target.join("pages")).is_empty());
    assert!(exact_names(&target.join("blobs")).is_empty());
    let recovered = Store::open(target.join("projects.db"), &KEY).unwrap();
    assert_eq!(
        recovered.load_projection("saved").unwrap(),
        Some(projection)
    );
    assert_eq!(
        recovered
            .load_command_evidence("saved", "original")
            .unwrap(),
        Some(evidence)
    );
    assert_eq!(
        serde_json::to_value(recovered.search(PROJECT, "verified", 20).unwrap()).unwrap(),
        search
    );
}
#[test]
fn source_private_directory_mode_change_refuses_publication() {
    for blob_directory in [false, true] {
        let f = Fixture::new();
        let path = if blob_directory {
            f.app.join("blobs")
        } else {
            f.app.clone()
        };
        let request = Uuid::new_v4();
        let mut owner = f.owner();
        let hook = once_at("database_copied", move || {
            fs::set_permissions(&path, fs::Permissions::from_mode(0o750)).unwrap()
        });
        let target = f.base.join("mode-changed");
        assert!(matches!(
            owner.write_package(request, &target),
            Err(BackupError::Drift)
        ));
        hook.assert_ran();
        drop(hook);
        assert!(!target.exists());
        assert!(f.anchor(request).join("payload/projects.db").is_file());
    }
}
#[test]
fn physical_blob_removed_after_authenticated_read_refuses_inspection() {
    let f = Fixture::new();
    let package = f.package();
    let blob = only_blob(&package);
    let hook = once_at("records_read", move || fs::remove_file(&blob).unwrap());
    assert!(matches!(
        inspect_backup(&package, &KEY, BackupOptions::default()),
        Err(BackupError::Drift)
    ));
    hook.assert_ran();
}
#[test]
fn staged_restore_database_changed_before_publication_retains_unpublished_attempt() {
    let f = Fixture::new();
    let package = f.package();
    let expected = inspect_backup(&package, &KEY, BackupOptions::default()).unwrap();
    let request = Uuid::new_v4();
    let base = f.base.clone();
    let hook = once_at("before_publish", move || {
        mutate(&attempt_anchor(&base, request).join("payload/projects.db"))
    });
    let target = f.base.join("restore-db-tampered");
    assert!(matches!(
        restore_backup_to_new(&package, &target, &KEY, request, BackupOptions::default()),
        Err(BackupError::InvalidPackage)
    ));
    hook.assert_ran();
    drop(hook);
    assert!(!target.exists());
    assert_eq!(
        inspect_backup(&package, &KEY, BackupOptions::default()).unwrap(),
        expected
    );
    let anchor = f.anchor(request);
    assert!(anchor.join("payload/projects.db").is_file());
    let retained = inspect_backup_attempt(&anchor, &KEY, BackupOptions::default()).unwrap();
    assert_eq!(retained.request_id, request);
    assert!(retained.restoration && !retained.published && retained.backup.is_none());
}
fn refuses_changed_restore_attempt(payload: bool) {
    let f = Fixture::new();
    let package = f.package();
    let expected = inspect_backup(&package, &KEY, BackupOptions::default()).unwrap();
    let request = Uuid::new_v4();
    let base = f.base.clone();
    let hook = once_at("before_publish", move || {
        let anchor = attempt_anchor(&base, request);
        mutate(&anchor.join(if payload {
            "payload/attempt.enc"
        } else {
            "attempt.enc"
        }));
    });
    let target = f.base.join("restore-attempt-tampered");
    assert!(matches!(
        restore_backup_to_new(&package, &target, &KEY, request, BackupOptions::default()),
        Err(BackupError::Drift)
    ));
    hook.assert_ran();
    drop(hook);
    assert!(!target.exists());
    let anchor = f.anchor(request);
    let retained_db = fs::read(anchor.join("payload/projects.db")).unwrap();
    assert_eq!(
        inspect_backup(&package, &KEY, BackupOptions::default()).unwrap(),
        expected
    );
    assert!(
        matches!(restore_backup_to_new(&package, &target, &KEY, request, BackupOptions::default()), Err(BackupError::IncompleteAttempt { path }) if path == anchor)
    );
    assert_eq!(
        fs::read(anchor.join("payload/projects.db")).unwrap(),
        retained_db
    );
    assert!(!target.exists());
}
#[test]
fn final_restore_payload_attempt_mutation_refuses_publication_and_recopy() {
    refuses_changed_restore_attempt(true);
}
#[test]
fn final_restore_anchor_attempt_mutation_refuses_publication_and_recopy() {
    refuses_changed_restore_attempt(false);
}
#[test]
fn completed_restore_attempt_mutation_during_inspection_refuses_published_status() {
    let f = Fixture::new();
    let package = f.package();
    let target = f.base.join("complete-restore");
    let request = Uuid::new_v4();
    restore_backup_to_new(&package, &target, &KEY, request, BackupOptions::default()).unwrap();
    let anchor = f.anchor(request);
    let before = inspect_backup_attempt(&anchor, &KEY, BackupOptions::default()).unwrap();
    assert!(before.published && before.restoration);
    assert_eq!(before.request_id, request);
    let path = target.join("attempt.enc");
    let hook = once_at("package_sql_verified", move || mutate(&path));
    assert!(matches!(
        inspect_backup_attempt(&anchor, &KEY, BackupOptions::default()),
        Err(BackupError::Drift)
    ));
    hook.assert_ran();
}
#[test]
fn interrupted_restore_retry_retains_original_attempt_without_recopying() {
    let f = Fixture::new();
    let package = f.package();
    let request = Uuid::new_v4();
    let target = f.base.join("interrupted-restore");
    let stop = BackupStop::new();
    let signal = stop.clone();
    let hook = once_at("restore_data_copied", move || signal.cancel());
    assert!(matches!(
        restore_backup_to_new(
            &package,
            &target,
            &KEY,
            request,
            BackupOptions {
                stop,
                ..Default::default()
            }
        ),
        Err(BackupError::Interrupted)
    ));
    hook.assert_ran();
    drop(hook);
    let anchor = f.anchor(request);
    let attempt_bytes = fs::read(anchor.join("attempt.enc")).unwrap();
    let database_bytes = fs::read(anchor.join("payload/projects.db")).unwrap();
    let database_inode = fs::metadata(anchor.join("payload/projects.db"))
        .unwrap()
        .ino();
    let source = Store::open(f.app.join("projects.db"), &KEY).unwrap();
    source
        .commit(
            "saved",
            1,
            "newer-before-retry",
            &json!({"newer":true}),
            &[],
        )
        .unwrap();
    drop(source);
    let different_package = f.base.join("newer-package");
    f.owner()
        .write_package(Uuid::new_v4(), &different_package)
        .unwrap();
    assert!(
        matches!(restore_backup_to_new(&different_package, &target, &KEY, request, BackupOptions::default()), Err(BackupError::IncompleteAttempt { path }) if path == anchor)
    );
    assert_eq!(fs::read(anchor.join("attempt.enc")).unwrap(), attempt_bytes);
    assert_eq!(
        fs::read(anchor.join("payload/projects.db")).unwrap(),
        database_bytes
    );
    assert_eq!(
        fs::metadata(anchor.join("payload/projects.db"))
            .unwrap()
            .ino(),
        database_inode
    );
    assert!(!target.exists());
    let status = inspect_backup_attempt(&anchor, &KEY, BackupOptions::default()).unwrap();
    assert_eq!(status.request_id, request);
    assert_eq!(status.destination, target);
    assert!(status.restoration && !status.published && status.backup.is_none());
}

#[test]
fn original_sql_stop_interrupts_a_statement_started_after_an_idle_gap() {
    let f = Fixture::new();
    let store = Store::open(f.app.join("projects.db"), &KEY).unwrap();
    let connection = store.connection.lock().unwrap();
    let stop = BackupStop::new();
    let budget = Budget::new(BackupOptions {
        stop: stop.clone(),
        ..Default::default()
    })
    .unwrap();
    let sql_interrupted = Cell::new(false);
    let fallback_used = std::sync::atomic::AtomicBool::new(false);
    let interrupt = connection.get_interrupt_handle();
    let idle_interrupt_observed = Cell::new(false);
    let result = sql(&connection, &budget, || {
        stop.cancel();
        // The pinned SQLCipher implementation sets this atomic even while idle;
        // a subsequent parser/VM start clears it. Observe the actual original
        // watcher, not a sleep or the later failure-bounding fallback.
        let witness_deadline = Instant::now() + Duration::from_secs(2);
        while unsafe { rusqlite::ffi::sqlite3_is_interrupted(connection.handle()) } == 0 {
            if Instant::now() >= witness_deadline {
                return Err(BackupError::InvalidPackage);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        idle_interrupt_observed.set(true);
        std::thread::scope(|scope| {
            let (done, completion) = mpsc::channel();
            let fallback = &fallback_used;
            scope.spawn(move || {
                // This fallback is created only after the original idle signal
                // was witnessed. It bounds a failure, and cannot make it pass.
                if completion
                    .recv_timeout(Duration::from_secs(2))
                    .is_err_and(|e| matches!(e, mpsc::RecvTimeoutError::Timeout))
                {
                    fallback.store(true, std::sync::atomic::Ordering::SeqCst);
                    interrupt.interrupt();
                }
            });
            let query = connection.query_row("WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<1000000000) SELECT sum(x) FROM n", [], |row| row.get::<_, i64>(0));
            sql_interrupted.set(matches!(&query, Err(rusqlite::Error::SqliteFailure(error, _)) if error.code == rusqlite::ErrorCode::OperationInterrupted));
            let _ = done.send(());
            query?;
            Ok(())
        })
    });
    assert!(
        idle_interrupt_observed.get(),
        "the original watcher must signal while SQLite is idle"
    );
    assert!(
        sql_interrupted.get(),
        "the original watcher must interrupt active SQLite"
    );
    assert!(
        !fallback_used.load(std::sync::atomic::Ordering::SeqCst),
        "only the failure-bounding fallback interrupted SQLite"
    );
    assert!(matches!(result, Err(BackupError::Interrupted)));
    assert_eq!(
        connection
            .query_row("SELECT 1", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        1
    );
}
struct CloseProbe {
    lock: PathBuf,
    observed: std::sync::Arc<std::sync::atomic::AtomicU8>,
}
unsafe extern "C" fn close_probe_function(
    context: *mut rusqlite::ffi::sqlite3_context,
    _: i32,
    _: *mut *mut rusqlite::ffi::sqlite3_value,
) {
    unsafe {
        rusqlite::ffi::sqlite3_result_null(context);
    }
}
unsafe extern "C" fn close_probe_destroy(data: *mut std::ffi::c_void) {
    // SQLite owns this exact Box after registration and calls xDestroy once.
    // Record the outcome without assertions or unwinding across the C boundary.
    let probe = unsafe { Box::from_raw(data.cast::<CloseProbe>()) };
    let result = catch_unwind(AssertUnwindSafe(|| {
        match OpenOptions::new().read(true).write(true).open(&probe.lock) {
            Err(_) => 3,
            Ok(file) => {
                if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                    2
                } else if std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock {
                    1
                } else {
                    4
                }
            }
        }
    }))
    .unwrap_or(9);
    probe
        .observed
        .store(result, std::sync::atomic::Ordering::SeqCst);
}
#[test]
fn sqlite_connection_closes_before_original_application_lock_is_released() {
    let f = Fixture::new();
    let owner = f.owner();
    let observed = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0));
    let probe = Box::new(CloseProbe {
        lock: f.app.join("application.lock"),
        observed: observed.clone(),
    });
    // There are no retained statements. sqlite3_close runs this function's
    // destructor while dropping the first owner field, before its lock field.
    let result = unsafe {
        rusqlite::ffi::sqlite3_create_function_v2(
            owner.connection.handle(),
            c"backup_close_probe".as_ptr(),
            0,
            rusqlite::ffi::SQLITE_UTF8,
            Box::into_raw(probe).cast(),
            Some(close_probe_function),
            None,
            None,
            Some(close_probe_destroy),
        )
    };
    // SQLite also invokes xDestroy on registration failure, so ownership is
    // transferred on either result; Rust must not reclaim the pointer here.
    assert_eq!(result, rusqlite::ffi::SQLITE_OK);
    assert_eq!(observed.load(std::sync::atomic::Ordering::SeqCst), 0);
    drop(owner);
    assert_eq!(
        observed.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the actual lock must still exclude a fresh file description during SQLite close"
    );
    drop(f.owner());
}

#[test]
fn staged_recovery_lock_symlink_is_rejected_without_touching_external_file() {
    let f = Fixture::new();
    let package = f.package();
    let request = Uuid::new_v4();
    let base = f.base.clone();
    let external = f.base.join("external-lock-sentinel");
    fs::write(&external, b"not an application lock").unwrap();
    let other = external.clone();
    let hook = once_at("before_publish", move || {
        let lock = attempt_anchor(&base, request).join("payload/application.lock");
        fs::remove_file(&lock).unwrap();
        symlink(&other, &lock).unwrap();
    });
    let destination = f.base.join("invalid-recovery-lock");
    assert!(matches!(
        restore_backup_to_new(&package, &destination, &KEY, request, BackupOptions::default()),
        Err(BackupError::Io(error)) if error.raw_os_error() == Some(libc::ELOOP)
    ));
    hook.assert_ran();
    drop(hook);
    assert!(!destination.exists());
    assert!(f.anchor(request).join("payload/projects.db").is_file());
    assert_eq!(fs::read(external).unwrap(), b"not an application lock");
}

#[test]
fn managed_archive_encrypts_nested_binary_executable_symlink_and_activates_new_store() {
    let fixture = Fixture::new();
    let working = fixture.app.join("workspaces");
    private(&working);
    private(&working.join("peer"));
    fs::write(
        working.join("peer/secret.txt"),
        b"private agent draft never plaintext in package",
    )
    .unwrap();
    fs::write(
        working.join("peer/binary.bin"),
        vec![0x9a; 1024 * 1024 + 29],
    )
    .unwrap();
    fs::write(working.join("peer/check"), b"#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(
        working.join("peer/check"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    symlink("secret.txt", working.join("peer/link")).unwrap();
    let package = fixture.package();
    let summary = inspect_backup(&package, &KEY, BackupOptions::default()).unwrap();
    assert!(summary.managed_workspace_contents_included);
    let ciphertext = fs::read(package.join("workspaces.enc")).unwrap();
    assert!(!ciphertext
        .windows(b"secret.txt".len())
        .any(|w| w == b"secret.txt"));
    assert!(!ciphertext
        .windows(25)
        .any(|w| w == b"private agent draft never "));
    let restored = fixture.base.join("restored");
    restore_backup_to_new(
        &package,
        &restored,
        &KEY,
        Uuid::new_v4(),
        BackupOptions::default(),
    )
    .unwrap();
    assert!(!restored.join("workspaces").exists());
    let original = fs::read(fixture.app.join("projects.db")).unwrap();
    let access =
        OfflineBackupAccess::open_existing_key(&fixture.app, BackupOptions::default(), || {
            Ok(Zeroizing::new(KEY))
        })
        .unwrap();
    let request = Uuid::new_v4();
    let active = access.activate_restored(&restored, request).unwrap();
    assert_eq!(
        active_store_path(&fixture.app, &KEY).unwrap(),
        active.directory
    );
    assert_eq!(
        access.activate_restored(&restored, request).unwrap(),
        active
    );
    assert_eq!(
        fs::read(active.directory.join("workspaces/peer/secret.txt")).unwrap(),
        b"private agent draft never plaintext in package"
    );
    assert_eq!(
        fs::read(active.directory.join("workspaces/peer/binary.bin")).unwrap(),
        vec![0x9a; 1024 * 1024 + 29]
    );
    assert_eq!(
        fs::read_link(active.directory.join("workspaces/peer/link")).unwrap(),
        PathBuf::from("secret.txt")
    );
    assert_eq!(
        fs::metadata(active.directory.join("workspaces/peer/check"))
            .unwrap()
            .mode()
            & 0o777,
        0o700
    );
    assert_eq!(fs::read(fixture.app.join("projects.db")).unwrap(), original);
    assert!(restored.join("projects.db").exists());
    drop(access);
    let store = Store::open(active.directory.join("projects.db"), &KEY).unwrap();
    assert_eq!(
        store.load_projection("saved").unwrap().unwrap().value["status"],
        "unknown"
    );
    mutate(&fixture.app.join("active-store.enc"));
    assert!(active_store_path(&fixture.app, &KEY).is_err());
}
#[test]
fn managed_archive_tampering_or_source_drift_never_produces_usable_recovery() {
    let fixture = Fixture::new();
    private(&fixture.app.join("workspaces"));
    fs::write(fixture.app.join("workspaces/draft"), b"before").unwrap();
    let path = fixture.app.join("workspaces/draft");
    let hook = once_at("before_seal", move || {
        fs::write(&path, b"changed during backup").unwrap()
    });
    let target = fixture.base.join("incomplete");
    assert!(fixture
        .owner()
        .write_package(Uuid::new_v4(), &target)
        .is_err());
    hook.assert_ran();
    drop(hook);
    assert!(!target.exists());
    let package = fixture.package();
    mutate(&package.join("workspaces.enc"));
    assert!(inspect_backup(&package, &KEY, BackupOptions::default()).is_err());
    let target = fixture.base.join("not-restored");
    assert!(restore_backup_to_new(
        &package,
        &target,
        &KEY,
        Uuid::new_v4(),
        BackupOptions::default()
    )
    .is_err());
    assert!(!target.exists());
}
#[test]
fn old_v1_restore_can_be_activated_without_managed_content_or_original_store_replacement() {
    let fixture = Fixture::new();
    let package = fixture.package();
    v3::rewrite_manifest(&package, |manifest| {
        manifest.version = 1;
        manifest.managed_roots.clear();
    });
    assert_eq!(
        inspect_backup(&package, &KEY, BackupOptions::default())
            .unwrap()
            .format_version,
        1
    );
    let restored = fixture.base.join("restored");
    restore_backup_to_new(
        &package,
        &restored,
        &KEY,
        Uuid::new_v4(),
        BackupOptions::default(),
    )
    .unwrap();
    let access =
        OfflineBackupAccess::open_existing_key(&fixture.app, BackupOptions::default(), || {
            Ok(Zeroizing::new(KEY))
        })
        .unwrap();
    let active = access.activate_restored(&restored, Uuid::new_v4()).unwrap();
    assert!(!active.managed_workspaces);
    assert!(fixture.app.join("projects.db").exists());
    assert!(active.directory.join("projects.db").exists());
    assert!(!active.directory.join("workspaces").exists());
}
#[test]
fn selected_backup_owner_retains_base_activation_and_selected_store_locks() {
    let fixture = Fixture::new();
    let package = fixture.package();
    let restored = fixture.base.join("restored");
    restore_backup_to_new(
        &package,
        &restored,
        &KEY,
        Uuid::new_v4(),
        BackupOptions::default(),
    )
    .unwrap();
    let access =
        OfflineBackupAccess::open_existing_key(&fixture.app, BackupOptions::default(), || {
            Ok(Zeroizing::new(KEY))
        })
        .unwrap();
    let active = access.activate_restored(&restored, Uuid::new_v4()).unwrap();
    drop(access);
    let selected =
        OfflineBackupAccess::open_existing_key(&fixture.app, BackupOptions::default(), || {
            Ok(Zeroizing::new(KEY))
        })
        .unwrap()
        .select_active_store()
        .unwrap();
    assert!(matches!(
        OfflineBackupAccess::open_existing_key(&fixture.app, BackupOptions::default(), || panic!(
            "base key callback must not run without its lock"
        )),
        Err(BackupError::Busy)
    ));
    assert!(matches!(
        OfflineBackupAccess::open_existing_key(
            &active.directory,
            BackupOptions::default(),
            || panic!("selected key callback must not run without its lock")
        ),
        Err(BackupError::Busy)
    ));
    drop(selected);
    assert!(
        OfflineBackupAccess::open_existing_key(&fixture.app, BackupOptions::default(), || Ok(
            Zeroizing::new(KEY)
        ))
        .is_ok()
    );
}
#[test]
fn activation_interruption_keeps_original_selected_and_exact_prepared_retry_is_verified() {
    let fixture = Fixture::new();
    private(&fixture.app.join("workspaces"));
    fs::write(fixture.app.join("workspaces/draft"), b"retained").unwrap();
    let package = fixture.package();
    let restored = fixture.base.join("restored");
    restore_backup_to_new(
        &package,
        &restored,
        &KEY,
        Uuid::new_v4(),
        BackupOptions::default(),
    )
    .unwrap();
    let stop = BackupStop::new();
    let observed = stop.clone();
    let request = Uuid::new_v4();
    let owner = OfflineBackupAccess::open_existing_key(
        &fixture.app,
        BackupOptions {
            stop,
            ..Default::default()
        },
        || Ok(Zeroizing::new(KEY)),
    )
    .unwrap();
    let hook = once_at("activation_before_selection", move || observed.cancel());
    assert!(owner.activate_restored(&restored, request).is_err());
    hook.assert_ran();
    drop(hook);
    drop(owner);
    assert_eq!(active_store_path(&fixture.app, &KEY).unwrap(), fixture.app);
    assert!(fixture.app.join("projects.db").exists());
    let access =
        OfflineBackupAccess::open_existing_key(&fixture.app, BackupOptions::default(), || {
            Ok(Zeroizing::new(KEY))
        })
        .unwrap();
    let active = access.activate_restored(&restored, request).unwrap();
    assert_eq!(
        active_store_path(&fixture.app, &KEY).unwrap(),
        active.directory
    );
}
#[test]
fn edited_prepared_working_copy_is_not_activated_from_an_old_receipt() {
    let fixture = Fixture::new();
    private(&fixture.app.join("workspaces"));
    fs::write(fixture.app.join("workspaces/draft"), b"retained").unwrap();
    let package = fixture.package();
    let restored = fixture.base.join("restored");
    restore_backup_to_new(
        &package,
        &restored,
        &KEY,
        Uuid::new_v4(),
        BackupOptions::default(),
    )
    .unwrap();
    let request = Uuid::new_v4();
    let changed = fixture
        .app
        .join("restored-stores")
        .join(request.to_string())
        .join("workspaces/draft");
    let hook = once_at("activation_before_selection", move || {
        fs::write(&changed, b"external edit").unwrap()
    });
    let owner =
        OfflineBackupAccess::open_existing_key(&fixture.app, BackupOptions::default(), || {
            Ok(Zeroizing::new(KEY))
        })
        .unwrap();
    assert!(owner.activate_restored(&restored, request).is_err());
    hook.assert_ran();
    drop(hook);
    assert!(owner.activate_restored(&restored, request).is_err());
    assert_eq!(active_store_path(&fixture.app, &KEY).unwrap(), fixture.app);
}

#[test]
fn restored_inspection_maps_saved_copy_without_original_machine_and_never_follows_links() {
    let f = Fixture::new();
    private(&f.app.join("workspaces"));
    private(&f.app.join("workspaces/peers"));
    private(&f.app.join("workspaces/peers/agent-demo"));
    fs::write(
        f.app.join("workspaces/peers/agent-demo/file.ts"),
        b"const recovered = true;\n",
    )
    .unwrap();
    symlink(
        "/etc/passwd",
        f.app.join("workspaces/peers/agent-demo/outside"),
    )
    .unwrap();
    let catalog = json!({"revision":1,"copies":[{"id":"agent:demo","projectId":PROJECT,"root":f.app.join("workspaces/peers/agent-demo")}]});
    {
        let store = Store::open(f.app.join("projects.db"), &KEY).unwrap();
        store
            .commit(
                "project.managed-agent-copies.v1",
                0,
                "catalog",
                &catalog,
                &[],
            )
            .unwrap();
    }
    let package = f.package();
    let restored = f.base.join("restored");
    restore_backup_to_new(
        &package,
        &restored,
        &KEY,
        Uuid::new_v4(),
        BackupOptions::default(),
    )
    .unwrap();
    let owner = OfflineBackupAccess::open_existing_key(&f.app, BackupOptions::default(), || {
        Ok(Zeroizing::new(KEY))
    })
    .unwrap();
    let active = owner.activate_restored(&restored, Uuid::new_v4()).unwrap();
    let view = owner.inspect_restored_generation(active.id).unwrap();
    assert!(view.active);
    assert_eq!(
        view.copies[0].restored_root,
        Some(active.directory.join("workspaces/peers/agent-demo"))
    );
    assert_eq!(
        owner
            .read_restored_managed_file(active.id, "peers/agent-demo/file.ts")
            .unwrap(),
        b"const recovered = true;\n"
    );
    assert!(owner
        .read_restored_managed_file(active.id, "peers/agent-demo/outside")
        .is_err());
    assert!(owner
        .read_restored_managed_file(active.id, "../projects.db")
        .is_err());
    let store = Store::open(active.directory.join("projects.db"), &KEY).unwrap();
    assert_eq!(
        store
            .load_projection("project.managed-agent-copies.v1")
            .unwrap()
            .unwrap()
            .value,
        catalog
    );
}
#[test]
fn retention_keeps_active_original_and_uncertain_stores_but_trashes_settled_inactive_generation() {
    let f = Fixture::new();
    let package = f.package();
    let restored = f.base.join("restored");
    restore_backup_to_new(
        &package,
        &restored,
        &KEY,
        Uuid::new_v4(),
        BackupOptions::default(),
    )
    .unwrap();
    let owner = OfflineBackupAccess::open_existing_key(&f.app, BackupOptions::default(), || {
        Ok(Zeroizing::new(KEY))
    })
    .unwrap();
    let older = owner.activate_restored(&restored, Uuid::new_v4()).unwrap();
    let active = owner.activate_restored(&restored, Uuid::new_v4()).unwrap();
    let trash = f.base.join("trash");
    private(&trash);
    assert!(owner
        .trash_restored_generation(active.id, Uuid::new_v4(), &trash, |_| panic!(
            "active store must not reach predicate"
        ))
        .is_err());
    assert!(owner
        .trash_restored_generation(Uuid::nil(), Uuid::new_v4(), &trash, |_| panic!(
            "original store cannot be selected"
        ))
        .is_err());
    assert!(owner
        .trash_restored_generation(older.id, Uuid::new_v4(), &trash, |store| {
            assert!(store.load_projection("saved").unwrap().is_some());
            Ok(false)
        })
        .is_err());
    assert!(older.directory.exists());
    let moved = owner
        .trash_restored_generation(older.id, Uuid::new_v4(), &trash, |_| Ok(true))
        .unwrap();
    assert!(!older.directory.exists());
    assert!(moved.join("projects.db").is_file());
    assert!(f.app.join("projects.db").is_file());
    assert_eq!(active_store_path(&f.app, &KEY).unwrap(), active.directory);
}
#[test]
fn retention_rechecks_exact_directory_before_trash_after_owner_predicate() {
    let f = Fixture::new();
    let package = f.package();
    let restored = f.base.join("restored");
    restore_backup_to_new(
        &package,
        &restored,
        &KEY,
        Uuid::new_v4(),
        BackupOptions::default(),
    )
    .unwrap();
    let owner = OfflineBackupAccess::open_existing_key(&f.app, BackupOptions::default(), || {
        Ok(Zeroizing::new(KEY))
    })
    .unwrap();
    let older = owner.activate_restored(&restored, Uuid::new_v4()).unwrap();
    owner.activate_restored(&restored, Uuid::new_v4()).unwrap();
    let original = older.directory.clone();
    let retained = f.base.join("retained-original");
    let moved = retained.clone();
    let hook = once_at("retention_before_trash", move || {
        fs::rename(&original, &moved).unwrap();
        private(&original);
        fs::write(original.join("do-not-trash"), b"replacement").unwrap();
    });
    let trash = f.base.join("trash");
    private(&trash);
    assert!(owner
        .trash_restored_generation(older.id, Uuid::new_v4(), &trash, |_| Ok(true))
        .is_err());
    hook.assert_ran();
    assert!(retained.join("projects.db").exists());
    assert!(older.directory.join("do-not-trash").exists());
    assert_eq!(fs::read_dir(trash).unwrap().count(), 0);
}
#[test]
fn newly_appearing_managed_roots_refuse_publication() {
    for kind in ManagedRootKind::ALL {
        let f = Fixture::new();
        let root = f.app.join(kind.directory_name());
        let hook = once_at("before_seal", move || private(&root));
        assert!(matches!(
            f.owner()
                .write_package(Uuid::new_v4(), f.base.join("must-not-publish")),
            Err(BackupError::Drift)
        ));
        hook.assert_ran();
        assert!(!f.base.join("must-not-publish").exists());
    }
}
