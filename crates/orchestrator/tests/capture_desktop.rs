//! Trusted broker fixtures with real Git, SQLCipher and encrypted blobs. No native UI or Keychain.
use codeswitch_orchestrator::{
    capture_archive::PublishedCapture,
    capture_desktop::{CaptureProjectBaselineRequest, ProjectBaselineView},
    execution::CoreSession,
    service::CoordinatorService,
    Actor, Command, Error, Operation,
};
use codeswitch_storage::{BlobStore, Store};
use codeswitch_workspace::SnapshotLimits;
use std::{fs, path::PathBuf};
use uuid::Uuid;

const KEY: [u8; 32] = [82; 32];
const ORIGINAL: &[u8] = &[0xff, 0x00, 0xfe, 0x41];

struct Fixture {
    _directory: tempfile::TempDir,
    root: PathBuf,
    database: PathBuf,
    blob_root: PathBuf,
    service: CoordinatorService,
    blobs: BlobStore,
    session: CoreSession,
    project: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let base = directory.path().canonicalize().unwrap();
        let root = base.join("source");
        git2::Repository::init(&root).unwrap();
        fs::write(root.join("file with spaces.bin"), ORIGINAL).unwrap();
        let database = base.join("broker.db");
        let blob_root = base.join("blobs");
        let service = CoordinatorService::new(Store::open(&database, &KEY).unwrap());
        let project = service
            .execute(Command {
                command_id: "register-fixture".into(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Broker fixture".into(),
                    root_path: root.to_str().unwrap().into(),
                },
            })
            .unwrap()
            .project
            .unwrap();
        let project = Uuid::parse_str(&project.id).unwrap();
        let session = service.begin_execution_lifecycle().unwrap();
        let blobs = BlobStore::open(&blob_root, &KEY).unwrap();
        Self {
            _directory: directory,
            root,
            database,
            blob_root,
            service,
            blobs,
            session,
            project,
        }
    }
    fn request(&self, command: &str, revision: u64) -> CaptureProjectBaselineRequest {
        CaptureProjectBaselineRequest {
            command_id: command.into(),
            expected_project_id: self.project,
            expected_selection_revision: revision,
            selected_paths: vec!["file with spaces.bin".into()],
        }
    }
    fn publish(&self, request: &CaptureProjectBaselineRequest) -> PublishedCapture {
        self.service
            .prepare_project_baseline(&self.session, request)
            .unwrap()
            .publish(&self.blobs)
            .unwrap()
    }
    fn commit(&self, published: &PublishedCapture) -> ProjectBaselineView {
        self.service
            .commit_project_baseline(&self.session, published, self.project)
            .unwrap()
    }
    fn count(&self) -> usize {
        Store::open(&self.database, &KEY)
            .unwrap()
            .replay(&self.project.to_string(), 0, 1000)
            .unwrap()
            .iter()
            .filter(|event| event.kind == "baselineCaptured")
            .count()
    }
}

#[test]
fn deferred_commit_keeps_published_bytes_and_historical_retry_returns_current_selection() {
    let f = Fixture::new();
    let first_request = f.request("first-capture", 0);
    let first = f.publish(&first_request);
    let original_id = first.record().snapshot_id.clone();
    assert_eq!(first.record().limits, SnapshotLimits::default());
    fs::write(
        f.root.join("file with spaces.bin"),
        b"edited after publication",
    )
    .unwrap();
    let committed = f.commit(&first);
    assert_eq!(
        committed.selected.as_ref().unwrap().snapshot_id,
        original_id
    );
    assert_eq!(
        committed.selected.as_ref().unwrap().raw_bytes,
        ORIGINAL.len() as u64
    );
    assert_eq!(first.snapshot().file_contents().next().unwrap().1, ORIGINAL);

    let second = f.publish(&f.request("second-capture", 1));
    let current = f.commit(&second);
    assert_eq!(current.selection_revision, 2);
    assert_ne!(current.selected.as_ref().unwrap().snapshot_id, original_id);
    fs::remove_dir_all(&f.root).unwrap();
    let duplicate = f.commit(&first);
    assert_eq!(
        serde_json::to_value(duplicate).unwrap(),
        serde_json::to_value(&current).unwrap()
    );
    let reopened = f.publish(&first_request); // Existing receipt: authenticates the archive, no source IO.
    assert_eq!(
        reopened.snapshot().file_contents().next().unwrap().1,
        ORIGINAL
    );
    assert_eq!(
        serde_json::to_value(f.commit(&reopened)).unwrap(),
        serde_json::to_value(current).unwrap()
    );
    assert_eq!(f.count(), 2);
}

