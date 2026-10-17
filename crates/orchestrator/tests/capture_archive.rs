//! Actual Git/SQLCipher/encrypted-blob fixtures. No Keychain, mounts, native agents or inference.
#[path = "support/project_selection.rs"]
mod project_selection_fixture;
use project_selection_fixture::ProjectSelectionFixture as _;
#[path = "support/simulation_command.rs"]
mod simulation_command;
use codeswitch_orchestrator::{
    capture_archive::*, execution::CoreSession, service::CoordinatorService, Actor, Command,
    Operation,
};
use codeswitch_storage::{BlobStore, Store};
use codeswitch_workspace::{capture, Snapshot, SnapshotLimits};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Barrier},
};
use uuid::Uuid;

const KEY: [u8; 32] = [73; 32];

struct Fixture {
    _directory: tempfile::TempDir,
    root: PathBuf,
    database: PathBuf,
    blob_root: PathBuf,
    blobs: BlobStore,
    service: CoordinatorService,
    session: CoreSession,
    project: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let base = directory.path().canonicalize().unwrap();
        let root = base.join("source");
        git2::Repository::init(&root).unwrap();
        fs::write(root.join("file.txt"), b"original baseline\n").unwrap();
        let database = base.join("archive.db");
        let service = CoordinatorService::new(Store::open(&database, &KEY).unwrap());
        let app = service
            .execute(Command {
                command_id: "project".into(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Archive fixture".into(),
                    root_path: root.to_str().unwrap().into(),
                },
            })
            .unwrap();
        let project = Uuid::parse_str(&app.project.unwrap().id).unwrap();
        let session = service.begin_execution_lifecycle().unwrap();
        let blob_root = base.join("blobs");
        let blobs = BlobStore::open(&blob_root, &KEY).unwrap();
        Self {
            _directory: directory,
            root,
            database,
            blob_root,
            blobs,
            service,
            session,
            project,
        }
    }
    fn request(&self, command: &str, revision: u64) -> CaptureRequest {
        CaptureRequest {
            command_id: command.into(),
            expected_project_id: self.project,
            expected_selection_revision: revision,
            selected_paths: vec!["file.txt".into()],
            limits: SnapshotLimits::default(),
        }
    }
    fn publish(&self, request: &CaptureRequest) -> PublishedCapture {
        self.service
            .capture_archives()
            .prepare(&self.session, request)
            .unwrap()
            .publish(&self.blobs)
            .unwrap()
    }
    fn commit(&self, request: &CaptureRequest) -> CaptureReceipt {
        self.service
            .capture_archives()
            .commit(&self.session, &self.publish(request))
            .unwrap()
    }
    fn blob_path(&self, record: &CaptureRecord, index: usize) -> PathBuf {
        self.blob_root
            .join(format!("{}.blob", record.chunks[index].hash))
    }
    fn event_count(&self) -> usize {
        Store::open(&self.database, &KEY)
            .unwrap()
            .replay(&self.project.to_string(), 0, 1000)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == "baselineCaptured")
            .count()
    }
    fn outbox_count(&self) -> usize {
        Store::open(&self.database, &KEY)
            .unwrap()
            .pending_outbox(1000)
            .unwrap()
            .len()
    }
}

fn bytes(snapshot: &Snapshot, path: &str) -> Vec<u8> {
    snapshot
        .file_contents()
        .find(|(name, _)| *name == path)
        .unwrap()
        .1
        .to_vec()
}

