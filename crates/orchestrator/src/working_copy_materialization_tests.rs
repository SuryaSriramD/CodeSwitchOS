use super::*;
use crate::{Actor, Command, Operation};
use std::cell::RefCell;

type Hook = Box<dyn FnMut(SnapshotMutationKind)>;
thread_local! { static HOOK: RefCell<Option<Hook>> = RefCell::new(None); }
pub(super) fn before_mutation(kind: SnapshotMutationKind) {
    HOOK.with(|hook| {
        if let Some(callback) = hook.borrow_mut().as_mut() {
            callback(kind);
        }
    });
}
struct Reset;
impl Drop for Reset {
    fn drop(&mut self) {
        HOOK.with(|hook| {
            hook.borrow_mut().take();
        });
    }
}
fn hook(callback: impl FnMut(SnapshotMutationKind) + 'static) -> Reset {
    HOOK.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(callback));
    });
    Reset
}
struct Fixture {
    _temp: tempfile::TempDir,
    service: Arc<CoordinatorService>,
    session: CoreSession,
    project: Uuid,
    source: PathBuf,
    parent: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        std::fs::create_dir(&source).unwrap();
        git2::Repository::init(&source).unwrap();
        std::fs::write(source.join("large.bin"), vec![93; 4 * 65536]).unwrap();
        let service = Arc::new(CoordinatorService::new(
            codeswitch_storage::Store::open(temp.path().join("store.db"), &[83; 32]).unwrap(),
        ));
        let session = service.begin_execution_lifecycle().unwrap();
        let state = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Copy fixture".into(),
                    root_path: source.to_string_lossy().into(),
                },
            })
            .unwrap();
        let project = state.project.unwrap().id.parse().unwrap();
        let parent = temp.path().join("copies");
        Self {
            _temp: temp,
            service,
            session,
            project,
            source,
            parent,
        }
    }
    fn create(&self) -> Result<Vec<ResolvedWorkingCopy>> {
        self.service
            .create_agent_working_copies(&self.session, self.project, &self.parent, 1)
    }
    fn owner(&self) -> Arc<Mutex<Original>> {
        let owners = self.service.agent_copy_owners.0.lock().unwrap();
        assert_eq!(owners.len(), 1);
        Arc::clone(owners.values().next().unwrap())
    }
}
fn fence(service: &CoordinatorService, project: Uuid, state: &str) {
    service.store.commit_with_inventory(
        &crate::project_lifecycle::project_lifecycle_key(project), 0,
        &Uuid::new_v4().to_string(),
        &serde_json::json!({"schema_version":1,"project_id":project,"generation":1,"state":state}),
        &[], &[], &[], &codeswitch_storage::CommitInventory::project(&project.to_string(), 0),
    ).unwrap();
}
#[test]
fn actual_copy_retains_its_original_owner_and_issues_fresh_registration_only_once() {
    let f = Fixture::new();
    let copies = f.create().unwrap();
    assert_eq!(copies.len(), 1);
    assert_eq!(
        std::fs::read(copies[0].root.join("large.bin")).unwrap(),
        vec![93; 4 * 65536]
    );
    assert_eq!(
        std::fs::read(f.source.join("large.bin")).unwrap(),
        vec![93; 4 * 65536]
    );
    let owner = f.owner();
    let mut held = owner.lock().unwrap();
    assert!(held.intent_confirmed && held.ready_confirmed);
    assert!(held.materializer.retention().completed && held.materializer.retention().root_held);
    let baseline = Arc::clone(&held.baseline);
    let options = held.options.clone();
    assert!(held
        .materializer
        .take_prepared(&baseline, &options)
        .is_err());
    let catalog = load_copies(&f.service).unwrap();
    assert_eq!(catalog.copies[0].state, "ready");
    assert_eq!(catalog.copies[0].root, copies[0].root);
    assert!(git2::Repository::open(&copies[0].root)
        .unwrap()
        .statuses(None)
        .unwrap()
        .is_empty());
}
#[test]
fn deletion_at_second_real_chunk_keeps_partial_descriptor_and_original_creating_intent() {
    let f = Fixture::new();
    let service = Arc::clone(&f.service);
    let project = f.project;
    let mut writes = 0;
    let _hook = hook(move |kind| {
        if kind == SnapshotMutationKind::WriteChunk {
            writes += 1;
            if writes == 2 {
                fence(&service, project, "deleting");
            }
        }
    });
    assert!(f.create().is_err());
    let owner = f.owner();
    let held = owner.lock().unwrap();
    let retention = held.materializer.retention();
    assert!(held.intent_confirmed && !held.ready_confirmed);
    assert!(
        retention.attempted
            && retention.root_held
            && retention.partial_file_held
            && !retention.completed
    );
    assert_eq!(
        std::fs::read(held.materializer.destination().join("large.bin")).unwrap(),
        vec![93; 65536]
    );
    let catalog = load_copies(&f.service).unwrap();
    assert_eq!(catalog.copies.len(), 1);
    assert_eq!(catalog.copies[0].state, "creating");
    assert!(catalog.copies[0].binding.is_none());
}
#[test]
fn fenced_project_cannot_create_even_the_native_parent() {
    let f = Fixture::new();
    fence(&f.service, f.project, "deleted");
    assert!(f.create().is_err());
    assert!(!f.parent.exists());
    assert!(f.service.agent_copy_owners.0.lock().unwrap().is_empty());
}
#[test]
fn replacement_core_during_actual_writes_keeps_original_uncertainty() {
    let f = Fixture::new();
    let service = Arc::clone(&f.service);
    let mut writes = 0;
    let _hook = hook(move |kind| {
        if kind == SnapshotMutationKind::WriteChunk {
            writes += 1;
            if writes == 2 {
                service.begin_execution_lifecycle().unwrap();
            }
        }
    });
    assert!(f.create().is_err());
    let owner = f.owner();
    let held = owner.lock().unwrap();
    assert!(held.materializer.retention().partial_file_held);
    assert!(!held.ready_confirmed);
    assert_eq!(load_copies(&f.service).unwrap().copies[0].state, "creating");
}
#[test]
fn original_copy_intent_replacement_fences_the_next_actual_chunk() {
    let f = Fixture::new();
    let service = Arc::clone(&f.service);
    let session = f.session.clone();
    let mut replaced = false;
    let _hook = hook(move |kind| {
        if !replaced && kind == SnapshotMutationKind::WriteChunk {
            replaced = true;
            update_copies(&service, &session, |catalog| {
                catalog.copies[0].state = "recoveryRequired".into();
                Ok(())
            })
            .unwrap();
        }
    });
    assert!(f.create().is_err());
    let original = f.owner();
    let held = original.lock().unwrap();
    assert!(held.intent_confirmed && !held.ready_confirmed);
    assert!(held.materializer.retention().partial_file_held);
    assert_eq!(
        std::fs::metadata(held.materializer.destination().join("large.bin"))
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        load_copies(&f.service).unwrap().copies[0].state,
        "recoveryRequired"
    );
}

