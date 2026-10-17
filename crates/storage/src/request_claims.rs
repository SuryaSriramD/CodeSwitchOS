//! Dormant, authenticated ordinary-request identity archive. Nothing in this
//! module activates legacy migration or grants provider/writer authority.
use super::*;
use hmac::{Hmac, Mac};
#[path = "request_claim_census_point.rs"]
pub(crate) mod census_point;
#[path = "request_claim_census_range.rs"]
pub(crate) mod census_range;
#[path = "request_claim_domain_census.rs"]
pub(crate) mod domain_census;
#[path = "request_claim_reviewer.rs"]
mod reviewer;
#[path = "request_claim_reviewer_queue.rs"]
pub(super) mod reviewer_queue;
#[path = "request_claim_reviewer_reservation.rs"]
mod reviewer_reservation;
pub use reviewer::{ReviewerRequestDomain, ReviewerRequestIdentity, ReviewerRequestInspection};
pub use reviewer_queue::{ReviewerEnqueueControl, ReviewerJobWrite};
pub use reviewer_reservation::{
    FreshReviewerClaim, ReviewerAttemptReservation, ReviewerReservationSpec,
};
#[path = "request_claim_reviewer_namespace.rs"]
mod reviewer_namespace;
pub use reviewer_namespace::{
    ReviewerBackfillProgress, ReviewerNamespaceCensus, ReviewerNamespaceProgress,
};

/// Passive binary compatibility stamp: bit N denotes archive format N, as in
/// the direct-chat journal compatibility mask. Keep this bound to the versions accepted by `verify_schema`.
/// Format2 opening also authenticates its protected namespace/root cutover.
pub const SUPPORTED_REQUEST_CLAIM_ARCHIVE_FORMATS: u64 = (1 << 1) | (1 << 2);

const ROOT_EVENT: &str = "native.request_claim.root.v1";
const ROOT_PROJECT: &str = "codeswitch-request-claims";
const NODE_BYTES: usize = 4096;
const ROOT_BYTES: usize = 4096;
const CLAIM_PROJECTION_BYTES: usize = 1024 * 1024;
const DEPTH: usize = 256;

/// Stable native domain inputs. This is not a dispatch permit. The descriptor
/// must bind every original user input/settings/copy field before calling Store.
#[derive(Debug)]
pub struct RequestClaimSpec {
    pub epoch: Uuid,
    pub expected_root_revision: u64,
    pub request_id: Uuid,
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub turn_id: Uuid,
    pub descriptor_digest: String,
    pub lifecycle_guard: ProjectionGuard,
}

/// Returned exactly once after a fresh atomic claim. Neither Clone nor
/// Serialize/Deserialize is implemented. Consuming it yields only identity;
/// native admission must independently supply current execution authority.
///
/// ```compile_fail
/// use codeswitch_storage::FreshRequestClaim;
/// fn duplicate(claim: FreshRequestClaim) { let _ = claim.clone(); }
/// ```
/// ```compile_fail
/// use codeswitch_storage::FreshRequestClaim;
/// fn persist(claim: FreshRequestClaim) { let _ = serde_json::to_string(&claim); }
/// ```
pub struct FreshRequestClaim {
    request_id: Uuid,
    epoch: Uuid,
    revision: u64,
}
impl FreshRequestClaim {
    pub fn into_identity(self) -> (Uuid, Uuid, u64) {
        (self.request_id, self.epoch, self.revision)
    }
}

