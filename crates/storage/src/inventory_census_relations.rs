//! Bounded exact attribution and both directions of resource references on the
//! census transaction. Public inventory proof still requires its caller's P/Q
//! and private-footprint authentication; physical blobs are a separate domain.
use super::*;
pub(crate) fn kind(value: &str) -> Result<InventoryRecordKind> {
    match value {
        "projection" => Ok(InventoryRecordKind::Projection),
        "command" => Ok(InventoryRecordKind::Command),
        "event" => Ok(InventoryRecordKind::Event),
        _ => Err(Error::IntegrityFailed),
    }
}
fn record_charge(
    c: &Connection,
    kind: InventoryRecordKind,
    id: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<bool> {
    let (table, key, columns, limits): (&str, &str, &[&str], &[usize]) = match kind {
        InventoryRecordKind::Projection => (
            "projections",
            "projection_key",
            &["projection_key", "revision", "value_json"],
            &[256, 32, MAX_COMMIT_BYTES],
        ),
        InventoryRecordKind::Command => (
            "commands",
            "command_id",
            &[
                "command_id",
                "projection_key",
                "request_hash",
                "result_json",
                "projection_json",
                "recorded_at",
            ],
            &[256, 256, 64, 1024, MAX_COMMIT_BYTES, 128],
        ),
        InventoryRecordKind::Event => (
            "events",
            "sequence",
            &[
                "sequence",
                "event_id",
                "project_id",
                "kind",
                "payload_json",
                "recorded_at",
                "schema_version",
            ],
            &[32, 256, 256, 256, MAX_COMMIT_BYTES, 128, 32],
        ),
    };
    charge(512)?;
    let lengths = columns
        .iter()
        .map(|v| format!("length(CAST({v} AS BLOB))"))
        .collect::<Vec<_>>()
        .join(",");
    let sizes: Option<Vec<usize>> = c
        .query_row(
            &format!("SELECT {lengths} FROM {table} WHERE {key}=?1"),
            [id],
            |r| (0..columns.len()).map(|i| r.get(i)).collect(),
        )
        .optional()?;
    let Some(sizes) = sizes else { return Ok(false) };
    for (n, max) in sizes.into_iter().zip(limits) {
        if n > *max {
            return Err(Error::InvalidInput);
        }
        charge(n + 8)?;
    }
    Ok(true)
}
pub(crate) fn exists(
    c: &Connection,
    kind: InventoryRecordKind,
    id: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<bool> {
    if kind == InventoryRecordKind::Event {
        let n = id.parse::<i64>().map_err(|_| Error::IntegrityFailed)?;
        if n <= 0 || n == i64::MAX || n.to_string() != id {
            return Err(Error::IntegrityFailed);
        }
    }
    record_charge(c, kind, id, charge)
}
pub(crate) fn authenticate(
    c: &Connection,
    kind: InventoryRecordKind,
    id: &str,
    origin: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    if !exists(c, kind, id, charge)? {
        return Err(Error::IntegrityFailed);
    }
    // The attribution validator rereads a projection to bind its exact revision.
    if kind == InventoryRecordKind::Projection {
        record_charge(c, kind, id, charge)?;
    }
    charge(512)?;
    let sizes:(usize,usize,usize)=c.query_row("SELECT length(CAST(content_hash AS BLOB)),length(CAST(ownership_json AS BLOB)),length(CAST(origin_command_id AS BLOB)) FROM data_inventory_records WHERE record_kind=?1 AND record_id=?2",params![kind.key(),id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    if sizes.0 > 64 || sizes.1 > 4096 || sizes.2 > 256 {
        return Err(Error::InvalidInput);
    }
    charge(sizes.0 + sizes.1 + sizes.2)?;
    let (saved,owner,original):(String,String,String)=c.query_row("SELECT content_hash,ownership_json,origin_command_id FROM data_inventory_records WHERE record_kind=?1 AND record_id=?2",params![kind.key(),id],|r|Ok((bounded_text(r,0,64)?,bounded_text(r,1,4096)?,bounded_text(r,2,256)?)))?;
    if original != origin {
        return Err(Error::IntegrityFailed);
    }
    charge(512)?;
    let lengths:Vec<usize>=c.query_row("SELECT length(CAST(i.base_request_hash AS BLOB)),length(CAST(i.inventory_json AS BLOB)),length(CAST(c.request_hash AS BLOB)),length(CAST(c.projection_key AS BLOB)),length(CAST(c.result_json AS BLOB)),length(CAST(i.projection_bindings_json AS BLOB)) FROM data_inventory_commits i JOIN commands c ON c.command_id=i.command_id WHERE i.command_id=?1",[origin],|r|(0..6).map(|i|r.get(i)).collect())?;
    for (n, max) in lengths
        .into_iter()
        .zip([64, METADATA_BYTES, 64, 256, 1024, BINDINGS_BYTES])
    {
        if n > max {
            return Err(Error::InvalidInput);
        }
        charge(n.checked_mul(3).ok_or(Error::InvalidInput)?)?;
    }
    let mut budget = ReadBudget::new();
    if record_hash(c, kind, id, &mut budget)?.as_ref() != Some(&saved) {
        return Err(Error::IntegrityFailed);
    }
    let a = authenticated_attribution(c, kind, id, origin, &mut budget)?;
    if serde_json::from_str::<InventoryOwnership>(&owner)? != a.ownership {
        return Err(Error::IntegrityFailed);
    }
    let expected: BTreeMap<_, _> = a
        .resources
        .iter()
        .map(|r| ((r.kind.key(), r.identity.as_str()), r))
        .collect();
    let mut seen = BTreeSet::new();
    charge(512)?;
    let mut query=c.prepare("SELECT length(CAST(resource_kind AS BLOB)),length(CAST(resource_id AS BLOB)),length(CAST(reference_json AS BLOB)),resource_kind,resource_id,reference_json FROM data_inventory_references WHERE record_kind=?1 AND record_id=?2 ORDER BY resource_kind,resource_id LIMIT ?3")?;
    let mut rows = query.query(params![kind.key(), id, RECORD_RESOURCE_LIMIT + 1])?;
    while let Some(row) = rows.next()? {
        if seen.len() == RECORD_RESOURCE_LIMIT {
            return Err(Error::InvalidInput);
        }
        for (i, max) in [32, 256, 4096].into_iter().enumerate() {
            let n: usize = row.get(i)?;
            if n > max {
                return Err(Error::InvalidInput);
            }
            charge(n)?;
        }
        let resource_kind = bounded_text(row, 3, 32)?;
        let resource_id = bounded_text(row, 4, 256)?;
        let body = bounded_text(row, 5, 4096)?;
        let resource: InventoryResource = serde_json::from_str(&body)?;
        validate_resource(&resource)?;
        if resource.kind.key() != resource_kind
            || resource.identity != resource_id
            || expected
                .get(&(resource_kind.as_str(), resource_id.as_str()))
                .copied()
                != Some(&resource)
            || !seen.insert((resource_kind, resource_id))
        {
            return Err(Error::IntegrityFailed);
        }
    }
    if seen.len() != expected.len() {
        return Err(Error::IntegrityFailed);
    }
    charge(0)
}
