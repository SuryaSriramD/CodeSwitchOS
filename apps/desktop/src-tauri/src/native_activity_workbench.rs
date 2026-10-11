//! Native workbench custody. Existing is an instruction to inspect only, never
//! permission to resubmit work. No serialized value can construct an Original.
use super::{
    resources::{Resources, Scope},
    *,
};

pub(crate) enum Admission {
    Existing,
    New(Pending),
}
pub(crate) struct Pending {
    ticket: Ticket,
    scope: Scope,
}
pub(crate) struct Original {
    ticket: Ticket,
    resources: Arc<Resources>,
    scope: Scope,
    synchronous_started: bool,
    parent_resources: Option<Arc<Resources>>,
}
/// Shared only among the original terminal's native startup/IO/metadata owners.
/// Keeping this holder alive keeps the original ticket; return is not settlement.
pub(crate) struct Retained(Mutex<RetainedState>);
enum RetainedState {
    Pending(Pending),
    Original(Original),
    Lost,
}

pub(super) fn family_supported(family: Family) -> bool {
    matches!(
        family,
        Family::FileEntry
            | Family::FileSave
            | Family::Terminal
            | Family::TerminalInput
            | Family::Scm
            | Family::ScmRead
            | Family::ScmRecovery
    )
}

/// Admission occurs before runtime/backend extraction or queueing. The fixed
/// native adapters must bind their exact typed request, including operation kind.
pub(crate) fn admit(
    owner: &Arc<NativeActivity>,
    family: Family,
    id: Uuid,
    project: Uuid,
    request: &impl serde::Serialize,
) -> Result<Admission> {
    if !family_supported(family) || family == Family::ScmRead || id.is_nil() || project.is_nil() {
        return Err(UNAVAILABLE.into());
    }
    let scope = descriptor(family, project, request)?;
    let mut inner = owner.lock()?;
    if inner.entries.contains_key(&(family, id)) {
        // This includes held/lost/returned owners and is allowed while closed.
        // The caller may only authenticate/read the exact original request.
        return Ok(Admission::Existing);
    }
    if inner.capture.is_some()
        || inner.entries.len() >= LIMIT
        || (family == Family::ScmRecovery && !super::scm_recovery::admission_available(&inner))
    {
        return Err(UNAVAILABLE.into());
    }
    let generation = next(&mut inner)?;
    inner.entries.insert(
        (family, id),
        Entry {
            family,
            original: id,
            generation,
            state: State::Held,
            attempted: false,
        },
    );
    Ok(Admission::New(Pending {
        ticket: Ticket {
            owner: Arc::clone(owner),
            family,
            original: id,
            generation,
            returned: false,
        },
        scope,
    }))
}
/// The read original is native-only. There is no caller-ID replay or recovery
/// constructor for a retired read, unlike mutation/recovery request identities.
pub(crate) fn admit_scm_read(
    owner: &Arc<NativeActivity>,
    request: &super::scm_read::Request,
) -> Result<Pending> {
    let project = request.project();
    if project.is_nil() {
        return Err(UNAVAILABLE.into());
    }
    let family = Family::ScmRead;
    let scope = descriptor(family, project, request)?;
    let mut inner = owner.lock()?;
    if inner.capture.is_some()
        || inner.entries.len() >= LIMIT
        || !super::scm_read::admission_available(&inner)
    {
        return Err(UNAVAILABLE.into());
    }
    let id = Uuid::new_v4();
    if inner.entries.contains_key(&(family, id)) {
        return Err(UNAVAILABLE.into());
    }
    let generation = next(&mut inner)?;
    inner.entries.insert(
        (family, id),
        Entry {
            family,
            original: id,
            generation,
            state: State::Held,
            attempted: false,
        },
    );
    Ok(Pending {
        ticket: Ticket {
            owner: Arc::clone(owner),
            family,
            original: id,
            generation,
            returned: false,
        },
        scope,
    })
}

