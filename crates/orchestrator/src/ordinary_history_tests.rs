use super::*;
use crate::{Actor, Command, Operation};
use codeswitch_storage::{CommitInventory, Store};
use serde_json::json;

struct Fixture {
    _dir: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
    project: Uuid,
    blobs: BlobStore,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let service =
            CoordinatorService::new(Store::open(dir.path().join("store.db"), &[139; 32]).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let state = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Archive access fixture".into(),
                    root_path: root.to_string_lossy().into(),
                },
            })
            .unwrap();
        let project = state.project.unwrap().id.parse().unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &[139; 32]).unwrap();
        Self {
            _dir: dir,
            service,
            session,
            project,
            blobs,
        }
    }
    fn request(&self) -> OrdinaryHistoryRequest {
        OrdinaryHistoryRequest {
            project_id: self.project,
            conversation_id: Uuid::new_v4(),
            original_request_id: Some(Uuid::new_v4()),
            limit: 10,
            cursor: None,
        }
    }
    fn query(&self) -> ArchiveCatalogQuery {
        ArchiveCatalogQuery {
            project_ids: vec![self.project],
            query: String::new(),
            provider: None,
            conversation_id: None,
            limit: 10,
            cursor: None,
        }
    }
}

#[test]
fn unactivated_history_and_exact_request_never_become_empty_or_fresh() {
    let f = Fixture::new();
    let request = f.request();
    assert!(matches!(
        f.service
            .ordinary_history_view(&f.session, &f.blobs, &request)
            .unwrap()
            .content
            .unwrap(),
        ArchiveRecordRead::RecoveryRequired {
            reason: RecoveryReason::ArchiveUnavailable
        }
    ));
    assert!(matches!(
        f.service
            .ordinary_history_request(
                &f.session,
                &f.blobs,
                f.project,
                request.original_request_id.unwrap()
            )
            .unwrap(),
        ExactRequestRead::RecoveryRequired {
            reason: RecoveryReason::ArchiveUnavailable
        }
    ));
    assert!(matches!(
        f.service
            .ordinary_history_catalog(&f.session, &f.query())
            .unwrap(),
        ArchiveRecordRead::RecoveryRequired {
            reason: RecoveryReason::ArchiveUnavailable
        }
    ));
    assert!(matches!(
        f.service
            .store
            .inspect_request_claim(f.project, request.original_request_id.unwrap())
            .unwrap(),
        codeswitch_storage::RequestClaimInspection::Unavailable
    ));
}

#[test]
fn arbitrary_project_scope_is_rejected_before_archive_unavailability() {
    let f = Fixture::new();
    let foreign = Uuid::new_v4();
    let mut request = f.request();
    request.project_id = foreign;
    assert!(matches!(
        f.service
            .ordinary_history_view(&f.session, &f.blobs, &request),
        Err(Error::Permission(_))
    ));
    assert!(matches!(
        f.service.ordinary_history_request(
            &f.session,
            &f.blobs,
            foreign,
            request.original_request_id.unwrap()
        ),
        Err(Error::Permission(_))
    ));
    let mut query = f.query();
    query.project_ids.push(foreign);
    assert!(matches!(
        f.service.ordinary_history_catalog(&f.session, &query),
        Err(Error::Permission(_))
    ));
}

#[test]
fn old_core_cannot_read_after_restart_even_when_project_remains_saved() {
    let f = Fixture::new();
    let fresh = f.service.begin_execution_lifecycle().unwrap();
    assert!(matches!(
        f.service
            .ordinary_history_view(&f.session, &f.blobs, &f.request()),
        Err(Error::Permission(_))
    ));
    assert!(matches!(
        f.service.ordinary_history_catalog(&f.session, &f.query()),
        Err(Error::Permission(_))
    ));
    assert!(matches!(
        f.service
            .ordinary_history_request(&f.session, &f.blobs, f.project, Uuid::new_v4()),
        Err(Error::Permission(_))
    ));
    assert!(matches!(
        f.service
            .ordinary_history_view(&fresh, &f.blobs, &f.request())
            .unwrap()
            .content
            .unwrap(),
        ArchiveRecordRead::RecoveryRequired {
            reason: RecoveryReason::ArchiveUnavailable
        }
    ));
}

#[test]
fn durable_deletion_fence_blocks_catalog_and_all_body_reads() {
    let f = Fixture::new();
    let key = crate::project_lifecycle::project_lifecycle_key(f.project);
    f.service
        .store
        .commit_with_inventory(
            &key,
            0,
            "deletion-fence",
            &json!({"schema_version":1,"project_id":f.project,"generation":1,"state":"deleting"}),
            &[],
            &[],
            &[],
            &CommitInventory::project(&f.project.to_string(), 0),
        )
        .unwrap();
    assert!(matches!(
        f.service
            .ordinary_history_view(&f.session, &f.blobs, &f.request()),
        Err(Error::Permission(_))
    ));
    assert!(matches!(
        f.service.ordinary_history_catalog(&f.session, &f.query()),
        Err(Error::Permission(_))
    ));
    assert!(matches!(
        f.service
            .ordinary_history_request(&f.session, &f.blobs, f.project, Uuid::new_v4()),
        Err(Error::Permission(_))
    ));
}

#[test]
fn duplicate_projects_and_unbounded_pages_fail_before_reading() {
    let f = Fixture::new();
    let mut query = f.query();
    query.project_ids.push(f.project);
    assert!(matches!(
        f.service.ordinary_history_catalog(&f.session, &query),
        Err(Error::InvalidInput(_))
    ));
    for limit in [0, 101, usize::MAX] {
        let mut request = f.request();
        request.limit = limit;
        assert!(matches!(
            f.service
                .ordinary_history_view(&f.session, &f.blobs, &request),
            Err(Error::InvalidInput(_))
        ));
    }
}
