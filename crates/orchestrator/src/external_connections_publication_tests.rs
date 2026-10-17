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
            .open_project_fixture(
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
        // Deliberately damage only this fixture's original private witness.
        // Normal Store writes keep foreign keys enabled; the expected result
        // remains refusal with zero replacement commands or redispatch.
        sql.pragma_update(None, "foreign_keys", false).unwrap();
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
    submission.record.preview.rest_plan = None;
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

#[test]
fn frozen_rest_bodies_preserve_native_objects_and_exact_original_draft() {
    use super::super::publication_rest::{self, PublicationRestKind};
    use base64::{engine::general_purpose::STANDARD, Engine};
    let f = Fixture::new(false);
    let mut allocation = NativePublicationAllocation::new(f.selection.clone()).unwrap();
    let submission = allocation.prepare(&f.service, &f.core).unwrap();
    let bundle = submission.capture.materialize_git_data().unwrap();
    let preview = &submission.record.preview;
    let plan = publication_rest::freeze(&bundle, preview).unwrap();
    assert_eq!(preview.rest_plan.as_ref(), Some(plan.manifest()));
    assert_eq!(plan.request_count(), bundle.objects().len() + 2);
    let mut total = 0;
    for (index, object) in bundle.objects().iter().enumerate() {
        let request = plan.request(index).unwrap();
        total += request.body().len();
        let body: Value = serde_json::from_slice(request.body()).unwrap();
        assert!(request.path().starts_with(&format!(
            "/repos/{}/{}/git/",
            preview.owner, preview.repository
        )));
        assert_eq!(request.digest().len(), 64);
        assert!(body.get("token").is_none());
        use codeswitch_workspace::source_control::PublicationGitObject::*;
        match object {
            Blob { oid, bytes } => {
                assert_eq!(request.kind(), PublicationRestKind::Blob);
                assert_eq!(request.expected_oid(), oid);
                assert_eq!(body["encoding"], "base64");
                assert_eq!(
                    STANDARD.decode(body["content"].as_str().unwrap()).unwrap(),
                    *bytes
                );
            }
            Tree { oid, entries } => {
                assert_eq!(request.kind(), PublicationRestKind::Tree);
                assert_eq!(request.expected_oid(), oid);
                assert!(body.get("base_tree").is_none());
                assert_eq!(body["tree"].as_array().unwrap().len(), entries.len());
                for (sent, entry) in body["tree"].as_array().unwrap().iter().zip(entries) {
                    assert_eq!(sent["path"], entry.name);
                    assert_eq!(sent["sha"], entry.oid);
                    assert_eq!(sent["mode"], format!("{:06o}", entry.mode));
                }
            }
            Commit(commit) => {
                assert_eq!(request.kind(), PublicationRestKind::Commit);
                assert_eq!(request.expected_oid(), commit.oid);
                assert_eq!(body["message"], commit.message);
                assert_eq!(body["tree"], commit.tree);
                assert_eq!(body["parents"], serde_json::json!(commit.parents));
                for (key, who) in [("author", &commit.author), ("committer", &commit.committer)] {
                    assert_eq!(body[key]["name"], who.name);
                    assert_eq!(body[key]["email"], who.email);
                    let date =
                        chrono::DateTime::parse_from_rfc3339(body[key]["date"].as_str().unwrap())
                            .unwrap();
                    assert_eq!(date.timestamp(), who.timestamp);
                    assert_eq!(date.offset().local_minus_utc(), who.offset_minutes * 60);
                }
            }
        }
    }
    let branch = plan.request(bundle.objects().len()).unwrap();
    let pr = plan.request(bundle.objects().len() + 1).unwrap();
    let branch_body: Value = serde_json::from_slice(branch.body()).unwrap();
    assert_eq!(
        branch_body,
        serde_json::json!({"ref":format!("refs/heads/{}", preview.head_branch),"sha":preview.snapshot.commit})
    );
    let pr_body: Value = serde_json::from_slice(pr.body()).unwrap();
    assert_eq!(pr_body["draft"], true);
    assert_eq!(pr_body["maintainer_can_modify"], false);
    assert_eq!(pr_body["body"], plan.manifest().draft_body);
    assert!(pr_body.get("issue").is_none());
    assert_eq!(plan.manifest().branch_request_digest, branch.digest());
    assert_eq!(plan.manifest().pull_request_digest, pr.digest());
    assert_eq!(
        plan.manifest().serialized_body_bytes,
        total + branch.body().len() + pr.body().len()
    );
    assert!(plan.request(plan.request_count()).is_err());
    let mut changed = preview.clone();
    changed.head_branch = "unrelated".into();
    assert!(publication_rest::freeze(&bundle, &changed).is_err());
    changed = preview.clone();
    changed.title.push_str(" changed");
    assert!(publication_rest::freeze(&bundle, &changed).is_err());
    changed = preview.clone();
    changed.git_data.as_mut().unwrap().digest = "e".repeat(64);
    assert!(publication_rest::freeze(&bundle, &changed).is_err());
}

#[test]
fn remote_observations_never_turn_missing_or_conflicting_replies_into_retry_permission() {
    use super::super::publication_rest::{self, PublicationRemoteObservation::*};
    let f = Fixture::new(false);
    let mut allocation = NativePublicationAllocation::new(f.selection.clone()).unwrap();
    let submission = allocation.prepare(&f.service, &f.core).unwrap();
    let bundle = submission.capture.materialize_git_data().unwrap();
    let preview = &submission.record.preview;
    let plan = publication_rest::freeze(&bundle, preview).unwrap();
    let branch = plan.request(bundle.objects().len()).unwrap();
    let before = f.count();
    assert_eq!(
        branch.observe_object_or_ref(404, b"{}").unwrap(),
        Unresolved
    );
    assert_eq!(
        branch.observe_object_or_ref(503, b"unavailable").unwrap(),
        Unresolved
    );
    assert_eq!(plan.observe_pull_requests(200, b"[]").unwrap(), Unresolved);
    let reference = serde_json::json!({"ref":format!("refs/heads/{}",preview.head_branch),"object":{"type":"commit","sha":preview.snapshot.commit}});
    let bytes = |v: &Value| serde_json::to_vec(v).unwrap();
    assert_eq!(
        branch
            .observe_object_or_ref(200, &bytes(&reference))
            .unwrap(),
        Branch {
            oid: preview.snapshot.commit.clone()
        }
    );
    for path in ["/ref", "/object/sha", "/object/type"] {
        let mut wrong = reference.clone();
        *wrong.pointer_mut(path).unwrap() = Value::String("wrong".into());
        assert_eq!(
            branch.observe_object_or_ref(200, &bytes(&wrong)).unwrap(),
            Conflict
        );
    }
    let full = format!("{}/{}", preview.owner, preview.repository);
    let row = serde_json::json!({"number":43,"state":"open","draft":true,"title":preview.title,"body":plan.manifest().draft_body,"head":{"ref":preview.head_branch,"sha":preview.snapshot.commit,"repo":{"full_name":full}},"base":{"ref":preview.base_branch,"repo":{"full_name":full}}});
    assert_eq!(
        plan.observe_pull_requests(200, &bytes(&serde_json::json!([row.clone()])))
            .unwrap(),
        PullRequest {
            number: 43,
            closed: false
        }
    );
    assert_eq!(
        plan.observe_created_pull_request(201, &bytes(&row))
            .unwrap(),
        PullRequest {
            number: 43,
            closed: false
        }
    );
    assert_eq!(
        plan.observe_created_pull_request(200, &bytes(&row))
            .unwrap(),
        Unresolved
    );
    for path in [
        "/head/ref",
        "/head/sha",
        "/head/repo/full_name",
        "/base/ref",
        "/base/repo/full_name",
        "/body",
        "/title",
        "/state",
    ] {
        let mut wrong = row.clone();
        *wrong.pointer_mut(path).unwrap() = Value::String("wrong".into());
        assert_eq!(
            plan.observe_pull_requests(200, &bytes(&serde_json::json!([wrong])))
                .unwrap(),
            Conflict
        );
    }
    assert_eq!(
        plan.observe_pull_requests(200, &bytes(&serde_json::json!([row.clone(), row])))
            .unwrap(),
        Conflict
    );
    let object = plan.request(0).unwrap();
    assert_eq!(
        object
            .observe_object_or_ref(
                201,
                &bytes(&serde_json::json!({"sha":object.expected_oid()}))
            )
            .unwrap(),
        Object {
            oid: object.expected_oid().into()
        }
    );
    assert_eq!(
        object
            .observe_object_or_ref(201, &bytes(&serde_json::json!({"sha":"wrong"})))
            .unwrap(),
        Conflict
    );
    assert_eq!(f.count(), before);
}

pub(super) fn workflow_fixture() -> (
    tempfile::TempDir,
    Arc<CoordinatorService>,
    Arc<CoreSession>,
    PublicationPreview,
    codeswitch_workspace::source_control::NativePublicationGitData,
) {
    let f = Fixture::new(false);
    let mut allocation = NativePublicationAllocation::new(f.selection.clone()).unwrap();
    let mut submission = allocation.prepare(&f.service, &f.core).unwrap();
    let bundle = submission.capture.materialize_git_data().unwrap();
    let preview = submission.commit().unwrap();
    drop(submission);
    (f.directory, f.service, f.core, preview, bundle)
}
