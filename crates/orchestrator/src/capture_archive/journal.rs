//! Bounded discovery of exact capture intents. No directory scans or executable capabilities.
use super::*;
use codeswitch_storage::DispatchGuard;

pub(super) const INDEX_KEY: &str = "workspace.capture-pending.v1";
const MAX_PENDING: usize = 16;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct CaptureJournal {
    pub revision: u64,
    capture_id: Uuid,
    request: CaptureRequest,
    request_digest: String,
    pub project: Project,
    pub project_guard: ProjectionGuard,
    pub phase: CaptureJournalPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifecycle: Option<lifecycle::Binding>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(
    rename_all = "camelCase",
    tag = "state",
    content = "publication",
    deny_unknown_fields
)]
pub(super) enum CaptureJournalPhase {
    Preparing,
    Publishing(Box<StoredCapture>),
    Committed,
    Interrupted(Option<Box<StoredCapture>>),
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PendingIndex {
    revision: u64,
    captures: Vec<Uuid>,
}

impl CaptureJournal {
    fn active(&self) -> bool {
        matches!(
            self.phase,
            CaptureJournalPhase::Preparing | CaptureJournalPhase::Publishing(_)
        )
    }
    fn validate(&self) -> Result<()> {
        validate_request(&self.request)?;
        if self.revision == 0
            || self.revision > 3
            || self.capture_id != capture_id(&self.request)
            || self.request_digest != digest(&self.request)?
            || self.project.id != self.request.expected_project_id.to_string()
            || !PathBuf::from(&self.project.root_path).is_absolute()
            || self.project_guard.key != PROJECTION_KEY
            || self.project_guard.expected_revision == 0
        {
            return Err(integrity());
        }
        if let Some(binding) = &self.lifecycle {
            binding.validate(self.request.expected_project_id, &self.project_guard)?;
        }
        match &self.phase {
            CaptureJournalPhase::Preparing if self.revision != 1 => return Err(integrity()),
            CaptureJournalPhase::Publishing(stored) => {
                validate_stored(stored)?;
                if self.revision != 2
                    || stored.capture.capture_id != self.capture_id
                    || stored.capture.project_id != self.request.expected_project_id
                    || stored.capture.limits != self.request.limits
                    || stored.request_digest != self.request_digest
                    || stored.selection.revision != self.request.expected_selection_revision + 1
                {
                    return Err(integrity());
                }
            }
            CaptureJournalPhase::Interrupted(Some(stored)) => {
                validate_stored(stored)?;
                if self.revision != 3
                    || stored.capture.capture_id != self.capture_id
                    || stored.capture.project_id != self.request.expected_project_id
                    || stored.request_digest != self.request_digest
                    || stored.capture.limits != self.request.limits
                    || stored.selection.revision != self.request.expected_selection_revision + 1
                {
                    return Err(integrity());
                }
            }
            CaptureJournalPhase::Interrupted(None) if self.revision != 2 => return Err(integrity()),
            CaptureJournalPhase::Committed if self.revision != 3 => return Err(integrity()),
            _ => {}
        }
        Ok(())
    }
}

impl CaptureArchiveService<'_> {
    /// Metadata-only bounded recovery discovery. It does not read sources or archives or select one.
    pub fn pending_requests(&self, session: &CoreSession) -> Result<Vec<CaptureRequest>> {
        let _gate = self.store.dispatch_guard().map_err(persistence)?;
        self.core_guard(session)?;
        let index = self.pending_index()?;
        index
            .captures
            .iter()
            .map(|id| {
                let journal = self.load_journal(*id)?.ok_or_else(integrity)?;
                if !journal.active() {
                    return Err(integrity());
                }
                Ok(journal.request)
            })
            .collect()
    }