// The child exits without unwinding after real SQLCipher and BlobStore fsync boundaries.
// Its only input is a synthetic test directory; no provider, Keychain or user repository is used.
#[test]
#[cfg(feature = "fixture-dispatch")]
fn capture_process_crash_child() {
    let Ok(directory) = std::env::var("CODESWITCH_CAPTURE_CRASH_DIRECTORY") else {
        return;
    };
    let boundary = std::env::var("CODESWITCH_CAPTURE_CRASH_BOUNDARY").unwrap();
    let service = CoordinatorService::new(
        Store::open(Path::new(&directory).join("archive.db"), &KEY).unwrap(),
    );
    let session = service.begin_execution_lifecycle().unwrap();
    let project = service
        .snapshot()
        .unwrap()
        .project
        .unwrap()
        .id
        .parse()
        .unwrap();
    let request = CaptureRequest {
        command_id: "process-crash".into(),
        expected_project_id: project,
        expected_selection_revision: 0,
        selected_paths: vec!["file.txt".into()],
        limits: SnapshotLimits::default(),
    };
    let preparation = service
        .capture_archives()
        .prepare(&session, &request)
        .unwrap();
    if boundary == "intent" {
        std::process::exit(86);
    }
    let blobs = BlobStore::open(Path::new(&directory).join("blobs"), &KEY).unwrap();
    let publication = preparation
        .publish_observed(&blobs, |observed| {
            let crash = matches!(
                (boundary.as_str(), observed),
                ("manifest", CapturePublicationBoundary::ManifestStaged)
                    | ("partial", CapturePublicationBoundary::ChunkPublished(1))
                    | ("last-chunk", CapturePublicationBoundary::ChunkPublished(2))
                    | (
                        "authenticated",
                        CapturePublicationBoundary::ArchiveAuthenticated
                    )
            );
            if crash {
                std::process::exit(86);
            }
        })
        .unwrap();
    if boundary == "committed" {
        service
            .capture_archives()
            .commit(&session, &publication)
            .unwrap();
        std::process::exit(86);
    }
    panic!("requested crash boundary was not reached");
}

#[cfg(feature = "fixture-dispatch")]
fn crash_child(f: &Fixture, boundary: &str) {
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "capture_process_crash_child", "--nocapture"])
        .env(
            "CODESWITCH_CAPTURE_CRASH_DIRECTORY",
            f.database.parent().unwrap(),
        )
        .env("CODESWITCH_CAPTURE_CRASH_BOUNDARY", boundary)
        .output()
        .unwrap();
    assert_eq!(
        result.status.code(),
        Some(86),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
#[cfg(feature = "fixture-dispatch")]
fn process_restart_recovers_last_durable_chunk_without_source_or_new_selection() {
    for boundary in ["last-chunk", "authenticated", "committed"] {
        let f = Fixture::new();
        let original = vec![
            0xa7;
            if boundary == "last-chunk" {
                CAPTURE_CHUNK_BYTES + 73
            } else {
                73
            }
        ];
        fs::write(f.root.join("file.txt"), &original).unwrap();
        crash_child(&f, boundary);
        fs::remove_dir_all(&f.root).unwrap();
        let service = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let request = f.request("process-crash", 0);
        let pending = service
            .capture_archives()
            .pending_requests(&session)
            .unwrap();
        assert_eq!(pending.len(), usize::from(boundary != "committed"));
        let recovered = service
            .capture_archives()
            .prepare(&session, &request)
            .unwrap()
            .publish(&f.blobs)
            .unwrap();
        assert_eq!(bytes(recovered.snapshot(), "file.txt"), original);
        let receipt = service
            .capture_archives()
            .commit(&session, &recovered)
            .unwrap();
        assert_eq!(receipt.duplicate, boundary == "committed");
        assert_eq!(receipt.selection.revision, 1);
        assert!(service
            .capture_archives()
            .pending_requests(&session)
            .unwrap()
            .is_empty());
        // A second restart reopens the same receipt and cannot add another selection/event.
        drop(recovered);
        drop(service);
        let again = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
        let session = again.begin_execution_lifecycle().unwrap();
        let publication = again
            .capture_archives()
            .prepare(&session, &request)
            .unwrap()
            .publish(&f.blobs)
            .unwrap();
        assert!(
            again
                .capture_archives()
                .commit(&session, &publication)
                .unwrap()
                .duplicate
        );
        assert_eq!(f.event_count(), 1);
    }
}

#[test]
#[cfg(feature = "fixture-dispatch")]
fn process_restart_settles_incomplete_capture_and_requires_new_user_command() {
    for boundary in ["intent", "manifest", "partial"] {
        let f = Fixture::new();
        fs::write(
            f.root.join("file.txt"),
            vec![
                0xa7;
                if boundary == "partial" {
                    CAPTURE_CHUNK_BYTES + 73
                } else {
                    73
                }
            ],
        )
        .unwrap();
        crash_child(&f, boundary);
        fs::remove_dir_all(&f.root).unwrap();
        let service = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let request = f.request("process-crash", 0);
        assert_eq!(
            service
                .capture_archives()
                .pending_requests(&session)
                .unwrap()
                .len(),
            1
        );
        let failed = service
            .capture_archives()
            .prepare(&session, &request)
            .and_then(|p| p.publish(&f.blobs));
        assert!(failed.is_err());
        assert!(service
            .capture_archives()
            .pending_requests(&session)
            .unwrap()
            .is_empty());
        assert!(service
            .capture_archives()
            .selection(f.project)
            .unwrap()
            .is_none());
        // Even when the original path returns, a replay never silently recaptures it.
        git2::Repository::init(&f.root).unwrap();
        fs::write(f.root.join("file.txt"), b"new explicit capture").unwrap();
        assert!(service
            .capture_archives()
            .prepare(&session, &request)
            .is_err());
        let fresh = service
            .capture_archives()
            .prepare(&session, &f.request("fresh-user-command", 0))
            .unwrap()
            .publish(&f.blobs)
            .unwrap();
        assert_eq!(bytes(fresh.snapshot(), "file.txt"), b"new explicit capture");
        service.capture_archives().commit(&session, &fresh).unwrap();
        assert_eq!(f.event_count(), 1);
    }
}

#[test]
fn a_second_prepare_cannot_recreate_an_unstaged_intent_or_publish_a_fenced_preparation() {
    let f = Fixture::new();
    let request = f.request("only-once", 0);
    let original = f
        .service
        .capture_archives()
        .prepare(&f.session, &request)
        .unwrap();
    assert!(f
        .service
        .capture_archives()
        .prepare(&f.session, &request)
        .is_err());
    assert!(original.publish(&f.blobs).is_err());
    assert!(f
        .service
        .capture_archives()
        .pending_requests(&f.session)
        .unwrap()
        .is_empty());
    assert_eq!(fs::read_dir(&f.blob_root).unwrap().count(), 0);
    assert_eq!(f.event_count(), 0);
}

#[test]
fn pending_metadata_is_bound_to_original_command_and_current_core() {
    let f = Fixture::new();
    let request = f.request("recover-identity", 0);
    let publication = f.publish(&request);
    let next = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .capture_archives()
        .pending_requests(&f.session)
        .is_err());
    let mut changed = request.clone();
    changed.selected_paths = vec!["other.bin".into()];
    assert!(f
        .service
        .capture_archives()
        .prepare(&next, &changed)
        .is_err());
    assert_eq!(
        f.service
            .capture_archives()
            .pending_requests(&next)
            .unwrap()
            .len(),
        1
    );
    fs::remove_dir_all(&f.root).unwrap();
    let recovered = f
        .service
        .capture_archives()
        .prepare(&next, &request)
        .unwrap()
        .publish(&f.blobs)
        .unwrap();
    assert_eq!(recovered.record(), publication.record());
    f.service
        .capture_archives()
        .commit(&next, &recovered)
        .unwrap();
}

