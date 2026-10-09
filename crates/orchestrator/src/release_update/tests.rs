use super::*;
use codeswitch_storage::{BlobStore, OfflineBackupSource, Store};
use ed25519_dalek::{Signer, SigningKey};
use std::os::unix::fs::PermissionsExt;
use uuid::Uuid;

const SEED: [u8; 32] = [73; 32];
const NOW: u64 = 1_800_000_000_000;
const STORE_KEY: [u8; 32] = [71; 32];
pub(super) fn trust() -> NativeReleaseTrust {
    // A test-only process lifetime key, never in production/all-features code.
    static KEY: std::sync::OnceLock<[NativeReleaseKey; 1]> = std::sync::OnceLock::new();
    NativeReleaseTrust::pinned(KEY.get_or_init(|| {
        [NativeReleaseKey {
            id: "synthetic-release-only",
            ed25519: SigningKey::from_bytes(&SEED).verifying_key().to_bytes(),
        }]
    }))
}
fn version(major: u32) -> ReleaseVersion {
    ReleaseVersion {
        major,
        minor: 0,
        patch: 0,
    }
}
pub(super) fn installation() -> NativeInstallation {
    NativeInstallation {
        release_sequence: 1,
        version: version(1),
        channel: ReleaseChannel::LocalBeta,
        platform: ReleasePlatform::MacosAarch64,
        macos_version: version(14),
        rollout_id: Uuid::from_u128(41),
    }
}
pub(super) fn payload(generation: u64) -> ReleaseManifest {
    let schema = codeswitch_storage::supported_schema_version() as u64;
    ReleaseManifest {
        schema: 1,
        generation,
        issued_at_ms: NOW - 1000,
        expires_at_ms: NOW + 1000,
        channel: ReleaseChannel::LocalBeta,
        release_sequence: 2,
        version: version(2),
        artifact: ReleaseArtifact {
            platform: ReleasePlatform::MacosAarch64,
            format: ArtifactFormat::MacosAppTarGz,
            minimum_macos: version(14),
            sha256: "a1".repeat(32),
            size_bytes: 1024,
            data_schema: SchemaCompatibility {
                reads_min: schema,
                reads_max: schema + 1,
                writes: schema + 1,
            },
            source_evidence_sha256: "b2".repeat(32),
        },
        rollout_salt: "c3".repeat(32),
        rollout_basis_points: 10_000,
        download: None,
    }
}
pub(super) fn sign(payload: ReleaseManifest) -> Vec<u8> {
    let signature_hex = SigningKey::from_bytes(&SEED)
        .sign(&signature::signing_bytes(&payload).unwrap())
        .to_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    serde_json::to_vec(&SignedReleaseManifest {
        key_id: "synthetic-release-only".into(),
        payload,
        signature_hex,
    })
    .unwrap()
}
fn store(directory: &tempfile::TempDir) -> Store {
    Store::open(directory.path().join("release.db"), &STORE_KEY).unwrap()
}
fn accept(service: &ReleaseUpdateService<'_>, payload: ReleaseManifest) -> ReleaseReceipt {
    storage::accept_at(service, Uuid::new_v4(), &sign(payload), NOW).unwrap()
}

#[test]
fn strict_distinct_signature_domain_and_production_key_gate() {
    let bytes = sign(payload(1));
    assert!(signature::verify(&bytes, trust()).is_ok());
    assert!(signature::verify(&bytes, PRODUCTION_RELEASE_TRUST).is_err());
    let directory = tempfile::tempdir().unwrap();
    let store = store(&directory);
    let production = ReleaseUpdateService::new(&store, installation());
    assert!(production
        .readiness_reason()
        .unwrap()
        .contains("no provisioned"));
    assert!(production.accept_manifest(Uuid::new_v4(), &bytes).is_err());
    let mut document: SignedReleaseManifest = serde_json::from_slice(&bytes).unwrap();
    let mut foreign = b"CodeSwitchOS\0publisher-runtime-policy\0v1\0".to_vec();
    foreign.extend(serde_json::to_vec(&document.payload).unwrap());
    document.signature_hex = SigningKey::from_bytes(&SEED)
        .sign(&foreign)
        .to_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert!(signature::verify(&serde_json::to_vec(&document).unwrap(), trust()).is_err());
    document.signature_hex = "00".repeat(64);
    assert!(signature::verify(&serde_json::to_vec(&document).unwrap(), trust()).is_err());
}

