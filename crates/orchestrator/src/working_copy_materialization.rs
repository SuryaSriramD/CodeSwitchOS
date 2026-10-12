//! Original physical agent-copy owners. A catalogue record is never a retry.
use super::*;
use crate::external_connections::issue_task::IssueCopyFence;
use crate::project_lifecycle::{materialization::ProjectMaterializationGate, ActiveProjectFence};
use codeswitch_workspace::{
    agent_copy::RetainedAgentCopy, SnapshotMutationGate, SnapshotMutationGuard,
    SnapshotMutationKind, VolumeOperationOptions,
};
use std::{
    collections::BTreeMap,
    fs::File,
    os::fd::AsFd,
    sync::{Arc, Mutex},
};

#[derive(Default)]
pub(crate) struct Registry(Mutex<BTreeMap<Uuid, Arc<Mutex<Original>>>>);
struct Original {
    materializer: RetainedAgentCopy,
    baseline: Arc<AgentBaseline>,
    session: CoreSession,
    lifecycle: ActiveProjectFence,
    original_binding: WorkingCopyBinding,
    id: Uuid,
    intent_request: Uuid,
    ready_request: Uuid,
    options: VolumeOperationOptions,
    intent_confirmed: bool,
    intent_witness: Option<Arc<codeswitch_storage::GuardedCommitWitness>>,
    ready_confirmed: bool,
    ready_witness: Option<codeswitch_storage::GuardedCommitWitness>,
    issue_source: Option<Arc<IssueCopyFence>>,
}

struct CopyMutationGate<'a> {
    lifecycle: ProjectMaterializationGate<'a>,
    service: &'a CoordinatorService,
    intent: &'a ManagedCopyRecord,
    witness: &'a codeswitch_storage::GuardedCommitWitness,
    issue_source: Option<&'a IssueCopyFence>,
}
struct CopyGuard<'a> {
    _guard: codeswitch_storage::DispatchGuard<'a>,
}
impl SnapshotMutationGuard for CopyGuard<'_> {}
impl SnapshotMutationGate for CopyMutationGate<'_> {
    fn enter(
        &self,
        _kind: SnapshotMutationKind,
    ) -> codeswitch_workspace::Result<Box<dyn SnapshotMutationGuard + '_>> {
        #[cfg(test)]
        tests::before_mutation(_kind);
        let guard = self
            .lifecycle
            .enter_dispatch()
            .map_err(|error| codeswitch_workspace::Error::Unsupported(error.to_string()))?;
        if let Some(source) = self.issue_source {
            source
                .require(&guard)
                .map_err(|error| codeswitch_workspace::Error::Unsupported(error.to_string()))?;
        }
        self.service
            .store
            .validate_guarded_commit_witness(&guard, self.witness)
            .map_err(|error| codeswitch_workspace::Error::Unsupported(error.to_string()))?;
        let exact = (|| -> Result<()> {
            let catalog = load_copies(self.service)?;
            let record = catalog
                .copies
                .iter()
                .find(|copy| copy.id == self.intent.id)
                .ok_or_else(|| Error::Permission("Original copy intent is missing.".into()))?;
            if serde_json::to_value(record).map_err(persist)?
                != serde_json::to_value(self.intent).map_err(persist)?
            {
                return Err(Error::Permission("Original copy intent changed.".into()));
            }
            Ok(())
        })();
        exact.map_err(|error| codeswitch_workspace::Error::Unsupported(error.to_string()))?;
        Ok(Box::new(CopyGuard { _guard: guard }))
    }
}

