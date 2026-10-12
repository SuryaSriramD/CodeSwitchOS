use super::*;
use crate::service::projects::{OpenProjectRequest, ProjectOpenOperation};
use codeswitch_storage::Store;
struct Fixture {
    directory: tempfile::TempDir,
    service: Arc<CoordinatorService>,
    core: Arc<CoreSession>,
    selection: PublicationSelection,
}
fn commit(repo: &git2::Repository, root: &std::path::Path, text: &str) -> String {
    std::fs::write(root.join("file.txt"), text).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new("file.txt")).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
    let parent = repo.head().ok().map(|head| head.peel_to_commit().unwrap());
    repo.commit(
        Some("HEAD"),
        &signature,
        &signature,
        "Fixture",
        &tree,
        &parent.iter().collect::<Vec<_>>(),
    )
    .unwrap()
    .to_string()
}
impl Fixture {
    fn new(failed: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let repo = git2::Repository::init(&root).unwrap();
        let base_commit = commit(&repo, &root, "before\n");
        commit(&repo, &root, "after\n");
        let service = Arc::new(CoordinatorService::new(
            Store::open(directory.path().join("state.db"), &[91; 32]).unwrap(),
        ));
        let core = Arc::new(service.begin_execution_lifecycle().unwrap());
        let catalog = service.project_catalog(&core).unwrap();
        let opened = service
            .open_project(
                &core,
                &OpenProjectRequest {
                    command_id: Uuid::new_v4().to_string(),
                    expected_project_id: catalog.selected_project_id,
                    expected_project_revision: catalog.project_revision,
                    expected_catalog_revision: catalog.revision,
                    operation: ProjectOpenOperation::Register {
                        name: "Publication fixture".into(),
                        root_path: root.to_str().unwrap().into(),
                    },
                },
            )
            .unwrap();
        let issue_action =
            broker_journal::test_completed_issue(&service, &core, opened.project_id, failed);
        Self {
            directory,
            service,
            core,
            selection: PublicationSelection {
                project: opened.project_id,
                project_revision: opened.project_revision,
                issue_action,
                working_copy_id: "original".into(),
                base_commit,
                base_branch: "main".into(),
                title: "Address issue 42".into(),
                body: "Reviewed local change".into(),
            },
        }
    }
    fn count(&self) -> u64 {
        let sql = rusqlite::Connection::open(self.directory.path().join("state.db")).unwrap();
        sql.pragma_update(None, "key", format!("x'{}'", "5b".repeat(32)))
            .unwrap();
        sql.query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
            .unwrap()
    }
}
#[test]
fn durable_local_preview_has_exact_issue_and_native_commit_and_cold_read_never_redispatches() {
    let f = Fixture::new(false);
    let before = f.count();
    let mut allocation = NativePublicationAllocation::new(f.selection.clone()).unwrap();
    let original = allocation.original();
    let mut submission = allocation.prepare(&f.service, &f.core).unwrap();
    assert_eq!(f.count(), before);
    let preview = submission.commit().unwrap();
    let after = f.count();
    assert!(after > before);
    assert_eq!(preview.issue_number, 42);
    let manifest = preview.git_data.as_ref().unwrap();
    assert_eq!(
        manifest.commits.last().unwrap().oid,
        preview.snapshot.commit
    );
    assert_eq!(manifest.commits.last().unwrap().tree, preview.snapshot.tree);
    assert_eq!(manifest.base_commit, preview.snapshot.base_commit);
    assert_eq!(manifest.commits[0].author.email, "fixture@example.invalid");
    assert!(preview.snapshot.patch.contains("+after"));
    assert_eq!(preview.head_branch, format!("codeswitch/{original}"));
    assert!(submission.commit().is_err());
    drop(submission);
    assert!(allocation.prepare(&f.service, &f.core).is_err());
    assert_eq!(f.count(), after);
    let restarted = f.service.begin_execution_lifecycle().unwrap();
    let before = f.count();
    let request = super::super::history::HistoryRequest::Publication {
        project: f.selection.project,
        original,
    };
    let recovered = f
        .service
        .publish_external_history(&restarted, &request, |value| value)
        .unwrap();
    let super::super::history::HistoryValue::Publication { preview: recovered } = recovered else {
        panic!("publication expected")
    };
    assert_eq!(*recovered, preview);
    assert_eq!(f.count(), before);
    let gate = f.service.store.dispatch_guard().unwrap();
    assert!(read(&f.service, &gate, Uuid::new_v4(), original).is_err());
    assert!(read(&f.service, &gate, f.selection.project, Uuid::new_v4()).is_err());
    assert_eq!(f.count(), before);
}
#[test]
fn stop_dirty_source_and_error_issue_results_never_write_preview() {
    for reason in 0..3 {
        let f = Fixture::new(reason == 2);
        let before = f.count();
        let mut allocation = NativePublicationAllocation::new(f.selection.clone()).unwrap();
        if reason == 2 {
            assert!(allocation.prepare(&f.service, &f.core).is_err());
        } else {
            let stopped = allocation.stop_flag();
            let mut submission = allocation.prepare(&f.service, &f.core).unwrap();
            if reason == 0 {
                stopped.store(true, Ordering::Release);
            } else {
                std::fs::write(
                    f.directory.path().join("repository/file.txt"),
                    "changed after capture",
                )
                .unwrap();
            }
            assert!(submission.commit().is_err());
        }
        assert_eq!(f.count(), before);
    }
}
#[test]
fn absent_private_original_issue_or_publication_witness_never_returns_saved_preview() {
    for publication in [false, true] {
        let f = Fixture::new(false);
        let mut allocation = NativePublicationAllocation::new(f.selection.clone()).unwrap();
        let mut submission = allocation.prepare(&f.service, &f.core).unwrap();
        let preview = submission.commit().unwrap();
        drop(submission);
        let command = if publication {
            command(preview.original, 1)
        } else {
            format!("external-action:v1:{}:stage:1", f.selection.issue_action)
        };
        use sha2::{Digest, Sha256};
        let private = format!(
            "execution-continuity:footprint:v1:{:x}",
            Sha256::digest(command.as_bytes())
        );
        let sql = rusqlite::Connection::open(f.directory.path().join("state.db")).unwrap();
        sql.pragma_update(None, "key", format!("x'{}'", "5b".repeat(32)))
            .unwrap();
        assert_eq!(
            sql.execute("DELETE FROM commands WHERE command_id=?1", [private])
                .unwrap(),
            1
        );
        let before = f.count();
        let gate = f.service.store.dispatch_guard().unwrap();
        assert!(read(&f.service, &gate, f.selection.project, preview.original).is_err());
        assert_eq!(f.count(), before);
    }
}

#[test]
fn legacy_preview_omits_new_manifest_and_retains_original_digest_bytes() {
    let f = Fixture::new(false);
    let mut allocation = NativePublicationAllocation::new(f.selection.clone()).unwrap();
    let original = allocation.original();
    let mut submission = allocation.prepare(&f.service, &f.core).unwrap();
    // Reconstruct the pre-manifest fixed record fixture only; no authority.
    submission.record.preview.git_data = None;
    submission.record.preview.content_digest = content_digest(&submission.record.preview).unwrap();
    assert!(serde_json::to_value(&submission.record.preview)
        .unwrap()
        .get("gitData")
        .is_none());
    let preview = submission.commit().unwrap();
    drop(submission);
    let gate = f.service.store.dispatch_guard().unwrap();
    let exact = read(&f.service, &gate, f.selection.project, original).unwrap();
    assert_eq!(exact, preview);
    assert!(serde_json::to_value(exact)
        .unwrap()
        .get("gitData")
        .is_none());
}
