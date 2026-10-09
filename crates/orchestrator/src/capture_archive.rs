//! Encrypted project baselines. Preparation and commit use Store briefly; publish performs all
//! source traversal outside UI locks; each baseline blob effect holds its lifecycle dispatch gate.
//! A durable manifest precedes blob publication.
//! Records and snapshots grant no execution authority.
pub(crate) mod codec;
mod inventory;
mod journal;
mod lifecycle;
#[cfg(test)]
mod lifecycle_tests;
use crate::{
    execution::{self, CoreSession, ExecutionAuthority},
    service::PROJECTION_KEY,
    Error, Project, Result,
};
use codec::{ChunkReader, ChunkWriter};
use codeswitch_storage::{
    screen_bytes, BlobRef, BlobStore, NewEvent, ProjectionGuard, ProjectionUpdate, Store,
};
use codeswitch_workspace::{
    capture, Snapshot, SnapshotLimits, SNAPSHOT_ARCHIVE_MAX_METADATA_BYTES,
    SNAPSHOT_ARCHIVE_VERSION,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    path::{Component, PathBuf},
};
use uuid::Uuid;

pub const CAPTURE_CHUNK_BYTES: usize = 8 * 1024 * 1024;
const MAX_REQUEST_BYTES: usize = 1024 * 1024;
const MAX_CHUNKS: usize = 515;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CaptureRequest {
    pub command_id: String,
    pub expected_project_id: Uuid,
    pub expected_selection_revision: u64,
    pub selected_paths: Vec<PathBuf>,
    pub limits: SnapshotLimits,
}

/// Authenticated archive references and provenance, never a mount or writer capability.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CaptureRecord {
    pub revision: u64,
    pub capture_id: Uuid,
    pub project_id: Uuid,
    pub source_root: PathBuf,
    pub source_head: Option<String>,
    pub selected_paths: Vec<String>,
    pub snapshot_id: String,
    pub capture_digest: String,
    pub archive_digest: String,
    pub encoded_bytes: u64,
    pub raw_bytes: u64,
    pub file_count: usize,
    pub limits: SnapshotLimits,
    pub chunks: Vec<BlobRef>,
    pub format_version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BaselineSelection {
    pub revision: u64,
    pub project_id: Uuid,
    pub capture_id: Uuid,
    pub snapshot_id: String,
    pub capture_digest: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureReceipt {
    pub capture: CaptureRecord,
    pub selection: BaselineSelection,
    pub duplicate: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredCapture {
    capture: CaptureRecord,
    selection: BaselineSelection,
    request_digest: String,
}

pub struct CaptureArchiveService<'a> {
    store: &'a Store,
}

impl crate::service::CoordinatorService {
    pub fn capture_archives(&self) -> CaptureArchiveService<'_> {
        CaptureArchiveService::new(&self.store)
    }
}

/// Owned and sealed: it cannot be made from renderer JSON, a path or archive references.
struct CaptureIntent {
    request: CaptureRequest,
    project: Project,
    core: CoreSession,
    guards: Vec<ProjectionGuard>,
    lifecycle: Option<lifecycle::Binding>,
    request_digest: String,
    existing: Option<StoredCapture>,
}

/// A sealed intent borrowing Store only for brief durable transitions, never a held database lock.
pub struct CapturePreparation<'a> {
    store: &'a Store,
    intent: CaptureIntent,
    resumed: Option<StoredCapture>,
}

/// Retain this immutable publication for an uncertain-commit retry. Retry never captures again.
pub struct PublishedCapture {
    preparation: CaptureIntent,
    stored: StoredCapture,
    snapshot: Snapshot,
}

impl<'a> CaptureArchiveService<'a> {
    pub fn new(store: &'a Store) -> Self {
        Self { store }
    }

