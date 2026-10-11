//! Exact identities of storage-generated controls. Their own native recipe is
//! checked instead of searching for a recursive receipt for a receipt.
use super::*;
pub(crate) enum Control {
    Anchor,
    BaselinePage,
    Protected(Box<RangeFact>),
    Unresolved,
    MissingOriginal,
    MissingReceipt,
}
fn recipe(
    c: &Connection,
    primary: &str,
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    original_preflight(c, command, charge)?;
    let (fingerprint,result,value):(String,String,String)=c.query_row("SELECT request_hash,result_json,projection_json FROM commands WHERE command_id=?1 AND projection_key=?2",params![command,primary],|r|Ok((bounded(r,0,64)?,bounded(r,1,1024)?,bounded(r,2,MAX_COMMIT_BYTES)?)))?;
    charge(value.len().checked_mul(4).ok_or(Error::InvalidInput)? + result.len())?;
    let result: CommitResult = serde_json::from_str(&result)?;
    if result.duplicate || result.first_sequence.is_some() || result.last_sequence.is_some() {
        return Err(Error::IntegrityFailed);
    }
    let value: Value = serde_json::from_str(&value)?;
    let inventory = inventory();
    let prepared = PreparedCommit::new_internal(
        primary,
        result
            .revision
            .checked_sub(1)
            .ok_or(Error::IntegrityFailed)?,
        command,
        &value,
        &[],
        &[],
        &[],
        Some(&inventory),
        0,
        false,
    )?;
    if prepared.fingerprint != fingerprint {
        return Err(Error::IntegrityFailed);
    }
    charge(0)
}
pub(crate) fn authenticate(
    c: &Connection,
    key: &[u8; 32],
    cut: &RangeCut,
    primary: &str,
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Control> {
    if command == ANCHOR_COMMAND {
        let (anchor, digest) = anchor_charged(c, key, charge)?;
        if primary != ANCHOR || digest != cut.anchor_digest {
            return Err(Error::IntegrityFailed);
        }
        baseline::census_root(c, &anchor.legacy_membership, charge)?;
        recipe(c, primary, command, charge)?;
        return Ok(Control::Anchor);
    }
    if command.starts_with("execution-continuity:baseline:v1:") {
        let (anchor, digest) = anchor_charged(c, key, charge)?;
        if digest != cut.anchor_digest {
            return Err(Error::IntegrityFailed);
        }
        baseline::census_member(c, &anchor.legacy_membership, primary, command, charge)?;
        recipe(c, primary, command, charge)?;
        return Ok(Control::BaselinePage);
    }
    let q = if command.starts_with(RECEIPT_PREFIX) {
        command.to_owned()
    } else if let Some(hash) = command
        .strip_prefix("execution-continuity:footprint:v1:")
        .or_else(|| command.strip_prefix("execution-continuity:content:v1:"))
    {
        if !super::hash(hash) {
            return Err(Error::IntegrityFailed);
        }
        format!("{RECEIPT_PREFIX}{hash}")
    } else {
        return Ok(Control::Unresolved);
    };
    charge(512)?;
    if !c.query_row(
        "SELECT EXISTS(SELECT 1 FROM commands WHERE command_id=?1)",
        [&q],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(Control::MissingReceipt);
    }
    let (receipt, digest) = receipt_charged(c, key, &q, charge)?;
    if receipt.anchor_digest != cut.anchor_digest
        || receipt.sequence > cut.terminal.sequence
        || !((command == q && primary == HEAD)
            || (command == receipt.footprint.command && primary == receipt.footprint.key)
            || receipt
                .content
                .as_ref()
                .is_some_and(|v| command == v.command && primary == v.key))
    {
        return Err(Error::IntegrityFailed);
    }
    charge(512)?;
    if !c.query_row(
        "SELECT EXISTS(SELECT 1 FROM commands WHERE command_id=?1)",
        [&receipt.original.command_id],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(Control::MissingOriginal);
    }
    let proof = authenticate_original(c, &receipt, digest, charge)?;
    recipe(c, primary, command, charge)?;
    charge(std::mem::size_of::<RangeFact>())?;
    Ok(Control::Protected(Box::new(proof)))
}
