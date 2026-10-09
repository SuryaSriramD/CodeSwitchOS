//! Inert complete-bundle quarantine and explicit scoped desired state.
//! This trusted Rust boundary never installs, invokes, adapts or enables a skill.
use crate::{
    execution::{self, CoreSession, ExecutionAuthority},
    service::{CoordinatorService, PROJECTION_KEY},
    Error, Result,
};
use codeswitch_storage::{BlobRef, BlobStore, DispatchGuard, NewEvent, ProjectionGuard, Store};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;
#[path = "skills_types.rs"]
mod types;
pub use types::*;
#[path = "skills_bundle.rs"]
mod bundle;
#[path = "skills_conversation.rs"]
mod conversation;
#[cfg(unix)]
#[path = "skills_directory.rs"]
mod directory;
#[path = "skills_inspection.rs"]
mod inspection;
pub use conversation::ConversationSkill;
#[path = "skills_blob_intent.rs"]
mod blob_intent;
#[path = "skills_export_access.rs"]
mod export_access;
pub use export_access::{
    OriginalSkillSave, PreparedSkillExport, SkillSaveFileResult, SkillSaveHistoryCursor,
    SkillSaveHistoryEntry, SkillSaveHistoryPage, SkillSaveHistoryRequest, SkillSavePreparation,
    SkillSaveRequest, SkillSaveStage, SkillSaveStatus,
};
#[path = "skills_ledger.rs"]
mod ledger;
#[cfg(unix)]
pub use directory::{capture_skill_directory, CapturedSkillDirectory, SkillDirectoryClass};
use ledger::*;
const VERSIONS: usize = 128;
const HEAD_BYTES: usize = 3 * 1024 * 1024;
const MAX_REV: u64 = 9_007_199_254_740_991;

