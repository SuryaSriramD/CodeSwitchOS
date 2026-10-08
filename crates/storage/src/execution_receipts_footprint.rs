//! Private routing-name content for every original commit. The protected Q
//! contains only this source's fixed locator and commitment. Keys are not safe
//! export metadata and no cleanup/redaction authority is created here.
use super::*;
const KEY_PREFIX: &str = "execution.continuity.footprint.v1.";
const COMMAND_PREFIX: &str = "execution-continuity:footprint:v1:";
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Write {
    pub(super) primary: bool,
    pub(super) key: String,
    pub(super) before_revision: u64,
    pub(super) after_revision: u64,
    pub(super) value_digest: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Content {
    format: u32,
    receipt_command: String,
    attribution: String,
    pub(super) writes: Vec<Write>,
}
pub(super) fn value_digest(value: &Value) -> Result<String> {
    digest(
        "CodeSwitchOS/execution-continuity/projection-after/v1",
        value,
    )
}
pub(super) fn key(original: &str) -> String {
    format!("{KEY_PREFIX}{}", suffix(original))
}
pub(super) fn command(original: &str) -> String {
    format!("{COMMAND_PREFIX}{}", suffix(original))
}
fn write(primary: bool, key: &str, before: u64, value: &Value) -> Result<Write> {
    Ok(Write {
        primary,
        key: key.into(),
        before_revision: before,
        after_revision: before.checked_add(1).ok_or(Error::InvalidInput)?,
        value_digest: value_digest(value)?,
    })
}
fn content(original: &str, mut writes: Vec<Write>) -> Content {
    writes.sort_by(|a, b| a.key.cmp(&b.key));
    Content {
        format: FORMAT,
        receipt_command: receipt_command(original),
        attribution: "applicationSharedRoutingUnresolved".into(),
        writes,
    }
}
pub(super) fn prepare(prepared: &PreparedCommit<'_>) -> Result<Content> {
    let value: Value = serde_json::from_str(&prepared.projection_json)?;
    let mut writes = vec![write(
        true,
        prepared.key,
        prepared.expected_revision,
        &value,
    )?];
    for update in &prepared.updates {
        writes.push(write(
            false,
            &update.key,
            update.expected_revision,
            &update.value,
        )?);
    }
    let content = content(prepared.command_id, writes);
    if serde_json::to_vec(&content)?.len() > RECORD_BYTES {
        return Err(Error::InvalidInput);
    }
    Ok(content)
}
pub(super) fn reference(original: &str, content: &Content) -> Result<ContentRef> {
    Ok(ContentRef {
        key: key(original),
        command: command(original),
        digest: digest(
            "CodeSwitchOS/execution-continuity/private-footprint/v1",
            content,
        )?,
        bytes: serde_json::to_vec(content)?.len() as u64,
    })
}
pub(super) fn quote(
    primary: &str,
    original: &str,
    value: &Value,
    updates: &[&ProjectionUpdate],
) -> Result<(ContentRef, usize)> {
    let before = i64::MAX as u64 - 1;
    let mut writes = vec![write(true, primary, before, value)?];
    for update in updates {
        writes.push(write(false, &update.key, before, &update.value)?);
    }
    let content = content(original, writes);
    let reference = reference(original, &content)?;
    let bytes = private_cost(
        &reference.key,
        0,
        &reference.command,
        &serde_json::to_value(content)?,
    )?;
    Ok((reference, bytes))
}
pub(super) fn validate_reference(receipt: &Receipt) -> Result<()> {
    let reference = &receipt.footprint;
    if reference.key != key(&receipt.original.command_id)
        || reference.command != command(&receipt.original.command_id)
        || !hash(&reference.digest)
        || reference.bytes == 0
        || reference.bytes > RECORD_BYTES as u64
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
pub(super) fn read(c: &Connection, receipt: &Receipt) -> Result<Option<Content>> {
    validate_reference(receipt)?;
    let reference = &receipt.footprint;
    let Some(proof) = fixed(c, &reference.key, &reference.command)? else {
        return Ok(None);
    };
    if proof.result.revision != 1
        || proof.result.first_sequence.is_some()
        || proof.result.last_sequence.is_some()
    {
        return Err(Error::IntegrityFailed);
    }
    let content: Content = serde_json::from_value(proof.projection)?;
    if content.format != FORMAT
        || content.receipt_command != receipt_command(&receipt.original.command_id)
        || content.attribution != "applicationSharedRoutingUnresolved"
        || reference != &self::reference(&receipt.original.command_id, &content)?
        || content.writes.is_empty()
        || content.writes.len() > MAX_DEPENDENT_PROJECTIONS + 1
    {
        return Err(Error::IntegrityFailed);
    }
    let mut primary = 0;
    let mut previous = None;
    for write in &content.writes {
        validate_id(&write.key)?;
        if private_key(&write.key)
            || !hash(&write.value_digest)
            || write.before_revision >= i64::MAX as u64
            || write.after_revision != write.before_revision + 1
            || previous.is_some_and(|key: &str| key >= write.key.as_str())
        {
            return Err(Error::IntegrityFailed);
        }
        if write.primary {
            primary += 1;
            if write.key != receipt.original.primary_key {
                return Err(Error::IntegrityFailed);
            }
        }
        previous = Some(write.key.as_str());
    }
    if primary != 1 {
        return Err(Error::IntegrityFailed);
    }
    let execution = content.writes.iter().find(|write| write.key == EXECUTION);
    match (receipt.content.is_some(), execution) {
        (true, Some(write))
            if write.before_revision == receipt.before.revision
                && write.after_revision == receipt.after.revision => {}
        (false, None) => {}
        _ => return Err(Error::IntegrityFailed),
    }
    Ok(Some(content))
}
pub(super) fn validate_original(content: &Content, row: &OriginalRow) -> Result<()> {
    let result: CommitResult = serde_json::from_str(&row.result_json)?;
    let value: Value = serde_json::from_str(&row.projection_json)?;
    let primary = content
        .writes
        .iter()
        .find(|write| write.primary)
        .ok_or(Error::IntegrityFailed)?;
    if primary.key != row.key
        || primary.after_revision != result.revision
        || primary.value_digest != value_digest(&value)?
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
pub(super) fn validate_execution(content: &Content, projection: &Projection) -> Result<()> {
    let write = content
        .writes
        .iter()
        .find(|write| write.key == EXECUTION)
        .ok_or(Error::IntegrityFailed)?;
    if write.after_revision != projection.revision
        || write.value_digest != value_digest(&projection.value)?
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
pub(super) fn validate_applied(c: &Connection, content: &Content) -> Result<()> {
    for write in &content.writes {
        let projection = c
            .query_row(
                "SELECT revision,value_json FROM projections WHERE projection_key=?1",
                [&write.key],
                |r| Ok((r.get::<_, u64>(0)?, bounded(r, 1, MAX_COMMIT_BYTES)?)),
            )
            .optional()?
            .ok_or(Error::IntegrityFailed)?;
        if projection.0 != write.after_revision
            || value_digest(&serde_json::from_str(&projection.1)?)? != write.value_digest
        {
            return Err(Error::IntegrityFailed);
        }
    }
    Ok(())
}
pub(super) fn publish(
    tx: &rusqlite::Transaction<'_>,
    key: &[u8; 32],
    original: &str,
    content: Content,
    observer: &mut impl FnMut(observation::CommitBoundary) -> Result<()>,
) -> Result<()> {
    let name = self::key(original);
    let command = self::command(original);
    let value = serde_json::to_value(content)?;
    let inventory = inventory();
    let prepared = PreparedCommit::new_internal(
        &name,
        0,
        &command,
        &value,
        &[],
        &[],
        &[],
        Some(&inventory),
        0,
        false,
    )?;
    if prepared.apply(tx, key, observer)?.duplicate {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
