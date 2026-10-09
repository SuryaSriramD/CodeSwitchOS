use super::*;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Barrier,
};

struct Owned {
    _temp: tempfile::TempDir,
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    _blobs: BlobStore,
    root: PathBuf,
    database: PathBuf,
    request: PrepareAssignmentWorkspaceRequest,
}
impl Owned {
    fn new() -> Self {
        let fixture = Fixture::new();
        Self {
            _temp: fixture._temp,
            service: Arc::new(fixture.service),
            session: Arc::new(fixture.session),
            _blobs: fixture.blobs,
            root: fixture.root,
            database: fixture.database,
            request: fixture.requests[0].clone(),
        }
    }
    fn create(&self) -> WorkspaceCreationOutcome {
        self.service
            .create_original_assignment_workspace(&self.session, &self.request, &self.root)
            .unwrap()
    }
    fn original(&self) -> Box<OriginalAssignmentWorkspaceCreation> {
        match self.create() {
            WorkspaceCreationOutcome::Original(original) => original,
            WorkspaceCreationOutcome::Historical(_) => panic!("fresh original reply required"),
        }
    }
    fn launch(
        &self,
        original: OriginalAssignmentWorkspaceCreation,
        starts: &Arc<AtomicUsize>,
    ) -> Result<()> {
        original.consume_for_launch(
            &self.service,
            &self.session,
            &self.request,
            &self.root,
            |_| {
                let starts = Arc::clone(starts);
                let task = std::thread::spawn(move || {
                    starts.fetch_add(1, Ordering::SeqCst);
                });
                task.join().map_err(|_| integrity())
            },
        )
    }
}

#[test]
fn exact_original_create_can_launch_once_and_duplicate_cannot_replace_it() {
    let f = Owned::new();
    let starts = Arc::new(AtomicUsize::new(0));
    let original = f.original();
    let id = original.view().job_id;
    f.launch(*original, &starts).unwrap();
    let WorkspaceCreationOutcome::Historical(recovered) = f.create() else {
        panic!("duplicate minted original")
    };
    assert_eq!(recovered.job_id, id);
    assert_eq!(recovered.status, WorkspacePreparationStatus::Pending);
    assert_eq!(starts.load(Ordering::SeqCst), 1);
}

#[test]
fn lost_original_create_reply_and_restart_never_mint_launch_owner() {
    let f = Owned::new();
    creation::lose_next_reply();
    let WorkspaceCreationOutcome::Historical(first) = f.create() else {
        panic!("lost reply minted original")
    };
    assert_eq!(first.status, WorkspacePreparationStatus::Pending);
    assert!(matches!(
        f.create(),
        WorkspaceCreationOutcome::Historical(_)
    ));
    let store = Store::open(&f.database, &KEY).unwrap();
    let reopened = Arc::new(CoordinatorService::new(store));
    let session = Arc::new(reopened.begin_execution_lifecycle().unwrap());
    let recovered = reopened
        .create_original_assignment_workspace(&session, &f.request, &f.root)
        .unwrap();
    let WorkspaceCreationOutcome::Historical(recovered) = recovered else {
        panic!("restart minted original")
    };
    assert_eq!(recovered.job_id, first.job_id);
    assert_eq!(
        recovered.status,
        WorkspacePreparationStatus::ReconciliationRequired
    );
}

#[test]
fn view_only_create_and_dropped_original_remain_historical() {
    let f = Owned::new();
    f.service
        .assignment_workspaces()
        .create(&f.session, &f.request, &f.root)
        .unwrap();
    assert!(matches!(
        f.create(),
        WorkspaceCreationOutcome::Historical(_)
    ));
    let other = Owned::new();
    drop(other.original());
    assert!(matches!(
        other.create(),
        WorkspaceCreationOutcome::Historical(_)
    ));
}

#[test]
fn simultaneous_original_creates_allow_only_one_launch_callback() {
    let f = Arc::new(Owned::new());
    let ready = Arc::new(Barrier::new(3));
    let starts = Arc::new(AtomicUsize::new(0));
    let handles = (0..2)
        .map(|_| {
            let f = Arc::clone(&f);
            let ready = Arc::clone(&ready);
            let starts = Arc::clone(&starts);
            std::thread::spawn(move || {
                ready.wait();
                match f.create() {
                    WorkspaceCreationOutcome::Original(original) => {
                        f.launch(*original, &starts).unwrap();
                        true
                    }
                    WorkspaceCreationOutcome::Historical(_) => false,
                }
            })
        })
        .collect::<Vec<_>>();
    ready.wait();
    let originals = handles
        .into_iter()
        .map(|h| usize::from(h.join().unwrap()))
        .sum::<usize>();
    assert_eq!(originals, 1);
    assert_eq!(starts.load(Ordering::SeqCst), 1);
}

