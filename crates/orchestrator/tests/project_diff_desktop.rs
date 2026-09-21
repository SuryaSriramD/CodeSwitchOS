use codeswitch_orchestrator::{
    project_diff_desktop::{ProjectDiffRequest, ProjectFileDiffRequest},
    service::CoordinatorService,
    Actor, Command, Error, Operation,
};
use codeswitch_storage::Store;
use std::fs;
use uuid::Uuid;
struct Fixture {
    dir: tempfile::TempDir,
    service: CoordinatorService,
    session: codeswitch_orchestrator::execution::CoreSession,
    request: ProjectDiffRequest,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        git2::Repository::init(&root).unwrap();
        fs::write(root.join("file.txt"), b"original text\n").unwrap();
        let service =
            CoordinatorService::new(Store::open(dir.path().join("store.db"), &[75; 32]).unwrap());
        let snapshot = service
            .execute(Command {
                command_id: "register-project".into(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Diff fixture".into(),
                    root_path: root.to_str().unwrap().into(),
                },
            })
            .unwrap();
        let session = service.begin_execution_lifecycle().unwrap();
        let request = ProjectDiffRequest {
            expected_project_id: Uuid::parse_str(&snapshot.project.unwrap().id).unwrap(),
            expected_project_revision: snapshot.revision,
        };
        Self {
            dir,
            service,
            session,
            request,
        }
    }
}
#[test]
fn reads_registered_project_without_persisting_events_and_file_requests_have_no_paths() {
    let f = Fixture::new();
    let before = f.service.snapshot().unwrap();
    let view = f.service.project_diff(&f.session, &f.request).unwrap();
    assert_eq!(view.inspection.entries.len(), 1);
    let entry = &view.inspection.entries[0];
    let request = ProjectFileDiffRequest {
        expected_project_id: f.request.expected_project_id,
        expected_project_revision: f.request.expected_project_revision,
        inspection_digest: view.inspection.inspection_digest,
        entry_id: entry.id.clone(),
    };
    let file = f.service.project_file_diff(&f.session, &request).unwrap();
    assert!(file.file.patch.unwrap().contains("+original text"));
    let after = f.service.snapshot().unwrap();
    assert_eq!(after.revision, before.revision);
    assert_eq!(after.events.len(), before.events.len());
    assert!(serde_json::from_value::<ProjectDiffRequest>(serde_json::json!({"expectedProjectId":f.request.expected_project_id,"expectedProjectRevision":1,"root":"/outside"})).is_err());
    assert!(serde_json::from_value::<ProjectFileDiffRequest>(serde_json::json!({"expectedProjectId":f.request.expected_project_id,"expectedProjectRevision":1,"inspectionDigest":"a".repeat(64),"entryId":"b".repeat(64),"path":"/outside"})).is_err());
}
#[test]
fn wrong_project_stale_selection_and_old_core_are_rejected() {
    let mut f = Fixture::new();
    let id = f.request.expected_project_id;
    f.request.expected_project_id = Uuid::new_v4();
    assert!(matches!(
        f.service.project_diff(&f.session, &f.request),
        Err(Error::Permission(_))
    ));
    f.request.expected_project_id = id;
    f.request.expected_project_revision += 1;
    assert!(matches!(
        f.service.project_diff(&f.session, &f.request),
        Err(Error::StaleRevision { .. })
    ));
    f.request.expected_project_revision -= 1;
    f.service.begin_execution_lifecycle().unwrap();
    assert!(matches!(
        f.service.project_diff(&f.session, &f.request),
        Err(Error::Permission(_))
    ));
}
#[test]
fn stale_inspection_unknown_entry_and_repository_redirect_do_not_leak_raw_errors() {
    let f = Fixture::new();
    let view = f.service.project_diff(&f.session, &f.request).unwrap();
    let mut request = ProjectFileDiffRequest {
        expected_project_id: f.request.expected_project_id,
        expected_project_revision: f.request.expected_project_revision,
        inspection_digest: view.inspection.inspection_digest,
        entry_id: "f".repeat(64),
    };
    assert!(f.service.project_file_diff(&f.session, &request).is_err());
    request.entry_id = view.inspection.entries[0].id.clone();
    fs::write(f.dir.path().join("project/file.txt"), b"new text\n").unwrap();
    let error = f
        .service
        .project_file_diff(&f.session, &request)
        .unwrap_err()
        .to_string();
    assert!(error.contains("changed"));
    assert!(!error.contains(f.dir.path().to_str().unwrap()));
    let git = f.dir.path().join("project/.git");
    fs::rename(&git, f.dir.path().join("other-git")).unwrap();
    fs::write(&git, b"gitdir: /outside-secret-path").unwrap();
    let error = f
        .service
        .project_diff(&f.session, &f.request)
        .unwrap_err()
        .to_string();
    assert!(error.contains("unsupported"));
    assert!(!error.contains("outside-secret-path"));
}