impl Pending {
    pub(crate) fn bind_runtime(
        mut self,
        runtime: &Arc<Mutex<crate::DesktopRuntime>>,
    ) -> Result<Original> {
        let resources = self.ticket.bind_runtime(runtime, self.scope.clone())?;
        self.ticket.begin()?;
        Ok(Original {
            ticket: self.ticket,
            resources,
            scope: self.scope,
            synchronous_started: false,
            parent_resources: None,
        })
    }
    pub(crate) fn bind_retained(mut self, original: &Arc<Resources>) -> Result<Original> {
        let resources = original.bind_ticket(&mut self.ticket, self.scope.clone())?;
        self.ticket.begin()?;
        Ok(Original {
            ticket: self.ticket,
            resources,
            scope: self.scope,
            synchronous_started: false,
            parent_resources: Some(Arc::clone(original)),
        })
    }
    pub(crate) fn retain(self) -> Arc<Retained> {
        Arc::new(Retained(Mutex::new(RetainedState::Pending(self))))
    }
}
impl Original {
    pub(super) fn retain_scm_recovery(
        mut self,
        runtime: &Arc<Mutex<crate::DesktopRuntime>>,
        request: super::scm_recovery::Request,
        registry: crate::source_control::owners::Registry,
    ) -> Result<Arc<super::scm_recovery::Task>> {
        if !self.matches_request(
            Family::ScmRecovery,
            request.lookup().scope.expected_project_id,
            &request,
        )? {
            return Err(UNAVAILABLE.into());
        }
        let task = super::scm_recovery::Task::retain(
            &self.ticket,
            &self.resources,
            runtime,
            request,
            registry,
        )?;
        self.ticket.returned = true;
        Ok(task)
    }
    pub(super) fn retain_scm_read(
        mut self,
        runtime: &Arc<Mutex<crate::DesktopRuntime>>,
        request: super::scm_read::Request,
    ) -> Result<Arc<super::scm_read::Task>> {
        if !self.matches_request(Family::ScmRead, request.project(), &request)? {
            return Err(UNAVAILABLE.into());
        }
        let task = super::scm_read::Task::retain(&self.ticket, &self.resources, runtime, request)?;
        // The ledger now owns the task/Resources; avoid a strong Ticket cycle.
        // This suppresses only ticket Drop, not a returned/settled observation.
        self.ticket.returned = true;
        Ok(task)
    }
    /// Binds this actual mutation activity to the fixed SCM task owner.
    /// No ID-only API can manufacture a task, work item, or launch permission.
    pub(super) fn retain_scm_task(
        &self,
        request: &codeswitch_orchestrator::source_control::ScmOperationRequest,
        token: crate::source_control::owners::LiveOwner,
    ) -> Result<Arc<super::scm_task::Task>> {
        if !self.matches_request(Family::Scm, request.scope.expected_project_id, request)?
            || self.id() != request.request_id
        {
            return Err(UNAVAILABLE.into());
        }
        super::scm_task::Task::retain(&self.ticket, &self.resources, request, token)
    }

    pub(crate) fn resources(&self) -> &Arc<Resources> {
        &self.resources
    }
    pub(crate) fn id(&self) -> Uuid {
        self.ticket.original
    }
    pub(crate) fn matches_request(
        &self,
        family: Family,
        project: Uuid,
        request: &impl serde::Serialize,
    ) -> Result<bool> {
        Ok(self.ticket.family == family && self.scope == descriptor(family, project, request)?)
    }
    pub(crate) fn returned(self) -> Result<()> {
        self.ticket.scope_returned()
    }

    /// Acknowledge this original SCM scope after exact receipt persistence.
    /// A retained task may already have recorded thread return after an earlier
    /// persistence failure. Neither branch settles its process or writer.
    pub(crate) fn acknowledge_scm_return(&mut self) -> Result<()> {
        if self.ticket.family != Family::Scm {
            return Err(UNAVAILABLE.into());
        }
        let mut inner = self.ticket.owner.lock()?;
        let key = (Family::Scm, self.ticket.original);
        let entry = inner.entries.get(&key).ok_or(UNAVAILABLE)?;
        if entry.generation != self.ticket.generation
            || !entry.attempted
            || !matches!(entry.state, State::Held | State::ReturnedRecoveryRequired)
            || !inner
                .resources
                .get(&key)
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
        {
            return Err(UNAVAILABLE.into());
        }
        if let Some(task) = inner.scm_tasks.get(&self.ticket.original) {
            task.validate_returned_original(self, &inner)?;
        } else if entry.state != State::Held {
            // The older synchronous path can acknowledge only its own Held
            // scope; returned-state acceptance requires the actual task owner.
            return Err(UNAVAILABLE.into());
        }
        if entry.state == State::Held {
            next(&mut inner)?;
            inner.entries.get_mut(&key).ok_or(UNAVAILABLE)?.state = State::ReturnedRecoveryRequired;
        }
        drop(inner);
        self.ticket.returned = true;
        Ok(())
    }

