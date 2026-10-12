//! Bounded depth-first reverse coverage of one authenticated request root.
//! Each page visits at most 64 nonempty nodes and four leaves. No global vector,
//! negative-request capability, cold owner or activation is produced.
use super::*;
const PAGE_NODES: usize = 64;
const PAGE_LEAVES: usize = 4;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Cut {
    epoch: Uuid,
    revision: u64,
    command: String,
    root_hash: String,
    root_digest: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Position {
    hash: String,
    depth: usize,
    path: [u8; 32],
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Cursor {
    pending: Vec<Position>,
    count: u64,
    leaves: u64,
    blockers: u64,
    chain: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Fact {
    position: Position,
    value: FactValue,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
enum FactValue {
    EmptyRoot,
    Branch {
        left: String,
        right: String,
    },
    ReviewerLeaf {
        value: Box<reviewer::ReviewerLeaf>,
        record_digest: String,
    },
    Leaf {
        value: Box<Leaf>,
        relation: Relation,
        record_digest: Option<String>,
    },
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Relation {
    NativeRequest,
    UnknownNamespace,
    MissingOriginal,
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(value)?)))
}
impl Cursor {
    pub(crate) fn complete(&self) -> bool {
        self.pending.is_empty()
    }
    pub(crate) fn count(&self) -> u64 {
        self.count
    }
    pub(crate) fn leaves(&self) -> u64 {
        self.leaves
    }
    pub(crate) fn blockers(&self) -> u64 {
        self.blockers
    }
}
impl Cut {
    pub(crate) fn initial(&self) -> Result<Cursor> {
        self.validate()?;
        Ok(Cursor {
            pending: vec![Position {
                hash: self.root_hash.clone(),
                depth: 0,
                path: [0; 32],
            }],
            count: 0,
            leaves: 0,
            blockers: 0,
            chain: digest(&("request-claim-census-root-v1", self))?,
        })
    }
    fn validate(&self) -> Result<()> {
        if self.epoch.is_nil()
            || self.revision == 0
            || !valid_hash(&self.root_hash)
            || !valid_hash(&self.root_digest)
        {
            return Err(Error::IntegrityFailed);
        }
        validate_id(&self.command)
    }
    pub(crate) fn validate_cursor(&self, cursor: &Cursor) -> Result<()> {
        self.validate()?;
        if cursor.pending.len() > DEPTH + 1
            || cursor.blockers > cursor.leaves
            || cursor.leaves > cursor.count
            || !valid_hash(&cursor.chain)
        {
            return Err(Error::IntegrityFailed);
        }
        for position in &cursor.pending {
            if position.depth > DEPTH
                || !valid_hash(&position.hash)
                || (position.depth..DEPTH).any(|depth| bit(&position.path, depth))
            {
                return Err(Error::IntegrityFailed);
            }
        }
        if cursor.count == 0 && *cursor != self.initial()? {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
    pub(crate) fn validate_transition(
        &self,
        before: &Cursor,
        after: &Cursor,
        facts: &[Fact],
    ) -> Result<()> {
        self.validate_cursor(before)?;
        self.validate_cursor(after)?;
        if before.complete() || facts.is_empty() || facts.len() > PAGE_NODES {
            return Err(Error::IntegrityFailed);
        }
        let empty = empty_hashes();
        let mut expected = before.clone();
        let mut leaves = 0;
        for fact in facts {
            leaves += usize::from(matches!(
                fact.value,
                FactValue::Leaf { .. } | FactValue::ReviewerLeaf { .. }
            ));
            apply(self, &mut expected, fact, &empty)?;
        }
        if leaves > PAGE_LEAVES || expected != *after {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
}
fn apply(cut: &Cut, cursor: &mut Cursor, fact: &Fact, empty: &[String]) -> Result<()> {
    let position = cursor.pending.pop().ok_or(Error::IntegrityFailed)?;
    if position != fact.position {
        return Err(Error::IntegrityFailed);
    }
    match &fact.value {
        FactValue::EmptyRoot => {
            if position.depth != 0
                || position.path != [0; 32]
                || position.hash != empty[0]
                || position.hash != cut.root_hash
                || cursor.count != 0
            {
                return Err(Error::IntegrityFailed);
            }
        }
        FactValue::Branch { left, right } => {
            if position.depth >= DEPTH
                || !valid_hash(left)
                || !valid_hash(right)
                || node_hash(&Node::Branch {
                    depth: position.depth,
                    left: left.clone(),
                    right: right.clone(),
                })? != position.hash
            {
                return Err(Error::IntegrityFailed);
            }
            let depth = position.depth + 1;
            if right != &empty[depth] {
                let mut path = position.path;
                path[position.depth / 8] |= 0x80 >> (position.depth % 8);
                cursor.pending.push(Position {
                    hash: right.clone(),
                    depth,
                    path,
                });
            }
            if left != &empty[depth] {
                cursor.pending.push(Position {
                    hash: left.clone(),
                    depth,
                    path: position.path,
                });
            }
        }
        FactValue::ReviewerLeaf {
            value,
            record_digest,
        } => {
            value.validate()?;
            if position.depth != DEPTH
                || request_path(value.identity.request_id) != position.path
                || node_hash(&Node::ReviewerLeaf {
                    value: (**value).clone(),
                })? != position.hash
                || !valid_hash(record_digest)
            {
                return Err(Error::IntegrityFailed);
            }
            cursor.leaves = cursor.leaves.checked_add(1).ok_or(Error::InvalidInput)?;
            // Typed reviewer occupancy and its exact original digest remain
            // explicit in this complete tree transcript. No ordinary identity
            // or Fresh permission is synthesized for this leaf.
        }
        FactValue::Leaf {
            value,
            relation,
            record_digest,
        } => {
            let request = uuid(&value.request_id)?;
            if position.depth != DEPTH
                || request_path(request) != position.path
                || node_hash(&Node::Leaf {
                    value: (**value).clone(),
                })? != position.hash
                || !valid_hash(&value.descriptor_digest)
                || !valid_hash(&value.projection_digest)
                || (*relation == Relation::NativeRequest) != record_digest.is_some()
                || record_digest.as_ref().is_some_and(|v| !valid_hash(v))
            {
                return Err(Error::IntegrityFailed);
            }
            for id in [&value.project_id, &value.conversation_id, &value.turn_id] {
                uuid(id)?;
            }
            validate_id(&value.projection_key)?;
            if let Some(command) = &value.receipt_command_id {
                uuid(command)?;
            }
            cursor.leaves = cursor.leaves.checked_add(1).ok_or(Error::InvalidInput)?;
            if *relation != Relation::NativeRequest {
                cursor.blockers = cursor.blockers.checked_add(1).ok_or(Error::InvalidInput)?;
            }
        }
    }
    cursor.count = cursor.count.checked_add(1).ok_or(Error::InvalidInput)?;
    cursor.chain = digest(&("request-claim-census-fact-v1", &cursor.chain, fact))?;
    Ok(())
}
pub(crate) fn capture(
    c: &Connection,
    key: &[u8; 32],
    expected: census_point::RootBinding<'_>,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Cut> {
    let root = census_point::authenticated_root(c, key, charge)?;
    if root.commit.body.version == 2 {
        reviewer_namespace::import::require_ready(c, key)?;
    }
    if root.commit.body.epoch != expected.epoch.to_string()
        || root.commit.body.revision != expected.revision
        || root.commit.body.command_id != expected.command
    {
        return Err(Error::IntegrityFailed);
    }
    let cut = Cut {
        epoch: expected.epoch,
        revision: expected.revision,
        command: expected.command.to_owned(),
        root_hash: root.commit.body.root_hash,
        root_digest: root.digest,
    };
    cut.validate()?;
    charge(0)?;
    Ok(cut)
}
pub(crate) fn read_page(
    c: &Connection,
    key: &[u8; 32],
    cut: &Cut,
    cursor: &Cursor,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<(Cursor, Vec<Fact>)> {
    cut.validate_cursor(cursor)?;
    if cursor.complete() {
        return Err(Error::InvalidInput);
    }
    let actual = capture(
        c,
        key,
        census_point::RootBinding {
            epoch: cut.epoch,
            revision: cut.revision,
            command: &cut.command,
        },
        charge,
    )?;
    if actual != *cut {
        return Err(Error::IntegrityFailed);
    }
    let empty = empty_hashes();
    let mut next = cursor.clone();
    let mut facts = Vec::new();
    let mut leaves = 0;
    while facts.len() < PAGE_NODES && leaves < PAGE_LEAVES {
        let Some(position) = next.pending.last().cloned() else {
            break;
        };
        let value = if position.depth == 0 && position.hash == empty[0] {
            FactValue::EmptyRoot
        } else {
            charge(NODE_BYTES + 512)?;
            match node(c, &position.hash)? {
                Node::Branch { depth, left, right } if depth == position.depth => {
                    FactValue::Branch { left, right }
                }
                Node::ReviewerLeaf { value } if position.depth == DEPTH => {
                    leaves += 1;
                    let (_, record_digest) =
                        reviewer::authenticate_original(c, key, &value, charge)?;
                    FactValue::ReviewerLeaf {
                        value: Box::new(value),
                        record_digest,
                    }
                }
                Node::Leaf { value } if position.depth == DEPTH => {
                    leaves += 1;
                    let request = uuid(&value.request_id)?;
                    let original = value
                        .receipt_command_id
                        .as_deref()
                        .unwrap_or(&value.request_id);
                    let (relation, record_digest) = if value.projection_key
                        != ordinary_archive::request_key(request)
                    {
                        (Relation::UnknownNamespace, None)
                    } else if !c.query_row(
                        "SELECT EXISTS(SELECT 1 FROM commands WHERE command_id=?1)",
                        [original],
                        |r| r.get::<_, bool>(0),
                    )? {
                        (Relation::MissingOriginal, None)
                    } else {
                        crate::commit_engine::execution_receipts::original_companion::charge_original(c,&value.projection_key,original,charge)?;
                        let proof = inventory::authenticated_command_projection_bounded_in(
                            c,
                            &value.projection_key,
                            original,
                            CLAIM_PROJECTION_BYTES,
                        )?
                        .ok_or(Error::IntegrityFailed)?;
                        if projection_digest(
                            &value.projection_key,
                            proof.result.revision,
                            &proof.projection,
                        )? != value.projection_digest
                        {
                            return Err(Error::IntegrityFailed);
                        }
                        let record: ordinary_archive::ProtectedRequestRecord =
                            serde_json::from_value(proof.projection)?;
                        if record.identity.request_id != request {
                            return Err(Error::IntegrityFailed);
                        }
                        census_point::authenticate_original(
                            c,
                            key,
                            census_point::RootBinding {
                                epoch: cut.epoch,
                                revision: cut.revision,
                                command: &cut.command,
                            },
                            &record,
                            original,
                            charge,
                        )?;
                        (Relation::NativeRequest, Some(digest(&record)?))
                    };
                    FactValue::Leaf {
                        value: Box::new(value),
                        relation,
                        record_digest,
                    }
                }
                _ => return Err(Error::IntegrityFailed),
            }
        };
        let fact = Fact { position, value };
        apply(cut, &mut next, &fact, &empty)?;
        facts.push(fact);
    }
    cut.validate_transition(cursor, &next, &facts)?;
    charge(0)?;
    Ok((next, facts))
}

#[cfg(test)]
#[path = "request_claim_census_range_tests.rs"]
mod tests;
