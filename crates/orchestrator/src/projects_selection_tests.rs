use super::*;
use codeswitch_storage::Store;
struct Fixture {
    directory: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let service = CoordinatorService::new(
            Store::open(directory.path().join("state.db"), &[76; 32]).unwrap(),
        );
        let session = service.begin_execution_lifecycle().unwrap();
        Self {
            directory,
            service,
            session,
        }
    }
    fn request(&self, name: &str) -> OpenProjectRequest {
        let path = self.directory.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
        let view = self.service.project_catalog(&self.session).unwrap();
        OpenProjectRequest {
            command_id: Uuid::new_v4().to_string(),
            expected_project_id: view.selected_project_id,
            expected_project_revision: view.project_revision,
            expected_catalog_revision: view.revision,
            operation: ProjectOpenOperation::Register {
                name: name.into(),
                root_path: path.to_string_lossy().into(),
            },
        }
    }
    fn owner(&self, request: &OpenProjectRequest, stop: Arc<AtomicBool>) -> NativeProjectSelection {
        self.service
            .prepare_project_selection(&self.session, request, stop, Instant::now() + DEADLINE)
            .unwrap()
    }
    fn finish(&self, owner: &mut NativeProjectSelection) {
        while !owner.complete() {
            self.service
                .advance_project_selection(&self.session, owner)
                .unwrap();
        }
    }
}
#[test]
fn fresh_selection_requires_actual_source_archive_lifecycle_pages() {
    let f = Fixture::new();
    let request = f.request("first");
    assert!(f.service.open_project(&f.session, &request).is_err());
    let mut owner = f.owner(&request, Arc::new(AtomicBool::new(false)));
    assert!(!owner.complete());
    assert!(f
        .service
        .project_open_receipt(&f.session, &request)
        .unwrap()
        .is_none());
    f.finish(&mut owner);
    let Source::Current { current, reads, .. } = &owner.source else {
        panic!()
    };
    assert!(current.progress().complete);
    assert_eq!(reads.len(), 1);
    assert!(reads[0].proven_absent());
    let receipt = f
        .service
        .commit_project_selection(&f.session, &mut owner)
        .unwrap();
    assert!(!receipt.duplicate);
    assert!(
        f.service
            .open_project(&f.session, &request)
            .unwrap()
            .duplicate
    );
}
#[test]
fn lost_fixed_commit_result_recovers_original_without_another_write() {
    let f = Fixture::new();
    let request = f.request("first");
    let mut owner = f.owner(&request, Arc::new(AtomicBool::new(false)));
    f.finish(&mut owner);
    owner.fail_after_commit = true;
    let receipt = f
        .service
        .commit_project_selection(&f.session, &mut owner)
        .unwrap();
    assert!(receipt.duplicate);
    let revision = f.service.project_catalog(&f.session).unwrap().revision;
    assert!(
        f.service
            .commit_project_selection(&f.session, &mut owner)
            .unwrap()
            .duplicate
    );
    assert_eq!(
        f.service.project_catalog(&f.session).unwrap().revision,
        revision
    );
}
#[test]
fn original_recovery_precedes_stopped_expired_owner_checks() {
    let f = Fixture::new();
    let request = f.request("first");
    let saved = f
        .service
        .open_project_fixture(&f.session, &request)
        .unwrap();
    let stop = Arc::new(AtomicBool::new(true));
    let mut owner = f
        .service
        .prepare_project_selection(
            &f.session,
            &request,
            stop,
            Instant::now() - Duration::from_secs(1),
        )
        .unwrap();
    assert!(owner.complete());
    let replay = f
        .service
        .commit_project_selection(&f.session, &mut owner)
        .unwrap();
    assert!(replay.duplicate);
    assert_eq!(saved.project_id, replay.project_id);
}
#[test]
fn stopped_selection_does_not_publish_or_reopen_same_owner() {
    let f = Fixture::new();
    let request = f.request("first");
    let stop = Arc::new(AtomicBool::new(false));
    let mut owner = f.owner(&request, Arc::clone(&stop));
    f.finish(&mut owner);
    stop.store(true, Ordering::Release);
    assert!(f
        .service
        .commit_project_selection(&f.session, &mut owner)
        .is_err());
    assert!(f
        .service
        .project_open_receipt(&f.session, &request)
        .unwrap()
        .is_none());
    // Even an internal caller clearing its signal cannot resurrect the owner.
    stop.store(false, Ordering::Release);
    assert!(f
        .service
        .commit_project_selection(&f.session, &mut owner)
        .is_err());
}
#[test]
fn changed_source_rejects_original_owner_without_rebuilding_it() {
    let f = Fixture::new();
    let request = f.request("first");
    let mut owner = f.owner(&request, Arc::new(AtomicBool::new(false)));
    f.finish(&mut owner);
    f.service
        .store
        .commit(
            "test.selection.unrelated-write",
            0,
            &Uuid::new_v4().to_string(),
            &serde_json::json!({"revision":1}),
            &[],
        )
        .unwrap();
    assert!(f
        .service
        .commit_project_selection(&f.session, &mut owner)
        .is_err());
    assert!(f
        .service
        .commit_project_selection(&f.session, &mut owner)
        .is_err());
    assert!(f
        .service
        .project_open_receipt(&f.session, &request)
        .unwrap()
        .is_none());
}
#[test]
fn actual_lifecycle_deletion_before_selection_publisher_blocks_write() {
    let f = Fixture::new();
    let request = f.request("first");
    let mut owner = f.owner(&request, Arc::new(AtomicBool::new(false)));
    f.finish(&mut owner);
    let Source::Current { reads, .. } = &owner.source else {
        panic!()
    };
    let project = reads[0].project();
    f.service.store.commit_with_inventory(&format!("project.lifecycle.v1.{project}"),0,&Uuid::new_v4().to_string(),&serde_json::json!({"schema_version":1,"project_id":project,"generation":1,"state":"deleting"}),&[],&[],&[],&CommitInventory::project(&project.to_string(),0)).unwrap();
    assert!(f
        .service
        .commit_project_selection(&f.session, &mut owner)
        .is_err());
    assert!(f
        .service
        .project_open_receipt(&f.session, &request)
        .unwrap()
        .is_none());
}

