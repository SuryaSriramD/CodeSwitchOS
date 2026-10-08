//! Real disposable Store/inventory fixtures; receipt metadata is synthetic.
//! No bundle, backup, package, journal file or live install lease is created.
use super::*;
use crate::release_update::{
    bundle::{preservation, PreparationIntent},
    bundle_journal as preparation, staging_journal as stage, tests as release_fixture,
    ArtifactStageStatus, BundlePublisherObservation, StagedFileObservation,
};
use codeswitch_providers::connection::inspection::MeasuredExecutable;
use std::{os::unix::fs::PermissionsExt, path::PathBuf};

const KEY: &str = "application.release-install-exclusion.v1";
const COMMAND: &str = "release-install-exclusion-original.v1";
const STORE_KEY: [u8; 32] = [71; 32];
struct Fixture {
    directory: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
    record: Record,
}
fn measured(path: &str) -> MeasuredExecutable {
    MeasuredExecutable {
        path: path.into(),
        sha256: "a".repeat(64),
        size_bytes: 4,
        device: "1".into(),
        inode: "2".into(),
        file_mode: 0o100755,
        modified_at_ns: "1".into(),
        changed_at_ns: "1".into(),
    }
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let store = Store::open(directory.path().join("exclusion.db"), &STORE_KEY).unwrap();
        let session = ExecutionAuthority::new(&store)
            .begin_core("exclusion-store-fixture", 0)
            .unwrap()
            .session;
        let record = fixture_records(&store, &session);
        Self {
            directory,
            service: CoordinatorService::new(store),
            session,
            record,
        }
    }
    fn db_path(&self) -> PathBuf {
        self.directory.path().join("exclusion.db")
    }
    fn db(&self) -> rusqlite::Connection {
        let db = rusqlite::Connection::open(self.db_path()).unwrap();
        db.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
            .unwrap();
        db
    }
    fn commit(&self) {
        let guard = self.service.store.dispatch_guard().unwrap();
        journal::commit(&self.service.store, &guard, &self.record).unwrap();
        assert_eq!(
            journal::latest(&self.service.store, release_fixture::trust())
                .unwrap()
                .unwrap()
                .receipt(),
            self.record.receipt()
        );
    }
    fn counts(&self) -> (i64, i64, i64, i64) {
        self.db()
            .query_row(
                "SELECT (SELECT count(*) FROM commands), (SELECT count(*) FROM events), (SELECT count(*) FROM data_inventory_commits), (SELECT count(*) FROM projections)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap()
    }
    fn corrupt(&self, sql: &str) {
        let db = self.db();
        // Corruption simulation only. Production foreign-key constraints stay on.
        db.pragma_update(None, "foreign_keys", "OFF").unwrap();
        db.execute_batch(sql).unwrap();
    }
}
/// Persist authentic inventory envelopes around fixture-only observations.
/// The synthetic signature authorizes only the test manifest; these serialized
/// records never construct physical owners, measured files or execution leases.
fn fixture_records(store: &Store, session: &CoreSession) -> Record {
    let now = crate::release_update::now();
    let mut payload = release_fixture::payload(1);
    payload.issued_at_ms = now - 1000;
    payload.expires_at_ms = now + 3_600_000;
    let release = ReleaseUpdateService::with_native_trust(
        store,
        release_fixture::installation(),
        release_fixture::trust(),
    );
    let manifest = release
        .accept_manifest(Uuid::new_v4(), &release_fixture::sign(payload.clone()))
        .unwrap();
    let input = super::super::tests::input();
    let id = input.owner.request_id;
    let directory = StagingDirectoryObservation {
        path: "/fixture/candidate".into(),
        device: 1,
        inode: 2,
    };
    let guard = store.dispatch_guard().unwrap();
    let intent = stage::Intent {
        request_id: id,
        owner_nonce: Uuid::new_v4(),
        manifest: manifest.clone(),
        artifact: payload.artifact.clone(),
        directory: directory.clone(),
        rollback: Default::default(),
        claimed_at_ms: now,
        download: None,
    };
    let digest = stage::digest(&intent).unwrap();
    let mut staged = stage::Record {
        intent,
        receipt: stage::ArtifactStageReceipt {
            request_id: id,
            revision: 1,
            intent_digest: digest.clone(),
            status: ArtifactStageStatus::Claimed,
            expected_artifact_sha256: payload.artifact.sha256.clone(),
            expected_artifact_bytes: payload.artifact.size_bytes,
            bytes_acknowledged: 0,
            observed_sha256: None,
            file: None,
            observed_at_ms: now,
            execution_available: false,
        },
        retained: vec![stage::Seen {
            request_id: id,
            intent_digest: digest,
            intent_revision: 1,
            terminal_revision: None,
        }],
    };
    stage::commit(store, &guard, &staged).unwrap();
    staged.receipt.revision = 2;
    staged.receipt.status = ArtifactStageStatus::Verified;
    staged.receipt.bytes_acknowledged = payload.artifact.size_bytes;
    staged.receipt.observed_sha256 = Some(payload.artifact.sha256.clone());
    staged.receipt.file = Some(StagedFileObservation {
        device: 1,
        inode: 3,
        bytes: payload.artifact.size_bytes,
    });
    staged.retained[0].terminal_revision = Some(2);
    stage::commit(store, &guard, &staged).unwrap();
    let prep_intent = PreparationIntent {
        request_id: id,
        owner_nonce: input.owner.preparation_nonce,
        core_instance: session.instance(),
        core_generation: session.generation(),
        stage: staged.receipt,
        manifest: manifest.clone(),
        version: payload.version,
        directory,
        helper: measured("/fixture/runner"),
        tools: vec![measured("/usr/bin/codesign"), measured("/usr/bin/plutil")],
        publisher: BundlePublisherObservation {
            team: "TEST000001".into(),
            helper_identifier: "fixture-helper".into(),
        },
        claimed_at_ms: now,
    };
    let digest = preparation::digest(&prep_intent).unwrap();
    let mut prepared = preparation::Record {
        intent: prep_intent,
        receipt: BundlePreparationReceipt {
            request_id: id,
            revision: 1,
            intent_digest: digest.clone(),
            status: BundlePreparationStatus::Claimed,
            tree: None,
            completed_checks: 0,
            failure: None,
            observed_at_ms: now,
            execution_available: false,
        },
        retained: vec![preparation::Seen {
            request_id: id,
            intent_digest: digest,
            intent_revision: 1,
            terminal_revision: None,
        }],
    };
    preparation::commit(store, &guard, &prepared).unwrap();
    prepared.receipt.revision = 2;
    prepared.receipt.status = BundlePreparationStatus::Verified;
    prepared.receipt.tree = input.inputs.preparation.tree;
    prepared.receipt.completed_checks = 6;
    prepared.retained[0].terminal_revision = Some(2);
    preparation::commit(store, &guard, &prepared).unwrap();
    let previous_intent = preservation::Intent {
        request_id: id,
        owner_nonce: input.owner.preservation_nonce,
        core_instance: session.instance(),
        core_generation: session.generation(),
        preparation: prepared.receipt.clone(),
        manifest: manifest.clone(),
        release_sequence: 1,
        version: release_fixture::installation().version,
        running_schema: codeswitch_storage::supported_schema_version() as u64,
        source: input.inputs.preservation.source.clone(),
        destination: StagingDirectoryObservation {
            path: "/fixture/retained".into(),
            device: 1,
            inode: 4,
        },
        helper: prepared.intent.helper.clone(),
        tools: prepared.intent.tools.clone(),
        publisher: prepared.intent.publisher.clone(),
        claimed_at_ms: now,
    };
    let digest = preservation::log::digest(&previous_intent).unwrap();
    let mut preserved = preservation::log::Record {
        intent: previous_intent,
        receipt: PreviousBundleReceipt {
            request_id: id,
            revision: 1,
            intent_digest: digest.clone(),
            status: PreviousBundleStatus::Claimed,
            source: input.inputs.preservation.source,
            tree: None,
            completed_checks: 0,
            failure: None,
            observed_at_ms: now,
            record_compatibility_proven: false,
            execution_available: false,
        },
        retained: vec![preservation::log::Seen {
            request_id: id,
            intent_digest: digest,
            intent_revision: 1,
            terminal_revision: None,
        }],
    };
    preservation::log::commit(store, &guard, &preserved).unwrap();
    preserved.receipt.revision = 2;
    preserved.receipt.status = PreviousBundleStatus::Preserved;
    preserved.receipt.tree = input.inputs.preservation.tree;
    preserved.receipt.completed_checks = 12;
    preserved.retained[0].terminal_revision = Some(2);
    preservation::log::commit(store, &guard, &preserved).unwrap();
    let mut record = Record {
        format: 1,
        owner: OwnerBinding {
            request_id: id,
            core_instance: session.instance(),
            core_generation: session.generation(),
            preparation_nonce: prepared.intent.owner_nonce,
            preservation_nonce: preserved.intent.owner_nonce,
            artifact_sha256: payload.artifact.sha256,
        },
        operation: Uuid::new_v4(),
        preparation: prepared.receipt,
        preservation: preserved.receipt,
        manifest,
        directory: input.journal.directory,
        intent_digest: String::new(),
    };
    record.intent_digest = journal::digest(&record).unwrap();
    record
}

