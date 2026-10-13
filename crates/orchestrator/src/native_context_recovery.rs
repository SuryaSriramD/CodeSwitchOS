//! Import committed native observations after core restart. This module has no
//! transport, workspace handle, dispatch permit or renderer entry point.
use super::*;
use crate::admission::{
    validate_context_package, AdmissionService, AdmissionState, AdmissionSubject, AdmittedAttempt,
};
use crate::native_dispatch::{self, NativeDispatchRecord};
use codeswitch_providers::session::TurnBinding;
use codeswitch_runner::RunnerScope;
use codeswitch_storage::CommandEvidence;
use serde_json::json;

const ADMISSION_KEY: &str = "execution.admission.v1";
const MAX_PAGE: u32 = 128;

// Only immutable evidence corruption is terminal for one history. Operational
// database, IO and dispatch failures remain retryable; never classify strings.
fn history_read_error(error: codeswitch_storage::Error) -> Error {
    match error {
        codeswitch_storage::Error::IntegrityFailed
        | codeswitch_storage::Error::Json(_)
        | codeswitch_storage::Error::IdempotencyConflict => {
            denied("Historical command evidence is invalid")
        }
        other => persistence(other),
    }
}

/// Core-only request. Each call scans at most `max_observations` exact command
/// new receipts, plus at most seven reads to verify a saved checkpoint and its
/// cached sources. The durable cursor makes large histories resumable without replay.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReconcileNativeContextCommand {
    pub command_id: String,
    pub expected_revision: u64,
    pub run_id: Uuid,
    pub action_id: Uuid,
    pub max_observations: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeObservationSource {
    pub native_revision: u64,
    pub command_id: String,
    pub event_id: String,
    pub event_sequence: u64,
    pub observation_digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeAcceptanceSource {
    pub source: NativeObservationSource,
    pub provider_receipt_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeContextReconciliation {
    /// Exact context command that committed this checkpoint and its evidence.
    pub reconciliation_command_id: String,
    pub dispatch_id: Uuid,
    pub source_core_instance: Uuid,
    pub source_core_generation: u64,
    pub reconciled_by_core_instance: Uuid,
    pub reconciled_by_core_generation: u64,
    pub journal_revision: u64,
    pub journal_digest: String,
    pub scanned_revision: u64,
    pub scanned_digest: String,
    pub input_written: Option<NativeObservationSource>,
    pub provider_accepted: Option<NativeAcceptanceSource>,
}

impl NativeContextReconciliation {
    pub fn complete(&self) -> bool {
        self.scanned_revision == self.journal_revision
    }
}

impl ContextDeliveryService<'_> {
    /// Validate an existing historical checkpoint without adding facts. Startup
    /// scheduling uses this for completed records; projection flags alone cannot
    /// establish that a previous import had exact receipt provenance.
    pub fn validate_native_history_checkpoint(
        &self,
        session: &CoreSession,
        run_id: Uuid,
        action_id: Uuid,
    ) -> Result<ContextDeliverySnapshot> {
        let execution = self.execution(session)?;
        let record = self
            .load(run_id, action_id)?
            .ok_or_else(|| invalid("No startup context exists for native recovery"))?;
        let native = native_dispatch::snapshot(self.store, run_id, action_id)?
            .ok_or_else(|| invalid("No native journal exists for this action"))?;
        let admission = AdmissionService::new(self.store).snapshot()?;
        let attempt = admission
            .attempts
            .get(&native.binding.dispatch_id)
            .ok_or_else(|| denied("Native recovery requires its original admission"))?;
        validate_history_binding(session, &execution, &record, &native, attempt)?;
        let progress = record
            .native_reconciliation
            .as_ref()
            .ok_or_else(|| invalid("No historical checkpoint exists"))?;
        let journal_key = format!("native.dispatch.v1.{run_id}.{action_id}");
        let journal = HistoricalJournal {
            store: self.store,
            key: &journal_key,
            frozen: &native,
            attempt,
        };
        if progress.dispatch_id != native.binding.dispatch_id
            || progress.source_core_instance != native.binding.core_instance
            || progress.source_core_generation != native.binding.core_generation
            || progress.journal_revision != native.revision
            || progress.journal_digest != native.last_observation_digest
            || progress.scanned_revision > native.revision
        {
            return Err(denied(
                "Native recovery checkpoint differs from the frozen journal",
            ));
        }
        validate_checkpoint(
            session,
            &key(run_id, action_id),
            &record,
            progress,
            &journal,
        )?;
        validate_existing_delivery(&record, progress)?;
        self.execution(session)?;
        Ok(ContextDeliverySnapshot {
            record,
            recovery_required: true,
        })
    }

    pub fn reconcile_native_history(
        &self,
        session: &CoreSession,
        command: &ReconcileNativeContextCommand,
    ) -> Result<ContextDeliveryReceipt> {
        validate_command(&command.command_id)?;
        validate_ids(command.run_id, command.action_id)?;
        if command.max_observations == 0 || command.max_observations > MAX_PAGE {
            return Err(invalid(
                "Native recovery page must contain 1 to 128 observations",
            ));
        }
        let execution = self.execution(session)?;
        let command_digest = digest(&(session.instance(), session.generation(), command))?;
        let context_key = key(command.run_id, command.action_id);
        if let Some(receipt) = self.receipt(&context_key, &command.command_id, &command_digest)? {
            self.execution(session)?;
            return Ok(receipt);
        }
        let prepared = (|| {
            let mut record = self
                .load(command.run_id, command.action_id)?
                .ok_or_else(|| invalid("No startup context exists for native recovery"))?;
            check_revision(command.expected_revision, record.revision)?;
            let admission = AdmissionService::new(self.store).snapshot()?;
            let native = native_dispatch::snapshot(self.store, command.run_id, command.action_id)?
                .ok_or_else(|| invalid("No native journal exists for this action"))?;
            let attempt = admission
                .attempts
                .get(&native.binding.dispatch_id)
                .ok_or_else(|| denied("Native recovery requires its original admission"))?;
            validate_history_binding(session, &execution, &record, &native, attempt)?;
            let journal_key = format!(
                "native.dispatch.v1.{}.{}",
                command.run_id, command.action_id
            );
            let journal = HistoricalJournal {
                store: self.store,
                key: &journal_key,
                frozen: &native,
                attempt,
            };
            let mut progress = record.native_reconciliation.clone().unwrap_or_else(|| {
                NativeContextReconciliation {
                    reconciliation_command_id: command.command_id.clone(),
                    dispatch_id: native.binding.dispatch_id,
                    source_core_instance: native.binding.core_instance,
                    source_core_generation: native.binding.core_generation,
                    reconciled_by_core_instance: session.instance(),
                    reconciled_by_core_generation: session.generation(),
                    journal_revision: native.revision,
                    journal_digest: native.last_observation_digest.clone(),
                    scanned_revision: 0,
                    scanned_digest: String::new(),
                    input_written: None,
                    provider_accepted: None,
                }
            });
            if progress.dispatch_id != native.binding.dispatch_id
                || progress.source_core_instance != native.binding.core_instance
                || progress.source_core_generation != native.binding.core_generation
                || progress.journal_revision != native.revision
                || progress.journal_digest != native.last_observation_digest
                || progress.scanned_revision > progress.journal_revision
            {
                return Err(denied(
                    "Native recovery cursor no longer matches the frozen journal",
                ));
            }
            if record.native_reconciliation.is_some() {
                validate_checkpoint(session, &context_key, &record, &progress, &journal)?;
            }
            validate_existing_delivery(&record, &progress)?;
            if progress.complete() {
                return Err(invalid("Native history is already reconciled"));
            }
            let end = progress
                .scanned_revision
                .saturating_add(u64::from(command.max_observations))
                .min(native.revision);
            for revision in progress.scanned_revision + 1..=end {
                let observation = journal.load(revision)?;
                import_observation(&mut progress, attempt, observation)?;
            }
            if progress.complete() && progress.scanned_digest != progress.journal_digest {
                return Err(denied(
                    "Native observation chain does not reach the frozen journal",
                ));
            }
            validate_existing_delivery(&record, &progress)?;
            append_historical_delivery(&mut record, &progress)?;
            record
                .recovery
                .get_or_insert(ContextRecoveryReason::CoreRestarted);
            progress.reconciled_by_core_instance = session.instance();
            progress.reconciled_by_core_generation = session.generation();
            progress.reconciliation_command_id = command.command_id.clone();
            record.native_reconciliation = Some(progress);
            record.revision = record
                .revision
                .checked_add(1)
                .ok_or_else(|| invalid("Context revision exhausted"))?;
            Ok((record, admission.revision, journal_key, native.revision))
        })();
        let (record, admission_revision, journal_key, native_revision) = match prepared {
            Ok(value) => value,
            Err(error) => {
                return self.raced_receipt(
                    session,
                    &context_key,
                    &command.command_id,
                    &command_digest,
                    error,
                )
            }
        };
        let value = serde_json::to_value(StoredDelivery {
            record: record.clone(),
            command_digest: command_digest.clone(),
            command_id: Some(command.command_id.clone()),
        })
        .map_err(persistence)?;
        if serde_json::to_vec(&value).map_err(persistence)?.len() > MAX_RECORD_BYTES {
            return Err(invalid(
                "Recovered context exceeds the bounded package limit",
            ));
        }
        let progress = record
            .native_reconciliation
            .as_ref()
            .expect("prepared progress");
        let event = reconciliation_event(&record, progress);
        let inventory = context_inventory(&record.package)?;
        let result = self.store.commit_with_inventory(
            &context_key,
            command.expected_revision,
            &command.command_id,
            &value,
            &[event],
            &[],
            &[
                ProjectionGuard {
                    key: EXECUTION_KEY.into(),
                    expected_revision: execution.revision,
                },
                ProjectionGuard {
                    key: ADMISSION_KEY.into(),
                    expected_revision: admission_revision,
                },
                ProjectionGuard {
                    key: journal_key,
                    expected_revision: native_revision,
                },
            ],
            &inventory,
        );
        match result {
            Ok(result) => {
                self.execution(session)?;
                Ok(ContextDeliveryReceipt {
                    record,
                    duplicate: result.duplicate,
                })
            }
            Err(error) => {
                let error = match error {
                    codeswitch_storage::Error::RevisionConflict { expected, actual }
                    | codeswitch_storage::Error::GuardConflict {
                        expected, actual, ..
                    } => Error::StaleRevision { expected, actual },
                    other => persistence(other),
                };
                self.raced_receipt(
                    session,
                    &context_key,
                    &command.command_id,
                    &command_digest,
                    error,
                )
            }
        }
    }
}

fn reconciliation_event(
    record: &ContextDeliveryRecord,
    progress: &NativeContextReconciliation,
) -> NewEvent {
    NewEvent::new(
        EVENTS,
        "contextNativeHistoryReconciled",
        json!({
            "runId":record.binding.run_id,"actionId":record.binding.action_id,"dispatchId":progress.dispatch_id,
            "sourceCoreInstance":progress.source_core_instance,"sourceCoreGeneration":progress.source_core_generation,
            "reconciledByCoreInstance":progress.reconciled_by_core_instance,"reconciledByCoreGeneration":progress.reconciled_by_core_generation,
            "scannedRevision":progress.scanned_revision,"journalRevision":progress.journal_revision,
            "state":record.state,"recovery":record.recovery,"executionAuthorityRestored":false,
        }),
    )
}

/// Each saved page was committed atomically with this exact context receipt.
/// Later cores may continue it; they cannot substitute a cursor or cached fact.
fn validate_checkpoint(
    session: &CoreSession,
    context_key: &str,
    record: &ContextDeliveryRecord,
    progress: &NativeContextReconciliation,
    journal: &HistoricalJournal<'_>,
) -> Result<()> {
    validate_command(&progress.reconciliation_command_id)?;
    if progress.scanned_revision == 0
        || progress.reconciled_by_core_instance.is_nil()
        || progress.reconciled_by_core_generation <= progress.source_core_generation
        || progress.reconciled_by_core_generation > session.generation()
        || (progress.reconciled_by_core_generation == session.generation()
            && progress.reconciled_by_core_instance != session.instance())
    {
        return Err(denied("Native recovery checkpoint has invalid provenance"));
    }
    let receipt = journal
        .store
        .load_command_evidence(context_key, &progress.reconciliation_command_id)
        .map_err(history_read_error)?
        .ok_or_else(|| denied("Native recovery checkpoint receipt is missing"))?;
    let stored: StoredDelivery = serde_json::from_value(receipt.projection)
        .map_err(|_| denied("Historical context receipt schema is invalid"))?;
    let expected_event = reconciliation_event(record, progress);
    if receipt.result.revision != record.revision
        || serde_json::to_value(&stored.record).map_err(persistence)?
            != serde_json::to_value(record).map_err(persistence)?
        || receipt.events.len() != 1
        || receipt.events[0].project_id != expected_event.project_id
        || receipt.events[0].kind != expected_event.kind
        || receipt.events[0].payload != expected_event.payload
    {
        return Err(denied(
            "Native recovery checkpoint differs from its original receipt",
        ));
    }

    for source in progress.input_written.iter().chain(
        progress
            .provider_accepted
            .iter()
            .map(|accepted| &accepted.source),
    ) {
        if source.native_revision == 0 || source.native_revision > progress.scanned_revision {
            return Err(denied(
                "Cached native source lies outside the verified history",
            ));
        }
    }
    // The boundary binds cached flag presence and the digest used by the next page.
    if journal.replay_saved(progress, progress.scanned_revision)? != *progress {
        return Err(denied(
            "Native recovery boundary differs from its exact receipt",
        ));
    }
    if let Some(source) = &progress.input_written {
        let verified = journal.replay_saved(progress, source.native_revision)?;
        if verified.input_written.as_ref() != Some(source) {
            return Err(denied("Cached native write differs from its exact receipt"));
        }
    }
    if let Some(accepted) = &progress.provider_accepted {
        let verified = journal.replay_saved(progress, accepted.source.native_revision)?;
        if verified.provider_accepted.as_ref() != Some(accepted) {
            return Err(denied(
                "Cached native acceptance differs from its exact receipt",
            ));
        }
    }
    Ok(())
}

struct HistoricalJournal<'a> {
    store: &'a Store,
    key: &'a str,
    frozen: &'a NativeDispatchRecord,
    attempt: &'a AdmittedAttempt,
}