    pub fn prepare(
        &self,
        session: &CoreSession,
        request: &CaptureRequest,
    ) -> Result<CapturePreparation<'a>> {
        validate_request(request)?;
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        let core_guard = self.core_guard(session)?;
        let request_digest = digest(request)?;
        let previous = self.journal(request, &request_digest)?;
        let (project, project_guard) = match self.project(request.expected_project_id) {
            Ok(value) => value,
            Err(error) => {
                // A failed read/decode is not evidence that the project changed. Preserve the
                // exact intent when persistence is uncertain; only a known fence can settle it.
                if !matches!(error, Error::Persistence(_)) {
                    if let Some(previous) = &previous {
                        self.interrupt_journal(&gate, session, previous)?;
                    }
                }
                return Err(error);
            }
        };
        // Receipt lookup deliberately precedes all source filesystem access and selection CAS.
        let existing = self.receipt(request, &request_digest)?;
        if let Some(previous) = previous
            .as_ref()
            .filter(|j| existing.is_none() && j.lifecycle.is_none())
        {
            // An unfinished old recipe cannot gain a newly captured lifecycle.
            // Only authenticate its original metadata and record negative recovery;
            // interrupt_journal binds current Core/project/lifecycle to that write.
            self.interrupt_journal(&gate, session, previous)?;
            return Err(journal::unbound_lifecycle());
        }
        let mut lifecycle = lifecycle::Binding::capture(
            self,
            request.expected_project_id,
            project_guard.clone(),
            core_guard.clone(),
        )?;
        let mut resumed = None;
        let journal = previous;
        if existing.is_none() {
            let actual = self
                .selection(request.expected_project_id)?
                .map_or(0, |s| s.revision);
            inventory::authenticate_selection(self, request.expected_project_id)?;
            if actual != request.expected_selection_revision {
                if let Some(previous) = &journal {
                    self.interrupt_journal(&gate, session, previous)?;
                }
                return Err(Error::StaleRevision {
                    expected: request.expected_selection_revision,
                    actual,
                });
            }
            if let Some(previous) = &journal {
                if previous.project_guard != project_guard
                    || digest(&previous.project)? != digest(&project)?
                {
                    self.interrupt_journal(&gate, session, previous)?;
                    return Err(Error::InvalidState(
                        "The project changed; start a new capture".into(),
                    ));
                }
                lifecycle = previous
                    .lifecycle
                    .clone()
                    .ok_or_else(journal::interrupted)?;
                lifecycle.check(self, request.expected_project_id)?;
                match &previous.phase {
                    journal::CaptureJournalPhase::Publishing(stored) => {
                        resumed = Some(stored.as_ref().clone())
                    }
                    journal::CaptureJournalPhase::Preparing => {
                        self.interrupt_journal(&gate, session, previous)?;
                        return Err(journal::interrupted());
                    }
                    _ => return Err(journal::interrupted()),
                }
            } else {
                self.begin_journal(
                    &gate,
                    session,
                    request,
                    &request_digest,
                    &project,
                    &project_guard,
                    &lifecycle,
                )?;
            }
        }
        Ok(CapturePreparation {
            store: self.store,
            intent: CaptureIntent {
                request: request.clone(),
                project,
                core: session.clone(),
                guards: lifecycle.current_guards(core_guard),
                lifecycle: Some(lifecycle),
                request_digest,
                existing,
            },
            resumed,
        })
    }

    /// Recover the exact completed command without opening source or encrypted content.
    /// Historical acknowledgment remains available after a lifecycle fence; it grants no use.
    pub fn recover_receipt(
        &self,
        session: &CoreSession,
        request: &CaptureRequest,
    ) -> Result<Option<CaptureReceipt>> {
        let dispatch = self.store.dispatch_guard().map_err(persistence)?;
        self.recover_receipt_with_dispatch(&dispatch, session, request)
    }

    pub(crate) fn recover_receipt_with_dispatch(
        &self,
        dispatch: &codeswitch_storage::DispatchGuard<'_>,
        session: &CoreSession,
        request: &CaptureRequest,
    ) -> Result<Option<CaptureReceipt>> {
        self.store
            .validate_dispatch_guard(dispatch)
            .map_err(persistence)?;
        validate_request(request)?;
        self.core_guard(session)?;
        Ok(self
            .receipt(request, &digest(request)?)?
            .map(|stored| receipt(stored, true)))
    }

    /// Read durable metadata only. Call CaptureRecord::open outside the desktop mutex.
    pub fn record(&self, capture_id: Uuid) -> Result<Option<CaptureRecord>> {
        let Some(record) = self
            .store
            .load_projection(&capture_key(capture_id))
            .map_err(persistence)?
        else {
            return Ok(None);
        };
        let stored: StoredCapture = serde_json::from_value(record.value).map_err(persistence)?;
        validate_stored(&stored)?;
        if record.revision != 1 || stored.capture.capture_id != capture_id {
            return Err(integrity());
        }
        Ok(Some(stored.capture))
    }

    pub fn selection(&self, project_id: Uuid) -> Result<Option<BaselineSelection>> {
        let Some(record) = self
            .store
            .load_projection(&selection_key(project_id))
            .map_err(persistence)?
        else {
            return Ok(None);
        };
        let selection: BaselineSelection =
            serde_json::from_value(record.value).map_err(persistence)?;
        if selection.revision == 0
            || selection.revision != record.revision
            || selection.project_id != project_id
        {
            return Err(integrity());
        }
        let capture = self.record(selection.capture_id)?.ok_or_else(integrity)?;
        if !selection_matches(&selection, &capture) {
            return Err(integrity());
        }
        Ok(Some(selection))
    }

    /// Commit the exact publication. Definitively fenced attempts settle their durable intent;
    /// uncertain database errors preserve it for the original request's retry.
    pub fn commit(
        &self,
        session: &CoreSession,
        published: &PublishedCapture,
    ) -> Result<CaptureReceipt> {
        let result = self.commit_inner(session, published);
        if result
            .as_ref()
            .is_err_and(|error| !matches!(error, Error::Persistence(_)))
        {
            if let Err(error @ Error::Persistence(_)) =
                self.interrupt_intent(&published.preparation)
            {
                return Err(error);
            }
        }
        result
    }

    /// Atomically publish immutable capture metadata and the selected baseline. No source/blob IO.
    fn commit_inner(
        &self,
        session: &CoreSession,
        published: &PublishedCapture,
    ) -> Result<CaptureReceipt> {
        let preparation = &published.preparation;
        if session.instance() != preparation.core.instance()
            || session.generation() != preparation.core.generation()
        {
            return Err(Error::Permission(
                "Capture belongs to a different core lifecycle".into(),
            ));
        }
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        self.core_guard(session)?;
        if let Some(existing) = self.receipt(&preparation.request, &preparation.request_digest)? {
            // A concurrently published different source observation must be reopened through prepare,
            // not reported as authenticated by the unrelated publication held by this caller.
            if existing.capture != published.stored.capture
                || existing.selection != published.stored.selection
            {
                return Err(Error::InvalidState(
                    "A different capture committed first; retry to reopen its archive".into(),
                ));
            }
            return Ok(receipt(existing, true));
        }
        // Fresh publication requires the original lifecycle; exact completed metadata above
        // does not open content or recreate effect authority.
        self.check_live_intent(preparation)?;
        self.authenticate_staged_publication(&gate, preparation, &published.stored)?;
        let (_, project_guard) = self.project(preparation.request.expected_project_id)?;
        if project_guard != preparation.guards[0] {
            return Err(Error::StaleRevision {
                expected: preparation.guards[0].expected_revision,
                actual: project_guard.expected_revision,
            });
        }
        if preparation.existing.is_some() {
            return Err(integrity());
        }
        let stored = &published.stored;
        let update = ProjectionUpdate {
            key: selection_key(stored.capture.project_id),
            expected_revision: preparation.request.expected_selection_revision,
            value: serde_json::to_value(&stored.selection).map_err(persistence)?,
        };
        let [journal_update, pending_update] = self.settlement_updates(preparation, stored)?;
        let updates = [update, journal_update, pending_update];
        let inventory =
            inventory::commit_inventory(&preparation.project, Some(stored), &updates, 1)?;
        self.store
            .commit_with_inventory_with_dispatch(
                &gate,
                &capture_key(stored.capture.capture_id),
                0,
                &preparation.request.command_id,
                &serde_json::to_value(stored).map_err(persistence)?,
                &[NewEvent::new(
                    stored.capture.project_id.to_string(),
                    "baselineCaptured",
                    inventory::publication_event(stored),
                )],
                &updates,
                &preparation.guards,
                &inventory,
            )
            .map_err(commit_error)?;
        Ok(receipt(stored.clone(), false))
    }

    fn project(&self, expected: Uuid) -> Result<(Project, ProjectionGuard)> {
        #[derive(Deserialize)]
        struct ProjectionState {
            snapshot: crate::AppSnapshot,
        }
        let record = self
            .store
            .load_projection(PROJECTION_KEY)
            .map_err(persistence)?
            .ok_or_else(|| {
                Error::InvalidState("Create a project before capturing a baseline".into())
            })?;
        let state: ProjectionState = serde_json::from_value(record.value).map_err(persistence)?;
        if state.snapshot.revision != record.revision {
            return Err(integrity());
        }
        let project = state
            .snapshot
            .project
            .filter(|p| p.id == expected.to_string())
            .ok_or_else(|| {
                Error::Permission("The current project changed; refresh baseline selection".into())
            })?;
        if !PathBuf::from(&project.root_path).is_absolute() {
            return Err(integrity());
        }
        Ok((
            project,
            ProjectionGuard {
                key: PROJECTION_KEY.into(),
                expected_revision: record.revision,
            },
        ))
    }
    fn core_guard(&self, session: &CoreSession) -> Result<ProjectionGuard> {
        let state = ExecutionAuthority::new(self.store).snapshot()?;
        if state.core_instance != Some(session.instance())
            || state.core_generation != session.generation()
        {
            return Err(Error::Permission(
                "Capture core session was superseded".into(),
            ));
        }
        Ok(ProjectionGuard {
            key: execution::KEY.into(),
            expected_revision: state.revision,
        })
    }
    fn receipt(
        &self,
        request: &CaptureRequest,
        request_digest: &str,
    ) -> Result<Option<StoredCapture>> {
        let id = capture_id(request);
        let Some(value) = self
            .store
            .load_command_projection(&capture_key(id), &request.command_id)
            .map_err(persistence)?
        else {
            return Ok(None);
        };
        let stored: StoredCapture = serde_json::from_value(value).map_err(persistence)?;
        validate_stored(&stored)?;
        if stored.request_digest != request_digest {
            return Err(Error::InvalidInput(
                "Capture command identity was used for a different request".into(),
            ));
        }
        if stored.capture.capture_id != id
            || stored.capture.project_id != request.expected_project_id
        {
            return Err(integrity());
        }
        let current = self.record(id)?.ok_or_else(integrity)?;
        if current != stored.capture {
            return Err(integrity());
        }
        Ok(Some(stored))
    }
}