impl CoordinatorService {
    pub(super) fn materialize_original_agent_copy(
        &self,
        session: &CoreSession,
        original: &WorkingCopyBinding,
        baseline: Arc<AgentBaseline>,
        parent: &Path,
        parent_file: &File,
        lifecycle: &ActiveProjectFence,
    ) -> Result<(ResolvedWorkingCopy, String)> {
        materialize(
            self,
            session,
            CopyInput {
                original,
                baseline,
                parent,
                parent_file,
                lifecycle,
                id: Uuid::new_v4(),
                issue_source: None,
            },
        )
    }
}
struct CopyInput<'a> {
    original: &'a WorkingCopyBinding,
    baseline: Arc<AgentBaseline>,
    parent: &'a Path,
    parent_file: &'a File,
    lifecycle: &'a ActiveProjectFence,
    id: Uuid,
    issue_source: Option<Arc<IssueCopyFence>>,
}
fn materialize(
    service: &CoordinatorService,
    session: &CoreSession,
    input: CopyInput<'_>,
) -> Result<(ResolvedWorkingCopy, String)> {
    let CopyInput {
        original,
        baseline,
        parent,
        parent_file,
        lifecycle,
        id,
        issue_source,
    } = input;
    let materializer =
        RetainedAgentCopy::from_held_parent(parent, parent_file.as_fd(), id).map_err(persist)?;
    let destination = materializer.destination().to_path_buf();
    let copy_id = format!("agent:{id}");
    let source = service.verify_working_copy_process_free(session, original)?;
    let record = ManagedCopyRecord {
        id: copy_id.clone(),
        project_id: original.project_id,
        root: destination.clone(),
        source_root: source.clone(),
        baseline_id: baseline.snapshot().id().into(),
        binding: None,
        repository: None,
        state: "creating".into(),
    };
    let owner = Arc::new(Mutex::new(Original {
        materializer,
        baseline,
        session: session.clone(),
        lifecycle: lifecycle.clone(),
        original_binding: original.clone(),
        id,
        intent_request: Uuid::new_v4(),
        ready_request: Uuid::new_v4(),
        options: issue_source
            .as_ref()
            .map_or_else(VolumeOperationOptions::default, |source| source.options()),
        intent_confirmed: false,
        intent_witness: None,
        ready_confirmed: false,
        ready_witness: None,
        issue_source,
    }));
    // Install the actual owner before its original intent and any child
    // creation. Every error path leaves this same entry and partial FDs.
    {
        let dispatch = service.store.dispatch_guard().map_err(persist)?;
        check_session(service, session)?;
        require_baseline_lifecycle(service, original.project_id, lifecycle)?;
        if let Some(source) = &owner.lock().map_err(persist)?.issue_source {
            source.require(&dispatch)?;
        }
        let mut owners = service.agent_copy_owners.0.lock().map_err(persist)?;
        if owners.len() >= 256 || owners.contains_key(&id) {
            return Err(Error::InvalidState(
                "Retained copy operations need inspection.".into(),
            ));
        }
        owners.insert(id, Arc::clone(&owner));
        drop(owners);
        let mut held = owner.lock().map_err(persist)?;
        let witness = update_copies_with_dispatch(
            service,
            session,
            &dispatch,
            held.intent_request,
            |catalog| {
                if catalog.copies.len() >= 256
                    || catalog.copies.iter().any(|copy| copy.id == copy_id)
                {
                    return Err(Error::InvalidState(
                        "Managed copy catalogue is full or changed.".into(),
                    ));
                }
                catalog.copies.push(record.clone());
                Ok(())
            },
        )?;
        held.intent_witness = Some(Arc::new(witness));
        held.intent_confirmed = true;
    }
    let mut held = owner.lock().map_err(persist)?;
    if !held.intent_confirmed
        || held.ready_confirmed
        || held.ready_witness.is_some()
        || held.id != id
        || held.original_binding != *original
    {
        return Err(Error::Permission(
            "Original copy intent is unavailable.".into(),
        ));
    }
    let witness = Arc::clone(
        held.intent_witness
            .as_ref()
            .ok_or_else(|| Error::Permission("Original copy proof is unavailable.".into()))?,
    );
    let materialization_session = held.session.clone();
    let lifecycle = held.lifecycle.clone();
    let issue_source = held.issue_source.clone();
    let gate = CopyMutationGate {
        lifecycle: ProjectMaterializationGate::from_original(
            service,
            &materialization_session,
            original.project_id,
            &lifecycle,
        )?,
        service,
        intent: &record,
        witness: &witness,
        issue_source: issue_source.as_deref(),
    };
    let immutable = Arc::clone(&held.baseline);
    let options = held.options.clone();
    held.materializer
        .materialize(&immutable, &options, &gate)
        .map_err(persist)?;
    let fresh = held
        .materializer
        .take_prepared(&immutable, &options)
        .map_err(persist)?;
    let dispatch = service.store.dispatch_guard().map_err(persist)?;
    if let Some(source) = &held.issue_source {
        source.require(&dispatch)?;
    }
    service
        .store
        .validate_guarded_commit_witness(&dispatch, &witness)
        .map_err(persist)?;
    check_session(service, &held.session)?;
    require_baseline_lifecycle(service, original.project_id, &held.lifecycle)?;
    service.verify_working_copy_process_free(session, original)?;
    let binding = WorkingCopyBinding {
        project_id: original.project_id,
        working_copy_id: copy_id.clone(),
        root_generation: generation_with_reader(
            original.project_id,
            &copy_id,
            &source,
            &destination,
            true,
        )?,
    };
    let metadata = fresh
        .directory()
        .try_clone_to_owned()
        .map(File::from)
        .map_err(persist)?
        .metadata()
        .map_err(persist)?;
    let published = std::fs::symlink_metadata(&destination).map_err(persist)?;
    if metadata.dev() != published.dev()
        || metadata.ino() != published.ino()
        || !published.is_dir()
        || published.file_type().is_symlink()
    {
        return Err(Error::Permission(
            "Original copy changed during registration.".into(),
        ));
    }
    let ready_witness =
        update_copies_with_dispatch(service, session, &dispatch, held.ready_request, |catalog| {
            let retained = catalog
                .copies
                .iter_mut()
                .find(|copy| copy.id == copy_id)
                .ok_or_else(|| Error::Permission("Original copy intent is missing.".into()))?;
            if serde_json::to_value(&*retained).map_err(persist)?
                != serde_json::to_value(&record).map_err(persist)?
            {
                return Err(Error::Permission("Original copy intent changed.".into()));
            }
            retained.binding = Some(binding.clone());
            retained.repository = Some(fresh.repository().clone());
            retained.state = "ready".into();
            Ok(())
        })?;
    held.ready_witness = Some(ready_witness);
    held.ready_confirmed = true;
    Ok((
        ResolvedWorkingCopy {
            binding,
            root: destination,
        },
        fresh.repository().baseline_commit.clone(),
    ))
}