impl Fixture {
    fn finish_target_cohort(&self, owner: &mut NativeProjectSelection) {
        loop {
            if matches!(&owner.source, Source::Current { current, resolved: Some(_), .. }
                if current.progress().complete)
            {
                return;
            }
            self.service
                .advance_project_selection(&self.session, owner)
                .unwrap();
        }
    }
}

#[test]
fn completed_target_cohort_uses_genuine_ready_lifecycle_owner_without_new_deadline() {
    let f = Fixture::new();
    let request = f.request("ready-lifecycle");
    let mut owner = f.owner(&request, Arc::new(AtomicBool::new(false)));
    let deadline = owner.deadline;
    f.finish_target_cohort(&mut owner);
    let Source::Current {
        lifecycles, reads, ..
    } = &owner.source
    else {
        panic!()
    };
    assert!(lifecycles.is_empty());
    assert!(reads.is_empty());
    f.service
        .advance_project_selection(&f.session, &mut owner)
        .unwrap();
    let Source::Current {
        lifecycles, reads, ..
    } = &owner.source
    else {
        panic!()
    };
    assert_eq!(lifecycles.len(), 1);
    assert!(lifecycles[0].progress().complete);
    assert_eq!(lifecycles[0].progress().physical_rows, 0);
    assert!(reads.is_empty());
    assert_eq!(owner.deadline, deadline);
    f.finish(&mut owner);
    assert_eq!(owner.deadline, deadline);
    assert!(f
        .service
        .project_open_receipt(&f.session, &request)
        .unwrap()
        .is_none());
    let receipt = f
        .service
        .commit_project_selection(&f.session, &mut owner)
        .unwrap();
    assert!(!receipt.execution_available);
}

