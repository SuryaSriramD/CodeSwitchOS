use super::*;
use crate::project_checks::{
    CheckCatalogItem, CheckDefinition, CheckStatus, CheckTarget, ProjectCheckCatalogRequest,
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerCheckResult {
    pub check_id: Uuid,
    pub definition_hash: String,
    pub authorization_generation: u64,
    pub title: String,
    pub exit_code: Option<i32>,
    pub output: String,
    pub passed: bool,
    pub settled: bool,
}
pub struct PeerCheckExecution {
    pub check_id: Uuid,
    pub definition_hash: String,
    pub authorization_generation: u64,
    pub definition: CheckDefinition,
}
/// Original native owner; a persisted result cannot reconstruct this token.
pub struct PreparedPeerChecks {
    pub id: Uuid,
    pub root: PathBuf,
    pub checks: Vec<PeerCheckExecution>,
    writer: DirectChatWriter,
    baseline_commit: String,
    project: Uuid,
    digest: String,
}
fn approved(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
) -> Result<Vec<CheckCatalogItem>> {
    let selected = service.snapshot()?;
    let catalog = service.project_check_catalog(
        session,
        &ProjectCheckCatalogRequest {
            expected_project_id: project,
            expected_project_revision: selected.revision,
        },
    )?;
    Ok(catalog
        .checks
        .into_iter()
        .filter(|item| {
            item.status == CheckStatus::Approved
                && item.version.definition.target == CheckTarget::Integration
        })
        .collect())
}
pub(super) fn require_current_passes(
    service: &CoordinatorService,
    session: &CoreSession,
    record: &Record,
) -> Result<()> {
    for check in approved(service, session, record.view.project_id)? {
        if !record.check_results.iter().any(|r| {
            r.check_id == check.check_id
                && r.definition_hash == check.version.hash
                && r.authorization_generation == check.authorization_generation
                && r.passed
                && r.settled
                && r.exit_code == Some(0)
        }) {
            return Err(invalid(
                "Run the currently approved integration checks before applying this review.",
            ));
        }
    }
    Ok(())
}
impl CoordinatorService {
    /// Native startup/read reconciliation calls this only after establishing that
    /// the current process has no retained subprocess owner for this review.
    /// The old writer stays fenced; this transition never authorizes retry.
    pub fn mark_peer_checks_interrupted(
        &self,
        session: &CoreSession,
        project: Uuid,
        id: Uuid,
    ) -> Result<()> {
        let mut record = load_project_record(self, session, project, id)?;
        if record.view.phase == "checking" {
            record.view.phase = "recoveryRequired".into();
            record.view.message="The check owner was interrupted. Its retained copy needs inspection; no automatic retry or apply is permitted.".into();
            save(self, session, &mut record, None)?;
        }
        Ok(())
    }

    pub fn begin_peer_integration_checks(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        project: Uuid,
        id: Uuid,
        digest: &str,
        app_parent: &Path,
    ) -> Result<PreparedPeerChecks> {
        let mut record = load_bound(self, session, project, id)?;
        if record.view.phase != "ready" || record.view.digest.as_deref() != Some(digest) {
            return Err(invalid("Choose a ready, unchanged integration review."));
        }
        let checks = approved(self, session, project)?;
        if checks.is_empty() {
            return Err(invalid(
                "Configure and approve at least one integration check in Workspace tools first.",
            ));
        }
        if checks
            .iter()
            .any(|c| !c.version.definition.required_environment_names.is_empty())
        {
            return Err(invalid("This check requires environment values. This isolated check profile exposes only a private HOME, TMPDIR and fixed tool PATH."));
        }
        let target = read_snapshot(blobs, &record.target)?;
        let merge = rebuild(blobs, &record, &target)?;
        let parent = private_parent(app_parent, target.source_root())?;
        self.verify_managed_root(&parent)?;
        record.view.phase = "checking".into();
        record.view.message = "Preparing a disposable copy for approved project checks.".into();
        record.check_results.clear();
        save(self, session, &mut record, None)?;
        let preparation = (|| {
            let snapshot = materialize_merge(self, session, &mut record, &parent, &merge)?;
            let baseline = capture_baseline(snapshot.source_root(), limits()).map_err(fail)?;
            let destination = parent.join(format!("checks-{}", Uuid::new_v4()));
            record.view.message = format!("Preparing check copy {}", destination.display());
            save(self, session, &mut record, None)?;
            let fresh = codeswitch_workspace::agent_copy::provision_copy(&baseline, &destination)
                .map_err(fail)?;
            let baseline_commit = fresh.repository().baseline_commit.clone();
            let copy = self.register_integration_working_copy(
                session,
                &record.target_binding,
                &baseline,
                fresh,
            )?;
            let writer =
                self.reserve_working_copy_writer(session, &copy.binding, Uuid::new_v4())?;
            Ok(PreparedPeerChecks {
                id,
                root: copy.root,
                checks: checks
                    .into_iter()
                    .map(|c| PeerCheckExecution {
                        check_id: c.check_id,
                        definition_hash: c.version.hash,
                        authorization_generation: c.authorization_generation,
                        definition: c.version.definition,
                    })
                    .collect(),
                writer,
                baseline_commit,
                project,
                digest: digest.into(),
            })
        })();
        if let Err(error) = &preparation {
            record.view.phase = "recoveryRequired".into();
            record.view.message=format!("Check preparation stopped: {error}. Refresh retained state; no automatic retry occurs.");
            let _ = save(self, session, &mut record, None);
        }
        preparation
    }
    pub fn peer_integration_check_preflight(
        &self,
        session: &CoreSession,
        owner: &PreparedPeerChecks,
        check: &PeerCheckExecution,
    ) -> Result<()> {
        self.verify_managed_root(&owner.root)?;
        self.project_activity_writer(session, &owner.writer)?;
        let record = load_bound(self, session, owner.project, owner.id)?;
        if record.view.phase != "checking" || record.view.digest.as_deref() != Some(&owner.digest) {
            return Err(invalid("The check owner changed."));
        }
        if !approved(self, session, owner.project)?.iter().any(|c| {
            c.check_id == check.check_id
                && c.version.hash == check.definition_hash
                && c.authorization_generation == check.authorization_generation
                && c.version.definition == check.definition
        }) {
            return Err(invalid(
                "The configured check was changed, disabled or revoked before launch.",
            ));
        }
        Ok(())
    }
    pub fn finish_peer_integration_checks(
        &self,
        session: &CoreSession,
        owner: &PreparedPeerChecks,
        results: Vec<PeerCheckResult>,
        settled: bool,
    ) -> Result<PeerIntegrationView> {
        self.verify_managed_root(&owner.root)?;
        self.project_activity_writer(session, &owner.writer)?;
        let mut record = load_bound(self, session, owner.project, owner.id)?;
        if record.view.phase != "checking" || record.view.digest.as_deref() != Some(&owner.digest) {
            return Err(invalid("The check owner changed."));
        }
        let unchanged = (|| {
            let engine = source_control::GitEngine::discover().map_err(fail)?;
            let repo = engine.open(&owner.root).map_err(fail)?;
            let status = engine.status(&repo).map_err(fail)?;
            Ok::<_, Error>(
                status.head.as_deref() == Some(&owner.baseline_commit)
                    && status.entries.iter().all(|e| e.index_status == "?"),
            )
        })();
        let unchanged = unchanged.unwrap_or(false);
        if results.len() > owner.checks.len()
            || results.iter().any(|r| {
                !owner.checks.iter().any(|c| {
                    c.check_id == r.check_id
                        && c.definition_hash == r.definition_hash
                        && c.authorization_generation == r.authorization_generation
                })
            })
            || results
                .iter()
                .map(|r| r.check_id)
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != results.len()
            || results
                .iter()
                .any(|r| r.passed && (!r.settled || r.exit_code != Some(0)))
        {
            return Err(invalid("Check results do not match the admitted commands."));
        }
        record.check_results = results;
        record
            .view
            .checks
            .retain(|text| text != "Project build and test commands have not been run.");
        if !unchanged {
            for result in &mut record.check_results {
                result.passed = false;
            }
            record.view.checks.push("Checks changed tracked candidate files; their results cannot certify the reviewed content.".into());
        }
        for result in &record.check_results {
            record.view.checks.push(format!(
                "{}: {} (exit {}). {}",
                result.title,
                if result.passed { "passed" } else { "failed" },
                result
                    .exit_code
                    .map_or("unavailable".into(), |code| code.to_string()),
                result.output
            ));
        }
        record.view.phase = if settled { "ready" } else { "recoveryRequired" }.into();
        record.view.message=if settled{"The configured check run settled. Missing or failed results prevent applying this review."}else{"A check process could not be fully settled. Its copy remains reserved; no retry or apply is permitted."}.into();
        save(self, session, &mut record, Some(&owner.writer))?;
        self.finish_direct_chat_writer(session, &owner.writer, settled)?;
        Ok(record.view)
    }
}
