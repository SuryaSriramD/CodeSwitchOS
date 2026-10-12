//! Enforce saved app disconnect/replacement on existing ordinary transports.
//! This is a narrowing connection fence, not qualification or spending admission.
use super::*;
use crate::execution::{CoreSession, ExecutionAuthority};
use crate::runtime_policy::{PolicyAuthMode, PolicyBinding};
use codeswitch_providers::connection::inspection::MeasuredExecutable;
use codeswitch_storage::{CommitInventory, NewEvent};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};

#[derive(Debug, Default)]
struct NativeContextPresence {
    learning: Option<String>,
    recall: Option<String>,
}
fn context_digest(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persistence)?)
    ))
}
fn check_context_presence(
    expected: Option<&String>,
    provided: Option<&String>,
    retain: bool,
) -> Result<()> {
    if expected != provided && !(expected.is_none() && provided.is_some() && retain) {
        return Err(Error::Permission(
            "The native original's bound context cannot be replaced or omitted.".into(),
        ));
    }
    Ok(())
}

struct LearningSubmission<'a> {
    prepared: &'a crate::learning_evaluation::PreparedLearningContext,
    blobs: &'a codeswitch_storage::BlobStore,
    retain: bool,
}

struct RecallSubmission<'a> {
    prepared: &'a crate::recall::PreparedRecallContext,
    blobs: &'a codeswitch_storage::BlobStore,
    retain: bool,
}

/// Frozen by the native owner before queueing a turn. No Deserialize: IPC and
/// historical receipts cannot replace the original observed binding.
#[derive(Debug, Clone)]
pub struct ProviderSubmissionBinding {
    provider: ProviderKind,
    connection: Option<ProviderConnection>,
    core_instance: Uuid,
    core_generation: u64,
    provenance: SubmissionProvenance,
    contexts: Arc<Mutex<NativeContextPresence>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SubmissionProvenance {
    original_request: Uuid,
    project: Uuid,
    provider: ProviderKind,
    connection: Option<ProviderConnection>,
    /// Native protocol pin; not claimed to be a measured --version response.
    expected_protocol_version: String,
    measured_runtime: MeasuredExecutable,
    policy: PolicyBinding,
    core_instance: Uuid,
    core_generation: u64,
}
impl ProviderSubmissionBinding {
    pub fn measured_runtime(&self) -> &MeasuredExecutable {
        &self.provenance.measured_runtime
    }
}
fn provenance_key(request: Uuid) -> String {
    format!("provider-submission.v2.{request}")
}
fn provenance_command(request: Uuid) -> String {
    format!("provider-submission:{request}")
}

fn current_core(service: &CoordinatorService, session: &CoreSession) -> Result<()> {
    let execution = ExecutionAuthority::new(&service.store).snapshot()?;
    if execution.core_instance != Some(session.instance())
        || execution.core_generation != session.generation()
    {
        return Err(Error::Permission(
            "The provider submission belongs to an earlier app lifecycle".into(),
        ));
    }
    Ok(())
}

fn saved_connection(
    service: &CoordinatorService,
    provider: ProviderKind,
) -> Result<Option<ProviderConnection>> {
    let mut matches = service
        .connections()?
        .connections
        .into_iter()
        .filter(|entry| entry.provider == provider);
    let selected = matches.next();
    if matches.next().is_some()
        || selected.as_ref().is_some_and(|entry| {
            !Uuid::parse_str(&entry.id).is_ok_and(|id| !id.is_nil())
                || entry.generation == 0
                || entry.account_fingerprint.len() != 64
                || !entry
                    .account_fingerprint
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
                || entry.version.is_empty()
                || entry.version.len() > 256
        })
    {
        return Err(Error::Persistence(
            "The saved provider binding is inconsistent; further input is blocked".into(),
        ));
    }
    Ok(selected)
}

impl CoordinatorService {
    /// New input requires a signed policy and a native executable measurement.
    /// An explicit app disconnect is authoritative even if the CLI is signed in.
    /// No native status check or automatic reconnect occurs in this method.
    pub fn prepare_provider_submission(
        &self,
        session: &CoreSession,
        provider: ProviderKind,
        original_request: Uuid,
        project: Uuid,
        expected_protocol_version: &str,
        runtime: &codeswitch_providers::qualification::RuntimeFileMeasurement,
    ) -> Result<ProviderSubmissionBinding> {
        let _gate = self.store.dispatch_guard().map_err(persistence)?;
        current_core(self, session)?;
        if original_request.is_nil() || project.is_nil() {
            return Err(Error::InvalidInput(
                "Provider submission requires its original request and project UUIDs".into(),
            ));
        }
        let lifecycle = crate::project_lifecycle::active_project_fence(&self.store, project)?;
        codeswitch_providers::qualification::verify_file_identity(runtime.runtime())
            .map_err(|e| Error::Permission(e.to_string()))?;
        let policy = crate::runtime_policy::storage::bind(
            &self.store,
            &_gate,
            self.runtime_policy_trust,
            provider,
            expected_protocol_version,
            PolicyAuthMode::ProviderSubscription,
        )?;
        let connection = saved_connection(self, provider)?;
        if connection
            .as_ref()
            .is_some_and(|entry| entry.status != ConnectionStatus::Connected)
        {
            return Err(Error::Permission("This provider is disconnected from CodeSwitchOS. Reconnect it in Connections before sending a new message.".into()));
        }
        let provenance = SubmissionProvenance {
            original_request,
            project,
            provider,
            connection: connection.clone(),
            expected_protocol_version: expected_protocol_version.into(),
            measured_runtime: runtime.runtime().clone(),
            policy,
            core_instance: session.instance(),
            core_generation: session.generation(),
        };
        let key = provenance_key(original_request);
        if let Some(prior) = self
            .store
            .authenticated_latest_projection(&key)
            .map_err(persistence)?
        {
            if prior.ownership
                != codeswitch_storage::InventoryOwnership::project(project.to_string())
                || prior.command_id != provenance_command(original_request)
                || prior.result.revision != 1
                || serde_json::from_value::<SubmissionProvenance>(prior.projection)
                    .map_err(persistence)?
                    != provenance
            {
                return Err(Error::Permission("The original provider submission provenance changed; this request cannot be resumed".into()));
            }
        } else {
            self.store.commit_with_inventory_with_dispatch(&_gate, &key, 0, &provenance_command(original_request),
                &serde_json::to_value(&provenance).map_err(persistence)?,
                &[NewEvent::new(project.to_string(), "providerSubmissionPolicyBound", serde_json::json!({"requestId":original_request,"policy":provenance.policy,"runtimeSha256":provenance.measured_runtime.sha256}))], &[], &[lifecycle.projection_guard], &CommitInventory::project(&project.to_string(),1)).map_err(persistence)?;
        }
        Ok(ProviderSubmissionBinding {
            provider,
            connection,
            core_instance: session.instance(),
            core_generation: session.generation(),
            provenance,
            contexts: Arc::new(Mutex::new(NativeContextPresence::default())),
        })
    }

