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
            | Family::ScmInspection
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
    if !family_supported(family) || id.is_nil() || project.is_nil() {
        return Err(UNAVAILABLE.into());
    }
    let scope = descriptor(family, project, request)?;
    let mut inner = owner.lock()?;
    if inner.entries.contains_key(&(family, id)) {
        // This includes held/lost/returned owners and is allowed while closed.
        // The caller may only authenticate/read the exact original request.
        return Ok(Admission::Existing);
    }
    if inner.capture.is_some() || inner.entries.len() >= LIMIT {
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
        })
    }
    pub(crate) fn bind_retained(mut self, original: &Resources) -> Result<Original> {
        let resources = original.bind_ticket(&mut self.ticket, self.scope.clone())?;
        self.ticket.begin()?;
        Ok(Original {
            ticket: self.ticket,
            resources,
            scope: self.scope,
        })
    }
    pub(crate) fn retain(self) -> Arc<Retained> {
        Arc::new(Retained(Mutex::new(RetainedState::Pending(self))))
    }
}
impl Original {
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
