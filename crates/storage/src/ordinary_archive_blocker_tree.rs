//! Immutable, authenticated ordered pages. A missing child is corruption, not an
//! empty interval. Current root references are bound by the migration checkpoint.
use super::*;
use std::collections::BTreeMap;
const FANOUT: usize = 32;
const MAX_HEIGHT: u8 = 12;
const MAX_NEW_PAGES: usize = 96;
const PAGE_BYTES: usize = 128 * 1024;
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) enum TreeKind {
    Quarantines,
    Scopes,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct NodeRef {
    pub digest: String,
    first: String,
    last: String,
    height: u8,
    pub(super) entries: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub(super) enum EntryValue {
    Quarantine(ArchiveQuarantineAccountingRecord),
    Count(u64),
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "entries",
    rename_all = "camelCase",
    deny_unknown_fields
)]
enum Body {
    Leaf(Vec<(String, EntryValue)>),
    Branch(Vec<NodeRef>),
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Page {
    format: u32,
    epoch: Uuid,
    manifest: String,
    tree: TreeKind,
    body: Body,
}
fn page_key(digest: &str) -> String {
    format!("ordinary.archive.v1.blocker-page.{digest}")
}
fn page_command(digest: &str) -> String {
    format!("archive-blocker-page:{digest}")
}
impl NodeRef {
    pub(super) fn validate(&self) -> Result<()> {
        if !hash(&self.digest)
            || self.entries == 0
            || self.first > self.last
            || self.first.len() > 128
            || self.last.len() > 128
            || self.first.is_empty()
            || self.height > MAX_HEIGHT
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
}
impl Page {
    fn reference(&self) -> Result<NodeRef> {
        let (first, last, height, entries) = match &self.body {
            Body::Leaf(entries) => {
                if entries.is_empty()
                    || entries.len() > FANOUT
                    || entries.windows(2).any(|v| v[0].0 >= v[1].0)
                {
                    return Err(Error::IntegrityFailed);
                }
                for (key, value) in entries {
                    if key.is_empty() || key.len() > 128 {
                        return Err(Error::IntegrityFailed);
                    }
                    match (self.tree, value) {
                        (TreeKind::Quarantines, EntryValue::Quarantine(record))
                            if key == &record.original_publication.to_string() =>
                        {
                            record.validate()?
                        }
                        (TreeKind::Scopes, EntryValue::Count(_)) => validate_scope_key(key)?,
                        _ => return Err(Error::IntegrityFailed),
                    }
                }
                (
                    entries[0].0.clone(),
                    entries[entries.len() - 1].0.clone(),
                    0,
                    entries.len() as u64,
                )
            }
            Body::Branch(children) => {
                if children.len() < 2
                    || children.len() > FANOUT
                    || children
                        .windows(2)
                        .any(|v| v[0].last >= v[1].first || v[0].height != v[1].height)
                {
                    return Err(Error::IntegrityFailed);
                }
                let mut total = 0u64;
                for child in children {
                    child.validate()?;
                    total = total
                        .checked_add(child.entries)
                        .ok_or(Error::IntegrityFailed)?;
                }
                (
                    children[0].first.clone(),
                    children[children.len() - 1].last.clone(),
                    children[0]
                        .height
                        .checked_add(1)
                        .ok_or(Error::IntegrityFailed)?,
                    total,
                )
            }
        };
        let bytes = serde_json::to_vec(self)?;
        if bytes.len() > PAGE_BYTES
            || self.format != 1
            || self.epoch.is_nil()
            || !hash(&self.manifest)
        {
            return Err(Error::IntegrityFailed);
        }
        let mut digest = Sha256::new();
        digest.update(b"CodeSwitchOS/ordinary-archive/blocker-page/v1\0");
        digest.update(&bytes);
        let value = NodeRef {
            digest: hex::encode(digest.finalize()),
            first,
            last,
            height,
            entries,
        };
        value.validate()?;
        Ok(value)
    }
}
type CensusReader<'a> = dyn Fn(&str, &str) -> Result<Value> + 'a;

pub(super) struct Pages<'a> {
    c: &'a Connection,
    epoch: Uuid,
    manifest: String,
    staged: BTreeMap<String, Page>,
    // Census-only exact reader. Production mutations keep their existing path.
    reader: Option<&'a CensusReader<'a>>,
}
impl<'a> Pages<'a> {
    pub(super) fn new(c: &'a Connection, epoch: Uuid, manifest: &str) -> Self {
        Self {
            c,
            epoch,
            manifest: manifest.into(),
            staged: BTreeMap::new(),
            reader: None,
        }
    }
    pub(super) fn with_reader(
        c: &'a Connection,
        epoch: Uuid,
        manifest: &str,
        reader: &'a CensusReader<'a>,
    ) -> Self {
        let mut pages = Self::new(c, epoch, manifest);
        pages.reader = Some(reader);
        pages
    }
    fn read(&self, reference: &NodeRef, tree: TreeKind) -> Result<Page> {
        reference.validate()?;
        let page = if let Some(page) = self.staged.get(&reference.digest) {
            page.clone()
        } else {
            let id = page_command(&reference.digest);
            let value = if let Some(reader) = self.reader {
                reader(&page_key(&reference.digest), &id)?
            } else {
                let proof = inventory::authenticated_command_projection_in(
                    self.c,
                    &page_key(&reference.digest),
                    &id,
                )?
                .ok_or(Error::IntegrityFailed)?;
                if proof.result.revision != 1
                    || proof.ownership != application().ownership
                    || !inventory::metadata_only_attribution_in(
                        self.c,
                        InventoryRecordKind::Command,
                        &id,
                    )?
                {
                    return Err(Error::IntegrityFailed);
                }
                if serde_json::to_vec(&proof.projection)?.len() > PAGE_BYTES {
                    return Err(Error::InvalidInput);
                }
                proof.projection
            };
            serde_json::from_value(value)?
        };
        if page.epoch != self.epoch
            || page.manifest != self.manifest
            || page.tree != tree
            || page.reference()? != *reference
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(page)
    }
    fn stage(&mut self, tree: TreeKind, body: Body) -> Result<NodeRef> {
        let page = Page {
            format: 1,
            epoch: self.epoch,
            manifest: self.manifest.clone(),
            tree,
            body,
        };
        let reference = page.reference()?;
        if !self.staged.contains_key(&reference.digest) && self.staged.len() == MAX_NEW_PAGES {
            return Err(Error::InvalidInput);
        }
        self.staged.insert(reference.digest.clone(), page);
        Ok(reference)
    }
    pub(super) fn get(
        &self,
        root: &Option<NodeRef>,
        tree: TreeKind,
        key: &str,
    ) -> Result<Option<EntryValue>> {
        let Some(mut current) = root.as_ref().cloned() else {
            return Ok(None);
        };
        loop {
            let page = self.read(&current, tree)?;
            if key < current.first.as_str() || key > current.last.as_str() {
                return Ok(None);
            }
            match page.body {
                Body::Leaf(entries) => {
                    return Ok(entries
                        .into_iter()
                        .find(|(candidate, _)| candidate == key)
                        .map(|(_, value)| value))
                }
                Body::Branch(children) => {
                    let Some(child) = children
                        .into_iter()
                        .find(|child| child.first.as_str() <= key && key <= child.last.as_str())
                    else {
                        return Ok(None);
                    };
                    current = child;
                }
            }
        }
    }
    /// Authenticated ordered traversal. The caller binds the root and counts
    /// every returned entry; missing subtrees never become an exhausted range.
    pub(super) fn page(
        &self,
        root: &Option<NodeRef>,
        tree: TreeKind,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<(String, EntryValue)>> {
        if limit == 0 || limit > 32 {
            return Err(Error::InvalidInput);
        }
        let mut values = vec![];
        if let Some(root) = root {
            self.visit(root, tree, after, limit, &mut values)?;
        }
        Ok(values)
    }
    fn visit(
        &self,
        root: &NodeRef,
        tree: TreeKind,
        after: Option<&str>,
        limit: usize,
        values: &mut Vec<(String, EntryValue)>,
    ) -> Result<()> {
        // Even an out-of-range root is authenticated before range exclusion.
        let page = self.read(root, tree)?;
        if after.is_some_and(|after| root.last.as_str() <= after) {
            return Ok(());
        }
        match page.body {
            Body::Leaf(entries) => {
                for (key, value) in entries {
                    if after.is_none_or(|after| key.as_str() > after) {
                        values.push((key, value));
                        if values.len() == limit {
                            break;
                        }
                    }
                }
            }
            Body::Branch(children) => {
                for child in children {
                    if after.is_some_and(|after| child.last.as_str() <= after) {
                        continue;
                    }
                    self.visit(&child, tree, after, limit, values)?;
                    if values.len() == limit {
                        break;
                    }
                }
            }
        }
        Ok(())
    }
    pub(super) fn set(
        &mut self,
        root: &Option<NodeRef>,
        tree: TreeKind,
        key: String,
        value: EntryValue,
    ) -> Result<Option<NodeRef>> {
        let split = match root {
            None => vec![self.stage(tree, Body::Leaf(vec![(key, value)]))?],
            Some(root) => self.insert(root, tree, key, value)?,
        };
        if split.len() == 1 {
            Ok(split.into_iter().next())
        } else {
            Ok(Some(self.stage(tree, Body::Branch(split))?))
        }
    }
    fn insert(
        &mut self,
        root: &NodeRef,
        tree: TreeKind,
        key: String,
        value: EntryValue,
    ) -> Result<Vec<NodeRef>> {
        let page = self.read(root, tree)?;
        let body = match page.body {
            Body::Leaf(mut entries) => {
                match entries.binary_search_by(|entry| entry.0.cmp(&key)) {
                    Ok(index) => entries[index].1 = value,
                    Err(index) => entries.insert(index, (key, value)),
                };
                if entries.len() <= FANOUT {
                    return Ok(vec![self.stage(tree, Body::Leaf(entries))?]);
                }
                let right = entries.split_off(entries.len() / 2);
                return Ok(vec![
                    self.stage(tree, Body::Leaf(entries))?,
                    self.stage(tree, Body::Leaf(right))?,
                ]);
            }
            Body::Branch(mut children) => {
                // Gaps belong to the immediately preceding range; the insertion
                // expands that child without dropping any adjacent interval.
                let index = children
                    .partition_point(|child| child.first <= key)
                    .saturating_sub(1);
                let split = self.insert(&children[index], tree, key, value)?;
                children.splice(index..=index, split);
                if children.len() <= FANOUT {
                    Body::Branch(children)
                } else {
                    let right = children.split_off(children.len() / 2);
                    return Ok(vec![
                        self.stage(tree, Body::Branch(children))?,
                        self.stage(tree, Body::Branch(right))?,
                    ]);
                }
            }
        };
        Ok(vec![self.stage(tree, body)?])
    }
    pub(super) fn records(&self) -> Result<Vec<publication::historical::HistoricalMetadata>> {
        let owner = application();
        let inventory = CommitInventory {
            primary: owner.clone(),
            command: owner,
            companions: Default::default(),
            events: vec![],
        };
        self.staged
            .iter()
            .map(|(digest, page)| {
                Ok(publication::historical::HistoricalMetadata {
                    key: page_key(digest),
                    command: page_command(digest),
                    value: serde_json::to_value(page)?,
                    inventory: inventory.clone(),
                })
            })
            .collect()
    }
}
