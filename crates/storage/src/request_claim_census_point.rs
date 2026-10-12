//! Bounded positive request-leaf joins for retained archive command pages.
//! No negative claim, Fresh owner, full-tree coverage or activation is returned.
use super::*;
use crate::commit_engine::execution_receipts::original_companion;

pub(crate) struct RootBinding<'a> {
    pub epoch: Uuid,
    pub revision: u64,
    pub command: &'a str,
}

fn root_preflight(c: &Connection, charge: &mut impl FnMut(usize) -> Result<()>) -> Result<()> {
    charge(3 * ROOT_BYTES + 256 + 64 + 512)?;
    let head_length: Option<usize> = c
        .query_row(
            "SELECT length(CAST(commit_digest AS BLOB)) FROM request_claim_head WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    if head_length.is_some_and(|v| v > 64) {
        return Err(Error::InvalidInput);
    }
    let command: String = c
        .query_row(
            "SELECT command_id FROM request_claim_roots ORDER BY revision DESC LIMIT 1",
            [],
            |r| bounded_text(r, 0, 256),
        )
        .optional()?
        .ok_or(Error::IntegrityFailed)?;
    let primary: String = c
        .query_row(
            "SELECT projection_key FROM commands WHERE command_id=?1",
            [&command],
            |r| bounded_text(r, 0, 256),
        )
        .optional()?
        .ok_or(Error::IntegrityFailed)?;
    original_companion::charge_original(c, &primary, &command, charge)
}

pub(super) fn authenticated_root(
    c: &Connection,
    key: &[u8; 32],
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<AuthenticatedRoot> {
    root_preflight(c, charge)?;
    let root = current_root(c, key)?.ok_or(Error::IntegrityFailed)?;
    // Authenticate the root's original P/Q too; the signed root event by itself
    // must not mask missing schema/private footprint evidence of its producer.
    let root_primary: String = c.query_row(
        "SELECT projection_key FROM commands WHERE command_id=?1",
        [&root.commit.body.command_id],
        |r| bounded_text(r, 0, 256),
    )?;
    original_companion::charge_original(c, &root_primary, &root.commit.body.command_id, charge)?;
    let root_original = inventory::authenticated_command_projection_bounded_in(
        c,
        &root_primary,
        &root.commit.body.command_id,
        CLAIM_PROJECTION_BYTES,
    )?
    .ok_or(Error::IntegrityFailed)?;
    original_companion::authenticate_primary(
        c,
        key,
        &root_primary,
        &root.commit.body.command_id,
        &Projection {
            revision: root_original.result.revision,
            value: root_original.projection,
        },
        charge,
    )?;
    charge(0)?;
    Ok(root)
}

/// The caller supplies its captured root and selected original identity. This
/// reauthenticates that root, the 256-bit membership path, exact original and
/// original P/Q/private witness in the caller's existing database snapshot.
pub(crate) fn authenticate_original(
    c: &Connection,
    key: &[u8; 32],
    captured: RootBinding<'_>,
    record: &ordinary_archive::ProtectedRequestRecord,
    original_command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<String> {
    record.validate()?;
    validate_id(original_command)?;
    if captured.epoch.is_nil() || captured.revision == 0 {
        return Err(Error::InvalidInput);
    }
    validate_id(captured.command)?;
    let root = authenticated_root(c, key, charge)?;
    if root.commit.body.epoch != captured.epoch.to_string()
        || root.commit.body.revision != captured.revision
        || root.commit.body.command_id != captured.command
    {
        return Err(Error::IntegrityFailed);
    }
    // The existing proof reader makes at most DEPTH+1 fixed bounded node
    // reads; charge that entire upper bound before it owns any path bytes.
    charge(
        (DEPTH + 1)
            .checked_mul(NODE_BYTES + 256)
            .ok_or(Error::InvalidInput)?,
    )?;
    let leaf = prove(c, &root.commit.body.root_hash, record.identity.request_id)?
        .leaf
        .ok_or(Error::IntegrityFailed)?;
    let leaf = leaf.ordinary()?;
    let id = &record.identity;
    if leaf.project_id != id.project_id.to_string()
        || leaf.conversation_id != id.conversation_id.to_string()
        || leaf.turn_id != id.turn_id.to_string()
        || leaf.descriptor_digest != id.descriptor_digest
        || leaf.projection_key != id.request_key()
        || leaf
            .receipt_command_id
            .as_deref()
            .unwrap_or(&leaf.request_id)
            != original_command
    {
        return Err(Error::IntegrityFailed);
    }
    original_companion::charge_original(c, &leaf.projection_key, original_command, charge)?;
    let original = inventory::authenticated_command_projection_bounded_in(
        c,
        &leaf.projection_key,
        original_command,
        CLAIM_PROJECTION_BYTES,
    )?
    .ok_or(Error::IntegrityFailed)?;
    if original.ownership != record.attribution().ownership
        || projection_digest(
            &leaf.projection_key,
            original.result.revision,
            &original.projection,
        )? != leaf.projection_digest
        || serde_json::from_value::<ordinary_archive::ProtectedRequestRecord>(
            original.projection.clone(),
        )? != *record
    {
        return Err(Error::IntegrityFailed);
    }
    original_companion::authenticate_primary(
        c,
        key,
        &leaf.projection_key,
        original_command,
        &Projection {
            revision: original.result.revision,
            value: original.projection,
        },
        charge,
    )?;
    charge(0)?;
    Ok(root.digest)
}

#[cfg(test)]
#[path = "request_claim_census_point_tests.rs"]
mod tests;