#[test]
fn malformed_unknown_duplicate_weak_and_oversized_documents_are_rejected() {
    let document = String::from_utf8(sign(payload(1))).unwrap();
    assert!(signature::verify(
        document.replacen('{', "{\"extra\":true,", 1).as_bytes(),
        trust()
    )
    .is_err());
    assert!(signature::verify(
        document
            .replacen("\"schema\":1", "\"schema\":1,\"schema\":1", 1)
            .as_bytes(),
        trust()
    )
    .is_err());
    assert!(signature::verify(&vec![b' '; 32769], trust()).is_err());
    static WEAK: &[NativeReleaseKey] = &[NativeReleaseKey {
        id: "synthetic-release-only",
        ed25519: [0; 32],
    }];
    assert!(signature::verify(document.as_bytes(), NativeReleaseTrust::pinned(WEAK)).is_err());
    for mutation in 0..5 {
        let mut invalid = payload(1);
        match mutation {
            0 => invalid.artifact.size_bytes = 0,
            1 => invalid.artifact.sha256 = "AA".repeat(32),
            2 => invalid.rollout_basis_points = 10_001,
            3 => invalid.artifact.data_schema.reads_min = u64::MAX,
            _ => invalid.expires_at_ms = invalid.issued_at_ms + 32 * 24 * 60 * 60 * 1000,
        }
        assert!(signature::signing_bytes(&invalid).is_err());
    }
}

#[test]
fn lost_reply_original_receipt_survives_restart_newer_manifest_and_expiry() {
    let directory = tempfile::tempdir().unwrap();
    let store = store(&directory);
    let service = ReleaseUpdateService::with_native_trust(&store, installation(), trust());
    let id = Uuid::new_v4();
    let document = sign(payload(1));
    let original = storage::accept_at(&service, id, &document, NOW).unwrap();
    accept(&service, payload(2));
    assert!(storage::accept_at(&service, id, &sign(payload(3)), NOW).is_err());
    drop(store);
    let reopened = self::store(&directory);
    let service = ReleaseUpdateService::with_native_trust(&reopened, installation(), trust());
    assert_eq!(
        storage::accept_at(&service, id, &document, NOW + 5000).unwrap(),
        original
    );
    assert_eq!(service.inspect_original(id).unwrap(), Some(original));
    assert!(storage::plan_at(&service, NOW + 5000).is_err());
    assert!(storage::accept_at(&service, Uuid::new_v4(), &sign(payload(3)), NOW + 5000).is_err());
    let production = ReleaseUpdateService::new(&reopened, installation());
    assert!(production.inspect_original(id).is_err());
}

#[test]
fn signed_generation_must_advance_without_replacing_or_downgrading_a_build() {
    let directory = tempfile::tempdir().unwrap();
    let store = store(&directory);
    let service = ReleaseUpdateService::with_native_trust(&store, installation(), trust());
    accept(&service, payload(10));
    for mutation in 0..5 {
        let mut changed = payload(11);
        match mutation {
            0 => changed.generation = 9,
            1 => changed.generation = 10,
            2 => changed.artifact.sha256 = "d4".repeat(32),
            3 => {
                changed.release_sequence = 1;
                changed.version = version(1);
            }
            _ => changed.version = version(1),
        }
        assert!(storage::accept_at(&service, Uuid::new_v4(), &sign(changed), NOW).is_err());
    }
    let mut rollout = payload(11);
    rollout.rollout_basis_points = 0;
    accept(&service, rollout);
    assert_eq!(
        storage::plan_at(&service, NOW).unwrap().eligibility,
        Eligibility::OutsideRollout
    );
}

