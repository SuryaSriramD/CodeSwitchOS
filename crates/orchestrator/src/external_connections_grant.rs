//! Exact local read consent. This neither initializes an MCP session nor grants
//! beta, remote-catalog, credential or execution authority. The remote session
//! must later bind its separately captured tool catalog beneath this ceiling.
use super::{
    github::{self, GithubReadConfiguration},
    journal, persistence,
    setup::ConsentSource,
    unavailable, Result,
};
use crate::{
    connector_policy::ConnectorPolicyBinding,
    project_lifecycle::active_project_fence,
    service::{self, CoordinatorService},
    working_copy::WorkingCopyBinding,
};
use codeswitch_storage::{
    CommitInventory, DispatchGuard, InventoryAttribution, InventoryOwnership,
    NativeNamespaceCensus, NativeNamespaceSelection, ProjectionGuard,
};
use codeswitch_workspace::source_control::{GitLaunchObservation, NativeGitRead};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReadRight {
    Files,
    Issues,
    PullRequests,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GrantSelection {
    pub setup_original: Uuid,
    pub project: Uuid,
    pub project_revision: u64,
    pub working_copy_id: String,
    pub rights: Vec<ReadRight>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GrantRecord {
    format: u32,
    revision: u64,
    generation: u64,
    original: Uuid,
    setup_original: Uuid,
    previous_digest: Option<String>,
    project: Uuid,
    project_name: String,
    local_path: String,
    repository: String,
    working_copy: WorkingCopyBinding,
    lifecycle_generation: u64,
    connection: Uuid,
    account: Uuid,
    credential_reference: Uuid,
    authorization_generation: u64,
    credential_generation: u64,
    configuration: GithubReadConfiguration,
    native_policy_digest: String,
    rights: Vec<ReadRight>,
    connector_policy: ConnectorPolicyBinding,
    guards: Vec<ProjectionGuard>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrantPreview {
    pub original: Uuid,
    pub setup_original: Uuid,
    pub connection: Uuid,
    pub project: Uuid,
    pub project_name: String,
    pub local_path: String,
    pub working_copy: WorkingCopyBinding,
    pub owner: String,
    pub repository: String,
    pub rights: Vec<ReadRight>,
    pub digest: String,
    pub state: GrantState,
}
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum GrantState {
    Preview,
    Attempted,
    Approved,
    RecoveryRequired,
}
#[derive(Clone)]
pub struct GrantStop(Arc<GrantControl>);
struct GrantControl {
    stopped: AtomicBool,
    brokers: Mutex<Vec<super::broker::BrokerStop>>,
}
impl GrantStop {
    pub fn stop(&self) {
        self.0.stopped.store(true, Ordering::Release);
        for broker in self
            .0
            .brokers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
        {
            broker.stop();
        }
    }
    pub fn stopped(&self) -> bool {
        self.0.stopped.load(Ordering::Acquire)
    }
    fn available(&self) -> Result<()> {
        if self.stopped() {
            Err(unavailable())
        } else {
            Ok(())
        }
    }
}
/// Allocated before native resource lookup. Never accepts an original approval
/// ID chosen by a renderer or reconstructed from stored history.
pub struct NativeGrantAllocation {
    original: Uuid,
    selection: GrantSelection,
    stop: GrantStop,
}
impl NativeGrantAllocation {
    pub fn new(selection: GrantSelection) -> Result<Self> {
        if selection.setup_original.is_nil()
            || selection.project.is_nil()
            || selection.working_copy_id.is_empty()
            || selection.working_copy_id.len() > 256
            || selection.rights.is_empty()
            || selection.rights.len() > 3
            || selection.rights.windows(2).any(|w| w[0] >= w[1])
        {
            return Err(unavailable());
        }
        Ok(Self {
            original: Uuid::new_v4(),
            selection,
            stop: GrantStop(Arc::new(GrantControl {
                stopped: AtomicBool::new(false),
                brokers: Mutex::new(Vec::new()),
            })),
        })
    }
    pub fn original(&self) -> Uuid {
        self.original
    }
    pub fn project(&self) -> Uuid {
        self.selection.project
    }
    pub fn setup_original(&self) -> Uuid {
        self.selection.setup_original
    }
    pub fn stop(&self) -> GrantStop {
        self.stop.clone()
    }
    pub fn preview(self, source: ConsentSource) -> Result<GrantOwner> {
        let created = Instant::now();
        self.stop.available()?;
        if source.record.request != self.selection.setup_original {
            return Err(unavailable());
        }
        let gate = source.service.store.dispatch_guard().map_err(persistence)?;
        source.current(&gate)?;
        let mut current = source
            .service
            .store
            .prepare_native_namespace_current_with_dispatch(
                &gate,
                NativeNamespaceSelection::ExternalReadGrant {
                    project: self.selection.project,
                    connection: source.record.binding.connection,
                },
            )
            .map_err(persistence)?;
        drop(gate);
        // Existing positive heads must also match the complete protected history.
        // A cold refresh belongs to this retained preview worker, never outbound.
        if let Some(run) = current.as_mut() {
            while !run.progress().complete {
                self.stop.available()?;
                if run.progress().interrupted || created.elapsed() > Duration::from_secs(300) {
                    return Err(unavailable());
                }
                let gate = source.service.store.dispatch_guard().map_err(persistence)?;
                source.current(&gate)?;
                source
                    .service
                    .store
                    .advance_native_namespace_current_with_dispatch(&gate, run)
                    .map_err(persistence)?;
            }
        }
        let gate = source.service.store.dispatch_guard().map_err(persistence)?;
        source.current(&gate)?;
        let (mut record, prior) = capture(&source, &gate, self.original, &self.selection)?;
        record.revision = prior
            .as_ref()
            .map_or(Ok(1), |r| r.revision.checked_add(1).ok_or_else(unavailable))?;
        record.generation = prior.as_ref().map_or(Ok(1), |r| {
            r.generation.checked_add(1).ok_or_else(unavailable)
        })?;
        record.previous_digest = prior.as_ref().map(digest).transpose()?;
        let preview_digest = digest(&record)?;
        // A missing public head is not absence. Retain the native source census
        // in this original preview worker until the fixed first-grant commit.
        let mut initialization = if prior.is_none() {
            Some(
                source
                    .service
                    .store
                    .begin_native_namespace_census_with_dispatch(
                        &gate,
                        NativeNamespaceSelection::ExternalReadGrant {
                            project: record.project,
                            connection: record.connection,
                        },
                        self.original,
                    )
                    .map_err(persistence)?,
            )
        } else {
            None
        };
        drop(gate);
        if let Some(run) = initialization.as_mut() {
            loop {
                self.stop.available()?;
                if created.elapsed() > Duration::from_secs(300) {
                    return Err(unavailable());
                }
                let progress = run.progress().map_err(persistence)?;
                if progress.interrupted || progress.namespace_writes != 0 {
                    return Err(unavailable());
                }
                if progress.complete {
                    break;
                }
                let gate = source.service.store.dispatch_guard().map_err(persistence)?;
                source.current(&gate)?;
                source
                    .service
                    .store
                    .advance_native_namespace_census_with_dispatch(&gate, run)
                    .map_err(persistence)?;
            }
        }
        // Recheck all selected copy/policy/lifecycle inputs before publishing
        // the preview. This does not refreeze or replace a changed source cut.
        drop(prepare_gate(
            &source,
            &self,
            &record,
            created,
            &preview_digest,
            &preview_digest,
        )?);
        Ok(GrantOwner {
            source,
            original: self,
            record,
            preview_digest,
            created,
            initialization,
            state: GrantState::Preview,
        })
    }
}
pub struct GrantOwner {
    source: ConsentSource,
    original: NativeGrantAllocation,
    record: GrantRecord,
    preview_digest: String,
    created: Instant,
    initialization: Option<NativeNamespaceCensus>,
    state: GrantState,
}
fn key(project: Uuid, connection: Uuid) -> String {
    format!("project.external.grant.v1.{project}.{connection}")
}
fn command(record: &GrantRecord) -> String {
    format!(
        "external-grant:v1:{}:record:{}",
        record.original, record.revision
    )
}

fn inventory(project: Uuid) -> CommitInventory {
    let attribution = InventoryAttribution {
        ownership: InventoryOwnership::project(project.to_string()),
        resources: vec![],
    };
    CommitInventory {
        primary: attribution.clone(),
        command: attribution,
        companions: Default::default(),
        events: vec![],
    }
}
fn value(record: &GrantRecord) -> Result<serde_json::Value> {
    let bytes = serde_json::to_vec(record).map_err(persistence)?;
    if bytes.len() > 32 * 1024 {
        return Err(unavailable());
    }
    serde_json::from_slice(&bytes).map_err(persistence)
}
fn digest(record: &GrantRecord) -> Result<String> {
    let mut hash = Sha256::new();
    hash.update(b"CodeSwitchOS\0external-project-consent\0v1\0");
    hash.update(serde_json::to_vec(record).map_err(persistence)?);
    Ok(format!("{:x}", hash.finalize()))
}
fn authenticate(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    record: &GrantRecord,
    projection: &serde_json::Value,
) -> Result<()> {
    if record.format != 1
        || record.revision == 0
        || record.generation == 0
        || record.project.is_nil()
        || record.connection.is_nil()
        || record.original.is_nil()
        || record.guards.is_empty()
        || record.guards.len() > 16
        || record.guards.windows(2).any(|w| w[0].key >= w[1].key)
        || record.rights.is_empty()
        || record.rights.len() > 3
        || record.rights.windows(2).any(|w| w[0] >= w[1])
    {
        return Err(unavailable());
    }
    record.configuration.validate()?;
    let legacy = service.store.observe_inventoried_commit_with_dispatch(
        gate,
        &key(record.project, record.connection),
        record.revision - 1,
        &command(record),
        projection,
        &[],
        &record.guards,
        &inventory(record.project),
    );
    match legacy {
        Ok(_) => Ok(()),
        Err(error) => {
            if record.revision != 1 || record.generation != 1 || record.previous_digest.is_some() {
                return Err(persistence(error));
            }
            // The new fixed recipe has a protected bootstrap companion. Its
            // exact reader cannot turn history into a completed live census.
            let receipt = service
                .store
                .read_native_namespace_initialization_with_dispatch(
                    gate,
                    NativeNamespaceSelection::ExternalReadGrant {
                        project: record.project,
                        connection: record.connection,
                    },
                    record.original,
                )
                .map_err(persistence)?
                .ok_or_else(unavailable)?;
            if receipt.original != record.original
                || receipt.projection.revision != record.revision
                || receipt.projection.value != *projection
                || receipt.result.revision != record.revision
            {
                return Err(unavailable());
            }
            Ok(())
        }
    }
}
fn latest(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    project: Uuid,
    connection: Uuid,
) -> Result<Option<GrantRecord>> {
    service
        .store
        .read_native_namespace_current_with_dispatch(
            gate,
            NativeNamespaceSelection::ExternalReadGrant {
                project,
                connection,
            },
        )
        .map_err(persistence)?
        .map(|proof| {
            let record: GrantRecord =
                serde_json::from_value(proof.value.clone()).map_err(persistence)?;
            if record.project != project
                || record.connection != connection
                || record.revision != proof.revision
            {
                return Err(unavailable());
            }
            authenticate(service, gate, &record, &proof.value)?;
            Ok(record)
        })
        .transpose()
}
fn capture(
    source: &ConsentSource,
    gate: &DispatchGuard<'_>,
    original: Uuid,
    request: &GrantSelection,
) -> Result<(GrantRecord, Option<GrantRecord>)> {
    let service = &source.service;
    source.current(gate)?;
    let launches = GitLaunchObservation::begin();
    let catalog = service.project_catalog(&source.core)?;
    if catalog.project_revision != request.project_revision
        || catalog.selected_project_id != Some(request.project)
    {
        return Err(unavailable());
    }
    let project = catalog
        .projects
        .iter()
        .find(|p| p.id == request.project.to_string())
        .ok_or_else(unavailable)?;
    let lifecycle = active_project_fence(&service.store, request.project)?;
    let selected = service.resolve_working_copy_process_free(
        &source.core,
        request.project,
        &request.working_copy_id,
    )?;
    let repository = NativeGitRead.open(&selected.root).map_err(persistence)?;
    if service.verify_working_copy_process_free(&source.core, &selected.binding)? != selected.root {
        return Err(unavailable());
    }
    let (policy, policy_guard) = service.bind_connector_policy(
        gate,
        github::ADAPTER,
        &github::adapter_digest(),
        github::ENDPOINT,
    )?;
    let prior = latest(
        service,
        gate,
        request.project,
        source.record.binding.connection,
    )?;
    let mut guards = vec![
        journal::current_core(service, gate, &source.core)?,
        lifecycle.projection_guard,
        ProjectionGuard {
            key: service::PROJECTION_KEY.into(),
            expected_revision: catalog.project_revision,
        },
        ProjectionGuard {
            key: service::projects::KEY.into(),
            expected_revision: catalog.revision,
        },
        ProjectionGuard {
            key: journal::key(source.record.binding.connection),
            expected_revision: source.record.revision,
        },
        policy_guard,
    ];
    guards.sort_by(|a, b| a.key.cmp(&b.key));
    let account = &source.record.binding;
    let record = GrantRecord {
        format: 1,
        revision: 0,
        generation: 0,
        original,
        setup_original: request.setup_original,
        previous_digest: None,
        project: request.project,
        project_name: project.name.clone(),
        local_path: selected.root.to_string_lossy().into_owned(),
        repository: repository.id().into(),
        working_copy: selected.binding,
        lifecycle_generation: lifecycle.generation,
        connection: account.connection,
        account: account.account,
        credential_reference: account.reference,
        authorization_generation: account.authorization_generation,
        credential_generation: account.credential_generation,
        configuration: account.configuration.clone(),
        native_policy_digest: github::adapter_digest(),
        rights: request.rights.clone(),
        connector_policy: policy,
        guards,
    };
    source.current(gate)?;
    if launches.finish().is_none() {
        return Err(unavailable());
    }
    Ok((record, prior))
}
impl GrantOwner {
    pub fn preview(&self) -> GrantPreview {
        GrantPreview {
            original: self.record.original,
            setup_original: self.record.setup_original,
            connection: self.record.connection,
            project: self.record.project,
            project_name: self.record.project_name.clone(),
            local_path: self.record.local_path.clone(),
            working_copy: self.record.working_copy.clone(),
            owner: self.record.configuration.owner().into(),
            repository: self.record.configuration.repository().into(),
            rights: self.record.rights.clone(),
            digest: self.preview_digest.clone(),
            state: self.state,
        }
    }
    pub fn prepare_approval(&mut self, preview_digest: &str) -> Result<GrantSubmission<'_>> {
        if self.state != GrantState::Preview {
            return Err(unavailable());
        }
        self.state = GrantState::Attempted;
        let checked = prepare_gate(
            &self.source,
            &self.original,
            &self.record,
            self.created,
            &self.preview_digest,
            preview_digest,
        );
        let gate = match checked {
            Ok(gate) => gate,
            Err(error) => {
                self.state = GrantState::RecoveryRequired;
                return Err(error);
            }
        };
        Ok(GrantSubmission {
            source: &self.source,
            record: &self.record,
            stop: &self.original.stop,
            state: &mut self.state,
            initialization: &mut self.initialization,
            gate,
        })
    }
    /// Original-only durable outcome. It never replays approval, rebinds this
    /// preview, creates an SDK session, or issues an execution permit.
    pub fn inspect_original(&self) -> Result<bool> {
        let service = &self.source.service;
        let gate = service.store.dispatch_guard().map_err(persistence)?;
        let Some(proof) = service
            .store
            .authenticated_command_projection(
                &key(self.record.project, self.record.connection),
                &command(&self.record),
            )
            .map_err(persistence)?
        else {
            return if self.state == GrantState::Preview {
                Ok(false)
            } else {
                Err(unavailable())
            };
        };
        if proof.projection != value(&self.record)?
            || proof.result.revision != self.record.revision
            || proof.ownership != InventoryOwnership::project(self.record.project.to_string())
        {
            return Err(unavailable());
        }
        authenticate(service, &gate, &self.record, &proof.projection)?;
        Ok(true)
    }
}

/// Native-only live consent custody for the broker. This is issued solely from
/// this process's acknowledged fresh approval; inspection cannot reconstruct it.
pub(super) struct BrokerSource {
    pub(super) service: Arc<CoordinatorService>,
    pub(super) core: Arc<crate::execution::CoreSession>,
    source: ConsentSource,
    selection: GrantSelection,
    record: GrantRecord,
    stop: GrantStop,
}
impl GrantOwner {
    pub(super) fn into_broker_source(self) -> Result<BrokerSource> {
        if self.state != GrantState::Approved {
            return Err(unavailable());
        }
        let source = BrokerSource {
            service: Arc::clone(&self.source.service),
            core: Arc::clone(&self.source.core),
            source: self.source,
            selection: self.original.selection,
            record: self.record,
            stop: self.original.stop,
        };
        let gate = source.service.store.dispatch_guard().map_err(persistence)?;
        source.current(&gate)?;
        drop(gate);
        Ok(source)
    }
}
impl BrokerSource {
    pub(super) fn link_stop(&self, broker: super::broker::BrokerStop) -> Result<()> {
        let mut brokers = self.stop.0.brokers.lock().map_err(persistence)?;
        if brokers.len() >= 16 {
            return Err(unavailable());
        }
        brokers.push(broker.clone());
        if self.stop.stopped() {
            broker.stop();
            return Err(unavailable());
        }
        Ok(())
    }
    pub(super) fn current(&self, gate: &DispatchGuard<'_>) -> Result<Vec<ProjectionGuard>> {
        self.stop.available()?;
        let (mut current, prior) =
            capture(&self.source, gate, self.record.original, &self.selection)?;
        if prior.as_ref() != Some(&self.record) {
            return Err(unavailable());
        }
        current.revision = self.record.revision;
        current.generation = self.record.generation;
        current.previous_digest = self.record.previous_digest.clone();
        if current != self.record {
            return Err(unavailable());
        }
        let mut guards = current.guards;
        guards.push(ProjectionGuard {
            key: key(self.record.project, self.record.connection),
            expected_revision: self.record.revision,
        });
        guards.sort_by(|a, b| a.key.cmp(&b.key));
        self.stop.available()?;
        Ok(guards)
    }
    /// Only a retained original's no-result receipt may use these guards. This
    /// authenticates historical provenance and current write fences, not live
    /// connection permission; it never returns a submission capability.
    pub(super) fn negative_receipt_guards(
        &self,
        gate: &DispatchGuard<'_>,
    ) -> Result<Vec<ProjectionGuard>> {
        let core = journal::current_core(&self.service, gate, &self.core)?;
        let lifecycle = active_project_fence(&self.service.store, self.record.project)?;
        if lifecycle.generation != self.record.lifecycle_generation {
            return Err(unavailable());
        }
        journal::observe_original(&self.service, gate, &self.source.record)?;
        authenticate(&self.service, gate, &self.record, &value(&self.record)?)?;
        let mut guards = vec![core, lifecycle.projection_guard];
        guards.sort_by(|a, b| a.key.cmp(&b.key));
        Ok(guards)
    }
    pub(super) fn account(&self) -> &journal::AccountBinding {
        &self.source.record.binding
    }
    pub(super) fn setup_original(&self) -> Uuid {
        self.record.setup_original
    }
    pub(super) fn approval_original(&self) -> Uuid {
        self.record.original
    }
    pub(super) fn project(&self) -> Uuid {
        self.record.project
    }
    pub(super) fn consent_digest(&self) -> Result<String> {
        digest(&self.record)
    }
    pub(super) fn tool_arguments(
        &self,
        tool: &str,
        input: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        self.stop.available()?;
        let right = match tool {
            "get_file_contents" => ReadRight::Files,
            "issue_read" => ReadRight::Issues,
            "pull_request_read" => ReadRight::PullRequests,
            _ => return Err(unavailable()),
        };
        if !self.record.rights.contains(&right) {
            return Err(unavailable());
        }
        self.record.configuration.read_arguments(tool, input)
    }
}

fn prepare_gate<'a>(
    source: &'a ConsentSource,
    original: &NativeGrantAllocation,
    record: &GrantRecord,
    created: Instant,
    expected_digest: &str,
    supplied_digest: &str,
) -> Result<DispatchGuard<'a>> {
    original.stop.available()?;
    if created.elapsed() > Duration::from_secs(300) || expected_digest != supplied_digest {
        return Err(unavailable());
    }
    let gate = source.service.store.dispatch_guard().map_err(persistence)?;
    let selection = &original.selection;
    let (mut current, prior) = capture(source, &gate, record.original, selection)?;
    current.revision = prior
        .as_ref()
        .map_or(Ok(1), |r| r.revision.checked_add(1).ok_or_else(unavailable))?;
    current.generation = prior.as_ref().map_or(Ok(1), |r| {
        r.generation.checked_add(1).ok_or_else(unavailable)
    })?;
    current.previous_digest = prior.as_ref().map(digest).transpose()?;
    if current != *record {
        return Err(unavailable());
    }

    original.stop.available()?;
    Ok(gate)
}
/// One fixed local consent commit. This object contains no remote dispatch,
/// credential getter or callback. Its held Store guard lets the native driver
/// validate original runtime/resource custody immediately before the write.
pub struct GrantSubmission<'a> {
    source: &'a ConsentSource,
    record: &'a GrantRecord,
    stop: &'a GrantStop,
    state: &'a mut GrantState,
    initialization: &'a mut Option<NativeNamespaceCensus>,
    gate: DispatchGuard<'a>,
}
impl GrantSubmission<'_> {
    pub fn commit(self) -> Result<()> {
        self.stop.available()?;
        self.source.current(&self.gate)?;
        let proposed = value(self.record)?;
        let receipt = if self.record.revision == 1 {
            let run = self.initialization.as_mut().ok_or_else(unavailable)?;
            let receipt = self
                .source
                .service
                .store
                .initialize_external_read_grant_with_dispatch(
                    &self.gate,
                    run,
                    &proposed,
                    &self.record.guards,
                )
                .map_err(persistence)?;
            if receipt.original != self.record.original
                || receipt.projection.revision != self.record.revision
                || receipt.projection.value != proposed
            {
                return Err(unavailable());
            }
            receipt.result
        } else {
            if self.initialization.is_some() {
                return Err(unavailable());
            }
            self.source
                .service
                .store
                .commit_with_inventory_with_dispatch(
                    &self.gate,
                    &key(self.record.project, self.record.connection),
                    self.record.revision - 1,
                    &command(self.record),
                    &proposed,
                    &[],
                    &[],
                    &self.record.guards,
                    &inventory(self.record.project),
                )
                .map_err(persistence)?
        };
        if receipt.duplicate || receipt.revision != self.record.revision {
            return Err(unavailable());
        }
        *self.state = GrantState::Approved;
        Ok(())
    }
}
impl Drop for GrantSubmission<'_> {
    fn drop(&mut self) {
        if *self.state == GrantState::Attempted {
            *self.state = GrantState::RecoveryRequired;
        }
    }
}
#[cfg(test)]
#[path = "external_connections_grant_tests.rs"]
mod tests;
