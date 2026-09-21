use super::*;
use codeswitch_orchestrator::{Actor, Command, Operation};
use codeswitch_storage::Store;

struct Fixture {
    _dir: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
    blobs: BlobStore,
    project: Uuid,
    revision: u64,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let service =
            CoordinatorService::new(Store::open(dir.path().join("history.db"), &[17; 32]).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let snapshot = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "History".into(),
                    root_path: dir.path().to_str().unwrap().into(),
                },
            })
            .unwrap();
        let project = Uuid::parse_str(&snapshot.project.unwrap().id).unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &[17; 32]).unwrap();
        Self {
            _dir: dir,
            service,
            session,
            blobs,
            project,
            revision: snapshot.revision,
        }
    }
    fn preview(&self, text: &str) -> PreparedHistoryPreview {
        self.service
            .preview_project_history(
                &self.session,
                &HistoryPreviewRequest {
                    expected_project_id: self.project,
                    expected_project_revision: self.revision,
                    format: HistoryInputFormat::Text,
                    file_name: "notes.txt".into(),
                    content: text.into(),
                },
            )
            .unwrap()
    }
    fn request(&self, view: &HistoryPreview) -> HistoryImportRequest {
        HistoryImportRequest {
            command_id: Uuid::new_v4(),
            expected_project_id: self.project,
            expected_project_revision: self.revision,
            expected_history_revision: 0,
            preview_id: view.preview_id,
            preview_digest: view.preview_digest.clone(),
            document_ids: view.documents.iter().map(|d| d.document_id).collect(),
        }
    }
}
#[test]
fn preview_cache_keeps_at_most_four_original_previews() {
    let f = Fixture::new();
    let mut cache = Cache::default();
    let first = cache.insert(f.preview("first")).unwrap();
    for _ in 0..4 {
        cache.insert(f.preview("next")).unwrap();
    }
    assert_eq!(cache.entries.len(), 4);
    assert!(!cache
        .entries
        .iter()
        .any(|e| e.preview.view().preview_id == first.preview_id));
}
#[test]
fn unresolved_imports_are_not_evicted_or_rebound() {
    let f = Fixture::new();
    let mut cache = Cache::default();
    let mut requests = vec![];
    for _ in 0..4 {
        let view = cache.insert(f.preview("held original")).unwrap();
        let request = f.request(&view);
        assert!(cache.original(&request).unwrap().is_some());
        requests.push(request);
    }
    assert!(cache.insert(f.preview("fifth")).is_err());
    let mut different = requests[0].clone();
    different.command_id = Uuid::new_v4();
    assert!(cache.original(&different).is_err());
    assert!(cache.original(&requests[0]).unwrap().is_some());
    assert_eq!(cache.entries.len(), 4);
}
#[test]
fn authenticated_absence_only_makes_original_preview_evictable_and_retry_keeps_bytes() {
    let f = Fixture::new();
    let mut cache = Cache::default();
    let view = cache
        .insert(f.preview("exact original bytes\r\n雪"))
        .unwrap();
    let request = f.request(&view);
    cache.original(&request).unwrap();
    cache.outcome(&request, false);
    assert_eq!(cache.entries.len(), 1);
    assert!(cache.entries[0].evictable);
    let original = cache.original(&request).unwrap().unwrap();
    assert_eq!(original.view(), view);
    assert!(!cache.entries[0].evictable);
}
#[test]
fn completed_exact_import_can_be_acknowledged_without_reconstructed_preview() {
    let f = Fixture::new();
    let mut cache = Cache::default();
    let view = cache.insert(f.preview("exact import")).unwrap();
    let request = f.request(&view);
    let original = cache.original(&request).unwrap();
    let saved = f
        .service
        .import_project_history(&f.session, &request, original, &f.blobs)
        .unwrap();
    // Simulate a lost renderer reply: receipt persisted, retained preview remains.
    let receipt = f
        .service
        .get_project_history_receipt(
            &f.session,
            &HistoryReceiptRequest {
                project_id: f.project,
                mutation: HistoryMutationRequest::Import(request.clone()),
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(receipt.command_id, saved.command_id);
    cache.outcome(&request, true);
    assert!(cache.entries.is_empty());
    let duplicate = f
        .service
        .import_project_history(&f.session, &request, None, &f.blobs)
        .unwrap();
    assert!(duplicate.duplicate);
    let mut unknown = request.clone();
    unknown.command_id = Uuid::new_v4();
    assert!(f
        .service
        .import_project_history(&f.session, &unknown, None, &f.blobs)
        .is_err());
}
#[test]
fn foreign_scope_or_digest_cannot_pin_an_original_preview() {
    let f = Fixture::new();
    let mut cache = Cache::default();
    let view = cache.insert(f.preview("original")).unwrap();
    let original = f.request(&view);
    let mut bad = original.clone();
    bad.expected_project_id = Uuid::new_v4();
    assert!(cache.original(&bad).is_err());
    bad = original.clone();
    bad.preview_digest = "0".repeat(64);
    assert!(cache.original(&bad).is_err());
    assert!(cache.entries[0].command.is_none());
}
#[test]
fn one_lane_keeps_absence_checks_out_until_original_mutation_is_terminal() {
    let broker = HistoryBroker::default();
    let permit = Permit::acquire(&broker.busy).unwrap();
    assert!(Permit::acquire(&broker.busy).is_err());
    drop(permit);
    assert!(Permit::acquire(&broker.busy).is_ok());
}
#[test]
fn save_dialog_has_independent_single_flight_and_does_not_lock_history_reads() {
    let broker = HistoryBroker::default();
    let save = Permit::acquire(&broker.save_busy).unwrap();
    assert!(Permit::acquire(&broker.save_busy).is_err());
    assert!(Permit::acquire(&broker.busy).is_ok());
    drop(save);
    assert!(Permit::acquire(&broker.save_busy).is_ok());
}
#[test]
fn original_preview_raw_budget_is_four_mib_with_no_unbounded_history() {
    let f = Fixture::new();
    let mut cache = Cache::default();
    let text = "x".repeat(1024 * 1024);
    for _ in 0..4 {
        cache.insert(f.preview(&text)).unwrap();
    }
    assert_eq!(
        cache
            .entries
            .iter()
            .map(|e| e.preview.view().total_bytes)
            .sum::<usize>(),
        RAW_LIMIT
    );
    cache.insert(f.preview("small")).unwrap();
    assert_eq!(cache.entries.len(), 4);
    assert!(
        cache
            .entries
            .iter()
            .map(|e| e.preview.view().total_bytes)
            .sum::<usize>()
            <= RAW_LIMIT
    );
}
