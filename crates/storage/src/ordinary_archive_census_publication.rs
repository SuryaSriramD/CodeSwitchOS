//! Bounded original request publication joins. All child originals are proved;
//! reverse parent coverage, domain DTOs and physical blobs remain separate.
use super::*;
use crate::commit_engine::execution_receipts::{
    authenticate_guarded_witness_charged, original_companion,
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::ordinary_archive) struct RequestPublication {
    publication: Uuid,
    project: Uuid,
    binding_digest: String,
    event_sequence: u64,
    children: Vec<ChildFact>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChildFact {
    ordinal: u64,
    key_digest: String,
    command_digest: String,
    projection_digest: String,
    revision: u64,
    expected_body: Option<BlobRef>,
}
impl RequestPublication {
    pub(in crate::ordinary_archive) fn validate(
        &self,
        request: &ProtectedRequestRecord,
    ) -> Result<()> {
        if self.publication != request.identity.request_id
            || self.project != request.identity.project_id
            || request.publication_digest.as_ref() != Some(&self.binding_digest)
        {
            return Err(Error::IntegrityFailed);
        }
        self.validate_graph()
    }
    fn validate_graph(&self) -> Result<()> {
        if self.publication.is_nil()
            || self.project.is_nil()
            || !hash(&self.binding_digest)
            || self.event_sequence == 0
            || self.children.is_empty()
            || self.children.len() > MAX_PUBLICATION_RECORDS
        {
            return Err(Error::IntegrityFailed);
        }
        let mut keys = BTreeSet::new();
        for (ordinal, child) in self.children.iter().enumerate() {
            if child.ordinal != ordinal as u64
                || !hash(&child.key_digest)
                || !hash(&child.command_digest)
                || !hash(&child.projection_digest)
                || child.revision == 0
                || child.revision > i64::MAX as u64
                || !keys.insert(&child.key_digest)
            {
                return Err(Error::IntegrityFailed);
            }
            if let Some(body) = &child.expected_body {
                crate::ordinary_archive::body(body)?;
            }
        }
        Ok(())
    }
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(value)?)))
}
/// Closed native record types fix key, project and inventory attribution before
/// reconstructing the original child recipe. A binding's claimed ownership is
/// not an ownership proof, and arbitrary JSON with a `body` field is not a DTO.
fn change(bound: &BoundRecord, project: Uuid) -> Result<Option<ArchiveRecordChange>> {
    let result = if bound.key.starts_with(&format!("{NAMESPACE}conversation.")) {
        ArchiveRecordChange::Conversation {
            expected_revision: bound.expected_revision,
            record: serde_json::from_value(bound.projection.clone())?,
        }
    } else if bound.key.starts_with(&format!("{NAMESPACE}turn.")) {
        ArchiveRecordChange::Turn {
            expected_revision: bound.expected_revision,
            record: serde_json::from_value(bound.projection.clone())?,
        }
    } else if bound.key.starts_with(&format!("{NAMESPACE}active.")) {
        ArchiveRecordChange::ActiveTurn {
            expected_revision: bound.expected_revision,
            record: serde_json::from_value(bound.projection.clone())?,
        }
    } else if ["handoff.", "settlement.", "policy.", "proposal."]
        .iter()
        .any(|v| bound.key.starts_with(&format!("{NAMESPACE}{v}")))
    {
        ArchiveRecordChange::Domain {
            expected_revision: bound.expected_revision,
            record: serde_json::from_value(bound.projection.clone())?,
        }
    } else if bound.key == index::catalog_key(project) {
        let head: index::CatalogHead = serde_json::from_value(bound.projection.clone())?;
        if head.format != INDEXED_RECORD_FORMAT
            || head.project_id != project
            || head.generation
                != bound
                    .expected_revision
                    .checked_add(1)
                    .ok_or(Error::IntegrityFailed)?
            || head.conversation_count > i64::MAX as u64
            || bound.attribution != protected(project)
        {
            return Err(Error::IntegrityFailed);
        }
        return Ok(None);
    } else if bound.key == index::active_key(project) {
        let head: index::ActiveHead = serde_json::from_value(bound.projection.clone())?;
        if head.format != INDEXED_RECORD_FORMAT
            || head.project_id != project
            || head.generation
                != bound
                    .expected_revision
                    .checked_add(1)
                    .ok_or(Error::IntegrityFailed)?
            || head.active_count > i64::MAX as u64
            || bound.attribution != protected(project)
        {
            return Err(Error::IntegrityFailed);
        }
        return Ok(None);
    } else {
        return Err(Error::IntegrityFailed);
    };
    result.validate()?;
    if result.key() != bound.key
        || result.project_id() != project
        || result.attribution() != bound.attribution
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(Some(result))
}