impl HistoricalJournal<'_> {
    fn load(&self, revision: u64) -> Result<NativeObservation> {
        if revision == 0 || revision > self.frozen.revision {
            return Err(denied(
                "Native observation revision is outside the frozen journal",
            ));
        }
        let command_id = format!(
            "native-observation.{}.{}",
            self.frozen.binding.dispatch_id, revision
        );
        let evidence = self
            .store
            .load_command_evidence(self.key, &command_id)
            .map_err(history_read_error)?
            .ok_or_else(|| denied("Native observation command receipt is missing"))?;
        parse_observation(self.frozen, revision, command_id, evidence)
    }

    /// Revalidate one saved fact using its exact predecessor digest. The prior
    /// reconciliation receipt proves that the prefix was already checked.
    fn replay_saved(
        &self,
        progress: &NativeContextReconciliation,
        revision: u64,
    ) -> Result<NativeContextReconciliation> {
        let mut prefix = progress.clone();
        prefix.scanned_revision = revision
            .checked_sub(1)
            .ok_or_else(|| denied("Native checkpoint revision is zero"))?;
        prefix.scanned_digest = if revision == 1 {
            String::new()
        } else {
            self.load(revision - 1)?.source.observation_digest
        };
        prefix.input_written = progress
            .input_written
            .clone()
            .filter(|source| source.native_revision < revision);
        prefix.provider_accepted = progress
            .provider_accepted
            .clone()
            .filter(|accepted| accepted.source.native_revision < revision);
        import_observation(&mut prefix, self.attempt, self.load(revision)?)?;
        Ok(prefix)
    }
}