impl CoordinatorService {
    pub(crate) fn materialize_issue_agent_copy(
        &self,
        session: &CoreSession,
        id: Uuid,
        baseline: Arc<AgentBaseline>,
        app_parent: &Path,
        source: Arc<IssueCopyFence>,
    ) -> Result<(ResolvedWorkingCopy, String)> {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let original = source.binding();
        let lifecycle = source.lifecycle();
        let dispatch = self.store.dispatch_guard().map_err(persist)?;
        source.require(&dispatch)?;
        let root = self.verify_working_copy_process_free(session, original)?;
        if baseline.snapshot().source_root() != root
            || id.is_nil()
            || source.copy_id() != format!("agent:{id}")
        {
            return Err(Error::Permission("Original issue baseline changed".into()));
        }
        baseline.verify_source().map_err(persist)?;
        std::fs::create_dir_all(app_parent).map_err(persist)?;
        let meta = std::fs::symlink_metadata(app_parent).map_err(persist)?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err(Error::Permission(
                "Private issue workspace parent changed".into(),
            ));
        }
        let parent = app_parent.canonicalize().map_err(persist)?;
        self.verify_managed_root(&parent)?;
        if parent.starts_with(&root) || root.starts_with(&parent) {
            return Err(Error::Permission(
                "Issue copy must be outside its source".into(),
            ));
        }
        let parent_file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&parent)
            .map_err(persist)?;
        let opened = parent_file.metadata().map_err(persist)?;
        if opened.dev() != meta.dev() || opened.ino() != meta.ino() {
            return Err(Error::Permission(
                "Private issue parent was replaced".into(),
            ));
        }
        source.require(&dispatch)?;
        parent_file
            .set_permissions(std::fs::Permissions::from_mode(0o700))
            .map_err(persist)?;
        drop(dispatch);
        store_baseline_with_original_lifecycle(
            self,
            session,
            original.project_id,
            &baseline,
            Some(lifecycle),
            Some(&source),
        )?;
        materialize(
            self,
            session,
            CopyInput {
                original,
                baseline,
                parent: &parent,
                parent_file: &parent_file,
                lifecycle,
                id,
                issue_source: Some(Arc::clone(&source)),
            },
        )
    }
}

#[cfg(test)]
#[path = "working_copy_materialization_tests.rs"]
mod tests;