    fn pending_index(&self) -> Result<PendingIndex> {
        let Some(record) = self.store.load_projection(INDEX_KEY).map_err(persistence)? else {
            return Ok(PendingIndex::default());
        };
        let index: PendingIndex = serde_json::from_value(record.value).map_err(persistence)?;
        if index.revision == 0
            || index.revision != record.revision
            || index.captures.len() > MAX_PENDING
            || index.captures.iter().any(Uuid::is_nil)
            || index
                .captures
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != index.captures.len()
        {
            return Err(integrity());
        }
        Ok(index)
    }
    fn load_journal(&self, id: Uuid) -> Result<Option<CaptureJournal>> {
        let Some(record) = self.store.load_projection(&key(id)).map_err(persistence)? else {
            return Ok(None);
        };
        let journal: CaptureJournal = serde_json::from_value(record.value).map_err(persistence)?;
        journal.validate()?;
        if journal.capture_id != id || journal.revision != record.revision {
            return Err(integrity());
        }
        Ok(Some(journal))
    }
    // Only NEW attributed writes call this. Exact legacy receipt reads retain
    // their prior behavior and never acquire inventory ownership retroactively.
    fn authenticate_journal(&self, journal: &CaptureJournal) -> Result<()> {
        journal.validate()?;
        let proof = |phase: &str, expected: &CaptureJournal| -> Result<()> {
            let evidence = self
                .store
                .load_command_evidence(
                    &key(journal.capture_id),
                    &command(journal.capture_id, phase),
                )
                .map_err(persistence)?
                .ok_or_else(integrity)?;
            if evidence.result.revision != expected.revision
                || !evidence.events.is_empty()
                || evidence.projection != serde_json::to_value(expected).map_err(persistence)?
            {
                return Err(integrity());
            }
            Ok(())
        };
        let mut intent = journal.clone();
        intent.revision = 1;
        intent.phase = CaptureJournalPhase::Preparing;
        proof("intent", &intent)?;
        let (publication, latest_phase) = match &journal.phase {
            CaptureJournalPhase::Preparing => (None, "intent"),
            CaptureJournalPhase::Publishing(stored) => (Some(stored.as_ref().clone()), "stage"),
            CaptureJournalPhase::Interrupted(stored) => (stored.as_deref().cloned(), "interrupt"),
            CaptureJournalPhase::Committed => (
                Some(inventory::authenticated_publication(
                    self.store,
                    journal.capture_id,
                    Some(&journal.request.command_id),
                )?),
                "stage",
            ),
        };
        if self
            .store
            .latest_command_id(&key(journal.capture_id))
            .map_err(persistence)?
            .as_deref()
            != Some(command(journal.capture_id, latest_phase).as_str())
        {
            return Err(integrity());
        }
        if !matches!(journal.phase, CaptureJournalPhase::Committed)
            && self
                .store
                .load_command_projection(
                    &capture_key(journal.capture_id),
                    &journal.request.command_id,
                )
                .map_err(persistence)?
                .is_some()
        {
            return Err(integrity());
        }
        if let Some(stored) = publication {
            let mut stage = intent;
            stage.revision = 2;
            stage.phase = CaptureJournalPhase::Publishing(Box::new(stored));
            stage.validate()?;
            proof("stage", &stage)?;
        }
        if matches!(journal.phase, CaptureJournalPhase::Interrupted(_)) {
            proof("interrupt", journal)?;
        }
        Ok(())
    }

