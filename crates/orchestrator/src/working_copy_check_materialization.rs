//! Fresh evaluation check copies use the same retained physical owner as agents.
use super::*;
use crate::project_lifecycle::ActiveProjectFence;
use std::{
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    sync::Arc,
};

impl CoordinatorService {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn materialize_evaluation_check_copy(
        &self,
        session: &CoreSession,
        original: &WorkingCopyBinding,
        output: &WorkingCopyBinding,
        baseline: &AgentBaseline,
        app_parent: &Path,
        lifecycle: &ActiveProjectFence,
    ) -> Result<(ResolvedWorkingCopy, String)> {
        if original.working_copy_id != "original"
            || output.project_id != original.project_id
            || !output.working_copy_id.starts_with("agent:")
        {
            return Err(Error::Permission(
                "Evaluation copies must retain their original project and output binding.".into(),
            ));
        }
        let initial = self.store.dispatch_guard().map_err(persist)?;
        check_session(self, session)?;
        require_baseline_lifecycle(self, original.project_id, lifecycle)?;
        let source = self.verify_working_copy(session, original)?;
        let output_root = self.verify_working_copy(session, output)?;
        if baseline.snapshot().source_root() != output_root {
            return Err(Error::Permission(
                "Check baseline belongs to another evaluation output.".into(),
            ));
        }
        baseline.snapshot().verify_integrity().map_err(persist)?;
        // Native parent setup is fenced independently of the retained child
        // intent. It cannot issue a second materialization from historical paths.
        std::fs::create_dir_all(app_parent).map_err(persist)?;
        let meta = std::fs::symlink_metadata(app_parent).map_err(persist)?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err(Error::Permission("Private check parent changed.".into()));
        }
        let parent = app_parent.canonicalize().map_err(persist)?;
        self.verify_managed_root(&parent)?;
        if [&source, &output_root]
            .iter()
            .any(|root| parent.starts_with(root) || root.starts_with(&parent))
        {
            return Err(Error::Permission(
                "Checks must run outside the project and provider output.".into(),
            ));
        }
        let parent_file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&parent)
            .map_err(persist)?;
        let held = parent_file.metadata().map_err(persist)?;
        if meta.dev() != held.dev() || meta.ino() != held.ino() {
            return Err(Error::Permission("Private check parent changed.".into()));
        }
        parent_file
            .set_permissions(std::fs::Permissions::from_mode(0o700))
            .map_err(persist)?;
        drop(initial);
        store_baseline_with_original_lifecycle(
            self,
            session,
            original.project_id,
            baseline,
            Some(lifecycle),
            None,
        )?;
        self.materialize_original_agent_copy(
            session,
            original,
            Arc::new(baseline.clone()),
            &parent,
            &parent_file,
            lifecycle,
        )
    }
}
