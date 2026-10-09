use super::*;
use crate::{
    execution::direct_chat::DirectChatWriter,
    project_activity::{ProjectRunInput, RunOutcome},
    Provider,
};
use codeswitch_storage::{
    ordinary_archive::{
        ActiveTurnRecord, ArchiveDomainRecord, ArchiveProvider, CatalogMetadata,
        IndexedConversationRecord, INDEXED_RECORD_FORMAT,
    },
    RequestClaimCommit, RequestClaimInspection, RequestClaimSpec,
};
use serde_json::json;

struct Fixture {
    directory: tempfile::TempDir,
    service: Arc<CoordinatorService>,
    session: CoreSession,
    blobs: Arc<BlobStore>,
    writer: DirectChatWriter,
    run: Arc<ProjectRunHandle>,
    identity: RequestIdentity,
    target: OrdinaryHistoryRequestDomain,
}
impl Fixture {
    fn new(proposal: bool) -> Self {
        let f = super::super::reads::tests::Fixture::new();
        let (_, _, native) = f.activate_empty();
        let gate = f.service.store.dispatch_guard().unwrap();
        let intent = f
            .service
            .store
            .mint_native_archive_conversation_request(&gate, &native, f.project, Uuid::new_v4())
            .unwrap();
        let identity = RequestIdentity {
            request_id: intent.request_id(),
            project_id: f.project,
            conversation_id: intent.conversation_id(),
            turn_id: intent.turn_id(),
            descriptor_digest: "c".repeat(64),
        };
        drop(gate);
        let writer = f
            .service
            .reserve_direct_chat_writer(
                &f.session,
                f.project,
                f.service.snapshot().unwrap().revision,
                identity.turn_id,
            )
            .unwrap();
        let run = f
            .service
            .register_project_run(
                &f.session,
                &writer,
                ProjectRunInput {
                    conversation_id: identity.conversation_id.to_string(),
                    task_id: None,
                    parent_run_id: None,
                    provider: Provider::Codex,
                    objective: "Native domain fixture".into(),
                    depends_on: vec![],
                    parallel_enabled: proposal,
                },
            )
            .unwrap();
        let native_run = f.service.inspect_project_run(&f.session, &run).unwrap();
        let target = if proposal {
            OrdinaryHistoryRequestDomain::ParallelProposal {
                native_request_id: "tool:opaque/suffix".into(),
            }
        } else {
            OrdinaryHistoryRequestDomain::SourceSettlement
        };
        let (kind, id) = target.locator(&identity).unwrap();
        let body = if proposal {
            json!({"digest":"a".repeat(64),"phase":"preparing","children":[{
                "id":"task-a","command_id":Uuid::new_v4().to_string(),"run_id":Uuid::new_v4(),
                "task_id":Uuid::new_v4(),"depends_on":[],"conversation_id":null,"error":null,"accepted":false
            }]})
        } else {
            json!({"scope":"unknown","launched":true,"submitted":true,"failureClass":null,
                "settled":false,"runId":identity.turn_id.to_string(),"workingCopy":native_run.working_copy})
        };
        let gate = f.service.store.dispatch_guard().unwrap();
        let RequestClaimInspection::UnusedAtRoot { revision, .. } = f
            .service
            .store
            .inspect_request_claim(f.project, identity.request_id)
            .unwrap()
        else {
            panic!()
        };
        let spec = RequestClaimSpec {
            epoch: native.epoch(),
            expected_root_revision: revision,
            request_id: identity.request_id,
            project_id: f.project,
            conversation_id: identity.conversation_id,
            turn_id: identity.turn_id,
            descriptor_digest: identity.descriptor_digest.clone(),
            lifecycle_guard: ProjectionGuard {
                key: crate::project_lifecycle::project_lifecycle_key(f.project),
                expected_revision: 0,
            },
        };
        let original = ProtectedRequestRecord {
            format: 1,
            identity: identity.clone(),
            provenance: RequestProvenance::Live,
            publication_digest: None,
        };
        // Explicit test seeding via the storage primitive. Production native
        // domain wrapper can only update an authenticated existing domain.
        let changes = vec![
            ArchiveRecordChange::Conversation {
                expected_revision: 0,
                record: IndexedConversationRecord {
                    format: INDEXED_RECORD_FORMAT,
                    project_id: f.project,
                    conversation_id: identity.conversation_id,
                    body: f.blobs.put(br#"{"title":"native domain"}"#).unwrap(),
                    catalog: CatalogMetadata {
                        title: "native domain".into(),
                        provider: ArchiveProvider::Codex,
                        updated_at: 1,
                        phase: None,
                        needs_attention: false,
                    },
                    last_turn_ordinal: 1,
                    first_turn: Some(identity.clone()),
                    closed_through_ordinal: 0,
                    redaction_generation: 1,
                },
            },
            ArchiveRecordChange::Turn {
                expected_revision: 0,
                record: IndexedTurnRecord {
                    format: INDEXED_RECORD_FORMAT,
                    identity: identity.clone(),
                    body: f.blobs.put(br#"{"prompt":"native domain"}"#).unwrap(),
                    ordinal: 1,
                    closed: false,
                },
            },
            ArchiveRecordChange::ActiveTurn {
                expected_revision: 0,
                record: ActiveTurnRecord {
                    format: INDEXED_RECORD_FORMAT,
                    project_id: f.project,
                    conversation_id: identity.conversation_id,
                    identity: Some(identity.clone()),
                },
            },
            ArchiveRecordChange::Domain {
                expected_revision: 0,
                record: ArchiveDomainRecord {
                    format: INDEXED_RECORD_FORMAT,
                    kind,
                    project_id: f.project,
                    id,
                    body: f.blobs.put(&serde_json::to_vec(&body).unwrap()).unwrap(),
                    legacy_source: None,
                },
            },
        ];
        assert!(matches!(
            f.service
                .store
                .publish_prepared_archive_request(
                    &gate,
                    &f.blobs,
                    intent,
                    &spec,
                    &original,
                    &changes,
                    &[]
                )
                .unwrap(),
            RequestClaimCommit::Fresh { .. }
        ));
        drop(gate);
        Self {
            directory: f.dir,
            service: Arc::new(f.service),
            session: f.session,
            blobs: Arc::new(f.blobs),
            writer,
            run: Arc::new(run),
            identity,
            target,
        }
    }
    fn prepare(
        &self,
        change: impl FnOnce(&mut Value),
    ) -> Result<PreparedOrdinaryHistoryDomainUpdate> {
        self.service.prepare_ordinary_history_domain_update(
            &self.session,
            &self.blobs,
            &self.run,
            &self.identity,
            self.target.clone(),
            |source| {
                let mut body: Value = serde_json::from_slice(&source.domain.body).unwrap();
                change(&mut body);
                Ok(serde_json::to_vec(&body).unwrap())
            },
        )
    }
    fn publish(
        &self,
        prepared: &PreparedOrdinaryHistoryDomainUpdate,
    ) -> Result<ArchivePublicationReceipt> {
        self.service
            .publish_ordinary_history_domain_update(&self.session, &self.blobs, prepared)
    }
    fn corrupt(&self, sql: &str) {
        let c = rusqlite::Connection::open(self.directory.path().join("store.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", "8b".repeat(32)))
            .unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        c.execute_batch(sql).unwrap();
    }
}

#[test]
fn original_domain_retry_recovers_receipt_after_current_content_loss() {
    let f = Fixture::new(false);
    let prepared = f.prepare(|v| v["settled"] = json!(true)).unwrap();
    let first = f.publish(&prepared).unwrap();
    assert_eq!(first.publication_id, prepared.publication_id());
    let before = f
        .service
        .store
        .latest_command_id(&prepared.source.domain.record.key())
        .unwrap();
    f.corrupt(&format!(
        "DELETE FROM projections WHERE projection_key IN ('{}','{}')",
        prepared.source.domain.record.key(),
        f.identity.turn_key()
    ));
    let retried = f.publish(&prepared).unwrap();
    assert!(retried.receipt.duplicate);
    let mut expected = first;
    expected.receipt.duplicate = true;
    assert_eq!(expected, retried);
    assert_eq!(
        before,
        f.service
            .store
            .latest_command_id(&prepared.source.domain.record.key())
            .unwrap()
    );
    assert!(f.prepare(|_| {}).is_err());
    let gate = f.service.store.dispatch_guard().unwrap();
    let active = required(
        f.service
            .store
            .read_archive_active_turn(&gate, f.identity.project_id, f.identity.conversation_id)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(active.record.identity, Some(f.identity));
}
#[test]
fn changed_domain_baseline_refuses_original_uncommitted_recipe() {
    let f = Fixture::new(false);
    let stale = f
        .prepare(|v| v["scope"] = json!("processGroupOnly"))
        .unwrap();
    let winner = f.prepare(|v| v["settled"] = json!(true)).unwrap();
    f.publish(&winner).unwrap();
    assert!(f.publish(&stale).is_err());
    let gate = f.service.store.dispatch_guard().unwrap();
    assert!(f
        .service
        .store
        .read_archive_update_receipt(
            &gate,
            stale.publication,
            f.identity.request_id,
            f.identity.project_id,
            &stale.changes,
            &stale.guards
        )
        .unwrap()
        .is_none());
}
#[test]
fn missing_existing_domain_never_runs_builder_or_creates_another_original() {
    let f = Fixture::new(true);
    let target = OrdinaryHistoryRequestDomain::ParallelProposal {
        native_request_id: "another:opaque".into(),
    };
    assert!(f
        .service
        .prepare_ordinary_history_domain_update(
            &f.session,
            &f.blobs,
            &f.run,
            &f.identity,
            target,
            |_| panic!("missing is not a create baseline")
        )
        .is_err());
    let original = f.prepare(|_| {}).unwrap();
    f.corrupt(&format!(
        "DELETE FROM projections WHERE projection_key='{}'",
        original.source.domain.record.key()
    ));
    assert!(f.prepare(|_| panic!("lost original is not new")).is_err());
}
#[test]
fn original_native_handle_and_live_core_are_required_even_for_receipt_retry() {
    let f = Fixture::new(false);
    let prepared = f.prepare(|_| {}).unwrap();
    let other = Fixture::new(false);
    assert!(f
        .service
        .prepare_ordinary_history_domain_update(
            &f.session,
            &f.blobs,
            &other.run,
            &f.identity,
            f.target.clone(),
            |_| panic!()
        )
        .is_err());
    assert!(other
        .service
        .publish_ordinary_history_domain_update(&other.session, &other.blobs, &prepared)
        .is_err());
    assert!(f
        .service
        .publish_ordinary_history_domain_update(&f.session, &other.blobs, &prepared)
        .is_err());
    f.publish(&prepared).unwrap();
    let current = f.service.begin_execution_lifecycle().unwrap();
    assert!(f.publish(&prepared).is_err());
    assert!(f
        .service
        .publish_ordinary_history_domain_update(&current, &f.blobs, &prepared)
        .is_err());
}
#[test]
fn finished_native_run_can_save_observation_without_clearing_active_identity() {
    let f = Fixture::new(false);
    let prepared = f.prepare(|v| v["settled"] = json!(true)).unwrap();
    f.service
        .finish_project_run(
            &f.session,
            &f.run,
            RunOutcome::Completed,
            "Observation retained",
        )
        .unwrap();
    f.service
        .finish_direct_chat_writer(&f.session, &f.writer, true)
        .unwrap();
    f.publish(&prepared).unwrap();
    let gate = f.service.store.dispatch_guard().unwrap();
    let active = required(
        f.service
            .store
            .read_archive_active_turn(&gate, f.identity.project_id, f.identity.conversation_id)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(active.record.identity, Some(f.identity));
}
#[test]
fn proposal_child_originals_are_immutable_and_acceptance_is_monotone() {
    let f = Fixture::new(true);
    for key in [
        "digest",
        "id",
        "command_id",
        "run_id",
        "task_id",
        "depends_on",
    ] {
        assert!(f
            .prepare(|v| if key == "digest" {
                v[key] = json!("b".repeat(64));
            } else {
                v["children"][0][key] = json!("substituted");
            })
            .is_err());
    }
    let accepted = f
        .prepare(|v| {
            v["children"][0]["accepted"] = json!(true);
            v["children"][0]["conversation_id"] = json!(Uuid::new_v4().to_string());
        })
        .unwrap();
    f.publish(&accepted).unwrap();
    assert!(f
        .prepare(|v| v["children"][0]["accepted"] = json!(false))
        .is_err());
    assert!(f
        .prepare(|v| v["children"][0]["conversation_id"] = json!(Uuid::new_v4().to_string()))
        .is_err());
    let recorded = f.prepare(|v| v["phase"] = json!("recorded")).unwrap();
    f.publish(&recorded).unwrap();
    assert!(f
        .prepare(|v| v["children"][0]["error"] = json!("changed original result"))
        .is_err());
    f.publish(&f.prepare(|_| {}).unwrap()).unwrap();
}
#[test]
fn settlement_copy_and_run_cannot_be_substituted() {
    let f = Fixture::new(false);
    assert!(f
        .prepare(|v| v["runId"] = json!(Uuid::new_v4().to_string()))
        .is_err());
    assert!(f
        .prepare(|v| v["workingCopy"]["rootGeneration"] = json!("another generation"))
        .is_err());
    assert!(f
        .prepare(|v| v["workingCopy"]["projectId"] = json!(Uuid::new_v4()))
        .is_err());
}
#[test]
fn proposal_locator_preserves_whole_opaque_native_suffix_and_scope() {
    let identity = RequestIdentity {
        request_id: Uuid::new_v4(),
        project_id: Uuid::new_v4(),
        conversation_id: Uuid::new_v4(),
        turn_id: Uuid::new_v4(),
        descriptor_digest: "d".repeat(64),
    };
    let mut ids = BTreeSet::new();
    for suffix in ["id", "id:1", " id", "id ", "ID", "tool/opaque:with:colons"] {
        let target = OrdinaryHistoryRequestDomain::ParallelProposal {
            native_request_id: suffix.into(),
        };
        let (_, id) = target.locator(&identity).unwrap();
        assert_eq!(
            id,
            legacy_proposal_domain_id(
                identity.project_id,
                &format!("{}:{suffix}", identity.turn_id)
            )
            .unwrap()
        );
        assert!(ids.insert(id));
        let mut other = identity.clone();
        other.project_id = Uuid::new_v4();
        assert_ne!(id, target.locator(&other).unwrap().1);
        other = identity.clone();
        other.turn_id = Uuid::new_v4();
        assert_ne!(id, target.locator(&other).unwrap().1);
    }
    for suffix in [String::new(), "x".repeat(257)] {
        assert!(OrdinaryHistoryRequestDomain::ParallelProposal {
            native_request_id: suffix
        }
        .locator(&identity)
        .is_err());
    }
}
#[test]
fn body_budget_and_non_object_payloads_refuse_before_preparing_recipe() {
    let f = Fixture::new(false);
    for body in [
        b"null".to_vec(),
        b"[]".to_vec(),
        Vec::new(),
        vec![b' '; MAX_DOMAIN_BYTES + 1],
    ] {
        assert!(f
            .service
            .prepare_ordinary_history_domain_update(
                &f.session,
                &f.blobs,
                &f.run,
                &f.identity,
                f.target.clone(),
                |_| Ok(body)
            )
            .is_err());
    }
}

#[test]
fn mutable_native_registry_tamper_cannot_supply_a_run_association() {
    let f = Fixture::new(false);
    let prepared = f.prepare(|_| {}).unwrap();
    let mut registry = f
        .service
        .store
        .load_projection("project.activity.registry.v1")
        .unwrap()
        .unwrap()
        .value;
    registry["runs"][f.identity.turn_id.to_string()]["latestProgress"] =
        json!("syntactically valid forged progress");
    let json = serde_json::to_string(&registry)
        .unwrap()
        .replace('\'', "''");
    f.corrupt(&format!("UPDATE projections SET value_json='{json}' WHERE projection_key='project.activity.registry.v1'"));
    // The old mutable reader still decodes the same owner. The authenticated
    // anchor, rather than a JSON/schema or identity mismatch, must refuse it.
    assert!(f.service.inspect_project_run(&f.session, &f.run).is_ok());
    assert!(f
        .prepare(|_| panic!("unauthenticated native row cannot build content"))
        .is_err());
    assert!(f.publish(&prepared).is_err());
}

#[test]
fn later_authenticated_registry_cannot_rewrite_original_native_copy() {
    let f = Fixture::new(true);
    let mut registry = f
        .service
        .store
        .load_projection("project.activity.registry.v1")
        .unwrap()
        .unwrap()
        .value;
    registry["runs"][f.identity.turn_id.to_string()]["workingCopy"]["rootGeneration"] =
        json!("forged earlier generation");
    let json = serde_json::to_string(&registry)
        .unwrap()
        .replace('\'', "''");
    f.corrupt(&format!("UPDATE projections SET value_json='{json}' WHERE projection_key='project.activity.registry.v1'"));
    // This native bookkeeping write incorporates a valid but corrupted mutable
    // association. Its fresh authenticated aggregate is not original provenance.
    f.service
        .finish_project_run(
            &f.session,
            &f.run,
            RunOutcome::Completed,
            "Later observation",
        )
        .unwrap();
    let gate = f.service.store.dispatch_guard().unwrap();
    crate::project_activity::historical::current(&f.service.store, &gate).unwrap();
    drop(gate);
    assert!(f
        .prepare(|_| panic!("later aggregate cannot replace original copy binding"))
        .is_err());
}

#[path = "ordinary_history_domain_blob_intent_tests.rs"]
mod blob_intent_tests;
