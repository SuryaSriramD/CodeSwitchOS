//! Saved app connection checks at existing provider transport write boundaries.
//! This does not grant qualification, spend approval, or containment authority.
use super::*;
use codeswitch_orchestrator::connections::ProviderSubmissionBinding;

#[derive(Clone)]
pub(crate) struct ConnectionFence {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    binding: ProviderSubmissionBinding,
}
impl std::fmt::Debug for ConnectionFence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ConnectionFence(original native owner)")
    }
}
impl ConnectionFence {
    pub fn prepare(backend: &Backend, provider: ChatProvider) -> Result<Self> {
        let provider = match provider {
            ChatProvider::Codex => codeswitch_providers::ProviderKind::Codex,
            ChatProvider::Claude => codeswitch_providers::ProviderKind::Claude,
        };
        let binding = backend
            .service
            .prepare_provider_submission(&backend.session, provider)
            .map_err(|error| error.to_string())?;
        Ok(Self {
            service: Arc::clone(&backend.service),
            session: Arc::clone(&backend.session),
            binding,
        })
    }
    pub fn check(&self) -> Result<()> {
        self.service
            .with_provider_submission(&self.session, &self.binding, || Ok(()))
            .map_err(|error| error.to_string())
    }
    pub fn write(
        &self,
        write: impl FnOnce() -> std::io::Result<usize>,
    ) -> Result<std::io::Result<usize>> {
        self.service
            .with_provider_submission(&self.session, &self.binding, || Ok(write()))
            .map_err(|error| error.to_string())
    }
}