pub enum RequestClaimCommit {
    Fresh {
        receipt: CommitResult,
        claim: FreshRequestClaim,
    },
    /// Historical receipt only, including after a lost first-claim response.
    Existing { receipt: CommitResult },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestClaimInspection {
    Unavailable,
    /// A read observation, never permission to prepare or dispatch work.
    UnusedAtRoot {
        epoch: Uuid,
        revision: u64,
    },
    Occupied {
        request_id: Uuid,
        conversation_id: Uuid,
        turn_id: Uuid,
        descriptor_digest: String,
        receipt: CommitResult,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Leaf {
    request_id: String,
    project_id: String,
    conversation_id: String,
    turn_id: String,
    descriptor_digest: String,
    projection_key: String,
    projection_digest: String,
    /// Historical seeding preserves any original generic raw-UUID command.
    /// Absence keeps the schema6 leaf byte encoding exactly unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    receipt_command_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Node {
    Branch {
        depth: usize,
        left: String,
        right: String,
    },
    Leaf {
        value: Leaf,
    },
    ReviewerLeaf {
        value: reviewer::ReviewerLeaf,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RootBody {
    version: u8,
    epoch: String,
    revision: u64,
    root_hash: String,
    previous_digest: Option<String>,
    command_id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RootCommit {
    body: RootBody,
    mac: String,
}
struct AuthenticatedRoot {
    commit: RootCommit,
    digest: String,
}
enum ClaimLeaf {
    Ordinary(Leaf),
    Reviewer(reviewer::ReviewerLeaf),
}
impl ClaimLeaf {
    fn ordinary(&self) -> Result<&Leaf> {
        match self {
            Self::Ordinary(value) => Ok(value),
            Self::Reviewer(_) => Err(Error::IdempotencyConflict),
        }
    }
}
struct Proof {
    siblings: Vec<String>,
    leaf: Option<ClaimLeaf>,
}
pub(super) struct PreparedRequestClaim {
    previous: AuthenticatedRoot,
    root: RootCommit,
    nodes: Vec<(String, Node)>,
    lifecycle_guard: ProjectionGuard,
}
pub(super) enum Preparation {
    Fresh(Box<PreparedRequestClaim>),
    Existing(CommitResult),
}

impl Store {
    /// Bounded authenticated inclusion/non-inclusion. Missing occupied bodies,
    /// nodes, roots, receipts or activation metadata fail closed. This never
    /// opens a provider, advances migration, or reconstructs a fresh claim.
    pub fn inspect_request_claim(
        &self,
        project_id: Uuid,
        request_id: Uuid,
    ) -> Result<RequestClaimInspection> {
        if project_id.is_nil() || request_id.is_nil() {
            return Err(Error::InvalidInput);
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let result = inspect_request_claim_in(&tx, &self.key, project_id, request_id)?;
        tx.commit()?;
        Ok(result)
    }

    /// Raw claim entry point for tests only. Production publication separately
    /// requires the archive activation fence; a historical migration root does
    /// not enable Fresh. Keep the dispatch guard through independently admitted
    /// effects in production callers of the typed publisher.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn commit_with_request_claim_with_dispatch(
        &self,
        dispatch: &DispatchGuard<'_>,
        spec: &RequestClaimSpec,
        key: &str,
        expected_revision: u64,
        projection: &Value,
        events: &[NewEvent],
        updates: &[ProjectionUpdate],
        guards: &[ProjectionGuard],
        inventory: &CommitInventory,
    ) -> Result<RequestClaimCommit> {
        self.commit_request_claim_observed(
            dispatch,
            spec,
            key,
            expected_revision,
            projection,
            events,
            updates,
            guards,
            inventory,
            |_| Ok(()),
        )
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn commit_request_claim_observed(
        &self,
        dispatch: &DispatchGuard<'_>,
        spec: &RequestClaimSpec,
        key: &str,
        expected_revision: u64,
        projection: &Value,
        events: &[NewEvent],
        updates: &[ProjectionUpdate],
        guards: &[ProjectionGuard],
        inventory: &CommitInventory,
        observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<RequestClaimCommit> {
        self.dispatch_gate.validate(dispatch)?;
        validate_spec(spec, key)?;
        if expected_revision >= i64::MAX as u64
            || serde_json::to_vec(projection)?.len() > CLAIM_PROJECTION_BYTES
            || events.len() >= MAX_PAGE_SIZE
            || events.iter().any(|event| event.kind == ROOT_EVENT)
            || guards
                .iter()
                .any(|guard| guard.key == spec.lifecycle_guard.key)
            || updates
                .iter()
                .any(|update| update.key == spec.lifecycle_guard.key)
            || !inventory
                .primary
                .ownership
                .projects
                .contains(&spec.project_id.to_string())
            || !inventory
                .command
                .ownership
                .projects
                .contains(&spec.project_id.to_string())
        {
            return Err(Error::InvalidInput);
        }
        let prepared = {
            let mut c = self.lock()?;
            let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let prepared = prepare(&tx, &self.key, spec, key, expected_revision, projection)?;
            tx.commit()?;
            prepared
        };
        let prepared = match prepared {
            Preparation::Existing(receipt) => return Ok(RequestClaimCommit::Existing { receipt }),
            Preparation::Fresh(prepared) => prepared,
        };
        let mut events = events.to_vec();
        events.push(NewEvent::new(
            ROOT_PROJECT,
            ROOT_EVENT,
            serde_json::to_value(&prepared.root)?,
        ));
        let mut inventory = inventory.clone();
        inventory.events.push(InventoryAttribution {
            ownership: InventoryOwnership {
                application: true,
                projects: vec![],
            },
            resources: vec![],
        });
        let mut guards = guards.to_vec();
        guards.push(spec.lifecycle_guard.clone());
        let receipt = self.commit_observed_with_inventory_and_claim(
            dispatch,
            key,
            expected_revision,
            &spec.request_id.to_string(),
            projection,
            &events,
            updates,
            &guards,
            Some(&inventory),
            Some(&prepared),
            observer,
        )?;
        if receipt.duplicate {
            // Only the original commit can create a fresh native value.
            return Ok(RequestClaimCommit::Existing { receipt });
        }
        Ok(RequestClaimCommit::Fresh {
            receipt,
            claim: FreshRequestClaim {
                request_id: spec.request_id,
                epoch: spec.epoch,
                revision: prepared.root.body.revision,
            },
        })
    }
}

pub(super) fn inspect_request_claim_in(
    c: &Connection,
    key_material: &[u8; 32],
    project_id: Uuid,
    request_id: Uuid,
) -> Result<RequestClaimInspection> {
    if project_id.is_nil() || request_id.is_nil() {
        return Err(Error::InvalidInput);
    }
    let Some(root) = current_root(c, key_material)? else {
        return Ok(RequestClaimInspection::Unavailable);
    };
    let proof = prove(c, &root.commit.body.root_hash, request_id)?;
    let result = if let Some(leaf) = proof.leaf {
        let leaf = leaf.ordinary()?;
        if leaf.project_id != project_id.to_string() {
            return Err(Error::IdempotencyConflict);
        }
        let receipt = original_receipt(c, leaf)?;
        RequestClaimInspection::Occupied {
            request_id,
            conversation_id: uuid(&leaf.conversation_id)?,
            turn_id: uuid(&leaf.turn_id)?,
            descriptor_digest: leaf.descriptor_digest.clone(),
            receipt,
        }
    } else {
        if root.commit.body.version == 2 {
            reviewer_namespace::import::require_ready(c, key_material)?;
        }
        if c.query_row(
            "SELECT EXISTS(SELECT 1 FROM commands WHERE command_id=?1)",
            [request_id.to_string()],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(Error::IntegrityFailed);
        }
        RequestClaimInspection::UnusedAtRoot {
            epoch: uuid(&root.commit.body.epoch)?,
            revision: root.commit.body.revision,
        }
    };
    Ok(result)
}

pub(super) fn validate_spec(spec: &RequestClaimSpec, key: &str) -> Result<()> {
    validate_id(key)?;
    if [
        spec.epoch,
        spec.request_id,
        spec.project_id,
        spec.conversation_id,
        spec.turn_id,
    ]
    .iter()
    .any(Uuid::is_nil)
        || !valid_hash(&spec.descriptor_digest)
        || spec.expected_root_revision == 0
        || spec.expected_root_revision >= i64::MAX as u64
        || spec.lifecycle_guard.key != format!("project.lifecycle.v1.{}", spec.project_id)
        || key == spec.lifecycle_guard.key
    {
        return Err(Error::InvalidInput);
    }
    Ok(())
}

pub(super) fn prepare(
    c: &Connection,
    key_material: &[u8; 32],
    spec: &RequestClaimSpec,
    key: &str,
    expected_revision: u64,
    projection: &Value,
) -> Result<Preparation> {
    // Keep the original per-claim metadata ceiling at the shared preparation
    // boundary, including the production typed publisher.
    if serde_json::to_vec(projection)?.len() > CLAIM_PROJECTION_BYTES {
        return Err(Error::InvalidInput);
    }
    let current = current_root(c, key_material)?.ok_or(Error::RequestClaimArchiveUnavailable)?;
    if current.commit.body.epoch != spec.epoch.to_string() {
        return Err(Error::IntegrityFailed);
    }
    let proof = prove(c, &current.commit.body.root_hash, spec.request_id)?;
    if let Some(leaf) = &proof.leaf {
        let leaf = leaf.ordinary()?;
        if leaf.project_id != spec.project_id.to_string()
            || leaf.conversation_id != spec.conversation_id.to_string()
            || leaf.turn_id != spec.turn_id.to_string()
            || leaf.descriptor_digest != spec.descriptor_digest
            || leaf.projection_key != key
        {
            return Err(Error::IdempotencyConflict);
        }
        return Ok(Preparation::Existing(original_receipt(c, leaf)?));
    }
    if current.commit.body.version == 2 {
        reviewer_namespace::import::require_ready(c, key_material)?;
    }
    if current.commit.body.revision != spec.expected_root_revision {
        return Err(Error::RevisionConflict {
            expected: spec.expected_root_revision,
            actual: current.commit.body.revision,
        });
    }
    active_lifecycle(c, &spec.lifecycle_guard)?;
    // A used generic command that was omitted from migration is never fresh.
    if c.query_row(
        "SELECT 1 FROM commands WHERE command_id=?1",
        [spec.request_id.to_string()],
        |_| Ok(()),
    )
    .optional()?
    .is_some()
    {
        return Err(Error::IntegrityFailed);
    }
    let leaf = Leaf {
        request_id: spec.request_id.to_string(),
        project_id: spec.project_id.to_string(),
        conversation_id: spec.conversation_id.to_string(),
        turn_id: spec.turn_id.to_string(),
        descriptor_digest: spec.descriptor_digest.clone(),
        projection_key: key.into(),
        projection_digest: projection_digest(key, expected_revision + 1, projection)?,
        receipt_command_id: None,
    };
    let prepared = prepare_leaf_change(
        key_material,
        current,
        proof,
        leaf,
        spec.request_id,
        spec.request_id,
        spec.lifecycle_guard.clone(),
    )?;
    Ok(Preparation::Fresh(Box::new(prepared)))
}

fn prepare_leaf_change(
    key_material: &[u8; 32],
    current: AuthenticatedRoot,
    proof: Proof,
    leaf: Leaf,
    request: Uuid,
    command: Uuid,
    lifecycle_guard: ProjectionGuard,
) -> Result<PreparedRequestClaim> {
    if current.commit.body.revision >= i64::MAX as u64 {
        return Err(Error::InvalidInput);
    }
    let mut nodes = Vec::with_capacity(DEPTH + 1);
    let node = Node::Leaf { value: leaf };
    let mut hash = node_hash(&node)?;
    nodes.push((hash.clone(), node));
    let route = request_path(request);
    for depth in (0..DEPTH).rev() {
        let (left, right) = if bit(&route, depth) {
            (proof.siblings[depth].clone(), hash)
        } else {
            (hash, proof.siblings[depth].clone())
        };
        let node = Node::Branch { depth, left, right };
        hash = node_hash(&node)?;
        nodes.push((hash.clone(), node));
    }
    let root = seal_root(
        key_material,
        RootBody {
            version: current.commit.body.version,
            epoch: current.commit.body.epoch.clone(),
            revision: current.commit.body.revision + 1,
            root_hash: hash,
            previous_digest: Some(current.digest.clone()),
            command_id: command.to_string(),
        },
    )?;
    Ok(PreparedRequestClaim {
        previous: current,
        root,
        nodes,
        lifecycle_guard,
    })
}

/// Historical migration bootstrap. Publishing this root does not create the
/// independent archive activation record or any Fresh value.
pub(super) struct PreparedHistoricalGenesis {
    root: RootCommit,
}
pub(super) fn prepare_historical_genesis(
    c: &Connection,
    key: &[u8; 32],
    epoch: Uuid,
    command: Uuid,
) -> Result<PreparedHistoricalGenesis> {
    if epoch.is_nil() || command.is_nil() {
        return Err(Error::InvalidInput);
    }
    if current_root(c, key)?.is_some()
        || c.query_row(
            "SELECT EXISTS(SELECT 1 FROM request_claim_nodes)",
            [],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(PreparedHistoricalGenesis {
        root: serde_json::from_value(historical_genesis_event(key, epoch, command)?.payload)?,
    })
}
/// Pure fixed recipe reconstruction for authenticated historical metadata.
/// This event cannot publish a root or mint a claim. The actual publisher still
/// requires its native owner and checks the dormant head and node tables.
pub(super) fn historical_genesis_event(
    key: &[u8; 32],
    epoch: Uuid,
    command: Uuid,
) -> Result<NewEvent> {
    if epoch.is_nil() || command.is_nil() {
        return Err(Error::InvalidInput);
    }
    let root = seal_root(
        key,
        RootBody {
            version: 1,
            epoch: epoch.to_string(),
            revision: 1,
            root_hash: empty_hashes()[0].clone(),
            previous_digest: None,
            command_id: command.to_string(),
        },
    )?;
    Ok(NewEvent::new(
        ROOT_PROJECT,
        ROOT_EVENT,
        serde_json::to_value(root)?,
    ))
}
impl PreparedHistoricalGenesis {
    pub(super) fn event(&self) -> Result<NewEvent> {
        Ok(NewEvent::new(
            ROOT_PROJECT,
            ROOT_EVENT,
            serde_json::to_value(&self.root)?,
        ))
    }
    pub(super) fn publish(
        &self,
        c: &rusqlite::Transaction<'_>,
        receipt: &CommitResult,
    ) -> Result<()> {
        let sequence = receipt.last_sequence.ok_or(Error::IntegrityFailed)?;
        c.execute("INSERT INTO request_claim_roots(revision,command_id,event_sequence,commit_json) VALUES(1,?1,?2,?3)",params![self.root.body.command_id,sequence,serde_json::to_string(&self.root)?])?;
        let changed=c.execute("UPDATE request_claim_head SET revision=1,commit_digest=?1 WHERE singleton=1 AND revision=0 AND commit_digest IS NULL",[digest(&self.root)?])?;
        if changed != 1 {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
}
pub(super) fn historical_root_epoch(c: &Connection, key: &[u8; 32]) -> Result<Option<Uuid>> {
    current_root(c, key)?
        .map(|root| uuid(&root.commit.body.epoch))
        .transpose()
}

pub(super) fn historical_root_state(
    c: &Connection,
    key: &[u8; 32],
) -> Result<Option<(Uuid, u64, String)>> {
    current_root(c, key)?
        .map(|root| {
            Ok((
                uuid(&root.commit.body.epoch)?,
                root.commit.body.revision,
                root.commit.body.command_id,
            ))
        })
        .transpose()
}
/// A cursor-only migration step advances the authenticated root even if no new
/// identity was found. Removing its latest checkpoint cannot silently restart.
pub(super) fn prepare_historical_checkpoint(
    c: &Connection,
    key: &[u8; 32],
    epoch: Uuid,
    command: Uuid,
) -> Result<PreparedHistoricalClaim> {
    let current = current_root(c, key)?.ok_or(Error::RequestClaimArchiveUnavailable)?;
    if epoch.is_nil()
        || command.is_nil()
        || current.commit.body.epoch != epoch.to_string()
        || current.commit.body.revision >= i64::MAX as u64
    {
        return Err(Error::IntegrityFailed);
    }
    let root = seal_root(
        key,
        RootBody {
            version: current.commit.body.version,
            epoch: epoch.to_string(),
            revision: current.commit.body.revision + 1,
            root_hash: current.commit.body.root_hash.clone(),
            previous_digest: Some(current.digest.clone()),
            command_id: command.to_string(),
        },
    )?;
    Ok(PreparedHistoricalClaim {
        inner: PreparedRequestClaim {
            previous: current,
            root,
            nodes: vec![],
            lifecycle_guard: ProjectionGuard {
                key: "ordinary.archive.v1.migration-identities".into(),
                expected_revision: 0,
            },
        },
    })
}

pub(super) struct PreparedHistoricalClaim {
    inner: PreparedRequestClaim,
}
pub(super) enum HistoricalClaimPreparation {
    New(Box<PreparedHistoricalClaim>),
    Existing(CommitResult),
}
pub(super) fn prepare_historical_claim(
    c: &Connection,
    key_material: &[u8; 32],
    epoch: Uuid,
    request: &crate::ordinary_archive::ProtectedRequestRecord,
    receipt_command: Uuid,
) -> Result<HistoricalClaimPreparation> {
    use crate::ordinary_archive::RequestProvenance;
    request.validate()?;
    if matches!(request.provenance, RequestProvenance::Live) || receipt_command.is_nil() {
        return Err(Error::InvalidInput);
    }
    let current = current_root(c, key_material)?.ok_or(Error::RequestClaimArchiveUnavailable)?;
    if current.commit.body.epoch != epoch.to_string() {
        return Err(Error::IntegrityFailed);
    }
    let identity = &request.identity;
    let proof = prove(c, &current.commit.body.root_hash, identity.request_id)?;
    if let Some(leaf) = &proof.leaf {
        let leaf = leaf.ordinary()?;
        if leaf.project_id != identity.project_id.to_string()
            || leaf.conversation_id != identity.conversation_id.to_string()
            || leaf.turn_id != identity.turn_id.to_string()
            || leaf.descriptor_digest != identity.descriptor_digest
            || leaf.projection_key != identity.request_key()
        {
            return Err(Error::IdempotencyConflict);
        }
        return Ok(HistoricalClaimPreparation::Existing(original_receipt(
            c, leaf,
        )?));
    }
    let leaf = Leaf {
        request_id: identity.request_id.to_string(),
        project_id: identity.project_id.to_string(),
        conversation_id: identity.conversation_id.to_string(),
        turn_id: identity.turn_id.to_string(),
        descriptor_digest: identity.descriptor_digest.clone(),
        projection_key: identity.request_key(),
        projection_digest: projection_digest(
            &identity.request_key(),
            1,
            &serde_json::to_value(request)?,
        )?,
        receipt_command_id: Some(receipt_command.to_string()),
    };
    let inner = prepare_leaf_change(
        key_material,
        current,
        proof,
        leaf,
        identity.request_id,
        receipt_command,
        ProjectionGuard {
            key: format!("project.lifecycle.v1.{}", identity.project_id),
            expected_revision: 0,
        },
    )?;
    Ok(HistoricalClaimPreparation::New(Box::new(
        PreparedHistoricalClaim { inner },
    )))
}
impl PreparedHistoricalClaim {
    pub(super) fn root_event(&self) -> Result<NewEvent> {
        self.inner.root_event()
    }
    pub(super) fn additional_commit_bytes(&self) -> Result<usize> {
        self.inner.additional_commit_bytes()
    }
    pub(super) fn validate(&self, c: &Connection, key: &[u8; 32]) -> Result<()> {
        let current = current_root(c, key)?.ok_or(Error::RequestClaimArchiveUnavailable)?;
        if current.digest != self.inner.previous.digest
            || current.commit != self.inner.previous.commit
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
    pub(super) fn publish(
        &self,
        c: &rusqlite::Transaction<'_>,
        result: &CommitResult,
    ) -> Result<()> {
        self.inner.publish(c, result)
    }
}

impl PreparedRequestClaim {
    pub(super) fn root_event(&self) -> Result<NewEvent> {
        Ok(NewEvent::new(
            ROOT_PROJECT,
            ROOT_EVENT,
            serde_json::to_value(&self.root)?,
        ))
    }

    /// Only the transaction-owning native publisher calls this after a fresh
    /// successful commit. Historical seeding has no call path to this method.
    pub(super) fn fresh_result(
        &self,
        spec: &RequestClaimSpec,
        receipt: CommitResult,
    ) -> RequestClaimCommit {
        RequestClaimCommit::Fresh {
            receipt,
            claim: FreshRequestClaim {
                request_id: spec.request_id,
                epoch: spec.epoch,
                revision: self.root.body.revision,
            },
        }
    }
    pub(super) fn additional_commit_bytes(&self) -> Result<usize> {
        let mut bytes = serde_json::to_vec(&self.root)?.len() + 128;
        for (hash, node) in &self.nodes {
            bytes = bytes
                .checked_add(hash.len() + serde_json::to_vec(node)?.len())
                .ok_or(Error::InvalidInput)?;
        }
        Ok(bytes)
    }

    /// Revalidate after entering the atomic domain transaction, before writes.
    pub(super) fn validate(&self, c: &Connection, key: &[u8; 32]) -> Result<()> {
        let current = current_root(c, key)?.ok_or(Error::RequestClaimArchiveUnavailable)?;
        if current.digest != self.previous.digest || current.commit != self.previous.commit {
            return Err(Error::IntegrityFailed);
        }
        active_lifecycle(c, &self.lifecycle_guard)?;
        Ok(())
    }

    /// Domain records, locator companions, immutable receipt/events, inventory,
    /// nodes, new immutable root and its locator share this one transaction.
    pub(super) fn publish(
        &self,
        c: &rusqlite::Transaction<'_>,
        result: &CommitResult,
    ) -> Result<()> {
        for (hash, value) in &self.nodes {
            let json = serde_json::to_string(value)?;
            if json.len() > NODE_BYTES || node_hash(value)? != *hash {
                return Err(Error::IntegrityFailed);
            }
            c.execute(
                "INSERT OR IGNORE INTO request_claim_nodes(hash,node_json) VALUES(?1,?2)",
                params![hash, json],
            )?;
            let stored = node(c, hash)?;
            if node_hash(&stored)? != *hash {
                return Err(Error::IntegrityFailed);
            }
        }
        let sequence = result.last_sequence.ok_or(Error::IntegrityFailed)?;
        c.execute("INSERT INTO request_claim_roots(revision,command_id,event_sequence,commit_json) VALUES(?1,?2,?3,?4)", params![self.root.body.revision, self.root.body.command_id, sequence, serde_json::to_string(&self.root)?])?;
        let changed = c.execute("UPDATE request_claim_head SET revision=?1,commit_digest=?2 WHERE singleton=1 AND revision=?3 AND commit_digest=?4", params![self.root.body.revision, digest(&self.root)?, self.previous.commit.body.revision, self.previous.digest])?;
        if changed != 1 {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
}

pub(super) fn active_lifecycle(c: &Connection, guard: &ProjectionGuard) -> Result<()> {
    let actual: u64 = c
        .query_row(
            "SELECT revision FROM projections WHERE projection_key=?1",
            [&guard.key],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);
    if actual != guard.expected_revision {
        return Err(Error::GuardConflict {
            key: guard.key.clone(),
            expected: guard.expected_revision,
            actual,
        });
    }
    if let Some(proof) = inventory::authenticated_latest_projection_in(c, &guard.key)? {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Lifecycle {
            schema_version: u32,
            project_id: Uuid,
            generation: u64,
            state: String,
        }
        let value: Lifecycle = serde_json::from_value(proof.projection)?;
        if value.schema_version != 1
            || value.generation == 0
            || value.state != "active"
            || guard.key != format!("project.lifecycle.v1.{}", value.project_id)
            || proof.result.revision != actual
            || proof.ownership != InventoryOwnership::project(value.project_id.to_string())
        {
            return Err(Error::IntegrityFailed);
        }
    }
    Ok(())
}

fn current_root(c: &Connection, key: &[u8; 32]) -> Result<Option<AuthenticatedRoot>> {
    let head = c
        .query_row(
            "SELECT revision,commit_digest FROM request_claim_head WHERE singleton=1",
            [],
            |r| {
                let digest = match r.get_ref(1)? {
                    rusqlite::types::ValueRef::Null => None,
                    _ => Some(crate::evidence_read_budget::text(r, 1)?),
                };
                Ok((r.get::<_, u64>(0)?, digest))
            },
        )
        .optional()?
        .ok_or(Error::IntegrityFailed)?;
    // The immutable event is authoritative, not MAX(root revision) or the head.
    // SQLCipher backup rollback as a whole is a separate recovery boundary.
    let event = c.query_row("SELECT sequence,project_id,payload_json FROM events INDEXED BY request_claim_root_events WHERE kind='native.request_claim.root.v1' ORDER BY sequence DESC LIMIT 1", [], |r| Ok((r.get::<_,u64>(0)?, bounded_text(r, 1, 256)?, bounded_text(r, 2, ROOT_BYTES)?))).optional()?;
    let row = c.query_row("SELECT revision,command_id,event_sequence,commit_json FROM request_claim_roots ORDER BY revision DESC LIMIT 1", [], |r| Ok((r.get::<_,u64>(0)?, bounded_text(r, 1, 256)?, r.get::<_,u64>(2)?, bounded_text(r, 3, ROOT_BYTES)?))).optional()?;
    let watermark: Option<u64> = c
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name='request_claim_roots'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if head == (0, None) && event.is_none() && row.is_none() && watermark.is_none() {
        let nodes: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM request_claim_nodes)",
            [],
            |r| r.get(0),
        )?;
        return if nodes {
            Err(Error::IntegrityFailed)
        } else {
            Ok(None)
        };
    }
    let (event_sequence, project, payload) = event.ok_or(Error::IntegrityFailed)?;
    let (revision, command, sequence, stored) = row.ok_or(Error::IntegrityFailed)?;
    let root: RootCommit = serde_json::from_str(&payload)?;
    authenticate_root(key, &root)?;
    let root_digest = digest(&root)?;
    let format: u64 = c.query_row(
        "SELECT version FROM storage_format_versions WHERE format='request_claim_archive'",
        [],
        |r| r.get(0),
    )?;
    if format != u64::from(root.body.version)
        || project != ROOT_PROJECT
        || sequence != event_sequence
        || revision != root.body.revision
        || command != root.body.command_id
        || serde_json::from_str::<RootCommit>(&stored)? != root
        || head != (revision, Some(root_digest.clone()))
        || watermark != Some(revision)
    {
        return Err(Error::IntegrityFailed);
    }
    let domain_key = c
        .query_row(
            "SELECT projection_key FROM commands WHERE command_id=?1",
            [&command],
            |r| bounded_text(r, 0, 256),
        )
        .optional()?
        .ok_or(Error::IntegrityFailed)?;
    let original = inventory::authenticated_command_projection_in(c, &domain_key, &command)?
        .ok_or(Error::IntegrityFailed)?;
    if original.result.last_sequence != Some(event_sequence) {
        return Err(Error::IntegrityFailed);
    }
    if revision == 1 {
        if root.body.previous_digest.is_some() || root.body.root_hash != empty_hashes()[0] {
            return Err(Error::IntegrityFailed);
        }
    } else {
        let previous = c
            .query_row(
                "SELECT commit_json FROM request_claim_roots WHERE revision=?1",
                [revision - 1],
                |r| bounded_text(r, 0, ROOT_BYTES),
            )
            .optional()?
            .ok_or(Error::IntegrityFailed)?;
        let previous: RootCommit = serde_json::from_str(&previous)?;
        authenticate_root(key, &previous)?;
        if previous.body.version > root.body.version
            || previous.body.revision + 1 != revision
            || previous.body.epoch != root.body.epoch
            || root.body.previous_digest.as_ref() != Some(&digest(&previous)?)
        {
            return Err(Error::IntegrityFailed);
        }
    }
    Ok(Some(AuthenticatedRoot {
        commit: root,
        digest: root_digest,
    }))
}

/// Retained migration anchor after live requests advance the current root.
/// Exact original event/receipt authentication is independent of mutable head
/// locators; this does not prove freshness after an entire-store rollback.
pub(super) fn authenticate_root_anchor(
    c: &Connection,
    key: &[u8; 32],
    epoch: Uuid,
    revision: u64,
    command: Uuid,
) -> Result<()> {
    authenticate_typed_root_anchor(
        c,
        key,
        epoch,
        revision,
        command,
        RootAnchorDomain::OrdinaryMigration,
    )
}
#[derive(Clone, Copy)]
pub(super) enum RootAnchorDomain {
    OrdinaryMigration,
    ReviewerNamespace,
}
pub(super) fn authenticate_typed_root_anchor(
    c: &Connection,
    key: &[u8; 32],
    epoch: Uuid,
    revision: u64,
    command: Uuid,
    domain: RootAnchorDomain,
) -> Result<()> {
    let current = current_root(c, key)?.ok_or(Error::IntegrityFailed)?;
    if current.commit.body.epoch != epoch.to_string() || current.commit.body.revision < revision {
        return Err(Error::IntegrityFailed);
    }
    let (stored_command,sequence,json)=c.query_row("SELECT command_id,event_sequence,commit_json FROM request_claim_roots WHERE revision=?1",[revision],|r|Ok((bounded_text(r,0,256)?,r.get::<_,u64>(1)?,bounded_text(r,2,ROOT_BYTES)?))).optional()?.ok_or(Error::IntegrityFailed)?;
    let root: RootCommit = serde_json::from_str(&json)?;
    authenticate_root(key, &root)?;
    if root.body.epoch != epoch.to_string()
        || root.body.revision != revision
        || root.body.command_id != command.to_string()
        || stored_command != command.to_string()
    {
        return Err(Error::IntegrityFailed);
    }
    let (project, kind, payload) = c
        .query_row(
            "SELECT project_id,kind,payload_json FROM events WHERE sequence=?1",
            [sequence],
            |r| {
                Ok((
                    bounded_text(r, 0, 256)?,
                    bounded_text(r, 1, 256)?,
                    bounded_text(r, 2, ROOT_BYTES)?,
                ))
            },
        )
        .optional()?
        .ok_or(Error::IntegrityFailed)?;
    if project != ROOT_PROJECT
        || kind != ROOT_EVENT
        || serde_json::from_str::<RootCommit>(&payload)? != root
    {
        return Err(Error::IntegrityFailed);
    }
    let original = inventory::authenticated_command_projection_in(
        c,
        match domain {
            RootAnchorDomain::OrdinaryMigration => "ordinary.archive.v1.migration-bodies",
            RootAnchorDomain::ReviewerNamespace => "learning.review.namespace.v1",
        },
        &command.to_string(),
    )?
    .ok_or(Error::IntegrityFailed)?;
    if original.result.last_sequence != Some(sequence) {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}

/// Exact original metadata follows the authenticated leaf, never a mutable
/// command locator. Historical seed receipts need not reuse a raw request UUID.
pub(super) fn original_request_projection_in(
    c: &Connection,
    key: &[u8; 32],
    project: Uuid,
    request: Uuid,
) -> Result<Option<AuthenticatedCommandProjection>> {
    let Some(root) = current_root(c, key)? else {
        return Ok(None);
    };
    let proof = prove(c, &root.commit.body.root_hash, request)?;
    let Some(leaf) = proof.leaf else {
        return Ok(None);
    };
    let leaf = leaf.ordinary()?;
    if leaf.project_id != project.to_string() {
        return Err(Error::IdempotencyConflict);
    }
    original_receipt(c, leaf)?;
    inventory::authenticated_command_projection_in(
        c,
        &leaf.projection_key,
        leaf.receipt_command_id
            .as_deref()
            .unwrap_or(&leaf.request_id),
    )
}

fn original_receipt(c: &Connection, leaf: &Leaf) -> Result<CommitResult> {
    let source = inventory::authenticated_command_projection_in(
        c,
        &leaf.projection_key,
        leaf.receipt_command_id
            .as_deref()
            .unwrap_or(&leaf.request_id),
    )?
    .ok_or(Error::IntegrityFailed)?;
    if !source.ownership.projects.contains(&leaf.project_id)
        || projection_digest(
            &leaf.projection_key,
            source.result.revision,
            &source.projection,
        )? != leaf.projection_digest
    {
        return Err(Error::IntegrityFailed);
    }
    let mut receipt = source.result;
    receipt.duplicate = true;
    Ok(receipt)
}

fn prove(c: &Connection, root: &str, request: Uuid) -> Result<Proof> {
    let empty = empty_hashes();
    let route = request_path(request);
    let mut hash = root.to_owned();
    let mut siblings = Vec::with_capacity(DEPTH);
    for depth in 0..DEPTH {
        if hash == empty[depth] {
            siblings.extend(empty[(depth + 1)..=DEPTH].iter().cloned());
            return Ok(Proof {
                siblings,
                leaf: None,
            });
        }
        match node(c, &hash)? {
            Node::Branch {
                depth: actual,
                left,
                right,
            } if actual == depth => {
                if bit(&route, depth) {
                    siblings.push(left);
                    hash = right;
                } else {
                    siblings.push(right);
                    hash = left;
                }
            }
            _ => return Err(Error::IntegrityFailed),
        }
    }
    if hash == empty[DEPTH] {
        return Ok(Proof {
            siblings,
            leaf: None,
        });
    }
    let leaf = match node(c, &hash)? {
        Node::Leaf { value } => {
            if value.request_id != request.to_string()
                || !valid_hash(&value.descriptor_digest)
                || !valid_hash(&value.projection_digest)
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
            ClaimLeaf::Ordinary(value)
        }
        Node::ReviewerLeaf { value } => {
            value.validate()?;
            if value.identity.request_id != request {
                return Err(Error::IntegrityFailed);
            }
            ClaimLeaf::Reviewer(value)
        }
        _ => return Err(Error::IntegrityFailed),
    };
    Ok(Proof {
        siblings,
        leaf: Some(leaf),
    })
}

fn node(c: &Connection, hash: &str) -> Result<Node> {
    if !valid_hash(hash) {
        return Err(Error::IntegrityFailed);
    }
    let json = c
        .query_row(
            "SELECT node_json FROM request_claim_nodes WHERE hash=?1",
            [hash],
            |r| bounded_text(r, 0, NODE_BYTES),
        )
        .optional()?
        .ok_or(Error::IntegrityFailed)?;
    let value: Node = serde_json::from_str(&json)?;
    if node_hash(&value)? != hash {
        return Err(Error::IntegrityFailed);
    }
    if let Node::Branch { depth, left, right } = &value {
        if *depth >= DEPTH || !valid_hash(left) || !valid_hash(right) {
            return Err(Error::IntegrityFailed);
        }
    }
    Ok(value)
}
fn node_hash(node: &Node) -> Result<String> {
    let mut h = Sha256::new();
    h.update(b"codeswitch.request-claim.node.v1\0");
    h.update(serde_json::to_vec(&canonical_value(
        &serde_json::to_value(node)?,
    ))?);
    Ok(hex::encode(h.finalize()))
}
fn empty_hashes() -> Vec<String> {
    let mut result = vec![String::new(); DEPTH + 1];
    result[DEPTH] = hex::encode(Sha256::digest(b"codeswitch.request-claim.empty.v1\0"));
    for depth in (0..DEPTH).rev() {
        // Serialization of this fixed, infallible node cannot fail.
        result[depth] = node_hash(&Node::Branch {
            depth,
            left: result[depth + 1].clone(),
            right: result[depth + 1].clone(),
        })
        .expect("fixed branch serialization");
    }
    result
}
fn request_path(request: Uuid) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"codeswitch.request-claim.uuid.v1\0");
    h.update(request.as_bytes());
    h.finalize().into()
}
fn bit(path: &[u8; 32], depth: usize) -> bool {
    path[depth / 8] & (0x80 >> (depth % 8)) != 0
}
fn valid_hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn uuid(s: &str) -> Result<Uuid> {
    let id = Uuid::parse_str(s).map_err(|_| Error::IntegrityFailed)?;
    if id.is_nil() || id.to_string() != s {
        return Err(Error::IntegrityFailed);
    }
    Ok(id)
}
fn digest<T: Serialize>(value: &T) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(
        &canonical_value(&serde_json::to_value(value)?),
    )?)))
}
fn projection_digest(key: &str, revision: u64, value: &Value) -> Result<String> {
    digest(&("request-claim-projection-v1", key, revision, value))
}
fn root_mac(key: &[u8; 32], body: &RootBody) -> Result<Hmac<Sha256>> {
    let mut derived = Zeroizing::new([0; 32]);
    hkdf::Hkdf::<Sha256>::new(None, key)
        .expand(b"codeswitch.request-claim.root.v1", derived.as_mut())
        .map_err(|_| Error::IntegrityFailed)?;
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(derived.as_ref())
        .map_err(|_| Error::IntegrityFailed)?;
    mac.update(&serde_json::to_vec(&canonical_value(
        &serde_json::to_value(body)?,
    ))?);
    Ok(mac)
}
fn seal_root(key: &[u8; 32], body: RootBody) -> Result<RootCommit> {
    let mac = hex::encode(root_mac(key, &body)?.finalize().into_bytes());
    Ok(RootCommit { body, mac })
}
fn authenticate_root(key: &[u8; 32], root: &RootCommit) -> Result<()> {
    if !matches!(root.body.version, 1 | 2)
        || root.body.revision == 0
        || root.body.revision > i64::MAX as u64
        || !valid_hash(&root.body.root_hash)
        || !valid_hash(&root.mac)
        || root
            .body
            .previous_digest
            .as_ref()
            .is_some_and(|s| !valid_hash(s))
    {
        return Err(Error::IntegrityFailed);
    }
    uuid(&root.body.epoch)?;
    uuid(&root.body.command_id)?;
    root_mac(key, &root.body)?
        .verify_slice(&hex::decode(&root.mac).map_err(|_| Error::IntegrityFailed)?)
        .map_err(|_| Error::IntegrityFailed)
}
fn bounded_text(row: &rusqlite::Row<'_>, column: usize, limit: usize) -> rusqlite::Result<String> {
    let text = row
        .get_ref(column)?
        .as_str()
        .map_err(|_| rusqlite::Error::InvalidQuery)?;
    if text.len() > limit {
        return Err(rusqlite::Error::InvalidQuery);
    }
    crate::evidence_read_budget::charge(text.len())?;
    Ok(text.into())
}
pub(super) fn verify_schema(c: &Connection, key: &[u8; 32]) -> Result<()> {
    for sql in [
        "SELECT hash,node_json FROM request_claim_nodes LIMIT 0",
        "SELECT revision,command_id,event_sequence,commit_json FROM request_claim_roots LIMIT 0",
        "SELECT revision,commit_digest FROM request_claim_head WHERE singleton=1",
    ] {
        c.prepare(sql)?;
    }
    let version: Option<i64> = c
        .query_row(
            "SELECT version FROM storage_format_versions WHERE format='request_claim_archive'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let head: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM request_claim_head WHERE singleton=1)",
        [],
        |r| r.get(0),
    )?;
    let supported = version.is_some_and(|v| {
        (1..64).contains(&v) && SUPPORTED_REQUEST_CLAIM_ARCHIVE_FORMATS & (1u64 << v) != 0
    });
    if !supported || !head {
        return Err(Error::IntegrityFailed);
    }
    if version == Some(2) {
        reviewer_namespace::import::verify_activated(c, key)?;
    } else if current_root(c, key)?.is_some_and(|root| root.commit.body.version != 1) {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn remove_dormant_schema_for_legacy_fixture(c: &Connection) {
    assert_eq!(
        c.query_row(
            "SELECT revision FROM request_claim_head WHERE singleton=1",
            [],
            |r| r.get::<_, u64>(0)
        )
        .unwrap(),
        0
    );
    c.execute_batch("DROP TABLE ordinary_archive_active; DROP TABLE ordinary_archive_catalog; DROP TABLE ordinary_archive_turns; DELETE FROM storage_format_versions WHERE format='ordinary_archive_records'; DROP TABLE request_claim_roots; DROP TABLE request_claim_head; DROP TABLE request_claim_nodes; DROP INDEX request_claim_root_events;").unwrap();
}

#[cfg(test)]
#[path = "request_claims_tests.rs"]
pub(super) mod tests;