/// Crash-boundary instrumentation for synthetic recovery fixtures. It grants no authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapturePublicationBoundary {
    ManifestStaged,
    ChunkPublished(usize),
    ArchiveAuthenticated,
    ResumePrecheckComplete,
}

impl CapturePreparation<'_> {
    /// Traverse sources outside UI locks; bounded baseline blob calls retain the lifecycle gate.
    pub fn publish(self, blobs: &BlobStore) -> Result<PublishedCapture> {
        self.publish_inner(blobs, &mut |_| {})
    }

    #[cfg(feature = "fixture-dispatch")]
    pub fn publish_observed(
        self,
        blobs: &BlobStore,
        mut observer: impl FnMut(CapturePublicationBoundary),
    ) -> Result<PublishedCapture> {
        self.publish_inner(blobs, &mut observer)
    }

    fn publish_inner(
        mut self,
        blobs: &BlobStore,
        observer: &mut dyn FnMut(CapturePublicationBoundary),
    ) -> Result<PublishedCapture> {
        let service = CaptureArchiveService::new(self.store);
        if let Some(stored) = self.intent.existing.clone() {
            let guarded = lifecycle::PublicationGate::new(self.store, &self.intent, &stored);
            let snapshot = stored.capture.open_guarded(blobs, &guarded)?;
            return Ok(PublishedCapture {
                preparation: self.intent,
                stored,
                snapshot,
            });
        }
        if let Some(stored) = self.resumed.take() {
            // Validate only known encrypted objects. Never consult the source on a resumed command.
            let guarded = lifecycle::PublicationGate::new(self.store, &self.intent, &stored);
            for index in 0..stored.capture.chunks.len() {
                if let Err(error) = guarded.precheck(blobs, index)? {
                    match error {
                        codeswitch_storage::Error::Io(ref io) if io.kind() != std::io::ErrorKind::NotFound => return Err(persistence("Capture archive is temporarily unavailable; retry the same request")),
                        codeswitch_storage::Error::InvalidInput | codeswitch_storage::Error::BlobAuthenticationFailed | codeswitch_storage::Error::Io(_) => {
                            service.interrupt_intent(&self.intent)?;
                            return Err(journal::interrupted());
                        }
                        _ => return Err(persistence("Capture archive could not be authenticated; retry the same request")),
                    }
                }
            }
            observer(CapturePublicationBoundary::ResumePrecheckComplete);
            // A second read can fail transiently after the typed precheck. The generic archive
            // decoder error cannot prove missing/corrupt bytes, so preserve the exact journal.
            let snapshot = stored.capture.open_guarded(blobs, &guarded).map_err(|_| {
                persistence("Capture archive could not be reopened; retry the original request")
            })?;
            return Ok(PublishedCapture {
                preparation: self.intent,
                stored,
                snapshot,
            });
        }
        {
            let _dispatch = self.store.dispatch_guard().map_err(persistence)?;
            service.check_live_intent(&self.intent)?;
        }
        let snapshot = match capture(
            std::path::Path::new(&self.intent.project.root_path),
            &self.intent.request.selected_paths,
            self.intent.request.limits,
        )
        .map_err(workspace_error)
        .and_then(|snapshot| {
            screen_snapshot(&snapshot)?;
            Ok(snapshot)
        }) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                service.interrupt_intent(&self.intent)?;
                return Err(error);
            }
        };
        let limit =
            snapshot.limits().max_total_bytes + SNAPSHOT_ARCHIVE_MAX_METADATA_BYTES as u64 + 16;
        // First streaming pass calculates every content-addressed chunk before any publication.
        let mut ignore = |_| {};
        let mut manifest = ChunkWriter::new(None, limit, &mut ignore);
        snapshot
            .write_archive(&mut manifest)
            .map_err(workspace_error)?;
        let (chunks, encoded_bytes, archive_digest) = manifest.finish().map_err(persistence)?;
        let record = CaptureRecord {
            revision: 1,
            capture_id: capture_id(&self.intent.request),
            project_id: self.intent.request.expected_project_id,
            source_root: snapshot.source_root().to_path_buf(),
            source_head: snapshot.source_head().map(str::to_owned),
            selected_paths: snapshot.selected_paths().to_vec(),
            snapshot_id: snapshot.id().to_owned(),
            capture_digest: snapshot.capture_digest().map_err(workspace_error)?,
            archive_digest,
            encoded_bytes,
            raw_bytes: snapshot.total_bytes(),
            file_count: snapshot.file_count(),
            limits: snapshot.limits(),
            chunks,
            format_version: SNAPSHOT_ARCHIVE_VERSION,
        };
        let selection = BaselineSelection {
            revision: self
                .intent
                .request
                .expected_selection_revision
                .checked_add(1)
                .ok_or_else(integrity)?,
            project_id: record.project_id,
            capture_id: record.capture_id,
            snapshot_id: record.snapshot_id.clone(),
            capture_digest: record.capture_digest.clone(),
        };
        let stored = StoredCapture {
            capture: record,
            selection,
            request_digest: self.intent.request_digest.clone(),
        };
        service.stage_journal(&self.intent, &stored)?;
        observer(CapturePublicationBoundary::ManifestStaged);
        let guarded = lifecycle::PublicationGate::new(self.store, &self.intent, &stored);
        let mut writer = ChunkWriter::new_guarded(blobs, limit, observer, &guarded);
        snapshot
            .write_archive(&mut writer)
            .map_err(workspace_error)?;
        let (chunks, bytes, hash) = writer.finish().map_err(persistence)?;
        if chunks != stored.capture.chunks
            || bytes != stored.capture.encoded_bytes
            || hash != stored.capture.archive_digest
        {
            return Err(integrity());
        }
        drop(snapshot);
        let snapshot = stored.capture.open_guarded(blobs, &guarded)?;
        observer(CapturePublicationBoundary::ArchiveAuthenticated);
        guarded.check()?;
        Ok(PublishedCapture {
            preparation: self.intent,
            stored,
            snapshot,
        })
    }
}