/// Exact live request parent → native binding event → at most eight immutable
/// child recipes. The caller separately joins the request to the captured
/// global claim root. No current child head or blob availability is required.
pub(in crate::ordinary_archive) fn request(
    c: &Connection,
    key: &[u8; 32],
    request: &ProtectedRequestRecord,
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Option<RequestPublication>> {
    request.validate()?;
    let Some(expected_digest) = request.publication_digest.as_ref() else {
        return Ok(None);
    };
    if request.provenance != RequestProvenance::Live
        || command != request.identity.request_id.to_string()
    {
        return Err(Error::IntegrityFailed);
    }
    let name = request.identity.request_key();
    original_companion::charge_original(c, &name, command, charge)?;
    let parent =
        inventory::authenticated_command_projection_bounded_in(c, &name, command, METADATA_BYTES)?
            .ok_or(Error::IntegrityFailed)?;
    if parent.ownership != request.attribution().ownership
        || parent.result.revision != 1
        || serde_json::from_value::<ProtectedRequestRecord>(parent.projection.clone())? != *request
    {
        return Err(Error::IntegrityFailed);
    }
    original_companion::authenticate_primary(
        c,
        key,
        &name,
        command,
        &Projection {
            revision: parent.result.revision,
            value: parent.projection,
        },
        charge,
    )?;
    let (joined, changes) = graph(
        c,
        key,
        &GraphSource {
            name: &name,
            command,
            result: &parent.result,
            publication: request.identity.request_id,
            project: request.identity.project_id,
            originating_request: Some(request.identity.request_id),
            binding_digest: expected_digest,
            additional_events: 1,
        },
        charge,
    )?;
    validate_fresh_changes(request, &changes)?;
    Ok(Some(joined))
}
struct GraphSource<'a> {
    name: &'a str,
    command: &'a str,
    result: &'a CommitResult,
    publication: Uuid,
    project: Uuid,
    originating_request: Option<Uuid>,
    binding_digest: &'a str,
    additional_events: u64,
}
fn graph(
    c: &Connection,
    key: &[u8; 32],
    source: &GraphSource<'_>,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<(RequestPublication, Vec<ArchiveRecordChange>)> {
    let sequence = source.result.first_sequence.ok_or(Error::IntegrityFailed)?;
    if sequence == 0
        || sequence.checked_add(source.additional_events) != source.result.last_sequence
    {
        return Err(Error::IntegrityFailed);
    }
    charge(512)?;
    let bytes: usize = c
        .query_row(
            "SELECT length(CAST(payload_json AS BLOB)) FROM events WHERE sequence=?1",
            [sequence],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Error::IntegrityFailed)?;
    if bytes > METADATA_BYTES {
        return Err(Error::InvalidInput);
    }
    // Payload decode, closed child DTO clones and binding hash serialization
    // are bounded by the already measured complete event before allocation.
    charge(
        bytes
            .checked_mul(4)
            .and_then(|v| v.checked_add(512))
            .ok_or(Error::InvalidInput)?,
    )?;
    let (project, kind, payload, schema): (String, String, String, u32) = c.query_row(
        "SELECT project_id,kind,payload_json,schema_version FROM events WHERE sequence=?1",
        [sequence],
        |r| {
            Ok((
                crate::evidence_read_budget::text(r, 0)?,
                crate::evidence_read_budget::text(r, 1)?,
                crate::evidence_read_budget::text(r, 2)?,
                r.get(3)?,
            ))
        },
    )?;
    let binding: PublicationBinding = serde_json::from_str(&payload)?;
    if schema != 1
        || project != source.project.to_string()
        || kind != BINDING_EVENT
        || binding.format != INDEXED_RECORD_FORMAT
        || binding.publication_id != source.publication
        || binding.project_id != source.project
        || binding.originating_request_id != source.originating_request
        || binding.records.is_empty()
        || binding.records.len() > MAX_PUBLICATION_RECORDS
        || binding_digest(&binding)?.as_str() != source.binding_digest
    {
        return Err(Error::IntegrityFailed);
    }
    let mut children = Vec::new();
    let mut changes = Vec::new();
    let mut bodies = BTreeMap::new();
    let mut names = BTreeSet::new();
    for (ordinal, bound) in binding.records.iter().enumerate() {
        validate_id(&bound.key)?;
        if bound.command_id != format!("ordinary-record:{}:{ordinal}", binding.publication_id)
            || !names.insert(&bound.key)
        {
            return Err(Error::IntegrityFailed);
        }
        let typed = change(bound, binding.project_id)?;
        let body = typed.as_ref().and_then(ArchiveRecordChange::body).cloned();
        if let Some(body) = &body {
            if bodies
                .insert(body.hash.clone(), body.clone())
                .is_some_and(|v| v != *body)
            {
                return Err(Error::IntegrityFailed);
            }
        }
        let inventory = CommitInventory {
            primary: bound.attribution.clone(),
            command: bound.attribution.clone(),
            companions: Default::default(),
            events: vec![],
        };
        let prepared = commit_engine::PreparedCommit::new(
            &bound.key,
            bound.expected_revision,
            &bound.command_id,
            &bound.projection,
            &[],
            &[],
            &[],
            Some(&inventory),
            0,
        )?;
        authenticate_guarded_witness_charged(c, key, &prepared, charge)?;
        children.push(ChildFact {
            ordinal: ordinal as u64,
            key_digest: digest(&bound.key)?,
            command_digest: digest(&bound.command_id)?,
            projection_digest: digest(&bound.projection)?,
            revision: bound
                .expected_revision
                .checked_add(1)
                .ok_or(Error::IntegrityFailed)?,
            expected_body: body,
        });
        if let Some(typed) = typed {
            changes.push(typed);
        }
    }
    validate_live_domain_sources(&changes)?;
    original_companion::charge_original(c, source.name, source.command, charge)?;
    let event_attribution =
        inventory::retained_attribution_in(c, InventoryRecordKind::Event, &sequence.to_string())?;
    if event_attribution
        != (InventoryAttribution {
            ownership: InventoryOwnership::project(binding.project_id.to_string()),
            resources: bodies.values().map(InventoryResource::blob).collect(),
        })
    {
        return Err(Error::IntegrityFailed);
    }
    let joined = RequestPublication {
        publication: binding.publication_id,
        project: binding.project_id,
        binding_digest: source.binding_digest.to_owned(),
        event_sequence: sequence,
        children,
    };
    joined.validate_graph()?;
    charge(0)?;
    Ok((joined, changes))
}