#[test]
fn pending_discovery_is_bounded_and_interruption_releases_capacity_without_source_io() {
    let f = Fixture::new();
    let mut preparations = Vec::new();
    for ordinal in 0..16 {
        preparations.push(
            f.service
                .capture_archives()
                .prepare(&f.session, &f.request(&format!("bounded-{ordinal}"), 0))
                .unwrap(),
        );
    }
    fs::remove_dir_all(&f.root).unwrap();
    assert_eq!(
        f.service
            .capture_archives()
            .pending_requests(&f.session)
            .unwrap()
            .len(),
        16
    );
    assert!(f
        .service
        .capture_archives()
        .prepare(&f.session, &f.request("overflow", 0))
        .is_err());
    assert!(f
        .service
        .capture_archives()
        .prepare(&f.session, &f.request("bounded-0", 0))
        .is_err());
    let next = f
        .service
        .capture_archives()
        .prepare(&f.session, &f.request("after-interruption", 0))
        .unwrap();
    assert_eq!(
        f.service
            .capture_archives()
            .pending_requests(&f.session)
            .unwrap()
            .len(),
        16
    );
    drop(next);
    drop(preparations);
    assert_eq!(fs::read_dir(&f.blob_root).unwrap().count(), 0);
    assert_eq!(f.event_count(), 0);
}