impl PublishedCapture {
    /// Trusted-core access; do not serialize raw source bytes into desktop IPC.
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }
    pub fn record(&self) -> &CaptureRecord {
        &self.stored.capture
    }
}

impl CaptureRecord {
    /// Authenticate and decode the exact archive without reading the user's source repository.
    pub fn open(&self, blobs: &BlobStore) -> Result<Snapshot> {
        self.open_inner(blobs, None, None)
    }
    fn open_guarded(
        &self,
        blobs: &BlobStore,
        gate: &lifecycle::PublicationGate<'_>,
    ) -> Result<Snapshot> {
        self.open_inner(blobs, None, Some(gate))
    }
    pub(crate) fn open_with_cancellation(
        &self,
        blobs: &BlobStore,
        stop: &codeswitch_workspace::VolumeCancellation,
    ) -> Result<Snapshot> {
        self.open_inner(blobs, Some(stop), None)
    }
    fn open_inner(
        &self,
        blobs: &BlobStore,
        stop: Option<&codeswitch_workspace::VolumeCancellation>,
        gate: Option<&lifecycle::PublicationGate<'_>>,
    ) -> Result<Snapshot> {
        if let Some(gate) = gate {
            gate.check()?;
        }
        self.validate()?;
        let mut reader = ChunkReader {
            blobs,
            gate,
            references: &self.chunks,
            next: 0,
            current: std::io::Cursor::new(Vec::new()),
            hash: Sha256::new(),
            read_bytes: 0,
        };
        let snapshot = if let Some(stop) = stop {
            Snapshot::read_archive_with_cancellation(&mut reader, self.limits, stop)
        } else {
            Snapshot::read_archive(&mut reader, self.limits)
        }
        .map_err(workspace_error)?;
        let capture_digest = if let Some(stop) = stop {
            snapshot.capture_digest_with_cancellation(stop)
        } else {
            snapshot.capture_digest()
        }
        .map_err(workspace_error)?;
        if reader.read_bytes != self.encoded_bytes
            || format!("{:x}", reader.hash.finalize()) != self.archive_digest
            || snapshot.id() != self.snapshot_id
            || capture_digest != self.capture_digest
            || snapshot.limits() != self.limits
            || snapshot.source_root() != self.source_root
            || snapshot.source_head() != self.source_head.as_deref()
            || snapshot.selected_paths() != self.selected_paths
            || snapshot.file_count() != self.file_count
            || snapshot.total_bytes() != self.raw_bytes
        {
            return Err(integrity());
        }
        if let Some(stop) = stop {
            codec::screen_output(&snapshot, stop)?;
        } else {
            screen_snapshot(&snapshot)?;
        }
        if let Some(gate) = gate {
            gate.check()?;
        }
        Ok(snapshot)
    }

