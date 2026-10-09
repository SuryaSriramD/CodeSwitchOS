//! A view of the already-authenticated human workspace group under dispatch.
//! No writer token, release proof, serialization or saved-state constructor.
use super::*;

pub(crate) struct HumanWorkspaceGroup<'a> {
    original: &'a ExecutionSnapshot,
    leases: Vec<&'a DurableWriterLease>,
}
impl<'a> HumanWorkspaceGroup<'a> {
    pub(super) fn observe(
        state: &'a ExecutionSnapshot,
        session: &CoreSession,
        project: Uuid,
        scopes: &[PhysicalScope],
    ) -> Result<Self> {
        validate_session(state, session)?;
        if project.is_nil() || scopes.is_empty() || scopes.len() > 128 {
            return Err(invalid());
        }
        let leases = state
            .direct_chat_runs
            .values()
            .filter(|run| {
                run.human_workspace
                    && !run.native_file_operation
                    && run.project_id == project
                    && !run.finished
                    && !run.unknown
                    && run.leases.len() == scopes.len()
                    && run.leases.iter().zip(scopes).all(|(lease, scope)| {
                        lease.scope == *scope
                            && lease.state == LeaseState::Held
                            && lease.generation > 0
                            && lease.admitted_core_generation == session.generation()
                    })
            })
            .flat_map(|run| run.leases.iter())
            .collect();
        Ok(Self {
            original: state,
            leases,
        })
    }
    pub(crate) fn validate_snapshot(&self, state: &ExecutionSnapshot) -> Result<()> {
        if !std::ptr::eq(self.original, state) {
            return Err(invalid());
        }
        Ok(())
    }
    pub(crate) fn allows(&self, lease: &DurableWriterLease) -> bool {
        self.leases
            .iter()
            .any(|original| std::ptr::eq(*original, lease))
    }
}
