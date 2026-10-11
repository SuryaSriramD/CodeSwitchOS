//! Locked pre-v9 membership, not retroactive execution authentication. Immutable
//! 64-way pages make original recovery independent of a lifetime command cap.
use super::*;
const WIDTH: usize = 64;
const PAGE_BYTES: usize = 32 * 1024;
const PAGE_KEY: &str = "execution.continuity.baseline.v1.";
const PAGE_COMMAND: &str = "execution-continuity:baseline:v1:";
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Manifest {
    count: u64,
    levels: u32,
    root: Option<Child>,
    through_rowid: u64,
    entries_digest: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Child {
    maximum: String,
    digest: String,
    count: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    command_hash: String,
    content_digest: Option<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Page {
    Leaf { entries: Vec<Entry> },
    Branch { children: Vec<Child> },
}
impl Manifest {
    pub(super) fn validate(&self, fresh: bool) -> Result<()> {
        let mut width = self.count;
        let mut expected_levels = 0;
        while width > WIDTH as u64 {
            width = width.div_ceil(WIDTH as u64);
            expected_levels += 1;
        }
        if self.levels != expected_levels
            || !hash(&self.entries_digest)
            || self
                .root
                .as_ref()
                .is_some_and(|r| r.count != self.count || !valid_child(r))
            || self.root.is_none() != (self.count == 0)
            || (self.root.is_none() && self.levels != 0)
            || (fresh && (self.count != 0 || self.through_rowid != 0))
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
    /// None means proven absent from this locked historical membership only.
    /// Some(None) is an occupied original whose body was already unavailable.
    pub(super) fn lookup(&self, c: &Connection, command: &str) -> Result<Option<Option<String>>> {
        self.validate(false)?;
        let needle = suffix(command);
        let Some(mut expected) = self.root.clone() else {
            return Ok(None);
        };
        for level in (0..=self.levels).rev() {
            let name = format!("{PAGE_KEY}{}", expected.digest);
            let command = format!("{PAGE_COMMAND}{}", expected.digest);
            let proof = fixed(c, &name, &command)?.ok_or(Error::IntegrityFailed)?;
            if proof.result.revision != 1
                || proof.result.first_sequence.is_some()
                || proof.result.last_sequence.is_some()
                || serde_json::to_vec(&proof.projection)?.len() > PAGE_BYTES
                || digest(
                    "CodeSwitchOS/execution-continuity/baseline-page/v1",
                    &proof.projection,
                )? != expected.digest
            {
                return Err(Error::IntegrityFailed);
            }
            let page: Page = serde_json::from_value(proof.projection)?;
            match page {
                Page::Leaf { entries } if level == 0 => {
                    validate_entries(&entries)?;
                    if entries.len() as u64 != expected.count
                        || entries.last().map(|e| &e.command_hash) != Some(&expected.maximum)
                    {
                        return Err(Error::IntegrityFailed);
                    }
                    return Ok(entries
                        .binary_search_by(|e| e.command_hash.cmp(&needle))
                        .ok()
                        .map(|i| entries[i].content_digest.clone()));
                }
                Page::Branch { children } if level > 0 => {
                    if children.is_empty()
                        || children.len() > WIDTH
                        || children.iter().any(|v| !valid_child(v))
                        || children.windows(2).any(|v| v[0].maximum >= v[1].maximum)
                        || children.last().map(|v| &v.maximum) != Some(&expected.maximum)
                        || children
                            .iter()
                            .try_fold(0u64, |n, v| n.checked_add(v.count))
                            .ok_or(Error::IntegrityFailed)?
                            != expected.count
                    {
                        return Err(Error::IntegrityFailed);
                    }
                    let Some(next) = children.into_iter().find(|v| v.maximum >= needle) else {
                        return Ok(None);
                    };
                    expected = next;
                }
                _ => return Err(Error::IntegrityFailed),
            }
        }
        Err(Error::IntegrityFailed)
    }
}
fn valid_child(v: &Child) -> bool {
    hash(&v.maximum) && hash(&v.digest) && v.count > 0
}
fn validate_entries(entries: &[Entry]) -> Result<()> {
    if entries.is_empty()
        || entries.len() > WIDTH
        || entries
            .iter()
            .any(|e| !hash(&e.command_hash) || e.content_digest.as_ref().is_some_and(|d| !hash(d)))
        || entries
            .windows(2)
            .any(|e| e[0].command_hash >= e[1].command_hash)
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
fn save(tx: &rusqlite::Transaction<'_>, key: &[u8; 32], page: Page) -> Result<Child> {
    let (maximum, count) = match &page {
        Page::Leaf { entries } => {
            validate_entries(entries)?;
            (
                entries
                    .last()
                    .ok_or(Error::IntegrityFailed)?
                    .command_hash
                    .clone(),
                entries.len() as u64,
            )
        }
        Page::Branch { children } => (
            children
                .last()
                .ok_or(Error::IntegrityFailed)?
                .maximum
                .clone(),
            children
                .iter()
                .try_fold(0u64, |n, v| n.checked_add(v.count))
                .ok_or(Error::InvalidInput)?,
        ),
    };
    let value = serde_json::to_value(page)?;
    if serde_json::to_vec(&value)?.len() > PAGE_BYTES {
        return Err(Error::InvalidInput);
    }
    let digest = digest("CodeSwitchOS/execution-continuity/baseline-page/v1", &value)?;
    let name = format!("{PAGE_KEY}{digest}");
    let command = format!("{PAGE_COMMAND}{digest}");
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
    if prepared.apply(tx, key, &mut |_| Ok(()))?.duplicate {
        return Err(Error::IntegrityFailed);
    }
    Ok(Child {
        maximum,
        digest,
        count,
    })
}
fn remember(tx: &rusqlite::Transaction<'_>, name: &str, content: Option<&str>) -> Result<()> {
    tx.execute("INSERT INTO temp.execution_baseline_entries(command_hash,original_id,content_digest) VALUES(?1,?2,?3) ON CONFLICT(command_hash) DO NOTHING", params![suffix(name), name, content])?;
    // A collision or a contradictory bodyless observation cannot replace a
    // previously captured exact original. Null is permitted only for no body.
    let (original_id, saved): (String, Option<String>) = tx.query_row("SELECT original_id,content_digest FROM temp.execution_baseline_entries WHERE command_hash=?1", [suffix(name)], |r| Ok((r.get(0)?, r.get(1)?)))?;
    if original_id != name || (content.is_some() && saved.as_deref() != content) {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
/// Atomically constructs pages from bounded keyset batches while the actual
/// pre-upgrade connection is locked. Temporary sort state is SQL-backed; it is
/// dropped before commit and carries no authority. This migration is not yet
/// resumable and its latency at production scale remains a qualification gate.
pub(super) fn build(
    tx: &rusqlite::Transaction<'_>,
    key: &[u8; 32],
    fresh: bool,
) -> Result<Manifest> {
    let through_rowid: u64 =
        tx.query_row("SELECT COALESCE(MAX(rowid),0) FROM commands", [], |r| {
            r.get(0)
        })?;
    let malformed:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM commands WHERE length(command_id)=0) OR EXISTS(SELECT 1 FROM data_inventory_records WHERE record_kind='command' AND length(record_id)=0) OR EXISTS(SELECT 1 FROM data_inventory_commits WHERE length(command_id)=0)",[],|r|r.get(0))?;
    if malformed {
        return Err(Error::IntegrityFailed);
    }
    tx.execute_batch("CREATE TEMP TABLE execution_baseline_entries(command_hash TEXT PRIMARY KEY, original_id TEXT NOT NULL, content_digest TEXT) WITHOUT ROWID; CREATE TEMP TABLE execution_baseline_pages(level INTEGER, maximum TEXT, digest TEXT, count INTEGER, PRIMARY KEY(level,maximum)) WITHOUT ROWID;")?;
    let mut after = String::new();
    loop {
        let mut q = tx.prepare("SELECT command_id FROM commands WHERE command_id>?1 AND rowid<=?2 ORDER BY command_id LIMIT ?3")?;
        let names = q
            .query_map(params![after, through_rowid, WIDTH as u64], |r| {
                bounded(r, 0, 256)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if names.is_empty() {
            break;
        }
        for name in &names {
            let row = original(tx, name)?.ok_or(Error::IntegrityFailed)?;
            remember(tx, name, Some(&original_digest(&row)?))?;
        }
        after = names.last().ok_or(Error::IntegrityFailed)?.clone();
    }
    for query in [
        "SELECT record_id FROM data_inventory_records WHERE record_kind='command' AND record_id>?1 AND NOT EXISTS(SELECT 1 FROM commands WHERE command_id=record_id) ORDER BY record_id LIMIT ?2",
        "SELECT command_id FROM data_inventory_commits i WHERE command_id>?1 AND NOT EXISTS(SELECT 1 FROM commands c WHERE c.command_id=i.command_id) ORDER BY command_id LIMIT ?2",
    ] {
        after.clear();
        loop {
            let mut q=tx.prepare(query)?;
            let names=q.query_map(params![after,WIDTH as u64],|r|bounded(r,0,256))?.collect::<rusqlite::Result<Vec<_>>>()?;
            if names.is_empty() {break;}
            for name in &names { remember(tx,name,None)?; }
            after=names.last().ok_or(Error::IntegrityFailed)?.clone();
        }
    }
    let mut hasher = Sha256::new();
    hasher.update(b"CodeSwitchOS/execution-continuity/baseline-entries/v1\0");
    let mut count = 0u64;
    after.clear();
    loop {
        let mut q=tx.prepare("SELECT command_hash,content_digest FROM temp.execution_baseline_entries WHERE command_hash>?1 ORDER BY command_hash LIMIT ?2")?;
        let entries = q
            .query_map(params![after, WIDTH as u64], |r| {
                Ok(Entry {
                    command_hash: bounded(r, 0, 64)?,
                    content_digest: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if entries.is_empty() {
            break;
        }
        for entry in &entries {
            hasher.update(serde_json::to_vec(entry)?);
            count = count.checked_add(1).ok_or(Error::InvalidInput)?;
        }
        after = entries
            .last()
            .ok_or(Error::IntegrityFailed)?
            .command_hash
            .clone();
        let node = save(tx, key, Page::Leaf { entries })?;
        tx.execute(
            "INSERT INTO temp.execution_baseline_pages VALUES(0,?1,?2,?3)",
            params![node.maximum, node.digest, node.count],
        )?;
    }
    let mut level = 0u32;
    loop {
        let pages: u64 = tx.query_row(
            "SELECT COUNT(*) FROM temp.execution_baseline_pages WHERE level=?1",
            [level],
            |r| r.get(0),
        )?;
        if pages <= 1 {
            break;
        }
        if level >= 11 {
            return Err(Error::InvalidInput);
        }
        after.clear();
        loop {
            let mut q=tx.prepare("SELECT maximum,digest,count FROM temp.execution_baseline_pages WHERE level=?1 AND maximum>?2 ORDER BY maximum LIMIT ?3")?;
            let children = q
                .query_map(params![level, after, WIDTH as u64], |r| {
                    Ok(Child {
                        maximum: bounded(r, 0, 64)?,
                        digest: bounded(r, 1, 64)?,
                        count: r.get(2)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if children.is_empty() {
                break;
            }
            after = children
                .last()
                .ok_or(Error::IntegrityFailed)?
                .maximum
                .clone();
            let node = save(tx, key, Page::Branch { children })?;
            tx.execute(
                "INSERT INTO temp.execution_baseline_pages VALUES(?1,?2,?3,?4)",
                params![level + 1, node.maximum, node.digest, node.count],
            )?;
        }
        level += 1;
    }
    let root = tx
        .query_row(
            "SELECT maximum,digest,count FROM temp.execution_baseline_pages WHERE level=?1",
            [level],
            |r| {
                Ok(Child {
                    maximum: bounded(r, 0, 64)?,
                    digest: bounded(r, 1, 64)?,
                    count: r.get(2)?,
                })
            },
        )
        .optional()?;
    let result = Manifest {
        count,
        levels: level,
        root,
        through_rowid,
        entries_digest: hex::encode(hasher.finalize()),
    };
    result.validate(fresh)?;
    tx.execute_batch(
        "DROP TABLE temp.execution_baseline_entries; DROP TABLE temp.execution_baseline_pages;",
    )?;
    Ok(result)
}

// Native census membership reads are bounded by the immutable tree height and
// one node's (at most 64) immediate children. Physical scans separately visit
// every surviving node; missing expected children never become empty history.
fn census_read(
    c: &Connection,
    hash: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<(Page, Child)> {
    if !super::hash(hash) {
        return Err(Error::IntegrityFailed);
    }
    let name = format!("{PAGE_KEY}{hash}");
    let command = format!("{PAGE_COMMAND}{hash}");
    charge(512)?;
    let sizes:Option<(usize,usize)>=c.query_row("SELECT length(CAST(c.projection_json AS BLOB)),length(CAST(p.value_json AS BLOB)) FROM commands c JOIN projections p ON p.projection_key=c.projection_key WHERE c.command_id=?1 AND c.projection_key=?2",params![command,name],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    let (original_bytes, current_bytes) = sizes.ok_or(Error::IntegrityFailed)?;
    if original_bytes > PAGE_BYTES || current_bytes > PAGE_BYTES {
        return Err(Error::InvalidInput);
    }
    archive_exclusion::charge_private(c, &name, &command, true, charge)?;
    // fixed reads original and latest inventory/value records independently.
    archive_exclusion::charge_private(c, &name, &command, true, charge)?;
    let proof = fixed(c, &name, &command)?.ok_or(Error::IntegrityFailed)?;
    charge(PAGE_BYTES)?;
    if proof.result.revision != 1
        || proof.result.duplicate
        || proof.result.first_sequence.is_some()
        || proof.result.last_sequence.is_some()
        || serde_json::to_vec(&proof.projection)?.len() > PAGE_BYTES
        || digest(
            "CodeSwitchOS/execution-continuity/baseline-page/v1",
            &proof.projection,
        )? != hash
    {
        return Err(Error::IntegrityFailed);
    }
    let page: Page = serde_json::from_value(proof.projection)?;
    let (maximum, count) = match &page {
        Page::Leaf { entries } => {
            validate_entries(entries)?;
            (
                entries
                    .last()
                    .ok_or(Error::IntegrityFailed)?
                    .command_hash
                    .clone(),
                entries.len() as u64,
            )
        }
        Page::Branch { children } => {
            if children.is_empty()
                || children.len() > WIDTH
                || children.iter().any(|v| !valid_child(v))
                || children.windows(2).any(|v| v[0].maximum >= v[1].maximum)
            {
                return Err(Error::IntegrityFailed);
            }
            (
                children
                    .last()
                    .ok_or(Error::IntegrityFailed)?
                    .maximum
                    .clone(),
                children
                    .iter()
                    .try_fold(0u64, |n, v| n.checked_add(v.count))
                    .ok_or(Error::IntegrityFailed)?,
            )
        }
    };
    charge(0)?;
    Ok((
        page,
        Child {
            maximum,
            count,
            digest: hash.into(),
        },
    ))
}
fn census_expected(
    c: &Connection,
    expected: &Child,
    level: u32,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Page> {
    let (page, actual) = census_read(c, &expected.digest, charge)?;
    if actual != *expected
        || matches!((&page, level), (Page::Branch { .. }, 0))
        || (matches!(&page, Page::Leaf { .. }) && level != 0)
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(page)
}
fn census_children(
    c: &Connection,
    page: &Page,
    level: u32,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    if let Page::Branch { children } = page {
        let child_level = level.checked_sub(1).ok_or(Error::IntegrityFailed)?;
        for child in children {
            census_expected(c, child, child_level, charge)?;
        }
    }
    charge(0)
}
pub(super) fn census_root(
    c: &Connection,
    manifest: &Manifest,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    manifest.validate(false)?;
    if let Some(root) = &manifest.root {
        let page = census_expected(c, root, manifest.levels, charge)?;
        census_children(c, &page, manifest.levels, charge)?;
    }
    charge(0)
}
pub(super) fn census_member(
    c: &Connection,
    manifest: &Manifest,
    name: &str,
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    manifest.validate(false)?;
    let hash = name.strip_prefix(PAGE_KEY).ok_or(Error::IntegrityFailed)?;
    if command != format!("{PAGE_COMMAND}{hash}") {
        return Err(Error::IntegrityFailed);
    }
    let (_, candidate) = census_read(c, hash, charge)?;
    let mut expected = manifest.root.clone().ok_or(Error::IntegrityFailed)?;
    for level in (0..=manifest.levels).rev() {
        let page = census_expected(c, &expected, level, charge)?;
        if expected.digest == hash {
            if expected != candidate {
                return Err(Error::IntegrityFailed);
            }
            return census_children(c, &page, level, charge);
        }
        match page {
            Page::Branch { children } if level > 0 => {
                expected = children
                    .into_iter()
                    .find(|v| v.maximum >= candidate.maximum)
                    .ok_or(Error::IntegrityFailed)?;
            }
            _ => return Err(Error::IntegrityFailed),
        }
    }
    Err(Error::IntegrityFailed)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn baseline_manifest_rejects_empty_root_count_height_and_fresh_relabeling() {
        let mut manifest = Manifest {
            count: 0,
            levels: 0,
            root: None,
            through_rowid: 0,
            entries_digest: "a".repeat(64),
        };
        assert!(manifest.validate(true).is_ok());
        manifest.count = 1;
        assert!(manifest.validate(false).is_err());
        manifest.count = 0;
        manifest.levels = 1;
        assert!(manifest.validate(false).is_err());
        manifest.levels = 0;
        manifest.through_rowid = 1;
        assert!(manifest.validate(true).is_err());
        manifest.count = 65;
        manifest.root = Some(Child {
            maximum: "f".repeat(64),
            digest: "b".repeat(64),
            count: 65,
        });
        assert!(manifest.validate(false).is_err());
        manifest.levels = 1;
        assert!(manifest.validate(false).is_ok());
    }
    #[test]
    fn baseline_duplicate_hash_cannot_replace_a_different_command_or_content() {
        let mut c = Connection::open_in_memory().unwrap();
        let tx = c.transaction().unwrap();
        tx.execute_batch("CREATE TEMP TABLE execution_baseline_entries(command_hash TEXT PRIMARY KEY, original_id TEXT NOT NULL, content_digest TEXT) WITHOUT ROWID").unwrap();
        remember(&tx, "original", Some(&"a".repeat(64))).unwrap();
        assert!(remember(&tx, "original", Some(&"b".repeat(64))).is_err());
        tx.execute("UPDATE temp.execution_baseline_entries SET original_id='different',content_digest=NULL",[]).unwrap();
        assert!(remember(&tx, "original", None).is_err());
        tx.rollback().unwrap();
    }
}
