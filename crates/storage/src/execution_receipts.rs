//! Storage-owned dense original-commit continuity. Protected receipts contain
//! commitments only; changed execution snapshots are separate private content.
//! No native release, runtime grant or complete producer census is inferred.
use super::*;
use hmac::{Hmac, Mac};
use std::collections::{BTreeMap, BTreeSet};
#[path = "execution_receipts_archive_exclusion.rs"]
mod archive_exclusion;
#[path = "execution_receipts_baseline.rs"]
mod baseline;
#[path = "execution_receipts_desktop_project.rs"]
pub(crate) mod desktop_project;
#[path = "execution_receipts_footprint.rs"]
mod footprint;
#[path = "execution_receipts_original_companion.rs"]
pub(crate) mod original_companion;
pub(crate) use archive_exclusion::authenticated_archive_exclusion;

pub const EXECUTION_CONTINUITY_FORMAT: u32 = 1;
const FORMAT: u32 = EXECUTION_CONTINUITY_FORMAT;
const EXECUTION: &str = "execution.authority.v1";
const ANCHOR: &str = "execution.continuity.anchor.v1";
const ANCHOR_COMMAND: &str = "execution-continuity:anchor:v1";
const HEAD: &str = "execution.continuity.head.v1";
const PREFIX: &str = "execution-continuity:";
const RECEIPT_PREFIX: &str = "execution-continuity:receipt:v1:";
const CONTENT_PREFIX: &str = "execution.continuity.snapshot.v1.";
const RECORD_BYTES: usize = 1024 * 1024;
const MAX_ORPHANS: usize = 4096;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ExecutionContinuityAnchorKind {
    FreshStore,
    LegacyUnproven,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct State {
    revision: u64,
    digest: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Anchor {
    format: u32,
    schema: i64,
    instance: Uuid,
    kind: ExecutionContinuityAnchorKind,
    baseline: State,
    legacy_membership: baseline::Manifest,
    through_event_sequence: u64,
    seal: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OriginalBinding {
    primary_key: String,
    command_id: String,
    request_fingerprint: String,
    content_digest: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ContentRef {
    key: String,
    command: String,
    digest: String,
    bytes: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Receipt {
    format: u32,
    sequence: u64,
    through_event_sequence: u64,
    anchor_digest: String,
    previous_digest: String,
    before: State,
    after: State,
    original: OriginalBinding,
    content: Option<ContentRef>,
    footprint: ContentRef,
    seal: String,
}
/// This is private application-shared content, NOT protected metadata. Store
/// cannot infer all affected projects from worker assignment IDs. Deletion must
/// retain an explicit unresolved-content blocker until native attribution and
/// authenticated redaction are implemented; no automatic cleanup is granted.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SnapshotContent {
    format: u32,
    receipt_command: String,
    attribution: String,
    execution: Projection,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct OriginalRow {
    key: String,
    command: String,
    fingerprint: String,
    result_json: String,
    projection_json: String,
    recorded_at: String,
    events: Vec<(EventRecord, u32)>,
}

fn keyed_mac(key: &[u8; 32], domain: &[u8], value: &impl Serialize) -> Result<Hmac<Sha256>> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
    mac.update(domain);
    mac.update(&serde_json::to_vec(&canonical_value(
        &serde_json::to_value(value)?,
    ))?);
    Ok(mac)
}
fn keyed_seal(key: &[u8; 32], domain: &[u8], value: &impl Serialize) -> Result<String> {
    Ok(hex::encode(
        keyed_mac(key, domain, value)?.finalize().into_bytes(),
    ))
}
impl Anchor {
    fn signing_value(&self) -> Self {
        let mut value = self.clone();
        value.seal.clear();
        value
    }
    fn authenticate(&self, key: &[u8; 32]) -> Result<()> {
        if !hash(&self.seal) {
            return Err(Error::IntegrityFailed);
        }
        keyed_mac(
            key,
            b"CodeSwitchOS/execution-continuity/anchor-seal/v1\0",
            &self.signing_value(),
        )?
        .verify_slice(&hex::decode(&self.seal).map_err(|_| Error::IntegrityFailed)?)
        .map_err(|_| Error::IntegrityFailed)
    }
}
impl Receipt {
    fn signing_value(&self) -> Self {
        let mut value = self.clone();
        value.seal.clear();
        value
    }
    fn authenticate(&self, key: &[u8; 32]) -> Result<()> {
        if !hash(&self.seal) {
            return Err(Error::IntegrityFailed);
        }
        keyed_mac(
            key,
            b"CodeSwitchOS/execution-continuity/receipt-seal/v1\0",
            &self.signing_value(),
        )?
        .verify_slice(&hex::decode(&self.seal).map_err(|_| Error::IntegrityFailed)?)
        .map_err(|_| Error::IntegrityFailed)
    }
}

fn digest(domain: &str, value: &impl Serialize) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(
        &canonical_value(&serde_json::json!([domain, value])),
    )?)))
}
fn hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|v| v.is_ascii_hexdigit() && !v.is_ascii_uppercase())
}
fn application() -> InventoryOwnership {
    InventoryOwnership {
        application: true,
        projects: vec![],
    }
}
fn attribution() -> InventoryAttribution {
    InventoryAttribution {
        ownership: application(),
        resources: vec![],
    }
}
fn inventory() -> CommitInventory {
    CommitInventory {
        primary: attribution(),
        command: attribution(),
        companions: BTreeMap::new(),
        events: vec![],
    }
}
fn suffix(original: &str) -> String {
    hex::encode(Sha256::digest(original.as_bytes()))
}
fn receipt_command(original: &str) -> String {
    format!("{RECEIPT_PREFIX}{}", suffix(original))
}
fn content_key(original: &str) -> String {
    format!("{CONTENT_PREFIX}{}", suffix(original))
}
fn content_command(original: &str) -> String {
    format!("execution-continuity:content:v1:{}", suffix(original))
}
fn private_key(value: &str) -> bool {
    value.starts_with("execution.continuity.")
}
fn private_command(value: &str) -> bool {
    value.starts_with(PREFIX)
}
fn bounded(row: &rusqlite::Row<'_>, column: usize, limit: usize) -> rusqlite::Result<String> {
    let bytes = row.get_ref(column)?.as_str()?;
    if bytes.len() > limit {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(bytes.to_owned())
}
fn execution(c: &Connection) -> Result<Option<Projection>> {
    let raw = c
        .query_row(
            "SELECT revision,value_json FROM projections WHERE projection_key=?1",
            [EXECUTION],
            |r| Ok((r.get::<_, u64>(0)?, bounded(r, 1, MAX_COMMIT_BYTES)?)),
        )
        .optional()?;
    raw.map(|(revision, value)| {
        Ok(Projection {
            revision,
            value: serde_json::from_str(&value)?,
        })
    })
    .transpose()
}
fn state(projection: Option<&Projection>) -> Result<State> {
    Ok(State {
        revision: projection.map_or(0, |p| p.revision),
        digest: digest("CodeSwitchOS/execution-continuity/state/v1", &projection)?,
    })
}
fn fixed(
    c: &Connection,
    name: &str,
    command: &str,
) -> Result<Option<AuthenticatedCommandProjection>> {
    let limit = if name.starts_with(CONTENT_PREFIX) {
        MAX_COMMIT_BYTES
    } else {
        RECORD_BYTES
    };
    let original = inventory::authenticated_command_projection_bounded_in(c, name, command, limit)?;
    let current = inventory::authenticated_latest_projection_bounded_in(c, name, limit)?;
    match (&original, current) {
        (None, None) => Ok(None),
        (Some(first), Some(now))
            if first.ownership == application()
                && now.ownership == application()
                && now.command_id == command
                && first.projection == now.projection
                && first.result == now.result
                && (!name.starts_with(CONTENT_PREFIX)
                    || (first.result.revision == 1
                        && first.result.first_sequence.is_none()
                        && first.result.last_sequence.is_none())) =>
        {
            Ok(original)
        }
        _ => Err(Error::IntegrityFailed),
    }
}
fn anchor(c: &Connection, key: &[u8; 32]) -> Result<(Anchor, String)> {
    let proof = fixed(c, ANCHOR, ANCHOR_COMMAND)?.ok_or(Error::IntegrityFailed)?;
    let value: Anchor = serde_json::from_value(proof.projection.clone())?;
    value.authenticate(key)?;
    if value.format != FORMAT
        || value.schema != 9
        || value.instance.is_nil()
        || !hash(&value.baseline.digest)
        || proof.result.revision != 1
        || proof.result.first_sequence.is_some()
        || proof.result.last_sequence.is_some()
        || (value.kind == ExecutionContinuityAnchorKind::FreshStore
            && value.baseline != state(None)?)
    {
        return Err(Error::IntegrityFailed);
    }
    value
        .legacy_membership
        .validate(value.kind == ExecutionContinuityAnchorKind::FreshStore)?;
    Ok((
        value,
        digest(
            "CodeSwitchOS/execution-continuity/anchor/v1",
            &proof.projection,
        )?,
    ))
}
/// Authenticated historical anchor identity only. Current-open freshness comes
/// separately from the original exclusive creation and bootstrap owner.
pub(crate) fn fresh_creation_anchor(c: &Connection, key: &[u8; 32]) -> Result<String> {
    let (value, digest) = anchor(c, key)?;
    if value.kind != ExecutionContinuityAnchorKind::FreshStore {
        return Err(Error::IntegrityFailed);
    }
    Ok(digest)
}

fn validate_receipt(value: &Receipt, command: &str, revision: u64, key: &[u8; 32]) -> Result<()> {
    value.authenticate(key)?;
    footprint::validate_reference(value)?;
    if value.format != FORMAT
        || value.sequence != revision
        || revision == 0
        || !hash(&value.anchor_digest)
        || !hash(&value.previous_digest)
        || !hash(&value.before.digest)
        || !hash(&value.after.digest)
        || !hash(&value.original.request_fingerprint)
        || !hash(&value.original.content_digest)
        || private_key(&value.original.primary_key)
        || private_command(&value.original.command_id)
        || command != receipt_command(&value.original.command_id)
        || match &value.content {
            Some(body) => {
                value.after.revision
                    != value
                        .before
                        .revision
                        .checked_add(1)
                        .ok_or(Error::IntegrityFailed)?
                    || body.key != content_key(&value.original.command_id)
                    || body.command != content_command(&value.original.command_id)
                    || !hash(&body.digest)
                    || body.bytes == 0
                    || body.bytes > MAX_COMMIT_BYTES as u64
            }
            None => value.after != value.before,
        }
    {
        return Err(Error::IntegrityFailed);
    }
    validate_id(&value.original.primary_key)?;
    validate_id(&value.original.command_id)
}
struct Head {
    receipt: Receipt,
    digest: String,
    command: String,
}
struct Current {
    anchor: Anchor,
    anchor_digest: String,
    head: Option<Head>,
}
fn head(c: &Connection, anchor_digest: &str, key: &[u8; 32]) -> Result<Option<Head>> {
    let Some(proof) = inventory::authenticated_latest_projection_in(c, HEAD)? else {
        return Ok(None);
    };
    if proof.ownership != application()
        || proof.result.first_sequence.is_some()
        || proof.result.last_sequence.is_some()
    {
        return Err(Error::IntegrityFailed);
    }
    let value: Receipt = serde_json::from_value(proof.projection.clone())?;
    validate_receipt(&value, &proof.command_id, proof.result.revision, key)?;
    if value.anchor_digest != anchor_digest {
        return Err(Error::IntegrityFailed);
    }
    Ok(Some(Head {
        receipt: value,
        digest: digest(
            "CodeSwitchOS/execution-continuity/receipt/v1",
            &proof.projection,
        )?,
        command: proof.command_id,
    }))
}
fn original(c: &Connection, command: &str) -> Result<Option<OriginalRow>> {
    original_charged(c, command, &mut |_| Ok(()))
}
fn original_charged(
    c: &Connection,
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Option<OriginalRow>> {
    let row = c.query_row("SELECT projection_key,request_hash,result_json,projection_json,recorded_at FROM commands WHERE command_id=?1", [command], |r| Ok((bounded(r,0,256)?,bounded(r,1,64)?,bounded(r,2,1024)?,bounded(r,3,MAX_COMMIT_BYTES)?,bounded(r,4,128)?))).optional()?;
    let Some((key, fingerprint, result_json, projection_json, recorded_at)) = row else {
        return Ok(None);
    };
    charge(
        key.len()
            + command.len()
            + fingerprint.len()
            + result_json.len()
            + projection_json.len()
            + recorded_at.len(),
    )?;
    let result: CommitResult = serde_json::from_str(&result_json)?;
    if result.duplicate || result.revision == 0 || !hash(&fingerprint) {
        return Err(Error::IntegrityFailed);
    }
    let events = match (result.first_sequence, result.last_sequence) {
        (None, None) => vec![],
        (Some(first), Some(last))
            if first > 0 && last >= first && last - first < MAX_PAGE_SIZE as u64 =>
        {
            let mut query = c.prepare("SELECT sequence,event_id,project_id,kind,payload_json,recorded_at,schema_version FROM events WHERE sequence>=?1 AND sequence<=?2 ORDER BY sequence")?;
            let started = std::time::Instant::now();
            let mut bytes = key.len()
                + command.len()
                + fingerprint.len()
                + result_json.len()
                + projection_json.len()
                + recorded_at.len();
            let mut cursor = query.query(params![first, last])?;
            let mut rows = Vec::new();
            while let Some(r) = cursor.next()? {
                let id = bounded(r, 1, 256)?;
                let project_id = bounded(r, 2, 256)?;
                let kind = bounded(r, 3, 256)?;
                let payload = bounded(r, 4, MAX_COMMIT_BYTES)?;
                let at = bounded(r, 5, 128)?;
                bytes = bytes
                    .checked_add(
                        id.len() + project_id.len() + kind.len() + payload.len() + at.len(),
                    )
                    .ok_or(Error::InvalidInput)?;
                if bytes > 32 * 1024 * 1024 || started.elapsed() > Duration::from_secs(5) {
                    return Err(Error::InvalidInput);
                }
                charge(id.len() + project_id.len() + kind.len() + payload.len() + at.len())?;
                // Check aggregate bytes before parsing or retaining this row.
                rows.push((
                    EventRecord {
                        sequence: r.get(0)?,
                        id,
                        project_id,
                        kind,
                        payload: serde_json::from_str(&payload)?,
                        recorded_at: at,
                    },
                    r.get::<_, u32>(6)?,
                ));
            }
            if rows.len() as u64 != last - first + 1 || rows.iter().any(|(_, v)| *v != 1) {
                return Err(Error::IntegrityFailed);
            }
            rows
        }
        _ => return Err(Error::IntegrityFailed),
    };
    let row = OriginalRow {
        key,
        command: command.to_owned(),
        fingerprint,
        result_json,
        projection_json,
        recorded_at,
        events,
    };
    if serde_json::to_vec(&row)?.len() > 32 * 1024 * 1024 {
        return Err(Error::InvalidInput);
    }
    Ok(Some(row))
}
fn original_digest(row: &OriginalRow) -> Result<String> {
    digest("CodeSwitchOS/execution-continuity/original/v1", row)
}
fn mutation<'a>(
    key: &str,
    value: &'a Value,
    updates: &[&'a ProjectionUpdate],
) -> Option<&'a Value> {
    if key == EXECUTION {
        Some(value)
    } else {
        updates
            .iter()
            .find(|u| u.key == EXECUTION)
            .map(|u| &u.value)
    }
}
pub(super) fn dependent_count(key: &str, value: &Value, updates: &[&ProjectionUpdate]) -> usize {
    2 + usize::from(mutation(key, value, updates).is_some())
}
pub(super) fn add_projection_keys(prepared: &PreparedCommit<'_>, keys: &mut BTreeSet<String>) {
    keys.insert(HEAD.into());
    keys.insert(footprint::key(prepared.command_id));
    if prepared.key == EXECUTION
        || prepared
            .updates
            .iter()
            .any(|update| update.key == EXECUTION)
    {
        keys.insert(content_key(prepared.command_id));
    }
}
fn closed_primary(key: &str) -> bool {
    if matches!(
        key,
        EXECUTION | "execution.admission.v1" | "application.execution.stop.v1"
    ) {
        return true;
    }
    [
        "direct.chat.writer.v1.",
        "source.control.operation.v1.",
        "integration.check.batch.v1.",
        "application.journal.v1.",
    ]
    .iter()
    .any(|prefix| {
        key.strip_prefix(prefix)
            .and_then(|v| Uuid::parse_str(v).ok())
            .is_some_and(|id| !id.is_nil() && key == format!("{prefix}{id}"))
    })
}
fn malformed_primary(key: &str) -> bool {
    [
        "direct.chat.writer.v1.",
        "source.control.operation.v1.",
        "integration.check.batch.v1.",
        "application.journal.v1.",
    ]
    .iter()
    .any(|prefix| key.starts_with(prefix))
        && !closed_primary(key)
}
pub(super) fn reject_reserved(prepared: &PreparedCommit<'_>) -> Result<()> {
    if private_command(prepared.command_id)
        || private_key(prepared.key)
        || prepared.updates.iter().any(|u| private_key(&u.key))
    {
        return Err(Error::InvalidInput);
    }
    Ok(())
}
fn snapshot(original: &str, revision: u64, value: &Value) -> SnapshotContent {
    SnapshotContent {
        format: FORMAT,
        receipt_command: receipt_command(original),
        attribution: "applicationSharedUnresolved".into(),
        execution: Projection {
            revision,
            value: value.clone(),
        },
    }
}
fn content_ref(original: &str, value: &SnapshotContent) -> Result<ContentRef> {
    Ok(ContentRef {
        key: content_key(original),
        command: content_command(original),
        digest: digest(
            "CodeSwitchOS/execution-continuity/private-snapshot/v1",
            value,
        )?,
        bytes: serde_json::to_vec(value)?.len() as u64,
    })
}
fn private_cost(key: &str, revision: u64, command: &str, value: &Value) -> Result<usize> {
    // Quote the exact private inventoried request without admission checks.
    // In particular, an oversized prospective Q must not prevent read-only
    // recovery of an already committed legacy P; apply checks the combined
    // budget only after the original duplicate branch.
    validate_id(command)?;
    let base = canonical_value(&serde_json::to_value((
        key,
        revision,
        value,
        Vec::<NewEvent>::new(),
    ))?);
    let base = serde_json::to_vec(&base)?;
    let bindings =
        inventory::projection_bindings(key, revision, &serde_json::to_string(value)?, &[])?;
    let request = canonical_value(&serde_json::to_value((
        "inventoriedCommitV1",
        hex::encode(Sha256::digest(&base)),
        inventory(),
        bindings,
    ))?);
    base.len()
        .checked_add(serde_json::to_vec(&request)?.len())
        .ok_or(Error::InvalidInput)
}
/// Exact serialization with maximal decimal placeholders gives a conservative
/// byte quote without changing original P request hashes. No effect occurs here.
pub(super) fn budget(
    key: &str,
    command: &str,
    value: &Value,
    updates: &[&ProjectionUpdate],
) -> Result<usize> {
    let content = mutation(key, value, updates).map(|v| snapshot(command, i64::MAX as u64, v));
    let (footprint, footprint_bytes) = footprint::quote(key, command, value, updates)?;
    let record = Receipt {
        format: FORMAT,
        sequence: i64::MAX as u64,
        through_event_sequence: i64::MAX as u64,
        anchor_digest: "f".repeat(64),
        previous_digest: "f".repeat(64),
        before: State {
            revision: i64::MAX as u64,
            digest: "f".repeat(64),
        },
        after: State {
            revision: i64::MAX as u64,
            digest: "f".repeat(64),
        },
        original: OriginalBinding {
            primary_key: key.into(),
            command_id: command.into(),
            request_fingerprint: "f".repeat(64),
            content_digest: "f".repeat(64),
        },
        seal: "f".repeat(64),
        footprint,
        content: content
            .as_ref()
            .map(|v| content_ref(command, v))
            .transpose()?,
    };
    let mut bytes = footprint_bytes
        .checked_add(private_cost(
            HEAD,
            i64::MAX as u64 - 1,
            &receipt_command(command),
            &serde_json::to_value(record)?,
        )?)
        .ok_or(Error::InvalidInput)?;
    if let Some(content) = content {
        bytes = bytes
            .checked_add(private_cost(
                &content_key(command),
                0,
                &content_command(command),
                &serde_json::to_value(content)?,
            )?)
            .ok_or(Error::InvalidInput)?;
    }
    Ok(bytes)
}

pub(super) struct Pending {
    sequence: u64,
    anchor_digest: String,
    previous_digest: String,
    before: State,
    after: State,
    content: Option<SnapshotContent>,
    footprint: footprint::Content,
}
/// Missing original bodies can be intentional private redaction, but each
/// retained orphan must still have its independent protected Q. Unknown or
/// missing Q cannot be classified as an unrelated/non-execution command.
fn orphan_names(c: &Connection) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for query in [
        "SELECT record_id FROM data_inventory_records WHERE record_kind='command' AND NOT EXISTS(SELECT 1 FROM commands WHERE command_id=record_id) ORDER BY record_id LIMIT ?1",
        "SELECT command_id FROM data_inventory_commits i WHERE NOT EXISTS(SELECT 1 FROM commands c WHERE c.command_id=i.command_id) ORDER BY command_id LIMIT ?1",
    ] {
        let mut statement=c.prepare(query)?;
        for name in statement.query_map([MAX_ORPHANS as u64+1],|r|bounded(r,0,256))? { names.insert(name?); if names.len()>MAX_ORPHANS {return Err(Error::InvalidInput);} }
    }
    Ok(names)
}
fn check_one_orphan(c: &Connection, anchor: &Anchor, key: &[u8; 32], name: &str) -> Result<()> {
    if anchor.kind == ExecutionContinuityAnchorKind::LegacyUnproven
        && anchor.legacy_membership.lookup(c, name)?.is_some()
    {
        return Ok(());
    }
    if private_command(name) {
        return Err(Error::IntegrityFailed);
    }
    let command = receipt_command(name);
    let proof = inventory::authenticated_command_projection_in(c, HEAD, &command)?
        .ok_or(Error::IntegrityFailed)?;
    if proof.ownership != application() {
        return Err(Error::IntegrityFailed);
    }
    let receipt: Receipt = serde_json::from_value(proof.projection)?;
    validate_receipt(&receipt, &command, proof.result.revision, key)?;
    if receipt.original.command_id != name {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
fn check_orphans(c: &Connection, anchor: &Anchor, key: &[u8; 32]) -> Result<()> {
    if anchor.kind == ExecutionContinuityAnchorKind::FreshStore {
        for name in orphan_names(c)? {
            check_one_orphan(c, anchor, key, &name)?;
        }
        return Ok(());
    }
    // Historical membership is paged at migration/open too. The bounded full
    // positive census retains its separate limit; no count cap is introduced
    // on upgrading a legacy store with retained bodyless originals.
    for query in [
        "SELECT record_id FROM data_inventory_records WHERE record_kind='command' AND record_id>?1 AND NOT EXISTS(SELECT 1 FROM commands WHERE command_id=record_id) ORDER BY record_id LIMIT 64",
        "SELECT command_id FROM data_inventory_commits i WHERE command_id>?1 AND NOT EXISTS(SELECT 1 FROM commands c WHERE c.command_id=i.command_id) ORDER BY command_id LIMIT 64",
    ] {
        let mut after=String::new();
        loop {
            let mut statement=c.prepare(query)?;
            let names=statement.query_map([&after],|r|bounded(r,0,256))?.collect::<rusqlite::Result<Vec<_>>>()?;
            if names.is_empty() {break;}
            for name in &names {check_one_orphan(c,anchor,key,name)?;}
            after=names.last().ok_or(Error::IntegrityFailed)?.clone();
        }
    }
    Ok(())
}
fn event_watermark(c: &Connection) -> Result<u64> {
    Ok(c.query_row("SELECT MAX(value) FROM (SELECT COALESCE(MAX(sequence),0) AS value FROM events UNION ALL SELECT COALESCE(MAX(event_sequence),0) FROM outbox UNION ALL SELECT COALESCE(MAX(seq),0) FROM sqlite_sequence WHERE name='events')", [], |r| r.get(0))?)
}
fn current(c: &Connection, key: &[u8; 32]) -> Result<Current> {
    let (anchor, anchor_digest) = anchor(c, key)?;
    let latest = head(c, &anchor_digest, key)?;
    if event_watermark(c)?
        != latest.as_ref().map_or(anchor.through_event_sequence, |h| {
            h.receipt.through_event_sequence
        })
    {
        return Err(Error::IntegrityFailed);
    }
    let expected = latest
        .as_ref()
        .map_or(&anchor.baseline, |head| &head.receipt.after);
    if state(execution(c)?.as_ref())? != *expected {
        return Err(Error::IntegrityFailed);
    }
    // Q is always inserted last. Any surviving later P/body is independent
    // evidence that deleting a Q tail did not restore an unused current head.
    let last: String = c.query_row(
        "SELECT command_id FROM commands ORDER BY rowid DESC LIMIT 1",
        [],
        |r| bounded(r, 0, 256),
    )?;
    if last
        != latest
            .as_ref()
            .map_or(ANCHOR_COMMAND, |head| head.command.as_str())
    {
        return Err(Error::IntegrityFailed);
    }
    check_orphans(c, &anchor, key)?;
    Ok(Current {
        anchor,
        anchor_digest,
        head: latest,
    })
}
/// Read witness for a post-anchor original; legacy membership is deliberately
/// insufficient because it has no equivalent exact guarded request footprint.
pub(crate) fn authenticate_guarded_witness(
    c: &Connection,
    key: &[u8; 32],
    prepared: &PreparedCommit<'_>,
) -> Result<()> {
    let command = receipt_command(prepared.command_id);
    let receipt = original_receipt(c, key, &command)?.ok_or(Error::IntegrityFailed)?;
    let (_, anchor_digest) = anchor(c, key)?;
    let original = original(c, prepared.command_id)?.ok_or(Error::IntegrityFailed)?;
    validate_duplicate_receipt(c, prepared, &anchor_digest, &original, &receipt)
}

/// An exact original retry authenticates its own protected receipt and private
/// source. It deliberately does not compare a historical execution snapshot to
/// the current head or apply any transition again.
pub(crate) fn authenticate_duplicate(
    c: &Connection,
    key: &[u8; 32],
    prepared: &PreparedCommit<'_>,
) -> Result<()> {
    let (anchor, anchor_digest) = anchor(c, key)?;
    let command = receipt_command(prepared.command_id);
    let original = original(c, prepared.command_id)?.ok_or(Error::IntegrityFailed)?;
    let receipt = original_receipt(c, key, &command)?;
    let Some(receipt) = receipt else {
        // An old baseline member never had a generated Q/private source. Any
        // surviving exact marker makes absence contradictory, not a downgrade.
        let retained: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1 AND origin_command_id=?2) OR EXISTS(SELECT 1 FROM projections WHERE projection_key=?1 AND json_extract(value_json,'$.original.commandId')=?3)",
            params![HEAD, command, prepared.command_id], |r| r.get(0),
        )?;
        if retained
            || fixed(
                c,
                &footprint::key(prepared.command_id),
                &footprint::command(prepared.command_id),
            )?
            .is_some()
            || fixed(
                c,
                &content_key(prepared.command_id),
                &content_command(prepared.command_id),
            )?
            .is_some()
        {
            return Err(Error::IntegrityFailed);
        }
        return if anchor.kind == ExecutionContinuityAnchorKind::LegacyUnproven
            && anchor.legacy_membership.lookup(c, prepared.command_id)?
                == Some(Some(original_digest(&original)?))
        {
            Ok(())
        } else {
            Err(Error::IntegrityFailed)
        };
    };
    validate_duplicate_receipt(c, prepared, &anchor_digest, &original, &receipt)
}