fn validate_history_binding(
    session: &CoreSession,
    execution: &ExecutionSnapshot,
    record: &ContextDeliveryRecord,
    native: &NativeDispatchRecord,
    attempt: &AdmittedAttempt,
) -> Result<()> {
    let binding = &record.binding;
    let run = execution
        .runs
        .get(&binding.run_id)
        .ok_or_else(|| denied("Historical run is missing"))?;
    let action = run
        .actions
        .get(&binding.action_id)
        .ok_or_else(|| denied("Historical action is missing"))?;
    validate_context_package(&record.package)?;
    validate_package(&record.package, run)?;
    if record.package.manifest.binding.phase != ContextPhase::ApprovedExecution
        || record.package.manifest.binding.simulation
    {
        return Err(denied(
            "Native history requires the original approved execution context",
        ));
    }
    let native_binding = &native.binding;
    let turn_binding = TurnBinding {
        core_instance: native_binding.core_instance.to_string(),
        core_generation: native_binding.core_generation,
        run_id: native_binding.run_id.to_string(),
        action_id: native_binding.action_id.to_string(),
        dispatch_id: native_binding.dispatch_id.to_string(),
        authority_digest: native_binding.authority_digest.clone(),
    };
    if session.generation() <= binding.core_generation
        || session.instance() == binding.core_instance
        || run.bindings != binding.execution
        || run.lease.scope != binding.physical_workspace
        || run.lease.generation != binding.writer_generation
        || run.lease.admitted_core_generation != binding.core_generation
        || run.lease.state != LeaseState::ReconciliationRequired
        || action.state != ExecutionActionState::Unknown
        || action.kind != ActionKind::ModelAttempt
        || action.dispatch_id != Some(native_binding.dispatch_id)
        || native_binding.core_instance != binding.core_instance
        || native_binding.core_generation != binding.core_generation
        || native_binding.run_id != binding.run_id
        || native_binding.action_id != binding.action_id
        || native_binding.runner_instance != binding.execution.runner_instance
        || native_binding.scope
            != (RunnerScope::ProjectWriter {
                generation: binding.writer_generation,
            })
        || attempt.subject
            != (AdmissionSubject::Worker {
                run_id: binding.run_id,
                action_id: binding.action_id,
                generation: binding.writer_generation,
            })
        || attempt.core_instance != binding.core_instance
        || attempt.core_generation != binding.core_generation
        || attempt.runner_instance != native_binding.runner_instance
        || attempt.state != AdmissionState::Claimed
        || attempt.dispatch_id != native_binding.dispatch_id
        || attempt.intent_digest != digest(&turn_binding)?
        || attempt.connection != binding.execution.connection
        || attempt.policy_revision != binding.execution.policy_revision
        || attempt.project_id.to_string() != record.package.manifest.binding.project_id
        || attempt.conversation_id.to_string() != record.package.manifest.binding.conversation_id
        || native.project_id != attempt.project_id.to_string()
        || attempt.context_hash != record.package.manifest.content_hash
        || attempt.input_hash != hash(record.package.provider_input.as_bytes())
        || native.input_digest != attempt.input_hash
        || native.wire_digest != attempt.request_hash
        || native.revision == 0
        || native.effects != "unknown"
        || record
            .dispatch_id
            .is_some_and(|id| id != native_binding.dispatch_id)
    {
        return Err(denied(
            "Historical native evidence has inconsistent source or execution bindings",
        ));
    }
    Ok(())
}

