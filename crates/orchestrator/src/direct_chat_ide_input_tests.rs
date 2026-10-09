use super::*;
use crate::{Actor, Command, Operation};
use codeswitch_workspace::source_control::GitLaunchObservation;

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    binding: WorkingCopyBinding,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let service = Arc::new(CoordinatorService::new(
            Store::open(temp.path().join("state.db"), &[63; 32]).unwrap(),
        ));
        let session = Arc::new(service.begin_execution_lifecycle().unwrap());
        let state = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "IDE input fence".into(),
                    root_path: root.to_str().unwrap().into(),
                },
            })
            .unwrap();
        let project = state.project.unwrap().id.parse().unwrap();
        let binding = service
            .resolve_working_copy(&session, project, "original")
            .unwrap()
            .binding;
        Self {
            _temp: temp,
            root,
            service,
            session,
            binding,
        }
    }
    fn prepare(&self, writer: Option<&DirectChatWriter>) -> IdeServiceInput {
        self.service
            .prepare_ide_service_input(&self.session, &self.binding, writer)
            .unwrap()
    }
}
#[test]
fn bounded_input_uses_retained_physical_identity_without_git_launch() {
    let mut f = Fixture::new();
    assert!(std::process::Command::new("/usr/bin/git")
        .arg("-C")
        .arg(&f.root)
        .args(["init", "-q"])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .status()
        .unwrap()
        .success());
    f.binding = f
        .service
        .resolve_working_copy(&f.session, f.binding.project_id, "original")
        .unwrap()
        .binding;
    let input = f.prepare(None);
    let observed = GitLaunchObservation::begin();
    assert_eq!(
        input
            .with_slice(None, b"original", |bytes| Ok(bytes.len()))
            .unwrap(),
        8
    );
    assert!(observed.finish().is_some());
    assert!(input
        .with_slice::<()>(None, &vec![0; INPUT_SLICE + 1], |_| panic!(
            "oversized input ran"
        ))
        .is_err());
    std::fs::write(f.root.join(".git/commondir"), b"/foreign\n").unwrap();
    let observed = GitLaunchObservation::begin();
    assert!(input
        .with_slice::<()>(None, b"x", |_| panic!("changed copy ran"))
        .is_err());
    assert!(observed.finish().is_some());
}
#[test]
fn actual_human_writer_allocation_and_held_state_are_required_for_tools_input() {
    let f = Fixture::new();
    let writer = Box::new(
        f.service
            .reserve_human_working_copy_writer(&f.session, &f.binding, Uuid::new_v4())
            .unwrap(),
    );
    let input = f.prepare(Some(&writer));
    assert!(input.with_slice(Some(&writer), b"x", |_| Ok(())).is_ok());
    assert!(input
        .with_slice::<()>(None, b"x", |_| panic!("missing writer ran"))
        .is_err());
    let other = f
        .service
        .reserve_human_working_copy_writer(&f.session, &f.binding, Uuid::new_v4())
        .unwrap();
    assert!(input
        .with_slice::<()>(Some(&other), b"x", |_| panic!("replacement writer ran"))
        .is_err());
    f.service
        .finish_direct_chat_writer(&f.session, &writer, true)
        .unwrap();
    assert!(input
        .with_slice::<()>(Some(&writer), b"x", |_| panic!("released writer ran"))
        .is_err());
}
#[test]
fn lifecycle_replacement_and_current_core_revocation_refuse_original_input() {
    for state in ["active", "deleting", "deleted", "core"] {
        let f = Fixture::new();
        let input = f.prepare(None);
        if state == "core" {
            f.service.begin_execution_lifecycle().unwrap();
        } else {
            f.service.store.commit_with_inventory(
                &crate::project_lifecycle::project_lifecycle_key(f.binding.project_id), 0, &Uuid::new_v4().to_string(),
                &serde_json::json!({"schema_version":1,"project_id":f.binding.project_id,"generation":1,"state":state}),
                &[], &[], &[], &codeswitch_storage::CommitInventory::project(&f.binding.project_id.to_string(), 0),
            ).unwrap();
        }
        assert!(
            input
                .with_slice::<()>(None, b"x", |_| panic!("revoked input ran"))
                .is_err(),
            "{state}"
        );
        assert!(
            input
                .with_original_start(None, || -> Result<()> {
                    panic!("revoked original start ran")
                })
                .is_err(),
            "{state}"
        );
    }
}