/// Decode and authenticate one exact Q. Only callers inside the same native
/// read transaction use this private value; it never escapes as authority.
fn original_receipt(c: &Connection, key: &[u8; 32], command: &str) -> Result<Option<Receipt>> {
    #[cfg(test)]
    original_companion::q_read_counts::record(command);
    let Some(proof) = inventory::authenticated_command_projection_in(c, HEAD, command)? else {
        return Ok(None);
    };
    if proof.ownership != application()
        || proof.result.first_sequence.is_some()
        || proof.result.last_sequence.is_some()
    {
        return Err(Error::IntegrityFailed);
    }
    let receipt: Receipt = serde_json::from_value(proof.projection)?;
    validate_receipt(&receipt, command, proof.result.revision, key)?;
    Ok(Some(receipt))
}

/// Validate borrowed evidence fetched by this invocation in its original
/// snapshot. Reusing these local values avoids duplicate P/Q reads; every next
/// invocation, including another tree traversal, authenticates them anew.
fn validate_duplicate_receipt(
    c: &Connection,
    prepared: &PreparedCommit<'_>,
    anchor_digest: &str,
    original: &OriginalRow,
    receipt: &Receipt,
) -> Result<()> {
    let command = receipt_command(prepared.command_id);
    if receipt.anchor_digest != anchor_digest
        || receipt.original.command_id != prepared.command_id
        || receipt.original.primary_key != prepared.key
        || receipt.original.request_fingerprint != prepared.fingerprint
        || original.key != prepared.key
        || original.fingerprint != prepared.fingerprint
        || original_digest(original)? != receipt.original.content_digest
    {
        return Err(Error::IntegrityFailed);
    }
    let footprint = footprint::read(c, receipt)?.ok_or(Error::IntegrityFailed)?;
    if footprint != footprint::prepare(prepared)? {
        return Err(Error::IntegrityFailed);
    }
    footprint::validate_original(&footprint, original)?;
    if let Some(reference) = &receipt.content {
        let proof = fixed(c, &reference.key, &reference.command)?.ok_or(Error::IntegrityFailed)?;
        let value: SnapshotContent = serde_json::from_value(proof.projection)?;
        if value.format != FORMAT
            || value.receipt_command != command
            || value.attribution != "applicationSharedUnresolved"
            || value.execution.revision != receipt.after.revision
            || state(Some(&value.execution))? != receipt.after
            || serde_json::to_vec(&value)?.len() as u64 != reference.bytes
            || digest(
                "CodeSwitchOS/execution-continuity/private-snapshot/v1",
                &value,
            )? != reference.digest
        {
            return Err(Error::IntegrityFailed);
        }
    } else if fixed(
        c,
        &content_key(prepared.command_id),
        &content_command(prepared.command_id),
    )?
    .is_some()
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}