    fn validate(&self) -> Result<()> {
        validate_limits(self.limits)?;
        let max_encoded =
            self.limits.max_total_bytes + SNAPSHOT_ARCHIVE_MAX_METADATA_BYTES as u64 + 16;
        if self.revision != 1
            || self.capture_id.is_nil()
            || self.project_id.is_nil()
            || self.format_version != SNAPSHOT_ARCHIVE_VERSION
            || !hash(&self.snapshot_id)
            || !hash(&self.capture_digest)
            || !hash(&self.archive_digest)
            || self.encoded_bytes == 0
            || self.encoded_bytes > max_encoded
            || self.raw_bytes > self.limits.max_total_bytes
            || self.file_count > self.limits.max_files
            || self.selected_paths.len() > self.limits.max_files
            || !self.source_root.is_absolute()
            || self.chunks.is_empty()
            || self.chunks.len() > MAX_CHUNKS
            || self.chunks.len() as u64 != self.encoded_bytes.div_ceil(CAPTURE_CHUNK_BYTES as u64)
        {
            return Err(integrity());
        }
        let mut total = 0u64;
        for (index, reference) in self.chunks.iter().enumerate() {
            if !hash(&reference.hash)
                || reference.size == 0
                || reference.size > CAPTURE_CHUNK_BYTES as u64
                || (index + 1 < self.chunks.len() && reference.size != CAPTURE_CHUNK_BYTES as u64)
            {
                return Err(integrity());
            }
            total = total.checked_add(reference.size).ok_or_else(integrity)?;
        }
        if total != self.encoded_bytes {
            return Err(integrity());
        }
        Ok(())
    }
}

