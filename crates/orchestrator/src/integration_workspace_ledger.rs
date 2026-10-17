use super::*;

pub(super) fn validate_command(c: &BeginIntegrationWorkspace) -> Result<()> {
    if [
        c.command_id,
        c.candidate_id,
        c.selection.expected_project_id,
        c.selection.expected_team_id,
    ]
    .iter()
    .any(Uuid::is_nil)
        || c.expected_candidate_revision != 1
        || c.expected_project_revision == 0
        || c.expected_team_revision == 0
        || c.selection.expected_selection_revision == 0
        || !valid_hash(&c.expected_merge_digest)
    {
        return Err(integrity());
    }
    Ok(())
}
fn valid_hash(h: &str) -> bool {
    h.len() == 64
        && h.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(super) fn immutable_digest(r: &IntegrationWorkspaceRecord) -> Result<String> {
    hash(&(
        &r.workspace_id,
        &r.command,
        &r.requested_by,
        &r.source_candidate,
        &r.source_receipt,
        &r.source_scopes,
        &r.destination_volume,
        &r.volume_size_mib,
        &r.policy,
        &r.lifecycle_operation_id,
    ))
}
pub(super) fn validate_journal(j: &Journal) -> Result<()> {
    bounded(j)?;
    let r = &j.record;
    validate_command(&r.command)?;
    let phases = [
        IntegrationPreparationPhase::Intent,
        IntegrationPreparationPhase::SourceAuthenticated,
        IntegrationPreparationPhase::PreparationEntering,
        IntegrationPreparationPhase::PreparedEvidence,
        IntegrationPreparationPhase::Prepared,
    ];
    if r.revision == 0
        || r.revision > MAX_JOURNAL_REVISION
        || j.inventory_version.is_some_and(|v| v != 1)
    {
        return Err(integrity());
    }
    if phases[(r.revision - 1) as usize] != r.phase
        || j.owner_nonce.is_nil()
        || j.immutable_digest != immutable_digest(r)?
        || r.workspace_id
            != workspace_id(
                r.command.selection.expected_project_id,
                r.command.candidate_id,
            )
        || r.requested_by.core_instance.is_nil()
        || r.requested_by.core_generation == 0
        || r.source_candidate.revision != 1
        || r.source_candidate.candidate_id != r.command.candidate_id
        || r.source_candidate.merge_digest != r.command.expected_merge_digest
        || r.source_candidate.candidate.is_none()
        || r.source_candidate.conflict_count != 0
        || r.source_candidate.outcome != integration_candidate::IntegrationCandidateOutcome::Clean
        || value(&r.source_candidate.request.selection)? != value(&r.command.selection)?
        || r.execution_available
        || r.source_candidate.execution_available
        || r.destination_volume.volume_id.is_nil()
        || r.destination_volume.phase != MountPhase::ObservedMounted
        || r.destination_volume.execution_eligible
        || !(128..=1_048_576).contains(&r.volume_size_mib)
        || r.policy.minimum_available_reserve_bytes != MIN_FREE_RESERVE
        || r.policy.max_charged_bytes == 0
        || r.policy.max_charged_bytes > DEFAULT_CHARGE_CAP
        || r.policy
            .max_charged_bytes
            .checked_add(MIN_FREE_RESERVE)
            .is_none_or(|n| n > r.volume_size_mib.saturating_mul(1024 * 1024))
        || (r.revision >= 4) != r.observation.is_some()
        || (r.revision == 5) != r.lifecycle_settlement.is_some()
        || r.lifecycle_operation_id
            != workspace_lifecycle::service_operation_id(
                &LifecycleTarget::Workspace {
                    workspace_id: r.workspace_id,
                },
                LifecycleKind::Prepare,
                &effect_command(r.workspace_id),
            )?
    {
        return Err(integrity());
    }
    if let Some(o) = &r.observation {
        let candidate = r
            .source_candidate
            .candidate
            .as_ref()
            .ok_or_else(integrity)?;
        if o.execution_available
            || &o.candidate != candidate
            || o.merge_digest != r.source_candidate.merge_digest
            || o.repository.snapshot_id != candidate.content_digest
            || o.repository.source_head.is_some()
            || o.repository.root
                != r.destination_volume
                    .mount_path
                    .as_ref()
                    .ok_or_else(integrity)?
                    .join(format!("integration-{}", r.workspace_id))
            || o.parent_identity.device == 0
            || o.parent_identity.inode == 0
            || o.root_identity.device != o.parent_identity.device
            || o.root_identity.inode == 0
            || o.root_identity.inode == o.parent_identity.inode
            || o.charged_bytes > r.policy.max_charged_bytes
            || o.estimated_charged_bytes > r.policy.max_charged_bytes
            || o.worktree_files != candidate.file_count
            || o.directory_count == 0
            || o.file_count < o.worktree_files
        {
            return Err(integrity());
        }
    }
    if let Some(s) = &r.lifecycle_settlement {
        if s.operation_id != r.lifecycle_operation_id
            || s.kind != LifecycleKind::Prepare
            || s.phase != LifecyclePhase::Settled
            || s.requires_quiescence
            || s.observation_only
            || s.target
                != (LifecycleTarget::Workspace {
                    workspace_id: r.workspace_id,
                })
            || s.core_instance != r.requested_by.core_instance
            || s.core_generation != r.requested_by.core_generation
            || s.evidence_digest.as_deref()
                != Some(hash(r.observation.as_ref().ok_or_else(integrity)?)?.as_str())
        {
            return Err(integrity());
        }
    }
    Ok(())
}
pub(super) fn read_journal(store: &Store, id: Uuid) -> Result<Option<(Journal, CheckSource)>> {
    #[cfg(test)]
    hooks::journal_read();
    if id.is_nil() {
        return Err(integrity());
    }
    let originals = store
        .read_native_integration_workspace_originals(id)
        .map_err(persistence)?;
    let p = load_projection(store, &journal_key(id))?;
    let commands = store
        .command_ids_with_prefix(&journal_prefix(id), 6)
        .map_err(persistence)?;
    let events = store
        .replay(&journal_domain(id), 0, 6)
        .map_err(persistence)?;
    let Some(p) = p else {
        if !commands.is_empty() || !events.is_empty() || originals.iter().any(Option::is_some) {
            return Err(integrity());
        }
        return Ok(None);
    };
    bounded(&p.value)?;
    if p.revision == 0
        || p.revision > MAX_JOURNAL_REVISION
        || commands
            != (1..=p.revision)
                .map(|r| journal_command(id, r))
                .collect::<Vec<_>>()
        || events.len() != p.revision as usize
        || originals[p.revision as usize..].iter().any(Option::is_some)
    {
        return Err(integrity());
    }
    let mut original = None;
    let mut observation = None;
    let mut last = None;
    for revision in 1..=p.revision {
        let e = originals[(revision - 1) as usize]
            .as_ref()
            .ok_or_else(integrity)?;
        bounded(&e.projection)?;
        let j: Journal = serde_json::from_value(e.projection.clone()).map_err(persistence)?;
        validate_journal(&j)?;
        if let Some(settlement) = &j.record.lifecycle_settlement {
            let sequence = authenticate_settlement(store, settlement)?;
            if sequence <= events.get(3).ok_or_else(integrity)?.sequence
                || sequence >= events.get(4).ok_or_else(integrity)?.sequence
            {
                return Err(integrity());
            }
        }
        if j.record.workspace_id != id
            || j.record.revision != revision
            || e.result.revision != revision
            || e.result.duplicate
            || e.events.len() != if revision == 1 { 2 } else { 1 }
            || e.events[0] != events[(revision - 1) as usize]
            || e.events[0].project_id != journal_domain(id)
            || e.events[0].kind != "integrationWorkspaceProgress"
            || e.events[0].payload != e.projection
            || original
                .as_ref()
                .is_some_and(|v| v != &(j.owner_nonce, j.immutable_digest.clone()))
        {
            return Err(integrity());
        }
        original = Some((j.owner_nonce, j.immutable_digest.clone()));
        if let Some(o) = &j.record.observation {
            let v = value(o)?;
            if observation.as_ref().is_some_and(|old| old != &v) {
                return Err(integrity());
            }
            observation = Some(v);
        }
        if revision == 1 {
            let project = j.record.command.selection.expected_project_id;
            let source = integration_candidate::authenticated_preparation_source(
                store,
                project,
                j.record.command.candidate_id,
            )?;
            if value(&source.record)? != value(&j.record.source_candidate)?
                || source.source != j.record.source_receipt
                || source.source.event_sequence >= events[0].sequence
                || integration_candidate::preparation_source_scopes(store, &source.record)?
                    != j.record.source_scopes
            {
                return Err(integrity());
            }
            let expected = CandidateBinding {
                revision: 1,
                project_id: project,
                candidate_id: j.record.command.candidate_id,
                command_id: j.record.command.command_id,
                workspace_id: id,
            };
            if e.events[1].project_id != binding_domain(project, expected.candidate_id)
                || e.events[1].kind != "integrationWorkspaceBound"
                || e.events[1].payload != value(&expected)?
            {
                return Err(integrity());
            }
        }
        if revision == p.revision {
            if p.value != e.projection {
                return Err(integrity());
            }
            let event = &e.events[0];
            last = Some((
                j,
                CheckSource {
                    command_id: journal_command(id, revision),
                    event_id: event.id.clone(),
                    event_sequence: event.sequence,
                    revision,
                },
            ));
        }
    }
    Ok(last)
}
// This private result cannot outlive its caller's held dispatch guard. It
// carries only the history already authenticated while checking the companion;
// no current authority or physical observation is retained across calls.
pub(super) struct BindingReadPass<'gate, 'store> {
    gate: &'gate codeswitch_storage::DispatchGuard<'store>,
    binding: CandidateBinding,
    history: (Journal, CheckSource),
}
impl BindingReadPass<'_, '_> {
    pub(super) fn binding(&self) -> &CandidateBinding {
        &self.binding
    }
    pub(super) fn history(&self) -> &(Journal, CheckSource) {
        &self.history
    }
    pub(super) fn validate_guard(
        &self,
        store: &Store,
        gate: &codeswitch_storage::DispatchGuard<'_>,
    ) -> Result<()> {
        store.validate_dispatch_guard(gate).map_err(persistence)?;
        if !std::ptr::eq(self.gate, gate) {
            return Err(integrity());
        }
        Ok(())
    }
    pub(super) fn into_history(
        self,
        project: Uuid,
        candidate: Uuid,
        workspace: Uuid,
    ) -> Result<(Journal, CheckSource)> {
        if self.binding.project_id != project
            || self.binding.candidate_id != candidate
            || self.binding.workspace_id != workspace
        {
            return Err(integrity());
        }
        Ok(self.history)
    }
}
pub(super) fn read_binding_with_journal<'gate, 'store>(
    store: &Store,
    gate: &'gate codeswitch_storage::DispatchGuard<'store>,
    project: Uuid,
    candidate: Uuid,
) -> Result<Option<BindingReadPass<'gate, 'store>>> {
    store.validate_dispatch_guard(gate).map_err(persistence)?;
    Ok(
        read_binding_history(store, project, candidate)?.map(|(binding, history)| {
            BindingReadPass {
                gate,
                binding,
                history,
            }
        }),
    )
}
pub(super) fn read_binding(
    store: &Store,
    project: Uuid,
    candidate: Uuid,
) -> Result<Option<CandidateBinding>> {
    Ok(read_binding_history(store, project, candidate)?.map(|(binding, _)| binding))
}
fn read_binding_history(
    store: &Store,
    project: Uuid,
    candidate: Uuid,
) -> Result<Option<(CandidateBinding, (Journal, CheckSource))>> {
    let p = load_projection(store, &binding_key(project, candidate))?;
    let events = store
        .replay(&binding_domain(project, candidate), 0, 2)
        .map_err(persistence)?;
    let Some(p) = p else {
        if !events.is_empty() || read_journal(store, workspace_id(project, candidate))?.is_some() {
            return Err(integrity());
        }
        return Ok(None);
    };
    bounded(&p.value)?;
    if p.revision != 1 || events.len() != 1 {
        return Err(integrity());
    }
    let b: CandidateBinding = serde_json::from_value(p.value.clone()).map_err(persistence)?;
    if b.revision != 1
        || b.project_id != project
        || b.candidate_id != candidate
        || b.command_id.is_nil()
        || b.workspace_id != workspace_id(project, candidate)
    {
        return Err(integrity());
    }
    let history = read_journal(store, b.workspace_id)?.ok_or_else(integrity)?;
    let j = &history.0;
    let e = store
        .read_native_integration_workspace_original(b.workspace_id, 1)
        .map_err(persistence)?
        .ok_or_else(integrity)?;
    if j.record.command.candidate_id != candidate
        || j.record.command.command_id != b.command_id
        || j.record.command.selection.expected_project_id != project
        || e.events[1] != events[0]
        || e.events[1].payload != p.value
    {
        return Err(integrity());
    }
    Ok(Some((b, history)))
}
pub(super) fn value(v: &impl Serialize) -> Result<serde_json::Value> {
    bounded(v)?;
    serde_json::to_value(v).map_err(persistence)
}
pub(super) fn hash(v: &impl Serialize) -> Result<String> {
    bounded(v)?;
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&value(v)?).map_err(persistence)?)
    ))
}
fn bounded(v: &impl Serialize) -> Result<()> {
    struct Limit(usize);
    impl std::io::Write for Limit {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            if b.len() > self.0 {
                return Err(std::io::Error::other("Integration record bound"));
            }
            self.0 -= b.len();
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Limit(MAX_RECORD_BYTES), v).map_err(|_| integrity())
}
pub(super) fn workspace_id(project: Uuid, candidate: Uuid) -> Uuid {
    let bytes = Sha256::digest(format!(
        "CodeSwitchOS/integration-workspace/v1/{project}/{candidate}"
    ));
    let mut id = [0; 16];
    id.copy_from_slice(&bytes[..16]);
    Uuid::from_bytes(id)
}
pub(super) fn journal_key(id: Uuid) -> String {
    format!("integration.workspace.v1.{id}")
}
pub(super) fn journal_domain(id: Uuid) -> String {
    format!("integration-workspace:{id}")
}
pub(super) fn journal_prefix(id: Uuid) -> String {
    format!("integration-workspace:{id}:")
}
pub(super) fn journal_command(id: Uuid, revision: u64) -> String {
    format!("{}{revision}", journal_prefix(id))
}
pub(super) fn effect_command(id: Uuid) -> String {
    format!("integration-prepare-{id}")
}
pub(super) fn binding_key(project: Uuid, candidate: Uuid) -> String {
    format!("integration.workspace.candidate.v1.{project}.{candidate}")
}
pub(super) fn binding_domain(project: Uuid, candidate: Uuid) -> String {
    format!("integration-workspace-candidate:{project}:{candidate}")
}
fn load_projection(store: &Store, key: &str) -> Result<Option<codeswitch_storage::Projection>> {
    #[cfg(test)]
    if let Some((expected, value)) = hooks::PROJECTION.with(|v| v.borrow().clone()) {
        if key == expected {
            return Ok(value);
        }
    }
    store.load_projection(key).map_err(persistence)
}
pub(super) fn current_core(store: &Store, core: &CoreSession) -> Result<()> {
    let s = ExecutionAuthority::new(store).snapshot()?;
    if s.core_instance != Some(core.instance()) || s.core_generation != core.generation() {
        return Err(unavailable("Integration reader core changed"));
    }
    Ok(())
}
pub(super) fn integrity() -> Error {
    unavailable("Integration workspace evidence or retained binding is inconsistent")
}
pub(super) fn unavailable(message: &str) -> Error {
    Error::InvalidState(message.into())
}

