use super::*;
use codeswitch_storage::{CommitInventory, InventoryResource};

// Every saved head, immutable command and event contains the complete registry.
// Retain references to all versions, including disabled and rolled-back skills.
// Resource identity describes encrypted blob reachability, never deletion authority.
fn inventory(h: &Head) -> Result<CommitInventory> {
    let mut resources = BTreeMap::new();
    for version in h.versions.values() {
        let resource = InventoryResource::blob(&version.blob);
        if resources
            .insert(resource.identity.clone(), resource.clone())
            .is_some_and(|prior| prior != resource)
        {
            return Err(invalid());
        }
    }
    let mut inventory = CommitInventory::project(&h.project_id.to_string(), 1);
    inventory.primary.resources = resources.into_values().collect();
    inventory.command.resources = inventory.primary.resources.clone();
    inventory.events[0].resources = inventory.primary.resources.clone();
    Ok(inventory)
}
fn key(p: Uuid) -> String {
    format!("skill-registry:{p}")
}
fn domain(p: Uuid) -> String {
    format!("skill-registry:{p}")
}
fn prefix(p: Uuid) -> String {
    format!("skill-registry:{p}:")
}
fn command_key(p: Uuid, c: Uuid) -> String {
    format!("{}{c}", prefix(p))
}
pub(super) fn validate_mutation(m: &SkillMutation) -> Result<()> {
    let s = m.scope();
    bundle::validate_ref(m.reference())?;
    if m.id().is_nil()
        || s.expected_project_id.is_nil()
        || s.expected_project_revision == 0
        || s.expected_project_revision > MAX_REV
        || m.expected() >= MAX_REV
    {
        return Err(invalid());
    }
    match m {
        SkillMutation::Import(r) => {
            if r.preview_id.is_nil() || !digest(&r.input_hash) {
                return Err(invalid());
            }
        }
        SkillMutation::ScopeApproval(r) => {
            if !digest(&r.inspection_digest) {
                return Err(invalid());
            }
        }
    }
    Ok(())
}
pub(super) fn validate_head(h: &Head) -> Result<()> {
    validate_mutation(&h.mutation)?;
    if serde_json::to_vec(h).map_err(persist)?.len() > HEAD_BYTES {
        return Err(limit());
    }
    if h.project_id != h.mutation.scope().expected_project_id
        || h.revision != h.mutation.expected().checked_add(1).ok_or_else(invalid)?
        || h.revision > MAX_REV
        || h.core_instance.is_nil()
        || h.core_generation == 0
        || h.versions.len() > VERSIONS
        || h.approvals.len() > VERSIONS * 4
    {
        return Err(invalid());
    }
    for (hash, r) in &h.versions {
        bundle::validate_ref(&r.reference)?;
        bundle::validate_sidecar(&r.sidecar)?;
        if *hash != r.reference.bundle_hash
            || r.reference.namespace != r.sidecar.namespace
            || r.reference.name != r.sidecar.name
            || r.reference.version != r.sidecar.version
            || !digest(&r.blob.hash)
            || r.blob.size == 0
            || r.blob.size > bundle::PORTABLE_MAX as u64
            || r.file_count == 0
            || r.file_count > bundle::FILES_MAX
            || r.raw_bytes > bundle::RAW_MAX
            || r.import_command.is_nil()
            || r.import_revision == 0
            || r.import_revision > h.revision
            || !r.classes.contains(&SkillFileClass::Instruction)
        {
            return Err(invalid());
        }
    }
    for (key, a) in &h.approvals {
        exact(h, &a.reference)?;
        if *key != approval_key(&a.reference, &a.target)?
            || !digest(&a.inspection_digest)
            || a.generation == 0
            || a.generation > h.revision
            || a.command_id.is_nil()
            || a.core_instance.is_nil()
            || a.core_generation == 0
            || a.effective_enabled
            || a.execution_available
        {
            return Err(invalid());
        }
    }
    let r = exact(h, h.mutation.reference())?;
    match &h.mutation {
        SkillMutation::Import(m) => {
            if r.import_revision == h.revision && r.import_command != m.command_id {
                return Err(invalid());
            }
        }
        SkillMutation::ScopeApproval(m) => {
            let a = h
                .approvals
                .get(&approval_key(&m.reference, &m.target)?)
                .ok_or_else(invalid)?;
            if a.reference != m.reference
                || a.target != m.target
                || a.inspection_digest != m.inspection_digest
                || a.desired_enabled != m.desired_enabled
                || a.command_id != m.command_id
                || a.core_instance != h.core_instance
                || a.core_generation != h.core_generation
            {
                return Err(invalid());
            }
        }
    }
    Ok(())
}
pub(super) fn read_head(store: &Store, project: Uuid) -> Result<Option<Saved>> {
    let p = store.load_projection(&key(project)).map_err(persist)?;
    #[cfg(test)]
    let p = tests::projection_read(store, project, p)?;
    let latest = store.latest_command_id(&key(project)).map_err(persist)?;
    let Some(p) = p else {
        if latest.is_some()
            || !store
                .command_ids_with_prefix(&prefix(project), 1)
                .map_err(persist)?
                .is_empty()
            || !store
                .replay(&domain(project), 0, 1)
                .map_err(persist)?
                .is_empty()
        {
            return Err(invalid());
        }
        return Ok(None);
    };
    let h: Head = serde_json::from_value(p.value.clone()).map_err(|_| invalid())?;
    validate_head(&h)?;
    if h.project_id != project
        || p.revision != h.revision
        || latest.as_deref() != Some(command_key(project, h.mutation.id()).as_str())
    {
        return Err(invalid());
    }
    let s = read_receipt(store, project, h.mutation.id())?.ok_or_else(invalid)?;
    if json(&s.head)? != p.value
        || !store
            .replay(&domain(project), s.source.event_sequence, 1)
            .map_err(persist)?
            .is_empty()
    {
        return Err(invalid());
    }
    Ok(Some(s))
}
pub(super) fn read_receipt(store: &Store, project: Uuid, id: Uuid) -> Result<Option<Saved>> {
    if project.is_nil() || id.is_nil() {
        return Err(invalid());
    }
    #[cfg(test)]
    if tests::receipt_unavailable(id) {
        return Ok(None);
    }
    let cmd = command_key(project, id);
    let Some(e) = store
        .load_command_evidence(&key(project), &cmd)
        .map_err(persist)?
    else {
        return Ok(None);
    };
    let h: Head = serde_json::from_value(e.projection.clone()).map_err(|_| invalid())?;
    validate_head(&h)?;
    let event = e.events.first().ok_or_else(invalid)?;
    if h.project_id != project
        || h.mutation.id() != id
        || e.result.revision != h.revision
        || e.result.duplicate
        || e.events.len() != 1
        || event.project_id != domain(project)
        || event.kind != "skillRegistryChanged"
        || event.payload != e.projection
        || event.sequence == 0
        || Uuid::parse_str(&event.id).is_err()
    {
        return Err(invalid());
    }
    Ok(Some(Saved {
        source: SkillSource {
            command_id: cmd,
            event_id: event.id.clone(),
            event_sequence: event.sequence,
            revision: h.revision,
        },
        head: h,
    }))
}
pub(super) fn version_receipt(store: &Store, h: &Head, r: &StoredVersion) -> Result<Saved> {
    let s = read_receipt(store, h.project_id, r.import_command)?.ok_or_else(invalid)?;
    if s.head.revision != r.import_revision
        || s.head.revision > h.revision
        || s.head.versions.get(&r.reference.bundle_hash) != Some(r)
        || !matches!(&s.head.mutation,SkillMutation::Import(m) if m.reference==r.reference)
    {
        return Err(invalid());
    }
    Ok(s)
}
pub(super) fn approval_receipt(store: &Store, h: &Head, a: &SkillApproval) -> Result<Saved> {
    let s = read_receipt(store, h.project_id, a.command_id)?.ok_or_else(invalid)?;
    if s.head.revision > h.revision
        || s.head
            .approvals
            .get(&approval_key(&a.reference, &a.target)?)
            != Some(a)
        || !matches!(&s.head.mutation,SkillMutation::ScopeApproval(m) if m.reference==a.reference&&m.target==a.target&&m.inspection_digest==a.inspection_digest&&m.desired_enabled==a.desired_enabled)
    {
        return Err(invalid());
    }
    Ok(s)
}
pub(super) fn receipt(s: &Saved, duplicate: bool) -> SkillReceipt {
    SkillReceipt {
        project_id: s.head.project_id,
        command_id: s.head.mutation.id(),
        registry_revision: s.head.revision,
        mutation: s.head.mutation.clone(),
        source: s.source.clone(),
        core_instance: s.head.core_instance,
        core_generation: s.head.core_generation,
        duplicate,
        effective_enabled: false,
        execution_available: false,
    }
}
pub(super) fn duplicate(
    store: &Store,
    prior: Option<&Saved>,
    m: &SkillMutation,
) -> Result<Option<SkillReceipt>> {
    let Some(s) = read_receipt(store, m.scope().expected_project_id, m.id())? else {
        return Ok(None);
    };
    if s.head.mutation != *m
        || prior.is_none_or(|h| {
            h.head.revision < s.head.revision || h.source.event_sequence < s.source.event_sequence
        })
    {
        return Err(invalid());
    }
    Ok(Some(receipt(&s, true)))
}
pub(super) fn check_revision(prior: Option<&Saved>, expected: u64) -> Result<()> {
    let actual = prior.map_or(0, |s| s.head.revision);
    if actual != expected {
        return Err(Error::StaleRevision { expected, actual });
    }
    if actual >= MAX_REV {
        return Err(limit());
    }
    Ok(())
}
pub(super) fn next_head(
    prior: Option<Saved>,
    mutation: SkillMutation,
    session: &CoreSession,
) -> Result<Head> {
    let (versions, approvals) = prior.map_or_else(
        || (BTreeMap::new(), BTreeMap::new()),
        |s| (s.head.versions, s.head.approvals),
    );
    Ok(Head {
        project_id: mutation.scope().expected_project_id,
        revision: mutation.expected().checked_add(1).ok_or_else(limit)?,
        versions,
        approvals,
        mutation,
        core_instance: session.instance(),
        core_generation: session.generation(),
    })
}
pub(super) fn commit(
    store: &Store,
    gate: &DispatchGuard<'_>,
    h: &Head,
    guards: &[ProjectionGuard],
) -> Result<SkillReceipt> {
    validate_head(h)?;
    let value = json(h)?;
    let inventory = inventory(h)?;
    #[cfg(test)]
    tests::before_commit()?;
    store
        .commit_with_inventory_with_dispatch(
            gate,
            &key(h.project_id),
            h.mutation.expected(),
            &command_key(h.project_id, h.mutation.id()),
            &value,
            &[NewEvent::new(
                domain(h.project_id),
                "skillRegistryChanged",
                value.clone(),
            )],
            &[],
            guards,
            &inventory,
        )
        .map_err(persist)?;
    #[cfg(test)]
    tests::after_commit()?;
    Ok(receipt(
        &read_receipt(store, h.project_id, h.mutation.id())?.ok_or_else(invalid)?,
        false,
    ))
}
