use super::*;
use crate::service::projects::{OpenProjectRequest, ProjectOpenOperation};
use std::cell::{Cell, RefCell};

#[path = "project_checks_inventory_tests.rs"]
mod inventory;

thread_local! { static LOST_ACK: Cell<bool> = const {Cell::new(false)}; static ROLLBACK: RefCell<Option<(Uuid,Uuid)>> = const {RefCell::new(None)}; }
pub(super) fn after_commit() -> Result<()> {
    if LOST_ACK.replace(false) {
        Err(Error::Persistence(
            "Synthetic committed acknowledgment loss".into(),
        ))
    } else {
        Ok(())
    }
}
pub(super) fn projection_read(
    store: &Store,
    project: Uuid,
    p: codeswitch_storage::Projection,
) -> Result<codeswitch_storage::Projection> {
    let old = ROLLBACK.with_borrow(|r| *r);
    if let Some((target, command)) = old.filter(|(target, _)| *target == project) {
        let e = store
            .load_command_evidence(&catalog_key(target), &command_key(command))
            .map_err(persist)?
            .unwrap();
        return Ok(codeswitch_storage::Projection {
            revision: e.result.revision,
            value: e.projection,
        });
    }
    Ok(p)
}

struct Fixture {
    dir: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
    project: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let service =
            CoordinatorService::new(Store::open(dir.path().join("checks.db"), &[83; 32]).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let mut f = Self {
            dir,
            service,
            session,
            project: Uuid::nil(),
        };
        f.project = f.register("project");
        f
    }
    fn register(&self, name: &str) -> Uuid {
        let root = self.dir.path().join(name);
        std::fs::create_dir_all(&root).unwrap();
        let c = self.service.project_catalog(&self.session).unwrap();
        self.service
            .open_project_fixture(
                &self.session,
                &OpenProjectRequest {
                    command_id: Uuid::new_v4().to_string(),
                    expected_project_id: c.selected_project_id,
                    expected_project_revision: c.project_revision,
                    expected_catalog_revision: c.revision,
                    operation: ProjectOpenOperation::Register {
                        name: name.into(),
                        root_path: root.to_str().unwrap().into(),
                    },
                },
            )
            .unwrap()
            .project_id
    }
    fn select(&self, project: Uuid) {
        let c = self.service.project_catalog(&self.session).unwrap();
        self.service
            .open_project_fixture(
                &self.session,
                &OpenProjectRequest {
                    command_id: Uuid::new_v4().to_string(),
                    expected_project_id: c.selected_project_id,
                    expected_project_revision: c.project_revision,
                    expected_catalog_revision: c.revision,
                    operation: ProjectOpenOperation::Select {
                        project_id: project,
                    },
                },
            )
            .unwrap();
    }
    fn view(&self) -> ProjectCheckCatalogView {
        let c = self.service.project_catalog(&self.session).unwrap();
        self.service
            .project_check_catalog(
                &self.session,
                &ProjectCheckCatalogRequest {
                    expected_project_id: self.project,
                    expected_project_revision: c.project_revision,
                },
            )
            .unwrap()
    }
    fn request(&self, operation: ProjectCheckOperation) -> ProjectCheckMutationRequest {
        let view = self.view();
        ProjectCheckMutationRequest {
            command_id: Uuid::new_v4(),
            expected_project_id: self.project,
            expected_project_revision: view.project_revision,
            expected_catalog_revision: view.catalog_revision,
            operation,
        }
    }
    fn send(&self, r: &ProjectCheckMutationRequest) -> ProjectCheckReceipt {
        self.service
            .change_project_check_catalog(&self.session, r)
            .unwrap()
    }
    fn propose(&self, id: Uuid, prior: u64) -> ProjectCheckMutationRequest {
        self.request(ProjectCheckOperation::Propose {
            check_id: id,
            expected_definition_revision: prior,
            definition: definition(),
        })
    }
    fn approval(&self, id: Uuid) -> ProjectCheckMutationRequest {
        let v = self.view();
        let h = v.checks.iter().find(|h| h.check_id == id).unwrap();
        self.request(ProjectCheckOperation::Approve {
            check_id: id,
            definition_revision: h.version.revision,
            definition_hash: h.version.hash.clone(),
        })
    }
    fn facts(&self) -> serde_json::Value {
        serde_json::json!({"outbox":self.service.store.pending_outbox(1000).unwrap(),"execution":ExecutionAuthority::new(&self.service.store).snapshot().unwrap()})
    }
}
fn definition() -> CheckDefinition {
    CheckDefinition {
        title: "Unit tests".into(),
        purpose: "Run the project's unit checks".into(),
        kind: CheckKind::Test,
        program: "pnpm".into(),
        args: vec!["test".into(), "".into(), "literal space".into()],
        relative_cwd: ".".into(),
        timeout_ms: 60_000,
        target: CheckTarget::Worker,
        required_environment_names: vec!["CI".into()],
        network: CheckNetwork::Denied,
    }
}