struct NativeObservation {
    record: NativeDispatchRecord,
    kind: String,
    payload: serde_json::Value,
    source: NativeObservationSource,
}

fn parse_observation(
    frozen: &NativeDispatchRecord,
    revision: u64,
    command_id: String,
    evidence: CommandEvidence,
) -> Result<NativeObservation> {
    if evidence.result.revision != revision || evidence.events.len() != 1 {
        return Err(denied(
            "Native receipt must contain its exact observation event",
        ));
    }
    let event = &evidence.events[0];
    let observed: NativeDispatchRecord = serde_json::from_value(evidence.projection.clone())
        .map_err(|_| denied("Historical native receipt schema is invalid"))?;
    let kind = event.payload["kind"]
        .as_str()
        .ok_or_else(|| denied("Native observation kind is missing"))?;
    let payload = &event.payload["payload"];
    if event.project_id != frozen.project_id
        || event.kind != "nativeDispatchObserved"
        || event.payload["dispatchId"] != json!(frozen.binding.dispatch_id)
        || event.payload["runId"] != json!(frozen.binding.run_id)
        || event.payload["actionId"] != json!(frozen.binding.action_id)
        || event.payload["revision"] != json!(revision)
        || event.payload["evidenceKind"] != "observed"
        || event.payload["simulation"] != false
        || observed.revision != revision
        || observed.binding != frozen.binding
        || observed.project_id != frozen.project_id
        || observed.input_digest != frozen.input_digest
        || observed.wire_digest != frozen.wire_digest
        || observed.launch_digest != frozen.launch_digest
        || observed.effects != "unknown"
        || Uuid::parse_str(&event.id).map_or(true, |id| id.is_nil())
    {
        return Err(denied("Native receipt and observation identity differ"));
    }
    if revision == frozen.revision
        && evidence.projection != serde_json::to_value(frozen).map_err(persistence)?
    {
        return Err(denied(
            "Native terminal receipt differs from the frozen projection",
        ));
    }
    let source = NativeObservationSource {
        native_revision: revision,
        command_id,
        event_id: event.id.clone(),
        event_sequence: event.sequence,
        observation_digest: observed.last_observation_digest.clone(),
    };
    Ok(NativeObservation {
        record: observed,
        kind: kind.to_owned(),
        payload: payload.clone(),
        source,
    })
}

