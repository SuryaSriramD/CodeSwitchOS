//! Pure framing/decision fixtures. No Store, backup, filesystem, bundle, live
//! journal owner, or publication/replacement capability is constructed here.
use super::*;
use codeswitch_storage::BackupSummary;
pub(super) fn input() -> FrozenInstallPublicationInput {
    let id = Uuid::new_v4();
    let tree = PreparedTreeObservation {
        device: 1,
        inode: 2,
        entries: 3,
        bytes: 4,
        inventory_sha256: "a".repeat(64),
    };
    let preparation = BundlePreparationReceipt {
        request_id: id,
        revision: 2,
        intent_digest: "b".repeat(64),
        status: BundlePreparationStatus::Verified,
        tree: Some(tree.clone()),
        completed_checks: 6,
        failure: None,
        observed_at_ms: 1,
        execution_available: false,
    };
    let preservation = PreviousBundleReceipt {
        request_id: id,
        revision: 2,
        intent_digest: "c".repeat(64),
        status: PreviousBundleStatus::Preserved,
        source: InstalledBundleObservation {
            path: "/fixture/CodeSwitchOS.app".into(),
            device: 1,
            inode: 3,
            entries: 3,
            bytes: 4,
            inventory_sha256: "d".repeat(64),
            executable_sha256: "e".repeat(64),
        },
        tree: Some(tree),
        completed_checks: 12,
        failure: None,
        observed_at_ms: 2,
        record_compatibility_proven: false,
        execution_available: false,
    };
    let mut inputs = InstallInputObservation {
        request_id: id,
        digest: String::new(),
        preparation,
        preservation,
        manifest: ReleaseReceipt {
            request_id: Uuid::new_v4(),
            revision: 1,
            generation: 1,
            digest: "f".repeat(64),
            channel: crate::release_update::ReleaseChannel::LocalBeta,
            release_sequence: 2,
            accepted_at_ms: 1,
        },
        recovery_backup: BackupSummary {
            request_id: id,
            database_bytes: 1,
            database_sha256: "a".repeat(64),
            schema_version: 7,
            blob_count: 0,
            ciphertext_bytes: 0,
            managed_workspace_contents_included: true,
            key_recovery_included: false,
            execution_available: false,
            format_version: 3,
            managed_roots: vec![],
        },
        backup_package_digest: "b".repeat(64),
        backup_journal_format: 2,
        backup_indexed_record_format: Some(2),
        backup_request_claim_archive_format: Some(1),
        backup_canonical_chat_evidence_format: Some(1),
        backup_conversation_admission_format: Some(1),
        backup_activation_authenticated: false,
        backup_migration_frozen: false,
        previous_capabilities: None,
        candidate_capabilities: None,
        compatibility_blockers: vec![
            InstallInputCompatibilityBlocker::PreviousCapabilitiesMissing,
            InstallInputCompatibilityBlocker::CandidateCapabilitiesMissing,
        ],
        acknowledgment_available: false,
        replacement_available: false,
        execution_available: false,
    };
    super::super::inputs::bind_digest(&mut inputs).unwrap();
    let mut value = FrozenInstallPublicationInput {
        format: 1,
        owner: OwnerBinding {
            request_id: id,
            core_instance: Uuid::new_v4(),
            core_generation: 1,
            preparation_nonce: Uuid::new_v4(),
            preservation_nonce: Uuid::new_v4(),
            artifact_sha256: "c".repeat(64),
        },
        journal: JournalBinding {
            exclusion: InstallExclusionReceipt {
                request_id: id,
                operation_id: Uuid::new_v4(),
                intent_digest: "e".repeat(64),
                revision: 1,
                replacement_available: false,
            },
            directory: StagingDirectoryObservation {
                path: "/fixture/journal".into(),
                device: 1,
                inode: 2,
            },
            device: 1,
            inode: 4,
            nonce: Uuid::new_v4(),
        },
        inputs,
        publication_digest: String::new(),
        approval_available: false,
        replacement_available: false,
    };
    value.publication_digest = codec::publication_digest(&value).unwrap();
    value
}
fn assert_historical(value: &InstallJournalInspection) {
    assert!(value.original_owner_required);
    assert!(!value.history_authenticated);
    assert!(!value.approval_available);
    assert!(!value.replacement_available);
}
#[test]
fn legacy_missing_request_format_roundtrips_with_unchanged_original_digest() {
    let mut original = input().inputs;
    original.backup_request_claim_archive_format = None;
    original.backup_canonical_chat_evidence_format = None;
    super::super::inputs::bind_digest(&mut original).unwrap();
    let bytes = serde_json::to_vec(&original).unwrap();
    assert!(!serde_json::from_slice::<serde_json::Value>(&bytes)
        .unwrap()
        .as_object()
        .unwrap()
        .contains_key("backupRequestClaimArchiveFormat"));
    let mut retained: InstallInputObservation = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(retained.backup_request_claim_archive_format, None);
    assert_eq!(retained.backup_canonical_chat_evidence_format, None);
    assert!(!serde_json::from_slice::<serde_json::Value>(&bytes)
        .unwrap()
        .as_object()
        .unwrap()
        .contains_key("backupCanonicalChatEvidenceFormat"));
    super::super::inputs::bind_digest(&mut retained).unwrap();
    assert_eq!(retained.digest, original.digest);
    assert_eq!(serde_json::to_vec(&retained).unwrap(), bytes);
    assert!(
        !retained.acknowledgment_available
            && !retained.replacement_available
            && !retained.execution_available
    );
}
#[test]
fn exact_serialized_intent_and_terminal_are_history_without_authority() {
    let value = input();
    let round: FrozenInstallPublicationInput =
        serde_json::from_slice(&serde_json::to_vec(&value).unwrap()).unwrap();
    assert_eq!(round, value);
    let first = codec::encode_first(&round).unwrap();
    for terminal in [
        InstallJournalObservedState::StoppedBeforeReplacement,
        InstallJournalObservedState::RecoveryRequired,
    ] {
        let second = codec::encode_terminal(&round, &first.receipt, terminal).unwrap();
        let mut bytes = first.bytes.clone();
        bytes.extend(second.bytes);
        let observed = codec::inspect(Some(&bytes), value.request_id());
        assert_eq!(observed.state, terminal);
        assert_eq!(observed.valid_records, 2);
        assert_historical(&observed);
    }
}
#[test]
fn all_original_native_and_physical_bindings_change_the_exact_input_digest() {
    let value = input();
    for change in 0..12 {
        let mut changed = value.clone();
        match change {
            0 => changed.owner.core_instance = Uuid::new_v4(),
            1 => changed.owner.core_generation += 1,
            2 => changed.owner.preparation_nonce = Uuid::new_v4(),
            3 => changed.owner.preservation_nonce = Uuid::new_v4(),
            4 => changed.owner.artifact_sha256 = "d".repeat(64),
            5 => changed.journal.nonce = Uuid::new_v4(),
            6 => changed.journal.inode += 1,
            7 => changed.inputs.backup_package_digest = "e".repeat(64),
            8 => changed.inputs.preservation.source.inventory_sha256 = "f".repeat(64),
            9 => {
                changed
                    .inputs
                    .preparation
                    .tree
                    .as_mut()
                    .unwrap()
                    .inventory_sha256 = "0".repeat(64)
            }
            10 => changed.inputs.backup_migration_frozen = true,
            _ => changed.inputs.manifest.digest = "1".repeat(64),
        }
        assert!(codec::validate_input(&changed).is_err(), "case {change}");
        super::super::inputs::bind_digest(&mut changed.inputs).unwrap();
        assert_ne!(
            codec::publication_digest(&changed).unwrap(),
            value.publication_digest
        );
    }
}
#[test]
fn stale_or_foreign_uuid_input_cannot_be_encoded_even_with_new_outer_hash() {
    let value = input();
    for change in 0..5 {
        let mut changed = value.clone();
        match change {
            0 => changed.inputs.request_id = Uuid::new_v4(),
            1 => changed.inputs.preparation.request_id = Uuid::new_v4(),
            2 => changed.inputs.preservation.request_id = Uuid::new_v4(),
            3 => changed.inputs.recovery_backup.request_id = Uuid::new_v4(),
            _ => changed.owner.request_id = Uuid::nil(),
        }
        super::super::inputs::bind_digest(&mut changed.inputs).unwrap();
        changed.publication_digest = codec::publication_digest(&changed).unwrap();
        assert!(codec::encode_first(&changed).is_err());
    }
}
#[test]
fn exclusion_identity_is_bound_but_its_serialized_receipt_grants_no_lease() {
    let original = input();
    for change in 0..5 {
        let mut value = original.clone();
        match change {
            0 => value.journal.exclusion.request_id = Uuid::new_v4(),
            1 => value.journal.exclusion.operation_id = Uuid::nil(),
            2 => value.journal.exclusion.revision += 1,
            3 => value.journal.exclusion.intent_digest = "invalid".into(),
            _ => value.journal.exclusion.replacement_available = true,
        }
        value.publication_digest = codec::publication_digest(&value).unwrap();
        assert!(codec::encode_first(&value).is_err());
    }
    let mut changed = original.clone();
    changed.journal.exclusion.operation_id = Uuid::new_v4();
    assert!(codec::encode_first(&changed).is_err());
    assert_ne!(
        codec::publication_digest(&changed).unwrap(),
        original.publication_digest
    );
    let bytes = codec::encode_first(&original).unwrap().bytes;
    assert_historical(&codec::inspect(Some(&bytes), original.request_id()));
}
#[test]
fn every_truncated_prefix_stays_uncertain_and_cannot_be_reconciled_by_padding() {
    let value = input();
    let first = codec::encode_first(&value).unwrap();
    for end in 0..first.bytes.len() {
        let prefix = &first.bytes[..end];
        let observed = codec::inspect(Some(prefix), value.request_id());
        assert_eq!(
            observed.state,
            InstallJournalObservedState::MissingOrUncertain
        );
        assert!(fs::exact_bytes(&first.bytes, prefix).is_err());
        assert_historical(&observed);
    }
    fs::exact_bytes(&first.bytes, &first.bytes).unwrap();
    // This predicate confirms byte equality only; it cannot construct any owner.
    assert_historical(&codec::inspect(Some(&first.bytes), value.request_id()));
}
#[test]
fn changed_extra_or_missing_bytes_never_match_original_pending_append() {
    let value = input();
    let first = codec::encode_first(&value).unwrap();
    let mut changed = first.bytes.clone();
    changed[5] ^= 1;
    assert!(fs::exact_bytes(&first.bytes, &changed).is_err());
    let mut extra = first.bytes.clone();
    extra.push(0);
    assert!(fs::exact_bytes(&first.bytes, &extra).is_err());
    assert!(fs::exact_bytes(&[], &[]).is_err());
    assert_eq!(
        codec::inspect(None, value.request_id()).state,
        InstallJournalObservedState::MissingOrUncertain
    );
}
#[test]
fn foreign_terminal_and_repeated_intent_cannot_form_an_original_chain() {
    let a = input();
    let b = input();
    let first = codec::encode_first(&a).unwrap();
    let foreign = codec::encode_first(&b).unwrap();
    let terminal = codec::encode_terminal(
        &b,
        &foreign.receipt,
        InstallJournalObservedState::RecoveryRequired,
    )
    .unwrap();
    for suffix in [&first.bytes, &terminal.bytes] {
        let mut bytes = first.bytes.clone();
        bytes.extend(suffix);
        assert_eq!(
            codec::inspect(Some(&bytes), a.request_id()).state,
            InstallJournalObservedState::MissingOrUncertain
        );
    }
    assert_eq!(
        codec::inspect(Some(&first.bytes), b.request_id()).state,
        InstallJournalObservedState::MissingOrUncertain
    );
}
#[test]
fn two_record_limit_refuses_further_transitions_and_restart_authority() {
    let value = input();
    let first = codec::encode_first(&value).unwrap();
    let terminal = codec::encode_terminal(
        &value,
        &first.receipt,
        InstallJournalObservedState::RecoveryRequired,
    )
    .unwrap();
    assert!(codec::encode_terminal(
        &value,
        &terminal.receipt,
        InstallJournalObservedState::StoppedBeforeReplacement
    )
    .is_err());
    let mut bytes = first.bytes.clone();
    bytes.extend(&terminal.bytes);
    bytes.extend(&terminal.bytes);
    assert_eq!(
        codec::inspect(Some(&bytes), value.request_id()).state,
        InstallJournalObservedState::MissingOrUncertain
    );
    assert!(codec::encode_terminal(
        &value,
        &first.receipt,
        InstallJournalObservedState::IntentRecorded
    )
    .is_err());
}
#[test]
fn approval_and_replacement_claims_are_rejected_even_when_hashed_again() {
    for change in 0..5 {
        let mut value = input();
        match change {
            0 => value.approval_available = true,
            1 => value.replacement_available = true,
            2 => value.inputs.acknowledgment_available = true,
            3 => value.inputs.replacement_available = true,
            _ => value.inputs.execution_available = true,
        }
        super::super::inputs::bind_digest(&mut value.inputs).unwrap();
        value.publication_digest = codec::publication_digest(&value).unwrap();
        assert!(codec::encode_first(&value).is_err());
    }
}
#[test]
fn oversized_noncanonical_and_unknown_fields_are_bounded_historical_failures() {
    let value = input();
    let first = codec::encode_first(&value).unwrap();
    let mut json: serde_json::Value = serde_json::from_slice(&first.bytes[4..]).unwrap();
    let pretty = serde_json::to_vec_pretty(&json).unwrap();
    let mut noncanonical = (pretty.len() as u32).to_be_bytes().to_vec();
    noncanonical.extend(pretty);
    assert_eq!(
        codec::inspect(Some(&noncanonical), value.request_id()).valid_records,
        0
    );
    json["extraAuthority"] = serde_json::json!(true);
    let body = serde_json::to_vec(&json).unwrap();
    let mut bytes = (body.len() as u32).to_be_bytes().to_vec();
    bytes.extend(body);
    assert_eq!(
        codec::inspect(Some(&bytes), value.request_id()).state,
        InstallJournalObservedState::MissingOrUncertain
    );
    let mut oversized_header = ((MAX_RECORD + 1) as u32).to_be_bytes().to_vec();
    oversized_header.push(0);
    assert_eq!(
        codec::inspect(Some(&oversized_header), value.request_id()).valid_records,
        0
    );
    let oversized = vec![0; MAX_JOURNAL + 1];
    assert_eq!(
        codec::inspect(Some(&oversized), value.request_id()).valid_records,
        0
    );
}
