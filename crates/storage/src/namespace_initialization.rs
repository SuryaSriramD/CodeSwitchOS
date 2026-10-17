//! Native-only exact namespace initialization. The complete source cut is held
//! in memory, consumed once, and never reconstructed from a saved progress flag.
use super::*;
use crate::commit_engine::{
    execution_receipts::{self, census_range::namespace, original_companion},
    PreparedCommit,
};
use std::time::Instant;
const PREFIX: &str = "native.namespace.bootstrap.v1.";
const CORE: &str = "execution.authority.v1";
const MAX_VALUE: usize = 64 * 1024;
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "domain", rename_all = "kebab-case")]
pub enum NativeNamespaceSelection {
    Admission,
    /// Read-only lifecycle inspection; never an initializer or deletion capability.
    ProjectLifecycle {
        project: Uuid,
    },
    /// Current simulation metadata only; no initializer or execution grant.
    DesktopActiveProject,
    /// Read-only catalogue source; no initializer or selection grant.
    DesktopProjectCatalog,
    /// Exact retained project archive; inspection only.
    DesktopProjectArchive {
        project: Uuid,
    },
    /// Fixed project index and all original request publications; no empty bootstrap.
    ArtifactCheckRequests {
        project: Uuid,
    },
    /// Application provider bindings; empty state requires the closed native initializer.
    ProviderConnections,
    /// Current protected qualification only; no default or initializer.
    NativeQualification {
        project: Uuid,
        qualification: Uuid,
    },
    ExternalReadGrant {
        project: Uuid,
        connection: Uuid,
    },
    GitHubPublicationGrant {
        project: Uuid,
        connection: Uuid,
    },
    LearningMemoryControl {
        project: Uuid,
        proposal: Uuid,
    },
    /// Current inspection only; no default or initialization authority.
    LearningReviewSettings {
        project: Uuid,
    },
    LearningReviewQuota {
        project: Uuid,
    },
    LearningReviewJob {
        project: Uuid,
        job: Uuid,
    },
    LearningReviewScheduler,
    /// Current inspection only; the project scopes the existing conversation key.
    CanonicalChatEvidence {
        project: Uuid,
        conversation: Uuid,
    },
    /// Current inspection only; no empty/default or initializer is available.
    LearningEvaluation {
        project: Uuid,
    },
    /// Current inspection includes its exact immutable staged-version companion.
    LearningProposal {
        project: Uuid,
        proposal: Uuid,
    },
}
impl NativeNamespaceSelection {
    fn domain(&self) -> &'static str {
        match self {
            Self::Admission => "admission",
            Self::ProjectLifecycle { .. } => "project-lifecycle-current",
            Self::DesktopActiveProject => "desktop-active-project-current",
            Self::DesktopProjectCatalog => "desktop-project-catalog-current",
            Self::DesktopProjectArchive { .. } => "desktop-project-archive-current",
            Self::ArtifactCheckRequests { .. } => "artifact-check-requests",
            Self::ProviderConnections => "provider-connections",
            Self::NativeQualification { .. } => "native-qualification-current",
            Self::ExternalReadGrant { .. } => "external-read-grant",
            Self::GitHubPublicationGrant { .. } => "github-publication-grant",
            Self::LearningMemoryControl { .. } => "learning-memory-control",
            Self::CanonicalChatEvidence { .. } => "canonical-chat-evidence-current",
            Self::LearningEvaluation { .. } => "learning-evaluation-current",
            Self::LearningProposal { .. } => "learning-proposal-current",
            Self::LearningReviewSettings { .. } => "learning-review-settings-current",
            Self::LearningReviewQuota { .. } => "learning-review-quota-current",
            Self::LearningReviewJob { .. } => "learning-review-job-current",
            Self::LearningReviewScheduler => "learning-review-scheduler-current",
        }
    }
    fn selected(&self) -> Result<String> {
        match self {
            Self::Admission => Ok("execution.admission.v1".into()),
            Self::ProjectLifecycle { project } => {
                if project.is_nil() {
                    return Err(Error::InvalidInput);
                }
                Ok(format!("project.lifecycle.v1.{project}"))
            }
            Self::DesktopActiveProject => Ok("desktop.active-project.v1".into()),
            Self::DesktopProjectCatalog => Ok("desktop.project-catalog.v1".into()),
            Self::DesktopProjectArchive { project } => {
                if project.is_nil() {
                    return Err(Error::InvalidInput);
                }
                Ok(format!("desktop.project-state.v1:{project}"))
            }
            Self::ArtifactCheckRequests { project } => {
                if project.is_nil() {
                    return Err(Error::InvalidInput);
                }
                Ok(format!("artifact.check.index.v1.{project}"))
            }
            Self::ProviderConnections => Ok("providers.connections.v1".into()),
            Self::NativeQualification {
                project,
                qualification,
            } => {
                if project.is_nil() || qualification.is_nil() {
                    return Err(Error::InvalidInput);
                }
                Ok(format!("native.qualification.v1.{qualification}"))
            }
            Self::LearningReviewScheduler => Ok("learning.review.scheduler.v1".into()),
            Self::LearningReviewSettings { project } | Self::LearningReviewQuota { project } => {
                if project.is_nil() {
                    return Err(Error::InvalidInput);
                }
                let family = if matches!(self, Self::LearningReviewSettings { .. }) {
                    "settings"
                } else {
                    "quota"
                };
                Ok(format!("learning.review.{family}.v1.{project}"))
            }
            Self::LearningReviewJob { project, job } => {
                if project.is_nil() || job.is_nil() {
                    return Err(Error::InvalidInput);
                }
                Ok(format!("learning.review.job.v1.{job}"))
            }
            Self::CanonicalChatEvidence {
                project,
                conversation,
            } => {
                if project.is_nil() || conversation.is_nil() {
                    return Err(Error::InvalidInput);
                }
                Ok(format!("ordinary-chat.evidence.v1:{conversation}"))
            }
            Self::LearningEvaluation { project } => {
                if project.is_nil() {
                    return Err(Error::InvalidInput);
                }
                Ok(format!("project.learning-evaluations.v1.{project}"))
            }
            Self::LearningProposal { project, proposal } => {
                if project.is_nil() || proposal.is_nil() {
                    return Err(Error::InvalidInput);
                }
                Ok(format!("learning-proposal:{project}:{proposal}"))
            }
            Self::LearningMemoryControl { project, proposal } => {
                if project.is_nil() || proposal.is_nil() {
                    return Err(Error::InvalidInput);
                }
                Ok(format!(
                    "project.learning.memory-control.v1.{project}.{proposal}"
                ))
            }
            Self::ExternalReadGrant {
                project,
                connection,
            }
            | Self::GitHubPublicationGrant {
                project,
                connection,
            } => {
                if project.is_nil() || connection.is_nil() {
                    return Err(Error::InvalidInput);
                }
                Ok(format!(
                    "{}.{project}.{connection}",
                    if matches!(self, Self::ExternalReadGrant { .. }) {
                        "project.external.grant.v1"
                    } else {
                        "project.github.publish.grant.v1"
                    }
                ))
            }
        }
    }
    fn bootstrap(&self) -> Result<String> {
        Ok(format!(
            "{PREFIX}{}.{}",
            self.domain(),
            hash(self.selected()?.as_bytes())
        ))
    }
    fn command(&self, original: Uuid) -> Result<String> {
        Ok(match self {
            Self::Admission => format!("native-admission-bootstrap:v1:{original}"),
            Self::ProviderConnections => {
                format!("native-provider-connections-bootstrap:v1:{original}")
            }
            Self::LearningMemoryControl { .. } => format!("learning-memory-control:v1:{original}"),
            Self::ExternalReadGrant { .. } => format!("external-grant:v1:{original}:record:1"),
            Self::GitHubPublicationGrant { .. } => {
                format!("github-publication-grant:v1:{original}:record:1")
            }
            Self::ProjectLifecycle { .. }
            | Self::DesktopActiveProject
            | Self::DesktopProjectCatalog
            | Self::DesktopProjectArchive { .. }
            | Self::ArtifactCheckRequests { .. }
            | Self::CanonicalChatEvidence { .. }
            | Self::LearningEvaluation { .. }
            | Self::LearningProposal { .. }
            | Self::NativeQualification { .. }
            | Self::LearningReviewSettings { .. }
            | Self::LearningReviewQuota { .. }
            | Self::LearningReviewJob { .. }
            | Self::LearningReviewScheduler => return Err(Error::InvalidInput),
        })
    }
    fn attribution(&self) -> InventoryAttribution {
        match self {
            // Desktop currentness has no initializer; its actual attribution
            // is authenticated from the selected original in the closed reader.
            Self::Admission
            | Self::ProviderConnections
            | Self::DesktopActiveProject
            | Self::DesktopProjectCatalog
            | Self::LearningReviewScheduler => app(),
            Self::ProjectLifecycle { project }
            | Self::DesktopProjectArchive { project }
            | Self::ArtifactCheckRequests { project }
            | Self::ExternalReadGrant { project, .. }
            | Self::GitHubPublicationGrant { project, .. }
            | Self::LearningMemoryControl { project, .. }
            | Self::CanonicalChatEvidence { project, .. }
            | Self::LearningEvaluation { project }
            | Self::LearningProposal { project, .. }
            | Self::NativeQualification { project, .. }
            | Self::LearningReviewSettings { project }
            | Self::LearningReviewQuota { project }
            | Self::LearningReviewJob { project, .. } => {
                InventoryAttribution::project(project.to_string())
            }
        }
    }
}
fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
fn app() -> InventoryAttribution {
    InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    }
}
pub(crate) fn stamp(c: &Connection) -> Result<(u64, u64)> {
    Ok((
        c.query_row("PRAGMA data_version", [], |r| r.get(0))?,
        c.total_changes(),
    ))
}
struct Budget {
    at: Instant,
    bytes: usize,
}
impl Budget {
    fn new() -> Self {
        Self {
            at: Instant::now(),
            bytes: 0,
        }
    }
    fn charge(&mut self, n: usize) -> Result<()> {
        self.bytes = self.bytes.checked_add(n).ok_or(Error::InvalidInput)?;
        if self.bytes > 32 * 1024 * 1024 || self.at.elapsed() > Duration::from_secs(5) {
            #[cfg(any(test, feature = "fault-injection"))]
            let _ = std::io::Write::write_fmt(&mut std::io::stderr(), format_args!(
                "project selection namespace budget refused: bytes={} byte_limit_exceeded={} elapsed_micros={}\n",
                self.bytes,
                self.bytes > 32 * 1024 * 1024,
                self.at.elapsed().as_micros()
            ));
            return Err(Error::InvalidInput);
        }
        evidence_read_budget::charge(n).map_err(Into::into)
    }
}
pub struct NativeNamespaceCensus {
    instance: Uuid,
    stamp: (u64, u64),
    selection: NativeNamespaceSelection,
    original: Uuid,
    scan: namespace::Scan,
    interrupted: bool,
    consumed: bool,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NativeNamespaceProgress {
    pub complete: bool,
    pub interrupted: bool,
    pub original_records: u64,
    pub physical_rows: u64,
    pub namespace_writes: u64,
    pub coverage_digest: String,
}
impl NativeNamespaceCensus {
    pub fn progress(&self) -> Result<NativeNamespaceProgress> {
        Ok(NativeNamespaceProgress {
            complete: !self.interrupted && !self.consumed && self.scan.complete()?,
            interrupted: self.interrupted || self.consumed,
            original_records: self.scan.originals(),
            physical_rows: self.scan.rows(),
            namespace_writes: self.scan.namespace_writes(),
            coverage_digest: self.scan.digest().into(),
        })
    }
}
/// Original committed metadata only. Loading this never reconstructs a census,
/// unused identity, live creation witness, dispatch permit or grant owner.
pub struct NativeNamespaceReceipt {
    pub original: Uuid,
    pub projection: Projection,
    pub result: CommitResult,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Bootstrap {
    format: u32,
    domain: String,
    selected_key_digest: String,
    store_instance: Uuid,
    original: Uuid,
    source_digest: String,
    original_records: u64,
    physical_rows: u64,
    recipe_digest: String,
    guards: Vec<ProjectionGuard>,
}
/// Only this module can construct the exact reserved companion permit.
pub(crate) struct Permit {
    fingerprint: String,
}
pub(crate) fn check_reserved(
    key: &str,
    updates: &[&ProjectionUpdate],
    fingerprint: &str,
    permit: Option<&Permit>,
) -> Result<()> {
    let selected = key.starts_with(PREFIX)
        || key == memory_activation::KEY
        || key == provider_connections::KEY
        || updates.iter().any(|u| {
            u.key.starts_with(PREFIX)
                || u.key == memory_activation::KEY
                || u.key == provider_connections::KEY
        });
    if selected != permit.is_some() || permit.is_some_and(|p| p.fingerprint != fingerprint) {
        return Err(Error::InvalidInput);
    }
    Ok(())
}
impl Store {
    pub fn begin_native_namespace_census_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        selection: NativeNamespaceSelection,
        original: Uuid,
    ) -> Result<NativeNamespaceCensus> {
        self.validate_dispatch_guard(gate)?;
        if original.is_nil() || original.get_version_num() != 4 {
            return Err(Error::InvalidInput);
        }
        if matches!(
            selection,
            NativeNamespaceSelection::ProjectLifecycle { .. }
                | NativeNamespaceSelection::DesktopActiveProject
                | NativeNamespaceSelection::DesktopProjectCatalog
                | NativeNamespaceSelection::DesktopProjectArchive { .. }
                | NativeNamespaceSelection::CanonicalChatEvidence { .. }
                | NativeNamespaceSelection::LearningEvaluation { .. }
                | NativeNamespaceSelection::LearningProposal { .. }
                | NativeNamespaceSelection::NativeQualification { .. }
                | NativeNamespaceSelection::LearningReviewSettings { .. }
                | NativeNamespaceSelection::LearningReviewQuota { .. }
                | NativeNamespaceSelection::LearningReviewJob { .. }
                | NativeNamespaceSelection::LearningReviewScheduler
        ) {
            return Err(Error::InvalidInput);
        }
        let selected = selection.selected()?;
        let bootstrap = selection.bootstrap()?;
        let mut c = self.lock()?;
        let before = stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = Budget::new();
        let scan = namespace::Scan::capture(&tx, &self.key, &selected, &bootstrap, &mut |n| {
            budget.charge(n)
        })?;
        budget.charge(0)?;
        tx.commit()?;
        if stamp(&c)? != before {
            return Err(Error::IntegrityFailed);
        }
        Ok(NativeNamespaceCensus {
            instance: self.archive_instance,
            stamp: before,
            selection,
            original,
            scan,
            interrupted: false,
            consumed: false,
        })
    }
    pub fn advance_native_namespace_census_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        run: &mut NativeNamespaceCensus,
    ) -> Result<NativeNamespaceProgress> {
        self.validate_dispatch_guard(gate)?;
        if run.interrupted
            || run.consumed
            || run.instance != self.archive_instance
            || run.scan.complete()?
        {
            return Err(Error::InvalidInput);
        }
        run.interrupted = true;
        let mut c = self.lock()?;
        if stamp(&c)? != run.stamp {
            return Err(Error::IntegrityFailed);
        }
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = Budget::new();
        run.scan
            .advance(&tx, &self.key, &mut |n| budget.charge(n))?;
        budget.charge(0)?;
        tx.commit()?;
        if stamp(&c)? != run.stamp {
            return Err(Error::IntegrityFailed);
        }
        run.interrupted = false;
        run.progress()
    }
    pub fn initialize_empty_admission_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        run: &mut NativeNamespaceCensus,
        guards: &[ProjectionGuard],
    ) -> Result<NativeNamespaceReceipt> {
        if run.selection != NativeNamespaceSelection::Admission {
            return Err(Error::InvalidInput);
        }
        let value = serde_json::json!({"revision":1,"lastCommandDigest":hash(serde_json::to_vec(&("CodeSwitchOS/native-admission-bootstrap/v1",run.original,run.scan.digest()))?.as_slice()),"policies":{},"accountLimits":{},"profiles":{},"acknowledgments":{},"attempts":{}});
        self.initialize_native_namespace(gate, run, &value, guards, &mut |_| Ok(()))
    }
    pub fn initialize_external_read_grant_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        run: &mut NativeNamespaceCensus,
        value: &Value,
        guards: &[ProjectionGuard],
    ) -> Result<NativeNamespaceReceipt> {
        if !matches!(
            run.selection,
            NativeNamespaceSelection::ExternalReadGrant { .. }
        ) {
            return Err(Error::InvalidInput);
        }
        validate_grant(run, value, guards)?;
        self.initialize_native_namespace(gate, run, value, guards, &mut |_| Ok(()))
    }
    pub fn initialize_github_publication_grant_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        run: &mut NativeNamespaceCensus,
        value: &Value,
        guards: &[ProjectionGuard],
    ) -> Result<NativeNamespaceReceipt> {
        if !matches!(
            run.selection,
            NativeNamespaceSelection::GitHubPublicationGrant { .. }
        ) {
            return Err(Error::InvalidInput);
        }
        validate_grant(run, value, guards)?;
        self.initialize_native_namespace(gate, run, value, guards, &mut |_| Ok(()))
    }
    fn initialize_native_namespace(
        &self,
        gate: &DispatchGuard<'_>,
        run: &mut NativeNamespaceCensus,
        value: &Value,
        guards: &[ProjectionGuard],
        observer: &mut impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<NativeNamespaceReceipt> {
        self.initialize_native_namespace_with_provider(gate, run, value, guards, None, observer)
    }
    #[allow(clippy::too_many_arguments)]
    fn initialize_native_namespace_with_provider(
        &self,
        gate: &DispatchGuard<'_>,
        run: &mut NativeNamespaceCensus,
        value: &Value,
        guards: &[ProjectionGuard],
        provider: Option<provider_connections::Authority>,
        observer: &mut impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<NativeNamespaceReceipt> {
        self.validate_dispatch_guard(gate)?;
        if matches!(run.selection, NativeNamespaceSelection::ProviderConnections)
            != provider.is_some()
        {
            return Err(Error::InvalidInput);
        }
        if run.interrupted || run.consumed || run.instance != self.archive_instance {
            return Err(Error::InvalidInput);
        }
        // No error, panic or lost commit acknowledgment can reuse this owner.
        run.consumed = true;
        if !run.scan.complete()?
            || run.scan.namespace_writes() != 0
            || serde_json::to_vec(value)?.len() > MAX_VALUE
            || guards.is_empty()
            || guards.len() > 16
            || !guards
                .iter()
                .any(|g| g.key == CORE && g.expected_revision > 0)
            || guards.windows(2).any(|w| w[0].key >= w[1].key)
        {
            return Err(Error::InvalidInput);
        }
        let mut c = self.lock()?;
        if stamp(&c)? != run.stamp {
            return Err(Error::IntegrityFailed);
        }
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if stamp(&tx)? != run.stamp {
            return Err(Error::IntegrityFailed);
        }
        if let Some(authority) = &provider {
            authority.validate_initialization(&tx, &self.key, run, value)?;
        }
        let selected = run.selection.selected()?;
        let control = run.selection.bootstrap()?;
        let command = run.selection.command(run.original)?;
        let mut budget = Budget::new();
        budget.charge(MAX_VALUE)?;
        if occupied_original(&tx, &selected, &command, &mut budget)? {
            return Err(Error::IdempotencyConflict);
        }
        let recipe_digest = hash(&serde_json::to_vec(&(
            "CodeSwitchOS/native-namespace-recipe/v1",
            &selected,
            &command,
            value,
            guards,
        ))?);
        let record = Bootstrap {
            format: 1,
            domain: run.selection.domain().into(),
            selected_key_digest: hash(selected.as_bytes()),
            store_instance: run.instance,
            original: run.original,
            source_digest: run.scan.digest().into(),
            original_records: run.scan.originals(),
            physical_rows: run.scan.rows(),
            recipe_digest,
            guards: guards.to_vec(),
        };
        let mut updates = vec![ProjectionUpdate {
            key: control.clone(),
            expected_revision: 0,
            value: serde_json::to_value(record)?,
        }];
        if let Some(update) = memory::initial_version(&run.selection, value)? {
            updates.push(update);
        }
        let attribution = memory::attribution(&run.selection, value)?;
        let mut inventory = CommitInventory {
            primary: attribution.clone(),
            command: attribution.clone(),
            events: vec![],
            companions: [(control, app())].into(),
        };
        for update in updates.iter().skip(1) {
            inventory
                .companions
                .insert(update.key.clone(), attribution.clone());
        }
        let prepared = PreparedCommit::new(
            &selected,
            0,
            &command,
            value,
            &[],
            &updates,
            guards,
            Some(&inventory),
            0,
        )?;
        let permit = Permit {
            fingerprint: prepared.namespace_fingerprint().into(),
        };
        budget.charge(prepared.commit_bytes)?;
        let result = prepared
            .with_namespace(permit)
            .apply(&tx, &self.key, observer)?;
        if result.duplicate {
            return Err(Error::IntegrityFailed);
        }
        let memory_activation_published = if matches!(
            run.selection,
            NativeNamespaceSelection::LearningMemoryControl { .. }
        ) {
            let control = serde_json::from_value(value.clone())?;
            memory_activation::publish(&tx, &self.key, &control, observer)?
        } else {
            false
        };
        if let Some(authority) = &provider {
            provider_connections::publish(
                &tx, &self.key, &command, 1, value, guards, authority, observer,
            )?;
        }
        budget.charge(0)?;
        observer(observation::CommitBoundary::BeforeCommit)?;
        tx.commit()?;
        self.seed_namespace_current_after_initialization(
            &c,
            run,
            &command,
            memory_activation_published,
        );
        observer(observation::CommitBoundary::Committed)?;
        Ok(NativeNamespaceReceipt {
            original: run.original,
            projection: Projection {
                revision: 1,
                value: value.clone(),
            },
            result,
        })
    }
}
fn validate_grant(
    run: &NativeNamespaceCensus,
    value: &Value,
    guards: &[ProjectionGuard],
) -> Result<()> {
    let (project, connection) = match run.selection {
        NativeNamespaceSelection::ExternalReadGrant {
            project,
            connection,
        }
        | NativeNamespaceSelection::GitHubPublicationGrant {
            project,
            connection,
        } => (project, connection),
        _ => return Err(Error::InvalidInput),
    };
    if value.get("format") != Some(&Value::from(1))
        || value.get("revision") != Some(&Value::from(1))
        || value.get("generation") != Some(&Value::from(1))
        || value.get("original") != Some(&Value::from(run.original.to_string()))
        || value.get("project") != Some(&Value::from(project.to_string()))
        || value.get("connection") != Some(&Value::from(connection.to_string()))
        || value.get("previousDigest") != Some(&Value::Null)
        || value.get("guards") != Some(&serde_json::to_value(guards)?)
        || !valid_rights(&run.selection, value.get("rights"))
        || (matches!(
            run.selection,
            NativeNamespaceSelection::GitHubPublicationGrant { .. }
        ) && value.get("revoked") != Some(&Value::Bool(false)))
    {
        return Err(Error::InvalidInput);
    }
    Ok(())
}
fn valid_rights(selection: &NativeNamespaceSelection, value: Option<&Value>) -> bool {
    let allowed: &[&str] = match selection {
        NativeNamespaceSelection::ExternalReadGrant { .. } => &["files", "issues", "pullRequests"],
        NativeNamespaceSelection::GitHubPublicationGrant { .. } => {
            &["draftPullRequest", "newBranch"]
        }
        NativeNamespaceSelection::Admission
        | NativeNamespaceSelection::ProjectLifecycle { .. }
        | NativeNamespaceSelection::DesktopActiveProject
        | NativeNamespaceSelection::DesktopProjectCatalog
        | NativeNamespaceSelection::DesktopProjectArchive { .. }
        | NativeNamespaceSelection::ArtifactCheckRequests { .. }
        | NativeNamespaceSelection::ProviderConnections
        | NativeNamespaceSelection::LearningMemoryControl { .. }
        | NativeNamespaceSelection::CanonicalChatEvidence { .. }
        | NativeNamespaceSelection::LearningEvaluation { .. }
        | NativeNamespaceSelection::LearningProposal { .. }
        | NativeNamespaceSelection::NativeQualification { .. }
        | NativeNamespaceSelection::LearningReviewSettings { .. }
        | NativeNamespaceSelection::LearningReviewQuota { .. }
        | NativeNamespaceSelection::LearningReviewJob { .. }
        | NativeNamespaceSelection::LearningReviewScheduler => return false,
    };
    let Some(rights) = value.and_then(Value::as_array) else {
        return false;
    };
    !rights.is_empty()
        && rights.len() <= allowed.len()
        && rights
            .iter()
            .all(|v| v.as_str().is_some_and(|s| allowed.contains(&s)))
        && rights.windows(2).all(|w| w[0].as_str() < w[1].as_str())
}
fn occupied_original(
    c: &Connection,
    selected: &str,
    command: &str,
    b: &mut Budget,
) -> Result<bool> {
    // The completed full source proof establishes target namespace absence.
    // Exact existing original/private witnesses additionally prevent collision.
    b.charge(512)?;
    if c.query_row(
        "SELECT EXISTS(SELECT 1 FROM commands WHERE command_id=?1)",
        [command],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(true);
    }
    execution_receipts::fixed_original_evidence_present(c, selected, command, &mut |n| b.charge(n))
}

impl Store {
    /// Exact protected original metadata. A missing descriptor never reconstructs
    /// a completed scan, and an occupied damaged command never becomes unused.
    pub fn read_native_namespace_initialization_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        selection: NativeNamespaceSelection,
        original: Uuid,
    ) -> Result<Option<NativeNamespaceReceipt>> {
        self.validate_dispatch_guard(gate)?;
        if matches!(
            selection,
            NativeNamespaceSelection::ProjectLifecycle { .. }
                | NativeNamespaceSelection::DesktopActiveProject
                | NativeNamespaceSelection::DesktopProjectCatalog
                | NativeNamespaceSelection::DesktopProjectArchive { .. }
                | NativeNamespaceSelection::LearningMemoryControl { .. }
                | NativeNamespaceSelection::ArtifactCheckRequests { .. }
                | NativeNamespaceSelection::CanonicalChatEvidence { .. }
                | NativeNamespaceSelection::LearningEvaluation { .. }
                | NativeNamespaceSelection::LearningProposal { .. }
                | NativeNamespaceSelection::NativeQualification { .. }
                | NativeNamespaceSelection::LearningReviewSettings { .. }
                | NativeNamespaceSelection::LearningReviewQuota { .. }
                | NativeNamespaceSelection::LearningReviewJob { .. }
                | NativeNamespaceSelection::LearningReviewScheduler
        ) {
            // Its fixed original includes the immutable revision companion and
            // must be authenticated by that domain's closed reader.
            return Err(Error::InvalidInput);
        }
        self.read_native_namespace_initialization(gate, selection, original)
    }
    fn read_native_namespace_initialization(
        &self,
        gate: &DispatchGuard<'_>,
        selection: NativeNamespaceSelection,
        original: Uuid,
    ) -> Result<Option<NativeNamespaceReceipt>> {
        self.validate_dispatch_guard(gate)?;
        if original.is_nil() || original.get_version_num() != 4 {
            return Err(Error::InvalidInput);
        }
        let selected = selection.selected()?;
        let control = selection.bootstrap()?;
        let command = selection.command(original)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut b = Budget::new();
        b.charge(1024)?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM commands WHERE command_id=?1)",
            [&command],
            |r| r.get::<_, bool>(0),
        )? {
            if occupied_original(&tx, &selected, &command, &mut b)? {
                return Err(Error::IntegrityFailed);
            }
            tx.commit()?;
            return Ok(None);
        }
        // This is original-only recovery, including after a later primary.
        // The exact primary/companion/private recipe is authenticated below;
        // byte accounting must not require revision one to remain current.
        original_companion::charge_original(&tx, &selected, &command, &mut |n| b.charge(n))?;
        let proof = inventory::authenticated_command_projection_in(&tx, &selected, &command)?
            .ok_or(Error::IntegrityFailed)?;
        if proof.result.revision != 1 || proof.ownership != selection.attribution().ownership {
            return Err(Error::IntegrityFailed);
        }
        b.charge(512)?;
        let length: usize = tx
            .query_row(
                "SELECT length(CAST(value_json AS BLOB)) FROM projections WHERE projection_key=?1",
                [&control],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Error::IntegrityFailed)?;
        if length > MAX_VALUE {
            return Err(Error::InvalidInput);
        }
        b.charge(length)?;
        let (revision, bytes): (u64, String) = tx.query_row(
            "SELECT revision,value_json FROM projections WHERE projection_key=?1",
            [&control],
            |r| Ok((r.get(0)?, bounded_text(r, 1, MAX_VALUE)?)),
        )?;
        let record: Bootstrap = serde_json::from_str(&bytes)?;
        if revision != 1
            || record.format != 1
            || record.domain != selection.domain()
            || record.selected_key_digest != hash(selected.as_bytes())
            || record.original != original
            || record.store_instance.is_nil()
            || record.source_digest.len() != 64
            || !record
                .source_digest
                .bytes()
                .all(|v| v.is_ascii_hexdigit() && !v.is_ascii_uppercase())
            || record.guards.is_empty()
            || record.guards.len() > 16
            || !record
                .guards
                .iter()
                .any(|g| g.key == CORE && g.expected_revision > 0)
            || record.guards.windows(2).any(|w| w[0].key >= w[1].key)
            || record.recipe_digest
                != hash(&serde_json::to_vec(&(
                    "CodeSwitchOS/native-namespace-recipe/v1",
                    &selected,
                    &command,
                    &proof.projection,
                    &record.guards,
                ))?)
        {
            return Err(Error::IntegrityFailed);
        }
        let bootstrap_value = serde_json::to_value(&record)?;
        let companion = Projection {
            revision,
            value: bootstrap_value.clone(),
        };
        original_companion::authenticate(
            &tx,
            &self.key,
            &selected,
            &command,
            &control,
            &companion,
            &mut |n| b.charge(n),
        )?;
        let projection = Projection {
            revision: 1,
            value: proof.projection,
        };
        original_companion::authenticate_primary(
            &tx,
            &self.key,
            &selected,
            &command,
            &projection,
            &mut |n| b.charge(n),
        )?;
        let mut updates = vec![ProjectionUpdate {
            key: control.clone(),
            expected_revision: 0,
            value: bootstrap_value,
        }];
        if let Some(update) = memory::initial_version(&selection, &projection.value)? {
            original_companion::authenticate(
                &tx,
                &self.key,
                &selected,
                &command,
                &update.key,
                &Projection {
                    revision: 1,
                    value: update.value.clone(),
                },
                &mut |n| b.charge(n),
            )?;
            updates.push(update);
        }
        let attribution = memory::attribution(&selection, &projection.value)?;
        let mut inventory = CommitInventory {
            primary: attribution.clone(),
            command: attribution.clone(),
            events: vec![],
            companions: [(control, app())].into(),
        };
        for update in updates.iter().skip(1) {
            inventory
                .companions
                .insert(update.key.clone(), attribution.clone());
        }
        let prepared = PreparedCommit::new(
            &selected,
            0,
            &command,
            &projection.value,
            &[],
            &updates,
            &record.guards,
            Some(&inventory),
            0,
        )?;
        execution_receipts::authenticate_guarded_witness_charged(
            &tx,
            &self.key,
            &prepared,
            &mut |n| b.charge(n),
        )?;
        b.charge(0)?;
        tx.commit()?;
        Ok(Some(NativeNamespaceReceipt {
            original,
            projection,
            result: proof.result,
        }))
    }
}

fn bounded_text(
    row: &rusqlite::Row<'_>,
    column: usize,
    maximum: usize,
) -> rusqlite::Result<String> {
    let value = row.get_ref(column)?.as_str()?;
    if value.len() > maximum {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(value.to_owned())
}
#[cfg(test)]
#[path = "namespace_initialization_tests.rs"]
mod tests;

#[path = "namespace_current.rs"]
pub(crate) mod current;

#[path = "namespace_learning_memory.rs"]
pub(crate) mod memory;

#[path = "namespace_memory_activation.rs"]
pub(crate) mod memory_activation;

#[path = "namespace_provider_connections.rs"]
pub(crate) mod provider_connections;

#[path = "namespace_artifact_checks.rs"]
mod artifact_checks;