    pub(super) fn journal(
        &self,
        request: &CaptureRequest,
        expected: &str,
    ) -> Result<Option<CaptureJournal>> {
        let journal = self.load_journal(capture_id(request))?;
        if journal
            .as_ref()
            .is_some_and(|j| j.request_digest != expected)
        {
            return Err(Error::InvalidInput(
                "Capture command identity was used for a different request".into(),
            ));
        }
        Ok(journal)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn begin_journal(
        &self,
        gate: &DispatchGuard<'_>,
        session: &CoreSession,
        request: &CaptureRequest,
        request_digest: &str,
        project: &Project,
        project_guard: &ProjectionGuard,
        lifecycle: &lifecycle::Binding,
    ) -> Result<CaptureJournal> {
        let (authenticated, guard) = crate::service::projects::authenticated_current_project(
            self.store,
            request.expected_project_id,
        )?;
        if guard != *project_guard || digest(&authenticated)? != digest(project)? {
            return Err(integrity());
        }
        lifecycle.validate(request.expected_project_id, project_guard)?;
        lifecycle.check(self, request.expected_project_id)?;
        self.core_guard(session)?;
        let mut index = self.pending_index()?;
        if index.captures.len() >= MAX_PENDING {
            return Err(Error::InvalidState(
                "Recover pending captures before starting another".into(),
            ));
        }
        let journal = CaptureJournal {
            revision: 1,
            capture_id: capture_id(request),
            request: request.clone(),
            request_digest: request_digest.into(),
            project: project.clone(),
            project_guard: project_guard.clone(),
            phase: CaptureJournalPhase::Preparing,
            lifecycle: Some(lifecycle.clone()),
        };
        journal.validate()?;
        let previous = index.revision;
        index.revision = previous.checked_add(1).ok_or_else(integrity)?;
        index.captures.push(journal.capture_id);
        let updates = [ProjectionUpdate {
            key: INDEX_KEY.into(),
            expected_revision: previous,
            value: serde_json::to_value(index).map_err(persistence)?,
        }];
        let inventory = inventory::commit_inventory(project, None, &updates, 0)?;
        self.store
            .commit_with_inventory_with_dispatch(
                gate,
                &key(journal.capture_id),
                0,
                &command(journal.capture_id, "intent"),
                &serde_json::to_value(&journal).map_err(persistence)?,
                &[],
                &updates,
                lifecycle.original_guards(),
                &inventory,
            )
            .map_err(commit_error)?;
        Ok(journal)
    }

    pub(super) fn stage_journal(
        &self,
        intent: &CaptureIntent,
        stored: &StoredCapture,
    ) -> Result<CaptureJournal> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        self.check_live_intent(intent)?;
        let current = self
            .journal(&intent.request, &intent.request_digest)?
            .ok_or_else(integrity)?;
        if !matches!(current.phase, CaptureJournalPhase::Preparing)
            || current.revision != 1
            || current.lifecycle != intent.lifecycle
        {
            return Err(interrupted());
        }
        self.authenticate_journal(&current)?;
        let mut next = current;
        next.revision = 2;
        next.phase = CaptureJournalPhase::Publishing(Box::new(stored.clone()));
        next.validate()?;
        let inventory = inventory::commit_inventory(&next.project, Some(stored), &[], 0)?;
        self.store
            .commit_with_inventory_with_dispatch(
                &gate,
                &key(next.capture_id),
                1,
                &command(next.capture_id, "stage"),
                &serde_json::to_value(&next).map_err(persistence)?,
                &[],
                &[],
                &intent.guards,
                &inventory,
            )
            .map_err(commit_error)?;
        Ok(next)
    }

    /// Exact original stage recipe, including its original guards. Current Core revisions
    /// may advance on restart; they cannot rewrite the authenticated stage fingerprint.
    pub(super) fn authenticate_staged_publication(
        &self,
        dispatch: &DispatchGuard<'_>,
        intent: &CaptureIntent,
        stored: &StoredCapture,
    ) -> Result<()> {
        let current = self
            .journal(&intent.request, &intent.request_digest)?
            .ok_or_else(integrity)?;
        let CaptureJournalPhase::Publishing(staged) = &current.phase else {
            return Err(interrupted());
        };
        if current.revision != 2
            || current.lifecycle != intent.lifecycle
            || digest(staged)? != digest(stored)?
        {
            return Err(integrity());
        }
        self.authenticate_journal(&current)?;
        let binding = current.lifecycle.as_ref().ok_or_else(interrupted)?;
        let inventory = inventory::commit_inventory(&current.project, Some(stored), &[], 0)?;
        self.store
            .observe_inventoried_commit_with_dispatch(
                dispatch,
                &key(current.capture_id),
                1,
                &command(current.capture_id, "stage"),
                &serde_json::to_value(&current).map_err(persistence)?,
                &[],
                binding.original_guards(),
                &inventory,
            )
            .map_err(persistence)?;
        Ok(())
    }

