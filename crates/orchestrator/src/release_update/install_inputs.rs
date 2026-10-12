//! Exact live input join only. No acknowledgment, durable install journal,
//! replacement, restore or launch API is exposed by this preparation owner.
use super::*;
use crate::release_update::{BundleCompatibilityObservation, SchemaCompatibility};
use codeswitch_storage::{BackupSummary, VerifiedUpgradeBackup};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallInputCompatibilityBlocker {
    PreviousCapabilitiesMissing,
    CandidateCapabilitiesMissing,
    SourceSchemaMismatch,
    PreviousSchemaMismatch,
    CandidateSchemaContractMismatch,
    SchemaMigrationRequired,
    JournalFormatUnsupported,
    IndexFormatMismatch,
    RequestClaimFormatUnsupported,
    CanonicalChatEvidenceFormatUnsupported,
    ConversationAdmissionFormatUnsupported,
    MigrationFreezeUnsupported,
    ActivationCapabilityUnavailable,
    ManagedRecoveryCoverageUnproven,
}
/// Display bytes only. They cannot reconstruct the live previous/candidate,
/// original backup source, original dispatch guard, or an install permission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstallInputObservation {
    pub request_id: Uuid,
    pub digest: String,
    pub preparation: BundlePreparationReceipt,
    pub preservation: PreviousBundleReceipt,
    pub manifest: ReleaseReceipt,
    pub recovery_backup: BackupSummary,
    pub backup_package_digest: String,
    pub backup_journal_format: i64,
    pub backup_indexed_record_format: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_request_claim_archive_format: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_canonical_chat_evidence_format: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_conversation_admission_format: Option<i64>,
    pub backup_activation_authenticated: bool,
    pub backup_migration_frozen: bool,
    pub previous_capabilities: Option<BundleCompatibilityObservation>,
    pub candidate_capabilities: Option<BundleCompatibilityObservation>,
    pub compatibility_blockers: Vec<InstallInputCompatibilityBlocker>,
    pub acknowledgment_available: bool,
    pub replacement_available: bool,
    pub execution_available: bool,
}
/// Borrows every original owner through its private inspection closure. No
/// Clone/Deserialize or observation-based constructor exists. This object is
/// deliberately not a replacement capability even when compatibility matches.
pub struct PreparedInstallInputs<'a> {
    view: InstallInputObservation,
    inspect: Box<dyn Fn() -> Result<InstallInputObservation> + 'a>,
    owner: super::external::OwnerBinding,
    external_root: Box<ExternalRootCheck<'a>>,
}
type ExternalRootCheck<'a> = dyn Fn(&std::path::Path) -> Result<()> + 'a;
impl PreparedInstallInputs<'_> {
    pub(super) fn original_owner(&self) -> &super::external::OwnerBinding {
        &self.owner
    }
    pub(super) fn validate_external_root(&self, path: &std::path::Path) -> Result<()> {
        (self.external_root)(path)
    }
    pub fn observation(&self) -> &InstallInputObservation {
        &self.view
    }
    pub fn revalidate(&self) -> Result<()> {
        if (self.inspect)()? != self.view {
            return Err(refusal("original install inputs changed"));
        }
        Ok(())
    }
}
struct BackupFormats<'a> {
    summary: &'a BackupSummary,
    journal: i64,
    indexed: Option<i64>,
    request_claims: Option<i64>,
    canonical_chat_evidence: Option<i64>,
    conversation_admission: Option<i64>,
    activated: bool,
    frozen: bool,
}
fn blockers(
    backup: &BackupFormats<'_>,
    previous: Option<&BundleCompatibilityObservation>,
    candidate: Option<&BundleCompatibilityObservation>,
    schema: SchemaCompatibility,
    running_schema: u64,
) -> Vec<InstallInputCompatibilityBlocker> {
    use InstallInputCompatibilityBlocker::*;
    let mut out = BTreeSet::new();
    let source = backup.summary.schema_version;
    if source != running_schema {
        out.insert(SourceSchemaMismatch);
    }
    if backup.summary.format_version != 3
        || !backup.summary.managed_workspace_contents_included
        || backup.summary.execution_available
    {
        out.insert(ManagedRecoveryCoverageUnproven);
    }
    if schema.writes != source {
        out.insert(SchemaMigrationRequired);
    }
    if !schema.reads(source) {
        out.insert(CandidateSchemaContractMismatch);
    }
    if backup.frozen {
        out.insert(MigrationFreezeUnsupported);
    }
    if !matches!(backup.journal, 2 | 3) || backup.activated != (backup.journal == 3) {
        out.insert(JournalFormatUnsupported);
    }
    for (observation, missing, is_candidate) in [
        (previous, PreviousCapabilitiesMissing, false),
        (candidate, CandidateCapabilitiesMissing, true),
    ] {
        let Some(value) = observation else {
            out.insert(missing);
            continue;
        };
        let caps = &value.application;
        if is_candidate {
            if u64::from(caps.schema_max) != schema.writes
                || schema.reads_min < u64::from(caps.schema_min)
                || schema.reads_max > u64::from(caps.schema_max)
            {
                out.insert(CandidateSchemaContractMismatch);
            }
        } else if u64::from(caps.schema_max) != source || u64::from(caps.schema_min) > source {
            out.insert(PreviousSchemaMismatch);
        }
        if backup.indexed != Some(i64::from(caps.indexed_record_format)) {
            out.insert(IndexFormatMismatch);
        }
        if source >= 6
            && !backup
                .request_claims
                .and_then(|format| u32::try_from(format).ok())
                .is_some_and(|format| {
                    caps.recognized_request_claim_archive_formats
                        .as_ref()
                        .is_some_and(|formats| formats.contains(&format))
                })
        {
            out.insert(RequestClaimFormatUnsupported);
        }
        // The marker was introduced in schema 5. A missing marker or an older
        // binary's absent capability is not permission to open newer evidence.
        if (source >= 5 || backup.canonical_chat_evidence.is_some())
            && !backup
                .canonical_chat_evidence
                .and_then(|format| u32::try_from(format).ok())
                .is_some_and(|format| {
                    caps.recognized_canonical_chat_evidence_formats
                        .as_ref()
                        .is_some_and(|formats| formats.contains(&format))
                })
        {
            out.insert(CanonicalChatEvidenceFormatUnsupported);
        }
        // A previous application must preserve memory controls just as the
        // candidate does. Schema agreement cannot imply this reader support.
        if (source >= 5 || backup.conversation_admission.is_some())
            && !backup
                .conversation_admission
                .and_then(|format| u32::try_from(format).ok())
                .is_some_and(|format| {
                    caps.recognized_conversation_admission_formats
                        .as_ref()
                        .is_some_and(|formats| formats.contains(&format))
                })
        {
            out.insert(ConversationAdmissionFormatUnsupported);
        }
        if u32::try_from(backup.journal).is_err()
            || !caps
                .recognized_journal_formats
                .contains(&(backup.journal as u32))
            || (!backup.activated && i64::from(caps.default_journal_format) != backup.journal)
            || (backup.activated && i64::from(caps.activated_journal_format) != backup.journal)
        {
            out.insert(JournalFormatUnsupported);
        }
        if backup.activated && !caps.ordinary_activation_supported {
            out.insert(ActivationCapabilityUnavailable);
        }
    }
    out.into_iter().collect()
}
pub(super) fn bind_digest(value: &mut InstallInputObservation) -> Result<()> {
    value.digest.clear();
    let bytes = serde_json::to_vec(value).map_err(persist)?;
    if bytes.len() > 256 * 1024 {
        return Err(refusal("install input observation exceeds its bound"));
    }
    let mut hash = Sha256::new();
    hash.update(b"CodeSwitchOS\0install-input-observation\0v1\0");
    hash.update(bytes);
    value.digest = format!("{:x}", hash.finalize());
    Ok(())
}
fn inspect(
    previous: &PreservedPreviousBundle<'_, '_, '_>,
    backup: &VerifiedUpgradeBackup<'_, '_>,
    dispatch: &DispatchGuard<'_>,
) -> Result<InstallInputObservation> {
    let owner = &previous.owner;
    let service = &owner.preparation.service;
    backup
        .revalidate_with_dispatch(service.store, dispatch)
        .map_err(persist)?;
    previous.revalidate_with_dispatch(dispatch)?;
    let id = owner.request_id();
    if backup.request_id() != id
        || backup.summary().request_id != id
        || owner.claim.intent.preparation.request_id != id
        || owner.preparation.source.original.intent.request_id != id
        || owner.preparation.request_id() != id
    {
        return Err(refusal(
            "backup and retained bundles do not belong to the original update UUID",
        ));
    }
    let previous_caps = previous.compatibility_with_dispatch(dispatch)?;
    let candidate_caps = owner.preparation.compatibility_with_dispatch(dispatch)?;
    let manifest =
        storage::original_manifest(service.store, service.trust, &owner.claim.intent.manifest)?;
    let formats = BackupFormats {
        summary: backup.summary(),
        journal: backup.journal_format(),
        indexed: backup.indexed_record_format(),
        request_claims: backup.request_claim_archive_format(),
        canonical_chat_evidence: backup.canonical_chat_evidence_format(),
        conversation_admission: backup.conversation_admission_format(),
        activated: backup.archive_activation_authenticated(),
        frozen: backup.archive_migration_frozen(),
    };
    let compatibility_blockers = blockers(
        &formats,
        previous_caps.as_ref(),
        candidate_caps.as_ref(),
        manifest.envelope.payload.artifact.data_schema,
        owner.claim.intent.running_schema,
    );
    let mut result = InstallInputObservation {
        request_id: id,
        digest: String::new(),
        preparation: owner.claim.intent.preparation.clone(),
        preservation: previous.receipt().clone(),
        manifest: owner.claim.intent.manifest.clone(),
        recovery_backup: backup.summary().clone(),
        backup_package_digest: backup.package_binding_digest().map_err(persist)?,
        backup_journal_format: formats.journal,
        backup_indexed_record_format: formats.indexed,
        backup_request_claim_archive_format: formats.request_claims,
        backup_canonical_chat_evidence_format: formats.canonical_chat_evidence,
        backup_conversation_admission_format: formats.conversation_admission,
        backup_activation_authenticated: formats.activated,
        backup_migration_frozen: formats.frozen,
        previous_capabilities: previous_caps,
        candidate_capabilities: candidate_caps,
        compatibility_blockers,
        acknowledgment_available: false,
        replacement_available: false,
        execution_available: false,
    };
    bind_digest(&mut result)?;
    previous.revalidate_with_dispatch(dispatch)?;
    backup
        .revalidate_with_dispatch(service.store, dispatch)
        .map_err(persist)?;
    Ok(result)
}
impl PreservedPreviousBundle<'_, '_, '_> {
    pub fn prepare_install_inputs<'a>(
        &'a self,
        backup: &'a VerifiedUpgradeBackup<'_, '_>,
        dispatch: &'a DispatchGuard<'_>,
    ) -> Result<PreparedInstallInputs<'a>> {
        let inspect = move || inspect(self, backup, dispatch);
        let view = inspect()?;
        Ok(PreparedInstallInputs {
            view,
            inspect: Box::new(inspect),
            owner: super::external::binding(self),
            external_root: Box::new(move |path| {
                backup
                    .validate_external_journal_root(
                        self.owner.preparation.service.store,
                        dispatch,
                        path,
                    )
                    .map_err(persist)
            }),
        })
    }
}

#[cfg(test)]
#[path = "install_inputs_tests.rs"]
mod tests;