#[test]
fn proposal_exact_approval_and_replacement_are_distinct_inert_facts() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    let before = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    let first = f.send(&f.propose(id, 0));
    assert_eq!(first.status, CheckStatus::Draft);
    assert_eq!(first.authorization_generation, 1);
    assert!(!first.execution_available);
    let v = f.view();
    assert!(v.checks[0].approval.is_none());
    assert_eq!(v.checks[0].version.definition, definition());
    let approved = f.send(&f.approval(id));
    assert_eq!(approved.status, CheckStatus::Approved);
    assert_eq!(approved.authorization_generation, 2);
    let v = f.view();
    let a = v.checks[0].approval.as_ref().unwrap();
    assert_eq!(a.definition_hash, first.definition_hash);
    assert_eq!(a.source, approved.source);
    let next = f.send(&f.propose(id, 1));
    assert_eq!(next.definition_revision, 2);
    assert_ne!(next.definition_hash, first.definition_hash);
    assert_eq!(next.status, CheckStatus::Draft);
    assert!(f.view().checks[0].approval.is_none());
    assert_eq!(
        serde_json::to_value(
            ExecutionAuthority::new(&f.service.store)
                .snapshot()
                .unwrap()
        )
        .unwrap(),
        serde_json::to_value(before).unwrap()
    );
}

#[test]
fn disable_allows_explicit_reapproval_but_revoked_version_never_returns() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    f.send(&f.propose(id, 0));
    let approved = f.send(&f.approval(id));
    let op = |kind| match kind {
        0 => ProjectCheckOperation::Disable {
            check_id: id,
            definition_revision: 1,
            definition_hash: approved.definition_hash.clone(),
        },
        _ => ProjectCheckOperation::Revoke {
            check_id: id,
            definition_revision: 1,
            definition_hash: approved.definition_hash.clone(),
        },
    };
    assert_eq!(f.send(&f.request(op(0))).status, CheckStatus::Disabled);
    assert!(f.view().checks[0].approval.is_none());
    assert_eq!(f.send(&f.approval(id)).status, CheckStatus::Approved);
    assert_eq!(f.send(&f.request(op(1))).status, CheckStatus::Revoked);
    let before = f.facts();
    assert!(f
        .service
        .change_project_check_catalog(&f.session, &f.approval(id))
        .is_err());
    assert_eq!(f.facts(), before);
    f.send(&f.propose(id, 1));
    f.send(&f.approval(id));
    let page = f
        .service
        .project_check_history(
            &f.session,
            &ProjectCheckHistoryRequest {
                project_id: f.project,
                check_id: id,
                before_revision: None,
                limit: 16,
            },
        )
        .unwrap();
    assert_eq!(page.items.len(), 2);
    assert!(!page.items[0].revoked);
    assert!(page.items[1].revoked);
    assert!(page.items[0].current);
    assert!(!page.items[1].current);
}

#[test]
fn only_user_can_authorize_and_hash_revision_or_scope_mismatch_never_commits() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    let request = f.propose(id, 0);
    for actor in [
        Actor::Simulator,
        Actor::Supervisor {
            team_id: Uuid::new_v4().to_string(),
            generation: 1,
        },
    ] {
        assert!(f
            .service
            .execute_project_check(
                &f.session,
                &ProjectCheckCommand {
                    actor,
                    request: request.clone()
                }
            )
            .is_err());
    }
    f.send(&request);
    let mut approval = f.approval(id);
    if let ProjectCheckOperation::Approve {
        definition_hash, ..
    } = &mut approval.operation
    {
        *definition_hash = "f".repeat(64);
    }
    let before = f.facts();
    assert!(f
        .service
        .change_project_check_catalog(&f.session, &approval)
        .is_err());
    assert_eq!(f.facts(), before);
    let mut stale = f.approval(id);
    stale.expected_catalog_revision = 0;
    assert!(f
        .service
        .change_project_check_catalog(&f.session, &stale)
        .is_err());
    let mut foreign = f.approval(id);
    foreign.expected_project_id = Uuid::new_v4();
    assert!(f
        .service
        .change_project_check_catalog(&f.session, &foreign)
        .is_err());
}

