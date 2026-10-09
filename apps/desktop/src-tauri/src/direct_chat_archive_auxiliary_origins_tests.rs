use super::*;
use codeswitch_storage::ordinary_archive::{ArchiveDomainRecord, INDEXED_RECORD_FORMAT};
use serde_json::json;
fn policy(id: Uuid) -> Value {
    json!({"policy":{"enabled":false,"revision":1,"maxAutomaticAttempts":1},"receipts":{(id.to_string()):{"enabled":false,"expectedRevision":0,"result":{"enabled":false,"revision":1,"maxAutomaticAttempts":1}}}})
}
fn handoff(project: Uuid, id: Uuid) -> Value {
    let content = r#"{"schemaVersion":2,"original":"retained checkpoint"}"#;
    json!({"id":id,"projectId":project,"sourceId":Uuid::new_v4(),"sourceProvider":"codex","sourceUpdatedAt":1,"sourceDigest":"a".repeat(64),"targetProvider":"claude",
        "binding":{"projectId":project,"workingCopyId":"original","rootGeneration":"retained-generation"},"snapshot":{"hash":"b".repeat(64),"size":7},"repositoryId":"original-repository","stateToken":"original-state",
        "content":content,"digest":format!("{:x}",Sha256::digest(content.as_bytes())),"omittedTurns":0,"verification":{"state":"required","reason":null,"commandId":null},"omissions":[],"blockedReasons":[],"denials":{"commands":false,"fileWrites":false},"sourceSettlement":null,"targetIdentity":null,"verificationOwnerSettled":true,"commands":{},"activatedConversation":null})
}
fn check(project: Uuid, kind: ArchiveDomainKind, id: Uuid, values: &[Value]) -> Result<()> {
    let records = values
        .iter()
        .map(|value| {
            let body = bytes(value).unwrap();
            (
                ArchiveDomainRecord {
                    format: INDEXED_RECORD_FORMAT,
                    project_id: project,
                    kind,
                    id,
                    body: codeswitch_storage::BlobRef {
                        hash: format!("{:x}", Sha256::digest(&body)),
                        size: body.len() as u64,
                    },
                    legacy_source: None,
                },
                body,
            )
        })
        .collect::<Vec<_>>();
    validate_versions(
        project,
        kind,
        id,
        records.iter().map(|(r, b)| (r, b.as_slice())),
    )
}
#[test]
fn exact_actual_policy_dto_and_complete_handoff_transition_remain_historical() {
    let project = Uuid::new_v4();
    check(
        project,
        ArchiveDomainKind::FailoverPolicy,
        project,
        &[policy(Uuid::new_v4())],
    )
    .unwrap();
    let id = Uuid::new_v4();
    let first = handoff(project, id);
    let mut last = first.clone();
    let command = Uuid::new_v4();
    last["commands"] = json!({(command.to_string()):"verify"});
    last["verification"] = json!({"state":"verified","reason":null,"commandId":command});
    check(project, ArchiveDomainKind::Handoff, id, &[first, last]).unwrap();
}
#[test]
fn later_handoff_cannot_change_original_private_source_binding() {
    for field in [
        "sourceId",
        "sourceDigest",
        "binding",
        "snapshot",
        "content",
        "sourceSettlement",
    ] {
        let project = Uuid::new_v4();
        let id = Uuid::new_v4();
        let first = handoff(project, id);
        let mut last = first.clone();
        last[field] = json!("changed");
        assert!(
            check(project, ArchiveDomainKind::Handoff, id, &[first, last]).is_err(),
            "{field}"
        );
    }
}
#[test]
fn removed_or_reassigned_command_and_policy_receipt_refuse() {
    let project = Uuid::new_v4();
    let id = Uuid::new_v4();
    let mut first = handoff(project, id);
    let command = Uuid::new_v4();
    first["commands"] = json!({(command.to_string()):"cancel"});
    let mut last = first.clone();
    last["commands"] = json!({});
    assert!(check(project, ArchiveDomainKind::Handoff, id, &[first, last]).is_err());
    let first = policy(command);
    let mut last = first.clone();
    last["receipts"][command.to_string()]["enabled"] = json!(true);
    assert!(check(
        project,
        ArchiveDomainKind::FailoverPolicy,
        project,
        &[first, last]
    )
    .is_err());
}
#[test]
fn handoff_body_digest_and_foreign_project_are_not_repaired_from_saved_success() {
    let project = Uuid::new_v4();
    let id = Uuid::new_v4();
    let mut value = handoff(project, id);
    value["verificationOwnerSettled"] = json!(true);
    value["digest"] = json!("c".repeat(64));
    assert!(check(project, ArchiveDomainKind::Handoff, id, &[value]).is_err());
    let mut value = handoff(project, id);
    value["projectId"] = json!(Uuid::new_v4());
    assert!(check(project, ArchiveDomainKind::Handoff, id, &[value]).is_err());
}
#[test]
fn unknown_fields_and_non_auxiliary_kind_are_never_backfilled() {
    let project = Uuid::new_v4();
    let mut value = policy(Uuid::new_v4());
    value["approvedForExecution"] = json!(true);
    assert!(check(
        project,
        ArchiveDomainKind::FailoverPolicy,
        project,
        &[value]
    )
    .is_err());
    assert!(check(
        project,
        ArchiveDomainKind::SourceSettlement,
        project,
        &[json!({})]
    )
    .is_err());
}