#[test]
fn failed_project_projection_read_does_not_terminalize_a_published_intent() {
    let f = Fixture::new();
    let request = f.request("project-read-failure", 0);
    let publication = f.publish(&request);
    let store = Store::open(&f.database, &KEY).unwrap();
    let key = "desktop.active-project.v1";
    let project = store.load_projection(key).unwrap().unwrap();
    // A trusted corruption fixture makes project decoding fail while SQL remains available.
    // That error must not be mistaken for a known project-identity fence.
    store
        .commit(
            key,
            project.revision,
            "fixture-corrupt-project",
            &serde_json::json!({"snapshot":false}),
            &[],
        )
        .unwrap();
    assert!(matches!(
        f.service.capture_archives().prepare(&f.session, &request),
        Err(codeswitch_orchestrator::Error::Persistence(_))
    ));
    assert_eq!(
        f.service
            .capture_archives()
            .pending_requests(&f.session)
            .unwrap()
            .len(),
        1
    );
    let journal = store
        .load_projection(&format!(
            "workspace.capture-intent.v1.{}",
            publication.record().capture_id
        ))
        .unwrap()
        .unwrap();
    assert_eq!(journal.revision, 2);
    assert_eq!(journal.value["phase"]["state"], "publishing");
    assert_eq!(f.event_count(), 0);
}

#[test]
fn corrupt_pending_archive_is_never_selected_or_recaptured_and_manifest_remains_audit_evidence() {
    let f = Fixture::new();
    let request = f.request("corrupt-pending", 0);
    let publication = f.publish(&request);
    let path = f.blob_path(publication.record(), 0);
    let mut encrypted = fs::read(&path).unwrap();
    *encrypted.last_mut().unwrap() ^= 0x80;
    fs::write(&path, encrypted).unwrap();
    let next = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .capture_archives()
        .prepare(&next, &request)
        .unwrap()
        .publish(&f.blobs)
        .is_err());
    assert!(f
        .service
        .capture_archives()
        .pending_requests(&next)
        .unwrap()
        .is_empty());
    assert!(f
        .service
        .capture_archives()
        .selection(f.project)
        .unwrap()
        .is_none());
    let journal = Store::open(&f.database, &KEY)
        .unwrap()
        .load_projection(&format!(
            "workspace.capture-intent.v1.{}",
            publication.record().capture_id
        ))
        .unwrap()
        .unwrap();
    assert_eq!(journal.value["phase"]["state"], "interrupted");
    assert_eq!(
        journal.value["phase"]["publication"]["capture"]["archiveDigest"],
        publication.record().archive_digest
    );
}

#[test]
#[cfg(feature = "fixture-dispatch")]
fn failure_between_authenticated_precheck_and_decoder_preserves_original_publication() {
    let f = Fixture::new();
    let request = f.request("reopen-race", 0);
    let original = f.publish(&request);
    let path = f.blob_path(original.record(), 0);
    let retained = path.with_extension("retained");
    let next = f.service.begin_execution_lifecycle().unwrap();
    let failed = f
        .service
        .capture_archives()
        .prepare(&next, &request)
        .unwrap()
        .publish_observed(&f.blobs, |boundary| {
            if boundary == CapturePublicationBoundary::ResumePrecheckComplete {
                fs::rename(&path, &retained).unwrap();
            }
        });
    assert!(matches!(
        failed,
        Err(codeswitch_orchestrator::Error::Persistence(_))
    ));
    assert_eq!(
        f.service
            .capture_archives()
            .pending_requests(&next)
            .unwrap()
            .len(),
        1
    );
    fs::rename(retained, path).unwrap();
    fs::remove_dir_all(&f.root).unwrap();
    let recovered = f
        .service
        .capture_archives()
        .prepare(&next, &request)
        .unwrap()
        .publish(&f.blobs)
        .unwrap();
    assert_eq!(recovered.record(), original.record());
    f.service
        .capture_archives()
        .commit(&next, &recovered)
        .unwrap();
}

