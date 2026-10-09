//! Preview/acknowledgment and durable inert intent only. No replacement producer.
use super::*;
use crate::release_update::{RollbackReferenceObservation, RollbackRequirement};
use codeswitch_storage::{BackupSummary, InspectedBackup, OfflineBackupAccess};
use sha2::{Digest, Sha256};

#[path = "install_journal.rs"]
mod log;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallIntentBlocker {
    PreviousBundlePreservationUnproven,
    PreviousBinaryCompatibilityUnproven,
    OriginalSourceBackupBindingUnproven,
    OriginalSourceLockHandoffUnproven,
    BackupSchemaMismatch,
    ManagedRecoveryCoverageUnproven,
    ReplacementOwnerUnavailable,
    LaunchHealthOwnerUnavailable,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallReplacementState {
    Unavailable,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallLaunchHealth {
    NotAssessed,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallIntentState {
    InertIntentRecorded,
}

/// Display/acknowledgment bytes. Deserialization creates no native authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstallIntentPreview {
    pub request_id: Uuid,
    pub preview_id: Uuid,
    pub preview_digest: String,
    pub preparation: BundlePreparationReceipt,
    pub manifest: ReleaseReceipt,
    pub previous_release_sequence: u64,
    pub previous_version: ReleaseVersion,
    pub candidate_version: ReleaseVersion,
    pub running_schema: u64,
    pub candidate_schema: u64,
    pub recovery_backup: BackupSummary,
    pub rollback_references: RollbackReferenceObservation,
    pub requires_pre_upgrade_restore: bool,
    pub blockers: Vec<InstallIntentBlocker>,
    pub replacement: InstallReplacementState,
    pub launch_health: InstallLaunchHealth,
    pub expires_at_ms: u64,
    pub execution_available: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstallIntentReceipt {
    pub request_id: Uuid,
    pub revision: u64,
    pub preview_digest: String,
    pub acknowledged_at_ms: u64,
    pub state: InstallIntentState,
    pub replacement: InstallReplacementState,
    pub launch_health: InstallLaunchHealth,
    pub execution_available: bool,
}
/// Native, one-use acknowledgment of one retained preview, not install consent
/// transferable to a later preview or a replacement/launch capability.
pub struct InstallIntentAcknowledgment {
    request_id: Uuid,
    preview_id: Uuid,
    preview_digest: String,
    owner_nonce: Uuid,
}
pub struct InertInstallIntent<'p, 's> {
    preparation: &'p mut BundlePreparation<'s>,
    backup_access: &'p OfflineBackupAccess,
    backup: &'p InspectedBackup,
    preview: InstallIntentPreview,
    prior: Option<log::Record>,
    deadline: Instant,
    pending: Option<log::Record>,
    persistence_attempted: bool,
}
fn digest(view: &InstallIntentPreview) -> Result<String> {
    let mut view = view.clone();
    view.preview_digest.clear();
    let mut hash = Sha256::new();
    hash.update(b"CodeSwitchOS\0inert-install-preview\0v1\0");
    hash.update(serde_json::to_vec(&view).map_err(persist)?);
    Ok(format!("{:x}", hash.finalize()))
}
fn blockers(summary: &BackupSummary, schema: u64) -> Vec<InstallIntentBlocker> {
    use InstallIntentBlocker::*;
    let mut result = vec![
        PreviousBundlePreservationUnproven,
        PreviousBinaryCompatibilityUnproven,
        OriginalSourceBackupBindingUnproven,
        OriginalSourceLockHandoffUnproven,
        ReplacementOwnerUnavailable,
        LaunchHealthOwnerUnavailable,
    ];
    if summary.schema_version != schema {
        result.push(BackupSchemaMismatch);
    }
    if summary.format_version < 3 || !summary.managed_workspace_contents_included {
        result.push(ManagedRecoveryCoverageUnproven);
    }
    result
}

impl<'s> BundlePreparation<'s> {
    /// A resource observation from the live original candidate. Missing legacy
    /// metadata remains unproven; no binary is run to discover capabilities.
    pub fn compatibility_with_dispatch(
        &self,
        dispatch: &codeswitch_storage::DispatchGuard<'_>,
    ) -> Result<Option<crate::release_update::BundleCompatibilityObservation>> {
        use crate::release_update::{bundle_policy as policy, compatibility};
        use std::io::Read;
        let original = self.verified_install_input_with_dispatch(dispatch)?;
        let tree = self
            .tree
            .as_ref()
            .ok_or_else(|| refusal("original candidate tree absent"))?;
        let value = if let Some(mut resource) =
            tree.compatibility_file(compatibility::RESOURCE, compatibility::MAX_RESOURCE)?
        {
            let mut bytes = Vec::new();
            resource
                .by_ref()
                .take(compatibility::MAX_RESOURCE + 1)
                .read_to_end(&mut bytes)
                .map_err(persist)?;
            let app = tree
                .compatibility_file(policy::MAIN, policy::MAX_FILE)?
                .ok_or_else(|| refusal("original candidate app absent"))?;
            let helper = tree
                .compatibility_file(policy::HELPER, policy::MAX_FILE)?
                .ok_or_else(|| refusal("original candidate helper absent"))?;
            Some(compatibility::match_resource(
                &bytes,
                &app,
                &helper,
                original.intent.version,
            )?)
        } else {
            None
        };
        self.verified_install_input_with_dispatch(dispatch)?;
        Ok(value)
    }
    /// Additive native preflight. The caller supplies the original offline access
    /// owner and its sealed inspected package; no serialized summary is accepted.
    pub fn preview_install_intent<'p>(
        &'p mut self,
        session: &CoreSession,
        backup_access: &'p OfflineBackupAccess,
        backup: &'p InspectedBackup,
    ) -> Result<InertInstallIntent<'p, 's>> {
        if session.instance() != self.claim.intent.core_instance
            || session.generation() != self.claim.intent.core_generation
        {
            return Err(refusal(
                "installation preview belongs to a different original core",
            ));
        }
        let record = self.verified_install_input()?;
        backup_access
            .verify_inspected(backup)
            .map_err(|_| refusal("original recovery package changed or is unavailable"))?;
        let summary = backup.summary().clone();
        if summary.execution_available || summary.request_id.is_nil() {
            return Err(refusal("recovery evidence is not inert"));
        }
        let (prior, plan, rollback) = {
            let _gate = self.service.store.dispatch_guard().map_err(persist)?;
            if log::original(self.service.store, self.service.trust, self.request_id())?.is_some() {
                return Err(refusal(
                    "original installation intent already exists; inspect it",
                ));
            }
            let prior = log::latest(self.service.store, self.service.trust)?;
            if prior
                .as_ref()
                .is_some_and(|v| v.retained.len() >= log::MAX_RETAINED)
            {
                return Err(refusal("installation intent retention is full"));
            }
            storage::current_for_staging(&self.service, &record.intent.manifest)?;
            let manifest = storage::original_manifest(
                self.service.store,
                self.service.trust,
                &record.intent.manifest,
            )?;
            let plan = crate::release_update::planning::plan(
                &manifest.envelope.payload,
                record.intent.manifest.clone(),
                &self.service.installed,
                None,
            )?;
            let rollback = self.source.original.intent.rollback.clone();
            (prior, plan, rollback)
        };
        let mut preview = InstallIntentPreview {
            request_id: self.request_id(),
            preview_id: Uuid::new_v4(),
            preview_digest: String::new(),
            preparation: record.receipt,
            manifest: record.intent.manifest,
            previous_release_sequence: self.service.installed.release_sequence,
            previous_version: self.service.installed.version,
            candidate_version: plan.version,
            running_schema: plan.current_data_schema,
            candidate_schema: plan.artifact.data_schema.writes,
            requires_pre_upgrade_restore: plan.rollback_requirement
                == RollbackRequirement::AuthenticatedPreUpgradeBackupRestore,
            blockers: blockers(&summary, plan.current_data_schema),
            recovery_backup: summary,
            rollback_references: rollback,
            replacement: InstallReplacementState::Unavailable,
            launch_health: InstallLaunchHealth::NotAssessed,
            expires_at_ms: crate::release_update::now() + 300_000,
            execution_available: false,
        };
        preview.preview_digest = digest(&preview)?;
        if serde_json::to_vec(&preview).map_err(persist)?.len() > 64 * 1024 {
            return Err(refusal("installation preview exceeds its metadata bound"));
        }
        Ok(InertInstallIntent {
            preparation: self,
            backup_access,
            backup,
            preview,
            prior,
            deadline: Instant::now() + Duration::from_secs(300),
            pending: None,
            persistence_attempted: false,
        })
    }
    pub(super) fn verified_install_input(&self) -> Result<journal::Record> {
        let dispatch = self.service.store.dispatch_guard().map_err(persist)?;
        self.verified_install_input_with_dispatch(&dispatch)
    }
    /// Read-only revalidation for a backup/installer retaining the original
    /// dispatch exclusion. This is neither backup nor replacement authority.
    pub fn revalidate_with_dispatch(
        &self,
        dispatch: &codeswitch_storage::DispatchGuard<'_>,
    ) -> Result<()> {
        self.verified_install_input_with_dispatch(dispatch)
            .map(|_| ())
    }
    pub(super) fn verified_install_input_with_dispatch(
        &self,
        dispatch: &codeswitch_storage::DispatchGuard<'_>,
    ) -> Result<journal::Record> {
        self.service
            .store
            .validate_dispatch_guard(dispatch)
            .map_err(persist)?;
        let record = self
            .pending
            .as_ref()
            .filter(|r| {
                r.receipt.status == BundlePreparationStatus::Verified
                    && self.completed == bundle_commands::CHECKS
            })
            .ok_or_else(|| {
                refusal("installation preview requires the original live verified preparation")
            })?;
        let original_gate = Gate {
            service: &self.service,
            claim: record,
            stop: &self.source.stop,
            deadline: Instant::now() + Duration::from_secs(300),
            live_download: self.source.live_download(),
        };
        let gate = WithDispatch {
            gate: &original_gate,
            dispatch,
        };
        gate.check()?;
        self.source
            .revalidate_with_dispatch(&self.service, dispatch, original_gate.deadline)?;
        let observed = self
            .tree
            .as_ref()
            .ok_or_else(|| refusal("original verified tree descriptor is absent"))?
            .verify(self.source.directory, &gate)?;
        if record.receipt.tree.as_ref() != Some(&observed) {
            return Err(refusal("original verified tree no longer matches"));
        }
        Ok(record.clone())
    }
}
impl InertInstallIntent<'_, '_> {
    pub fn preview(&self) -> &InstallIntentPreview {
        &self.preview
    }
    /// Call only for an explicit native confirmation of this exact displayed
    /// preview. This acknowledges recording an inert intent, never replacement.
    pub fn acknowledge_exact_preview(
        &self,
        displayed: &InstallIntentPreview,
    ) -> Result<InstallIntentAcknowledgment> {
        self.fresh()?;
        if displayed != &self.preview {
            return Err(refusal("installation preview acknowledgment differs"));
        }
        Ok(InstallIntentAcknowledgment {
            request_id: self.preview.request_id,
            preview_id: self.preview.preview_id,
            preview_digest: self.preview.preview_digest.clone(),
            owner_nonce: self.preparation.claim.intent.owner_nonce,
        })
    }
    fn fresh(&self) -> Result<()> {
        if self.pending.is_some()
            || Instant::now() >= self.deadline
            || crate::release_update::now() >= self.preview.expires_at_ms
            || self.preparation.source.stop.is_cancelled()
        {
            return Err(refusal(
                "original installation preview is spent, stopped or expired",
            ));
        }
        Ok(())
    }
    fn check_inputs(&self) -> Result<()> {
        if Instant::now() >= self.deadline
            || crate::release_update::now() >= self.preview.expires_at_ms
        {
            return Err(refusal("original installation preview expired"));
        }
        let original = self.preparation.verified_install_input()?;
        if original.receipt != self.preview.preparation {
            return Err(refusal("original preparation changed"));
        }
        self.backup_access
            .verify_inspected(self.backup)
            .map_err(|_| refusal("original recovery package no longer authenticates"))?;
        if self.backup.summary() != &self.preview.recovery_backup {
            return Err(refusal("original recovery summary differs"));
        }
        if Instant::now() >= self.deadline
            || crate::release_update::now() >= self.preview.expires_at_ms
            || self.preparation.source.stop.is_cancelled()
        {
            return Err(refusal(
                "original installation preflight expired or stopped",
            ));
        }
        Ok(())
    }
    pub fn record(
        &mut self,
        acknowledgment: InstallIntentAcknowledgment,
    ) -> Result<InstallIntentReceipt> {
        self.fresh()?;
        if acknowledgment.request_id != self.preview.request_id
            || acknowledgment.preview_id != self.preview.preview_id
            || acknowledgment.preview_digest != self.preview.preview_digest
            || acknowledgment.owner_nonce != self.preparation.claim.intent.owner_nonce
        {
            return Err(refusal("acknowledgment belongs to another native preview"));
        }
        self.check_inputs()?;
        let revision = self.prior.as_ref().map_or(1, |v| v.receipt.revision + 1);
        let mut retained = self
            .prior
            .as_ref()
            .map_or_else(Vec::new, |v| v.retained.clone());
        retained.push(log::Seen {
            request_id: self.preview.request_id,
            revision,
            preview_digest: self.preview.preview_digest.clone(),
        });
        self.pending = Some(log::Record {
            preview: self.preview.clone(),
            receipt: InstallIntentReceipt {
                request_id: self.preview.request_id,
                revision,
                preview_digest: self.preview.preview_digest.clone(),
                acknowledged_at_ms: crate::release_update::now(),
                state: InstallIntentState::InertIntentRecorded,
                replacement: InstallReplacementState::Unavailable,
                launch_health: InstallLaunchHealth::NotAssessed,
                execution_available: false,
            },
            retained,
        });
        self.persist()
    }
    fn persist(&mut self) -> Result<InstallIntentReceipt> {
        let pending = self
            .pending
            .as_ref()
            .ok_or_else(|| refusal("original installation acknowledgment is absent"))?;
        let store = self.preparation.service.store;
        let trust = self.preparation.service.trust;
        {
            let _gate = store.dispatch_guard().map_err(persist)?;
            if let Some(saved) = log::original(store, trust, self.preview.request_id)? {
                return if self.persistence_attempted && &saved == pending {
                    Ok(saved.receipt)
                } else {
                    Err(refusal("original installation intent differs"))
                };
            }
        }
        self.check_inputs()?;
        let gate = store.dispatch_guard().map_err(persist)?;
        if log::original(store, trust, self.preview.request_id)?.is_some()
            || log::latest(store, trust)? != self.prior
        {
            return Err(refusal("installation intent changed before recording"));
        }
        // Recheck core/manifest/original terminal immediately in the same gate
        // as the metadata commit. No replacement/launch effect exists here.
        let expected = self
            .preparation
            .pending
            .as_ref()
            .ok_or_else(|| refusal("original preparation missing"))?;
        if journal::original(store, trust, self.preview.request_id)?.as_ref() != Some(expected)
            || journal::latest(store, trust)?.as_ref() != Some(expected)
            || self.preparation.source.stop.is_cancelled()
            || Instant::now() >= self.deadline
            || crate::release_update::now() >= self.preview.expires_at_ms
        {
            return Err(refusal("original preparation changed before intent commit"));
        }
        let snapshot = ExecutionAuthority::new(store).snapshot()?;
        if snapshot.core_instance != Some(expected.intent.core_instance)
            || snapshot.core_generation != expected.intent.core_generation
        {
            return Err(refusal("installation intent core changed"));
        }
        storage::current_for_staging(&self.preparation.service, &self.preview.manifest)?;
        self.persistence_attempted = true;
        log::commit(store, &gate, pending)?;
        fault(1)?;
        if log::original(store, trust, self.preview.request_id)?.as_ref() != Some(pending) {
            return Err(refusal("original installation intent was not observed"));
        }
        Ok(pending.receipt.clone())
    }
    /// Exact frozen metadata only; never repeats extraction or any installation.
    pub fn recover_original_result(&mut self) -> Result<InstallIntentReceipt> {
        self.persist()
    }
    pub fn stop(&self) {
        self.preparation.source.stop.cancel();
    }
}
impl ReleaseUpdateService<'_> {
    pub fn inspect_install_intent(
        &self,
        id: Uuid,
    ) -> Result<Option<(InstallIntentPreview, InstallIntentReceipt)>> {
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        Ok(log::original(self.store, self.trust, id)?.map(|r| (r.preview, r.receipt)))
    }
}
#[cfg(not(test))]
fn fault(_: u8) -> Result<()> {
    Ok(())
}
#[cfg(test)]
thread_local! {static FAULT:std::cell::Cell<u8>=const{std::cell::Cell::new(0)};}
#[cfg(test)]
fn fault(n: u8) -> Result<()> {
    if FAULT.get() == n {
        FAULT.set(0);
        Err(persist("synthetic installation intent lost ACK"))
    } else {
        Ok(())
    }
}

#[cfg(all(test, target_os = "macos"))]
#[path = "install_tests.rs"]
mod tests;