pub(super) fn prepare(
    c: &Connection,
    key: &[u8; 32],
    prepared: &PreparedCommit<'_>,
) -> Result<Pending> {
    let Current {
        anchor,
        anchor_digest,
        head: latest,
    } = current(c, key)?;
    if anchor
        .legacy_membership
        .lookup(c, prepared.command_id)?
        .is_some()
        || inventory::authenticated_command_projection_in(
            c,
            HEAD,
            &receipt_command(prepared.command_id),
        )?
        .is_some()
    {
        return Err(Error::IntegrityFailed);
    }
    if fixed(
        c,
        &footprint::key(prepared.command_id),
        &footprint::command(prepared.command_id),
    )?
    .is_some()
    {
        return Err(Error::IntegrityFailed);
    }
    if c.query_row("SELECT EXISTS(SELECT 1 FROM data_inventory_records WHERE record_kind='command' AND record_id=?1) OR EXISTS(SELECT 1 FROM data_inventory_commits WHERE command_id=?1)", [prepared.command_id], |r| r.get::<_,bool>(0))? {
        return Err(Error::IntegrityFailed);
    }
    let before = state(execution(c)?.as_ref())?;
    let value: Value = serde_json::from_str(&prepared.projection_json)?;
    let mutation = mutation(prepared.key, &value, &prepared.updates);
    if malformed_primary(prepared.key) || (mutation.is_some() && !closed_primary(prepared.key)) {
        return Err(Error::InvalidInput);
    }
    let content = mutation.map(|v| snapshot(prepared.command_id, before.revision + 1, v));
    if content
        .as_ref()
        .is_some_and(|v| serde_json::to_vec(v).map_or(true, |b| b.len() > MAX_COMMIT_BYTES))
    {
        return Err(Error::InvalidInput);
    }
    let after = content
        .as_ref()
        .map_or(Ok(before.clone()), |v| state(Some(&v.execution)))?;
    let (sequence, previous_digest) = latest.map_or((1, anchor_digest.clone()), |head| {
        (head.receipt.sequence + 1, head.digest)
    });
    if sequence >= i64::MAX as u64 || after.revision >= i64::MAX as u64 {
        return Err(Error::InvalidInput);
    }
    let footprint = footprint::prepare(prepared)?;
    Ok(Pending {
        sequence,
        anchor_digest,
        previous_digest,
        before,
        after,
        content,
        footprint,
    })
}
pub(super) fn publish(
    tx: &rusqlite::Transaction<'_>,
    key: &[u8; 32],
    prepared: &PreparedCommit<'_>,
    result: &CommitResult,
    pending: Pending,
    _observer: &mut impl FnMut(observation::CommitBoundary) -> Result<()>,
) -> Result<()> {
    // The public observer describes the caller's original event/projection
    // recipe. Protected dependent writes remain in that same transaction but
    // must not add indistinguishable legacy boundary notifications. A separate
    // private-subwrite fault observer is not part of this public API.
    // A fixed function pointer prevents apply -> publish -> apply from growing
    // a new callback type for every nested protected receipt instantiation.
    let mut ignore: fn(observation::CommitBoundary) -> Result<()> = |_| Ok(());
    let observer = &mut ignore;
    let row = original(tx, prepared.command_id)?.ok_or(Error::IntegrityFailed)?;
    if row.key != prepared.key
        || row.fingerprint != prepared.fingerprint
        || serde_json::from_str::<CommitResult>(&row.result_json)? != *result
        || state(execution(tx)?.as_ref())? != pending.after
    {
        return Err(Error::IntegrityFailed);
    }
    footprint::validate_original(&pending.footprint, &row)?;
    footprint::validate_applied(tx, &pending.footprint)?;
    if let Some(content) = &pending.content {
        footprint::validate_execution(&pending.footprint, &content.execution)?;
    }
    let body = pending
        .content
        .as_ref()
        .map(|v| content_ref(prepared.command_id, v))
        .transpose()?;
    let mut receipt = Receipt {
        format: FORMAT,
        sequence: pending.sequence,
        through_event_sequence: event_watermark(tx)?,
        anchor_digest: pending.anchor_digest,
        previous_digest: pending.previous_digest,
        before: pending.before,
        after: pending.after,
        original: OriginalBinding {
            primary_key: row.key.clone(),
            command_id: row.command.clone(),
            request_fingerprint: row.fingerprint.clone(),
            content_digest: original_digest(&row)?,
        },
        content: body.clone(),
        footprint: footprint::reference(prepared.command_id, &pending.footprint)?,
        seal: String::new(),
    };
    receipt.seal = keyed_seal(
        key,
        b"CodeSwitchOS/execution-continuity/receipt-seal/v1\0",
        &receipt.signing_value(),
    )?;
    footprint::publish(tx, key, prepared.command_id, pending.footprint, observer)?;
    let inventory = inventory();
    if let (Some(content), Some(reference)) = (pending.content, body) {
        let value = serde_json::to_value(content)?;
        let write = PreparedCommit::new_internal(
            &reference.key,
            0,
            &reference.command,
            &value,
            &[],
            &[],
            &[],
            Some(&inventory),
            0,
            false,
        )?;
        if write.apply(tx, key, observer)?.duplicate {
            return Err(Error::IntegrityFailed);
        }
    }
    let command = receipt_command(prepared.command_id);
    let value = serde_json::to_value(receipt)?;
    if serde_json::to_vec(&value)?.len() > RECORD_BYTES {
        return Err(Error::InvalidInput);
    }
    let write = PreparedCommit::new_internal(
        HEAD,
        pending.sequence - 1,
        &command,
        &value,
        &[],
        &[],
        &[],
        Some(&inventory),
        0,
        false,
    )?;
    if write.apply(tx, key, observer)?.duplicate {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}

/// Called only inside native migration's original transaction, with the actual
/// locked pre-migration schema. Existing stores never obtain FreshStore genesis.
pub(crate) fn bootstrap(tx: &rusqlite::Transaction<'_>, key: &[u8; 32], fresh: bool) -> Result<()> {
    if fixed(tx, ANCHOR, ANCHOR_COMMAND)?.is_some() {
        return verify_schema(tx, key);
    }
    let private:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM commands WHERE command_id>=?1 AND command_id<?2) OR EXISTS(SELECT 1 FROM projections WHERE projection_key>=?3 AND projection_key<?4) OR EXISTS(SELECT 1 FROM data_inventory_records WHERE (record_kind='command' AND record_id>=?1 AND record_id<?2) OR (record_kind='projection' AND record_id>=?3 AND record_id<?4)) OR EXISTS(SELECT 1 FROM data_inventory_commits WHERE command_id>=?1 AND command_id<?2)",params![PREFIX,"execution-continuity;","execution.continuity.","execution.continuity/"],|r|r.get(0))?;
    if private {
        return Err(Error::IntegrityFailed);
    }
    if fresh
        && tx.query_row("SELECT EXISTS(SELECT 1 FROM commands)", [], |r| {
            r.get::<_, bool>(0)
        })?
    {
        return Err(Error::IntegrityFailed);
    }
    let baseline = state(execution(tx)?.as_ref())?;
    if fresh && baseline != state(None)? {
        return Err(Error::IntegrityFailed);
    }
    let legacy_membership = baseline::build(tx, key, fresh)?;
    let mut anchor = Anchor {
        format: FORMAT,
        schema: 9,
        instance: Uuid::new_v4(),
        kind: if fresh {
            ExecutionContinuityAnchorKind::FreshStore
        } else {
            ExecutionContinuityAnchorKind::LegacyUnproven
        },
        baseline,
        legacy_membership,
        through_event_sequence: event_watermark(tx)?,
        seal: String::new(),
    };
    anchor.seal = keyed_seal(
        key,
        b"CodeSwitchOS/execution-continuity/anchor-seal/v1\0",
        &anchor.signing_value(),
    )?;
    let value = serde_json::to_value(anchor)?;
    let inventory = inventory();
    let write = PreparedCommit::new_internal(
        ANCHOR,
        0,
        ANCHOR_COMMAND,
        &value,
        &[],
        &[],
        &[],
        Some(&inventory),
        0,
        false,
    )?;
    if write.apply(tx, key, &mut |_| Ok(()))?.duplicate {
        return Err(Error::IntegrityFailed);
    }
    tx.execute(
        "INSERT INTO storage_format_versions(format,version) VALUES('execution_continuity',1)",
        [],
    )?;
    Ok(())
}
pub(crate) fn verify_schema(c: &Connection, key: &[u8; 32]) -> Result<()> {
    let version: Option<i64> = c
        .query_row(
            "SELECT version FROM storage_format_versions WHERE format='execution_continuity'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if version != Some(1) {
        return Err(Error::IntegrityFailed);
    }
    current(c, key)?;
    Ok(())
}