#[test]
fn binary_capture_streams_across_chunks_and_preserves_both_historical_digests() {
    let f = Fixture::new();
    let binary: Vec<u8> = (0..CAPTURE_CHUNK_BYTES + 123)
        .map(|i| [0, 0xff, 0x80, 0x23][i % 4])
        .collect();
    fs::write(f.root.join("asset.bin"), &binary).unwrap();
    let mut request = f.request("binary", 0);
    request.selected_paths.push("asset.bin".into());
    let original = capture(&f.root, &request.selected_paths, request.limits).unwrap();
    let historical_digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&original).unwrap())
    );
    let receipt = f.commit(&request);
    assert!(!receipt.duplicate);
    assert_eq!(receipt.capture.capture_digest, historical_digest);
    assert_eq!(receipt.capture.snapshot_id, original.id());
    assert_eq!(receipt.capture.chunks.len(), 2);
    assert_eq!(receipt.capture.chunks[0].size, CAPTURE_CHUNK_BYTES as u64);
    assert!(receipt.capture.encoded_bytes < receipt.capture.raw_bytes + 16 * 1024);
    assert_eq!(
        bytes(&receipt.capture.open(&f.blobs).unwrap(), "asset.bin"),
        binary
    );
    assert_eq!(
        f.service
            .capture_archives()
            .selection(f.project)
            .unwrap()
            .unwrap(),
        receipt.selection
    );
    assert_eq!(
        f.service
            .capture_archives()
            .record(receipt.capture.capture_id)
            .unwrap()
            .unwrap(),
        receipt.capture
    );
    let mut reordered = receipt.capture.clone();
    reordered.chunks.swap(0, 1);
    assert!(reordered.open(&f.blobs).is_err());
    assert_eq!(f.event_count(), 1);
}

#[test]
fn whole_binary_entries_are_screened_before_any_chunk_is_published_without_rewriting() {
    let f = Fixture::new();
    fs::write(
        f.root.join("a-safe.bin"),
        vec![0xff; CAPTURE_CHUNK_BYTES + 20],
    )
    .unwrap();
    let secret = b"\xff\0sk-proj-1234567890abcdefghijklmnopqrstuv\xfe";
    fs::write(f.root.join("z-credential.bin"), secret).unwrap();
    let mut request = f.request("screen", 0);
    request
        .selected_paths
        .extend(["a-safe.bin".into(), "z-credential.bin".into()]);
    let preparation = f
        .service
        .capture_archives()
        .prepare(&f.session, &request)
        .unwrap();
    assert!(preparation.publish(&f.blobs).is_err());
    assert!(fs::read_dir(&f.blob_root).unwrap().next().is_none());
    assert_eq!(fs::read(f.root.join("z-credential.bin")).unwrap(), secret);
    assert!(f
        .service
        .capture_archives()
        .selection(f.project)
        .unwrap()
        .is_none());
    assert_eq!(f.event_count(), 0);
    assert!(f.blobs.put(secret).is_err());
}

#[test]
fn duplicate_reopens_exact_history_without_source_access_or_reselecting() {
    let f = Fixture::new();
    let first_request = f.request("first", 0);
    let first = f.commit(&first_request);
    fs::write(f.root.join("file.txt"), b"edited second baseline\n").unwrap();
    let second = f.commit(&f.request("second", 1));
    assert_ne!(first.capture.snapshot_id, second.capture.snapshot_id);
    fs::remove_dir_all(&f.root).unwrap();
    let retry = f
        .service
        .capture_archives()
        .prepare(&f.session, &first_request)
        .unwrap()
        .publish(&f.blobs)
        .unwrap();
    assert_eq!(bytes(retry.snapshot(), "file.txt"), b"original baseline\n");
    let receipt = f
        .service
        .capture_archives()
        .commit(&f.session, &retry)
        .unwrap();
    assert!(receipt.duplicate);
    assert_eq!(receipt.capture, first.capture);
    assert_eq!(
        f.service
            .capture_archives()
            .selection(f.project)
            .unwrap()
            .unwrap(),
        second.selection
    );
    let mut changed = first_request.clone();
    changed.selected_paths.push("extra".into());
    assert!(f
        .service
        .capture_archives()
        .prepare(&f.session, &changed)
        .is_err());
    let mut changed = first_request;
    changed.limits.max_files -= 1;
    assert!(f
        .service
        .capture_archives()
        .prepare(&f.session, &changed)
        .is_err());
    assert_eq!(f.event_count(), 2);
}

