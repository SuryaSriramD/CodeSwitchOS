//! Reviewed integration of completed peer repositories. No fixed team or
//! supervisor approval is involved. Captured bytes and every application claim
//! live in encrypted storage; renderer IDs never become filesystem authority.
use crate::{
    execution::{direct_chat::DirectChatWriter, CoreSession},
    project_activity::RunPhase,
    service::CoordinatorService,
    working_copy::{self, WorkingCopyBinding},
    Error, Result,
};
use codeswitch_storage::{BlobRef, BlobStore, ProjectionGuard};
use codeswitch_workspace::{
    agent_copy::{capture_baseline, AgentBaseline},
    *,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fs::{File, OpenOptions},
    os::{
        fd::AsFd,
        unix::fs::{OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};
use uuid::Uuid;

const INDEX: &str = "project.peer-integrations.v1";
const MAX_CANDIDATES: usize = 128;
#[path = "peer_integration_checks.rs"]
mod checks;
pub use checks::{PeerCheckExecution, PeerCheckResult, PreparedPeerChecks};
fn limits() -> SnapshotLimits {
    SnapshotLimits {
        max_files: 20_000,
        max_file_bytes: 8 * 1024 * 1024,
        max_total_bytes: 48 * 1024 * 1024,
    }
}
fn fail(e: impl std::fmt::Display) -> Error {
    Error::Persistence(e.to_string())
}
fn invalid(message: &str) -> Error {
    Error::InvalidState(message.into())
}
fn key(id: Uuid) -> String {
    format!("project.peer-integration.v1.{id}")
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerIntegrationView {
    pub id: Uuid,
    pub project_id: Uuid,
    pub run_ids: Vec<Uuid>,
    pub phase: String,
    pub digest: Option<String>,
    pub candidate_path: Option<PathBuf>,
    pub changed_paths: Vec<String>,
    pub conflicts: Vec<String>,
    pub checks: Vec<String>,
    pub message: String,
}
#[derive(Serialize, Deserialize)]
struct Record {
    revision: u64,
    view: PeerIntegrationView,
    baseline: WorkingCopyBinding,
    left: Option<BlobRef>,
    right: Option<BlobRef>,
    captures: Vec<BlobRef>,
    target: Option<BlobRef>,
    target_state_token: String,
    target_repository_id: String,
    target_binding: WorkingCopyBinding,
    manifest: Option<Value>,
    before_images: Vec<(String, BlobRef)>,
    before_xattrs: Vec<(String, BlobRef)>,
    claims: Vec<Value>,
    observations: Vec<Value>,
    #[serde(default)]
    check_results: Vec<PeerCheckResult>,
}
#[derive(Default, Serialize, Deserialize)]
struct Index {
    revision: u64,
    ids: Vec<Uuid>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerIntegrationFile {
    pub path: String,
    pub before: Option<String>,
    pub after: Option<String>,
    pub binary: bool,
    pub truncated: bool,
}

impl CoordinatorService {
    pub fn peer_integrations(
        &self,
        session: &CoreSession,
        project_id: Uuid,
    ) -> Result<Vec<PeerIntegrationView>> {
        self.resolve_working_copy(session, project_id, "original")?;
        let index: Index = self
            .store
            .load_projection(INDEX)
            .map_err(fail)?
            .map(|p| serde_json::from_value(p.value))
            .transpose()
            .map_err(fail)?
            .unwrap_or_default();
        let mut views = Vec::new();
        for id in index.ids.iter().rev() {
            let record = load(self, *id)?;
            if record.view.project_id == project_id {
                views.push(record.view);
            }
        }
        Ok(views)
    }

    /// `app_parent` is chosen by the native adapter; it is never an IPC path.
    pub fn prepare_peer_integration(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        project_id: Uuid,
        run_ids: &[Uuid],
        app_parent: &Path,
    ) -> Result<PeerIntegrationView> {
        if run_ids.is_empty()
            || run_ids.len() > 4
            || run_ids.iter().collect::<BTreeSet<_>>().len() != run_ids.len()
        {
            return Err(invalid(
                "Select between one and four distinct completed runs.",
            ));
        }
        let activity = self.project_activity(session, project_id)?;
        let copies = self.managed_agent_copies(session, project_id)?;
        let mut captured = Vec::new();
        let mut bindings = Vec::new();
        let mut baseline: Option<AgentBaseline> = None;
        for run_id in run_ids {
            let run = activity
                .runs
                .iter()
                .find(|r| r.run_id == *run_id && r.phase == RunPhase::Completed)
                .ok_or_else(|| invalid("Only completed runs in this project can be integrated."))?;
            if activity
                .runs
                .iter()
                .any(|r| r.working_copy == run.working_copy && r.created_order > run.created_order)
            {
                return Err(invalid(
                    "This copy has a newer run. Select its latest completed result.",
                ));
            }
            let copy=copies.iter().find(|c|c.binding.as_ref()==Some(&run.working_copy) && c.state=="ready").ok_or_else(||invalid("This run uses the original project, or its independent copy is unavailable."))?;
            let original = self.agent_copy_baseline(session, &run.working_copy)?;
            if baseline.as_ref().is_some_and(|b| {
                b.snapshot().capture_digest().ok() != original.snapshot().capture_digest().ok()
            }) {
                return Err(invalid("These runs were created from different checkpoints. Integrate matching checkpoints together."));
            }
            let writer =
                self.reserve_working_copy_writer(session, &run.working_copy, Uuid::new_v4())?;
            let captured_result = (|| {
                self.project_activity_writer(session, &writer)?;
                let current = self.project_activity(session, project_id)?;
                if current.runs.iter().any(|r| {
                    r.working_copy == run.working_copy && r.created_order > run.created_order
                }) {
                    return Err(invalid("The selected copy was reused during capture."));
                }
                let managed = copy
                    .repository
                    .as_ref()
                    .ok_or_else(|| invalid("Managed repository provenance is missing."))?;
                let held = open_dir(&writer.root_path)?;
                let limit = limits();
                let edited = EditedTreeLimits {
                    max_files: limit.max_files,
                    max_file_bytes: limit.max_file_bytes,
                    max_total_bytes: limit.max_total_bytes,
                    ..EditedTreeLimits::default()
                };
                let stop = VolumeCancellation::default();
                let observed = observe_worker_output_tree(
                    original.snapshot(),
                    managed,
                    held.as_fd(),
                    edited,
                    &stop,
                )
                .map_err(fail)?;
                let output = capture_worker_output(
                    original.snapshot(),
                    managed,
                    held.as_fd(),
                    &observed,
                    edited,
                    &stop,
                )
                .map_err(fail)?;
                self.project_activity_writer(session, &writer)?;
                Ok(output.snapshot().clone())
            })();
            // Capture performs no writes or child processes: a failed read is settled.
            self.finish_direct_chat_writer(session, &writer, true)?;
            let snapshot = captured_result?;
            captured.push(snapshot);
            bindings.push(run.working_copy.clone());
            baseline = Some(original);
        }
        let baseline = baseline.ok_or_else(|| invalid("No baseline was captured."))?;
        let original = self.resolve_working_copy(session, project_id, "original")?;
        let target_writer =
            self.reserve_working_copy_writer(session, &original.binding, Uuid::new_v4())?;
        let target = capture_baseline(&original.root, limits()).map_err(fail);
        self.finish_direct_chat_writer(session, &target_writer, true)?;
        let target = target?;
        let parent = private_parent(app_parent, baseline.snapshot().source_root())?;
        self.verify_managed_root(&parent)?;
        let mut record = Record {
            revision: 0,
            view: PeerIntegrationView {
                id: Uuid::new_v4(),
                project_id,
                run_ids: run_ids.to_vec(),
                phase: "preparing".into(),
                digest: None,
                candidate_path: None,
                changed_paths: vec![],
                conflicts: vec![],
                checks: vec![],
                message: "Preparing immutable completed results.".into(),
            },
            baseline: bindings[0].clone(),
            left: None,
            right: None,
            captures: vec![],
            target: Some(save_snapshot(blobs, target.snapshot())?),
            target_state_token: target.source_state_token().into(),
            target_repository_id: target.repository_id().into(),
            target_binding: original.binding,
            manifest: None,
            before_images: vec![],
            before_xattrs: vec![],
            claims: vec![],
            observations: vec![],
            check_results: vec![],
        };
        for snapshot in &captured {
            record.captures.push(save_snapshot(blobs, snapshot)?);
        }
        create(self, session, &mut record)?;
        let prepared = (|| {
            let mut left = baseline.snapshot().clone();
            for right in &captured {
                let merge = merge_snapshots(
                    baseline.snapshot(),
                    &left,
                    right,
                    SnapshotMergeLimits {
                        snapshot: limits(),
                        ..SnapshotMergeLimits::default()
                    },
                    &VolumeCancellation::default(),
                )
                .map_err(fail)?;
                if record_conflicts(self, session, &mut record, &merge)? {
                    return Ok(());
                }
                left = materialize_merge(self, session, &mut record, &parent, &merge)?;
            }
            // Include the current original as a peer of the combined result.
            // This retains unrelated user edits since the common fork point.
            let combined = merge_snapshots(
                baseline.snapshot(),
                target.snapshot(),
                &left,
                SnapshotMergeLimits {
                    snapshot: limits(),
                    ..SnapshotMergeLimits::default()
                },
                &VolumeCancellation::default(),
            )
            .map_err(fail)?;
            if record_conflicts(self, session, &mut record, &combined)? {
                return Ok(());
            }
            let combined_snapshot =
                materialize_merge(self, session, &mut record, &parent, &combined)?;
            // The application engine's before-images are the reviewed target,
            // never the older peer checkpoint. Both inputs below are immutable.
            let merge = merge_snapshots(
                target.snapshot(),
                target.snapshot(),
                &combined_snapshot,
                SnapshotMergeLimits {
                    snapshot: limits(),
                    ..SnapshotMergeLimits::default()
                },
                &VolumeCancellation::default(),
            )
            .map_err(fail)?;
            record.left = record.target.clone();
            record.right = Some(save_snapshot(blobs, &combined_snapshot)?);
            record.view.digest = Some(merge.digest().into());
            materialize_merge(self, session, &mut record, &parent, &merge)?;
            let candidate = merge
                .candidate()
                .ok_or_else(|| invalid("Merged candidate is missing."))?;
            record.view.changed_paths = changed_paths(target.snapshot(), candidate);
            record.view.checks = vec![
                "Immutable inputs and candidate file integrity passed.".into(),
                "Project build and test commands have not been run.".into(),
            ];
            let whitespace = candidate
                .files()
                .filter(|(path, bytes, _)| {
                    record.view.changed_paths.iter().any(|p| p == path)
                        && std::str::from_utf8(bytes).is_ok_and(|s| {
                            s.lines()
                                .any(|line| line.ends_with(' ') || line.ends_with('\t'))
                        })
                })
                .count();
            record.view.checks.push(if whitespace == 0 {
                "No trailing whitespace in changed text files.".into()
            } else {
                format!("Trailing whitespace found in {whitespace} changed text file(s).")
            });
            record.view.phase = "ready".into();
            record.view.message="Review the exact changed files before applying. Your original branch, index and unrelated edits stay in place.".into();
            save(self, session, &mut record, None)?;
            Ok(())
        })();
        if let Err(error) = prepared {
            record.view.phase = "recoveryRequired".into();
            record.view.message=format!("Preparation stopped: {error}. Retained files are not automatically retried or deleted.");
            let _ = save(self, session, &mut record, None);
            return Err(error);
        }
        Ok(record.view)
    }

    pub fn peer_integration_file(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        project: Uuid,
        id: Uuid,
        path: &str,
    ) -> Result<PeerIntegrationFile> {
        let record = load_bound(self, session, project, id)?;
        if !record.view.changed_paths.iter().any(|p| p == path) {
            return Err(invalid("Choose a file from this integration review."));
        }
        let target = read_snapshot(blobs, &record.target)?;
        let merge = rebuild(blobs, &record, &target)?;
        let before = target
            .files()
            .find(|(p, _, _)| *p == path)
            .map(|(_, b, _)| b);
        let after = merge
            .candidate()
            .and_then(|c| c.files().find(|(p, _, _)| *p == path).map(|(_, b, _)| b));
        let binary = before
            .into_iter()
            .chain(after)
            .any(|b| b.contains(&0) || std::str::from_utf8(b).is_err());
        let truncated = before
            .into_iter()
            .chain(after)
            .any(|b| b.len() > 256 * 1024);
        let preview = |bytes: Option<&[u8]>| {
            bytes.and_then(|b| {
                (!binary)
                    .then(|| String::from_utf8_lossy(&b[..b.len().min(256 * 1024)]).into_owned())
            })
        };
        Ok(PeerIntegrationFile {
            path: path.into(),
            before: preview(before),
            after: preview(after),
            binary,
            truncated,
        })
    }

    pub fn apply_peer_integration(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        project: Uuid,
        id: Uuid,
        expected_digest: &str,
    ) -> Result<PeerIntegrationView> {
        let mut record = load_bound(self, session, project, id)?;
        if record.view.digest.as_deref() != Some(expected_digest) {
            return Err(invalid(
                "The reviewed candidate changed. Open the review again.",
            ));
        }
        if record.view.phase == "applied" {
            return Ok(record.view);
        }
        if record.view.phase != "ready" {
            return Err(invalid(
                "This integration is not ready. Interrupted applications are never replayed.",
            ));
        }
        checks::require_current_passes(self, session, &record)?;
        let target = read_snapshot(blobs, &record.target)?;
        let merge = rebuild(blobs, &record, &target)?;
        let original = self.resolve_working_copy(session, project, "original")?;
        if original.binding != record.target_binding {
            return Err(invalid("The reviewed target folder changed identity."));
        }
        let writer =
            self.reserve_working_copy_writer(session, &original.binding, Uuid::new_v4())?;
        let preparation = (|| {
            verify_target(&record, &target)?;
            prepare_candidate_application(&target, &merge, &VolumeOperationOptions::default())
                .map_err(fail)
        })();
        let mut application = match preparation {
            Ok(value) => value,
            Err(error) => {
                self.finish_direct_chat_writer(session, &writer, true)?;
                return Err(error);
            }
        };
        let retained = (|| {
            record.manifest = Some(serde_json::to_value(application.manifest()).map_err(fail)?);
            for change in &application.manifest().changes {
                if let Some(bytes) = application.before_image(&change.path) {
                    record
                        .before_images
                        .push((change.path.clone(), blobs.put(bytes).map_err(fail)?));
                }
                if let Some(bytes) = application.before_xattrs(&change.path) {
                    record
                        .before_xattrs
                        .push((change.path.clone(), blobs.put(bytes).map_err(fail)?));
                }
            }
            Ok(())
        })();
        if let Err(error) = retained {
            self.finish_direct_chat_writer(session, &writer, true)?;
            return Err(error);
        }
        record.view.phase = "applying".into();
        record.view.message = "Applying the reviewed candidate with retained before-images.".into();
        if let Err(error) = save(self, session, &mut record, Some(&writer)) {
            self.finish_direct_chat_writer(session, &writer, true)?;
            return Err(error);
        }
        let result = (|| {
            let mut journal = Journal {
                service: self,
                session,
                writer: &writer,
                record: &mut record,
            };
            for _ in 0..200_000 {
                if application.advance(&mut journal).map_err(fail)? == ApplicationProgress::Complete
                {
                    return Ok(());
                }
            }
            Err(invalid("Application effect limit exceeded."))
        })();
        match result {
            Ok(()) => {
                record.view.phase = "applied".into();
                record.view.message =
                    "Reviewed files applied. Git staging and commits remain under your control."
                        .into();
                save(self, session, &mut record, Some(&writer))?;
                self.finish_direct_chat_writer(session, &writer, true)?;
            }
            Err(error) => {
                record.view.phase = "recoveryRequired".into();
                record.view.message=format!("Application stopped: {error}. Exact claims and before-images are retained; do not blindly retry.");
                let _ = save(self, session, &mut record, Some(&writer));
                self.finish_direct_chat_writer(session, &writer, false)?;
                return Err(error);
            }
        }
        Ok(record.view)
    }
}

struct Journal<'a> {
    service: &'a CoordinatorService,
    session: &'a CoreSession,
    writer: &'a DirectChatWriter,
    record: &'a mut Record,
}
impl ApplicationJournal for Journal<'_> {
    fn with_claim(
        &mut self,
        claim: &ApplicationClaim,
        effect: &mut ClaimedApplicationEffect<'_>,
    ) -> codeswitch_workspace::Result<()> {
        self.record.claims.push(serde_json::to_value(claim)?);
        save(self.service, self.session, self.record, Some(self.writer))
            .map_err(workspace_error)?;
        // Stage-file byte I/O is outside the global dispatch lock. The durable
        // exclusive writer survives until all observations have been committed.
        self.service
            .project_activity_writer(self.session, self.writer)
            .map_err(workspace_error)?;
        effect.run()
    }
    fn record_observation(
        &mut self,
        observation: &ApplicationObservation,
    ) -> codeswitch_workspace::Result<()> {
        self.record
            .observations
            .push(serde_json::to_value(observation)?);
        save(self.service, self.session, self.record, Some(self.writer)).map_err(workspace_error)
    }
}
fn workspace_error(error: Error) -> codeswitch_workspace::Error {
    codeswitch_workspace::Error::Unsupported(error.to_string())
}
fn load(service: &CoordinatorService, id: Uuid) -> Result<Record> {
    let p = service
        .store
        .load_projection(&key(id))
        .map_err(fail)?
        .ok_or_else(|| invalid("Integration review is unavailable."))?;
    let record: Record = serde_json::from_value(p.value).map_err(fail)?;
    if record.revision != p.revision || record.view.id != id {
        return Err(invalid("Integration record changed identity."));
    }
    Ok(record)
}
fn load_project_record(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
    id: Uuid,
) -> Result<Record> {
    service.resolve_working_copy(session, project, "original")?;
    let record = load(service, id)?;
    if record.view.project_id != project {
        return Err(invalid("Integration belongs to a different project."));
    }
    Ok(record)
}
fn load_bound(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
    id: Uuid,
) -> Result<Record> {
    let record = load_project_record(service, session, project, id)?;
    if let Some(root) = &record.view.candidate_path {
        service.verify_managed_root(root)?;
    }
    Ok(record)
}
fn save(
    service: &CoordinatorService,
    session: &CoreSession,
    record: &mut Record,
    writer: Option<&DirectChatWriter>,
) -> Result<()> {
    let gate = service.store.dispatch_guard().map_err(fail)?;
    let core = working_copy::check_session(service, session)?;
    if let Some(writer) = writer {
        service.project_activity_writer(session, writer)?;
    }
    let expected = record.revision;
    record.revision += 1;
    let result = service
        .store
        .commit_guarded_with_dispatch(
            &gate,
            &key(record.view.id),
            expected,
            &Uuid::new_v4().to_string(),
            &serde_json::to_value(&record).map_err(fail)?,
            &[],
            &[ProjectionGuard {
                key: crate::execution::KEY.into(),
                expected_revision: core,
            }],
        )
        .map_err(fail);
    if result.is_err() {
        record.revision = expected;
    }
    result.map(|_| ())
}
fn create(service: &CoordinatorService, session: &CoreSession, record: &mut Record) -> Result<()> {
    save(service, session, record, None)?;
    let gate = service.store.dispatch_guard().map_err(fail)?;
    let core = working_copy::check_session(service, session)?;
    let mut index: Index = service
        .store
        .load_projection(INDEX)
        .map_err(fail)?
        .map(|p| serde_json::from_value(p.value))
        .transpose()
        .map_err(fail)?
        .unwrap_or_default();
    if index.ids.len() >= MAX_CANDIDATES {
        return Err(invalid("Integration review history is full."));
    }
    let expected = index.revision;
    index.revision += 1;
    index.ids.push(record.view.id);
    service
        .store
        .commit_guarded_with_dispatch(
            &gate,
            INDEX,
            expected,
            &Uuid::new_v4().to_string(),
            &serde_json::to_value(index).map_err(fail)?,
            &[],
            &[ProjectionGuard {
                key: crate::execution::KEY.into(),
                expected_revision: core,
            }],
        )
        .map_err(fail)?;
    Ok(())
}
fn save_snapshot(blobs: &BlobStore, snapshot: &Snapshot) -> Result<BlobRef> {
    let mut bytes = Vec::new();
    snapshot.write_archive(&mut bytes).map_err(fail)?;
    blobs.put(&bytes).map_err(fail)
}
fn read_snapshot(blobs: &BlobStore, reference: &Option<BlobRef>) -> Result<Snapshot> {
    let bytes = blobs
        .get(
            reference
                .as_ref()
                .ok_or_else(|| invalid("Integration inputs are unavailable."))?,
        )
        .map_err(fail)?;
    Snapshot::read_archive(&mut bytes.as_slice(), limits()).map_err(fail)
}
fn rebuild(blobs: &BlobStore, record: &Record, baseline: &Snapshot) -> Result<SnapshotMerge> {
    let left = read_snapshot(blobs, &record.left)?;
    let right = read_snapshot(blobs, &record.right)?;
    let merge = merge_snapshots(
        baseline,
        &left,
        &right,
        SnapshotMergeLimits {
            snapshot: limits(),
            ..SnapshotMergeLimits::default()
        },
        &VolumeCancellation::default(),
    )
    .map_err(fail)?;
    if record.view.digest.as_deref() != Some(merge.digest()) {
        return Err(invalid("Immutable integration inputs changed."));
    }
    Ok(merge)
}
fn changed_paths(before: &Snapshot, after: &MergedSnapshotTree) -> Vec<String> {
    let before = before
        .files()
        .map(|(p, b, x)| (p, (b, x)))
        .collect::<std::collections::BTreeMap<_, _>>();
    let after = after
        .files()
        .map(|(p, b, x)| (p, (b, x)))
        .collect::<std::collections::BTreeMap<_, _>>();
    before
        .keys()
        .chain(after.keys())
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|p| before.get(p) != after.get(p))
        .map(str::to_owned)
        .collect()
}
fn open_dir(path: &Path) -> Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(fail)
}
fn private_parent(path: &Path, source: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(path).map_err(fail)?;
    let metadata = std::fs::symlink_metadata(path).map_err(fail)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(invalid("Integration directory changed."));
    }
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).map_err(fail)?;
    let canonical = path.canonicalize().map_err(fail)?;
    if canonical.starts_with(source) || source.starts_with(&canonical) {
        return Err(invalid(
            "Integration candidates must be outside the original project.",
        ));
    }
    Ok(canonical)
}