    pub(super) fn interrupt_journal(
        &self,
        gate: &DispatchGuard<'_>,
        session: &CoreSession,
        journal: &CaptureJournal,
    ) -> Result<()> {
        if !journal.active() {
            return Ok(());
        }
        let current = self
            .load_journal(journal.capture_id)?
            .ok_or_else(integrity)?;
        if !current.active() {
            return Ok(());
        }
        self.authenticate_journal(&current)?;
        let mut guards = vec![self.core_guard(session)?];
        if current.lifecycle.is_none() {
            // Original attribution is unchanged. This separate negative history write
            // needs current authenticated project/lifecycle revisions, but does not
            // attach a lifecycle to the old recipe or open its source/archive bytes.
            let (_, project_guard) = crate::service::projects::authenticated_current_project(
                self.store,
                current.request.expected_project_id,
            )?;
            let lifecycle = crate::project_lifecycle::project_lifecycle_snapshot(
                self.store,
                current.request.expected_project_id,
            )?;
            guards.extend([project_guard, lifecycle.projection_guard]);
        }
        let mut next = current.clone();
        next.revision += 1;
        next.phase = CaptureJournalPhase::Interrupted(match &current.phase {
            CaptureJournalPhase::Publishing(stored) => Some(stored.clone()),
            _ => None,
        });
        let stored = match &next.phase {
            CaptureJournalPhase::Interrupted(stored) => stored.as_deref(),
            _ => return Err(integrity()),
        };
        let updates = [self.remove_pending(next.capture_id)?];
        let inventory = inventory::commit_inventory(&next.project, stored, &updates, 0)?;
        self.store
            .commit_with_inventory_with_dispatch(
                gate,
                &key(next.capture_id),
                current.revision,
                &command(next.capture_id, "interrupt"),
                &serde_json::to_value(&next).map_err(persistence)?,
                &[],
                &updates,
                &guards,
                &inventory,
            )
            .map_err(commit_error)?;
        Ok(())
    }

    pub(super) fn interrupt_intent(&self, intent: &CaptureIntent) -> Result<()> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        self.core_guard(&intent.core)?;
        if let Some(journal) = self.journal(&intent.request, &intent.request_digest)? {
            self.interrupt_journal(&gate, &intent.core, &journal)?;
        }
        Ok(())
    }

    fn remove_pending(&self, id: Uuid) -> Result<ProjectionUpdate> {
        let mut index = self.pending_index()?;
        if !index.captures.contains(&id) {
            return Err(integrity());
        }
        let previous = index.revision;
        index.captures.retain(|candidate| *candidate != id);
        index.revision = previous.checked_add(1).ok_or_else(integrity)?;
        Ok(ProjectionUpdate {
            key: INDEX_KEY.into(),
            expected_revision: previous,
            value: serde_json::to_value(index).map_err(persistence)?,
        })
    }

    pub(super) fn settlement_updates(
        &self,
        intent: &CaptureIntent,
        stored: &StoredCapture,
    ) -> Result<[ProjectionUpdate; 2]> {
        let current = self
            .journal(&intent.request, &intent.request_digest)?
            .ok_or_else(integrity)?;
        let CaptureJournalPhase::Publishing(staged) = &current.phase else {
            return Err(interrupted());
        };
        if digest(staged)? != digest(stored)? {
            return Err(integrity());
        }
        self.authenticate_journal(&current)?;
        let mut next = current;
        next.revision += 1;
        next.phase = CaptureJournalPhase::Committed;
        Ok([
            ProjectionUpdate {
                key: key(next.capture_id),
                expected_revision: next.revision - 1,
                value: serde_json::to_value(&next).map_err(persistence)?,
            },
            self.remove_pending(next.capture_id)?,
        ])
    }
}

pub(super) fn unbound_lifecycle() -> Error {
    Error::InvalidState("This unfinished capture has no original lifecycle evidence. Its retained archive references remain recovery evidence; a new capture requires a new request.".into())
}
pub(super) fn interrupted() -> Error {
    Error::InvalidState("The interrupted capture could not preserve a complete archive. Start a new capture; the original command will not reread source files.".into())
}
pub(super) fn key(id: Uuid) -> String {
    format!("workspace.capture-intent.v1.{id}")
}
fn command(id: Uuid, phase: &str) -> String {
    format!("capture-journal:{id}:{phase}")
}