#[test]
fn commit_retry_uses_same_publication_and_restarted_core_must_prepare_again() {
    let f = Fixture::new();
    let request = f.request("retry-ack", 0);
    let published = f.publish(&request);
    let first = f
        .service
        .capture_archives()
        .commit(&f.session, &published)
        .unwrap();
    // Simulate an uncertain commit acknowledgment followed by an unrelated project mutation.
    // The retained publication must still recover its exact receipt, without reading source again.
    simulation_command::execute(
        &f.service,
        &f.session,
        Command {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: f.service.snapshot().unwrap().revision,
            actor: Actor::User,
            operation: Operation::ProposeDemoPlan {
                objective: "Advance project state after capture was committed".into(),
                supervisor_provider: codeswitch_orchestrator::Provider::Codex,
                worker_providers: [codeswitch_orchestrator::Provider::Codex; 2],
            },
        },
    )
    .unwrap();
    fs::remove_dir_all(&f.root).unwrap();
    let duplicate = f
        .service
        .capture_archives()
        .commit(&f.session, &published)
        .unwrap();
    assert!(duplicate.duplicate);
    assert_eq!(duplicate.capture, first.capture);
    let current = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .capture_archives()
        .commit(&f.session, &published)
        .is_err());
    assert!(f
        .service
        .capture_archives()
        .commit(&current, &published)
        .is_err());
    let reopened = f
        .service
        .capture_archives()
        .prepare(&current, &request)
        .unwrap()
        .publish(&f.blobs)
        .unwrap();
    assert!(
        f.service
            .capture_archives()
            .commit(&current, &reopened)
            .unwrap()
            .duplicate
    );
    assert_eq!(f.event_count(), 1);
}

#[test]
fn published_but_uncommitted_blobs_have_a_recoverable_journal_not_a_selected_baseline() {
    let f = Fixture::new();
    let request = f.request("interrupted", 0);
    let before = f.outbox_count();
    let published = f.publish(&request);
    let id = published.record().capture_id;
    assert!(fs::read_dir(&f.blob_root).unwrap().next().is_some());
    drop(published); // Simulate process interruption after immutable blob publication, before SQL.
    assert!(f.service.capture_archives().record(id).unwrap().is_none());
    assert!(f
        .service
        .capture_archives()
        .selection(f.project)
        .unwrap()
        .is_none());
    assert_eq!(f.event_count(), 0);
    assert_eq!(f.outbox_count(), before);
    let retry = f.commit(&request);
    assert_eq!(retry.capture.capture_id, id);
    assert_eq!(f.event_count(), 1);
}

#[test]
fn interrupted_later_chunk_requires_a_new_explicit_capture_and_authenticates_reused_chunks() {
    let f = Fixture::new();
    fs::write(
        f.root.join("file.txt"),
        vec![b'!'; CAPTURE_CHUNK_BYTES + 101],
    )
    .unwrap();
    let request = f.request("partial-chunks", 0);
    let snapshot = capture(&f.root, &request.selected_paths, request.limits).unwrap();
    let mut archive = Vec::new();
    snapshot.write_archive(&mut archive).unwrap();
    let second_hash = format!("{:x}", Sha256::digest(&archive[CAPTURE_CHUNK_BYTES..]));
    let corrupt_path = f.blob_root.join(format!("{second_hash}.blob"));
    fs::write(&corrupt_path, b"corrupt existing publication").unwrap();
    let before = f.outbox_count();
    assert!(f
        .service
        .capture_archives()
        .prepare(&f.session, &request)
        .unwrap()
        .publish(&f.blobs)
        .is_err());
    assert_eq!(fs::read_dir(&f.blob_root).unwrap().count(), 2); // First chunk survived, second failed.
    assert!(f
        .service
        .capture_archives()
        .selection(f.project)
        .unwrap()
        .is_none());
    assert_eq!(f.event_count(), 0);
    assert_eq!(f.outbox_count(), before);
    fs::remove_file(corrupt_path).unwrap();
    assert!(f
        .service
        .capture_archives()
        .prepare(&f.session, &request)
        .unwrap()
        .publish(&f.blobs)
        .is_err());
    assert!(f
        .service
        .capture_archives()
        .pending_requests(&f.session)
        .unwrap()
        .is_empty());
    assert!(f
        .service
        .capture_archives()
        .prepare(&f.session, &request)
        .is_err());
    let receipt = f.commit(&f.request("new-user-capture-after-partial-chunks", 0));
    assert_eq!(receipt.capture.chunks.len(), 2);
    assert_eq!(
        receipt.capture.open(&f.blobs).unwrap().total_bytes(),
        (CAPTURE_CHUNK_BYTES + 101) as u64
    );
}