#[test]
fn foreign_service_or_core_allocation_and_changed_request_refuse_before_callback() {
    for variant in 0..3 {
        let f = Owned::new();
        let original = f.original();
        let other = Owned::new();
        let mut request = f.request.clone();
        if variant == 2 {
            request.command_id.push_str("-different");
        }
        let service = if variant == 0 {
            &other.service
        } else {
            &f.service
        };
        let session = if variant == 1 {
            &other.session
        } else {
            &f.session
        };
        assert!(original
            .consume_for_launch(service, session, &request, &f.root, |_| -> Result<()> {
                panic!("foreign original launched")
            })
            .is_err());
        assert!(matches!(
            f.create(),
            WorkspaceCreationOutcome::Historical(_)
        ));
    }
}

#[test]
fn revoked_core_and_changed_native_root_refuse_before_callback() {
    for revoke in [false, true] {
        let f = Owned::new();
        let original = f.original();
        if revoke {
            f.service.begin_execution_lifecycle().unwrap();
        }
        let root = if revoke {
            f.root.clone()
        } else {
            f.root.join("other")
        };
        assert!(original
            .consume_for_launch(
                &f.service,
                &f.session,
                &f.request,
                &root,
                |_| -> Result<()> { panic!("stale original launched") }
            )
            .is_err());
    }
}

#[test]
fn callback_failure_cannot_reconstruct_an_original_from_its_pending_record() {
    let f = Owned::new();
    let original = f.original();
    assert!(original
        .consume_for_launch(
            &f.service,
            &f.session,
            &f.request,
            &f.root,
            |_| -> Result<()> { Err(integrity()) }
        )
        .is_err());
    assert!(matches!(
        f.create(),
        WorkspaceCreationOutcome::Historical(_)
    ));
}

#[test]
fn changed_original_job_body_refuses_even_when_pending_identity_is_unchanged() {
    let f = Owned::new();
    let original = f.original();
    let id = original.view().job_id;
    let mut record = f.service.assignment_workspaces().required(id).unwrap();
    record.capture_revision += 1;
    let raw = rusqlite::Connection::open(&f.database).unwrap();
    raw.pragma_update(None, "key", format!("x'{}'", "13".repeat(32)))
        .unwrap();
    assert_eq!(
        raw.execute(
            "UPDATE projections SET value_json = ?1 WHERE projection_key = ?2",
            rusqlite::params![serde_json::to_string(&record).unwrap(), key(id)]
        )
        .unwrap(),
        1
    );
    drop(raw);
    assert!(f.launch(*original, &Arc::new(AtomicUsize::new(0))).is_err());
}

#[test]
fn changed_active_generation_or_deletion_fence_consumes_original_without_launch() {
    use crate::project_lifecycle::{
        project_lifecycle_key, ProjectLifecycle, ProjectLifecycleState,
    };
    for state in [
        ProjectLifecycleState::Active,
        ProjectLifecycleState::Deleting,
    ] {
        let f = Owned::new();
        let original = f.original();
        let project = original.view().project_id;
        let gate = f.service.store.dispatch_guard().unwrap();
        f.service
            .store
            .commit_with_inventory_with_dispatch(
                &gate,
                &project_lifecycle_key(project),
                0,
                "original-create-lifecycle-change",
                &serde_json::to_value(ProjectLifecycle {
                    schema_version: 1,
                    project_id: project,
                    generation: 1,
                    state,
                })
                .unwrap(),
                &[],
                &[],
                &[],
                &codeswitch_storage::CommitInventory::project(&project.to_string(), 0),
            )
            .unwrap();
        drop(gate);
        assert!(original
            .consume_for_launch(
                &f.service,
                &f.session,
                &f.request,
                &f.root,
                |_| -> Result<()> { panic!("changed lifecycle launched") }
            )
            .is_err());
    }
}