struct Joined {
    _native: crate::native_activity::resources::tests::Fixture,
    activity: Arc<crate::native_activity::NativeActivity>,
    _project_root: tempfile::TempDir,
    backend: Backend,
    store: codeswitch_storage::Store,
    project: Uuid,
    kind: ArchiveDomainKind,
    domain: Uuid,
}
impl Joined {
    fn new() -> Self {
        Self::with_handoff(false)
    }
    fn with_handoff(is_handoff: bool) -> Self {
        use codeswitch_orchestrator::{Actor, Command, Operation};
        use codeswitch_storage::ordinary_archive::{
            ArchiveMappedBodyItem, ArchiveMigrationItemKind, SourceNamespace,
        };
        let native = crate::native_activity::resources::tests::Fixture::new();
        let project_root = tempfile::tempdir().unwrap();
        let project: Uuid = native
            .service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Historical auxiliary witness".into(),
                    root_path: project_root
                        .path()
                        .canonicalize()
                        .unwrap()
                        .to_string_lossy()
                        .into(),
                },
            })
            .unwrap()
            .project
            .unwrap()
            .id
            .parse()
            .unwrap();
        let runtime = native.runtime();
        let root = runtime.lock().unwrap().application_directory.clone();
        let store = codeswitch_storage::Store::open(root.join("state.db"), &[71; 32]).unwrap();
        let domain = if is_handoff { Uuid::new_v4() } else { project };
        let kind = if is_handoff {
            ArchiveDomainKind::Handoff
        } else {
            ArchiveDomainKind::FailoverPolicy
        };
        let values = if is_handoff {
            let first = handoff(project, domain);
            let mut last = first.clone();
            last["commands"] = json!({(Uuid::new_v4().to_string()):"cancel"});
            last["verification"] = json!({"state":"cancelled","reason":null,"commandId":null});
            vec![first, last]
        } else {
            vec![policy(Uuid::new_v4())]
        };
        for (revision, body) in values.into_iter().enumerate() {
            let source = if is_handoff {
                json!({"conversations":[],"handoffs":{(domain.to_string()):body}})
            } else {
                json!({"conversations":[],"failoverPolicies":{(project.to_string()):body}})
            };
            store
                .commit(
                    SourceNamespace::Journal.key(),
                    revision as u64,
                    &format!("original-aux-journal:{revision}"),
                    &source,
                    &[],
                )
                .unwrap();
        }
        let gate = store.dispatch_guard().unwrap();
        store
            .begin_archive_migration(&gate, &"a".repeat(64), 0)
            .unwrap();
        while !store
            .archive_identity_migration_progress(&gate)
            .unwrap()
            .identity_scan_complete
        {
            store.step_archive_migration_identities(&gate).unwrap();
        }
        while let Some(handle) = store.prepare_next_archive_body_item(&gate).unwrap() {
            let ArchiveMigrationItemKind::Domain {
                kind,
                project_id: Some(project_id),
                record_id: Some(id),
                ..
            } = handle.item().kind()
            else {
                panic!("policy only")
            };
            store
                .publish_archive_body_item(
                    &gate,
                    &native.blobs,
                    &handle,
                    &ArchiveMappedBodyItem::Domain(Box::new(ArchiveDomainRecord {
                        format: INDEXED_RECORD_FORMAT,
                        project_id: *project_id,
                        kind: *kind,
                        id: *id,
                        body: native
                            .blobs
                            .put(handle.item().canonical_body().unwrap())
                            .unwrap(),
                        legacy_source: None,
                    })),
                )
                .unwrap();
        }
        drop(gate);
        let backend = Backend {
            service: Arc::clone(&native.service),
            session: Arc::clone(&native.session),
            blobs: Arc::clone(&native.blobs),
            workspace_root: root.join("workspaces"),
            _application_lock: native.lease.try_clone().unwrap(),
        };
        Self {
            _native: native,
            activity: crate::native_activity::NativeActivity::new(),
            _project_root: project_root,
            backend,
            store,
            project,
            kind,
            domain,
        }
    }
    fn prepare(&self) -> AuxiliaryBackfill {
        AuxiliaryBackfill::prepare(&self.backend, self.project, self.kind, self.domain).unwrap()
    }
}
#[test]
fn genuine_desktop_dto_native_custody_and_storage_publish_retry_remove_forced_blocker() {
    let f = Joined::new();
    let original = f
        .store
        .load_projection("execution.authority.v1")
        .unwrap()
        .unwrap();
    let owner = f.prepare();
    let first = owner.publish().unwrap();
    let retry = owner.publish().unwrap();
    assert!(!first.receipt.duplicate);
    assert!(retry.receipt.duplicate);
    assert_eq!(first.receipt.revision, retry.receipt.revision);
    let gate = f.store.dispatch_guard().unwrap();
    let census = f
        .store
        .observe_archive_domain_origins(&gate, &f.backend.blobs)
        .unwrap();
    assert!(
        census.blockers().is_empty(),
        "accounting blockers (first eight): {:?}",
        census.blockers().iter().take(8).collect::<Vec<_>>()
    );
    assert_eq!(
        f.store
            .load_projection("execution.authority.v1")
            .unwrap()
            .unwrap(),
        original
    );
    assert!(f
        .store
        .read_archive_activation_with_dispatch(&gate)
        .unwrap()
        .is_none());
}
#[test]
fn core_replacement_refuses_even_original_receipt_retry_without_recreating_custody() {
    let f = Joined::new();
    let owner = f.prepare();
    owner.publish().unwrap();
    f.backend.service.begin_execution_lifecycle().unwrap();
    assert!(owner.publish().is_err());
}
#[test]
fn distinct_blob_owner_cannot_substitute_same_directory_key_on_publish() {
    let f = Joined::new();
    let owner = f.prepare();
    let dir = tempfile::tempdir().unwrap();
    let other = codeswitch_storage::BlobStore::open(dir.path(), &[71; 32]).unwrap();
    assert!(f
        .backend
        .service
        .publish_ordinary_history_auxiliary_backfill(&f.backend.session, &other, &owner.prepared)
        .is_err());
}