#[test]
fn platform_channel_os_schema_and_installed_downgrade_checks_precede_persistence() {
    for mutation in 0..7 {
        let directory = tempfile::tempdir().unwrap();
        let store = store(&directory);
        let service = ReleaseUpdateService::with_native_trust(&store, installation(), trust());
        let mut changed = payload(1);
        let schema = codeswitch_storage::supported_schema_version() as u64;
        match mutation {
            0 => changed.channel = ReleaseChannel::Stable,
            1 => changed.artifact.platform = ReleasePlatform::MacosX86_64,
            2 => changed.artifact.minimum_macos = version(15),
            3 => {
                changed.artifact.data_schema = SchemaCompatibility {
                    reads_min: schema + 1,
                    reads_max: schema + 1,
                    writes: schema + 1,
                }
            }
            4 => {
                changed.artifact.data_schema = SchemaCompatibility {
                    reads_min: 1,
                    reads_max: schema,
                    writes: schema - 1,
                }
            }
            5 => changed.version = version(0),
            _ => changed.issued_at_ms = NOW + 1,
        }
        assert!(storage::accept_at(&service, Uuid::new_v4(), &sign(changed), NOW).is_err());
        assert!(store
            .authenticated_latest_projection("application.release-manifest.v1")
            .unwrap()
            .is_none());
    }
}

#[test]
fn rollout_is_deterministic_boundary_exact_and_never_an_install_permit() {
    let directory = tempfile::tempdir().unwrap();
    let store = store(&directory);
    let service = ReleaseUpdateService::with_native_trust(&store, installation(), trust());
    accept(&service, payload(1));
    let plan = storage::plan_at(&service, NOW).unwrap();
    assert_eq!(plan, storage::plan_at(&service, NOW).unwrap());
    assert_eq!(plan.eligibility, Eligibility::MetadataEligible);
    assert!(!plan.execution_available);
    assert!(plan.authenticated_pre_upgrade_backup_required && plan.artifact_verification_required);
    assert_eq!(
        plan.rollback_requirement,
        RollbackRequirement::AuthenticatedPreUpgradeBackupRestore
    );
    let mut boundary = payload(2);
    boundary.rollout_basis_points = plan.rollout_bucket;
    accept(&service, boundary);
    assert_eq!(
        storage::plan_at(&service, NOW).unwrap().eligibility,
        Eligibility::OutsideRollout
    );
    let mut included = payload(3);
    included.rollout_basis_points = plan.rollout_bucket + 1;
    accept(&service, included);
    assert_eq!(
        storage::plan_at(&service, NOW).unwrap().eligibility,
        Eligibility::MetadataEligible
    );
}

#[test]
fn same_schema_still_requires_record_compatibility_and_verified_backup() {
    let directory = tempfile::tempdir().unwrap();
    let store = store(&directory);
    let service = ReleaseUpdateService::with_native_trust(&store, installation(), trust());
    let mut same = payload(1);
    same.artifact.data_schema.writes = codeswitch_storage::supported_schema_version() as u64;
    accept(&service, same);
    let plan = storage::plan_at(&service, NOW).unwrap();
    assert_eq!(
        plan.rollback_requirement,
        RollbackRequirement::RetainedBinaryAndRecordCompatibility
    );
    assert!(plan.authenticated_pre_upgrade_backup_required);
    assert!(!plan.execution_available);
}

#[test]
fn guarded_inert_plan_keeps_exact_store_and_signed_time_checks_without_nested_dispatch() {
    let directory = tempfile::tempdir().unwrap();
    let other_directory = tempfile::tempdir().unwrap();
    let store = store(&directory);
    let other = self::store(&other_directory);
    let service = ReleaseUpdateService::with_native_trust(&store, installation(), trust());
    let receipt = accept(&service, payload(1));
    let expected = storage::plan_at(&service, NOW).unwrap();
    let held = store.dispatch_guard().unwrap();
    let foreign = other.dispatch_guard().unwrap();
    assert!(service.plan_with_dispatch(&foreign, None, || NOW).is_err());
    assert_eq!(
        service.plan_with_dispatch(&held, None, || NOW).unwrap(),
        expected
    );
    assert!(service
        .plan_with_dispatch(&held, None, || NOW + 5000)
        .is_err());
    let original = store
        .authenticated_command_projection(
            "application.release-manifest.v1",
            &format!("release-manifest:{}", receipt.request_id),
        )
        .unwrap()
        .unwrap();
    assert_eq!(original.result.revision, receipt.revision);
    assert!(!expected.execution_available);
    store.validate_dispatch_guard(&held).unwrap();
}