/// Original validated bytes, retained by the caller across uncertain commits.
/// No deserialization, native capability or public byte replacement is supplied.
pub struct PreparedSkillImport {
    view: SkillPreview,
    decoded: bundle::DecodedBundle,
    core_instance: Uuid,
    core_generation: u64,
    lifecycle: crate::project_lifecycle::ActiveProjectFence,
}
impl PreparedSkillImport {
    pub fn view(&self) -> SkillPreview {
        self.view.clone()
    }
}
pub struct SkillRegistry<'a> {
    service: &'a CoordinatorService,
}
impl CoordinatorService {
    pub fn skills(&self) -> SkillRegistry<'_> {
        SkillRegistry { service: self }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredVersion {
    reference: SkillVersionRef,
    sidecar: SkillSidecar,
    blob: BlobRef,
    file_count: usize,
    raw_bytes: usize,
    classes: BTreeSet<SkillFileClass>,
    unverified_path_portability: bool,
    import_command: Uuid,
    import_revision: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Head {
    project_id: Uuid,
    revision: u64,
    versions: BTreeMap<String, StoredVersion>,
    approvals: BTreeMap<String, SkillApproval>,
    mutation: SkillMutation,
    core_instance: Uuid,
    core_generation: u64,
}
struct Saved {
    head: Head,
    source: SkillSource,
}
impl SkillMutation {
    fn id(&self) -> Uuid {
        match self {
            Self::Import(r) => r.command_id,
            Self::ScopeApproval(r) => r.command_id,
        }
    }
    fn scope(&self) -> &SkillScope {
        match self {
            Self::Import(r) => &r.scope,
            Self::ScopeApproval(r) => &r.scope,
        }
    }
    fn expected(&self) -> u64 {
        match self {
            Self::Import(r) => r.expected_registry_revision,
            Self::ScopeApproval(r) => r.expected_registry_revision,
        }
    }
    fn reference(&self) -> &SkillVersionRef {
        match self {
            Self::Import(r) => &r.reference,
            Self::ScopeApproval(r) => &r.reference,
        }
    }
}
impl SkillRegistry<'_> {
    /// Recheck an original retained chooser/capture scope without creating authority.
    pub fn validate_scope(&self, session: &CoreSession, scope: &SkillScope) -> Result<()> {
        let _gate = self.service.store.dispatch_guard().map_err(persist)?;
        active_selected(self.service, session, scope)?;
        Ok(())
    }

    pub fn preview_import(
        &self,
        session: &CoreSession,
        scope: &SkillScope,
        portable: &[u8],
    ) -> Result<PreparedSkillImport> {
        let lifecycle = {
            let _gate = self.service.store.dispatch_guard().map_err(persist)?;
            active_selected(self.service, session, scope)?.1
        };
        let decoded = bundle::decode(portable)?;
        let view = SkillPreview {
            project_id: scope.expected_project_id,
            project_revision: scope.expected_project_revision,
            preview_id: Uuid::new_v4(),
            input_hash: sha(portable),
            reference: decoded.reference.clone(),
            sidecar: decoded.bundle.sidecar.clone(),
            files: decoded.files.clone(),
            raw_bytes: decoded.raw_bytes,
            quarantine: true,
            effective_enabled: false,
            execution_available: false,
        };
        #[cfg(test)]
        tests::after_byte_work(self.service, session)?;
        let _gate = self.service.store.dispatch_guard().map_err(persist)?;
        let (_, current) = active_selected(self.service, session, scope)?;
        same_lifecycle(&lifecycle, &current)?;
        Ok(PreparedSkillImport {
            view,
            decoded,
            core_instance: session.instance(),
            core_generation: session.generation(),
            lifecycle,
        })
    }
    /// Missing preview can only acknowledge an exact immutable saved command.
    pub fn commit_import(
        &self,
        session: &CoreSession,
        request: &SkillImportRequest,
        preview: Option<&PreparedSkillImport>,
        blobs: &BlobStore,
    ) -> Result<SkillReceipt> {
        let m = SkillMutation::Import(request.clone());
        validate_mutation(&m)?;
        let store = &self.service.store;
        // Authenticate command/scope before inspecting an optional retained preview.
        let (prior, retained_source, lifecycle) = {
            let _gate = store.dispatch_guard().map_err(persist)?;
            selected(self.service, session, &request.scope)?;
            let prior = read_head(store, request.scope.expected_project_id)?;
            if let Some(r) = duplicate(store, prior.as_ref(), &m)? {
                return Ok(r);
            }
            let lifecycle = crate::project_lifecycle::active_project_fence(
                store,
                request.scope.expected_project_id,
            )?;
            check_revision(prior.as_ref(), m.expected())?;
            let source = prior.as_ref().map(|s| s.source.clone());
            (prior, source, lifecycle)
        };
        let p = preview.ok_or_else(|| {
            Error::InvalidState(
                "Original skill preview unavailable; inspect the original command receipt".into(),
            )
        })?;
        if p.core_instance != session.instance()
            || p.core_generation != session.generation()
            || p.view.project_id != request.scope.expected_project_id
            || p.view.project_revision != request.scope.expected_project_revision
            || p.view.preview_id != request.preview_id
            || p.view.input_hash != request.input_hash
            || p.view.reference != request.reference
        {
            return Err(invalid());
        }
        same_lifecycle(&p.lifecycle, &lifecycle)?;
        let mut h = next_head(prior, m.clone(), session)?;
        let hash = &request.reference.bundle_hash;
        let expected_blob = BlobRef {
            hash: sha(&p.decoded.canonical),
            size: p.decoded.canonical.len() as u64,
        };
        if let Some(existing) = h.versions.get(hash) {
            version_receipt(store, &h, existing)?;
            if existing.reference != request.reference || existing.blob != expected_blob {
                return Err(invalid());
            }
        } else {
            if h.versions.len() >= VERSIONS {
                return Err(limit());
            }
            h.versions.insert(
                hash.clone(),
                StoredVersion {
                    reference: request.reference.clone(),
                    sidecar: p.decoded.bundle.sidecar.clone(),
                    blob: expected_blob.clone(),
                    file_count: p.decoded.files.len(),
                    raw_bytes: p.decoded.raw_bytes,
                    classes: p.decoded.files.iter().map(|f| f.class).collect(),
                    unverified_path_portability: p
                        .decoded
                        .files
                        .iter()
                        .any(|f| bundle::path_portability_unverified(&f.path)),
                    import_command: request.command_id,
                    import_revision: h.revision,
                },
            );
        }
        validate_head(&h)?;
        // Only bounded in-memory preparation occurs outside the gate. Recheck the
        // actual source scope before retaining expected ownership or publishing bytes.
        #[cfg(test)]
        tests::after_byte_work(self.service, session)?;
        let gate = store.dispatch_guard().map_err(persist)?;
        let guards = selected(self.service, session, &request.scope)?;
        let current = read_head(store, request.scope.expected_project_id)?;
        if let Some(r) = duplicate(store, current.as_ref(), &m)? {
            return Ok(r);
        }
        check_revision(current.as_ref(), m.expected())?;
        if current.as_ref().map(|s| &s.source) != retained_source.as_ref() {
            return Err(invalid());
        }
        let current_lifecycle = crate::project_lifecycle::active_project_fence(
            store,
            request.scope.expected_project_id,
        )?;
        same_lifecycle(&lifecycle, &current_lifecycle)?;
        let mut guards = guards;
        guards.push(current_lifecycle.projection_guard.clone());
        blob_intent::retain(
            self.service,
            session,
            &gate,
            &h,
            &expected_blob,
            &current_lifecycle,
            &guards,
        )?;
        if p.decoded.canonical.len() > bundle::PORTABLE_MAX
            || blobs.put(&p.decoded.canonical).map_err(persist)? != expected_blob
        {
            return Err(invalid());
        }
        // Dispatch remains held from current scope/lifecycle through every put
        // and this exact final SQL publication. A failed save leaves references.
        commit(store, &gate, &h, &guards)
    }
    /// Records User intent for an exact project/provider/role/version. It does not
    /// satisfy native prerequisites or make this bundle effective.
    pub fn change_scope(
        &self,
        session: &CoreSession,
        request: &SkillScopeRequest,
    ) -> Result<SkillReceipt> {
        let m = SkillMutation::ScopeApproval(request.clone());
        validate_mutation(&m)?;
        let store = &self.service.store;
        let gate = store.dispatch_guard().map_err(persist)?;
        let mut guards = selected(self.service, session, &request.scope)?;
        let prior = read_head(store, request.scope.expected_project_id)?;
        if let Some(r) = duplicate(store, prior.as_ref(), &m)? {
            return Ok(r);
        }
        check_revision(prior.as_ref(), m.expected())?;
        let saved = prior.as_ref().ok_or_else(invalid)?;
        let record = exact(&saved.head, &request.reference)?;
        version_receipt(store, &saved.head, record)?;
        let scope_key = approval_key(&request.reference, &request.target)?;
        let previous = saved.head.approvals.get(&scope_key);
        if let Some(a) = previous {
            approval_receipt(store, &saved.head, a)?;
        }
        if request.desired_enabled {
            let lifecycle = crate::project_lifecycle::active_project_fence(
                store,
                request.scope.expected_project_id,
            )?;
            guards.push(lifecycle.projection_guard);
            let report =
                inspection::inspect(store, &saved.head, &request.reference, &request.target)?;
            if report.inspection_digest != request.inspection_digest {
                return Err(invalid());
            }
        } else {
            // A later missing dependency must never prevent explicit disable.
            let p = previous.ok_or_else(invalid)?;
            if p.reference != request.reference || p.inspection_digest != request.inspection_digest
            {
                return Err(invalid());
            }
        }
        let generation = previous.map_or(Ok(1), |p| {
            p.generation
                .checked_add(1)
                .filter(|v| *v <= MAX_REV)
                .ok_or_else(limit)
        })?;
        let mut h = next_head(prior, m, session)?;
        h.approvals.insert(
            scope_key,
            SkillApproval {
                reference: request.reference.clone(),
                target: request.target.clone(),
                desired_enabled: request.desired_enabled,
                inspection_digest: request.inspection_digest.clone(),
                generation,
                command_id: request.command_id,
                core_instance: session.instance(),
                core_generation: session.generation(),
                effective_enabled: false,
                execution_available: false,
            },
        );
        commit(store, &gate, &h, &guards)
    }
    pub fn inspect(
        &self,
        session: &CoreSession,
        scope: &SkillScope,
        reference: &SkillVersionRef,
        target: &SkillTarget,
    ) -> Result<SkillInspection> {
        let store = &self.service.store;
        let _gate = store.dispatch_guard().map_err(persist)?;
        active_selected(self.service, session, scope)?;
        let h = read_head(store, scope.expected_project_id)?.ok_or_else(invalid)?;
        inspection::inspect(store, &h.head, reference, target)
    }
    /// Explicit current-scope checkpoint data, never an invocation/context token.
    pub fn selection_pin(
        &self,
        session: &CoreSession,
        scope: &SkillScope,
        reference: &SkillVersionRef,
        target: &SkillTarget,
    ) -> Result<SkillSelectionPin> {
        let store = &self.service.store;
        let _gate = store.dispatch_guard().map_err(persist)?;
        active_selected(self.service, session, scope)?;
        let s = read_head(store, scope.expected_project_id)?.ok_or_else(invalid)?;
        let r = exact(&s.head, reference)?;
        let a = s
            .head
            .approvals
            .get(&approval_key(reference, target)?)
            .ok_or_else(invalid)?;
        approval_receipt(store, &s.head, a)?;
        if !a.desired_enabled || a.reference != *reference {
            return Err(invalid());
        }
        let report = inspection::inspect(store, &s.head, reference, target)?;
        Ok(SkillSelectionPin {
            project_id: s.head.project_id,
            scope_command_id: a.command_id,
            reference: reference.clone(),
            overlay_base: r.sidecar.overlay_base.clone(),
            target: target.clone(),
            registry_revision: s.head.revision,
            scope_generation: a.generation,
            scope_approval_inspection_digest: a.inspection_digest.clone(),
            inspection_digest: report.inspection_digest,
            dependency_versions: report.resolved_dependencies,
            effective_enabled: false,
            execution_available: false,
        })
    }
    /// Immutable original-project receipt remains readable after selection/core changes.
    pub fn receipt(
        &self,
        session: &CoreSession,
        project: Uuid,
        command: Uuid,
    ) -> Result<Option<SkillReceipt>> {
        let store = &self.service.store;
        let _gate = store.dispatch_guard().map_err(persist)?;
        registered(self.service, session, project)?;
        let head = read_head(store, project)?;
        let saved = read_receipt(store, project, command)?;
        if let Some(s) = &saved {
            if head.as_ref().is_none_or(|h| {
                h.head.revision < s.head.revision
                    || h.source.event_sequence < s.source.event_sequence
            }) {
                return Err(invalid());
            }
        }
        Ok(saved.as_ref().map(|s| receipt(s, true)))
    }
    pub fn list(
        &self,
        session: &CoreSession,
        scope: &SkillScope,
        expected_registry_revision: Option<u64>,
        after: usize,
        limit: usize,
    ) -> Result<SkillRegistryPage> {
        if limit == 0 || limit > 16 {
            return Err(crate::skills::limit());
        }
        let store = &self.service.store;
        let _gate = store.dispatch_guard().map_err(persist)?;
        active_selected(self.service, session, scope)?;
        let saved = read_head(store, scope.expected_project_id)?;
        let revision = saved.as_ref().map_or(0, |s| s.head.revision);
        if expected_registry_revision.is_some_and(|r| r != revision)
            || (after > 0 && expected_registry_revision.is_none())
        {
            return Err(invalid());
        }
        let total = saved.as_ref().map_or(0, |s| s.head.versions.len());
        if after > total {
            return Err(invalid());
        }
        let mut items = vec![];
        let mut approvals = vec![];
        if let Some(s) = &saved {
            for r in s.head.versions.values().skip(after).take(limit) {
                let origin = version_receipt(store, &s.head, r)?;
                items.push(SkillSummary {
                    reference: r.reference.clone(),
                    sidecar: r.sidecar.clone(),
                    file_count: r.file_count,
                    raw_bytes: r.raw_bytes,
                    import_source: origin.source,
                    quarantine: true,
                    effective_enabled: false,
                    execution_available: false,
                });
            }
            approvals = s
                .head
                .approvals
                .values()
                .filter(|a| items.iter().any(|r| r.reference == a.reference))
                .cloned()
                .collect();
            for a in &approvals {
                approval_receipt(store, &s.head, a)?;
            }
        }
        let next_after = if after + items.len() < total {
            Some(after + items.len())
        } else {
            None
        };
        Ok(SkillRegistryPage {
            project_id: scope.expected_project_id,
            registry_revision: revision,
            total,
            items,
            approvals,
            next_after,
            effective_enabled: false,
            execution_available: false,
        })
    }
    /// Exact portable content. Scope approvals, auth and test claims are not exported.
    pub fn export(
        &self,
        session: &CoreSession,
        scope: &SkillScope,
        reference: &SkillVersionRef,
        blobs: &BlobStore,
    ) -> Result<SkillExport> {
        Ok(export_access::capture(self.service, session, scope, reference, blobs)?.view)
    }
}
fn exact<'a>(h: &'a Head, r: &SkillVersionRef) -> Result<&'a StoredVersion> {
    bundle::validate_ref(r)?;
    h.versions
        .get(&r.bundle_hash)
        .filter(|v| v.reference == *r)
        .ok_or_else(invalid)
}
fn approval_key(r: &SkillVersionRef, t: &SkillTarget) -> Result<String> {
    Ok(sha(
        &serde_json::to_vec(&(&r.namespace, &r.name, t)).map_err(persist)?
    ))
}
fn registered(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
) -> Result<Vec<ProjectionGuard>> {
    let core = ExecutionAuthority::new(&service.store).snapshot()?;
    if project.is_nil()
        || core.core_instance != Some(session.instance())
        || core.core_generation != session.generation()
        || !service
            .project_catalog(session)?
            .projects
            .iter()
            .any(|p| p.id == project.to_string())
    {
        return Err(invalid());
    }
    Ok(vec![ProjectionGuard {
        key: execution::KEY.into(),
        expected_revision: core.revision,
    }])
}
fn selected(
    service: &CoordinatorService,
    session: &CoreSession,
    scope: &SkillScope,
) -> Result<Vec<ProjectionGuard>> {
    if scope.expected_project_revision == 0 || scope.expected_project_revision > MAX_REV {
        return Err(invalid());
    }
    let mut guards = registered(service, session, scope.expected_project_id)?;
    let c = service.project_catalog(session)?;
    if c.selected_project_id != Some(scope.expected_project_id)
        || c.project_revision != scope.expected_project_revision
    {
        return Err(invalid());
    }
    guards.push(ProjectionGuard {
        key: PROJECTION_KEY.into(),
        expected_revision: scope.expected_project_revision,
    });
    Ok(guards)
}
fn active_selected(
    service: &CoordinatorService,
    session: &CoreSession,
    scope: &SkillScope,
) -> Result<(
    Vec<ProjectionGuard>,
    crate::project_lifecycle::ActiveProjectFence,
)> {
    let guards = selected(service, session, scope)?;
    let lifecycle =
        crate::project_lifecycle::active_project_fence(&service.store, scope.expected_project_id)?;
    Ok((guards, lifecycle))
}
fn same_lifecycle(
    original: &crate::project_lifecycle::ActiveProjectFence,
    current: &crate::project_lifecycle::ActiveProjectFence,
) -> Result<()> {
    if original.generation != current.generation
        || original.projection_guard != current.projection_guard
    {
        return Err(invalid());
    }
    Ok(())
}
fn json(v: &impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(v).map_err(persist)
}
fn sha(v: &[u8]) -> String {
    format!("{:x}", Sha256::digest(v))
}
fn digest(v: &str) -> bool {
    v.len() == 64
        && v.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
fn invalid() -> Error {
    Error::InvalidInput("Skill bundle, receipt or current project binding is invalid".into())
}
fn limit() -> Error {
    Error::InvalidInput(
        "A bounded skill import or inspection limit was reached; no saved versions were discarded"
            .into(),
    )
}
fn persist(e: impl std::fmt::Display) -> Error {
    Error::Persistence(e.to_string())
}
#[cfg(test)]
#[path = "skills_tests.rs"]
mod tests;

#[path = "skills_learning.rs"]
pub(crate) mod learning;
