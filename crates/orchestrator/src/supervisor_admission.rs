//! Supervisor-only admission over the original read-only directory object.
use super::*;
use crate::{
    admission_workspace::HeldAdmissionDirectory,
    qualification::{
        QualificationReference, QualificationService, QualifiedSupervisorRegistration,
    },
};
use std::os::fd::BorrowedFd;

pub(crate) struct SupervisorAdmission<'store> {
    service: AdmissionService<'store>,
    registration: QualifiedSupervisorRegistration,
    directory: HeldAdmissionDirectory,
}
impl<'store> SupervisorAdmission<'store> {
    pub(crate) fn new(
        service: AdmissionService<'store>,
        session: &CoreSession,
        registration: QualifiedSupervisorRegistration,
    ) -> Result<Self> {
        let store = service.store_ref();
        QualificationService::new(store)
            .validate_supervisor_registration(session, &registration)?;
        let _guard = store.dispatch_guard().map_err(persistence)?;
        let snapshot = service.snapshot()?;
        let profile = snapshot
            .profiles
            .get(&registration.profile_id())
            .ok_or_else(|| invalid("Missing supervisor profile"))?;
        require_reference(profile.qualification.as_ref(), &registration)?;
        if profile.role != AdmissionRole::Supervisor || profile.workspace_write {
            return Err(denied("Supervisor has no writer scope"));
        }
        let directory = HeldAdmissionDirectory::hold(&profile.working_directory)?;
        Ok(Self {
            service,
            registration,
            directory,
        })
    }
    pub(crate) fn store(&self) -> &'store Store {
        self.service.store
    }
    pub(crate) fn service(&self) -> &AdmissionService<'store> {
        &self.service
    }
    pub(crate) fn directory_fd(&self) -> BorrowedFd<'_> {
        self.directory.directory_fd()
    }
    pub(crate) fn prepare_turn(
        &self,
        session: &CoreSession,
        request: &AdmitRequest,
    ) -> Result<PreparedTurnContext> {
        self.check_registration(session, request)?;
        self.service.prepare_turn(session, request)
    }
    fn check_registration(&self, session: &CoreSession, request: &AdmitRequest) -> Result<()> {
        if !matches!(request.subject, AdmissionSubject::Supervisor { .. })
            || request.profile_id != self.registration.profile_id()
        {
            return Err(denied("Supervisor owner does not match this request"));
        }
        QualificationService::new(self.store())
            .validate_supervisor_registration(session, &self.registration)?;
        self.directory.verify()
    }
    pub(crate) fn prepared_control_guard(
        &self,
        session: &CoreSession,
        request: &AdmitRequest,
        launch: &RunnerLaunch,
    ) -> Result<DispatchGuard<'_>> {
        launch.validate().map_err(persistence)?;
        self.check_registration(session, request)?;
        let guard = self.store().dispatch_guard().map_err(persistence)?;
        let current = self.service.current_run(
            session,
            &request.subject,
            DispatchPhase::Prepared,
            None,
            None,
        )?;
        let snapshot = self.service.snapshot()?;
        let profile = eligible_profile(
            self.store(),
            &snapshot,
            request.profile_id,
            &current.connection,
            AdmissionRole::Supervisor,
        )?;
        require_reference(profile.qualification.as_ref(), &self.registration)?;
        validate_profile_scope(profile, &current)?;
        if profile.qualification.is_none()
            || profile.workspace_write
            || current.project_id != self.registration.project_id()
            || current.policy_revision != self.registration.policy_revision()
        {
            return Err(denied("Supervisor qualification scope changed"));
        }
        let policy = eligible_policy(
            &snapshot,
            current.project_id,
            current.policy_revision,
            request.profile_id,
            request.mode,
        )?;
        check_capacity(&snapshot, policy, &current.connection)?;
        let binding = intent_binding(
            session,
            &request.subject,
            request.dispatch_id,
            profile,
            &current,
        )?;
        if profile.launch_command_digest.as_deref()
            != Some(launch_command_digest(&launch.command, &launch.policy)?.as_str())
            || launch.command.working_directory != profile.working_directory.canonical_path
            || launch.binding.core_instance != session.instance()
            || launch.binding.core_generation != session.generation()
            || launch.binding.run_id != request.subject.run_id()
            || launch.binding.action_id != request.subject.action_id()
            || launch.binding.dispatch_id != request.dispatch_id
            || launch.binding.runner_instance != current.runner_instance
            || launch.binding.scope
                != (RunnerScope::Supervisor {
                    generation: request.subject.generation(),
                })
            || launch.binding.authority_digest != binding.authority_digest
        {
            return Err(denied(
                "Supervisor launch differs from its exact native binding",
            ));
        }
        self.directory.verify()?;
        if profile.expires_at_ms <= now_ms() {
            return Err(denied("Supervisor profile expired"));
        }
        Ok(guard)
    }
    pub(crate) fn claimed_write_guard(
        &self,
        session: &CoreSession,
        request: &AdmitRequest,
    ) -> Result<DispatchGuard<'_>> {
        self.check_registration(session, request)?;
        let guard = self.store().dispatch_guard().map_err(persistence)?;
        let snapshot = self.service.snapshot()?;
        let record = snapshot
            .attempts
            .get(&request.dispatch_id)
            .ok_or_else(|| invalid("Unknown supervisor attempt"))?;
        if record.state != AdmissionState::Claimed
            || record.subject != request.subject
            || record.profile_id != request.profile_id
            || record.core_instance != session.instance()
            || record.core_generation != session.generation()
        {
            return Err(denied(
                "Supervisor write requires this original claimed attempt",
            ));
        }
        let current = self.service.current_run(
            session,
            &record.subject,
            DispatchPhase::Claimed(request.dispatch_id),
            None,
            None,
        )?;
        let profile = eligible_profile(
            self.store(),
            &snapshot,
            record.profile_id,
            &current.connection,
            AdmissionRole::Supervisor,
        )?;
        if profile.qualification.is_none() || profile.workspace_write {
            return Err(denied("Supervisor qualification required"));
        }
        require_reference(profile.qualification.as_ref(), &self.registration)?;
        validate_profile_scope(profile, &current)?;
        validate_admitted_context(session, record, profile, &current)?;
        eligible_policy(
            &snapshot,
            current.project_id,
            current.policy_revision,
            record.profile_id,
            record.mode,
        )?;
        check_reserved_capacity(&snapshot, record)?;
        validate_claimed_ack(&snapshot, record)?;
        self.directory.verify()?;
        if profile.expires_at_ms <= now_ms() {
            return Err(denied("Supervisor profile expired"));
        }
        self.service.recheck_runtime_policy(&guard, record)?;
        Ok(guard)
    }
}
// Called from owner construction and both held-dispatch guards. Readiness,
// account, file, policy and scope validation remain separate mandatory checks.
fn require_reference(
    current: Option<&QualificationReference>,
    registration: &QualifiedSupervisorRegistration,
) -> Result<()> {
    if current != Some(registration.reference()) {
        return Err(denied("Supervisor qualification reference changed"));
    }
    Ok(())
}
#[cfg(test)]
#[path = "supervisor_admission_tests.rs"]
mod tests;