#[test]
fn compatible_authenticated_backup_is_not_an_original_upgrade_binding_or_restore_permit() {
    let directory = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let app = directory.path().join("application");
    std::fs::create_dir(&app).unwrap();
    std::fs::set_permissions(&app, std::fs::Permissions::from_mode(0o700)).unwrap();
    drop(Store::open(app.join("projects.db"), &STORE_KEY).unwrap());
    drop(BlobStore::open(app.join("blobs"), &STORE_KEY).unwrap());
    let package = directory.path().join("backup");
    let mut source = OfflineBackupSource::open_existing(
        &app,
        &STORE_KEY,
        codeswitch_storage::BackupOptions::default(),
    )
    .unwrap();
    source.write_package(Uuid::new_v4(), &package).unwrap();
    drop(source);
    assert!(inspect_rollback_backup(
        &package,
        &[3; 32],
        codeswitch_storage::BackupOptions::default()
    )
    .is_err());
    let observation = inspect_rollback_backup(
        &package,
        &STORE_KEY,
        codeswitch_storage::BackupOptions::default(),
    )
    .unwrap();
    let store = store(&directory);
    let service = ReleaseUpdateService::with_native_trust(&store, installation(), trust());
    let receipt = accept(&service, payload(1));
    let plan = planning::plan(&payload(1), receipt, &installation(), Some(&observation)).unwrap();
    let backup = plan.backup_observation.unwrap();
    assert!(backup.matches_pre_upgrade_schema);
    assert!(backup.requires_original_upgrade_binding && backup.requires_reauthentication);
    assert!(!plan.execution_available);
}

#[test]
fn damaged_current_heads_never_look_like_unused_metadata() {
    for corruption in ["missing", "rollback", "both-absent", "foreign-owner"] {
        let directory = tempfile::tempdir().unwrap();
        let store = store(&directory);
        let service = ReleaseUpdateService::with_native_trust(&store, installation(), trust());
        let first = accept(&service, payload(1));
        let old = store
            .load_projection("application.release-manifest.v1")
            .unwrap()
            .unwrap();
        accept(&service, payload(2));
        let sql = rusqlite::Connection::open(directory.path().join("release.db")).unwrap();
        sql.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
            .unwrap();
        // Deliberately damage this fixture's rows without changing production
        // connection constraints.
        sql.pragma_update(None, "foreign_keys", "OFF").unwrap();
        match corruption {
            "missing" => {
                sql.execute(
                    "DELETE FROM projections WHERE projection_key=?1",
                    ["application.release-manifest.v1"],
                )
                .unwrap();
            }
            "rollback" => {
                sql.execute(
                    "UPDATE projections SET revision=?1,value_json=?2 WHERE projection_key=?3",
                    rusqlite::params![
                        old.revision,
                        serde_json::to_string(&old.value).unwrap(),
                        "application.release-manifest.v1"
                    ],
                )
                .unwrap();
            }
            "both-absent" => {
                sql.execute(
                    "DELETE FROM projections WHERE projection_key=?1",
                    ["application.release-manifest.v1"],
                )
                .unwrap();
                sql.execute(
                    "DELETE FROM commands WHERE projection_key=?1",
                    ["application.release-manifest.v1"],
                )
                .unwrap();
            }
            _ => {
                sql.execute("UPDATE data_inventory_records SET ownership_json=?1 WHERE record_kind='projection' AND record_id=?2", rusqlite::params!["{\"application\":false,\"projects\":[]}", "application.release-manifest.v1"]).unwrap();
            }
        }
        assert!(storage::plan_at(&service, NOW).is_err(), "{corruption}");
        assert!(
            storage::accept_at(&service, Uuid::new_v4(), &sign(payload(3)), NOW).is_err(),
            "{corruption}"
        );
        if corruption == "missing" || corruption == "rollback" {
            assert_eq!(
                service.inspect_original(first.request_id).unwrap(),
                Some(first)
            );
        }
    }
}