#[test]
fn tampering_missing_chunks_wrong_key_and_manifest_changes_fail_closed() {
    let f = Fixture::new();
    let request = f.request("integrity", 0);
    let receipt = f.commit(&request);
    let wrong = BlobStore::open(&f.blob_root, &[72; 32]).unwrap();
    assert!(receipt.capture.open(&wrong).is_err());
    let mut changed = receipt.capture.clone();
    changed.capture_digest = "a".repeat(64);
    assert!(changed.open(&f.blobs).is_err());
    let mut changed = receipt.capture.clone();
    changed.encoded_bytes += 1;
    assert!(changed.open(&f.blobs).is_err());
    let mut changed = receipt.capture.clone();
    changed.chunks[0].size = u64::MAX;
    assert!(changed.open(&f.blobs).is_err());
    let path = f.blob_path(&receipt.capture, 0);
    let original = fs::read(&path).unwrap();
    let mut damaged = original.clone();
    *damaged.last_mut().unwrap() ^= 1;
    fs::write(&path, damaged).unwrap();
    assert!(receipt.capture.open(&f.blobs).is_err());
    assert!(f
        .service
        .capture_archives()
        .prepare(&f.session, &request)
        .unwrap()
        .publish(&f.blobs)
        .is_err());
    fs::write(&path, original).unwrap();
    fs::remove_file(path).unwrap();
    assert!(receipt.capture.open(&f.blobs).is_err());
    assert_eq!(f.event_count(), 1);
}

#[test]
fn project_revision_and_core_changes_after_publication_leave_no_metadata_event_outbox_or_receipt() {
    for change_project in [false, true] {
        let f = Fixture::new();
        let request = f.request("fenced", 0);
        let published = f.publish(&request);
        if change_project {
            simulation_command::execute(
                &f.service,
                &f.session,
                Command {
                    command_id: Uuid::new_v4().to_string(),
                    expected_revision: f.service.snapshot().unwrap().revision,
                    actor: Actor::User,
                    operation: Operation::ProposeDemoPlan {
                        objective: "Advance the current project revision through a real command"
                            .into(),
                        supervisor_provider: codeswitch_orchestrator::Provider::Codex,
                        worker_providers: [codeswitch_orchestrator::Provider::Codex; 2],
                    },
                },
            )
            .unwrap();
        } else {
            f.service.begin_execution_lifecycle().unwrap();
        }
        let before = f.outbox_count();
        assert!(f
            .service
            .capture_archives()
            .commit(&f.session, &published)
            .is_err());
        assert!(f
            .service
            .capture_archives()
            .record(published.record().capture_id)
            .unwrap()
            .is_none());
        assert!(f
            .service
            .capture_archives()
            .selection(f.project)
            .unwrap()
            .is_none());
        assert_eq!(f.event_count(), 0);
        assert_eq!(f.outbox_count(), before);
        let store = Store::open(&f.database, &KEY).unwrap();
        assert!(store
            .load_command_projection(
                &format!("workspace.capture.v1.{}", published.record().capture_id),
                &request.command_id
            )
            .unwrap()
            .is_none());
    }
}

#[test]
fn concurrent_store_handles_cannot_select_two_captures_at_one_revision() {
    for _ in 0..3 {
        let f = Fixture::new();
        let other_store = Store::open(&f.database, &KEY).unwrap();
        let a = f.publish(&f.request("race-a", 0));
        let b = CaptureArchiveService::new(&other_store)
            .prepare(&f.session, &f.request("race-b", 0))
            .unwrap()
            .publish(&f.blobs)
            .unwrap();
        let ids = [a.record().capture_id, b.record().capture_id];
        let barrier = Arc::new(Barrier::new(2));
        let child_barrier = barrier.clone();
        let session = f.session.clone();
        let child = std::thread::spawn(move || {
            child_barrier.wait();
            CaptureArchiveService::new(&other_store).commit(&session, &b)
        });
        barrier.wait();
        let first = f.service.capture_archives().commit(&f.session, &a);
        let second = child.join().unwrap();
        assert_ne!(first.is_ok(), second.is_ok());
        assert_eq!(
            ids.into_iter()
                .filter(|id| f.service.capture_archives().record(*id).unwrap().is_some())
                .count(),
            1
        );
        assert_eq!(
            f.service
                .capture_archives()
                .selection(f.project)
                .unwrap()
                .unwrap()
                .revision,
            1
        );
        assert_eq!(f.event_count(), 1);
    }
}

