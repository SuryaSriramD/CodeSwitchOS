//! Decision fixtures cannot mint the live backup/preservation inputs required
//! by prepare_install_inputs. Physical owner tests live in their native domains.
use super::*;
use crate::release_update::BinaryCompatibilityObservation;
fn summary() -> BackupSummary {
    BackupSummary {
        request_id: Uuid::new_v4(),
        database_bytes: 100,
        database_sha256: "a".repeat(64),
        schema_version: 7,
        blob_count: 0,
        ciphertext_bytes: 0,
        managed_workspace_contents_included: true,
        key_recovery_included: false,
        execution_available: false,
        format_version: 3,
        managed_roots: vec![],
    }
}
fn caps() -> BundleCompatibilityObservation {
    let application = BinaryCompatibilityObservation {
        build_uuid: "a".repeat(32),
        version: ReleaseVersion {
            major: 1,
            minor: 0,
            patch: 0,
        },
        schema_min: 1,
        schema_max: 7,
        indexed_record_format: 2,
        default_journal_format: 2,
        activated_journal_format: 3,
        recognized_journal_formats: vec![2, 3],
        recognized_request_claim_archive_formats: Some(vec![1]),
        recognized_canonical_chat_evidence_formats: Some(vec![1]),
        recognized_conversation_admission_formats: Some(vec![1]),
        ordinary_activation_supported: false,
        runner_protocols: vec![3, 4, 5, 6, 7, 8, 9],
    };
    let mut helper = application.clone();
    helper.schema_min = 0;
    helper.schema_max = 0;
    helper.indexed_record_format = 0;
    helper.default_journal_format = 0;
    helper.activated_journal_format = 0;
    helper.recognized_journal_formats.clear();
    helper.recognized_request_claim_archive_formats = Some(vec![]);
    helper.recognized_canonical_chat_evidence_formats = Some(vec![]);
    helper.recognized_conversation_admission_formats = Some(vec![]);
    BundleCompatibilityObservation {
        format: 3,
        platform: "macos_aarch64".into(),
        application,
        helper,
    }
}
fn contract() -> SchemaCompatibility {
    SchemaCompatibility {
        reads_min: 7,
        reads_max: 7,
        writes: 7,
    }
}
fn formats(summary: &BackupSummary) -> BackupFormats<'_> {
    BackupFormats {
        summary,
        journal: 2,
        indexed: Some(2),
        request_claims: Some(1),
        canonical_chat_evidence: Some(1),
        conversation_admission: Some(1),
        activated: false,
        frozen: false,
    }
}
#[test]
fn exact_equal_schema_and_unactivated_formats_match_only_compatibility() {
    let summary = summary();
    let caps = caps();
    assert!(blockers(&formats(&summary), Some(&caps), Some(&caps), contract(), 7).is_empty());
    assert!(!caps.application.ordinary_activation_supported);
}
#[test]
fn request_format_change_blocks_same_schema_rollback_and_unknown_legacy_caps() {
    let summary = summary();
    let previous = caps();
    let mut candidate = previous.clone();
    candidate
        .application
        .recognized_request_claim_archive_formats = Some(vec![1, 2]);
    let mut source = formats(&summary);
    source.request_claims = Some(2);
    let denied = InstallInputCompatibilityBlocker::RequestClaimFormatUnsupported;
    assert!(blockers(&source, Some(&previous), Some(&candidate), contract(), 7).contains(&denied));
    assert!(blockers(&source, Some(&candidate), Some(&previous), contract(), 7).contains(&denied));
    assert!(blockers(&source, Some(&candidate), Some(&candidate), contract(), 7).is_empty());
    let mut legacy = previous.clone();
    legacy.application.recognized_request_claim_archive_formats = None;
    source.request_claims = Some(1);
    assert!(blockers(&source, Some(&legacy), Some(&candidate), contract(), 7).contains(&denied));
    for value in [None, Some(0), Some(-1), Some(3), Some(i64::MAX)] {
        source.request_claims = value;
        assert!(
            blockers(&source, Some(&candidate), Some(&candidate), contract(), 7).contains(&denied)
        );
    }
}
#[test]
fn recognized_format_three_never_implies_ordinary_activation_support() {
    let summary = summary();
    let caps = caps();
    let mut source = formats(&summary);
    source.journal = 3;
    source.activated = true;
    let result = blockers(&source, Some(&caps), Some(&caps), contract(), 7);
    assert!(result.contains(&InstallInputCompatibilityBlocker::ActivationCapabilityUnavailable));
    source.activated = false;
    assert!(blockers(&source, Some(&caps), Some(&caps), contract(), 7)
        .contains(&InstallInputCompatibilityBlocker::JournalFormatUnsupported));
}
#[test]
fn format_two_with_frozen_migration_is_not_ordinary_writable_compatibility() {
    let summary = summary();
    let caps = caps();
    let mut source = formats(&summary);
    source.frozen = true;
    assert!(blockers(&source, Some(&caps), Some(&caps), contract(), 7)
        .contains(&InstallInputCompatibilityBlocker::MigrationFreezeUnsupported));
}
#[test]
fn old_or_future_schema_never_infers_migration_or_previous_binary_safety() {
    let mut summary = summary();
    let caps = caps();
    summary.schema_version = 6;
    let result = blockers(&formats(&summary), Some(&caps), Some(&caps), contract(), 7);
    for expected in [
        InstallInputCompatibilityBlocker::SourceSchemaMismatch,
        InstallInputCompatibilityBlocker::PreviousSchemaMismatch,
        InstallInputCompatibilityBlocker::SchemaMigrationRequired,
    ] {
        assert!(result.contains(&expected));
    }
    let summary = super::tests::summary();
    let mut candidate = caps.clone();
    candidate.application.schema_max = 8;
    let result = blockers(
        &formats(&summary),
        Some(&caps),
        Some(&candidate),
        SchemaCompatibility {
            reads_min: 7,
            reads_max: 8,
            writes: 8,
        },
        7,
    );
    assert!(result.contains(&InstallInputCompatibilityBlocker::SchemaMigrationRequired));
}
#[test]
fn signed_manifest_cannot_overclaim_candidate_read_or_write_capabilities() {
    let summary = summary();
    let caps = caps();
    for schema in [
        SchemaCompatibility {
            reads_min: 0,
            reads_max: 7,
            writes: 7,
        },
        SchemaCompatibility {
            reads_min: 7,
            reads_max: 8,
            writes: 7,
        },
        SchemaCompatibility {
            reads_min: 7,
            reads_max: 7,
            writes: 8,
        },
    ] {
        assert!(
            blockers(&formats(&summary), Some(&caps), Some(&caps), schema, 7)
                .contains(&InstallInputCompatibilityBlocker::CandidateSchemaContractMismatch)
        );
    }
}
#[test]
fn missing_resource_or_index_formats_remain_explicitly_unproven() {
    let summary = summary();
    let caps = caps();
    let source = formats(&summary);
    let missing = blockers(&source, None, None, contract(), 7);
    assert!(missing.contains(&InstallInputCompatibilityBlocker::PreviousCapabilitiesMissing));
    assert!(missing.contains(&InstallInputCompatibilityBlocker::CandidateCapabilitiesMissing));
    for indexed in [None, Some(1), Some(3)] {
        let mut source = formats(&summary);
        source.indexed = indexed;
        assert!(blockers(&source, Some(&caps), Some(&caps), contract(), 7)
            .contains(&InstallInputCompatibilityBlocker::IndexFormatMismatch));
    }
}
#[test]
fn each_binary_must_recognize_the_exact_authenticated_journal() {
    let summary = summary();
    let caps = caps();
    let mut foreign = caps.clone();
    foreign.application.recognized_journal_formats = vec![3];
    assert!(blockers(
        &formats(&summary),
        Some(&foreign),
        Some(&caps),
        contract(),
        7
    )
    .contains(&InstallInputCompatibilityBlocker::JournalFormatUnsupported));
    assert!(blockers(
        &formats(&summary),
        Some(&caps),
        Some(&foreign),
        contract(),
        7
    )
    .contains(&InstallInputCompatibilityBlocker::JournalFormatUnsupported));
    for journal in [-1, 0, 1, 4, i64::MAX] {
        let mut source = formats(&summary);
        source.journal = journal;
        assert!(blockers(&source, Some(&caps), Some(&caps), contract(), 7)
            .contains(&InstallInputCompatibilityBlocker::JournalFormatUnsupported));
    }
}
#[test]
fn incomplete_managed_recovery_or_execution_claim_never_matches() {
    let base = summary();
    let caps = caps();
    for mode in 0..3 {
        let mut summary = base.clone();
        match mode {
            0 => summary.managed_workspace_contents_included = false,
            1 => summary.format_version = 2,
            _ => summary.execution_available = true,
        };
        assert!(
            blockers(&formats(&summary), Some(&caps), Some(&caps), contract(), 7)
                .contains(&InstallInputCompatibilityBlocker::ManagedRecoveryCoverageUnproven)
        );
    }
}

