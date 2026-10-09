use super::*;
use crate::chat_export::*;
use codeswitch_storage::EventRecord;

fn row(f: &Fixture, receipt: &LearningReceipt) -> EventRecord {
    f.service
        .store
        .load_command_evidence(
            &ledger::key(f.project, receipt.request.reference.proposal_id),
            &receipt.source.command_id,
        )
        .unwrap()
        .unwrap()
        .events
        .remove(0)
}
fn read(f: &Fixture, event: &EventRecord) -> export::LearningExportObservation {
    let gate = f.service.store.dispatch_guard().unwrap();
    let _budget = f.service.store.evidence_read_budget(&gate).unwrap();
    export::export_observation(&f.service, f.project, event, &f.blobs).unwrap()
}
#[test]
fn original_learning_export_keeps_old_version_and_declared_provenance() {
    let f = Fixture::new();
    let draft = f.draft();
    let prepared = f.prepare(&draft);
    let first = f.stage(&prepared);
    let second = f.stage(&f.prepare(&next(&draft, &first)));
    let original = read(&f, &row(&f, &first));
    assert_eq!(original.candidate.as_ref(), Some(&prepared.view.candidate));
    assert_eq!(original.receipt.request, first.request);
    assert_ne!(original.receipt.request.reference, second.request.reference);
    assert_eq!(original.candidate_bytes, LearningAvailability::Intact);
    assert!(original.historical_data_only && !original.execution_available);
    assert!(!original.receipt.active && !original.receipt.promotion_available);
    let encoded = serde_json::to_string(&original).unwrap();
    assert!(encoded.contains("author's declarations"));
    assert!(!encoded.contains("User observed: the documented local build"));
}
#[test]
fn missing_learning_candidate_is_explicit_omission_with_original_receipt() {
    let f = Fixture::new();
    let receipt = f.stage(&f.prepare(&f.draft()));
    let event = row(&f, &receipt);
    f.remove_blob(&receipt.metadata);
    let observed = read(&f, &event);
    assert!(observed.candidate.is_none());
    assert_eq!(observed.candidate_bytes, LearningAvailability::Unavailable);
    assert_eq!(observed.receipt.request, receipt.request);
    assert!(observed
        .omissions
        .iter()
        .any(|v| v.contains("no text was reconstructed")));
    assert!(!observed.execution_available);
}
#[test]
fn learning_export_refuses_foreign_scope_and_changed_original_event() {
    let f = Fixture::new();
    let receipt = f.stage(&f.prepare(&f.draft()));
    let event = row(&f, &receipt);
    let gate = f.service.store.dispatch_guard().unwrap();
    let _budget = f.service.store.evidence_read_budget(&gate).unwrap();
    assert!(export::export_observation(&f.service, Uuid::new_v4(), &event, &f.blobs).is_err());
    let mut changed = event.clone();
    changed.recorded_at.push_str("changed");
    assert!(export::export_observation(&f.service, f.project, &changed, &f.blobs).is_err());
    let mut changed = event;
    changed.id = Uuid::new_v4().to_string();
    assert!(export::export_observation(&f.service, f.project, &changed, &f.blobs).is_err());
}
#[test]
fn learning_export_authenticates_original_command_even_with_later_intact_head() {
    let f = Fixture::new();
    let draft = f.draft();
    let first = f.stage(&f.prepare(&draft));
    let event = row(&f, &first);
    let second = f.stage(&f.prepare(&next(&draft, &first)));
    let connection = rusqlite::Connection::open(f.dir.path().join("learning.db")).unwrap();
    connection
        .pragma_update(None, "key", format!("x'{}'", "5b".repeat(32)))
        .unwrap();
    connection
        .execute(
            "UPDATE commands SET projection_json='{}' WHERE command_id=?1",
            [&first.source.command_id],
        )
        .unwrap();
    let gate = f.service.store.dispatch_guard().unwrap();
    let _budget = f.service.store.evidence_read_budget(&gate).unwrap();
    assert!(export::export_observation(&f.service, f.project, &event, &f.blobs).is_err());
    assert!(export::export_observation(&f.service, f.project, &row(&f, &second), &f.blobs).is_ok());
}
fn scan(f: &Fixture, work: &ArchiveExportWork) -> (ArchiveExportOperation, Vec<serde_json::Value>) {
    let mut entries = vec![];
    loop {
        let chunk = f
            .service
            .read_chat_export_chunk(&f.session, &f.blobs, work)
            .unwrap();
        entries.extend(
            chunk
                .rows
                .iter()
                .map(|r| serde_json::from_slice::<serde_json::Value>(&r.normalized).unwrap()),
        );
        let done = chunk.final_chunk;
        let operation = f
            .service
            .acknowledge_chat_export_chunk(
                &f.session,
                work,
                chunk,
                ArchiveExportWriteProgress::default(),
            )
            .unwrap();
        if done {
            return (operation, entries);
        }
    }
}
#[test]
fn previewed_learning_versions_save_exactly_and_exclude_new_proposals() {
    let f = Fixture::new();
    let draft = f.draft();
    let first = f.stage(&f.prepare(&draft));
    f.stage(&f.prepare(&next(&draft, &first)));
    let request = ArchiveExportPreviewRequest {
        request_id: Uuid::new_v4(),
        expected_revision: 0,
        project_id: f.project,
        expected_lifecycle_generation: 0,
    };
    let preview = f
        .service
        .prepare_chat_export_preview(&f.session, &request)
        .unwrap();
    let (ready, entries) = scan(&f, preview.work.as_ref().unwrap());
    let ArchiveExportPhase::Ready { seal } = ready.state else {
        panic!("missing ready seal")
    };
    assert_eq!(seal.format, "codeswitchos.project-evidence.v3");
    assert_eq!(entries.len(), 2);
    assert!(entries
        .iter()
        .all(|v| v["domain"] == "stagedLearningProposal"));
    let mut later = draft.clone();
    later.proposal_id = Uuid::new_v4();
    f.stage(&f.prepare(&later));
    let save = f
        .service
        .prepare_chat_export_save(
            &f.session,
            &ArchiveExportSaveRequest {
                request_id: Uuid::new_v4(),
                expected_revision: 0,
                project_id: f.project,
                expected_lifecycle_generation: 0,
                preview_operation_id: preview.operation.operation_id,
                expected_preview_revision: ready.control_revision,
                preview_digest: seal.preview_digest.clone(),
            },
        )
        .unwrap();
    let work = save.work.as_ref().unwrap();
    f.service
        .select_chat_export_destination(
            &f.session,
            work,
            "learning.tar",
            serde_json::json!({"fixture":true}),
        )
        .unwrap();
    let (saved, saved_entries) = scan(&f, work);
    assert_eq!(saved_entries, entries);
    assert_eq!(saved.progress.evidence_digest, seal.evidence_digest);
    assert!(f
        .service
        .prepare_chat_export_preview(&f.session, &request)
        .unwrap()
        .work
        .is_none());
}
