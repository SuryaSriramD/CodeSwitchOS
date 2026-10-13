//! The original startup worker initializes only proven-empty shared admission.
//! No runtime, provider permission or spending authority is created here.
use super::StartupControl;
use codeswitch_orchestrator::{
    admission::{initialization::AdmissionInitialization, AdmissionSnapshot},
    execution::CoreSession,
    service::CoordinatorService,
};
use serde::Serialize;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Phase {
    #[default]
    Pending,
    Inspecting,
    Ready,
    Unavailable,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Observation {
    pub phase: Phase,
    pub original: Option<Uuid>,
    pub error: Option<String>,
}
impl StartupControl {
    /// Only called inside the original retained worker, after Core startup and
    /// before publishing service/resources to runtime or background producers.
    pub(crate) fn initialize_admission(&self, service: &CoordinatorService, session: &CoreSession) {
        {
            let Ok(mut state) = self.admission.lock() else {
                return;
            };
            if state.phase != Phase::Pending {
                return;
            }
            state.phase = Phase::Inspecting;
        }
        let result = self.initialize_admission_original(service, session);
        if let Ok(mut state) = self.admission.lock() {
            match result {
                Ok(()) if !self.stop_token().is_cancelled() => {
                    state.phase = Phase::Ready;
                    state.error = None;
                }
                Ok(()) | Err(()) => {
                    state.phase = Phase::Unavailable;
                    state.error = Some("Execution admission could not be authenticated or initialized. History remains available; inference stays blocked.".into());
                }
            }
        }
    }
    fn initialize_admission_original(
        &self,
        service: &CoordinatorService,
        session: &CoreSession,
    ) -> Result<(), ()> {
        if self.stop_token().is_cancelled() {
            return Err(());
        }
        // An authenticated old positive head is not proof that it is the newest
        // protected write. Cold startup closes the original namespace first.
        if let Some(mut inspection) = service
            .prepare_admission_current_inspection(session)
            .map_err(|_| ())?
        {
            while !inspection.progress().complete {
                if self.stop_token().is_cancelled() {
                    return Err(());
                }
                service
                    .advance_admission_current_inspection(session, &mut inspection)
                    .map_err(|_| ())?;
            }
        }
        if self.stop_token().is_cancelled() {
            return Err(());
        }
        if service
            .inspect_admission_initialization(session)
            .map_err(|_| ())?
            .is_some()
        {
            return self.admission_step();
        }
        let original = Uuid::new_v4();
        // Original identity is retained before any census or write. A lost
        // response uses only the fixed historical original; it is never rerolled.
        self.admission.lock().map_err(|_| ())?.original = Some(original);
        let mut owner = service
            .prepare_admission_initialization(session, original)
            .map_err(|_| ())?;
        loop {
            if self.stop_token().is_cancelled() {
                return Err(());
            }
            let progress = service
                .advance_admission_initialization(session, &mut owner)
                .map_err(|_| ())?;
            if progress.complete {
                break;
            }
        }
        if self.stop_token().is_cancelled() {
            return Err(());
        }
        if persist(service, session, &mut owner).is_ok() {
            return self.admission_step();
        }
        // Historical success alone cannot fill in a missing current head.
        let recorded = service
            .read_original_admission_initialization(session, original)
            .map_err(|_| ())?
            .ok_or(())?;
        let current = service
            .inspect_admission_initialization(session)
            .map_err(|_| ())?
            .ok_or(())?;
        if serde_json::to_value(recorded).map_err(|_| ())?
            != serde_json::to_value(current).map_err(|_| ())?
        {
            return Err(());
        }
        self.admission_step()
    }
    fn admission_step(&self) -> Result<(), ()> {
        if self.stop_token().is_cancelled() {
            Err(())
        } else {
            Ok(())
        }
    }
}
fn persist(
    service: &CoordinatorService,
    session: &CoreSession,
    original: &mut AdmissionInitialization,
) -> codeswitch_orchestrator::Result<AdmissionSnapshot> {
    let value = service.finish_admission_initialization(session, original)?;
    #[cfg(test)]
    if let Some(stop) = STOP_AFTER_PERSIST.with(|slot| slot.borrow_mut().take()) {
        stop.cancel();
    }
    #[cfg(test)]
    if LOSE_REPLY.replace(false) {
        return Err(codeswitch_orchestrator::Error::Persistence(
            "synthetic lost initialization reply".into(),
        ));
    }
    Ok(value)
}
#[cfg(test)]
thread_local! { static LOSE_REPLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
#[cfg(test)]
thread_local! { static STOP_AFTER_PERSIST: std::cell::RefCell<Option<codeswitch_storage::BackupStop>> = const { std::cell::RefCell::new(None) }; }

#[cfg(test)]
pub(crate) fn initialize_fixture(service: &CoordinatorService, session: &CoreSession) {
    let startup = StartupControl::new();
    startup.initialize_admission(service, session);
    assert_eq!(startup.admission.lock().unwrap().phase, Phase::Ready);
}

#[cfg(test)]
#[path = "admission_startup_tests.rs"]
mod tests;