#[test]
fn inventory_only_and_commit_only_originals_block_foreign_uuid_after_head_loss() {
    for commit_only in [false, true] {
        let f = Fixture::new();
        f.commit();
        f.corrupt(&format!(
            "DELETE FROM commands WHERE command_id='{COMMAND}';
             DELETE FROM projections WHERE projection_key='{KEY}';
             DELETE FROM data_inventory_records WHERE origin_command_id='{COMMAND}' AND record_kind!='command';
             DELETE FROM events WHERE kind='releaseInstallExclusionClaimed';"
        ));
        if commit_only {
            f.corrupt(&format!(
                "DELETE FROM data_inventory_records WHERE origin_command_id='{COMMAND}'"
            ));
        } else {
            f.corrupt(&format!(
                "DELETE FROM data_inventory_commits WHERE command_id='{COMMAND}'"
            ));
        }
        let before = f.counts();
        let guard = f.service.store.dispatch_guard().unwrap();
        let mut foreign = f.record.clone();
        foreign.owner.request_id = Uuid::new_v4();
        foreign.operation = Uuid::new_v4();
        foreign.intent_digest = journal::digest(&foreign).unwrap();
        let mut attempted = false;
        assert!(persist_original(
            &f.service.store,
            &guard,
            release_fixture::trust(),
            &foreign,
            &mut attempted
        )
        .is_err());
        assert!(
            !attempted,
            "retained evidence refuses before a fresh commit attempt"
        );
        assert!(journal::inspect(&f.service.store).is_err());
        assert_eq!(before, f.counts());
        let view = f
            .service
            .inspect_install_exclusion(&f.session, &guard, foreign.owner.request_id)
            .unwrap();
        assert_eq!(view.state, InstallExclusionState::EvidenceUnavailable);
        assert!(view.recovery_required && !view.lease_available && !view.replacement_available);
        drop(guard);
        let Fixture {
            directory,
            service,
            session,
            record: _,
        } = f;
        drop(service);
        let reopened = CoordinatorService::new(
            Store::open(directory.path().join("exclusion.db"), &STORE_KEY).unwrap(),
        );
        assert!(reopened.install_exclusion.original().unwrap().is_none());
        let guard = reopened.store.dispatch_guard().unwrap();
        let mut attempted = false;
        assert!(persist_original(
            &reopened.store,
            &guard,
            release_fixture::trust(),
            &foreign,
            &mut attempted
        )
        .is_err());
        assert!(!attempted);
        let observed = reopened
            .inspect_install_exclusion(&session, &guard, foreign.owner.request_id)
            .unwrap();
        assert_eq!(observed.state, InstallExclusionState::EvidenceUnavailable);
        assert!(observed.recovery_required && !observed.lease_available);
    }
}