    /// Fixed synchronous adapters consume this claim before entering
    /// native IO. A returned value or a lost completion cannot call them again.
    /// This is accounting only; actual Core/lifecycle/IO guards remain required.
    pub(crate) fn claim_synchronous(
        &mut self,
        family: Family,
        project: Uuid,
        request: &impl serde::Serialize,
    ) -> Result<()> {
        if self.synchronous_started
            || !matches!(
                family,
                Family::FileSave | Family::TerminalInput | Family::ScmRecovery
            )
            || !self.matches_request(family, project, request)?
        {
            return Err(UNAVAILABLE.into());
        }
        let mut inner = self.ticket.owner.lock()?;
        if !self.ticket.exact(&mut inner)?.attempted
            || !inner
                .resources
                .get(&(family, self.id()))
                .is_some_and(|value| Arc::ptr_eq(value, &self.resources))
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        self.synchronous_started = true;
        Ok(())
    }

    pub(crate) fn settle_editor(
        mut self,
        proof: crate::ide_workspace::NativeEditorCompletion,
    ) -> Result<()> {
        if !self.synchronous_started || !proof.matches(self.id(), &self.resources) {
            return Err(UNAVAILABLE.into());
        }
        let owner = Arc::clone(&self.ticket.owner);
        let mut inner = owner.lock()?;
        self.retire_synchronous(&mut inner, Family::FileSave)
    }

    /// Retire this fixed synchronous original-status poll only. A Git operation,
    /// its descendants, writer leases and any earlier activity remain untouched.
    #[cfg(test)]
    pub(crate) fn settle_scm_recovery(
        mut self,
        proof: crate::source_control::NativeScmRecoveryCompletion,
    ) -> Result<()> {
        if !self.synchronous_started || !proof.matches(self.id(), &self.resources) {
            return Err(UNAVAILABLE.into());
        }
        let owner = Arc::clone(&self.ticket.owner);
        let mut inner = owner.lock()?;
        self.retire_synchronous(&mut inner, Family::ScmRecovery)
    }

    pub(crate) fn settle_terminal_control(
        mut self,
        proof: crate::ide_workspace::NativeTerminalControlCompletion,
    ) -> Result<()> {
        if !self.synchronous_started || !proof.matches(self.id(), &self.resources) {
            return Err(UNAVAILABLE.into());
        }
        // Retained -> ledger is also bind_runtime's order. Never acquire the
        // terminal holder or its IO mutex while holding the ledger mutex.
        let retained = proof.retained()?;
        let state = retained.0.lock().map_err(|_| UNAVAILABLE)?;
        let RetainedState::Original(parent) = &*state else {
            return Err(UNAVAILABLE.into());
        };
        let owner = Arc::clone(&self.ticket.owner);
        let mut inner = owner.lock()?;
        self.require_terminal_parent(parent, &mut inner)?;
        self.retire_synchronous(&mut inner, Family::TerminalInput)
    }

    pub(crate) fn validate_terminal_parent(&self, retained: &Retained) -> Result<()> {
        let state = retained.0.lock().map_err(|_| UNAVAILABLE)?;
        let RetainedState::Original(parent) = &*state else {
            return Err(UNAVAILABLE.into());
        };
        let mut inner = self.ticket.owner.lock()?;
        self.require_terminal_parent(parent, &mut inner)
    }