fn verify_target(record: &Record, target: &Snapshot) -> Result<()> {
    let engine = source_control::GitEngine::discover().map_err(fail)?;
    let repo = engine.open(target.source_root()).map_err(fail)?;
    if repo.id() != record.target_repository_id
        || engine.status(&repo).map_err(fail)?.state_token != record.target_state_token
        || !target.verify_source().map_err(fail)?.is_clean()
    {
        return Err(invalid("The original project changed after this review. Prepare a fresh review to preserve those changes."));
    }
    Ok(())
}
fn record_conflicts(
    service: &CoordinatorService,
    session: &CoreSession,
    record: &mut Record,
    merge: &SnapshotMerge,
) -> Result<bool> {
    if merge.record().conflicts.is_empty() {
        return Ok(false);
    }
    record.view.conflicts = merge
        .record()
        .conflicts
        .iter()
        .map(|c| format!("{}: {:?}", c.path, c.reasons))
        .collect();
    record.view.phase = "conflicts".into();
    record.view.message="The selected results or original project change the same content. Resolve these files, then prepare a new review.".into();
    save(service, session, record, None)?;
    Ok(true)
}
fn materialize_merge(
    service: &CoordinatorService,
    session: &CoreSession,
    record: &mut Record,
    parent: &Path,
    merge: &SnapshotMerge,
) -> Result<Snapshot> {
    service.verify_managed_root(parent)?;
    let held = open_dir(parent)?;
    let destination_id = Uuid::new_v4();
    record.view.candidate_path = Some(parent.join(format!("integration-{destination_id}")));
    save(service, session, record, None)?;
    let mut owner = RetainedMergedSnapshotMaterializer::from_held_parent(
        parent,
        held.as_fd(),
        destination_id,
        SnapshotMaterializationPolicy::default(),
    )
    .map_err(fail)?;
    let options = VolumeOperationOptions::default();
    let materialized = owner.materialize(merge, &options).map_err(fail)?.clone();
    owner.verify(merge, &options).map_err(fail)?;
    service.verify_managed_root(&materialized.repository.root)?;
    record.view.candidate_path = Some(materialized.repository.root.clone());
    Ok(capture_baseline(&materialized.repository.root, limits())
        .map_err(fail)?
        .snapshot()
        .clone())
}

#[cfg(test)]
#[path = "peer_integration_tests.rs"]
mod tests;