#[test]
fn stopped_upper_selection_cannot_use_successful_lower_cohort_as_a_writer() {
    let f = Fixture::new();
    let request = f.request("stopped-after-cohort");
    let stop = Arc::new(AtomicBool::new(false));
    let mut owner = f.owner(&request, Arc::clone(&stop));
    f.finish_target_cohort(&mut owner);
    let Source::Current { projects, .. } = &owner.source else {
        panic!()
    };
    let project = projects[0];
    stop.store(true, Ordering::Release);
    assert!(f
        .service
        .advance_project_selection(&f.session, &mut owner)
        .is_err());
    stop.store(false, Ordering::Release);
    assert!(f
        .service
        .advance_project_selection(&f.session, &mut owner)
        .is_err());
    assert!(f
        .service
        .commit_project_selection(&f.session, &mut owner)
        .is_err());
    assert!(f
        .service
        .project_open_receipt(&f.session, &request)
        .unwrap()
        .is_none());
    // Valid read-only evidence can survive upper refusal. Only a fresh actual
    // lifecycle owner observes it; it never restores this stopped selection.
    let gate = f.service.store.dispatch_guard().unwrap();
    let lifecycle = f
        .service
        .store
        .prepare_native_project_lifecycle_inspection_with_dispatch(&gate, project)
        .unwrap();
    assert!(lifecycle.progress().complete);
}

#[test]
fn removal_cohort_derives_active_destination_and_rejects_removed_membership() {
    let f = Fixture::new();
    let first = f
        .service
        .open_project_fixture(&f.session, &f.request("first"))
        .unwrap();
    let second = f
        .service
        .open_project_fixture(&f.session, &f.request("second"))
        .unwrap();
    assert_ne!(first.project_id, second.project_id);
    let view = f.service.project_catalog(&f.session).unwrap();
    let request = OpenProjectRequest {
        command_id: Uuid::new_v4().to_string(),
        expected_project_id: view.selected_project_id,
        expected_project_revision: view.project_revision,
        expected_catalog_revision: view.revision,
        operation: ProjectOpenOperation::Remove {
            project_id: first.project_id,
        },
    };
    let mut owner = f.owner(&request, Arc::new(AtomicBool::new(false)));
    f.finish_target_cohort(&mut owner);
    let Source::Current {
        current, projects, ..
    } = &owner.source
    else {
        panic!()
    };
    assert_eq!(
        projects
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>(),
        std::collections::BTreeSet::from([first.project_id, second.project_id])
    );
    {
        let gate = f.service.store.dispatch_guard().unwrap();
        let read = f
            .service
            .store
            .read_native_desktop_selection_inspection_with_dispatch(&gate, current)
            .unwrap();
        assert_eq!(read.destination, Some(second.project_id));
        assert_eq!(
            read.archives.keys().copied().collect::<Vec<_>>(),
            vec![second.project_id]
        );
        for project in [first.project_id, second.project_id] {
            let lifecycle = f
                .service
                .store
                .prepare_native_project_lifecycle_inspection_with_dispatch(&gate, project)
                .unwrap();
            assert!(lifecycle.progress().complete);
        }
    }
    f.finish(&mut owner);
    let receipt = f
        .service
        .commit_project_selection(&f.session, &mut owner)
        .unwrap();
    assert_eq!(receipt.project_id, second.project_id);
    let view = f.service.project_catalog(&f.session).unwrap();
    assert_eq!(view.projects.len(), 1);
    assert_eq!(view.projects[0].id, second.project_id.to_string());
    // Exact lower target validation must reject active, missing and previously
    // removed subjects even though the retained removedProjects entry exists.
    for removed in [second.project_id, Uuid::new_v4(), first.project_id] {
        let gate = f.service.store.dispatch_guard().unwrap();
        let mut lower = f
            .service
            .store
            .prepare_native_desktop_selection_inspection_with_dispatch(&gate)
            .unwrap();
        for _ in 0..2000 {
            if lower.progress().complete {
                break;
            }
            f.service
                .store
                .advance_native_desktop_selection_inspection_with_dispatch(&gate, &mut lower)
                .unwrap();
        }
        assert!(lower.progress().complete);
        assert!(f
            .service
            .store
            .prepare_native_desktop_selection_targets_with_dispatch(
                &gate,
                &mut lower,
                NativeDesktopSelectionTarget::Remove { project: removed },
            )
            .is_err());
        assert!(lower.progress().interrupted);
    }
    assert_eq!(
        f.service.project_catalog(&f.session).unwrap().revision,
        view.revision
    );
}
