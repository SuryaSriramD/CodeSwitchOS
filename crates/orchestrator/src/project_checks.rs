//! Immutable project-approved definitions. This module never runs a check and
//! never grants a process, shell, writer, provider or validation capability.
use crate::{
    execution::{self, CoreSession, ExecutionAuthority},
    service::{CoordinatorService, PROJECTION_KEY},
    Actor, Error, Result,
};
use codeswitch_storage::{
    redact_text, CommitInventory, InventoryAttribution, NewEvent, ProjectionGuard,
    ProjectionUpdate, Store,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

#[path = "project_checks_types.rs"]
mod types;
pub use types::*;
#[path = "artifact_check_requests.rs"]
pub mod artifact_requests;

const MAX_CHECKS: usize = 32;
const MAX_VERSIONS: u64 = 64;
const MAX_DEFINITION_BYTES: usize = 8192;
const MAX_RECORD_BYTES: usize = 1024 * 1024;

/// Trusted Rust identity; renderer requests cannot supply this actor.
pub struct ProjectCheckCommand {
    pub actor: Actor,
    pub request: ProjectCheckMutationRequest,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredApproval {
    command_id: Uuid,
    provenance: CheckProvenance,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Head {
    definition_revision: u64,
    definition_hash: String,
    proposal_command_id: Uuid,
    authorization_generation: u64,
    status: CheckStatus,
    approval: Option<StoredApproval>,
    revoked_versions: BTreeSet<u64>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredCatalog {
    revision: u64,
    project_id: Uuid,
    checks: BTreeMap<Uuid, Head>,
    command_id: Uuid,
    request_digest: String,
    operation: CheckOperationKind,
    check_id: Uuid,
    provenance: CheckProvenance,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredDefinition {
    project_id: Uuid,
    check_id: Uuid,
    revision: u64,
    hash: String,
    definition: CheckDefinition,
    proposed_by: CheckProvenance,
    command_id: Uuid,
}
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EventFact {
    project_id: Uuid,
    catalog_revision: u64,
    command_id: Uuid,
    request_digest: String,
    check_id: Uuid,
    definition_revision: u64,
    definition_hash: String,
    authorization_generation: u64,
    status: CheckStatus,
    operation: CheckOperationKind,
    provenance: CheckProvenance,
}

impl CoordinatorService {
    pub fn project_check_catalog(
        &self,
        session: &CoreSession,
        request: &ProjectCheckCatalogRequest,
    ) -> Result<ProjectCheckCatalogView> {
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        selected(
            self,
            session,
            request.expected_project_id,
            request.expected_project_revision,
        )?;
        let saved = read_catalog(&self.store, request.expected_project_id)?;
        let mut checks = Vec::new();
        if let Some((catalog, _)) = &saved {
            for (id, head) in &catalog.checks {
                checks.push(authenticated_item(&self.store, catalog, *id, head)?);
            }
        }
        Ok(ProjectCheckCatalogView {
            project_id: request.expected_project_id,
            project_revision: request.expected_project_revision,
            catalog_revision: saved.as_ref().map_or(0, |(c, _)| c.revision),
            checks,
            limits: CheckCatalogLimits {
                checks: MAX_CHECKS,
                versions_per_check: MAX_VERSIONS,
                history_page: 16,
                definition_bytes: MAX_DEFINITION_BYTES,
            },
            execution_available: false,
        })
    }

    /// Native broker constructs User identity; no actor or scope is deserialized.
    pub fn change_project_check_catalog(
        &self,
        session: &CoreSession,
        request: &ProjectCheckMutationRequest,
    ) -> Result<ProjectCheckReceipt> {
        self.execute_project_check(
            session,
            &ProjectCheckCommand {
                actor: Actor::User,
                request: request.clone(),
            },
        )
    }
    pub fn execute_project_check(
        &self,
        session: &CoreSession,
        command: &ProjectCheckCommand,
    ) -> Result<ProjectCheckReceipt> {
        if !matches!(command.actor, Actor::User) {
            return Err(invalid());
        }
        let request = &command.request;
        validate_request(request)?;
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        let guards = selected(
            self,
            session,
            request.expected_project_id,
            request.expected_project_revision,
        )?;
        let request_digest = digest(request)?;
        if let Some((saved, source)) =
            read_receipt(&self.store, request.expected_project_id, request.command_id)?
        {
            if saved.request_digest != request_digest {
                return Err(invalid());
            }
            return receipt(&saved, source, true);
        }
        // New ownership needs the original project source, not only a mutable
        // selection. Exact old receipts above remain unchanged and unmapped.
        let (_, project_guard) = crate::service::projects::authenticated_current_project(
            &self.store,
            request.expected_project_id,
        )?;
        if project_guard.expected_revision != request.expected_project_revision {
            return Err(invalid());
        }
        let prior = read_catalog(&self.store, request.expected_project_id)?;
        let revision = prior.as_ref().map_or(0, |(c, _)| c.revision);
        if revision != request.expected_catalog_revision {
            return Err(Error::StaleRevision {
                expected: request.expected_catalog_revision,
                actual: revision,
            });
        }
        let mut checks = prior.map_or_else(BTreeMap::new, |(c, _)| c.checks);
        let provenance = CheckProvenance {
            actor: CheckProvenanceActor::User,
            core_instance: session.instance(),
            core_generation: session.generation(),
        };
        let mut updates = vec![];
        let (check_id, operation) = match &request.operation {
            ProjectCheckOperation::Propose {
                check_id,
                expected_definition_revision,
                definition,
            } => {
                let previous = checks.get(check_id);
                if previous.map_or(0, |h| h.definition_revision) != *expected_definition_revision {
                    return Err(invalid());
                }
                if previous.is_none() && checks.len() >= MAX_CHECKS {
                    return Err(limit());
                }
                let next_revision = expected_definition_revision
                    .checked_add(1)
                    .ok_or_else(limit)?;
                if next_revision > MAX_VERSIONS {
                    return Err(limit());
                }
                let hash = definition_hash(
                    request.expected_project_id,
                    *check_id,
                    next_revision,
                    definition,
                )?;
                let stored = StoredDefinition {
                    project_id: request.expected_project_id,
                    check_id: *check_id,
                    revision: next_revision,
                    hash: hash.clone(),
                    definition: definition.clone(),
                    proposed_by: provenance.clone(),
                    command_id: request.command_id,
                };
                updates.push(ProjectionUpdate {
                    key: definition_key(stored.project_id, *check_id, next_revision),
                    expected_revision: 0,
                    value: json(&stored)?,
                });
                let generation = previous.map_or(Ok(1), |h| {
                    h.authorization_generation.checked_add(1).ok_or_else(limit)
                })?;
                let revoked_versions =
                    previous.map_or_else(BTreeSet::new, |h| h.revoked_versions.clone());
                checks.insert(
                    *check_id,
                    Head {
                        definition_revision: next_revision,
                        definition_hash: hash,
                        proposal_command_id: request.command_id,
                        authorization_generation: generation,
                        status: CheckStatus::Draft,
                        approval: None,
                        revoked_versions,
                    },
                );
                (*check_id, CheckOperationKind::Propose)
            }
            ProjectCheckOperation::Approve {
                check_id,
                definition_revision,
                definition_hash,
            }
            | ProjectCheckOperation::Disable {
                check_id,
                definition_revision,
                definition_hash,
            }
            | ProjectCheckOperation::Revoke {
                check_id,
                definition_revision,
                definition_hash,
            } => {
                let head = checks.get_mut(check_id).ok_or_else(invalid)?;
                if head.definition_revision != *definition_revision
                    || head.definition_hash != *definition_hash
                {
                    return Err(invalid());
                }
                let version = read_definition(
                    &self.store,
                    request.expected_project_id,
                    *check_id,
                    *definition_revision,
                )?;
                if version.hash != *definition_hash
                    || version.source.command_id != command_key(head.proposal_command_id)
                {
                    return Err(invalid());
                }
                let operation = match &request.operation {
                    ProjectCheckOperation::Approve { .. } => {
                        if !matches!(head.status, CheckStatus::Draft | CheckStatus::Disabled)
                            || head.revoked_versions.contains(definition_revision)
                        {
                            return Err(invalid());
                        }
                        head.status = CheckStatus::Approved;
                        head.approval = Some(StoredApproval {
                            command_id: request.command_id,
                            provenance: provenance.clone(),
                        });
                        CheckOperationKind::Approve
                    }
                    ProjectCheckOperation::Disable { .. } => {
                        if head.status != CheckStatus::Approved {
                            return Err(invalid());
                        }
                        head.status = CheckStatus::Disabled;
                        head.approval = None;
                        CheckOperationKind::Disable
                    }
                    _ => {
                        if head.status == CheckStatus::Revoked {
                            return Err(invalid());
                        }
                        head.status = CheckStatus::Revoked;
                        head.approval = None;
                        head.revoked_versions.insert(*definition_revision);
                        CheckOperationKind::Revoke
                    }
                };
                head.authorization_generation = head
                    .authorization_generation
                    .checked_add(1)
                    .ok_or_else(limit)?;
                (*check_id, operation)
            }
        };
        let catalog = StoredCatalog {
            revision: revision.checked_add(1).ok_or_else(limit)?,
            project_id: request.expected_project_id,
            checks,
            command_id: request.command_id,
            request_digest,
            operation,
            check_id,
            provenance,
        };
        validate_catalog(&catalog)?;
        let value = json(&catalog)?;
        if serde_json::to_vec(&value).map_err(persist)?.len() > MAX_RECORD_BYTES {
            return Err(limit());
        }
        let event = NewEvent::new(
            event_domain(catalog.project_id),
            "projectCheckCatalogChanged",
            json(&event_fact(&catalog)?)?,
        );
        let mut inventory = CommitInventory::project(&catalog.project_id.to_string(), 1);
        for update in &updates {
            inventory.companions.insert(
                update.key.clone(),
                InventoryAttribution::project(catalog.project_id.to_string()),
            );
        }
        // Immutable definition, catalog head, event and receipt commit together.
        self.store
            .commit_with_inventory_with_dispatch(
                &_gate,
                &catalog_key(catalog.project_id),
                revision,
                &command_key(request.command_id),
                &value,
                &[event],
                &updates,
                &guards,
                &inventory,
            )
            .map_err(persist)?;
        #[cfg(test)]
        tests::after_commit()?;
        let (saved, source) = read_receipt(&self.store, catalog.project_id, request.command_id)?
            .ok_or_else(invalid)?;
        if saved.request_digest != catalog.request_digest {
            return Err(invalid());
        }
        receipt(&saved, source, false)
    }

    /// Historical outcome lookup may address the registered originating project
    /// without changing the current selection or recreating current approval.
    pub fn project_check_receipt(
        &self,
        session: &CoreSession,
        request: &ProjectCheckReceiptRequest,
    ) -> Result<Option<ProjectCheckReceipt>> {
        if request.command_id.is_nil() || request.project_id.is_nil() {
            return Err(invalid());
        }
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        registered(self, session, request.project_id)?;
        read_receipt(&self.store, request.project_id, request.command_id)?
            .map(|(c, s)| receipt(&c, s, true))
            .transpose()
    }
    pub fn project_check_history(
        &self,
        session: &CoreSession,
        request: &ProjectCheckHistoryRequest,
    ) -> Result<ProjectCheckHistoryPage> {
        if request.check_id.is_nil()
            || request.limit == 0
            || request.limit > 16
            || request
                .before_revision
                .is_some_and(|n| n == 0 || n > MAX_VERSIONS + 1)
        {
            return Err(invalid());
        }
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        registered(self, session, request.project_id)?;
        let (catalog, _) = read_catalog(&self.store, request.project_id)?.ok_or_else(invalid)?;
        let head = catalog.checks.get(&request.check_id).ok_or_else(invalid)?;
        let before = request
            .before_revision
            .unwrap_or(head.definition_revision + 1);
        if before > head.definition_revision + 1 {
            return Err(invalid());
        }
        let mut items = vec![];
        let mut cursor = before;
        while cursor > 1 && items.len() < request.limit {
            cursor -= 1;
            items.push(CheckVersionHistoryItem {
                version: read_definition(
                    &self.store,
                    request.project_id,
                    request.check_id,
                    cursor,
                )?,
                revoked: head.revoked_versions.contains(&cursor),
                current: cursor == head.definition_revision,
            });
        }
        Ok(ProjectCheckHistoryPage {
            project_id: request.project_id,
            check_id: request.check_id,
            items,
            next_before_revision: (cursor > 1).then_some(cursor),
            execution_available: false,
        })
    }
}

fn authenticated_item(
    store: &Store,
    catalog: &StoredCatalog,
    id: Uuid,
    head: &Head,
) -> Result<CheckCatalogItem> {
    let version = read_definition(store, catalog.project_id, id, head.definition_revision)?;
    if version.hash != head.definition_hash
        || version.source.command_id != command_key(head.proposal_command_id)
    {
        return Err(invalid());
    }
    let approval = head
        .approval
        .as_ref()
        .map(|a| -> Result<_> {
            let (source_catalog, source) =
                read_receipt(store, catalog.project_id, a.command_id)?.ok_or_else(invalid)?;
            let original = source_catalog.checks.get(&id).ok_or_else(invalid)?;
            if source_catalog.operation != CheckOperationKind::Approve
                || source_catalog.check_id != id
                || source_catalog.provenance != a.provenance
                || original.definition_revision != head.definition_revision
                || original.definition_hash != head.definition_hash
                || original.authorization_generation != head.authorization_generation
            {
                return Err(invalid());
            }
            Ok(CheckApproval {
                definition_revision: head.definition_revision,
                definition_hash: head.definition_hash.clone(),
                authorization_generation: head.authorization_generation,
                approved_by: a.provenance.clone(),
                source,
            })
        })
        .transpose()?;
    Ok(CheckCatalogItem {
        check_id: id,
        status: head.status,
        authorization_generation: head.authorization_generation,
        version,
        approval,
    })
}

fn selected(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
    revision: u64,
) -> Result<Vec<ProjectionGuard>> {
    let mut guards = registered(service, session, project)?;
    let catalog = service.project_catalog(session)?;
    if catalog.selected_project_id != Some(project) || catalog.project_revision != revision {
        return Err(invalid());
    }
    guards.push(ProjectionGuard {
        key: PROJECTION_KEY.into(),
        expected_revision: revision,
    });
    Ok(guards)
}
fn registered(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
) -> Result<Vec<ProjectionGuard>> {
    let core = ExecutionAuthority::new(&service.store).snapshot()?;
    if core.core_instance != Some(session.instance())
        || core.core_generation != session.generation()
    {
        return Err(invalid());
    }
    let catalog = service.project_catalog(session)?;
    if project.is_nil() || !catalog.projects.iter().any(|p| p.id == project.to_string()) {
        return Err(invalid());
    }
    Ok(vec![ProjectionGuard {
        key: execution::KEY.into(),
        expected_revision: core.revision,
    }])
}
fn read_catalog(store: &Store, project: Uuid) -> Result<Option<(StoredCatalog, CheckSource)>> {
    let Some(projection) = store
        .load_projection(&catalog_key(project))
        .map_err(persist)?
    else {
        if !store
            .replay(&event_domain(project), 0, 1)
            .map_err(persist)?
            .is_empty()
            || !store
                .projection_keys_page(
                    &format!("project.check.definition.v1.{project}."),
                    None,
                    None,
                    1,
                )
                .map_err(persist)?
                .keys
                .is_empty()
        {
            return Err(invalid());
        }
        return Ok(None);
    };
    #[cfg(test)]
    let projection = tests::projection_read(store, project, projection)?;
    let catalog: StoredCatalog =
        serde_json::from_value(projection.value.clone()).map_err(|_| invalid())?;
    validate_catalog(&catalog)?;
    let (original, source) =
        read_receipt(store, project, catalog.command_id)?.ok_or_else(invalid)?;
    if projection.revision != catalog.revision
        || json(&original)? != projection.value
        || !store
            .replay(&event_domain(project), source.event_sequence, 1)
            .map_err(persist)?
            .is_empty()
    {
        return Err(invalid());
    }
    Ok(Some((catalog, source)))
}
fn read_receipt(
    store: &Store,
    project: Uuid,
    id: Uuid,
) -> Result<Option<(StoredCatalog, CheckSource)>> {
    let Some(evidence) = store
        .load_command_evidence(&catalog_key(project), &command_key(id))
        .map_err(persist)?
    else {
        return Ok(None);
    };
    let catalog: StoredCatalog =
        serde_json::from_value(evidence.projection).map_err(|_| invalid())?;
    validate_catalog(&catalog)?;
    let expected = json(&event_fact(&catalog)?)?;
    if catalog.project_id != project
        || catalog.command_id != id
        || evidence.result.revision != catalog.revision
        || evidence.result.duplicate
        || evidence.events.len() != 1
        || evidence.events[0].project_id != event_domain(project)
        || evidence.events[0].kind != "projectCheckCatalogChanged"
        || evidence.events[0].payload != expected
    {
        return Err(invalid());
    }
    let event = &evidence.events[0];
    let source = CheckSource {
        command_id: command_key(id),
        event_id: event.id.clone(),
        event_sequence: event.sequence,
        revision: catalog.revision,
    };
    Ok(Some((catalog, source)))
}
fn read_definition(
    store: &Store,
    project: Uuid,
    id: Uuid,
    revision: u64,
) -> Result<CheckDefinitionVersion> {
    let projection = store
        .load_projection(&definition_key(project, id, revision))
        .map_err(persist)?
        .ok_or_else(invalid)?;
    let d: StoredDefinition = serde_json::from_value(projection.value).map_err(|_| invalid())?;
    validate_definition(&d.definition)?;
    if projection.revision != 1
        || d.project_id != project
        || d.check_id != id
        || d.revision != revision
        || d.hash != definition_hash(project, id, revision, &d.definition)?
    {
        return Err(invalid());
    }
    let (catalog, source) = read_receipt(store, project, d.command_id)?.ok_or_else(invalid)?;
    let head = catalog.checks.get(&id).ok_or_else(invalid)?;
    if catalog.operation != CheckOperationKind::Propose
        || catalog.check_id != id
        || catalog.provenance != d.proposed_by
        || head.definition_revision != revision
        || head.definition_hash != d.hash
        || head.proposal_command_id != d.command_id
    {
        return Err(invalid());
    }
    Ok(CheckDefinitionVersion {
        revision,
        hash: d.hash,
        definition: d.definition,
        proposed_by: d.proposed_by,
        source,
    })
}
fn receipt(c: &StoredCatalog, source: CheckSource, duplicate: bool) -> Result<ProjectCheckReceipt> {
    let h = c.checks.get(&c.check_id).ok_or_else(invalid)?;
    Ok(ProjectCheckReceipt {
        command_id: c.command_id,
        project_id: c.project_id,
        check_id: c.check_id,
        catalog_revision: c.revision,
        definition_revision: h.definition_revision,
        definition_hash: h.definition_hash.clone(),
        authorization_generation: h.authorization_generation,
        status: h.status,
        operation: c.operation,
        source,
        duplicate,
        execution_available: false,
    })
}
fn event_fact(c: &StoredCatalog) -> Result<EventFact> {
    let h = c.checks.get(&c.check_id).ok_or_else(invalid)?;
    Ok(EventFact {
        project_id: c.project_id,
        catalog_revision: c.revision,
        command_id: c.command_id,
        request_digest: c.request_digest.clone(),
        check_id: c.check_id,
        definition_revision: h.definition_revision,
        definition_hash: h.definition_hash.clone(),
        authorization_generation: h.authorization_generation,
        status: h.status,
        operation: c.operation,
        provenance: c.provenance.clone(),
    })
}
fn validate_catalog(c: &StoredCatalog) -> Result<()> {
    if c.project_id.is_nil()
        || c.command_id.is_nil()
        || c.revision == 0
        || c.checks.is_empty()
        || c.checks.len() > MAX_CHECKS
        || !hash_valid(&c.request_digest)
        || c.provenance.core_instance.is_nil()
        || c.provenance.core_generation == 0
        || !c.checks.contains_key(&c.check_id)
    {
        return Err(invalid());
    }
    for (id, h) in &c.checks {
        if id.is_nil()
            || h.definition_revision == 0
            || h.definition_revision > MAX_VERSIONS
            || !hash_valid(&h.definition_hash)
            || h.proposal_command_id.is_nil()
            || h.authorization_generation == 0
            || h.authorization_generation > c.revision
            || h.definition_revision > h.authorization_generation
            || h.revoked_versions
                .iter()
                .any(|r| *r == 0 || *r > h.definition_revision)
            || ((h.status == CheckStatus::Approved) != h.approval.is_some())
            || ((h.status == CheckStatus::Revoked)
                != h.revoked_versions.contains(&h.definition_revision))
        {
            return Err(invalid());
        }
        if h.approval.as_ref().is_some_and(|a| {
            a.command_id.is_nil()
                || a.provenance.core_instance.is_nil()
                || a.provenance.core_generation == 0
        }) {
            return Err(invalid());
        }
    }
    let h = &c.checks[&c.check_id];
    if h.status
        != match c.operation {
            CheckOperationKind::Propose => CheckStatus::Draft,
            CheckOperationKind::Approve => CheckStatus::Approved,
            CheckOperationKind::Disable => CheckStatus::Disabled,
            CheckOperationKind::Revoke => CheckStatus::Revoked,
        }
    {
        return Err(invalid());
    }
    Ok(())
}
fn validate_request(r: &ProjectCheckMutationRequest) -> Result<()> {
    if r.command_id.is_nil() || r.expected_project_id.is_nil() {
        return Err(invalid());
    }
    match &r.operation {
        ProjectCheckOperation::Propose {
            check_id,
            expected_definition_revision,
            definition,
        } => {
            if check_id.is_nil() || *expected_definition_revision >= MAX_VERSIONS {
                return Err(limit());
            }
            validate_definition(definition)
        }
        ProjectCheckOperation::Approve {
            check_id,
            definition_revision,
            definition_hash,
        }
        | ProjectCheckOperation::Disable {
            check_id,
            definition_revision,
            definition_hash,
        }
        | ProjectCheckOperation::Revoke {
            check_id,
            definition_revision,
            definition_hash,
        } => {
            if check_id.is_nil()
                || *definition_revision == 0
                || *definition_revision > MAX_VERSIONS
                || !hash_valid(definition_hash)
            {
                return Err(invalid());
            }
            Ok(())
        }
    }
}
fn validate_definition(d: &CheckDefinition) -> Result<()> {
    let text = |s: &str, max: usize| {
        s.len() <= max && !s.chars().any(char::is_control) && redact_text(s) == s
    };
    if d.title.is_empty()
        || d.title.trim() != d.title
        || !text(&d.title, 120)
        || !text(&d.purpose, 2000)
        || d.program.is_empty()
        || d.program.trim() != d.program
        || !text(&d.program, 512)
        || !text(&d.relative_cwd, 512)
        || !(1000..=3_600_000).contains(&d.timeout_ms)
        || d.args.len() > 64
        || d.args.iter().any(|a| !text(a, 1024))
        || d.required_environment_names.len() > 32
        || serde_json::to_vec(d).map_err(persist)?.len() > MAX_DEFINITION_BYTES
    {
        return Err(invalid());
    }
    if d.relative_cwd != "."
        && (d.relative_cwd.is_empty()
            || d.relative_cwd.starts_with('/')
            || d.relative_cwd
                .split('/')
                .any(|p| p.is_empty() || p == "." || p == ".."))
    {
        return Err(invalid());
    }
    let mut names = BTreeSet::new();
    for name in &d.required_environment_names {
        let mut bytes = name.bytes();
        if name.len() > 64
            || !bytes
                .next()
                .is_some_and(|b| b.is_ascii_uppercase() || b == b'_')
            || !bytes.all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            || !names.insert(name)
        {
            return Err(invalid());
        }
    }
    Ok(())
}
fn definition_hash(project: Uuid, id: Uuid, revision: u64, d: &CheckDefinition) -> Result<String> {
    digest(&("project-check-definition-v1", project, id, revision, d))
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persist)?)
    ))
}
fn json(value: &impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(persist)
}
fn hash_valid(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn catalog_key(id: Uuid) -> String {
    format!("project.check.catalog.v1.{id}")
}
fn definition_key(project: Uuid, id: Uuid, revision: u64) -> String {
    format!("project.check.definition.v1.{project}.{id}.{revision:03}")
}
fn command_key(id: Uuid) -> String {
    format!("project-check:{id}")
}
fn event_domain(id: Uuid) -> String {
    format!("project-checks:{id}")
}
fn invalid() -> Error {
    Error::Permission(
        "Project check definition or approval is unavailable; refresh the current project".into(),
    )
}
fn limit() -> Error {
    Error::InvalidInput(
        "Project check catalog limit reached (32 checks, 64 versions per check)".into(),
    )
}
fn persist(e: impl std::fmt::Display) -> Error {
    Error::Persistence(e.to_string())
}

/// Original Integration approvals for the separately admitted local-check owner.
pub(crate) fn integration_check_definition(
    store: &Store,
    project: Uuid,
    pin: &artifact_requests::ApprovedCheckPin,
) -> Result<(
    artifact_requests::RequestedCheckDefinition,
    Vec<ProjectionGuard>,
)> {
    let (catalog, _) = read_catalog(store, project)?.ok_or_else(invalid)?;
    let head = catalog.checks.get(&pin.check_id).ok_or_else(invalid)?;
    if catalog.revision != pin.catalog_revision
        || head.status != CheckStatus::Approved
        || head.definition_revision != pin.definition_revision
        || head.definition_hash != pin.definition_hash
        || head.authorization_generation != pin.authorization_generation
    {
        return Err(invalid());
    }
    let item = authenticated_item(store, &catalog, pin.check_id, head)?;
    let approval = item.approval.ok_or_else(invalid)?;
    if item.version.definition.target != CheckTarget::Integration {
        return Err(invalid());
    }
    Ok((
        artifact_requests::RequestedCheckDefinition {
            definition: item.version.definition,
            proposed_by: item.version.proposed_by,
            proposal_source: item.version.source,
            approved_by: approval.approved_by,
            approval_source: approval.source,
        },
        vec![
            ProjectionGuard {
                key: catalog_key(project),
                expected_revision: catalog.revision,
            },
            ProjectionGuard {
                key: definition_key(project, pin.check_id, pin.definition_revision),
                expected_revision: 1,
            },
        ],
    ))
}
pub(crate) fn integration_check_definition_history(
    store: &Store,
    project: Uuid,
    pin: &artifact_requests::ApprovedCheckPin,
    saved: &artifact_requests::RequestedCheckDefinition,
) -> Result<()> {
    let id = saved
        .approval_source
        .command_id
        .strip_prefix("project-check:")
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(invalid)?;
    let (catalog, source) = read_receipt(store, project, id)?.ok_or_else(invalid)?;
    let head = catalog.checks.get(&pin.check_id).ok_or_else(invalid)?;
    let item = authenticated_item(store, &catalog, pin.check_id, head)?;
    let approval = item.approval.ok_or_else(invalid)?;
    if catalog.operation != CheckOperationKind::Approve
        || catalog.check_id != pin.check_id
        || source != saved.approval_source
        || source.revision > pin.catalog_revision
        || item.version.revision != pin.definition_revision
        || item.version.hash != pin.definition_hash
        || approval.authorization_generation != pin.authorization_generation
        || item.version.definition != saved.definition
        || item.version.proposed_by != saved.proposed_by
        || item.version.source != saved.proposal_source
        || approval.approved_by != saved.approved_by
        || saved.definition.target != CheckTarget::Integration
    {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(test)]
#[path = "project_checks_tests.rs"]
mod tests;