fn screen_snapshot(snapshot: &Snapshot) -> Result<()> {
    screen_bytes(snapshot.source_root().to_string_lossy().as_bytes()).map_err(persistence)?;
    for path in snapshot.selected_paths() {
        screen_bytes(path.as_bytes()).map_err(persistence)?;
    }
    for (path, bytes) in snapshot.file_contents() {
        screen_bytes(path.as_bytes()).map_err(persistence)?;
        screen_bytes(bytes).map_err(persistence)?;
    }
    Ok(())
}
fn validate_request(request: &CaptureRequest) -> Result<()> {
    if request.command_id.is_empty()
        || request.command_id.len() > 128
        || !request
            .command_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
        || request.expected_project_id.is_nil()
        || request.expected_selection_revision == u64::MAX
        || request.selected_paths.len() > request.limits.max_files
    {
        return Err(Error::InvalidInput("Invalid capture request".into()));
    }
    validate_limits(request.limits)?;
    if request
        .selected_paths
        .iter()
        .try_fold(0usize, |sum, path| sum.checked_add(path.as_os_str().len()))
        .is_none_or(|sum| sum > MAX_REQUEST_BYTES)
    {
        return Err(Error::InvalidInput(
            "Capture selection exceeds request limits".into(),
        ));
    }
    let encoded = serde_json::to_vec(request).map_err(persistence)?;
    if encoded.len() > MAX_REQUEST_BYTES {
        return Err(Error::InvalidInput(
            "Capture selection exceeds request limits".into(),
        ));
    }
    screen_bytes(&encoded).map_err(persistence)?;
    for path in &request.selected_paths {
        let value = path
            .to_str()
            .ok_or_else(|| Error::InvalidInput("Capture paths must be UTF-8".into()))?;
        if value.is_empty()
            || value.len() > 4096
            || value.contains('\\')
            || value.chars().any(char::is_control)
            || !path.components().all(|c| matches!(c, Component::Normal(_)))
            || value.split('/').any(|p| {
                p.is_empty()
                    || p == "."
                    || p == ".."
                    || p.trim_end_matches([' ', '.']).eq_ignore_ascii_case(".git")
            })
        {
            return Err(Error::InvalidInput(
                "Capture selection contains an unsupported relative path".into(),
            ));
        }
    }
    Ok(())
}
fn validate_limits(limits: SnapshotLimits) -> Result<()> {
    if limits.max_file_bytes > 1024 * 1024 * 1024
        || limits.max_total_bytes > 4 * 1024 * 1024 * 1024
        || limits.max_files > 100_000
    {
        return Err(Error::InvalidInput(
            "Capture limits exceed supported bounds".into(),
        ));
    }
    Ok(())
}
fn validate_stored(stored: &StoredCapture) -> Result<()> {
    stored.capture.validate()?;
    if !hash(&stored.request_digest)
        || stored.selection.revision == 0
        || !selection_matches(&stored.selection, &stored.capture)
    {
        return Err(integrity());
    }
    Ok(())
}
fn selection_matches(selection: &BaselineSelection, capture: &CaptureRecord) -> bool {
    selection.project_id == capture.project_id
        && selection.capture_id == capture.capture_id
        && selection.snapshot_id == capture.snapshot_id
        && selection.capture_digest == capture.capture_digest
}
fn receipt(stored: StoredCapture, duplicate: bool) -> CaptureReceipt {
    CaptureReceipt {
        capture: stored.capture,
        selection: stored.selection,
        duplicate,
    }
}
fn capture_key(id: Uuid) -> String {
    format!("workspace.capture.v1.{id}")
}
fn selection_key(id: Uuid) -> String {
    format!("workspace.baseline-selection.v1.{id}")
}
fn capture_id(request: &CaptureRequest) -> Uuid {
    let digest = Sha256::digest(
        format!(
            "CodeSwitchOS/capture/v1/{}/{}",
            request.expected_project_id, request.command_id
        )
        .as_bytes(),
    );
    let mut id = [0; 16];
    id.copy_from_slice(&digest[..16]);
    Uuid::from_bytes(id)
}
fn hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persistence)?)
    ))
}
fn integrity() -> Error {
    Error::Persistence("Capture archive metadata or authenticated content is inconsistent".into())
}
fn persistence(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}
fn commit_error(error: codeswitch_storage::Error) -> Error {
    match error {
        codeswitch_storage::Error::RevisionConflict { expected, actual }
        | codeswitch_storage::Error::GuardConflict {
            expected, actual, ..
        } => Error::StaleRevision { expected, actual },
        codeswitch_storage::Error::IdempotencyConflict => {
            Error::InvalidInput("Capture command identity was used for a different request".into())
        }
        error => persistence(error),
    }
}
fn workspace_error(_: codeswitch_workspace::Error) -> Error {
    // Filesystem/Git errors can include raw source path/content. Do not return them through IPC.
    Error::InvalidState(
        "Capture source or archive could not be verified within the requested limits".into(),
    )
}