#[test]
fn actual_copy_baseline_and_catalogue_close_a_later_native_namespace_cut() {
    let f = Fixture::new();
    std::fs::write(f.source.join("large.bin"), b"small exact baseline").unwrap();
    f.create().unwrap();
    let owner = f.owner();
    let held = owner.lock().unwrap();
    let key = format!(
        "project.agent-baseline.v1.{}.{}",
        f.project,
        held.baseline.snapshot().id()
    );
    let original = f
        .service
        .store
        .authenticated_latest_projection(&key)
        .unwrap()
        .unwrap();
    assert_eq!(
        original.ownership,
        codeswitch_storage::InventoryOwnership::project(f.project.to_string())
    );
    let chunks = original.projection["chunks"].as_array().unwrap();
    assert!(!chunks.is_empty());
    for (index, digest) in chunks.iter().enumerate() {
        let name = format!("{key}.chunk.{index}.{}", digest.as_str().unwrap());
        let chunk = f
            .service
            .store
            .authenticated_latest_projection(&name)
            .unwrap()
            .unwrap();
        assert_eq!(chunk.ownership, original.ownership);
    }
    let catalogue = f
        .service
        .store
        .authenticated_latest_projection(COPIES)
        .unwrap()
        .unwrap();
    assert!(catalogue.ownership.application && catalogue.ownership.projects.is_empty());
    let gate = f.service.store.dispatch_guard().unwrap();
    // Later catalogue updates do not reinterpret or replace the exact native
    // intent recipe retained by the physical materializer.
    f.service
        .store
        .validate_guarded_commit_witness(&gate, held.intent_witness.as_ref().unwrap())
        .unwrap();
    f.service
        .store
        .validate_guarded_commit_witness(&gate, held.ready_witness.as_ref().unwrap())
        .unwrap();
    drop(held);
    let mut census = f
        .service
        .store
        .begin_native_namespace_census_with_dispatch(
            &gate,
            codeswitch_storage::NativeNamespaceSelection::LearningMemoryControl {
                project: f.project,
                proposal: Uuid::new_v4(),
            },
            Uuid::new_v4(),
        )
        .unwrap();
    for _ in 0..5000 {
        if census.progress().unwrap().complete {
            break;
        }
        let before = census.progress().unwrap();
        f.service
            .store
            .advance_native_namespace_census_with_dispatch(&gate, &mut census)
            .unwrap_or_else(|error| panic!("actual copy census failed after {before:?}: {error}"));
    }
    let complete = census.progress().unwrap();
    assert!(complete.complete && !complete.interrupted);
    assert!(complete.original_records > 0 && complete.physical_rows > 0);
    assert_eq!(complete.namespace_writes, 0);
}