#[test]
fn lost_ack_duplicate_and_changed_payload_preserve_original_receipt_without_reapproval() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    let request = f.propose(id, 0);
    LOST_ACK.set(true);
    assert!(f
        .service
        .change_project_check_catalog(&f.session, &request)
        .is_err());
    let before = f.facts();
    let duplicate = f.send(&request);
    assert!(duplicate.duplicate);
    assert_eq!(f.facts(), before);
    let mut changed = request.clone();
    if let ProjectCheckOperation::Propose { definition, .. } = &mut changed.operation {
        definition.title = "Different".into();
    }
    assert!(f
        .service
        .change_project_check_catalog(&f.session, &changed)
        .is_err());
    let approve = f.approval(id);
    f.send(&approve);
    let latest = f.view().checks.remove(0);
    let disable = f.request(ProjectCheckOperation::Disable {
        check_id: id,
        definition_revision: latest.version.revision,
        definition_hash: latest.version.hash,
    });
    f.send(&disable);
    assert_eq!(f.send(&approve).status, CheckStatus::Approved);
    assert_eq!(f.view().checks[0].status, CheckStatus::Disabled);
    assert!(f.view().checks[0].approval.is_none());
}

#[test]
fn off_selected_receipt_reconciles_history_but_mutation_cannot_bypass_selection() {
    let f = Fixture::new();
    let request = f.propose(Uuid::new_v4(), 0);
    let original = f.send(&request);
    let other = f.register("other");
    assert!(f
        .service
        .change_project_check_catalog(&f.session, &request)
        .is_err());
    let before = f.facts();
    let historical = f
        .service
        .project_check_receipt(
            &f.session,
            &ProjectCheckReceiptRequest {
                project_id: f.project,
                command_id: request.command_id,
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(historical.source, original.source);
    assert!(historical.duplicate);
    assert_eq!(f.facts(), before);
    assert_eq!(
        f.service
            .project_catalog(&f.session)
            .unwrap()
            .selected_project_id,
        Some(other)
    );
    assert!(f
        .service
        .project_check_receipt(
            &f.session,
            &ProjectCheckReceiptRequest {
                project_id: other,
                command_id: request.command_id
            }
        )
        .is_err());
    f.select(f.project);
    assert!(f
        .service
        .change_project_check_catalog(&f.session, &request)
        .is_err());
}

#[test]
fn fresh_core_reads_historical_definitions_and_stale_core_cannot_change_or_read() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    f.send(&f.propose(id, 0));
    f.send(&f.approval(id));
    let prior = f.view();
    let request = f.propose(id, 1);
    let next = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .change_project_check_catalog(&f.session, &request)
        .is_err());
    assert!(f
        .service
        .project_check_catalog(
            &f.session,
            &ProjectCheckCatalogRequest {
                expected_project_id: f.project,
                expected_project_revision: prior.project_revision
            }
        )
        .is_err());
    let before = f.facts();
    let historical = f
        .service
        .project_check_catalog(
            &next,
            &ProjectCheckCatalogRequest {
                expected_project_id: f.project,
                expected_project_revision: prior.project_revision,
            },
        )
        .unwrap();
    assert_eq!(historical.checks, prior.checks);
    assert!(!historical.execution_available);
    assert_eq!(f.facts(), before);
}

#[test]
fn intact_older_authenticated_head_cannot_hide_later_disable_or_revoke() {
    for revoke in [false, true] {
        let f = Fixture::new();
        let id = Uuid::new_v4();
        f.send(&f.propose(id, 0));
        let approval = f.approval(id);
        let r = f.send(&approval);
        let op = if revoke {
            ProjectCheckOperation::Revoke {
                check_id: id,
                definition_revision: 1,
                definition_hash: r.definition_hash,
            }
        } else {
            ProjectCheckOperation::Disable {
                check_id: id,
                definition_revision: 1,
                definition_hash: r.definition_hash,
            }
        };
        f.send(&f.request(op));
        ROLLBACK.with_borrow_mut(|r| *r = Some((f.project, approval.command_id)));
        let read = f.service.project_check_catalog(
            &f.session,
            &ProjectCheckCatalogRequest {
                expected_project_id: f.project,
                expected_project_revision: approval.expected_project_revision,
            },
        );
        ROLLBACK.with_borrow_mut(|r| *r = None);
        assert!(read.is_err());
        assert_ne!(f.view().checks[0].status, CheckStatus::Approved);
    }
}