#[test]
fn canonical_format_change_blocks_same_schema_rollback_and_missing_reader_claims() {
    let summary = summary();
    let previous = caps();
    let mut current = previous.clone();
    current
        .application
        .recognized_canonical_chat_evidence_formats = Some(vec![1, 2]);
    let mut source = formats(&summary);
    source.canonical_chat_evidence = Some(2);
    let denied = InstallInputCompatibilityBlocker::CanonicalChatEvidenceFormatUnsupported;
    assert!(blockers(&source, Some(&previous), Some(&current), contract(), 7).contains(&denied));
    assert!(blockers(&source, Some(&current), Some(&previous), contract(), 7).contains(&denied));
    assert!(blockers(&source, Some(&current), Some(&current), contract(), 7).is_empty());
    let mut legacy = current.clone();
    legacy
        .application
        .recognized_canonical_chat_evidence_formats = None;
    // Even format1 requires an explicit reader claim on both retained binaries.
    for format in [1, 2] {
        source.canonical_chat_evidence = Some(format);
        assert!(blockers(&source, Some(&legacy), Some(&current), contract(), 7).contains(&denied));
        assert!(blockers(&source, Some(&current), Some(&legacy), contract(), 7).contains(&denied));
    }
    for format in [None, Some(0), Some(-1), Some(3), Some(i64::MAX)] {
        source.canonical_chat_evidence = format;
        assert!(blockers(&source, Some(&current), Some(&current), contract(), 7).contains(&denied));
    }
}