/// One selected native child joined back to its request parent and authenticated
/// global leaf. Other parent families deliberately remain unresolved.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::ordinary_archive) struct RequestChild {
    identity: RequestIdentity,
    root_digest: String,
    parent: RequestPublication,
    ordinal: u64,
}
impl RequestChild {
    pub(in crate::ordinary_archive) fn validate(&self) -> Result<()> {
        self.identity.validate()?;
        if !hash(&self.root_digest) || self.ordinal >= self.parent.children.len() as u64 {
            return Err(Error::IntegrityFailed);
        }
        self.parent.validate(&ProtectedRequestRecord {
            format: 1,
            identity: self.identity.clone(),
            provenance: RequestProvenance::Live,
            publication_digest: Some(self.parent.binding_digest.clone()),
        })
    }
}
pub(in crate::ordinary_archive) fn request_child(
    c: &Connection,
    key: &[u8; 32],
    root: request_claims::census_point::RootBinding<'_>,
    selected: &commit_engine::execution_receipts::census_range::surfaces::AdapterOriginal,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Option<RequestChild>> {
    let (publication, ordinal) = child_coordinate(selected)?;
    let name = request_key(publication);
    let parent_command = publication.to_string();
    charge(512)?;
    let primary: Option<String> = c
        .query_row(
            "SELECT projection_key FROM commands WHERE command_id=?1",
            [&parent_command],
            |r| {
                let value = r
                    .get_ref(0)?
                    .as_str()
                    .map_err(|_| rusqlite::Error::InvalidQuery)?;
                if value.len() > 256 {
                    return Err(rusqlite::Error::InvalidQuery);
                }
                Ok(value.to_owned())
            },
        )
        .optional()?;
    if primary.as_deref() != Some(name.as_str()) {
        // Missing P (including surviving Q/private evidence), metadata/update
        // parents, and body-migration parents all remain explicit Pending at
        // the caller. This is not authenticated absence of another family.
        charge(0)?;
        return Ok(None);
    }
    original_companion::charge_original(c, &name, &parent_command, charge)?;
    let parent = inventory::authenticated_command_projection_bounded_in(
        c,
        &name,
        &parent_command,
        METADATA_BYTES,
    )?
    .ok_or(Error::IntegrityFailed)?;
    let record: ProtectedRequestRecord = serde_json::from_value(parent.projection)?;
    let root_digest = request_claims::census_point::authenticate_original(
        c,
        key,
        root,
        &record,
        &parent_command,
        charge,
    )?;
    let parent =
        request(c, key, &record, &parent_command, charge)?.ok_or(Error::IntegrityFailed)?;
    let expected = parent.children.get(ordinal).ok_or(Error::IntegrityFailed)?;
    selected_child(selected, expected, charge)?;
    let result = RequestChild {
        identity: record.identity,
        root_digest,
        parent,
        ordinal: ordinal as u64,
    };
    result.validate()?;
    charge(0)?;
    Ok(Some(result))
}

/// Original update/metadata parent and child graph only. Update-origin global
/// request joins, historical transition rules and physical bodies remain gates.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::ordinary_archive) struct OtherPublication {
    kind: OtherKind,
    inputs_digest: String,
    graph: RequestPublication,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
enum OtherKind {
    Update {
        originating_request: Uuid,
        native_settlement: bool,
    },
    ProjectMetadata,
}
impl OtherPublication {
    pub(in crate::ordinary_archive) fn validate(&self) -> Result<()> {
        self.graph.validate_graph()?;
        if !hash(&self.inputs_digest)
            || matches!(self.kind, OtherKind::Update { originating_request, .. } if originating_request.is_nil())
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
}
pub(in crate::ordinary_archive) fn other_parent(
    c: &Connection,
    key: &[u8; 32],
    selected: &commit_engine::execution_receipts::census_range::surfaces::AdapterOriginal,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<OtherPublication> {
    if selected.projection_json.len() > METADATA_BYTES {
        return Err(Error::InvalidInput);
    }
    charge(
        selected
            .projection_json
            .len()
            .checked_mul(3)
            .ok_or(Error::InvalidInput)?,
    )?;
    let value: Value = serde_json::from_str(&selected.projection_json)?;
    let (kind, publication, project, expected, inputs, origin) = if selected
        .primary
        .starts_with(&format!("{NAMESPACE}publication."))
    {
        let update: UpdateRecord = serde_json::from_value(value.clone())?;
        if update.format != INDEXED_RECORD_FORMAT
            || selected.primary != publication_key(update.publication_id)
            || update.originating_request_id.is_nil()
        {
            return Err(Error::IntegrityFailed);
        }
        if let Some(native) = &update.native_settlement {
            native.validate(&update)?;
        }
        (
            OtherKind::Update {
                originating_request: update.originating_request_id,
                native_settlement: update.native_settlement.is_some(),
            },
            update.publication_id,
            update.project_id,
            update.binding_digest,
            update.inputs_digest,
            Some(update.originating_request_id),
        )
    } else if selected
        .primary
        .starts_with(&format!("{NAMESPACE}metadata."))
    {
        let metadata: project_metadata::ProjectMetadataRecord =
            serde_json::from_value(value.clone())?;
        if metadata.format != INDEXED_RECORD_FORMAT
            || selected.primary != project_metadata::key(metadata.publication_id)
        {
            return Err(Error::IntegrityFailed);
        }
        (
            OtherKind::ProjectMetadata,
            metadata.publication_id,
            metadata.project_id,
            metadata.binding_digest,
            metadata.inputs_digest,
            None,
        )
    } else {
        return Err(Error::InvalidInput);
    };
    if publication.is_nil()
        || project.is_nil()
        || !hash(&expected)
        || !hash(&inputs)
        || selected.command != selected.primary
        || selected.result.revision != 1
        || selected.result.duplicate
    {
        return Err(Error::IntegrityFailed);
    }
    original_companion::charge_original(c, &selected.primary, &selected.command, charge)?;
    let parent = inventory::authenticated_command_projection_bounded_in(
        c,
        &selected.primary,
        &selected.command,
        METADATA_BYTES,
    )?
    .ok_or(Error::IntegrityFailed)?;
    if parent.projection != value
        || parent.result != selected.result
        || parent.ownership != protected(project).ownership
    {
        return Err(Error::IntegrityFailed);
    }
    original_companion::authenticate_primary(
        c,
        key,
        &selected.primary,
        &selected.command,
        &Projection {
            revision: 1,
            value: parent.projection,
        },
        charge,
    )?;
    let (graph, _) = graph(
        c,
        key,
        &GraphSource {
            name: &selected.primary,
            command: &selected.command,
            result: &parent.result,
            publication,
            project,
            originating_request: origin,
            binding_digest: &expected,
            additional_events: 0,
        },
        charge,
    )?;
    let result = OtherPublication {
        kind,
        inputs_digest: inputs,
        graph,
    };
    result.validate()?;
    charge(0)?;
    Ok(result)
}

fn child_coordinate(
    selected: &commit_engine::execution_receipts::census_range::surfaces::AdapterOriginal,
) -> Result<(Uuid, usize)> {
    let (id, ordinal) = selected
        .command
        .strip_prefix("ordinary-record:")
        .and_then(|s| s.split_once(':'))
        .ok_or(Error::IntegrityFailed)?;
    let publication = Uuid::parse_str(id).map_err(|_| Error::IntegrityFailed)?;
    let ordinal = ordinal
        .parse::<usize>()
        .map_err(|_| Error::IntegrityFailed)?;
    if publication.is_nil()
        || ordinal >= MAX_PUBLICATION_RECORDS
        || selected.command != format!("ordinary-record:{publication}:{ordinal}")
    {
        return Err(Error::IntegrityFailed);
    }
    Ok((publication, ordinal))
}
fn selected_child(
    selected: &commit_engine::execution_receipts::census_range::surfaces::AdapterOriginal,
    expected: &ChildFact,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    if selected.projection_json.len() > METADATA_BYTES {
        return Err(Error::InvalidInput);
    }
    charge(selected.projection_json.len())?;
    let value: Value = serde_json::from_str(&selected.projection_json)?;
    if expected.command_digest != digest(&selected.command)?
        || expected.key_digest != digest(&selected.primary)?
        || expected.projection_digest != digest(&value)?
        || expected.revision != selected.result.revision
        || selected.result.duplicate
        || selected.result.first_sequence.is_some()
        || selected.result.last_sequence.is_some()
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
/// Reverse classification for update/metadata children. Missing or ambiguous
/// parent originals never become proof of an unused publication identity.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::ordinary_archive) struct OtherChild {
    parent: OtherPublication,
    ordinal: u64,
}
impl OtherChild {
    pub(in crate::ordinary_archive) fn validate(&self) -> Result<()> {
        self.parent.validate()?;
        if self.ordinal >= self.parent.graph.children.len() as u64 {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
}
pub(in crate::ordinary_archive) fn other_child(
    c: &Connection,
    key: &[u8; 32],
    selected: &commit_engine::execution_receipts::census_range::surfaces::AdapterOriginal,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Option<OtherChild>> {
    let (publication, ordinal) = child_coordinate(selected)?;
    let mut name = None;
    // Two exact canonical original identities, never a namespace scan or a
    // negative occupancy claim. An unknown migration parent remains Pending.
    for candidate in [
        publication_key(publication),
        project_metadata::key(publication),
    ] {
        charge(512)?;
        if c.query_row(
            "SELECT EXISTS(SELECT 1 FROM commands WHERE command_id=?1)",
            [&candidate],
            |r| r.get::<_, bool>(0),
        )? {
            if name.replace(candidate).is_some() {
                return Err(Error::IntegrityFailed);
            }
        }
    }
    let Some(name) = name else {
        return Ok(None);
    };
    original_companion::charge_original(c, &name, &name, charge)?;
    let parent =
        inventory::authenticated_command_projection_bounded_in(c, &name, &name, METADATA_BYTES)?
            .ok_or(Error::IntegrityFailed)?;
    charge(METADATA_BYTES)?;
    let parent = other_parent(
        c,
        key,
        &commit_engine::execution_receipts::census_range::surfaces::AdapterOriginal {
            primary: name.clone(),
            command: name,
            projection_json: serde_json::to_string(&parent.projection)?,
            result: parent.result,
            concerns_archive: true,
        },
        charge,
    )?;
    let expected = parent
        .graph
        .children
        .get(ordinal)
        .ok_or(Error::IntegrityFailed)?;
    selected_child(selected, expected, charge)?;
    let result = OtherChild {
        parent,
        ordinal: ordinal as u64,
    };
    result.validate()?;
    charge(0)?;
    Ok(Some(result))
}