#[test]
fn history_is_bounded_descending_and_a_pinned_cursor_excludes_newer_versions() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    for i in 0..5 {
        f.send(&f.propose(id, i));
    }
    let request = ProjectCheckHistoryRequest {
        project_id: f.project,
        check_id: id,
        before_revision: Some(6),
        limit: 2,
    };
    let first = f
        .service
        .project_check_history(&f.session, &request)
        .unwrap();
    assert_eq!(
        first
            .items
            .iter()
            .map(|v| v.version.revision)
            .collect::<Vec<_>>(),
        [5, 4]
    );
    assert_eq!(first.next_before_revision, Some(4));
    f.send(&f.propose(id, 5));
    let page = f
        .service
        .project_check_history(
            &f.session,
            &ProjectCheckHistoryRequest {
                before_revision: first.next_before_revision,
                ..request.clone()
            },
        )
        .unwrap();
    assert_eq!(
        page.items
            .iter()
            .map(|v| v.version.revision)
            .collect::<Vec<_>>(),
        [3, 2]
    );
    let before = f.facts();
    let pinned = f
        .service
        .project_check_history(&f.session, &request)
        .unwrap();
    assert!(!pinned.items[0].current);
    assert_eq!(f.facts(), before);
    for limit in [0, 17] {
        assert!(f
            .service
            .project_check_history(
                &f.session,
                &ProjectCheckHistoryRequest {
                    limit,
                    ..request.clone()
                }
            )
            .is_err());
    }
}

#[test]
fn definitions_preserve_literal_argv_and_never_touch_program_or_working_directory() {
    let f = Fixture::new();
    let sentinel = f.dir.path().join("should-not-exist");
    let mut d = definition();
    d.program = f
        .dir
        .path()
        .join("absent executable")
        .to_str()
        .unwrap()
        .into();
    d.args = vec![
        "; touch".into(),
        sentinel.to_str().unwrap().into(),
        "".into(),
        "  exact  ".into(),
    ];
    d.relative_cwd = "not created/subdir".into();
    let id = Uuid::new_v4();
    f.send(&f.request(ProjectCheckOperation::Propose {
        check_id: id,
        expected_definition_revision: 0,
        definition: d.clone(),
    }));
    f.send(&f.approval(id));
    assert_eq!(f.view().checks[0].version.definition, d);
    assert!(!sentinel.exists());
    assert!(!f.dir.path().join("project/not created").exists());
    let before = f.facts();
    f.view();
    f.service
        .project_check_history(
            &f.session,
            &ProjectCheckHistoryRequest {
                project_id: f.project,
                check_id: id,
                before_revision: None,
                limit: 16,
            },
        )
        .unwrap();
    assert_eq!(f.facts(), before);
}

#[test]
fn unsafe_or_oversized_definitions_fail_without_persistence() {
    let f = Fixture::new();
    let mut bad = vec![];
    for cwd in ["", "..", "a/../b", "/tmp", "a//b", "a/./b"] {
        let mut d = definition();
        d.relative_cwd = cwd.into();
        bad.push(d);
    }
    let mut d = definition();
    d.required_environment_names = vec!["TOKEN=value".into()];
    bad.push(d);
    let mut d = definition();
    d.required_environment_names = vec!["CI".into(), "CI".into()];
    bad.push(d);
    let mut d = definition();
    d.args = vec!["x".repeat(1024); 64];
    bad.push(d);
    let mut d = definition();
    d.args = vec!["literal\nnewline".into()];
    bad.push(d);
    let before = f.facts();
    for definition in bad {
        let request = f.request(ProjectCheckOperation::Propose {
            check_id: Uuid::new_v4(),
            expected_definition_revision: 0,
            definition,
        });
        assert!(f
            .service
            .change_project_check_catalog(&f.session, &request)
            .is_err());
    }
    assert_eq!(f.facts(), before);
    assert!(f.view().checks.is_empty());
}

