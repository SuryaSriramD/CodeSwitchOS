use super::*;
use codeswitch_orchestrator::{Actor, Command, Operation};
use codeswitch_storage::Store;
use fs2::FileExt;
use std::{sync::mpsc, time::Duration};

struct Fixture {
    directory: tempfile::TempDir,
    owner: Owner,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let service = Arc::new(CoordinatorService::new(
            Store::open(directory.path().join("state.db"), &[94; 32]).unwrap(),
        ));
        let session = Arc::new(service.begin_execution_lifecycle().unwrap());
        let lock = std::fs::File::create(directory.path().join("application.lock")).unwrap();
        lock.try_lock_exclusive().unwrap();
        Self {
            directory,
            owner: Owner {
                service,
                session,
                _application_lock: lock.into(),
            },
        }
    }
    fn request(&self) -> ChooseLocalProjectFolderRequest {
        let catalog = self
            .owner
            .service
            .project_catalog(&self.owner.session)
            .unwrap();
        ChooseLocalProjectFolderRequest {
            expected_project_id: catalog.selected_project_id,
            expected_project_revision: catalog.project_revision,
        }
    }
    fn folder(&self, name: &str) -> PathBuf {
        let path = self.directory.path().join(name);
        std::fs::create_dir(&path).unwrap();
        path
    }
}
#[test]
fn project_folder_choice_canonicalizes_alias_and_derives_unicode_name_without_registration() {
    let f = Fixture::new();
    let folder = f.folder("Project 雪");
    let alias = f.directory.path().join("alias");
    std::os::unix::fs::symlink(&folder, &alias).unwrap();
    let before = f.owner.service.project_catalog(&f.owner.session).unwrap();
    let choice = choose_bound(&f.owner, &f.request(), || Ok(Some(alias)))
        .unwrap()
        .unwrap();
    assert_eq!(choice.name, "Project 雪");
    assert_eq!(Path::new(&choice.root_path), folder.canonicalize().unwrap());
    let after = f.owner.service.project_catalog(&f.owner.session).unwrap();
    assert_eq!(before.revision, after.revision);
    assert_eq!(before.project_revision, after.project_revision);
    assert!(after.projects.is_empty());
    assert_eq!(
        serde_json::to_value(choice).unwrap(),
        serde_json::json!({"name":"Project 雪","rootPath":folder.canonicalize().unwrap().to_str().unwrap()})
    );
}
#[test]
fn project_folder_cancel_returns_null_without_registration() {
    let f = Fixture::new();
    assert_eq!(
        choose_bound(&f.owner, &f.request(), || Ok(None)).unwrap(),
        None
    );
    assert!(f
        .owner
        .service
        .project_catalog(&f.owner.session)
        .unwrap()
        .projects
        .is_empty());
}
#[test]
fn project_folder_rejects_stale_scope_before_showing_dialog() {
    let f = Fixture::new();
    let mut stale = f.request();
    stale.expected_project_revision += 1;
    assert!(choose_bound(&f.owner, &stale, || panic!("stale chooser must not open")).is_err());
    stale = f.request();
    stale.expected_project_id = Some(Uuid::new_v4());
    assert!(choose_bound(&f.owner, &stale, || panic!("foreign chooser must not open")).is_err());
}
#[test]
fn project_folder_rechecks_selection_and_core_after_dialog_including_cancel() {
    let f = Fixture::new();
    let folder = f.folder("chosen");
    let request = f.request();
    let result = choose_bound(&f.owner, &request, || {
        f.owner
            .service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Another project".into(),
                    root_path: folder.to_string_lossy().into_owned(),
                },
            })
            .unwrap();
        Ok(Some(folder.clone()))
    });
    assert!(result.is_err());
    let current = f.request();
    assert!(choose_bound(&f.owner, &current, || {
        f.owner.service.begin_execution_lifecycle().unwrap();
        Ok(None)
    })
    .is_err());
}
#[test]
fn project_folder_selection_rejects_missing_files_non_utf8_and_control_paths() {
    let f = Fixture::new();
    assert!(selection(Path::new("relative")).is_err());
    assert!(selection(&f.directory.path().join("missing")).is_err());
    let file = f.directory.path().join("file");
    std::fs::write(&file, b"untouched").unwrap();
    assert!(selection(&file).is_err());
    assert_eq!(std::fs::read(&file).unwrap(), b"untouched");
    let control = f.folder("control\nname");
    assert!(selection(&control).is_err());
    use std::os::unix::ffi::OsStringExt;
    let non_utf8 = f
        .directory
        .path()
        .join(std::ffi::OsString::from_vec(vec![b'x', 0xff]));
    // macOS itself forbids creating this filename; reject the input before filesystem access.
    assert!(selection(&non_utf8).unwrap_err().contains("valid UTF-8"));
}
#[test]
fn project_folder_long_label_is_utf8_bounded_while_path_stays_exact() {
    let f = Fixture::new();
    let folder = f.folder(&"雪".repeat(80));
    let chosen = selection(&folder).unwrap();
    assert!(chosen.name.len() <= 200);
    assert_eq!(chosen.name, "雪".repeat(66));
    assert_eq!(Path::new(&chosen.root_path), folder.canonicalize().unwrap());
}
#[test]
fn project_folder_single_flight_and_app_lock_outlive_waiting_caller() {
    let f = Fixture::new();
    let request = f.request();
    let busy = AtomicBool::new(false);
    let permit = Permit::acquire(&busy).unwrap();
    let contender = std::fs::File::open(f.directory.path().join("application.lock")).unwrap();
    let (entered, observed) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    std::thread::scope(|scope| {
        let worker = scope.spawn(move || {
            let _permit = permit;
            choose_bound(&f.owner, &request, || {
                entered.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(2)).unwrap();
                Ok(None)
            })
        });
        observed.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(Permit::acquire(&busy).is_err());
        assert!(contender.try_lock_exclusive().is_err());
        release.send(()).unwrap();
        assert_eq!(worker.join().unwrap().unwrap(), None);
    });
    assert!(Permit::acquire(&busy).is_ok());
    assert!(contender.try_lock_exclusive().is_ok());
}
#[test]
fn project_folder_request_accepts_only_selection_scope() {
    let request: ChooseLocalProjectFolderRequest = serde_json::from_value(
        serde_json::json!({"expectedProjectId":null,"expectedProjectRevision":0}),
    )
    .unwrap();
    assert!(request.expected_project_id.is_none());
    assert!(serde_json::from_value::<ChooseLocalProjectFolderRequest>(serde_json::json!({"expectedProjectId":null,"expectedProjectRevision":0,"rootPath":"/forged"})).is_err());
}