// Called only after current_binding has reauthenticated the original candidate.
// Direct frozen-record bytes are owned; logical dependencies imply no transitive
// archive reachability, physical verification, or release permission.
pub(super) fn journal_inventory(j: &Journal) -> Result<CommitInventory> {
    let r = &j.record;
    let project = r.command.selection.expected_project_id;
    let candidate = r.command.candidate_id;
    if r.source_candidate.request.selection.expected_project_id != project
        || r.source_candidate.candidate_id != candidate
    {
        return Err(integrity());
    }
    let candidate_key = format!("integration.candidate.v1.{project}.{candidate}");
    let mut logical = std::collections::BTreeSet::from([
        candidate_key.clone(),
        journal_key(r.workspace_id),
        format!(
            "workspace.storage.volume.v1:{}",
            r.destination_volume.volume_id
        ),
    ]);
    for input in &r.source_candidate.inputs.artifacts {
        logical.insert(format!(
            "workspace.managed.repository.v1:{}",
            input.workspace_id
        ));
    }
    let mut owner = InventoryAttribution::project(project.to_string());
    owner
        .resources
        .push(InventoryResource::blob(&r.source_candidate.frozen_record));
    owner
        .resources
        .extend(logical.into_iter().map(|identity| InventoryResource {
            kind: InventoryResourceKind::ManagedResource,
            identity,
            bytes: None,
        }));
    let bound = InventoryAttribution {
        ownership: owner.ownership.clone(),
        resources: std::collections::BTreeSet::from([candidate_key, journal_key(r.workspace_id)])
            .into_iter()
            .map(|identity| InventoryResource {
                kind: InventoryResourceKind::ManagedResource,
                identity,
                bytes: None,
            })
            .collect(),
    };
    Ok(CommitInventory {
        primary: owner.clone(),
        command: owner.clone(),
        events: if r.revision == 1 {
            vec![owner, bound.clone()]
        } else {
            vec![owner]
        },
        companions: if r.revision == 1 {
            [(binding_key(project, candidate), bound)].into()
        } else {
            Default::default()
        },
    })
}