#[test]
fn explicit_check_and_version_caps_never_overwrite_prior_approvals() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    for revision in 0..MAX_VERSIONS {
        f.send(&f.propose(id, revision));
    }
    let before = f.facts();
    assert!(f
        .service
        .change_project_check_catalog(&f.session, &f.propose(id, MAX_VERSIONS))
        .is_err());
    assert_eq!(f.facts(), before);
    for _ in 1..MAX_CHECKS {
        f.send(&f.propose(Uuid::new_v4(), 0));
    }
    let before = f.facts();
    assert!(f
        .service
        .change_project_check_catalog(&f.session, &f.propose(Uuid::new_v4(), 0))
        .is_err());
    assert_eq!(f.facts(), before);
    assert_eq!(f.view().checks.len(), MAX_CHECKS);
}

#[test]
fn immutable_definition_projection_tampering_cannot_be_approved() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    f.send(&f.propose(id, 0));
    let approval = f.approval(id);
    let key = definition_key(f.project, id, 1);
    let mut value = f
        .service
        .store
        .load_projection(&key)
        .unwrap()
        .unwrap()
        .value;
    value["definition"]["program"] = serde_json::json!("changed");
    f.service
        .store
        .commit(&key, 1, "synthetic-tamper", &value, &[])
        .unwrap();
    assert!(f
        .service
        .change_project_check_catalog(&f.session, &approval)
        .is_err());
    assert!(f
        .service
        .project_check_catalog(
            &f.session,
            &ProjectCheckCatalogRequest {
                expected_project_id: f.project,
                expected_project_revision: approval.expected_project_revision
            }
        )
        .is_err());
}

#[test]
fn competing_store_approval_and_revocation_commit_only_one_current_revision() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    f.send(&f.propose(id, 0));
    let approve = f.approval(id);
    let mut revoke = approve.clone();
    revoke.command_id = Uuid::new_v4();
    revoke.operation = match revoke.operation {
        ProjectCheckOperation::Approve {
            check_id,
            definition_revision,
            definition_hash,
        } => ProjectCheckOperation::Revoke {
            check_id,
            definition_revision,
            definition_hash,
        },
        _ => unreachable!("fixture constructed an approval"),
    };
    let other =
        CoordinatorService::new(Store::open(f.dir.path().join("checks.db"), &[83; 32]).unwrap());
    let barrier = std::sync::Barrier::new(2);
    let (a, b) = std::thread::scope(|s| {
        let one = s.spawn(|| {
            barrier.wait();
            f.service.change_project_check_catalog(&f.session, &approve)
        });
        let two = s.spawn(|| {
            barrier.wait();
            other.change_project_check_catalog(&f.session, &revoke)
        });
        (one.join().unwrap(), two.join().unwrap())
    });
    assert_ne!(a.is_ok(), b.is_ok());
    let view = f.view();
    assert_eq!(view.catalog_revision, 2);
    assert_eq!(view.checks[0].authorization_generation, 2);
    let expected = if a.is_ok() {
        CheckStatus::Approved
    } else {
        CheckStatus::Revoked
    };
    assert_eq!(view.checks[0].status, expected);
}

#[test]
fn reopen_authenticates_original_sources_and_unknown_receipt_is_read_only() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    let proposal = f.propose(id, 0);
    f.send(&proposal);
    f.send(&f.approval(id));
    let old = f.view();
    let reopened =
        CoordinatorService::new(Store::open(f.dir.path().join("checks.db"), &[83; 32]).unwrap());
    let current = reopened.begin_execution_lifecycle().unwrap();
    let before = serde_json::to_value(reopened.store.pending_outbox(1000).unwrap()).unwrap();
    let view = reopened
        .project_check_catalog(
            &current,
            &ProjectCheckCatalogRequest {
                expected_project_id: f.project,
                expected_project_revision: old.project_revision,
            },
        )
        .unwrap();
    assert_eq!(view.checks, old.checks);
    let saved = reopened
        .project_check_receipt(
            &current,
            &ProjectCheckReceiptRequest {
                project_id: f.project,
                command_id: proposal.command_id,
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(saved.definition_hash, old.checks[0].version.hash);
    assert!(reopened
        .project_check_receipt(
            &current,
            &ProjectCheckReceiptRequest {
                project_id: f.project,
                command_id: Uuid::new_v4()
            }
        )
        .unwrap()
        .is_none());
    assert_eq!(
        serde_json::to_value(reopened.store.pending_outbox(1000).unwrap()).unwrap(),
        before
    );
}
