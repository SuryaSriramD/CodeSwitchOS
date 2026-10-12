//! Fixed, versioned memory restrictions. These records never promote a proposal,
//! grant context access, or reconstruct execution from a historical receipt.
use super::*;
const MAX_REVISION: u64 = 9_007_199_254_740_991;
const MAX_MEMORY_RECORD: usize = 16 * 1024;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeMemoryCandidate {
    pub project_id: Uuid,
    pub proposal_id: Uuid,
    pub version: u64,
    pub candidate_digest: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeMemoryStage {
    pub command_id: String,
    pub event_id: String,
    pub event_sequence: u64,
    pub revision: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NativeMemoryStatus {
    Enabled,
    Disabled,
    Rejected,
    Expired,
    Deleted,
    Superseded,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum NativeMemoryOperation {
    Enable,
    Disable,
    Pin,
    Unpin,
    Reject,
    Expire,
    Delete,
    Supersede { replacement: NativeMemoryCandidate },
    Rollback { revision: u64 },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeMemoryState {
    pub status: NativeMemoryStatus,
    pub pinned: bool,
    pub superseded_by: Option<NativeMemoryCandidate>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeMemoryControlRecord {
    pub format: u32,
    pub revision: u64,
    pub original: Uuid,
    pub project: Uuid,
    pub proposal: Uuid,
    pub candidate: NativeMemoryCandidate,
    pub stage: NativeMemoryStage,
    pub metadata: BlobRef,
    pub resources: Vec<BlobRef>,
    pub selection_revision: u64,
    pub selection_digest: String,
    pub lifecycle_generation: u64,
    pub lifecycle_revision: u64,
    pub operation: NativeMemoryOperation,
    pub state: NativeMemoryState,
    pub previous_digest: Option<String>,
    pub guards: Vec<ProjectionGuard>,
}
fn hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
}
fn candidate(value: &NativeMemoryCandidate) -> Result<()> {
    if value.project_id.is_nil()
        || value.proposal_id.is_nil()
        || value.version == 0
        || value.version > MAX_REVISION
        || !hex(&value.candidate_digest)
    {
        return Err(Error::InvalidInput);
    }
    Ok(())
}
fn selection(project: Uuid, proposal: Uuid) -> NativeNamespaceSelection {
    NativeNamespaceSelection::LearningMemoryControl { project, proposal }
}
fn version(project: Uuid, proposal: Uuid, revision: u64) -> String {
    format!("project.learning.memory-control-version.v1.{project}.{proposal}.{revision}")
}
fn proposal_key(project: Uuid, proposal: Uuid) -> String {
    format!("learning-proposal:{project}:{proposal}")
}
fn evaluation_key(project: Uuid) -> String {
    format!("project.learning-evaluations.v1.{project}")
}
fn lifecycle_key(project: Uuid) -> String {
    format!("project.lifecycle.v1.{project}")
}
fn require_guard(guards: &[ProjectionGuard], key: &str, revision: u64) -> Result<()> {
    if !guards
        .iter()
        .any(|g| g.key == key && g.expected_revision == revision)
    {
        return Err(Error::InvalidInput);
    }
    Ok(())
}
impl NativeMemoryControlRecord {
    pub fn digest(&self) -> Result<String> {
        Ok(hash(&serde_json::to_vec(self)?))
    }
    pub fn validate(&self) -> Result<()> {
        candidate(&self.candidate)?;
        if self.format != 1
            || self.revision == 0
            || self.revision > MAX_REVISION
            || self.original.is_nil()
            || self.original.get_version_num() != 4
            || self.project != self.candidate.project_id
            || self.proposal != self.candidate.proposal_id
            || self.stage.revision != self.candidate.version
            || self.stage.event_sequence == 0
            || self.stage.event_sequence > MAX_REVISION
            || self.stage.command_id.len() > 256
            || Uuid::parse_str(&self.stage.event_id)
                .ok()
                .is_none_or(|v| v.is_nil() || v.to_string() != self.stage.event_id)
            || !hex(&self.metadata.hash)
            || self.metadata.size == 0
            || self.metadata.size > 256 * 1024
            || !hex(&self.selection_digest)
            || self.selection_revision == 0
            || self.selection_revision > MAX_REVISION
            || self.lifecycle_revision > MAX_REVISION
            || self.lifecycle_generation > MAX_REVISION
            || self.guards.len() < 4
            || self.guards.len() > 16
            || self.guards.windows(2).any(|w| w[0].key >= w[1].key)
            || (self.revision == 1) != self.previous_digest.is_none()
            || self.previous_digest.as_ref().is_some_and(|v| !hex(v))
            || (self.state.status == NativeMemoryStatus::Superseded)
                != self.state.superseded_by.is_some()
            || (self.state.pinned && self.state.status != NativeMemoryStatus::Enabled)
            || serde_json::to_vec(self)?.len() > MAX_MEMORY_RECORD
        {
            return Err(Error::InvalidInput);
        }
        if self.resources.is_empty()
            || self.resources.len() > 35
            || !self.resources.contains(&self.metadata)
            || self.resources.windows(2).any(|w| w[0].hash >= w[1].hash)
            || self
                .resources
                .iter()
                .any(|b| !hex(&b.hash) || b.size == 0 || b.size > 16 * 1024 * 1024)
        {
            return Err(Error::InvalidInput);
        }
        if let Some(replacement) = &self.state.superseded_by {
            candidate(replacement)?;
            if replacement.project_id != self.project || replacement == &self.candidate {
                return Err(Error::InvalidInput);
            }
        }
        if !self
            .guards
            .iter()
            .any(|g| g.key == CORE && g.expected_revision > 0)
        {
            return Err(Error::InvalidInput);
        }
        require_guard(
            &self.guards,
            &proposal_key(self.project, self.proposal),
            self.candidate.version,
        )?;
        require_guard(
            &self.guards,
            &evaluation_key(self.project),
            self.selection_revision,
        )?;
        require_guard(
            &self.guards,
            &lifecycle_key(self.project),
            self.lifecycle_revision,
        )
    }
}
/// Pure restriction transition. Enabled state is not proof of evaluation,
/// promotion or current source access; the caller independently requires them.
pub fn learning_memory_next_state(
    operation: &NativeMemoryOperation,
    reference: &NativeMemoryCandidate,
    previous: Option<&NativeMemoryControlRecord>,
    rollback: Option<&NativeMemoryControlRecord>,
) -> Result<NativeMemoryState> {
    candidate(reference)?;
    let prior = previous.filter(|v| v.candidate == *reference);
    let enabled = || NativeMemoryState {
        status: NativeMemoryStatus::Enabled,
        pinned: false,
        superseded_by: None,
    };
    let restricted = |status| NativeMemoryState {
        status,
        pinned: false,
        superseded_by: None,
    };
    let state = match operation {
        NativeMemoryOperation::Enable => enabled(),
        NativeMemoryOperation::Disable => restricted(NativeMemoryStatus::Disabled),
        NativeMemoryOperation::Reject => restricted(NativeMemoryStatus::Rejected),
        NativeMemoryOperation::Expire => restricted(NativeMemoryStatus::Expired),
        NativeMemoryOperation::Delete => restricted(NativeMemoryStatus::Deleted),
        NativeMemoryOperation::Pin => NativeMemoryState {
            pinned: true,
            ..enabled()
        },
        NativeMemoryOperation::Unpin => {
            let mut state = prior.ok_or(Error::InvalidInput)?.state.clone();
            state.pinned = false;
            state
        }
        NativeMemoryOperation::Supersede { replacement } => {
            candidate(replacement)?;
            if replacement.project_id != reference.project_id || replacement == reference {
                return Err(Error::InvalidInput);
            }
            NativeMemoryState {
                status: NativeMemoryStatus::Superseded,
                pinned: false,
                superseded_by: Some(replacement.clone()),
            }
        }
        NativeMemoryOperation::Rollback { revision } => {
            let target = rollback.ok_or(Error::InvalidInput)?;
            let prior = prior.ok_or(Error::InvalidInput)?;
            if *revision == 0
                || *revision >= prior.revision
                || target.revision != *revision
                || target.candidate != *reference
                || target.project != reference.project_id
                || target.proposal != reference.proposal_id
            {
                return Err(Error::InvalidInput);
            }
            target.state.clone()
        }
    };
    Ok(state)
}
impl Store {
    fn validate_learning_memory_sources(
        &self,
        gate: &DispatchGuard<'_>,
        record: &NativeMemoryControlRecord,
    ) -> Result<()> {
        self.validate_dispatch_guard(gate)?;
        record.validate()?;
        let stage = self
            .read_native_namespace_current_with_dispatch(
                gate,
                NativeNamespaceSelection::LearningProposal {
                    project: record.project,
                    proposal: record.proposal,
                },
            )?
            .ok_or(Error::RequestClaimArchiveUnavailable)?;
        let evaluation = self
            .read_native_namespace_current_with_dispatch(
                gate,
                NativeNamespaceSelection::LearningEvaluation {
                    project: record.project,
                },
            )?
            .ok_or(Error::RequestClaimArchiveUnavailable)?;
        if stage.revision != record.candidate.version
            || stage.value.pointer("/request/reference")
                != Some(&serde_json::to_value(&record.candidate)?)
            || stage.value.get("metadata") != Some(&serde_json::to_value(&record.metadata)?)
            || stage.value.get("resources") != Some(&serde_json::to_value(&record.resources)?)
            || evaluation.revision != record.selection_revision
            || hash(&serde_json::to_vec(&evaluation.value)?) != record.selection_digest
        {
            return Err(Error::IntegrityFailed);
        }
        let stage_uuid = stage
            .value
            .pointer("/request/commandId")
            .and_then(Value::as_str)
            .and_then(|v| Uuid::parse_str(v).ok())
            .filter(|v| !v.is_nil())
            .ok_or(Error::IntegrityFailed)?;
        if record.stage.command_id
            != format!(
                "learning-command:{}:{}:{stage_uuid}",
                record.project, record.proposal
            )
        {
            return Err(Error::IntegrityFailed);
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut b = Budget::new();
        original_companion::charge_original(
            &tx,
            &proposal_key(record.project, record.proposal),
            &record.stage.command_id,
            &mut |n| b.charge(n),
        )?;
        original_companion::authenticate_primary(
            &tx,
            &self.key,
            &proposal_key(record.project, record.proposal),
            &record.stage.command_id,
            &stage,
            &mut |n| b.charge(n),
        )?;
        let proof = inventory::authenticated_command_projection_in(
            &tx,
            &proposal_key(record.project, record.proposal),
            &record.stage.command_id,
        )?
        .ok_or(Error::IntegrityFailed)?;
        b.charge(MAX_COMMIT_BYTES)?;
        let (id, project, kind, payload, schema): (String,String,String,String,u32) = tx.query_row(
            "SELECT event_id,project_id,kind,payload_json,schema_version FROM events WHERE sequence=?1",
            [record.stage.event_sequence], |r| Ok((bounded_text(r,0,256)?,bounded_text(r,1,256)?,bounded_text(r,2,256)?,bounded_text(r,3,MAX_COMMIT_BYTES)?,r.get(4)?)))?;
        if proof.result.revision != record.stage.revision
            || proof.result.first_sequence != Some(record.stage.event_sequence)
            || proof.result.last_sequence != Some(record.stage.event_sequence)
            || proof.projection != stage.value
            || id != record.stage.event_id
            || kind != "learningProposalStaged"
            || project != proposal_key(record.project, record.proposal)
            || serde_json::from_str::<Value>(&payload)? != stage.value
            || schema != 1
        {
            return Err(Error::IntegrityFailed);
        }
        b.charge(0)?;
        tx.commit()?;
        Ok(())
    }
}

/// This exact companion is part of the first protected bootstrap recipe only.
pub(super) fn initial_version(
    selection: &NativeNamespaceSelection,
    value: &Value,
) -> Result<Option<ProjectionUpdate>> {
    let NativeNamespaceSelection::LearningMemoryControl { project, proposal } = selection else {
        return Ok(None);
    };
    let record: NativeMemoryControlRecord = serde_json::from_value(value.clone())?;
    record.validate()?;
    if record.revision != 1 || record.project != *project || record.proposal != *proposal {
        return Err(Error::InvalidInput);
    }
    Ok(Some(ProjectionUpdate {
        key: version(*project, *proposal, 1),
        expected_revision: 0,
        value: value.clone(),
    }))
}
fn recipe(record: &NativeMemoryControlRecord) -> Result<(ProjectionUpdate, CommitInventory)> {
    record.validate()?;
    let version = version(record.project, record.proposal, record.revision);
    let attribution = attribution(
        &selection(record.project, record.proposal),
        &serde_json::to_value(record)?,
    )?;
    Ok((
        ProjectionUpdate {
            key: version.clone(),
            expected_revision: 0,
            value: serde_json::to_value(record)?,
        },
        CommitInventory {
            primary: attribution.clone(),
            command: attribution.clone(),
            events: vec![],
            companions: [(version, attribution)].into(),
        },
    ))
}
impl Store {
    pub fn initialize_learning_memory_control_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        run: &mut NativeNamespaceCensus,
        record: &NativeMemoryControlRecord,
    ) -> Result<NativeNamespaceReceipt> {
        if run.selection != selection(record.project, record.proposal)
            || run.original != record.original
            || record.revision != 1
            || record.previous_digest.is_some()
            || learning_memory_next_state(&record.operation, &record.candidate, None, None)?
                != record.state
        {
            return Err(Error::InvalidInput);
        }
        self.validate_learning_memory_sources(gate, record)?;
        self.initialize_native_namespace(
            gate,
            run,
            &serde_json::to_value(record)?,
            &record.guards,
            &mut |_| Ok(()),
        )
    }
    /// Exact original metadata, including the first bootstrap recipe. Missing
    /// public bytes with retained protected original witnesses refuse recovery.
    pub fn read_learning_memory_control_original_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        project: Uuid,
        proposal: Uuid,
        original: Uuid,
    ) -> Result<Option<NativeMemoryControlRecord>> {
        self.validate_dispatch_guard(gate)?;
        let selected = selection(project, proposal);
        let name = selected.selected()?;
        let command = selected.command(original)?;
        if original.is_nil() || original.get_version_num() != 4 {
            return Err(Error::InvalidInput);
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut b = Budget::new();
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM commands WHERE command_id=?1)",
            [&command],
            |r| r.get::<_, bool>(0),
        )? {
            // A different existing revision is not a witness for this exact
            // request. Fresh publication still requires protected-current state
            // and revision CAS; absence here issues no initialization authority.
            if execution_receipts::command_evidence_present(&tx, &command, &mut |n| b.charge(n))? {
                return Err(Error::IntegrityFailed);
            }
            tx.commit()?;
            return Ok(None);
        }
        original_companion::charge_original(&tx, &name, &command, &mut |n| b.charge(n))?;
        let proof = inventory::authenticated_command_projection_in(&tx, &name, &command)?
            .ok_or(Error::IntegrityFailed)?;
        let record: NativeMemoryControlRecord = serde_json::from_value(proof.projection.clone())?;
        record.validate()?;
        if record.project != project
            || record.proposal != proposal
            || record.original != original
            || proof.result.revision != record.revision
            || proof.ownership != selected.attribution().ownership
        {
            return Err(Error::IntegrityFailed);
        }
        if record.revision == 1 {
            tx.commit()?;
            drop(c);
            let receipt = self
                .read_native_namespace_initialization(gate, selected, original)?
                .ok_or(Error::IntegrityFailed)?;
            if receipt.projection.value != serde_json::to_value(&record)? {
                return Err(Error::IntegrityFailed);
            }
            return Ok(Some(record));
        }
        let (update, inventory) = recipe(&record)?;
        let updates = [update];
        let prepared = PreparedCommit::new(
            &name,
            record.revision - 1,
            &command,
            &proof.projection,
            &[],
            &updates,
            &record.guards,
            Some(&inventory),
            0,
        )?;
        b.charge(prepared.commit_bytes)?;
        execution_receipts::authenticate_guarded_witness_charged(
            &tx,
            &self.key,
            &prepared,
            &mut |n| b.charge(n),
        )?;
        b.charge(0)?;
        tx.commit()?;
        Ok(Some(record))
    }
    pub fn read_learning_memory_control_version_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        project: Uuid,
        proposal: Uuid,
        revision: u64,
    ) -> Result<NativeMemoryControlRecord> {
        self.validate_dispatch_guard(gate)?;
        if revision == 0 || revision > MAX_REVISION {
            return Err(Error::InvalidInput);
        }
        let name = version(project, proposal, revision);
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut b = Budget::new();
        b.charge(MAX_MEMORY_RECORD)?;
        let (stored, bytes): (u64, String) = tx
            .query_row(
                "SELECT revision,value_json FROM projections WHERE projection_key=?1",
                [&name],
                |r| Ok((r.get(0)?, bounded_text(r, 1, MAX_MEMORY_RECORD)?)),
            )
            .optional()?
            .ok_or(Error::RequestClaimArchiveUnavailable)?;
        let record: NativeMemoryControlRecord = serde_json::from_str(&bytes)?;
        record.validate()?;
        if stored != 1
            || record.project != project
            || record.proposal != proposal
            || record.revision != revision
        {
            return Err(Error::IntegrityFailed);
        }
        let original = selection(project, proposal).command(record.original)?;
        original_companion::charge_original(
            &tx,
            &selection(project, proposal).selected()?,
            &original,
            &mut |n| b.charge(n),
        )?;
        original_companion::authenticate(
            &tx,
            &self.key,
            &selection(project, proposal).selected()?,
            &original,
            &name,
            &Projection {
                revision: 1,
                value: serde_json::to_value(&record)?,
            },
            &mut |n| b.charge(n),
        )?;
        b.charge(0)?;
        tx.commit()?;
        drop(c);
        let exact = self
            .read_learning_memory_control_original_with_dispatch(
                gate,
                project,
                proposal,
                record.original,
            )?
            .ok_or(Error::IntegrityFailed)?;
        if exact != record {
            return Err(Error::IntegrityFailed);
        }
        Ok(record)
    }
    pub fn commit_learning_memory_control_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        record: &NativeMemoryControlRecord,
    ) -> Result<NativeNamespaceReceipt> {
        self.validate_dispatch_guard(gate)?;
        record.validate()?;
        if let Some(original) = self.read_learning_memory_control_original_with_dispatch(
            gate,
            record.project,
            record.proposal,
            record.original,
        )? {
            if original != *record {
                return Err(Error::IdempotencyConflict);
            }
            return Ok(NativeNamespaceReceipt {
                original: record.original,
                projection: Projection {
                    revision: record.revision,
                    value: serde_json::to_value(record)?,
                },
                result: CommitResult {
                    revision: record.revision,
                    first_sequence: None,
                    last_sequence: None,
                    duplicate: true,
                },
            });
        }
        if record.revision < 2 {
            return Err(Error::InvalidInput);
        }
        if !self.learning_memory_controls_activated_with_dispatch(gate)? {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        self.validate_learning_memory_sources(gate, record)?;
        let selected = selection(record.project, record.proposal);
        let current = self
            .read_native_namespace_current_with_dispatch(gate, selected.clone())?
            .ok_or(Error::RequestClaimArchiveUnavailable)?;
        let previous: NativeMemoryControlRecord = serde_json::from_value(current.value)?;
        previous.validate()?;
        if current.revision != previous.revision
            || previous.revision.checked_add(1) != Some(record.revision)
            || record.previous_digest.as_deref() != Some(previous.digest()?.as_str())
        {
            return Err(Error::RevisionConflict {
                expected: record.revision - 1,
                actual: current.revision,
            });
        }
        let rollback = match record.operation {
            NativeMemoryOperation::Rollback { revision } => {
                Some(self.read_learning_memory_control_version_with_dispatch(
                    gate,
                    record.project,
                    record.proposal,
                    revision,
                )?)
            }
            _ => None,
        };
        if learning_memory_next_state(
            &record.operation,
            &record.candidate,
            Some(&previous),
            rollback.as_ref(),
        )? != record.state
        {
            return Err(Error::InvalidInput);
        }
        let (update, inventory) = recipe(record)?;
        let result = self.commit_with_inventory_with_dispatch(
            gate,
            &selected.selected()?,
            record.revision - 1,
            &selected.command(record.original)?,
            &serde_json::to_value(record)?,
            &[],
            &[update],
            &record.guards,
            &inventory,
        )?;
        Ok(NativeNamespaceReceipt {
            original: record.original,
            projection: Projection {
                revision: record.revision,
                value: serde_json::to_value(record)?,
            },
            result,
        })
    }
}

pub(super) fn attribution(
    selection: &NativeNamespaceSelection,
    value: &Value,
) -> Result<InventoryAttribution> {
    let mut attribution = selection.attribution();
    if let NativeNamespaceSelection::LearningMemoryControl { project, proposal } = selection {
        let record: NativeMemoryControlRecord = serde_json::from_value(value.clone())?;
        record.validate()?;
        if record.project != *project || record.proposal != *proposal {
            return Err(Error::InvalidInput);
        }
        attribution.resources = record
            .resources
            .iter()
            .map(InventoryResource::blob)
            .collect();
    }
    Ok(attribution)
}
#[cfg(test)]
#[path = "namespace_learning_memory_tests.rs"]
mod tests;
