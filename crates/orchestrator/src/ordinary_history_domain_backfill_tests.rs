use super::*;
use codeswitch_storage::ordinary_archive::{
    ArchiveBodyQuarantine, ArchiveDomainRecord, ArchiveMappedBodyItem, ArchiveMigrationItemKind,
    SourceNamespace, INDEXED_RECORD_FORMAT,
};
use serde_json::json;
struct Fixture {
    _dir: tempfile::TempDir,
    service: Arc<CoordinatorService>,
    core: Arc<CoreSession>,
    blobs: Arc<BlobStore>,
    project: Uuid,
    turn: Uuid,
}
fn validate(source: &OrdinaryHistoryDomainBackfillSource<'_>) -> Result<()> {
    // Native integration fixture validator. The desktop module separately
    // supplies the actual SourceSettlement/ProposalReceipt DTO decoder.
    for version in source.domain.versions() {
        let body: Value = serde_json::from_slice(version.canonical_body())
            .map_err(|e| invalid(&e.to_string()))?;
        ensure(body["runId"] == json!(source.original.turn_id))?;
        ensure(body["workingCopy"] == serde_json::to_value(&source.native.working_copy).unwrap())?;
    }
    Ok(())
}
impl Fixture {
    fn new() -> Self {
        let source = super::super::super::reads::tests::Fixture::new();
        let conversation = Uuid::new_v4();
        let request = Uuid::new_v4();
        let writer = source
            .service
            .reserve_direct_chat_writer(
                &source.session,
                source.project,
                source.service.snapshot().unwrap().revision,
                Uuid::new_v4(),
            )
            .unwrap();
        source
            .service
            .register_project_run(
                &source.session,
                &writer,
                crate::project_activity::ProjectRunInput {
                    conversation_id: conversation.to_string(),
                    task_id: None,
                    parent_run_id: None,
                    provider: crate::Provider::Codex,
                    objective: "Original domain backfill fixture".into(),
                    depends_on: vec![],
                    parallel_enabled: false,
                },
            )
            .unwrap();
        for revision in 0..2 {
            let value = json!({"conversations":[{"id":conversation,"projectId":source.project,"title":"Historical domain","updatedAt":revision+1,"turns":[{"id":writer.run_id,"commandId":request,"phase":"interrupted","prompt":"original"}]}],"sourceSettlements":{writer.run_id.to_string():{"scope":"unknown","launched":true,"submitted":true,"failureClass":null,"settled":revision==1,"runId":writer.run_id,"workingCopy":writer.working_copy}}});
            source
                .service
                .store
                .commit(
                    SourceNamespace::Journal.key(),
                    revision,
                    &format!("domain-source-{revision}"),
                    &value,
                    &[],
                )
                .unwrap();
        }
        let gate = source.service.store.dispatch_guard().unwrap();
        source
            .service
            .store
            .begin_archive_migration(&gate, &"a".repeat(64), 0)
            .unwrap();
        while !source
            .service
            .store
            .archive_identity_migration_progress(&gate)
            .unwrap()
            .identity_scan_complete
        {
            source
                .service
                .store
                .step_archive_migration_identities(&gate)
                .unwrap();
        }
        while let Some(handle) = source
            .service
            .store
            .prepare_next_archive_body_item(&gate)
            .unwrap()
        {
            let mapped = match handle.item().kind() {
                ArchiveMigrationItemKind::Domain {
                    kind,
                    project_id: Some(project),
                    record_id: Some(id),
                    ..
                } => ArchiveMappedBodyItem::Domain(Box::new(ArchiveDomainRecord {
                    format: INDEXED_RECORD_FORMAT,
                    kind: *kind,
                    project_id: *project,
                    id: *id,
                    body: source
                        .blobs
                        .put(handle.item().canonical_body().unwrap())
                        .unwrap(),
                    legacy_source: None,
                })),
                _ => ArchiveMappedBodyItem::Quarantine(
                    ArchiveBodyQuarantine::NativeValidationRequired,
                ),
            };
            source
                .service
                .store
                .publish_archive_body_item(&gate, &source.blobs, &handle, &mapped)
                .unwrap();
        }
        drop(gate);
        Self {
            _dir: source.dir,
            service: Arc::new(source.service),
            core: Arc::new(source.session),
            blobs: Arc::new(source.blobs),
            project: source.project,
            turn: writer.run_id,
        }
    }
    fn prepare(&self) -> PreparedOrdinaryHistoryDomainBackfill {
        self.service
            .prepare_ordinary_history_domain_backfill(
                &self.core,
                &self.blobs,
                self.project,
                self.turn,
                OrdinaryHistoryRequestDomain::SourceSettlement,
                validate,
            )
            .unwrap()
    }
}
#[test]
fn genuine_native_prepare_publish_retry_preserves_writer_and_original_source() {
    let f = Fixture::new();
    let prepared = f.prepare();
    let execution = f
        .service
        .store
        .load_projection("execution.authority.v1")
        .unwrap()
        .unwrap();
    let original = f
        .service
        .store
        .load_command_evidence(SourceNamespace::Journal.key(), "domain-source-0")
        .unwrap();
    let first = f
        .service
        .publish_ordinary_history_domain_backfill(&f.core, &f.blobs, &prepared)
        .unwrap();
    assert!(!first.receipt.duplicate);
    let retry = f
        .service
        .publish_ordinary_history_domain_backfill(&f.core, &f.blobs, &prepared)
        .unwrap();
    assert!(retry.receipt.duplicate);
    assert_eq!(retry.receipt.revision, first.receipt.revision);
    let after = f
        .service
        .store
        .load_projection("execution.authority.v1")
        .unwrap()
        .unwrap();
    assert_eq!(after.value, execution.value);
    assert_eq!(after.revision, execution.revision);
    assert_eq!(
        f.service
            .store
            .load_command_evidence(SourceNamespace::Journal.key(), "domain-source-0")
            .unwrap(),
        original
    );
}
#[test]
fn exact_arc_owners_are_required_even_for_an_original_duplicate() {
    let f = Fixture::new();
    let prepared = f.prepare();
    f.service
        .publish_ordinary_history_domain_backfill(&f.core, &f.blobs, &prepared)
        .unwrap();
    let cloned_core = (*f.core).clone();
    assert!(f
        .service
        .publish_ordinary_history_domain_backfill(&cloned_core, &f.blobs, &prepared)
        .is_err());
    let same_directory = BlobStore::open(f._dir.path().join("blobs"), &[139; 32]).unwrap();
    assert!(f
        .service
        .publish_ordinary_history_domain_backfill(&f.core, &same_directory, &prepared)
        .is_err());
    let foreign = Fixture::new();
    assert!(foreign
        .service
        .publish_ordinary_history_domain_backfill(&f.core, &f.blobs, &prepared)
        .is_err());
}
#[test]
fn current_core_revocation_refuses_historical_retry_before_storage() {
    let f = Fixture::new();
    let prepared = f.prepare();
    f.service
        .publish_ordinary_history_domain_backfill(&f.core, &f.blobs, &prepared)
        .unwrap();
    f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .publish_ordinary_history_domain_backfill(&f.core, &f.blobs, &prepared)
        .is_err());
}

#[path = "ordinary_history_domain_backfill_driver_tests.rs"]
mod driver_tests;
