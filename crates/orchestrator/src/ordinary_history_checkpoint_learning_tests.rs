//! Activated encrypted-source joins use the existing test-only activation
//! fixture. Codec fixtures never qualify a production runtime or writer.
use crate::chat_export::{ArchiveExportCheckpointSelector, ArchiveExportCheckpointSource};
use crate::{learning::*, ordinary_history::reads::tests::Fixture};
use codeswitch_storage::ordinary_archive::{
    ArchiveConversationView, ArchiveDomainView, ArchiveRecordRead,
};
use sha2::{Digest, Sha256};
use uuid::Uuid;
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn source<T>(
    v: &codeswitch_storage::ordinary_archive::ArchiveBodyView<T>,
) -> ArchiveExportCheckpointSource {
    ArchiveExportCheckpointSource {
        epoch: v.epoch,
        revision: v.revision.to_string(),
        lifecycle_revision: v.lifecycle_revision.to_string(),
        canonical_body_sha256: hash(&v.body),
        canonical_body_bytes: v.body.len().to_string(),
    }
}
fn projection(
    project: Uuid,
    selected: &ArchiveExportCheckpointSelector,
    header: &ArchiveConversationView,
    handoff: Option<&ArchiveDomainView>,
) -> crate::Result<Vec<u8>> {
    serde_json::to_vec(&serde_json::json!({"schema":"codeswitchos.continuation-checkpoint.evidence.v1", "projectId":project,
        "conversationId":selected.conversation_id, "checkpointCommandId":selected.checkpoint_command_id,
        "contentSha256":hash(b"Recorded checkpoint claims"), "content":"Recorded checkpoint claims", "headerSource":source(header),
        "handoffSource":handoff.map(source), "executionAvailable":false,"rawProviderEvidenceAvailable":false}))
        .map_err(|e| crate::Error::Persistence(e.to_string()))
}
fn fixture() -> (Fixture, LearningCheckpointReference) {
    let mut f = Fixture::new();
    f.service = f
        .service
        .with_checkpoint_evidence_codec(NativeCheckpointEvidenceCodec::new(
            |_, selected, _| Ok(Some(selected.checkpoint_command_id)),
            projection,
        ));
    let (identity, domain) = f.live_conversation();
    let value = f
        .service
        .ordinary_history_checkpoint(
            &f.session,
            &f.blobs,
            f.project,
            identity.conversation_id,
            |_| Ok(Some(domain)),
            |header, handoff| {
                Ok(LearningCheckpointReference {
                    project_id: f.project,
                    conversation_id: identity.conversation_id,
                    checkpoint_command_id: domain,
                    expected_digest: hash(b"Recorded checkpoint claims"),
                    header_source: source(header),
                    handoff_source: handoff.map(source),
                })
            },
        )
        .unwrap();
    let ArchiveRecordRead::Present(reference) = value else {
        panic!("fixture source")
    };
    (f, reference)
}
fn draft(f: &Fixture, reference: &LearningCheckpointReference) -> LearningDraft {
    LearningDraft {
        scope: LearningScope {
            expected_project_id: f.project,
            expected_project_revision: f.service.snapshot().unwrap().revision,
        },
        proposal_id: Uuid::new_v4(),
        expected_version: 0,
        previous: None,
        title: "Checkpoint evidence".into(),
        rationale: "Inspect original provenance.".into(),
        confidence_basis_points: 5000,
        risk: LearningRisk::Low,
        content: LearningContent::MemoryAdd {
            text: "Recheck historical checkpoint claims.".into(),
        },
        evidence: vec![LearningEvidenceRequest::NativeObservation {
            pin: LearningNativePin::Checkpoint {
                reference: Box::new(reference.clone()),
            },
        }],
    }
}
#[test]
fn checkpoint_learning_stage_context_and_original_receipt_do_not_substitute_deleted_sources() {
    let (f, reference) = fixture();
    let draft = draft(&f, &reference);
    let p = f
        .service
        .learning()
        .prepare_user(&f.session, &draft, None, &f.blobs)
        .unwrap();
    let view = p.view();
    let request = StageLearningRequest {
        command_id: Uuid::new_v4(),
        scope: draft.scope.clone(),
        preview_id: view.preview_id,
        reference: view.reference.clone(),
        expected_version: 0,
    };
    let saved = f
        .service
        .learning()
        .stage_user(&f.session, &request, Some(&p), &f.blobs)
        .unwrap();
    assert!(!saved.active);
    let pin = LearningNativePin::Checkpoint {
        reference: Box::new(reference.clone()),
    };
    let resources = crate::learning::native::source_resources(&pin).unwrap();
    assert_eq!(
        resources.len(),
        2,
        "both original header and handoff bodies remain reachable"
    );
    let original = f
        .service
        .store
        .load_command_evidence(
            &format!(
                "learning-proposal:{}:{}",
                f.project, saved.request.reference.proposal_id
            ),
            &saved.source.command_id,
        )
        .unwrap()
        .unwrap();
    let retained: Vec<codeswitch_storage::BlobRef> =
        serde_json::from_value(original.projection["resources"].clone()).unwrap();
    let inventory_before_recall = f
        .service
        .store
        .project_deletion_inventory(&f.project.to_string())
        .unwrap();
    for blob in &resources {
        assert!(retained.contains(blob));
        let owned = inventory_before_recall
            .resources
            .iter()
            .find(|r| r.resource.identity == blob.hash)
            .unwrap();
        assert_eq!(owned.resource.bytes, Some(blob.size));
        assert!(owned
            .referenced_by_projects
            .contains(&f.project.to_string()));
        assert!(!owned.physical_state_verified);
    }
    let recall = f
        .service
        .prepare_recall_context(
            &f.session,
            f.project,
            &crate::recall::RecallSelection {
                max_bytes: 16 * 1024,
                items: vec![crate::recall::RecallItem {
                    source: crate::recall::RecallSource::NativeObservation { pin },
                    pinned: true,
                    excluded: false,
                }],
            },
            "Current user task",
            128 * 1024,
            &f.blobs,
        )
        .unwrap();
    {
        let gate = f.service.store.dispatch_guard().unwrap();
        crate::recall::recheck(&f.service, &f.session, f.project, &recall, &f.blobs, &gate)
            .unwrap();
        crate::recall::retain(&f.service, Uuid::new_v4(), &recall, &gate).unwrap();
    }
    let inventory_after_recall = f
        .service
        .store
        .project_deletion_inventory(&f.project.to_string())
        .unwrap();
    for blob in &resources {
        let before = inventory_before_recall
            .resources
            .iter()
            .find(|r| r.resource.identity == blob.hash)
            .unwrap();
        let after = inventory_after_recall
            .resources
            .iter()
            .find(|r| r.resource.identity == blob.hash)
            .unwrap();
        assert_eq!(
            after.reference_count,
            before.reference_count + 2,
            "exact original context command and projection both retain the source"
        );
    }
    {
        let gate = f.service.store.dispatch_guard().unwrap();
        let (_, context, source) = crate::learning::context_source::candidate(
            &f.service,
            &gate,
            &f.session,
            &view.reference,
            &f.blobs,
            &mut Default::default(),
        )
        .unwrap();
        assert_eq!(context, "Recheck historical checkpoint claims.");
        assert_eq!(source.evidence.len(), 1);
        let LearningEvidenceRequest::NativeObservation { pin } = &source.evidence[0].request else {
            panic!("checkpoint source")
        };
        assert_eq!(
            crate::learning::native::source_resources(pin).unwrap(),
            resources
        );
    }
    let _ = f
        .service
        .ordinary_history_checkpoint(
            &f.session,
            &f.blobs,
            f.project,
            reference.conversation_id,
            |_| Ok(Some(reference.checkpoint_command_id)),
            |_, handoff| {
                std::fs::remove_file(
                    f.dir
                        .path()
                        .join("blobs")
                        .join(format!("{}.blob", handoff.unwrap().record.body.hash)),
                )
                .unwrap();
                Ok(())
            },
        )
        .unwrap();
    // Original acknowledgement remains recoverable; it does not restore fresh use.
    assert!(
        f.service
            .learning()
            .stage_user(&f.session, &request, None, &f.blobs)
            .unwrap()
            .duplicate
    );
    let gate = f.service.store.dispatch_guard().unwrap();
    assert!(crate::learning::context_source::candidate(
        &f.service,
        &gate,
        &f.session,
        &view.reference,
        &f.blobs,
        &mut Default::default()
    )
    .is_err());
}
#[test]
fn checkpoint_learning_rechecks_both_sources_scope_and_current_core() {
    for change in [0, 1, 2] {
        let (f, mut reference) = fixture();
        match change {
            0 => reference.header_source.canonical_body_sha256 = "a".repeat(64),
            1 => reference.handoff_source.as_mut().unwrap().revision = "99".into(),
            _ => reference.project_id = Uuid::new_v4(),
        }
        assert!(f
            .service
            .learning()
            .prepare_user(&f.session, &draft(&f, &reference), None, &f.blobs)
            .is_err());
    }
    let (f, reference) = fixture();
    let draft = draft(&f, &reference);
    let _replacement = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .learning()
        .prepare_user(&f.session, &draft, None, &f.blobs)
        .is_err());
}
#[test]
fn checkpoint_learning_requires_native_codec_and_refuses_oversized_sources_whole() {
    let (mut f, mut reference) = fixture();
    f.service.checkpoint_evidence_codec = None;
    assert!(f
        .service
        .learning()
        .prepare_user(&f.session, &draft(&f, &reference), None, &f.blobs)
        .is_err());
    reference.header_source.canonical_body_bytes = (128 * 1024 + 1).to_string();
    assert!(reference.source_bytes().is_err());
    let pin = LearningNativePin::Checkpoint {
        reference: Box::new(reference),
    };
    assert!(crate::learning::native::resolve(&f.service, f.project, &pin).is_err());
}
