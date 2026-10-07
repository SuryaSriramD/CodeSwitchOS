//! Enforce saved app disconnect/replacement on existing ordinary transports.
//! This is a narrowing connection fence, not qualification or spending admission.
use super::*;
use crate::execution::{CoreSession, ExecutionAuthority};

/// Frozen by the native owner before queueing a turn. No Deserialize: IPC and
/// historical receipts cannot replace the original observed binding.
#[derive(Debug, Clone)]
pub struct ProviderSubmissionBinding {
    provider: ProviderKind,
    connection: Option<ProviderConnection>,
    core_instance: Uuid,
    core_generation: u64,
}

fn current_core(service: &CoordinatorService, session: &CoreSession) -> Result<()> {
    let execution = ExecutionAuthority::new(&service.store).snapshot()?;
    if execution.core_instance != Some(session.instance())
        || execution.core_generation != session.generation()
    {
        return Err(Error::Permission(
            "The provider submission belongs to an earlier app lifecycle".into(),
        ));
    }
    Ok(())
}

fn saved_connection(
    service: &CoordinatorService,
    provider: ProviderKind,
) -> Result<Option<ProviderConnection>> {
    let mut matches = service
        .connections()?
        .connections
        .into_iter()
        .filter(|entry| entry.provider == provider);
    let selected = matches.next();
    if matches.next().is_some()
        || selected.as_ref().is_some_and(|entry| {
            !Uuid::parse_str(&entry.id).is_ok_and(|id| !id.is_nil())
                || entry.generation == 0
                || entry.account_fingerprint.len() != 64
                || !entry
                    .account_fingerprint
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
                || entry.version.is_empty()
                || entry.version.len() > 256
        })
    {
        return Err(Error::Persistence(
            "The saved provider binding is inconsistent; further input is blocked".into(),
        ));
    }
    Ok(selected)
}

impl CoordinatorService {
    /// Existing never-enrolled chats keep their current execution behavior.
    /// An explicit app disconnect is authoritative even if the CLI is signed in.
    /// No native status check or automatic reconnect occurs in this method.
    pub fn prepare_provider_submission(
        &self,
        session: &CoreSession,
        provider: ProviderKind,
    ) -> Result<ProviderSubmissionBinding> {
        let _gate = self.store.dispatch_guard().map_err(persistence)?;
        current_core(self, session)?;
        let connection = saved_connection(self, provider)?;
        if connection
            .as_ref()
            .is_some_and(|entry| entry.status != ConnectionStatus::Connected)
        {
            return Err(Error::Permission("This provider is disconnected from CodeSwitchOS. Reconnect it in Connections before sending a new message.".into()));
        }
        Ok(ProviderSubmissionBinding {
            provider,
            connection,
            core_instance: session.instance(),
            core_generation: session.generation(),
        })
    }

    /// Serialize each bounded outbound write with saved connection changes.
    /// The closure must only perform the native nonblocking write; it must not
    /// await output or call another coordinator mutation while holding the gate.
    pub fn with_provider_submission<T>(
        &self,
        session: &CoreSession,
        binding: &ProviderSubmissionBinding,
        write: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let _gate = self.store.dispatch_guard().map_err(persistence)?;
        current_core(self, session)?;
        if binding.core_instance != session.instance()
            || binding.core_generation != session.generation()
        {
            return Err(Error::Permission(
                "The original provider submission is no longer active".into(),
            ));
        }
        let current = saved_connection(self, binding.provider)?;
        if current != binding.connection
            || current
                .as_ref()
                .is_some_and(|entry| entry.status != ConnectionStatus::Connected)
        {
            return Err(Error::Permission("The app provider connection was disconnected or replaced. No more input will be sent for this turn; inspect the original turn before starting again.".into()));
        }
        write()
    }
}

#[cfg(test)]
#[path = "provider_submission_tests.rs"]
mod tests;
