//! Versioned, immutable cross-provider checkpoints and native activation gates.
//! A model report is never writer authority or proof of descendant settlement.
use super::*;
use codeswitch_orchestrator::working_copy::WorkingCopyBinding;
use codeswitch_storage::BlobRef;
use codeswitch_workspace::source_control::{GitEngine, ScmLayer};
use codeswitch_workspace::{agent_copy::capture_baseline, Snapshot, SnapshotLimits};
use sha2::{Digest, Sha256};

#[path = "direct_chat_checkpoint_evidence.rs"]
pub(crate) mod checkpoint_evidence;

const MAX_HANDOFFS: usize = 32;
const MAX_RECEIPTS: usize = 128;
fn limits() -> SnapshotLimits {
    SnapshotLimits {
        max_file_bytes: 8 * 1024 * 1024,
        max_total_bytes: 48 * 1024 * 1024,
        max_files: 20_000,
    }
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn core_error(message: impl ToString) -> codeswitch_orchestrator::Error {
    codeswitch_orchestrator::Error::InvalidState(message.to_string())
}
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DenialPolicy {
    pub commands: bool,
    pub file_writes: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContinuationCheckpoint {
    pub command_id: String,
    pub source_conversation_id: String,
    pub source_provider: ChatProvider,
    pub source_updated_at: u64,
    pub target_provider: ChatProvider,
    pub content: String,
    pub digest: String,
    pub omitted_turns: usize,
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub handoff_id: Option<String>,
    #[serde(default)]
    pub denials: DenialPolicy,
    #[serde(default)]
    pub verified_account: Option<String>,
    #[serde(default)]
    pub verified_runtime: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewRequest {
    pub project_id: String,
    pub conversation_id: String,
    pub target_provider: ChatProvider,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateRequest {
    pub project_id: String,
    pub conversation_id: String,
    pub target_provider: ChatProvider,
    pub digest: String,
    pub command_id: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum VerificationState {
    Required,
    Running,
    Verified,
    Disagreed,
    Cancelled,
    Unavailable,
    RecoveryRequired,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Verification {
    pub state: VerificationState,
    pub reason: Option<String>,
    pub command_id: Option<String>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub source_conversation_id: String,
    pub source_provider: ChatProvider,
    pub target_provider: ChatProvider,
    pub content: String,
    pub digest: String,
    pub omitted_turns: usize,
    pub working_copy_id: String,
    pub schema_version: u32,
    pub handoff_id: Option<String>,
    pub verification: Verification,
    pub omissions: Vec<String>,
    pub blocked_reasons: Vec<String>,
    pub activation: Option<ActivationReceipt>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivationReceipt {
    pub command_id: String,
    pub conversation_id: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SettlementScope {
    NoSubmission,
    ProcessGroupOnly,
    ContainedEffects,
    Unknown,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SourceSettlement {
    pub scope: SettlementScope,
    pub launched: bool,
    pub submitted: bool,
    pub failure_class: Option<provider::FailureClass>,
    pub settled: bool,
    pub run_id: String,
    pub working_copy: WorkingCopyBinding,
}
impl SourceSettlement {
    pub(super) fn from_outcome(
        outcome: &Result<provider::Outcome>,
        writer: &DirectChatWriter,
    ) -> Self {
        let settled = outcome.as_ref().is_ok_and(|v| v.settled) && writer.verify().is_ok();
        let scope = match outcome {
            Ok(v) if settled && !v.launched && !v.submitted => SettlementScope::NoSubmission,
            Ok(_) if settled => SettlementScope::ProcessGroupOnly,
            _ => SettlementScope::Unknown,
        };
        Self {
            scope,
            launched: outcome.as_ref().map_or(true, |v| v.launched),
            submitted: outcome.as_ref().map_or(true, |v| v.submitted),
            settled,
            failure_class: outcome.as_ref().ok().and_then(|v| v.failure_class.clone()),
            run_id: writer.run_id.to_string(),
            working_copy: writer.working_copy.clone(),
        }
    }
    fn allows_handoff(&self) -> bool {
        self.settled
            && (!matches!(self.scope, SettlementScope::NoSubmission)
                || (!self.launched && !self.submitted))
            && matches!(
                self.scope,
                SettlementScope::NoSubmission | SettlementScope::ContainedEffects
            )
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct HandoffRecord {
    id: String,
    project_id: String,
    source_id: String,
    source_provider: ChatProvider,
    source_updated_at: u64,
    source_digest: String,
    target_provider: ChatProvider,
    binding: WorkingCopyBinding,
    snapshot: BlobRef,
    repository_id: String,
    state_token: String,
    content: String,
    digest: String,
    omitted_turns: usize,
    verification: Verification,
    omissions: Vec<String>,
    blocked_reasons: Vec<String>,
    denials: DenialPolicy,
    source_settlement: Option<SourceSettlement>,
    target_identity: Option<NativeSession>,
    #[serde(default)]
    verification_owner_settled: bool,
    commands: BTreeMap<String, String>,
    activated_conversation: Option<String>,
}
impl HandoffRecord {
    fn reusable(&self) -> bool {
        !self.verification_owner_settled
            || matches!(
                self.verification.state,
                VerificationState::Required
                    | VerificationState::Running
                    | VerificationState::Verified
                    | VerificationState::RecoveryRequired
            )
    }
    fn preview(&self) -> Preview {
        Preview {
            source_conversation_id: self.source_id.clone(),
            source_provider: self.source_provider,
            target_provider: self.target_provider,
            content: self.content.clone(),
            digest: self.digest.clone(),
            omitted_turns: self.omitted_turns,
            working_copy_id: self.binding.working_copy_id.clone(),
            schema_version: 2,
            handoff_id: Some(self.id.clone()),
            verification: self.verification.clone(),
            omissions: self.omissions.clone(),
            blocked_reasons: self.blocked_reasons.clone(),
            activation: self.activated_conversation.as_ref().and_then(|id| {
                self.commands
                    .iter()
                    .find(|(_, kind)| kind.as_str() == "create")
                    .map(|(command, _)| ActivationReceipt {
                        command_id: command.clone(),
                        conversation_id: id.clone(),
                    })
            }),
        }
    }
    fn matches(&self, request: &CreateRequest) -> bool {
        self.project_id == request.project_id
            && self.source_id == request.conversation_id
            && self.target_provider == request.target_provider
            && self.digest == request.digest
    }
}
/// Availability is native build capability, not persisted user policy or renderer input.
const FAILOVER_UNAVAILABLE: &str = "Automatic failover is unavailable: this build has no qualified source containment receipt or authorized, spending-admitted read-only verifier.";
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FailoverPolicy {
    pub enabled: bool,
    pub revision: u64,
    pub max_automatic_attempts: u8,
    pub unavailable_reason: Option<String>,
}
impl Default for FailoverPolicy {
    fn default() -> Self {
        SavedFailoverPolicy::default().status()
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SavedFailoverPolicy {
    enabled: bool,
    revision: u64,
    max_automatic_attempts: u8,
}
impl Default for SavedFailoverPolicy {
    fn default() -> Self {
        Self {
            enabled: false,
            revision: 0,
            max_automatic_attempts: 1,
        }
    }
}
impl SavedFailoverPolicy {
    pub(super) fn status(&self) -> FailoverPolicy {
        FailoverPolicy {
            enabled: self.enabled,
            revision: self.revision,
            max_automatic_attempts: 1,
            unavailable_reason: Some(FAILOVER_UNAVAILABLE.into()),
        }
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PolicyRecord {
    pub policy: SavedFailoverPolicy,
    receipts: BTreeMap<String, PolicyReceipt>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PolicyReceipt {
    enabled: bool,
    expected_revision: u64,
    result: SavedFailoverPolicy,
}
fn apply_policy(
    record: &mut PolicyRecord,
    request: &PolicyRequest,
    unavailable: Option<&str>,
) -> Result<FailoverPolicy> {
    if let Some(saved) = record.receipts.get(&request.command_id) {
        if saved.enabled != request.enabled || saved.expected_revision != request.expected_revision
        {
            return Err("Policy command identity names a different request".into());
        }
        return Ok(saved.result.status());
    }
    if request.enabled {
        if let Some(reason) = unavailable {
            return Err(reason.into());
        }
    }
    if record.policy.revision != request.expected_revision {
        return Err("The project failover policy changed. Refresh it before saving.".into());
    }
    if record.receipts.len() >= MAX_RECEIPTS {
        return Err("Retained policy command history is full".into());
    }
    record.policy = SavedFailoverPolicy {
        enabled: request.enabled,
        revision: record
            .policy
            .revision
            .checked_add(1)
            .ok_or("Policy revision exhausted")?,
        max_automatic_attempts: 1,
    };
    let result = record.policy.clone();
    record.receipts.insert(
        request.command_id.clone(),
        PolicyReceipt {
            enabled: request.enabled,
            expected_revision: request.expected_revision,
            result: result.clone(),
        },
    );
    Ok(result.status())
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PolicyRequest {
    pub project_id: String,
    pub command_id: String,
    pub enabled: bool,
    pub expected_revision: u64,
}
pub(super) fn recover_interrupted(journal: &mut Journal) -> bool {
    let mut changed = false;
    for record in journal.handoffs.values_mut() {
        if matches!(
            record.verification.state,
            VerificationState::Running | VerificationState::Verified
        ) {
            record.verification.state = VerificationState::RecoveryRequired;
            record.verification.reason = Some("The native lifecycle restarted. Retained verification is historical evidence and cannot restore process ownership, spending admission, or activation authority.".into());
            record.verification_owner_settled = false;
            changed = true;
        }
    }
    // A restored/reopened journal is never a producer of current process authority.
    // A future native reconciliation service must bind any new proof to this core.
    for receipt in journal.source_settlements.values_mut() {
        if receipt.scope != SettlementScope::Unknown || receipt.settled {
            receipt.scope = SettlementScope::Unknown;
            receipt.settled = false;
            changed = true;
        }
    }
    changed
}

pub(super) fn reference(source: &Conversation, target: ChatProvider) -> Result<(String, usize)> {
    if source.provider == target {
        return Err("Continue in this provider's existing native session.".into());
    }
    if (source.turns.is_empty() && source.legacy_history.is_none())
        || source.turns.iter().any(|t| t.phase.active())
    {
        return Err("Finish or stop the source response before preparing a handoff.".into());
    }
    // Preserve every retained objective, constraint, request, Skill reference, action
    // and inherited checkpoint. A bounded refusal is preferable to partial authority.
    let context = serde_json::to_string(&serde_json::json!({
        "source": source.id, "title": source.title, "sourceUpdatedAt": source.updated_at,
        "provider": source.provider, "workingCopy": source.working_copy,
        "importedReference": source.legacy_history, "inheritedCheckpoint": source.checkpoint,
        "turns": source.turns,
    }))
    .map_err(|e| e.to_string())?;
    if context.len() > 64 * 1024 {
        return Err("The complete retained conversation exceeds the 64 KiB checkpoint context bound. No partial handoff was accepted.".into());
    }
    codeswitch_storage::screen_bytes(context.as_bytes()).map_err(|_| "Known credential content was detected in conversation evidence; no checkpoint was exposed".to_string())?;
    Ok((context, 0))
}
fn credential_path(path: &str) -> bool {
    path.split('/').any(|part| {
        matches!(
            part,
            ".env" | ".credentials.json" | "auth.json" | "id_rsa" | "id_ed25519"
        ) || part.ends_with(".pem")
            || part.ends_with(".p12")
            || part.ends_with(".key")
            || (part.starts_with(".env.")
                && !matches!(part, ".env.example" | ".env.sample" | ".env.template"))
    })
}
fn denial_policy(source: &Conversation) -> DenialPolicy {
    let mut policy = source
        .checkpoint
        .as_ref()
        .map(|p| p.denials.clone())
        .unwrap_or_default();
    for request in source.turns.iter().flat_map(|turn| &turn.requests) {
        if matches!(
            request.response,
            Some(RequestReply::Approval {
                decision: provider::ApprovalDecision::Decline
            })
        ) {
            policy.commands |= request.kind == "command";
            policy.file_writes |= request.kind == "file";
        }
    }
    policy
}
impl ChatService {
    /// Read retained action identities without capturing files or admitting any
    /// execution. Drafts and later source/file drift must not hide a lost reply.
    pub(super) fn continuation_receipt(&self, request: PreviewRequest) -> Result<Option<Preview>> {
        uuid(&request.project_id)?;
        uuid(&request.conversation_id)?;
        self.project(&request.project_id, true)?;
        let inner = self
            .inner
            .lock()
            .map_err(|_| "Conversation history is unavailable")?;
        if !inner.journal.conversations.iter().any(|source| {
            source.id == request.conversation_id
                && source.project_id == request.project_id
                && source.provider != request.target_provider
        }) {
            return Err("Source conversation is not in this project or provider".into());
        }
        Ok(inner
            .journal
            .handoffs
            .values()
            .filter(|record| {
                record.project_id == request.project_id
                    && record.source_id == request.conversation_id
                    && record.target_provider == request.target_provider
                    && (record.activated_conversation.is_some()
                        || (record.reusable() && record.verification.command_id.is_some()))
            })
            .max_by_key(|record| (record.source_updated_at, &record.id))
            .map(HandoffRecord::preview))
    }
    pub(super) fn continuation_preview(&self, request: PreviewRequest) -> Result<Preview> {
        uuid(&request.project_id)?;
        uuid(&request.conversation_id)?;
        self.project(&request.project_id, true)?;
        let (source, settlement, existing, prior_uncertain) = {
            let inner = self
                .inner
                .lock()
                .map_err(|_| "Conversation history is unavailable")?;
            let source = inner
                .journal
                .conversations
                .iter()
                .find(|c| c.id == request.conversation_id && c.project_id == request.project_id)
                .cloned()
                .ok_or("Source conversation is not in this project")?;
            let settlement = source
                .turns
                .last()
                .and_then(|t| inner.journal.source_settlements.get(&t.id))
                .cloned();
            let existing = inner
                .journal
                .handoffs
                .values()
                .filter(|r| {
                    r.source_id == source.id
                        && r.project_id == request.project_id
                        && r.target_provider == request.target_provider
                })
                .cloned()
                .collect::<Vec<_>>();
            let prior_uncertain = source_lineage_uncertain(&inner.journal, &source);
            (source, settlement, existing, prior_uncertain)
        };
        if let Some(record) = existing
            .iter()
            .find(|record| !record.verification_owner_settled)
        {
            // A changed source or new command cannot supersede uncertain execution.
            return Ok(record.preview());
        }
        let (context, omitted) = reference(&source, request.target_provider)?;
        let source_digest = hash(context.as_bytes());
        for record in existing {
            if record.reusable()
                && (!prior_uncertain || !record.blocked_reasons.is_empty())
                && record.source_digest == source_digest
                && self.check_handoff_snapshot(&record).is_ok()
            {
                return Ok(record.preview());
            }
        }
        let binding = match &source.working_copy {
            Some(binding) => binding.clone(),
            None => {
                self.backend
                    .service
                    .resolve_working_copy(
                        &self.backend.session,
                        uuid(&request.project_id)?,
                        "original",
                    )
                    .map_err(|e| e.to_string())?
                    .binding
            }
        };
        let captured=self.backend.service.with_settled_working_copy(&self.backend.session,&binding,|root|{
            let baseline=capture_baseline(root,limits()).map_err(core_error)?;let engine=GitEngine::discover().map_err(core_error)?;let repo=engine.open(root).map_err(core_error)?;let status=engine.status(&repo).map_err(core_error)?;
            if status.entries.len()>128 {return Err(core_error("The checkpoint has more than 128 changed paths. Reduce the handoff scope."));}
            let mut diffs=Vec::new();let mut bytes=0usize;
            for entry in &status.entries {for layer in [ScmLayer::Staged,ScmLayer::Working] {let diff=engine.diff(&repo,&status.state_token,&entry.path,layer).map_err(core_error)?;bytes+=diff.patch.len();if bytes>48*1024||diff.truncated {return Err(core_error("The complete changed-file diff exceeds the handoff review bound. No partial checkpoint was accepted."));}diffs.push(serde_json::json!({"path":diff.path,"layer":diff.layer,"patch":diff.patch,"binary":diff.binary}));}}
            let manifest=baseline.snapshot().file_paths().map(str::to_owned).collect::<Vec<_>>();for path in baseline.snapshot().file_paths() {
                if credential_path(path) { return Err(core_error("The snapshot includes a credential file. Exclude sensitive content before preparing a handoff.")); }
                codeswitch_storage::screen_bytes(baseline.snapshot().read_captured_file(path).unwrap_or_default()).map_err(|_|core_error("Known credential content was detected in the captured repository; no checkpoint was exposed."))?;
            }
            let mut archive=Vec::new();baseline.snapshot().write_archive(&mut archive).map_err(core_error)?;baseline.verify_source().map_err(core_error)?;
            Ok((archive,baseline.repository_id().to_owned(),baseline.source_state_token().to_owned(),serde_json::json!({"head":status.head,"branch":status.branch,"changedFiles":status.entries,"diffs":diffs,"files":manifest,"snapshotDigest":baseline.snapshot().capture_digest().map_err(core_error)?})))
        }).map_err(|e|e.to_string())?;
        let snapshot = self
            .backend
            .blobs
            .put(&captured.0)
            .map_err(|e| e.to_string())?;
        let denials = denial_policy(&source);
        let omissions=vec!["Ignored untracked files and unsaved editor buffers are not captured; unsaved buffers must be saved before handoff.".into(),"Every retained conversation turn, request and Skill delivery is included. Provider-internal history and content referenced but not retained by the app are unavailable; imported history includes objectives/task metadata only. Assistant statements are reports, not check evidence.".into(),"Observed command receipts are historical and not recertified against this fresh snapshot; unavailable exit codes remain unavailable. Re-run approved checks when freshness is required.".into()];
        let mut blocked = Vec::new();
        if prior_uncertain {
            blocked.push("Earlier run lineage for this copy has missing or uncontained effect evidence. A later turn that never launched cannot settle those earlier effects.".into());
        }
        if !settlement
            .as_ref()
            .is_some_and(|s| s.allows_handoff() && s.working_copy == binding)
        {
            blocked.push("The original run has no complete containment/descendant-settlement receipt. Process-group cleanup or a stopped label cannot authorize handoff.".into());
        }
        let handoff_id = Uuid::new_v4().to_string();
        let content=serde_json::to_string_pretty(&serde_json::json!({"schemaVersion":2,"handoffId":handoff_id,"reference":serde_json::from_str::<serde_json::Value>(&context).map_err(|e|e.to_string())?,"repository":captured.3,"denials":denials,"sourceSettlement":settlement,"omissions":omissions,"targetProvider":request.target_provider,"targetRuntime":request.target_provider.version()})).map_err(|e|e.to_string())?;
        if content.len() > 96 * 1024 {
            return Err("The complete checkpoint exceeds its 96 KiB review bound. No partial handoff was saved.".into());
        }
        codeswitch_storage::screen_bytes(content.as_bytes()).map_err(|_| "Known credential content was detected in complete checkpoint evidence; no checkpoint was exposed".to_string())?;
        let digest = hash(content.as_bytes());
        let record = HandoffRecord {
            id: handoff_id,
            project_id: request.project_id,
            source_id: source.id,
            source_provider: source.provider,
            source_updated_at: source.updated_at,
            source_digest,
            target_provider: request.target_provider,
            binding,
            snapshot,
            repository_id: captured.1,
            state_token: captured.2,
            content,
            digest,
            omitted_turns: omitted,
            verification: Verification {
                state: VerificationState::Required,
                reason: None,
                command_id: None,
            },
            omissions,
            blocked_reasons: blocked,
            denials,
            source_settlement: settlement,
            target_identity: None,
            verification_owner_settled: true,
            commands: BTreeMap::new(),
            activated_conversation: None,
        };
        let preview = record.preview();
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "Conversation history is unavailable")?;
        if inner.journal.handoffs.len() >= MAX_HANDOFFS {
            return Err(
                "Retained handoff history reached its limit. Original records were preserved."
                    .into(),
            );
        }
        let source = inner
            .journal
            .conversations
            .iter()
            .find(|c| c.id == record.source_id && c.project_id == record.project_id)
            .ok_or("Source conversation is unavailable")?;
        if hash(reference(source, record.target_provider)?.0.as_bytes()) != record.source_digest {
            return Err("The source changed during capture. Prepare a fresh checkpoint.".into());
        }
        inner.journal.handoffs.insert(record.id.clone(), record);
        self.save(&mut inner)?;
        Ok(preview)
    }
    fn read_handoff_snapshot(&self, record: &HandoffRecord) -> Result<Snapshot> {
        let bytes = self
            .backend
            .blobs
            .get(&record.snapshot)
            .map_err(|e| e.to_string())?;
        Snapshot::read_archive(&mut bytes.as_slice(), limits()).map_err(|e| e.to_string())
    }
    fn check_handoff_snapshot(&self, record: &HandoffRecord) -> Result<()> {
        let snapshot = self.read_handoff_snapshot(record)?;
        self.backend
            .service
            .with_settled_working_copy(&self.backend.session, &record.binding, |root| {
                verify_snapshot_at(record, &snapshot, root).map_err(core_error)
            })
            .map_err(|e| e.to_string())
    }

    fn handoff_request(&self, request: &CreateRequest) -> Result<HandoffRecord> {
        self.require_legacy_source()?;
        uuid(&request.project_id)?;
        uuid(&request.conversation_id)?;
        uuid(&request.command_id)?;
        if request.digest.len() != 64 {
            return Err("Invalid checkpoint digest".into());
        }
        let inner = self
            .inner
            .lock()
            .map_err(|_| "Conversation history is unavailable")?;
        if inner
            .journal
            .handoffs
            .values()
            .any(|r| r.commands.contains_key(&request.command_id) && !r.matches(request))
        {
            return Err("This command identity names another checkpoint.".into());
        }
        inner
            .journal
            .handoffs
            .values()
            .find(|r| r.matches(request))
            .cloned()
            .ok_or("Review a fresh version 2 checkpoint before continuing".into())
    }
    #[cfg(test)]
    pub(super) fn verify_continuation(self: &Arc<Self>, request: CreateRequest) -> Result<Preview> {
        self.verify_continuation_guarded(request, Ok(()))
    }
    pub(super) fn verify_continuation_guarded(
        self: &Arc<Self>,
        request: CreateRequest,
        editor_saved: Result<()>,
    ) -> Result<Preview> {
        let record = self.handoff_request(&request)?;
        if let Some(kind) = record.commands.get(&request.command_id) {
            if kind != "verify" {
                return Err("This command was used for a different handoff action.".into());
            }
            return Ok(record.preview());
        }
        editor_saved?;
        if record.verification.state != VerificationState::Required {
            return Err(
                "This checkpoint already has a verification attempt. Refresh its retained result."
                    .into(),
            );
        }
        self.check_handoff_snapshot(&record)?;
        {
            let inner = self
                .inner
                .lock()
                .map_err(|_| "Conversation history unavailable")?;
            let source = inner
                .journal
                .conversations
                .iter()
                .find(|source| {
                    source.id == record.source_id && source.project_id == record.project_id
                })
                .ok_or("Source conversation unavailable")?;
            if source_lineage_uncertain(&inner.journal, source)
                || hash(reference(source, record.target_provider)?.0.as_bytes())
                    != record.source_digest
            {
                return Err(
                    "The source or settlement lineage changed. Prepare a fresh checkpoint.".into(),
                );
            }
        }
        if !record.blocked_reasons.is_empty() {
            return Err(record.blocked_reasons.join(" "));
        }
        // This independent spending gate runs before any provider/account startup.
        // Profile qualification alone must never enable an unadmitted request.
        if let Err(reason) = verification_admission() {
            let mut inner = self
                .inner
                .lock()
                .map_err(|_| "Conversation history unavailable")?;
            let current = inner
                .journal
                .handoffs
                .get_mut(&record.id)
                .ok_or("Checkpoint disappeared")?;
            if current.verification.state != VerificationState::Required {
                return Err("Checkpoint verification state changed".into());
            }
            current
                .commands
                .insert(request.command_id.clone(), "verify".into());
            current.verification = Verification {
                state: VerificationState::Unavailable,
                reason: Some(reason),
                command_id: Some(request.command_id),
            };
            current.verification_owner_settled = true; // No runtime was launched.
            let preview = current.preview();
            self.save(&mut inner)?;
            return Ok(preview);
        }
        self.inspect(record.target_provider, true)?;
        let stop = Arc::new(AtomicBool::new(false));
        {
            let mut inner = self
                .inner
                .lock()
                .map_err(|_| "Conversation history is unavailable")?;
            let current = inner
                .journal
                .handoffs
                .get_mut(&record.id)
                .ok_or("Checkpoint disappeared")?;
            if current.verification.state != VerificationState::Required {
                return Err("Checkpoint verification state changed".into());
            }
            current
                .commands
                .insert(request.command_id.clone(), "verify".into());
            current.verification_owner_settled = false;
            current.verification = Verification {
                state: VerificationState::Running,
                reason: None,
                command_id: Some(request.command_id.clone()),
            };
            self.save(&mut inner)?;
            inner.active.insert(record.id.clone(), Arc::clone(&stop));
        }
        self.lifecycle.active.fetch_add(1, Ordering::SeqCst);
        self.lifecycle
            .runs
            .lock()
            .map_err(|_| "Verification ownership unavailable")?
            .insert(record.id.clone(), Arc::clone(&stop));
        if self.lifecycle.closing.load(Ordering::Acquire) {
            stop.store(true, Ordering::Release);
        }
        let result = self.run_handoff_verification(&record, &stop);
        self.release_lifecycle(&record.id);
        let fresh = self.check_handoff_snapshot(&record);
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "Conversation history unavailable")?;
        inner.active.remove(&record.id);
        let current = inner
            .journal
            .handoffs
            .get_mut(&record.id)
            .ok_or("Checkpoint disappeared")?;
        if !current.verification_owner_settled {
            current.verification.state = VerificationState::RecoveryRequired;
            current.verification.reason = Some("Verifier execution has no qualified containment settlement receipt; late results cannot activate or restart it.".into());
        } else if current.verification.state == VerificationState::Running {
            match result {
                Ok((identity, report, true)) if fresh.is_ok() && !stop.load(Ordering::Acquire) => {
                    current.target_identity = Some(identity);
                    current.verification.state = if report.agrees {
                        VerificationState::Verified
                    } else {
                        VerificationState::Disagreed
                    };
                    current.verification.reason = Some(report.summary);
                }
                Ok((_, _, false)) => {
                    current.verification.state = VerificationState::RecoveryRequired;
                    current.verification.reason=Some("Verifier ownership did not settle; its result cannot be replayed or activated.".into());
                }
                Ok(_) => {
                    current.verification.state = VerificationState::Cancelled;
                    current.verification.reason =
                        Some(fresh.err().unwrap_or("Verification was cancelled.".into()));
                }
                Err(reason) => {
                    current.verification.state = VerificationState::Unavailable;
                    current.verification.reason = Some(reason);
                }
            }
        }
        let result = current.preview();
        self.save(&mut inner)?;
        Ok(result)
    }
    fn run_handoff_verification(
        &self,
        record: &HandoffRecord,
        stop: &AtomicBool,
    ) -> Result<(NativeSession, VerificationReport, bool)> {
        verification_admission()?;
        let snapshot = self.read_handoff_snapshot(record)?;
        let mut reads = 0usize;
        let mut bytes = 0usize;
        let mut report = None;
        let mut identity = None;
        let prompt=format!("Review this immutable checkpoint. Read relevant captured files using read_handoff_file, then submit_handoff_verification with digest {}. Preserve all denials. Command reports do not prove current checks. Identify any disagreement or missing facts.\n{}",record.digest,record.content);
        let mut tool = |name: &str, args: &serde_json::Value| -> Result<serde_json::Value> {
            if stop.load(Ordering::Acquire) {
                return Err("Verification was cancelled".into());
            }
            match name {
                "read_handoff_file" => {
                    let path = args["path"].as_str().ok_or("Missing captured path")?;
                    let offset = args.get("offset").map_or(Ok(0usize), |v| {
                        v.as_u64()
                            .and_then(|n| usize::try_from(n).ok())
                            .ok_or("Invalid page offset")
                    })?;
                    if reads >= 64
                        || bytes >= 256 * 1024
                        || args
                            .as_object()
                            .is_none_or(|v| v.keys().any(|k| k != "path" && k != "offset"))
                    {
                        return Err(
                            "Immutable file-read budget exceeded or invalid arguments".into()
                        );
                    }
                    let file = snapshot
                        .read_captured_file(path)
                        .ok_or("This path is not in the captured manifest")?;
                    if offset > file.len() {
                        return Err("Page offset exceeds captured file".into());
                    }
                    let end = offset.saturating_add(8192).min(file.len());
                    let page = &file[offset..end];
                    reads += 1;
                    bytes += page.len();
                    Ok(
                        serde_json::json!({"path":path,"sha256":hash(file),"offset":offset,"totalBytes":file.len(),"text":safe(page,8192),"nextOffset":if end<file.len(){Some(end)}else{None},"binary":std::str::from_utf8(file).is_err()}),
                    )
                }
                "submit_handoff_verification" => {
                    let parsed: VerificationReport = serde_json::from_value(args.clone())
                        .map_err(|_| "Invalid verification result")?;
                    if parsed.digest != record.digest
                        || parsed.summary.trim().is_empty()
                        || parsed.summary.len() > 4096
                        || report.is_some()
                    {
                        return Err("Verification identity or result is invalid".into());
                    }
                    report = Some(parsed);
                    Ok(serde_json::json!({"recorded":true,"writerActivated":false}))
                }
                _ => Err("Tool is outside the immutable verification grant".into()),
            }
        };
        let mut effect = |event: Effect| -> Result<()> {
            match event {
                Effect::Session(session) => identity = Some(session),
                Effect::Request(_)
                | Effect::CommandCompleted { .. }
                | Effect::FilesChanged { .. } => {
                    return Err("Verifier attempted an effect outside its read-only profile".into())
                }
                _ => {}
            }
            Ok(())
        };
        let root = self
            .backend
            .service
            .verify_working_copy(&self.backend.session, &record.binding)
            .map_err(|e| e.to_string())?;
        let profile = provider::ExecutionProfile::verification();
        let outcome = match record.target_provider {
            ChatProvider::Codex => provider::run_codex_profile(
                &self.tools,
                &root,
                &prompt,
                None,
                &ModelSettings::default(),
                stop,
                &mut effect,
                || Ok(vec![]),
                &mut tool,
                || Ok(None),
                profile,
            ),
            ChatProvider::Claude => provider::run_claude_profile(
                &self.tools,
                &root,
                &prompt,
                None,
                &ModelSettings::default(),
                stop,
                &mut effect,
                || Ok(vec![]),
                &mut tool,
                profile,
            ),
        }?;
        if !outcome.completed || outcome.stopped {
            return Err(outcome.error.unwrap_or("Verifier did not complete".into()));
        }
        Ok((
            identity.ok_or("Verifier account/runtime identity was not observed")?,
            report.ok_or("Verifier did not submit a structured result")?,
            outcome.settled,
        ))
    }
    pub(super) fn cancel_continuation(&self, request: CreateRequest) -> Result<Preview> {
        let record = self.handoff_request(&request)?;
        if let Some(kind) = record.commands.get(&request.command_id) {
            if kind != "cancel" {
                return Err("Command identity already used".into());
            }
            return Ok(record.preview());
        }
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "Conversation history unavailable")?;
        if let Some(stop) = inner.active.get(&record.id) {
            stop.store(true, Ordering::Release);
        }
        let current = inner
            .journal
            .handoffs
            .get_mut(&record.id)
            .ok_or("Checkpoint disappeared")?;
        if current.activated_conversation.is_some() {
            return Err("The handoff is already activated".into());
        }
        if current.commands.len() >= MAX_RECEIPTS {
            return Err("Checkpoint command history is full".into());
        }
        current.commands.insert(request.command_id, "cancel".into());
        current.verification.state = VerificationState::Cancelled;
        current.verification.reason =
            Some("Cancelled. Late verifier results cannot activate this checkpoint.".into());
        let result = current.preview();
        self.save(&mut inner)?;
        Ok(result)
    }
    #[cfg(test)]
    pub(super) fn create_continuation(&self, request: CreateRequest) -> Result<Status> {
        self.create_continuation_guarded(request, Ok(()))
    }
    pub(super) fn create_continuation_guarded(
        &self,
        request: CreateRequest,
        editor_saved: Result<()>,
    ) -> Result<Status> {
        let record = self.handoff_request(&request)?;
        if let Some(kind) = record.commands.get(&request.command_id) {
            if kind != "create" {
                return Err("Command identity already used".into());
            }
            let inner = self
                .inner
                .lock()
                .map_err(|_| "Conversation history unavailable")?;
            return snapshot(
                &inner,
                &StatusRequest {
                    project_id: request.project_id,
                    conversation_id: record.activated_conversation,
                    command_id: None,
                    provider: request.target_provider,
                },
            );
        }
        editor_saved?;
        if record.verification.state != VerificationState::Verified
            || !record.blocked_reasons.is_empty()
            || record.activated_conversation.is_some()
        {
            return Err(
                "A fresh, settled, verified checkpoint is required before activation.".into(),
            );
        }
        verification_admission()?;
        self.check_handoff_snapshot(&record)?;
        self.inspect(request.target_provider, true)?;
        let actual_account = models::discover(&self.tools, request.target_provider)?.0;
        let actual_runtime = self
            .inner
            .lock()
            .map_err(|_| "Provider status unavailable")?
            .runtime
            .get(&request.target_provider)
            .and_then(|status| status.runtime_version.clone());
        let verified_identity = record
            .target_identity
            .as_ref()
            .ok_or("Verified runtime identity unavailable")?;
        if actual_account != verified_identity.account
            || actual_runtime.as_deref() != Some(verified_identity.runtime_version.as_str())
        {
            return Err("The target account or runtime changed after verification".into());
        }
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "Conversation history unavailable")?;
        if inner.storage_failed
            || self.lifecycle.closing.load(Ordering::Acquire)
            || inner.journal.conversations.len() >= 128
        {
            return Err("Conversation storage is unavailable or full".into());
        }
        let source = inner
            .journal
            .conversations
            .iter()
            .find(|c| c.id == record.source_id && c.project_id == record.project_id)
            .ok_or("Source conversation unavailable")?;
        if hash(reference(source, request.target_provider)?.0.as_bytes()) != record.source_digest
            || source_lineage_uncertain(&inner.journal, source)
        {
            return Err("The source or its settlement lineage changed after verification. Review a fresh checkpoint.".into());
        }
        let identity = record
            .target_identity
            .as_ref()
            .ok_or("Verified runtime identity unavailable")?;
        if identity.runtime_version != request.target_provider.version() {
            return Err("The target runtime changed after verification".into());
        }
        let id = Uuid::new_v4().to_string();
        let conversation = Conversation {
            id: id.clone(),
            project_id: request.project_id.clone(),
            title: format!("Continue: {}", source.title),
            updated_at: now(),
            turns: vec![],
            provider: request.target_provider,
            settings: ModelSettings::default(),
            native_session: None,
            working_copy: Some(record.binding.clone()),
            working_copy_root: source.working_copy_root.clone(),
            legacy_history: source.legacy_history.clone(),
            checkpoint: Some(ContinuationCheckpoint {
                command_id: request.command_id.clone(),
                source_conversation_id: source.id.clone(),
                source_provider: source.provider,
                source_updated_at: source.updated_at,
                target_provider: request.target_provider,
                content: record.content.clone(),
                digest: record.digest.clone(),
                omitted_turns: record.omitted_turns,
                schema_version: 2,
                handoff_id: Some(record.id.clone()),
                denials: record.denials.clone(),
                verified_account: Some(identity.account.clone()),
                verified_runtime: Some(identity.runtime_version.clone()),
            }),
        };
        let current = inner
            .journal
            .handoffs
            .get_mut(&record.id)
            .ok_or("Checkpoint disappeared")?;
        if current.verification.state != VerificationState::Verified
            || current.activated_conversation.is_some()
        {
            return Err("Checkpoint state changed before activation".into());
        }
        current.commands.insert(request.command_id, "create".into());
        current.activated_conversation = Some(id.clone());
        inner.journal.conversations.push(conversation);
        self.save(&mut inner)?;
        snapshot(
            &inner,
            &StatusRequest {
                project_id: request.project_id,
                conversation_id: Some(id),
                command_id: None,
                provider: request.target_provider,
            },
        )
    }
    pub(super) fn set_failover_policy(&self, request: PolicyRequest) -> Result<FailoverPolicy> {
        uuid(&request.project_id)?;
        uuid(&request.command_id)?;
        self.project(&request.project_id, true)?;
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "Conversation history unavailable")?;
        for (project, record) in &inner.journal.failover_policies {
            if let Some(saved) = record.receipts.get(&request.command_id) {
                if project != &request.project_id
                    || saved.enabled != request.enabled
                    || saved.expected_revision != request.expected_revision
                {
                    return Err("Policy command identity names a different request".into());
                }
                return Ok(saved.result.status());
            }
        }
        let record = inner
            .journal
            .failover_policies
            .entry(request.project_id.clone())
            .or_default();
        let result = apply_policy(record, &request, Some(FAILOVER_UNAVAILABLE))?;
        self.save(&mut inner)?;
        Ok(result)
    }
    pub(super) fn continuation_execution_profile(
        &self,
        conversation_id: &str,
    ) -> Result<provider::ExecutionProfile> {
        let inner = self
            .inner
            .lock()
            .map_err(|_| "Conversation history unavailable")?;
        let checkpoint = inner
            .journal
            .conversations
            .iter()
            .find(|c| c.id == conversation_id)
            .and_then(|c| c.checkpoint.as_ref());
        Ok(checkpoint
            .map(|c| provider::ExecutionProfile {
                verifier: false,
                deny_commands: c.denials.commands,
                deny_file_writes: c.denials.file_writes,
                expected_account: c.verified_account.clone(),
                connection_fence: None,
            })
            .unwrap_or_default())
    }
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct VerificationReport {
    digest: String,
    agrees: bool,
    summary: String,
}
pub(super) fn validate_activation(
    service: &ChatService,
    journal: &Journal,
    conversation: &Conversation,
    binding: &WorkingCopyBinding,
    writer: &DirectChatWriter,
) -> Result<()> {
    let Some(checkpoint) = &conversation.checkpoint else {
        return Ok(());
    };
    if checkpoint.schema_version != 2 {
        return Err("This is a legacy reference checkpoint. Prepare and verify a fresh version 2 handoff before writing.".into());
    }
    if !conversation.turns.is_empty() {
        return Ok(());
    }
    let record = checkpoint
        .handoff_id
        .as_ref()
        .and_then(|id| journal.handoffs.get(id))
        .ok_or("Native handoff evidence is unavailable")?;
    if record.digest != checkpoint.digest
        || record.binding != *binding
        || record.verification.state != VerificationState::Verified
        || record.activated_conversation.as_deref() != Some(conversation.id.as_str())
        || !record
            .source_settlement
            .as_ref()
            .is_some_and(SourceSettlement::allows_handoff)
    {
        return Err("Native handoff activation receipt does not match this turn".into());
    }
    let source = journal
        .conversations
        .iter()
        .find(|source| source.id == record.source_id && source.project_id == record.project_id)
        .ok_or("Handoff source is unavailable")?;
    if source_lineage_uncertain(journal, source)
        || hash(reference(source, record.target_provider)?.0.as_bytes()) != record.source_digest
    {
        return Err("The source or its settlement lineage changed after verification".into());
    }
    verification_admission()?;
    if writer.working_copy != *binding {
        return Err("Handoff writer identity changed".into());
    }
    writer.verify().map_err(|e| e.to_string())?;
    let root = service
        .backend
        .service
        .verify_working_copy(&service.backend.session, binding)
        .map_err(|e| e.to_string())?;
    if root != writer.root_path {
        return Err("Handoff root identity changed".into());
    }
    let captured = service.read_handoff_snapshot(record)?;
    // This check is after reservation and before any launch. The held lease excludes
    // cooperating mutations; it is never used to upgrade source descendant evidence.
    verify_snapshot_at(record, &captured, &root)
}
fn verify_snapshot_at(
    record: &HandoffRecord,
    snapshot: &Snapshot,
    root: &std::path::Path,
) -> Result<()> {
    let engine = GitEngine::discover().map_err(|e| e.to_string())?;
    let repo = engine.open(root).map_err(|e| e.to_string())?;
    if repo.id() != record.repository_id
        || engine.status(&repo).map_err(|e| e.to_string())?.state_token != record.state_token
        || !snapshot
            .verify_source()
            .map_err(|e| e.to_string())?
            .is_clean()
    {
        return Err(
            "Repository files, HEAD, index or copy identity changed. Review a fresh checkpoint."
                .into(),
        );
    }
    Ok(())
}
fn source_lineage_uncertain(journal: &Journal, source: &Conversation) -> bool {
    source.turns.iter().any(|turn| {
        !journal
            .source_settlements
            .get(&turn.id)
            .is_some_and(SourceSettlement::allows_handoff)
    }) || source.working_copy.as_ref().is_some_and(|binding| {
        journal
            .source_settlements
            .values()
            .any(|receipt| receipt.working_copy == *binding && !receipt.allows_handoff())
    })
}
pub(super) fn validate_submission_availability(conversation: Option<&Conversation>) -> Result<()> {
    if let Some(conversation) =
        conversation.filter(|conversation| conversation.checkpoint.is_some())
    {
        if conversation
            .checkpoint
            .as_ref()
            .is_some_and(|checkpoint| checkpoint.schema_version != 2)
        {
            return Err("This legacy checkpoint has no verified activation authority. Prepare a fresh handoff.".into());
        }
        if conversation.turns.is_empty() {
            verification_admission()?;
        }
    }
    Ok(())
}
fn verification_admission() -> Result<()> {
    Err("Read-only verification is unavailable: no qualified authenticated containment profile or native single-use spending admission is implemented. No provider was launched.".into())
}
#[cfg(test)]
#[path = "direct_chat_handoff_tests.rs"]
mod tests;

/// Exact archived DTO interpretation only; saved verifier/settlement flags never
/// enter a new activation. Native callers require the authenticated domain read.
pub(super) fn historical_archive_preview(
    record: &HandoffRecord,
    checkpoint: &ContinuationCheckpoint,
) -> Result<Preview> {
    if record.digest != checkpoint.digest
        || record.source_id != checkpoint.source_conversation_id
        || record.source_provider != checkpoint.source_provider
        || record.target_provider != checkpoint.target_provider
        || record.source_updated_at != checkpoint.source_updated_at
        || record.content != checkpoint.content
        || checkpoint.schema_version != 2
        || record.omitted_turns != checkpoint.omitted_turns
        || record.denials.commands != checkpoint.denials.commands
        || record.denials.file_writes != checkpoint.denials.file_writes
        || record
            .commands
            .get(&checkpoint.command_id)
            .map(String::as_str)
            != Some("create")
        || record.activated_conversation.is_none()
        || record.target_identity.as_ref().map(|v| &v.account)
            != checkpoint.verified_account.as_ref()
        || record.target_identity.as_ref().map(|v| &v.runtime_version)
            != checkpoint.verified_runtime.as_ref()
    {
        return Err("The exact original handoff differs from the retained checkpoint.".into());
    }
    let mut observed = record.preview();
    observed.blocked_reasons.push("This archived handoff is historical. Its original native verification and source settlement require reconciliation before another effect.".into());
    Ok(observed)
}
