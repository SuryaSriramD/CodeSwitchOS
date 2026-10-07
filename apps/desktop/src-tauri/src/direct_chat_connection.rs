//! Saved app connection checks at existing provider transport write boundaries.
//! This does not grant qualification, spend approval, or containment authority.
use super::*;
use codeswitch_orchestrator::connections::ProviderSubmissionBinding;
use std::path::Path;

#[derive(Clone)]
pub(crate) struct ConnectionFence {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    binding: ProviderSubmissionBinding,
    #[cfg(test)]
    _fixture: Option<Arc<tempfile::TempDir>>,
}
impl std::fmt::Debug for ConnectionFence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ConnectionFence(original native owner)")
    }
}
impl ConnectionFence {
    pub fn prepare(
        backend: &Backend,
        tools: &Tools,
        provider: ChatProvider,
        request: &str,
        project: &str,
    ) -> Result<Self> {
        let readiness = backend.service.runtime_policy_readiness();
        if !readiness.inference_enabled {
            return Err(readiness
                .reason
                .unwrap_or_else(|| "New inference is disabled by signed runtime policy".into()));
        }
        let runtime = provider
            .program(tools)
            .ok_or("The provider runtime is unavailable")?
            .canonicalize()
            .map_err(|_| "The provider runtime is unavailable")?;
        let measured = codeswitch_providers::qualification::measure_runtime_file(&runtime)
            .map_err(|e| e.to_string())?;
        let kind = match provider {
            ChatProvider::Codex => codeswitch_providers::ProviderKind::Codex,
            ChatProvider::Claude => codeswitch_providers::ProviderKind::Claude,
        };
        let binding = backend
            .service
            .prepare_provider_submission(
                &backend.session,
                kind,
                Uuid::parse_str(request)
                    .map_err(|_| "Original provider request UUID is invalid")?,
                Uuid::parse_str(project)
                    .map_err(|_| "Original provider project UUID is invalid")?,
                provider.version(),
                &measured,
            )
            .map_err(|error| error.to_string())?;
        Ok(Self {
            service: Arc::clone(&backend.service),
            session: Arc::clone(&backend.session),
            binding,
            #[cfg(test)]
            _fixture: None,
        })
    }
    pub fn check(&self) -> Result<()> {
        self.service
            .with_provider_submission(&self.session, &self.binding, || Ok(()))
            .map_err(|error| error.to_string())
    }
    pub fn check_program(&self, program: &Path) -> Result<()> {
        if program != self.binding.measured_runtime().path {
            return Err(
                "The native command differs from the original measured provider runtime".into(),
            );
        }
        self.check()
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

#[cfg(test)]
impl ConnectionFence {
    /// Explicit synthetic process fixture: uses the same durable signed-policy
    /// and measured-file checks as native writes, with a test-only keyring.
    pub fn synthetic_fixture(tools: &Tools, root: &Path, provider: ChatProvider) -> Result<Self> {
        let directory = Arc::new(tempfile::tempdir().map_err(|e| e.to_string())?);
        let store = codeswitch_storage::Store::open(directory.path().join("policy.db"), &[93; 32])
            .map_err(|e| e.to_string())?;
        let service = Arc::new(crate::runtime_policy_fixture::coordinator(store));
        let session = Arc::new(
            service
                .begin_execution_lifecycle()
                .map_err(|e| e.to_string())?,
        );
        let snapshot = service
            .execute(codeswitch_orchestrator::Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: codeswitch_orchestrator::Actor::User,
                operation: codeswitch_orchestrator::Operation::CreateProject {
                    name: "Synthetic transport policy fixture".into(),
                    root_path: root.to_string_lossy().into_owned(),
                },
            })
            .map_err(|e| e.to_string())?;
        let project = Uuid::parse_str(&snapshot.project.ok_or("Fixture project unavailable")?.id)
            .map_err(|e| e.to_string())?;
        let kind = match provider {
            ChatProvider::Codex => codeswitch_providers::ProviderKind::Codex,
            ChatProvider::Claude => codeswitch_providers::ProviderKind::Claude,
        };
        let runtime = provider
            .program(tools)
            .ok_or("Fixture executable unavailable")?
            .canonicalize()
            .map_err(|_| "Fixture executable unavailable")?;
        let measured = codeswitch_providers::qualification::measure_runtime_file(&runtime)
            .map_err(|e| e.to_string())?;
        let binding = service
            .prepare_provider_submission(
                &session,
                kind,
                Uuid::new_v4(),
                project,
                provider.version(),
                &measured,
            )
            .map_err(|e| e.to_string())?;
        Ok(Self {
            service,
            session,
            binding,
            _fixture: Some(directory),
        })
    }
}