    /// Serialize each bounded outbound write with saved connection changes.
    /// The closure must only perform the native nonblocking write; it must not
    /// await output or call another coordinator mutation while holding the gate.
    pub fn with_provider_submission<T>(
        &self,
        session: &CoreSession,
        binding: &ProviderSubmissionBinding,
        write: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        self.with_provider_submission_context(session, binding, None, None, write)
    }

    /// Attach the manifest to this original request. A retained manifest never
    /// reconstructs a native preparation or admits a restored request.
    pub fn bind_provider_learning_context(
        &self,
        session: &CoreSession,
        binding: &ProviderSubmissionBinding,
        prepared: &crate::learning_evaluation::PreparedLearningContext,
        blobs: &codeswitch_storage::BlobStore,
    ) -> Result<()> {
        self.with_provider_submission_context(
            session,
            binding,
            Some(LearningSubmission {
                prepared,
                blobs,
                retain: true,
            }),
            None,
            || Ok(()),
        )
    }

    /// Reauthenticate the selected sources and original manifest while holding
    /// the same actual Store guard as the nonblocking outbound write.
    pub fn with_provider_submission_learning<T>(
        &self,
        session: &CoreSession,
        binding: &ProviderSubmissionBinding,
        prepared: &crate::learning_evaluation::PreparedLearningContext,
        blobs: &codeswitch_storage::BlobStore,
        write: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        self.with_provider_submission_context(
            session,
            binding,
            Some(LearningSubmission {
                prepared,
                blobs,
                retain: false,
            }),
            None,
            write,
        )
    }

    /// Recall is retained for this same original submission only after exact
    /// native source revalidation. Historical manifests cannot recreate it.
    pub fn bind_provider_recall_context(
        &self,
        session: &CoreSession,
        binding: &ProviderSubmissionBinding,
        learning: &crate::learning_evaluation::PreparedLearningContext,
        recall: &crate::recall::PreparedRecallContext,
        blobs: &codeswitch_storage::BlobStore,
    ) -> Result<()> {
        self.with_provider_submission_context(
            session,
            binding,
            Some(LearningSubmission {
                prepared: learning,
                blobs,
                retain: false,
            }),
            Some(RecallSubmission {
                prepared: recall,
                blobs,
                retain: true,
            }),
            || Ok(()),
        )
    }
    pub fn with_provider_submission_recall<T>(
        &self,
        session: &CoreSession,
        binding: &ProviderSubmissionBinding,
        learning: &crate::learning_evaluation::PreparedLearningContext,
        recall: &crate::recall::PreparedRecallContext,
        blobs: &codeswitch_storage::BlobStore,
        write: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        self.with_provider_submission_context(
            session,
            binding,
            Some(LearningSubmission {
                prepared: learning,
                blobs,
                retain: false,
            }),
            Some(RecallSubmission {
                prepared: recall,
                blobs,
                retain: false,
            }),
            write,
        )
    }