#[test]
fn concurrent_duplicate_publications_commit_once_and_changed_source_never_recaptures_original_command(
) {
    let f = Fixture::new();
    let request = f.request("same", 0);
    let other = Store::open(&f.database, &KEY).unwrap();
    let a = f.publish(&request);
    let b = CaptureArchiveService::new(&other)
        .prepare(&f.session, &request)
        .unwrap()
        .publish(&f.blobs)
        .unwrap();
    let barrier = Arc::new(Barrier::new(2));
    let child_barrier = barrier.clone();
    let session = f.session.clone();
    let child = std::thread::spawn(move || {
        child_barrier.wait();
        CaptureArchiveService::new(&other)
            .commit(&session, &b)
            .unwrap()
    });
    barrier.wait();
    let first = f.service.capture_archives().commit(&f.session, &a).unwrap();
    let second = child.join().unwrap();
    assert_ne!(first.duplicate, second.duplicate);
    assert_eq!(first.capture, second.capture);
    assert_eq!(f.event_count(), 1);

    let request = f.request("different-observation", 1);
    let a = f.publish(&request);
    fs::write(f.root.join("file.txt"), b"changed between preparations").unwrap();
    let b = f.publish(&request);
    f.service.capture_archives().commit(&f.session, &a).unwrap();
    assert_eq!(a.record(), b.record());
    assert!(
        f.service
            .capture_archives()
            .commit(&f.session, &b)
            .unwrap()
            .duplicate
    );
    let retry = f.publish(&request);
    assert_eq!(retry.record(), a.record());
    assert!(
        f.service
            .capture_archives()
            .commit(&f.session, &retry)
            .unwrap()
            .duplicate
    );
}

#[test]
fn selected_observations_bind_full_digest_even_when_baseline_content_id_is_unchanged() {
    let f = Fixture::new();
    let repository = git2::Repository::open(&f.root).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new("file.txt")).unwrap();
    index.write().unwrap();
    let tree_id = index.write_tree().unwrap();
    let tree = repository.find_tree(tree_id).unwrap();
    let author =
        git2::Signature::new("Fixture", "fixture@example.invalid", &git2::Time::new(1, 0)).unwrap();
    repository
        .commit(Some("HEAD"), &author, &author, "baseline", &tree, &[])
        .unwrap();
    let mut first = f.request("head-only", 0);
    first.selected_paths.clear();
    let head_only = f.commit(&first);
    let selected = f.commit(&f.request("explicit-selection", 1));
    assert_eq!(head_only.capture.snapshot_id, selected.capture.snapshot_id);
    assert_ne!(
        head_only.capture.capture_digest,
        selected.capture.capture_digest
    );
}

#[test]
fn malformed_requests_fail_before_source_or_blob_io_and_capture_limits_are_enforced() {
    let f = Fixture::new();
    for path in [
        "../escape",
        "/absolute",
        ".git/config",
        "a//b",
        "./file.txt",
    ] {
        let mut request = f.request("invalid", 0);
        request.selected_paths = vec![path.into()];
        assert!(f
            .service
            .capture_archives()
            .prepare(&f.session, &request)
            .is_err());
    }
    let mut request = f.request("oversize", 0);
    request.limits.max_file_bytes = 1;
    assert!(f
        .service
        .capture_archives()
        .prepare(&f.session, &request)
        .unwrap()
        .publish(&f.blobs)
        .is_err());
    assert!(fs::read_dir(&f.blob_root).unwrap().next().is_none());
    assert_eq!(f.event_count(), 0);
}

#[path = "capture_archive/inventory.rs"]
mod inventory;

#[cfg(feature = "fixture-dispatch")]
#[path = "capture_archive/campaign.rs"]
mod crash_campaign;