#[test]
fn missing_or_changed_heads_and_lost_fixed_original_never_become_fresh() {
    for sql in [
        format!("DELETE FROM projections WHERE projection_key='{KEY}'"),
        format!("UPDATE projections SET value_json='{{}}' WHERE projection_key='{KEY}'"),
        format!("DELETE FROM commands WHERE command_id='{COMMAND}'"),
        format!("DELETE FROM data_inventory_records WHERE record_kind='command' AND record_id='{COMMAND}'"),
    ] {
        let f = Fixture::new();
        f.commit();
        f.corrupt(&sql);
        let guard = f.service.store.dispatch_guard().unwrap();
        let before = f.counts();
        assert!(journal::latest(&f.service.store, release_fixture::trust()).is_err());
        assert!(journal::original(&f.service.store, release_fixture::trust(), Uuid::new_v4()).is_err());
        assert!(f.service.inspect_install_exclusion(&f.session, &guard, f.record.owner.request_id).unwrap().recovery_required);
        assert_eq!(f.counts(), before);
    }
}

#[test]
fn lost_commit_ack_recovery_reads_exact_original_without_another_commit() {
    let f = Fixture::new();
    let guard = f.service.store.dispatch_guard().unwrap();
    let mut attempted = false;
    journal::FAULT.set(2);
    assert!(persist_original(
        &f.service.store,
        &guard,
        release_fixture::trust(),
        &f.record,
        &mut attempted
    )
    .is_err());
    assert!(attempted);
    let before = f.counts();
    journal::FAULT.set(1);
    persist_original(
        &f.service.store,
        &guard,
        release_fixture::trust(),
        &f.record,
        &mut attempted,
    )
    .unwrap();
    assert_eq!(
        journal::FAULT.replace(0),
        1,
        "readback never entered commit"
    );
    assert_eq!(f.counts(), before);
    let view = f
        .service
        .inspect_install_exclusion(&f.session, &guard, f.record.owner.request_id)
        .unwrap();
    assert_eq!(view.durable, Some(f.record.receipt()));
    assert!(!view.lease_available && !view.replacement_available);
    let mut changed = f.record.clone();
    changed.operation = Uuid::new_v4();
    changed.intent_digest = journal::digest(&changed).unwrap();
    assert!(persist_original(
        &f.service.store,
        &guard,
        release_fixture::trust(),
        &changed,
        &mut attempted
    )
    .is_err());
    assert_eq!(f.counts(), before);
}