#[test]
fn genuine_handoff_preview_and_cancel_command_are_accounted_without_native_verification() {
    let f = Joined::with_handoff(true);
    let owner = f.prepare();
    let first = owner.publish().unwrap();
    assert_eq!(first.command_count, 1);
    assert_eq!(first.kind, ArchiveDomainKind::Handoff);
    assert_eq!(first.domain_id, f.domain);
    let original = f
        .backend
        .service
        .ordinary_history_auxiliary_origin_receipt(&f.backend.session, f.project, f.kind, f.domain)
        .unwrap();
    assert!(original.receipt.duplicate);
    assert_eq!(
        first.original_publication_id,
        original.original_publication_id
    );
    let gate = f.store.dispatch_guard().unwrap();
    let census = f
        .store
        .observe_archive_domain_origins(&gate, &f.backend.blobs)
        .unwrap();
    assert!(
        census.blockers().is_empty(),
        "accounting blockers (first eight): {:?}",
        census.blockers().iter().take(8).collect::<Vec<_>>()
    );
    assert!(f
        .store
        .read_archive_activation_with_dispatch(&gate)
        .unwrap()
        .is_none());
}

impl Joined {
    fn original_native_activity(&self) {
        // Real retained native reservation + original project-run registration.
        // It remains held: historical coverage never means native settlement.
        let writer = self
            .backend
            .service
            .reserve_direct_chat_writer(
                &self.backend.session,
                self.project,
                self.backend.service.snapshot().unwrap().revision,
                Uuid::new_v4(),
            )
            .unwrap();
        self.backend
            .service
            .register_project_run(
                &self.backend.session,
                &writer,
                codeswitch_orchestrator::project_activity::ProjectRunInput {
                    conversation_id: Uuid::new_v4().to_string(),
                    task_id: None,
                    parent_run_id: None,
                    provider: codeswitch_orchestrator::Provider::Codex,
                    objective: "Auxiliary driver original native observation".into(),
                    depends_on: vec![],
                    parallel_enabled: false,
                },
            )
            .unwrap();
    }
    fn driver(&self) -> super::super::domain_backfill::driver::OriginBackfillDriver {
        super::super::domain_backfill::driver::OriginBackfillDriver::open(
            &self.backend,
            &self.activity,
            self.project,
        )
        .unwrap()
    }
}
#[test]
fn actual_desktop_driver_witnesses_auxiliary_once_and_resumes_from_original_receipt() {
    use codeswitch_storage::ordinary_archive::ArchiveDomainBackfillPhase;
    let f = Joined::with_handoff(true);
    f.original_native_activity();
    let before = f.store.load_projection("execution.authority.v1").unwrap();
    let mut driver = f.driver();
    let epoch = driver.progress().epoch;
    let first = driver.step().unwrap();
    assert!(first.receipt.is_none());
    assert!(!first.auxiliary_receipt.unwrap().receipt.duplicate);
    assert_eq!(
        first.progress.phase,
        ArchiveDomainBackfillPhase::CompleteHistoricalCoverage,
        "accounting blockers (first eight): {:?}",
        {
            let gate = f.store.dispatch_guard().unwrap();
            let census = f
                .store
                .observe_archive_domain_origins(&gate, &f.backend.blobs)
                .unwrap();
            census
                .blockers()
                .iter()
                .take(8)
                .cloned()
                .collect::<Vec<_>>()
        }
    );
    assert_eq!(
        f.store.load_projection("execution.authority.v1").unwrap(),
        before
    );
    // A new app-instance census can recover historical receipts; it cannot
    // recreate the old live ticket. Same-app reminting is separately refused.
    let reopened_activity = crate::native_activity::NativeActivity::new();
    let mut resumed = super::super::domain_backfill::driver::OriginBackfillDriver::open(
        &f.backend,
        &reopened_activity,
        f.project,
    )
    .unwrap();
    assert_eq!(resumed.progress().epoch, epoch);
    assert!(
        resumed
            .step()
            .unwrap()
            .auxiliary_receipt
            .unwrap()
            .receipt
            .duplicate
    );
    assert_eq!(
        f.store.load_projection("execution.authority.v1").unwrap(),
        before
    );
}
#[test]
fn actual_auxiliary_driver_keeps_original_core_and_never_adopts_a_restart() {
    let f = Joined::new();
    f.original_native_activity();
    let mut driver = f.driver();
    f.backend.service.begin_execution_lifecycle().unwrap();
    assert!(driver.step().is_err());
    assert_eq!(driver.progress().visited_records, 0);
}
#[test]
fn actual_auxiliary_driver_interrupts_on_unrelated_original_store_write() {
    use codeswitch_storage::ordinary_archive::ArchiveDomainBackfillPhase;
    let f = Joined::new();
    f.original_native_activity();
    let mut driver = f.driver();
    f.store
        .commit(
            "unrelated.aux-desktop-driver",
            0,
            "unrelated-aux-desktop-driver",
            &json!({"changed":true}),
            &[],
        )
        .unwrap();
    assert!(driver.step().is_err());
    assert_eq!(
        driver.progress().phase,
        ArchiveDomainBackfillPhase::Interrupted
    );
    assert_eq!(driver.progress().visited_records, 0);
}