#[test]
fn expected_project_mismatch_and_later_project_switch_reject_before_selecting() {
    let f = Fixture::new();
    let request = f.request("project-guard", 0);
    let published = f.publish(&request);
    assert!(f
        .service
        .commit_project_baseline(&f.session, &published, Uuid::new_v4())
        .is_err());
    assert!(f
        .service
        .project_baseline_view()
        .unwrap()
        .selected
        .is_none());
    assert!(f
        .service
        .capture_archives()
        .record(published.record().capture_id)
        .unwrap()
        .is_none());
    assert_eq!(f.count(), 0);

    // Production project switching is unavailable. Simulate a trusted registry
    // rebind to prove an already published capture cannot cross that boundary.
    let other = Uuid::new_v4();
    let store = Store::open(&f.database, &KEY).unwrap();
    let key = "desktop.active-project.v1";
    let mut active = store.load_projection(key).unwrap().unwrap();
    active.value["snapshot"]["project"]["id"] = serde_json::json!(other);
    active.value["snapshot"]["revision"] = serde_json::json!(active.revision + 1);
    store
        .commit(
            key,
            active.revision,
            "fixture-project-rebind",
            &active.value,
            &[],
        )
        .unwrap();
    fs::remove_dir_all(&f.root).unwrap();
    assert!(f
        .service
        .commit_project_baseline(&f.session, &published, f.project)
        .is_err());
    assert!(f
        .service
        .prepare_project_baseline(&f.session, &request)
        .is_err());
    let view = f.service.project_baseline_view().unwrap();
    assert_eq!(view.project_id, Some(other));
    assert_eq!(view.selection_revision, 0);
    assert!(view.selected.is_none());
    assert_eq!(f.count(), 0);
}

#[test]
fn reopened_metadata_exposes_only_summary_and_does_not_claim_archive_authentication() {
    let f = Fixture::new();
    let request = f.request("metadata-reopen", 0);
    let published = f.publish(&request);
    let expected = serde_json::to_value(f.commit(&published)).unwrap();
    let keys: std::collections::BTreeSet<_> = expected["selected"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "captureId",
            "snapshotId",
            "captureDigest",
            "fileCount",
            "rawBytes",
            "sourceHead",
            "selectedPaths"
        ]
        .into_iter()
        .collect()
    );
    assert_eq!(expected["selected"]["rawBytes"], 4);
    assert_eq!(expected["selected"]["sourceHead"], serde_json::Value::Null);
    fs::remove_dir_all(&f.root).unwrap();

    let reopened = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
    let session = reopened.begin_execution_lifecycle().unwrap();
    assert_eq!(
        serde_json::to_value(reopened.project_baseline_view().unwrap()).unwrap(),
        expected
    );
    // The view remains historical metadata even when the authenticated archive is unavailable.
    // Consuming/retrying the capture must authenticate its actual encrypted bytes.
    let chunk = &published.record().chunks[0];
    fs::write(
        f.blob_root.join(format!("{}.blob", chunk.hash)),
        b"damaged encrypted fixture",
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(reopened.project_baseline_view().unwrap()).unwrap(),
        expected
    );
    assert!(reopened
        .prepare_project_baseline(&session, &request)
        .unwrap()
        .publish(&f.blobs)
        .is_err());
    assert_eq!(f.count(), 1);
}

#[test]
fn changed_request_stale_selection_and_old_core_cannot_capture_again() {
    let f = Fixture::new();
    let request = f.request("immutable-command", 0);
    f.commit(&f.publish(&request));
    let mut changed = request.clone();
    changed.selected_paths = vec![];
    assert!(f
        .service
        .prepare_project_baseline(&f.session, &changed)
        .is_err());
    let stale = f.request("different-command", 0);
    assert!(matches!(
        f.service.prepare_project_baseline(&f.session, &stale),
        Err(Error::StaleRevision { .. })
    ));
    let current = f.request("current-revision", 1);
    let restarted = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .prepare_project_baseline(&f.session, &current)
        .is_err());
    let exact = f
        .service
        .prepare_project_baseline(&restarted, &request)
        .unwrap()
        .publish(&f.blobs)
        .unwrap();
    assert_eq!(
        f.service
            .commit_project_baseline(&restarted, &exact, f.project)
            .unwrap()
            .selection_revision,
        1
    );
    assert_eq!(f.count(), 1);
}