fn import_observation(
    progress: &mut NativeContextReconciliation,
    attempt: &AdmittedAttempt,
    observation: NativeObservation,
) -> Result<()> {
    let NativeObservation {
        mut record,
        kind,
        payload,
        source,
    } = observation;
    let revision = source.native_revision;
    if progress.scanned_revision.checked_add(1) != Some(revision) {
        return Err(denied(
            "Native observations must follow the verified cursor",
        ));
    }
    let stored_digest = record.last_observation_digest.clone();
    record.last_observation_digest = progress.scanned_digest.clone();
    if stored_digest != digest(&(&kind, &payload, &record))? {
        return Err(denied("Native observation digest chain is inconsistent"));
    }
    match kind.as_str() {
        "dispatchPrepared"
            if revision == 1 && !record.input_written && !record.provider_accepted => {}
        "dispatchPrepared" => return Err(denied("Native dispatch preparation is out of order")),
        "childInputWritten" => {
            if progress.input_written.is_some()
                || !record.input_written
                || payload["wireDigest"] != attempt.request_hash
                || payload["bytes"].as_u64() != Some(attempt.request_bytes as u64)
                || payload["firstControlSequence"]
                    .as_u64()
                    .is_none_or(|v| v == 0)
                || payload["lastControlSequence"].as_u64().is_none_or(|v| {
                    v < payload["firstControlSequence"].as_u64().unwrap_or(u64::MAX)
                })
                || payload["sourceSequence"].as_u64().is_none_or(|v| v == 0)
            {
                return Err(denied(
                    "Native complete-write evidence does not match the admitted frame",
                ));
            }
            progress.input_written = Some(source);
        }
        "providerAccepted" => {
            let id = record
                .native_turn_id
                .as_ref()
                .filter(|id| !id.is_empty() && id.len() <= 256 && !id.contains('\0'))
                .ok_or_else(|| denied("Native acceptance receipt identity is missing"))?;
            if progress.provider_accepted.is_some()
                || !record.provider_accepted
                || payload["sourceSequence"].as_u64().is_none_or(|v| v == 0)
            {
                return Err(denied("Native acceptance evidence is inconsistent"));
            }
            progress.provider_accepted = Some(NativeAcceptanceSource {
                source,
                provider_receipt_id: id.clone(),
            });
        }
        _ if revision == 1 => {
            return Err(denied(
                "Native journal must start with dispatch preparation",
            ))
        }
        _ => {}
    }
    if record.input_written != progress.input_written.is_some()
        || record.provider_accepted != progress.provider_accepted.is_some()
    {
        return Err(denied(
            "Native receipt flags have no corresponding observation",
        ));
    }
    progress.scanned_revision = revision;
    progress.scanned_digest = stored_digest;
    Ok(())
}