#[test]
fn closed_app_collection_refuses_real_backfill_before_census_or_publication() {
    let f = Joined::with_handoff(true);
    f.original_native_activity();
    let capture = f.activity.collect().unwrap();
    let before = f.store.load_projection("execution.authority.v1").unwrap();
    assert!(
        super::super::domain_backfill::driver::OriginBackfillDriver::open(
            &f.backend,
            &f.activity,
            f.project,
        )
        .is_err()
    );
    assert!(capture.observe().unwrap().entries().is_empty());
    assert_eq!(
        f.store.load_projection("execution.authority.v1").unwrap(),
        before
    );
    assert!(f
        .backend
        .service
        .ordinary_history_auxiliary_origin_receipt(&f.backend.session, f.project, f.kind, f.domain,)
        .is_err());
}
#[test]
fn failed_original_census_retains_activity_and_cannot_reopen_as_an_empty_pass() {
    let f = Joined::new();
    // No original native activity anchor was produced in this fixture.
    assert!(
        super::super::domain_backfill::driver::OriginBackfillDriver::open(
            &f.backend,
            &f.activity,
            f.project,
        )
        .is_err()
    );
    let capture = f.activity.collect().unwrap();
    let observed = capture.observe().unwrap();
    assert_eq!(observed.entries().len(), 1);
    assert_eq!(
        observed.entries()[0].family,
        crate::native_activity::Family::ArchiveBackfill
    );
    assert_eq!(observed.entries()[0].original, f.project);
    assert!(observed.entries()[0].attempted);
    assert_eq!(
        observed.entries()[0].state,
        crate::native_activity::State::LostRecoveryRequired
    );
    assert!(!observed.missing_coverage().is_empty());
    capture.reopen().unwrap();
    f.original_native_activity();
    assert!(
        super::super::domain_backfill::driver::OriginBackfillDriver::open(
            &f.backend,
            &f.activity,
            f.project,
        )
        .is_err()
    );
}
#[test]
fn actual_committed_backfill_lost_reply_keeps_activity_and_reads_only_original_receipt() {
    let f = Joined::with_handoff(true);
    f.original_native_activity();
    let mut driver = f.driver();
    let capture = f.activity.collect().unwrap();
    let before = capture.observe().unwrap();
    let receipt = driver.step().unwrap().auxiliary_receipt.unwrap();
    assert!(!receipt.receipt.duplicate);
    assert!(capture.revalidate(&before).is_err());
    assert_eq!(
        capture.observe().unwrap().entries()[0].state,
        crate::native_activity::State::Held
    );
    let original_publication = receipt.original_publication_id;
    let original_result = receipt.receipt;
    // The outward reply and its live driver are lost after the exact commit.
    drop(driver);
    assert_eq!(
        capture.observe().unwrap().entries()[0].state,
        crate::native_activity::State::LostRecoveryRequired
    );
    let original = f
        .backend
        .service
        .ordinary_history_auxiliary_origin_receipt(&f.backend.session, f.project, f.kind, f.domain)
        .unwrap();
    assert!(original.receipt.duplicate);
    assert_eq!(original.original_publication_id, original_publication);
    assert_eq!(original.receipt.revision, original_result.revision);
    assert_eq!(
        original.receipt.first_sequence,
        original_result.first_sequence
    );
    assert_eq!(
        original.receipt.last_sequence,
        original_result.last_sequence
    );
    capture.reopen().unwrap();
    assert!(
        super::super::domain_backfill::driver::OriginBackfillDriver::open(
            &f.backend,
            &f.activity,
            f.project,
        )
        .is_err()
    );
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .read_archive_activation_with_dispatch(&gate)
        .unwrap()
        .is_none());
}
#[test]
fn interrupted_real_step_remains_held_and_invalidates_prior_activity_capture() {
    use codeswitch_storage::ordinary_archive::ArchiveDomainBackfillPhase;
    let f = Joined::new();
    f.original_native_activity();
    let mut driver = f.driver();
    let capture = f.activity.collect().unwrap();
    let before = capture.observe().unwrap();
    f.store
        .commit(
            "unrelated.activity-backfill",
            0,
            "unrelated-activity-backfill",
            &json!({"unrelated":true}),
            &[],
        )
        .unwrap();
    assert!(driver.step().is_err());
    assert!(capture.revalidate(&before).is_err());
    assert_eq!(
        driver.progress().phase,
        ArchiveDomainBackfillPhase::Interrupted
    );
    let observed = capture.observe().unwrap();
    assert_eq!(observed.entries()[0].original, f.project);
    assert_eq!(
        observed.entries()[0].state,
        crate::native_activity::State::Held
    );
    assert!(!observed.missing_coverage().is_empty());
}