    fn require_terminal_parent(&self, parent: &Original, inner: &mut Inner) -> Result<()> {
        if parent.ticket.family != Family::Terminal
            || self.ticket.family != Family::TerminalInput
            || !Arc::ptr_eq(&parent.ticket.owner, &self.ticket.owner)
            || !self
                .parent_resources
                .as_ref()
                .is_some_and(|resources| Arc::ptr_eq(resources, &parent.resources))
            || !parent.resources.same_native_sources(&self.resources)
            || !matches!((&parent.scope, &self.scope),
                (Scope::Workbench { project: a, .. }, Scope::Workbench { project: b, .. }) if a == b)
        {
            return Err(UNAVAILABLE.into());
        }
        if !self.ticket.exact(inner)?.attempted
            || !parent.ticket.exact(inner)?.attempted
            || !inner
                .resources
                .get(&(Family::Terminal, parent.id()))
                .is_some_and(|value| Arc::ptr_eq(value, &parent.resources))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }

    fn retire_synchronous(&mut self, inner: &mut Inner, family: Family) -> Result<()> {
        if self.ticket.family != family
            || !self.ticket.exact(inner)?.attempted
            || !inner
                .resources
                .get(&(family, self.id()))
                .is_some_and(|value| Arc::ptr_eq(value, &self.resources))
        {
            return Err(UNAVAILABLE.into());
        }
        next(inner)?;
        inner.entries.remove(&(family, self.id()));
        inner.resources.remove(&(family, self.id()));
        self.ticket.returned = true;
        Ok(())
    }

    /// Only the synchronous native Explorer adapter can issue this sealed proof.
    /// No generic callback result, stored phase, or completion bool is accepted.
    pub(crate) fn settle_file(
        mut self,
        proof: crate::ide_workspace::NativeFileCompletion,
    ) -> Result<()> {
        let mut inner = self.ticket.owner.lock()?;
        if self.ticket.family != Family::FileEntry
            || !self.ticket.exact(&mut inner)?.attempted
            || !proof.matches(self.id(), &self.resources)
            || !inner
                .resources
                .get(&(self.ticket.family, self.id()))
                .is_some_and(|value| Arc::ptr_eq(value, &self.resources))
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        inner.entries.remove(&(self.ticket.family, self.id()));
        inner.resources.remove(&(self.ticket.family, self.id()));
        self.ticket.returned = true;
        Ok(())
    }
}

fn descriptor(family: Family, project: Uuid, request: &impl serde::Serialize) -> Result<Scope> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(b"CodeSwitchOS/native-workbench/input/v1\0");
    let mut output = DescriptorHash { hash, bytes: 0 };
    serde_json::to_writer(&mut output, request).map_err(|_| UNAVAILABLE)?;
    Ok(Scope::Workbench {
        family,
        project,
        request_digest: format!("{:x}", output.hash.finalize()),
    })
}
struct DescriptorHash {
    hash: sha2::Sha256,
    bytes: usize,
}
impl std::io::Write for DescriptorHash {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        use sha2::Digest;
        let next = self
            .bytes
            .checked_add(bytes.len())
            .filter(|n| *n <= 128 * 1024)
            .ok_or_else(|| std::io::Error::other(UNAVAILABLE))?;
        self.hash.update(bytes);
        self.bytes = next;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Retained {
    pub(crate) fn bind_runtime(
        &self,
        runtime: &Arc<Mutex<crate::DesktopRuntime>>,
    ) -> Result<Arc<Resources>> {
        let mut state = self.0.lock().map_err(|_| UNAVAILABLE)?;
        if !matches!(*state, RetainedState::Pending(_)) {
            return Err(UNAVAILABLE.into());
        }
        let RetainedState::Pending(pending) = std::mem::replace(&mut *state, RetainedState::Lost)
        else {
            unreachable!()
        };
        let original = pending.bind_runtime(runtime)?;
        let resources = Arc::clone(original.resources());
        *state = RetainedState::Original(original);
        Ok(resources)
    }
    pub(crate) fn resources(&self) -> Result<Arc<Resources>> {
        match &*self.0.lock().map_err(|_| UNAVAILABLE)? {
            RetainedState::Original(original) => Ok(Arc::clone(original.resources())),
            _ => Err(UNAVAILABLE.into()),
        }
    }
}

#[cfg(test)]
#[path = "native_activity_workbench_tests.rs"]
mod tests;