/// Existing same-core facts have different UUIDs from the native journal. Check
/// their semantics and source generation without replacing or duplicating them.
fn validate_existing_delivery(
    record: &ContextDeliveryRecord,
    progress: &NativeContextReconciliation,
) -> Result<()> {
    let mut state = ContextDeliveryState::Queued;
    let mut acknowledged = BTreeSet::new();
    let mut whole_manifest_acknowledged = false;
    let mut evidence_ids = BTreeSet::new();
    let mut previous_sequence = 0;
    let mut included = false;
    let mut accepted = None;
    for evidence in &record.evidence {
        if evidence.evidence_id.is_nil()
            || !evidence_ids.insert(evidence.evidence_id)
            || evidence.sequence <= previous_sequence
            || evidence.observing_core_generation != record.binding.core_generation
        {
            return Err(denied(
                "Existing delivery evidence has invalid identity, sequence or source core",
            ));
        }
        apply_delivery_evidence(
            &record.package,
            record.acknowledgment_capability,
            &mut state,
            &mut acknowledged,
            &mut whole_manifest_acknowledged,
            evidence,
        )?;
        match &evidence.kind {
            DeliveryEvidenceKind::Included { .. } => included = true,
            DeliveryEvidenceKind::ProviderAccepted {
                provider_receipt_id,
            } => {
                if accepted.is_some() {
                    return Err(denied("Existing delivery repeats native acceptance"));
                }
                accepted = Some(provider_receipt_id);
            }
            DeliveryEvidenceKind::AcknowledgedEvents { .. }
            | DeliveryEvidenceKind::AcknowledgedManifest => {}
        }
        previous_sequence = evidence.sequence;
    }
    if state != record.state
        || acknowledged != record.acknowledged_event_ids
        || whole_manifest_acknowledged != record.whole_manifest_acknowledged
        || (!record.evidence.is_empty() && record.dispatch_id != Some(progress.dispatch_id))
    {
        return Err(denied(
            "Existing context state does not match its delivery evidence",
        ));
    }
    if included && progress.complete() && progress.input_written.is_none() {
        return Err(denied(
            "Existing inclusion has no committed native write observation",
        ));
    }
    if let Some(receipt_id) = accepted {
        match &progress.provider_accepted {
            Some(source) if source.provider_receipt_id != *receipt_id => {
                return Err(denied(
                    "Existing acceptance differs from the native acceptance receipt",
                ));
            }
            None if progress.complete() => {
                return Err(denied(
                    "Existing acceptance has no committed native observation",
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

fn append_historical_delivery(
    record: &mut ContextDeliveryRecord,
    progress: &NativeContextReconciliation,
) -> Result<()> {
    let Some(write) = &progress.input_written else {
        return Ok(());
    };
    if record.state == ContextDeliveryState::Queued {
        append_fact(
            record,
            write,
            progress.source_core_generation,
            DeliveryEvidenceKind::Included {
                input_hash: hash(record.package.provider_input.as_bytes()),
                input_bytes: record.package.provider_input.len(),
            },
        )?;
    }
    if let Some(accepted) = &progress.provider_accepted {
        if !record
            .evidence
            .iter()
            .any(|evidence| matches!(evidence.kind, DeliveryEvidenceKind::ProviderAccepted { .. }))
        {
            append_fact(
                record,
                &accepted.source,
                progress.source_core_generation,
                DeliveryEvidenceKind::ProviderAccepted {
                    provider_receipt_id: accepted.provider_receipt_id.clone(),
                },
            )?;
        }
    }
    record.dispatch_id = Some(progress.dispatch_id);
    Ok(())
}

fn append_fact(
    record: &mut ContextDeliveryRecord,
    source: &NativeObservationSource,
    source_core: u64,
    kind: DeliveryEvidenceKind,
) -> Result<()> {
    if record.evidence.len() >= MAX_DELIVERY_OBSERVATIONS {
        return Err(invalid("Context evidence limit exceeded"));
    }
    let evidence_id = Uuid::parse_str(&source.event_id)
        .map_err(|_| denied("Historical native event identity is invalid"))?;
    if evidence_id.is_nil() || record.evidence.iter().any(|e| e.evidence_id == evidence_id) {
        return Err(denied("Historical source was already imported"));
    }
    let evidence = DeliveryEvidence {
        evidence_id,
        sequence: record
            .evidence
            .last()
            .map_or(Some(1), |e| e.sequence.checked_add(1))
            .ok_or_else(|| invalid("Context evidence sequence exhausted"))?,
        observing_core_generation: source_core,
        kind,
    };
    apply_delivery_evidence(
        &record.package,
        record.acknowledgment_capability,
        &mut record.state,
        &mut record.acknowledged_event_ids,
        &mut record.whole_manifest_acknowledged,
        &evidence,
    )?;
    record.evidence.push(evidence);
    Ok(())
}
