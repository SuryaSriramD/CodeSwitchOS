//! Indexed positive owner relations for one observed blob. Exhausting this
//! public index does not prove absence of untracked legacy or shared ownership.
use super::*;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Cursor {
    kind: String,
    id: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Fact {
    pub(crate) cursor: Cursor,
    record_digest: String,
    origin_digest: String,
    reference_digest: String,
    pub(crate) authenticated: bool,
    pub(crate) ownership: InventoryOwnership,
}
impl Fact {
    pub(crate) fn validate(&self) -> Result<()> {
        inventory::census_relations::kind(&self.cursor.kind)?;
        validate_id(&self.cursor.id)?;
        if !hash(&self.record_digest)
            || !hash(&self.origin_digest)
            || !hash(&self.reference_digest)
            || self.ownership.projects.len() > 64
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
}
pub(crate) fn next(
    c: &Connection,
    key: &[u8; 32],
    blob: &BlobRef,
    after: Option<&Cursor>,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Option<Fact>> {
    if !hash(&blob.hash) || blob.size > 64 * 1024 * 1024 {
        return Err(Error::IntegrityFailed);
    }
    charge(512)?;
    let (kind, id) = after.map_or(("", ""), |v| (v.kind.as_str(), v.id.as_str()));
    let selected:Option<(String,String,usize)>=c.query_row("SELECT record_kind,record_id,length(CAST(reference_json AS BLOB)) FROM data_inventory_references INDEXED BY data_inventory_resource WHERE resource_kind='blob' AND resource_id=?1 AND (record_kind,record_id)>(?2,?3) ORDER BY record_kind,record_id LIMIT 1",params![blob.hash,kind,id],|r|Ok((bounded(r,0,16)?,bounded(r,1,256)?,r.get(2)?))).optional()?;
    let Some((kind, id, bytes)) = selected else {
        return Ok(None);
    };
    if bytes > 4096 {
        return Err(Error::InvalidInput);
    }
    charge(bytes + 512)?;
    let reference:String=c.query_row("SELECT reference_json FROM data_inventory_references WHERE resource_kind='blob' AND resource_id=?1 AND record_kind=?2 AND record_id=?3",params![blob.hash,kind,id],|r|bounded(r,0,4096))?;
    if serde_json::from_str::<InventoryResource>(&reference)? != InventoryResource::blob(blob) {
        return Err(Error::IntegrityFailed);
    }
    let origin:String=c.query_row("SELECT origin_command_id FROM data_inventory_records WHERE record_kind=?1 AND record_id=?2",params![kind,id],|r|bounded(r,0,256)).optional()?.ok_or(Error::IntegrityFailed)?;
    inventory::census_relations::authenticate(
        c,
        inventory::census_relations::kind(&kind)?,
        &id,
        &origin,
        charge,
    )?;
    charge(4096)?;
    let owner: String = c.query_row(
        "SELECT ownership_json FROM data_inventory_records WHERE record_kind=?1 AND record_id=?2",
        params![kind, id],
        |r| bounded(r, 0, 4096),
    )?;
    let ownership: InventoryOwnership = serde_json::from_str(&owner)?;
    charge(512)?;
    let primary: String = c
        .query_row(
            "SELECT projection_key FROM commands WHERE command_id=?1",
            [&origin],
            |r| bounded(r, 0, 256),
        )
        .optional()?
        .ok_or(Error::IntegrityFailed)?;
    let cut = super::capture(c, key, charge)?;
    let authenticated = if private_command(&origin) {
        matches!(
            controls::authenticate(c, key, &cut, &primary, &origin, charge)?,
            controls::Control::Protected(_)
                | controls::Control::Anchor
                | controls::Control::BaselinePage
        )
    } else {
        let q = receipt_command(&origin);
        charge(512)?;
        if !c.query_row(
            "SELECT EXISTS(SELECT 1 FROM commands WHERE command_id=?1)",
            [&q],
            |r| r.get::<_, bool>(0),
        )? {
            false
        } else {
            let (receipt, digest) = receipt_charged(c, key, &q, charge)?;
            if receipt.original.command_id != origin
                || receipt.original.primary_key != primary
                || receipt.anchor_digest != cut.anchor_digest
                || receipt.sequence > cut.terminal.sequence
            {
                return Err(Error::IntegrityFailed);
            }
            authenticate_original(c, &receipt, digest, charge)?;
            true
        }
    };
    let fact = Fact {
        record_digest: hex::encode(Sha256::digest(serde_json::to_vec(&(&kind, &id))?)),
        origin_digest: hex::encode(Sha256::digest(origin.as_bytes())),
        reference_digest: hex::encode(Sha256::digest(reference.as_bytes())),
        cursor: Cursor { kind, id },
        authenticated,
        ownership,
    };
    fact.validate()?;
    charge(0)?;
    Ok(Some(fact))
}