#[test]
fn memory_admission_change_requires_both_exact_binary_readers() {
    let summary = summary();
    let previous = caps();
    let mut current = previous.clone();
    current
        .application
        .recognized_conversation_admission_formats = Some(vec![1, 2]);
    let mut source = formats(&summary);
    source.conversation_admission = Some(2);
    let denied = InstallInputCompatibilityBlocker::ConversationAdmissionFormatUnsupported;
    assert!(blockers(&source, Some(&previous), Some(&current), contract(), 7).contains(&denied));
    assert!(blockers(&source, Some(&current), Some(&previous), contract(), 7).contains(&denied));
    assert!(blockers(&source, Some(&current), Some(&current), contract(), 7).is_empty());
    let mut legacy = current.clone();
    legacy.application.recognized_conversation_admission_formats = None;
    // Even format1 requires an explicit reader claim on both retained binaries.
    for format in [1, 2] {
        source.conversation_admission = Some(format);
        assert!(blockers(&source, Some(&legacy), Some(&current), contract(), 7).contains(&denied));
        assert!(blockers(&source, Some(&current), Some(&legacy), contract(), 7).contains(&denied));
    }
    for format in [None, Some(0), Some(-1), Some(3), Some(i64::MAX)] {
        source.conversation_admission = format;
        assert!(blockers(&source, Some(&current), Some(&current), contract(), 7).contains(&denied));
    }
}

#[test]
fn provider_current_and_combined_backup_formats_reject_older_candidate_or_rollback() {
    let summary = summary();
    let mut older = caps();
    older.application.recognized_conversation_admission_formats = Some(vec![1, 2]);
    let mut current = older.clone();
    current
        .application
        .recognized_conversation_admission_formats = Some(vec![1, 2, 3, 4]);
    let mut source = formats(&summary);
    let denied = InstallInputCompatibilityBlocker::ConversationAdmissionFormatUnsupported;
    for format in [3, 4] {
        source.conversation_admission = Some(format);
        assert!(blockers(&source, Some(&older), Some(&current), contract(), 7).contains(&denied));
        assert!(blockers(&source, Some(&current), Some(&older), contract(), 7).contains(&denied));
        assert!(blockers(&source, Some(&current), Some(&current), contract(), 7).is_empty());
    }
    source.conversation_admission = Some(5);
    assert!(blockers(&source, Some(&current), Some(&current), contract(), 7).contains(&denied));
}
