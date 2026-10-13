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
    learning: Option<Arc<codeswitch_orchestrator::learning_evaluation::PreparedLearningContext>>,
    blobs: Option<Arc<codeswitch_storage::BlobStore>>,
    recall: Option<Arc<codeswitch_orchestrator::recall::PreparedRecallContext>>,
    #[cfg(test)]
    _fixture: Option<Arc<SyntheticConnectionOwner>>,
}
#[cfg(test)]
struct SyntheticConnectionOwner {
    // The genuine startup lease and selected Store/Core remain alive until the
    // last cloned fixture fence ends; directory cleanup follows native custody.
    _native: crate::runtime_policy_fixture::ProviderCurrentFixture,
    _directory: tempfile::TempDir,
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
            learning: None,
            recall: None,
            blobs: Some(Arc::clone(&backend.blobs)),
            #[cfg(test)]
            _fixture: None,
        })
    }
    pub fn bind_learning(
        mut self,
        prepared: codeswitch_orchestrator::learning_evaluation::PreparedLearningContext,
    ) -> Result<Self> {
        let blobs = self
            .blobs
            .as_ref()
            .ok_or("Original learning blob owner is unavailable")?;
        self.service
            .bind_provider_learning_context(&self.session, &self.binding, &prepared, blobs)
            .map_err(|e| e.to_string())?;
        self.learning = Some(Arc::new(prepared));
        Ok(self)
    }
    pub fn bind_recall(
        mut self,
        prepared: codeswitch_orchestrator::recall::PreparedRecallContext,
    ) -> Result<Self> {
        self.service
            .bind_provider_recall_context(
                &self.session,
                &self.binding,
                self.learning
                    .as_ref()
                    .ok_or("Original learning preparation is unavailable")?,
                &prepared,
                self.blobs
                    .as_ref()
                    .ok_or("Original recall blob owner is unavailable")?,
            )
            .map_err(|e| e.to_string())?;
        self.recall = Some(Arc::new(prepared));
        Ok(self)
    }
    fn with_checked<T>(
        &self,
        write: impl FnOnce() -> codeswitch_orchestrator::Result<T>,
    ) -> Result<T> {
        if let Some(recall) = &self.recall {
            return self
                .service
                .with_provider_submission_recall(
                    &self.session,
                    &self.binding,
                    self.learning
                        .as_ref()
                        .ok_or("Original learning preparation is unavailable")?,
                    recall,
                    self.blobs
                        .as_ref()
                        .ok_or("Original recall blob owner is unavailable")?,
                    write,
                )
                .map_err(|e| e.to_string());
        }
        match &self.learning {
            Some(prepared) => self.service.with_provider_submission_learning(
                &self.session,
                &self.binding,
                prepared,
                self.blobs
                    .as_ref()
                    .ok_or("Original learning blob owner is unavailable")?,
                write,
            ),
            None => self
                .service
                .with_provider_submission(&self.session, &self.binding, write),
        }
        .map_err(|error| error.to_string())
    }
    pub fn check(&self) -> Result<()> {
        self.with_checked(|| Ok(()))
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
        self.with_checked(|| Ok(write()))
    }
}

#[cfg(test)]
impl ConnectionFence {
    /// Explicit synthetic process fixture: uses the same durable signed-policy
    /// and measured-file checks as native writes, with a test-only keyring.
    pub fn synthetic_fixture(tools: &Tools, root: &Path, provider: ChatProvider) -> Result<Self> {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .map_err(|e| e.to_string())?;
        let native =
            crate::runtime_policy_fixture::provider_current_backend(directory.path(), &[93; 32]);
        let service = Arc::clone(&native.service);
        let session = Arc::clone(&native.session);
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
        // This is setup-only real bounded proof after the fixture project
        // publication. Outbound writes retain their cheap original checks.
        crate::runtime_policy_fixture::warm_provider_current(
            &service,
            &session,
            &native._application_lock,
        );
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
            learning: None,
            recall: None,
            blobs: None,
            _fixture: Some(Arc::new(SyntheticConnectionOwner {
                _native: native,
                _directory: directory,
            })),
        })
    }
}