#[path = "execution_receipts_observation.rs"]
mod capture;
pub use capture::{
    ExecutionContinuityClassification, ExecutionContinuityObservation, ExecutionContinuityOriginal,
    ExecutionContinuityProjectionWrite, ExecutionContinuityTransition,
};

#[cfg(test)]
#[path = "execution_receipts_tests.rs"]
mod tests;

#[path = "execution_receipts_guarded_budget.rs"]
mod guarded_budget;
pub(crate) use guarded_budget::{
    authenticate_guarded_witness_charged, charge_inventoried_fixed, command_evidence_present,
    fixed_original_evidence_present,
};

#[path = "execution_receipts_archive_controls.rs"]
mod archive_controls;
pub(crate) use archive_controls::retained_archive_blocker_pages;

#[path = "execution_receipts_census_range.rs"]
pub(crate) mod census_range;

#[path = "execution_receipts_learning_projection.rs"]
mod learning_projection;
#[path = "execution_receipts_learning_review.rs"]
mod learning_review;

#[path = "execution_receipts_admission.rs"]
mod admission;

#[path = "execution_receipts_provider_context.rs"]
mod provider_context;
pub use provider_context::ProviderContextKind;

#[path = "execution_receipts_qualification.rs"]
mod qualification;
pub use qualification::NativeQualificationOriginal;

#[path = "execution_receipts_tool_approval.rs"]
mod tool_approval;

#[path = "execution_receipts_lifecycle.rs"]
mod lifecycle;
pub use lifecycle::WorkspaceLifecycleOriginal;

#[path = "execution_receipts_experiment.rs"]
mod experiment;

#[path = "execution_receipts_artifact_checks.rs"]
pub(crate) mod artifact_checks;
#[path = "execution_receipts_artifact_consumption.rs"]
mod artifact_consumption;
#[path = "execution_receipts_integration_workspace.rs"]
mod integration_workspace;
