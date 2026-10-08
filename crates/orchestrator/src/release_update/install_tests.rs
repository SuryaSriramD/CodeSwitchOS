use super::super::tests::{archive, extract, trust, Fixture};
use super::*;
use codeswitch_storage::{BackupOptions, BlobStore, OfflineBackupSource, Store};
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};
const KEY: [u8; 32] = [97; 32];
struct Recovery {
    _dir: tempfile::TempDir,
    package: PathBuf,
    access: OfflineBackupAccess,
    inspected: InspectedBackup,
}
impl Recovery {
    fn new() -> Self {
        // Disposable, separate synthetic source: this cannot prove binding to
        // the live application store, and the preview must retain that blocker.
        let dir = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let app = dir.path().join("source");
        fs::create_dir(&app).unwrap();
        fs::set_permissions(&app, fs::Permissions::from_mode(0o700)).unwrap();
        drop(Store::open(app.join("projects.db"), &KEY).unwrap());
        drop(BlobStore::open(app.join("blobs"), &KEY).unwrap());
        let package = dir.path().join("recovery");
        let mut source =
            OfflineBackupSource::open_existing(&app, &KEY, BackupOptions::default()).unwrap();
        source.write_package(Uuid::new_v4(), &package).unwrap();
        drop(source);
        let access = OfflineBackupAccess::open_existing_key(&app, BackupOptions::default(), || {
            Ok(zeroize::Zeroizing::new(KEY))
        })
        .unwrap();
        let inspected = access.inspect(&package).unwrap();
        Self {
            _dir: dir,
            package,
            access,
            inspected,
        }
    }
}
fn prepared<'a>(stage: &'a mut ArtifactStage<'_>, f: &Fixture) -> BundlePreparation<'a> {
    let mut preparation = stage
        .prepare_bundle(&f.session, f.helper.clone(), trust())
        .unwrap();
    preparation
        .run_once(|o| {
            // Recovery-journal fixture only, never actual signature qualification.
            let tree = extract(o)?;
            o.completed = bundle_commands::CHECKS;
            Ok(tree)
        })
        .unwrap();
    preparation
}
#[test]
fn exact_ack_records_only_inert_intent_and_lost_ack_recovers_without_new_work() {
    let f = Fixture::new();
    let recovery = Recovery::new();
    let mut stage = f.stage(&archive(|_| {}));
    let id = stage.request_id();
    let mut preparation = prepared(&mut stage, &f);
    let mut intent = preparation
        .preview_install_intent(&f.session, &recovery.access, &recovery.inspected)
        .unwrap();
    let view = intent.preview().clone();
    assert!(view
        .blockers
        .contains(&InstallIntentBlocker::OriginalSourceBackupBindingUnproven));
    assert!(view
        .blockers
        .contains(&InstallIntentBlocker::PreviousBundlePreservationUnproven));
    assert_eq!(view.replacement, InstallReplacementState::Unavailable);
    assert_eq!(view.launch_health, InstallLaunchHealth::NotAssessed);
    let ack = intent.acknowledge_exact_preview(&view).unwrap();
    FAULT.set(1);
    assert!(intent.record(ack).is_err());
    let saved = f.service().inspect_install_intent(id).unwrap().unwrap();
    assert_eq!(saved.0, view);
    assert!(!saved.1.execution_available);
    intent.stop(); // Historical receipt lookup remains available after Stop.
    assert_eq!(intent.recover_original_result().unwrap(), saved.1);
    assert!(intent.acknowledge_exact_preview(&view).is_err());
}
#[test]
fn changed_display_or_ack_from_replaced_preview_cannot_record() {
    let f = Fixture::new();
    let recovery = Recovery::new();
    let mut stage = f.stage(&archive(|_| {}));
    let mut preparation = prepared(&mut stage, &f);
    let original = preparation
        .preview_install_intent(&f.session, &recovery.access, &recovery.inspected)
        .unwrap();
    let mut changed = original.preview().clone();
    changed.blockers.clear();
    assert!(original.acknowledge_exact_preview(&changed).is_err());
    let ack = original
        .acknowledge_exact_preview(original.preview())
        .unwrap();
    drop(original);
    let mut next = preparation
        .preview_install_intent(&f.session, &recovery.access, &recovery.inspected)
        .unwrap();
    assert!(next.record(ack).is_err());
    assert!(f
        .service()
        .inspect_install_intent(next.preview.request_id)
        .unwrap()
        .is_none());
}
#[test]
fn backup_drift_after_preview_prevents_acknowledged_intent_commit() {
    let f = Fixture::new();
    let recovery = Recovery::new();
    let mut stage = f.stage(&archive(|_| {}));
    let mut preparation = prepared(&mut stage, &f);
    let mut intent = preparation
        .preview_install_intent(&f.session, &recovery.access, &recovery.inspected)
        .unwrap();
    let ack = intent.acknowledge_exact_preview(intent.preview()).unwrap();
    let manifest = recovery.package.join("manifest.enc");
    let mut bytes = fs::read(&manifest).unwrap();
    bytes[0] ^= 1;
    fs::write(&manifest, bytes).unwrap();
    assert!(intent.record(ack).is_err());
    assert!(f
        .service()
        .inspect_install_intent(intent.preview.request_id)
        .unwrap()
        .is_none());
}
#[test]
fn tree_drift_replaced_core_and_expiry_prevent_first_intent_commit() {
    for mode in 0..3 {
        let f = Fixture::new();
        let recovery = Recovery::new();
        let mut stage = f.stage(&archive(|_| {}));
        let mut preparation = prepared(&mut stage, &f);
        let mut intent = preparation
            .preview_install_intent(&f.session, &recovery.access, &recovery.inspected)
            .unwrap();
        let ack = intent.acknowledge_exact_preview(intent.preview()).unwrap();
        match mode {
            0 => fs::write(
                intent
                    .preparation
                    .tree
                    .as_ref()
                    .unwrap()
                    .path()
                    .join("CodeSwitchOS.app/Contents/Info.plist"),
                b"changed",
            )
            .unwrap(),
            1 => {
                let authority = ExecutionAuthority::new(&f.store);
                authority
                    .begin_core("changed", authority.snapshot().unwrap().revision)
                    .unwrap();
            }
            _ => intent.deadline = Instant::now() - Duration::from_secs(1),
        }
        assert!(intent.record(ack).is_err());
        assert!(f
            .service()
            .inspect_install_intent(intent.preview.request_id)
            .unwrap()
            .is_none());
    }
}
#[test]
fn missing_intent_head_or_original_body_never_reconstructs_acknowledgment() {
    for head in [false, true] {
        let f = Fixture::new();
        let recovery = Recovery::new();
        let mut stage = f.stage(&archive(|_| {}));
        let mut preparation = prepared(&mut stage, &f);
        let mut intent = preparation
            .preview_install_intent(&f.session, &recovery.access, &recovery.inspected)
            .unwrap();
        let ack = intent.acknowledge_exact_preview(intent.preview()).unwrap();
        let saved = intent.record(ack).unwrap();
        let sql = rusqlite::Connection::open(f._dir.path().join("bundle.db")).unwrap();
        sql.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
            .unwrap();
        sql.pragma_update(None, "foreign_keys", "OFF").unwrap();
        if head {
            sql.execute("DELETE FROM projections WHERE projection_key='application.release-install-intent.v1'",[]).unwrap();
        } else {
            sql.execute(
                "DELETE FROM commands WHERE command_id=?1",
                [format!(
                    "release-install-intent:{}:acknowledged",
                    saved.request_id
                )],
            )
            .unwrap();
        }
        assert!(f
            .service()
            .inspect_install_intent(saved.request_id)
            .is_err());
        assert!(intent.recover_original_result().is_err());
    }
}
#[test]
fn matching_schema_observation_never_closes_original_backup_or_binary_gates() {
    let recovery = Recovery::new();
    let schema = codeswitch_storage::supported_schema_version() as u64;
    let mut summary = recovery.inspected.summary().clone();
    let initial = blockers(&summary, schema);
    assert!(!initial.contains(&InstallIntentBlocker::BackupSchemaMismatch));
    for gate in [
        InstallIntentBlocker::PreviousBundlePreservationUnproven,
        InstallIntentBlocker::PreviousBinaryCompatibilityUnproven,
        InstallIntentBlocker::OriginalSourceBackupBindingUnproven,
        InstallIntentBlocker::OriginalSourceLockHandoffUnproven,
    ] {
        assert!(initial.contains(&gate));
    }
    summary.schema_version += 1;
    assert!(blockers(&summary, schema).contains(&InstallIntentBlocker::BackupSchemaMismatch));
    summary.managed_workspace_contents_included = false;
    assert!(
        blockers(&summary, schema).contains(&InstallIntentBlocker::ManagedRecoveryCoverageUnproven)
    );
}