    fn with_provider_submission_context<T>(
        &self,
        session: &CoreSession,
        binding: &ProviderSubmissionBinding,
        learning: Option<LearningSubmission<'_>>,
        recall: Option<RecallSubmission<'_>>,
        write: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let _gate = self.store.dispatch_guard().map_err(persistence)?;
        current_core(self, session)?;
        // Shared only by clones of this actual native original. No serialized
        // receipt, caller flag or reconstructed binding supplies this presence.
        let mut contexts = binding
            .contexts
            .lock()
            .map_err(|_| Error::Permission("Original context binding is unavailable.".into()))?;
        let learning_digest = learning
            .as_ref()
            .map(|v| context_digest(v.prepared.manifest()))
            .transpose()?;
        let recall_digest = recall
            .as_ref()
            .map(|v| context_digest(v.prepared.manifest()))
            .transpose()?;
        check_context_presence(
            contexts.learning.as_ref(),
            learning_digest.as_ref(),
            learning.as_ref().is_some_and(|v| v.retain),
        )?;
        check_context_presence(
            contexts.recall.as_ref(),
            recall_digest.as_ref(),
            recall.as_ref().is_some_and(|v| v.retain),
        )?;
        if binding.core_instance != session.instance()
            || binding.core_generation != session.generation()
        {
            return Err(Error::Permission(
                "The original provider submission is no longer active".into(),
            ));
        }
        let current = saved_connection(self, binding.provider)?;
        if current != binding.connection
            || current
                .as_ref()
                .is_some_and(|entry| entry.status != ConnectionStatus::Connected)
        {
            return Err(Error::Permission("The app provider connection was disconnected or replaced. No more input will be sent for this turn; inspect the original turn before starting again.".into()));
        }
        crate::project_lifecycle::active_project_fence(&self.store, binding.provenance.project)?;
        let proof = self
            .store
            .authenticated_latest_projection(&provenance_key(binding.provenance.original_request))
            .map_err(persistence)?
            .ok_or_else(|| {
                Error::Permission("Original provider submission provenance is unavailable".into())
            })?;
        if proof.ownership
            != codeswitch_storage::InventoryOwnership::project(
                binding.provenance.project.to_string(),
            )
            || proof.command_id != provenance_command(binding.provenance.original_request)
            || proof.result.revision != 1
            || serde_json::from_value::<SubmissionProvenance>(proof.projection)
                .map_err(persistence)?
                != binding.provenance
        {
            return Err(Error::Permission(
                "Original provider submission provenance changed".into(),
            ));
        }
        codeswitch_providers::qualification::verify_file_identity(
            &binding.provenance.measured_runtime,
        )
        .map_err(|e| Error::Permission(e.to_string()))?;
        crate::runtime_policy::storage::recheck(
            &self.store,
            &_gate,
            self.runtime_policy_trust,
            Some(&binding.provenance.policy),
            binding.provider,
            &binding.provenance.expected_protocol_version,
            PolicyAuthMode::ProviderSubscription,
        )?;
        if let Some(LearningSubmission {
            prepared,
            blobs,
            retain,
        }) = learning
        {
            crate::learning_evaluation::context::recheck(
                self,
                session,
                binding.provenance.project,
                prepared,
                blobs,
                &_gate,
            )?;
            if retain {
                crate::learning_evaluation::context::retain(
                    self,
                    binding.provenance.original_request,
                    prepared,
                    &_gate,
                )?;
            } else {
                crate::learning_evaluation::context::verify_retained(
                    self,
                    binding.provenance.original_request,
                    Some(prepared),
                    &_gate,
                )?;
            }
        } else {
            crate::learning_evaluation::context::verify_retained(
                self,
                binding.provenance.original_request,
                None,
                &_gate,
            )?;
        }
        if let Some(RecallSubmission {
            prepared,
            blobs,
            retain,
        }) = recall
        {
            crate::recall::recheck(
                self,
                session,
                binding.provenance.project,
                prepared,
                blobs,
                &_gate,
            )?;
            if retain {
                crate::recall::retain(self, binding.provenance.original_request, prepared, &_gate)?;
            } else {
                crate::recall::verify_retained(
                    self,
                    binding.provenance.original_request,
                    Some(prepared),
                    &_gate,
                )?;
            }
        } else {
            crate::recall::verify_retained(
                self,
                binding.provenance.original_request,
                None,
                &_gate,
            )?;
        }
        contexts.learning = learning_digest;
        contexts.recall = recall_digest;
        write()
    }
}

#[cfg(test)]
#[path = "provider_submission_tests.rs"]
mod tests;
