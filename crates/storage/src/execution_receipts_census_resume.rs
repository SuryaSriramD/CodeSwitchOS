//! Exact native restart interval for census v2. This authenticates Q successors,
//! not physical survivor completeness or authority to resume arbitrary work.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CoreCheckpoint {
    format: u32,
    previous_command: String,
    command: String,
    instance: Uuid,
    generation: u64,
    revision: u64,
    previous: RangeCursor,
    current: RangeCursor,
}
impl CoreCheckpoint {
    pub(crate) fn validate(&self) -> Result<()> {
        validate_id(&self.previous_command)?;
        validate_id(&self.command)?;
        self.previous.validate()?;
        self.current.validate()?;
        if self.format != 2
            || self.instance.is_nil()
            || self.generation == 0
            || self.revision == 0
            || self.command == self.previous_command
            || self.previous.sequence.checked_add(1) != Some(self.current.sequence)
            || self.previous.command.as_ref() != Some(&receipt_command(&self.previous_command))
            || self.current.command.as_ref() != Some(&receipt_command(&self.command))
            || self.previous.state.revision.checked_add(1) != Some(self.revision)
            || self.current.state.revision != self.revision
            || self.previous.through.checked_add(1) != Some(self.current.through)
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
    /// Historical original identity from this authenticated fixed checkpoint.
    /// This accessor issues no Core or source-resumption authority.
    pub(crate) fn original_command(&self) -> &str {
        &self.command
    }
    pub(crate) fn guard(&self) -> ProjectionGuard {
        ProjectionGuard {
            key: EXECUTION.into(),
            expected_revision: self.revision,
        }
    }
}
fn position(
    c: &Connection,
    key: &[u8; 32],
    primary: &str,
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<(Receipt, RangeCursor)> {
    let q = receipt_command(command);
    let (receipt, digest) = receipt_charged(c, key, &q, charge)?;
    if receipt.original.primary_key != primary
        || receipt.original.command_id != command
        || command_at(c, receipt.sequence, charge)? != q
    {
        return Err(Error::IntegrityFailed);
    }
    authenticate_original(c, &receipt, digest.clone(), charge)?;
    let cursor = RangeCursor {
        sequence: receipt.sequence,
        command: Some(q),
        digest,
        state: receipt.after.clone(),
        through: receipt.through_event_sequence,
    };
    cursor.validate()?;
    Ok((receipt, cursor))
}
fn contiguous(before: &RangeCursor, receipt: &Receipt, after: &RangeCursor) -> Result<()> {
    if before.sequence.checked_add(1) != Some(after.sequence)
        || receipt.previous_digest != before.digest
        || receipt.before != before.state
        || after.through < before.through
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
fn core(
    c: &Connection,
    key: &[u8; 32],
    checkpoint: &CoreCheckpoint,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    checkpoint.validate()?;
    let (receipt, current) = position(c, key, EXECUTION, &checkpoint.command, charge)?;
    if current != checkpoint.current {
        return Err(Error::IntegrityFailed);
    }
    contiguous(&checkpoint.previous, &receipt, &current)?;
    original_preflight(c, &checkpoint.command, charge)?;
    let original = original(c, &checkpoint.command)?.ok_or(Error::IntegrityFailed)?;
    charge(original.projection_json.len())?;
    let value: Value = serde_json::from_str(&original.projection_json)?;
    let expected_digest = hex::encode(Sha256::digest(serde_json::to_vec(&(
        "beginCore",
        &checkpoint.command,
        checkpoint.revision - 1,
    ))?));
    if value.get("digest").and_then(Value::as_str) != Some(expected_digest.as_str())
        || value
            .pointer("/snapshot/coreInstance")
            .and_then(Value::as_str)
            != Some(checkpoint.instance.to_string().as_str())
        || value
            .pointer("/snapshot/coreGeneration")
            .and_then(Value::as_u64)
            != Some(checkpoint.generation)
        || value.pointer("/snapshot/revision").and_then(Value::as_u64) != Some(checkpoint.revision)
        || original.events.len() != 1
    {
        return Err(Error::IntegrityFailed);
    }
    let event = &original.events[0].0;
    if event.project_id != "application:execution"
        || event.kind != "executionAuthorityChanged"
        || event.sequence != checkpoint.current.through
        || event.payload
            != serde_json::json!({"type":"coreStarted","coreGeneration":checkpoint.generation,"coreInstance":checkpoint.instance})
    {
        return Err(Error::IntegrityFailed);
    }
    charge(0)
}
/// The only allowed extra current Q is one exact Core startup. Both its current
/// execution body and supplied native session must agree. No prefix is exempt.
pub(crate) fn current(
    c: &Connection,
    key: &[u8; 32],
    primary: &str,
    previous: &str,
    native_core: Option<(Uuid, u64)>,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Option<CoreCheckpoint>> {
    let (_, prior) = position(c, key, primary, previous, charge)?;
    let cut = super::capture(c, key, charge)?;
    if cut.terminal == prior {
        return Ok(None);
    }
    let (instance, generation) = native_core.ok_or(Error::RequestClaimArchiveUnavailable)?;
    let q = cut
        .terminal
        .command
        .as_ref()
        .ok_or(Error::IntegrityFailed)?;
    let (receipt, _) = receipt_charged(c, key, q, charge)?;
    if receipt.original.primary_key != EXECUTION {
        return Err(Error::IntegrityFailed);
    }
    let result = CoreCheckpoint {
        format: 2,
        previous_command: previous.into(),
        command: receipt.original.command_id,
        instance,
        generation,
        revision: cut.terminal.state.revision,
        previous: prior,
        current: cut.terminal,
    };
    core(c, key, &result, charge)?;
    // capture authenticates the exact current execution body against this Q's
    // after-state. Historical startup evidence alone cannot select a new Core.
    result.validate()?;
    Ok(Some(result))
}
/// Every census revision must be the immediate native successor. A checkpoint
/// accounts for exactly one fixed startup between its two census originals.
pub(crate) fn transition(
    c: &Connection,
    key: &[u8; 32],
    primary: &str,
    previous: &str,
    selected: &str,
    checkpoint: Option<&CoreCheckpoint>,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    let (_, prior) = position(c, key, primary, previous, charge)?;
    let (receipt, after) = position(c, key, primary, selected, charge)?;
    let before = if let Some(checkpoint) = checkpoint {
        if checkpoint.previous_command != previous || checkpoint.previous != prior {
            return Err(Error::IntegrityFailed);
        }
        core(c, key, checkpoint, charge)?;
        &checkpoint.current
    } else {
        &prior
    };
    contiguous(before, &receipt, &after)?;
    if receipt.original.primary_key != primary
        || before.state != after.state
        || before.through != after.through
    {
        return Err(Error::IntegrityFailed);
    }
    charge(0)
}

impl CoreCheckpoint {
    pub(crate) fn covers(&self, command: &str) -> bool {
        self.command == command
    }
}
/// Indexed immediate successor used to locate the one saved census checkpoint
/// for a historical restart; the caller authenticates its complete run recipe.
pub(crate) fn checkpoint_after(
    c: &Connection,
    key: &[u8; 32],
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<(String, String)> {
    let (_, prior) = position(c, key, EXECUTION, command, charge)?;
    let next = command_at(
        c,
        prior.sequence.checked_add(1).ok_or(Error::InvalidInput)?,
        charge,
    )?;
    let (receipt, digest) = receipt_charged(c, key, &next, charge)?;
    authenticate_original(c, &receipt, digest.clone(), charge)?;
    let after = RangeCursor {
        sequence: receipt.sequence,
        command: Some(next),
        digest,
        state: receipt.after.clone(),
        through: receipt.through_event_sequence,
    };
    contiguous(&prior, &receipt, &after)?;
    Ok((receipt.original.primary_key, receipt.original.command_id))
}