#[test]
fn failed_first_submission_without_rows_remains_spent_in_original_service() {
    let f = Fixture::new();
    let guard = f.service.store.dispatch_guard().unwrap();
    f.service
        .install_exclusion
        .reserve(&f.record.attempt())
        .unwrap();
    let before = f.counts();
    let mut attempted = false;
    journal::FAULT.set(1);
    assert!(persist_original(
        &f.service.store,
        &guard,
        release_fixture::trust(),
        &f.record,
        &mut attempted
    )
    .is_err());
    assert!(attempted);
    assert!(journal::inspect(&f.service.store).unwrap().is_none());
    journal::FAULT.set(2);
    assert!(persist_original(
        &f.service.store,
        &guard,
        release_fixture::trust(),
        &f.record,
        &mut attempted
    )
    .is_err());
    assert_eq!(journal::FAULT.replace(0), 2);
    assert_eq!(f.counts(), before);
    let mut different = f.record.attempt();
    different.request = Uuid::new_v4();
    assert!(f.service.install_exclusion.reserve(&different).is_err());
    let status = f
        .service
        .inspect_install_exclusion(&f.session, &guard, different.request)
        .unwrap();
    assert_eq!(status.state, InstallExclusionState::NativeAttemptUnresolved);
    assert!(!status.lease_available);
}

#[test]
fn restart_retains_original_history_and_new_uuid_cannot_adopt_it() {
    let f = Fixture::new();
    f.commit();
    let Fixture {
        directory,
        service,
        record,
        ..
    } = f;
    drop(service);
    let reopened = CoordinatorService::new(
        Store::open(directory.path().join("exclusion.db"), &STORE_KEY).unwrap(),
    );
    let authority = ExecutionAuthority::new(&reopened.store);
    let session = authority
        .begin_core("exclusion-restart", authority.snapshot().unwrap().revision)
        .unwrap()
        .session;
    let guard = reopened.store.dispatch_guard().unwrap();
    let exact = reopened
        .inspect_install_exclusion(&session, &guard, record.owner.request_id)
        .unwrap();
    assert_eq!(exact.state, InstallExclusionState::OriginalRecorded);
    assert_eq!(exact.durable, Some(record.receipt()));
    let foreign = reopened
        .inspect_install_exclusion(&session, &guard, Uuid::new_v4())
        .unwrap();
    assert_eq!(
        foreign.state,
        InstallExclusionState::AnotherOriginalRecorded
    );
    assert!(exact.recovery_required && !exact.lease_available && !foreign.lease_available);
    assert!(reopened.install_exclusion.original().unwrap().is_none());
    assert!(current_core(&reopened.store, &record).is_err());
    let mut attempted = true;
    assert!(persist_original(
        &reopened.store,
        &guard,
        release_fixture::trust(),
        &record,
        &mut attempted
    )
    .is_err());
}

#[test]
fn wrong_core_foreign_guard_and_untrusted_manifest_cannot_validate_original() {
    let f = Fixture::new();
    f.commit();
    let other = Fixture::new();
    let foreign_guard = other.service.store.dispatch_guard().unwrap();
    let mut attempted = true;
    assert!(persist_original(
        &f.service.store,
        &foreign_guard,
        release_fixture::trust(),
        &f.record,
        &mut attempted
    )
    .is_err());
    drop(foreign_guard);
    assert!(journal::latest(
        &f.service.store,
        crate::release_update::PRODUCTION_RELEASE_TRUST
    )
    .is_err());
    let authority = ExecutionAuthority::new(&f.service.store);
    let session = authority
        .begin_core("later-core", authority.snapshot().unwrap().revision)
        .unwrap()
        .session;
    let guard = f.service.store.dispatch_guard().unwrap();
    assert!(f
        .service
        .inspect_install_exclusion(&f.session, &guard, f.record.owner.request_id)
        .is_err());
    assert!(persist_original(
        &f.service.store,
        &guard,
        release_fixture::trust(),
        &f.record,
        &mut attempted
    )
    .is_err());
    let observed = f
        .service
        .inspect_install_exclusion(&session, &guard, f.record.owner.request_id)
        .unwrap();
    assert_eq!(observed.durable, Some(f.record.receipt()));
    assert!(!observed.lease_available);
}
