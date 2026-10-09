//! Original physical agent-copy owners. A catalogue record is never a retry.
use super::*;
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
}

struct CopyMutationGate<'a> {
    lifecycle: ProjectMaterializationGate<'a>,
    service: &'a CoordinatorService,
    intent: &'a ManagedCopyRecord,
    witness: &'a codeswitch_storage::GuardedCommitWitness,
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
        let id = Uuid::new_v4();
        let materializer = RetainedAgentCopy::from_held_parent(parent, parent_file.as_fd(), id)
            .map_err(persist)?;
        let destination = materializer.destination().to_path_buf();
        let copy_id = format!("agent:{id}");
        let source = self.verify_working_copy(session, original)?;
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
            options: VolumeOperationOptions::default(),
            intent_confirmed: false,
            intent_witness: None,
            ready_confirmed: false,
            ready_witness: None,
        }));
        // Install the actual owner before its original intent and any child
        // creation. Every error path leaves this same entry and partial FDs.
        {
            let dispatch = self.store.dispatch_guard().map_err(persist)?;
            check_session(self, session)?;
            require_baseline_lifecycle(self, original.project_id, lifecycle)?;
            let mut owners = self.agent_copy_owners.0.lock().map_err(persist)?;
            if owners.len() >= 256 || owners.contains_key(&id) {
                return Err(Error::InvalidState(
                    "Retained copy operations need inspection.".into(),
                ));
            }
            owners.insert(id, Arc::clone(&owner));
            drop(owners);
            let mut held = owner.lock().map_err(persist)?;
            let witness = update_copies_with_dispatch(
                self,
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
        let gate = CopyMutationGate {
            lifecycle: ProjectMaterializationGate::from_original(
                self,
                &materialization_session,
                original.project_id,
                &lifecycle,
            )?,
            service: self,
            intent: &record,
            witness: &witness,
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
        let dispatch = self.store.dispatch_guard().map_err(persist)?;
        self.store
            .validate_guarded_commit_witness(&dispatch, &witness)
            .map_err(persist)?;
        check_session(self, &held.session)?;
        require_baseline_lifecycle(self, original.project_id, &held.lifecycle)?;
        self.verify_working_copy(session, original)?;
        let binding = WorkingCopyBinding {
            project_id: original.project_id,
            working_copy_id: copy_id.clone(),
            root_generation: generation(original.project_id, &copy_id, &source, &destination)?,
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
            update_copies_with_dispatch(self, session, &dispatch, held.ready_request, |catalog| {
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
}

#[cfg(test)]
#[path = "working_copy_materialization_tests.rs"]
mod tests;
