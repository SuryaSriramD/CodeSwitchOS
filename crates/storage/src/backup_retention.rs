//! Read-only recovery mapping and explicit, conservatively gated retention.
use super::*;
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoredCopyLocation {
    pub working_copy_id: String,
    pub project_id: String,
    pub saved_root: PathBuf,
    pub restored_root: Option<PathBuf>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoredGeneration {
    #[serde(with = "codec::uuid_serde")]
    pub id: Uuid,
    pub directory: PathBuf,
    pub active: bool,
    pub managed_workspaces: bool,
    pub copies: Vec<RestoredCopyLocation>,
    pub root_mappings: Vec<RestoredRootMapping>,
    pub artifacts: Vec<RestoredArtifactLocation>,
}
fn generation(
    owner: &OfflineBackupAccess,
    id: Uuid,
) -> BackupResult<(Directory, activation::Selection)> {
    owner.verify()?;
    if id.is_nil() || owner.activation_owner.is_some() {
        return Err(BackupError::InvalidPackage);
    }
    let dir = owner
        .root
        .child("restored-stores")?
        .child(&id.to_string())?;
    let record: activation::Selection = codec::decode_activation(
        &owner.key,
        &small(
            &dir,
            "activation.enc",
            codec::MAX_SMALL_ENCRYPTED,
            &owner.budget,
        )?,
        &mut || owner.budget.check(),
    )?;
    activation::validate(&record)?;
    if record.id != id || record.root != dir.id {
        return Err(BackupError::Drift);
    }
    managed::validate_mappings(&record.root_mappings, &dir.path)?;
    Ok((dir, record))
}
impl OfflineBackupAccess {
    /// Map saved catalogue roots into this generation for inspection only.
    /// No original project path is opened and no executable binding is created.
    pub fn inspect_restored_generation(&self, id: Uuid) -> BackupResult<RestoredGeneration> {
        let (dir, record) = generation(self, id)?;
        let (_lock, _identity) = acquire_application_lock(&dir, &self.budget)?;
        source_sidecars(&dir, &self.budget)?;
        let file = dir.read("projects.db")?;
        let before = stamp(&file)?;
        let connection = keyed(&dir.path.join("projects.db"), &self.key, true, &self.budget)?;
        verify_database(&connection, &self.key, &self.budget)?;
        use rusqlite::OptionalExtension;
        let encoded: Option<String> = sql(&connection, &self.budget, || {
            Ok(connection
                .query_row(
                    "SELECT value_json FROM projections WHERE projection_key = ?1",
                    ["project.managed-agent-copies.v1"],
                    |row| row.get(0),
                )
                .optional()?)
        })?;
        let root_mappings =
            activation::generation_mappings(&dir, &record, &self.key, &self.budget)?;
        let mut artifacts = root_mappings
            .iter()
            .filter(|m| root_mappings.iter().find(|n| n.kind == m.kind) == Some(m))
            .map(|m| RestoredArtifactLocation {
                kind: m.kind,
                record_id: None,
                project_id: None,
                saved_root: m.source_prefix.clone(),
                restored_root: Some(m.restored_prefix.clone()),
                inspection_only: true,
            })
            .collect::<Vec<_>>();
        let mut copies = Vec::new();
        if let Some(encoded) = encoded {
            if encoded.len() > 4 * 1024 * 1024 {
                return Err(BackupError::LimitExceeded);
            }
            let value: serde_json::Value =
                serde_json::from_str(&encoded).map_err(|_| BackupError::InvalidPackage)?;
            let entries = value
                .get("copies")
                .and_then(|v| v.as_array())
                .filter(|v| v.len() <= 256)
                .ok_or(BackupError::InvalidPackage)?;
            for entry in entries {
                self.budget.check()?;
                let id = entry
                    .get("id")
                    .and_then(|v| v.as_str())
                    .filter(|v| v.len() <= 128)
                    .ok_or(BackupError::InvalidPackage)?;
                let project = entry
                    .get("projectId")
                    .and_then(|v| v.as_str())
                    .filter(|v| Uuid::parse_str(v).is_ok())
                    .ok_or(BackupError::InvalidPackage)?;
                let saved = entry
                    .get("root")
                    .and_then(|v| v.as_str())
                    .filter(|v| v.len() <= 4096)
                    .ok_or(BackupError::InvalidPackage)?;
                let saved = PathBuf::from(saved);
                let mapped = map_saved(&dir, &root_mappings, &saved);
                let restored_root = mapped.as_ref().map(|(_, path)| path.clone());
                artifacts.push(RestoredArtifactLocation {
                    kind: mapped
                        .as_ref()
                        .map_or(ManagedRootKind::Workspaces, |(kind, _)| *kind),
                    record_id: Some(id.into()),
                    project_id: Some(project.into()),
                    saved_root: saved.clone(),
                    restored_root: restored_root.clone(),
                    inspection_only: true,
                });
                copies.push(RestoredCopyLocation {
                    working_copy_id: id.into(),
                    project_id: project.into(),
                    saved_root: saved,
                    restored_root,
                });
            }
        }
        let mut statement=connection.prepare("SELECT projection_key,value_json FROM projections WHERE projection_key LIKE 'project.peer-integration.v1.%' OR projection_key LIKE 'project.learning-evaluations.v1.%' LIMIT 1025")?;
        let mut rows = statement.query([])?;
        let mut count = 0;
        while let Some(row) = rows.next()? {
            self.budget.check()?;
            count += 1;
            if count > 1024 {
                return Err(BackupError::LimitExceeded);
            }
            let key: String = row.get(0)?;
            let encoded: String = row.get(1)?;
            if encoded.len() > 4 * 1024 * 1024 {
                return Err(BackupError::LimitExceeded);
            }
            let value: serde_json::Value =
                serde_json::from_str(&encoded).map_err(|_| BackupError::InvalidPackage)?;
            if key.starts_with("project.peer-integration.v1.") {
                if let Some(view) = value.get("view") {
                    if let Some(path) = view.get("candidatePath").and_then(|v| v.as_str()) {
                        if path.len() > 4096 {
                            return Err(BackupError::LimitExceeded);
                        }
                        let saved = PathBuf::from(path);
                        let mapped = map_saved(&dir, &root_mappings, &saved);
                        artifacts.push(RestoredArtifactLocation {
                            kind: mapped
                                .as_ref()
                                .map_or(ManagedRootKind::PeerIntegrations, |(kind, _)| *kind),
                            record_id: view.get("id").and_then(|v| v.as_str()).map(str::to_owned),
                            project_id: view
                                .get("projectId")
                                .and_then(|v| v.as_str())
                                .map(str::to_owned),
                            saved_root: saved,
                            restored_root: mapped.map(|(_, path)| path),
                            inspection_only: true,
                        });
                    }
                }
            } else if let Some(records) = value.get("records").and_then(|v| v.as_array()) {
                if records.len() > 256 {
                    return Err(BackupError::LimitExceeded);
                }
                for evaluation in records {
                    self.budget.check()?;
                    if let Some(view) = evaluation.get("view") {
                        if let Some(arms) = view.get("arms").and_then(|v| v.as_array()) {
                            if arms.len() > 4 {
                                return Err(BackupError::LimitExceeded);
                            }
                            for arm in arms {
                                if let Some(copy_id) = arm
                                    .pointer("/workingCopy/workingCopyId")
                                    .and_then(|v| v.as_str())
                                {
                                    if let Some(copy) =
                                        copies.iter().find(|c| c.working_copy_id == copy_id)
                                    {
                                        let mapped =
                                            map_saved(&dir, &root_mappings, &copy.saved_root);
                                        artifacts.push(RestoredArtifactLocation {
                                            kind: mapped.as_ref().map_or(
                                                ManagedRootKind::LearningEvaluations,
                                                |(kind, _)| *kind,
                                            ),
                                            record_id: view
                                                .get("id")
                                                .and_then(|v| v.as_str())
                                                .map(str::to_owned),
                                            project_id: Some(copy.project_id.clone()),
                                            saved_root: copy.saved_root.clone(),
                                            restored_root: copy.restored_root.clone(),
                                            inspection_only: true,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if artifacts.len() > 4096 {
                return Err(BackupError::LimitExceeded);
            }
        }
        drop(rows);
        drop(statement);
        drop(connection);
        if stamp(&file)? != before {
            return Err(BackupError::Drift);
        }
        dir.verify()?;
        self.verify()?;
        Ok(RestoredGeneration {
            id,
            directory: dir.path.clone(),
            active: active_store_path(&self.root.path, &self.key)? == dir.path,
            managed_workspaces: record.managed_workspaces,
            copies,
            root_mappings,
            artifacts,
        })
    }
    /// Read a bounded ordinary file through retained directories. Symlinks and
    /// traversal are rejected; this never grants an editor or runner capability.
    pub fn read_restored_managed_file(&self, id: Uuid, relative: &str) -> BackupResult<Vec<u8>> {
        self.read_restored_root_file(id, ManagedRootKind::Workspaces, relative)
    }
    pub fn read_restored_root_file(
        &self,
        id: Uuid,
        kind: ManagedRootKind,
        relative: &str,
    ) -> BackupResult<Vec<u8>> {
        let (dir, record) = generation(self, id)?;
        let (_lock, _identity) = acquire_application_lock(&dir, &self.budget)?;
        require_root(&dir, &record, &self.key, &self.budget, kind)?;
        let bytes = workspaces::inspect_file(&dir, kind, relative, &self.budget)?;
        dir.verify()?;
        self.verify()?;
        Ok(bytes)
    }
    pub fn list_restored_root_directory(
        &self,
        id: Uuid,
        kind: ManagedRootKind,
        relative: &str,
        cursor: Option<&RestoredDirectoryCursor>,
    ) -> BackupResult<RestoredDirectoryPage> {
        let (dir, record) = generation(self, id)?;
        let (_lock, _identity) = acquire_application_lock(&dir, &self.budget)?;
        require_root(&dir, &record, &self.key, &self.budget, kind)?;
        let page = workspaces::inspect_listing(&dir, id, kind, relative, cursor, &self.budget)?;
        dir.verify()?;
        self.verify()?;
        Ok(page)
    }
    /// Only the native host supplies the system Trash and authenticated owner
    /// predicate. Original/active stores cannot enter this path. No recursive
    /// unlink or PID-based inference is used; unproven ownership retains data.
    pub fn trash_restored_generation(
        &self,
        id: Uuid,
        request: Uuid,
        trash: &Path,
        quiescent: impl FnOnce(crate::Store) -> BackupResult<bool>,
    ) -> BackupResult<PathBuf> {
        if request.is_nil() {
            return Err(BackupError::InvalidPackage);
        }
        let (dir, _) = generation(self, id)?;
        if active_store_path(&self.root.path, &self.key)? == dir.path {
            return Err(BackupError::Busy);
        }
        let (lock, lock_id) = acquire_application_lock(&dir, &self.budget)?;
        // Authenticate an existing database and refuse sidecar redirection before
        // Store::open can perform its normal WAL/schema housekeeping.
        let source = OfflineBackupSource::from_locked(
            dir.retained_clone()?,
            lock.try_clone()?,
            lock_id.clone(),
            &self.key,
            self.budget.clone(),
        )?;
        drop(source);
        let store = crate::Store::open(dir.path.join("projects.db"), &self.key)?;
        if !quiescent(store)? {
            return Err(BackupError::Busy);
        }
        boundary("retention_before_trash", &self.budget)?;
        verify_application_lock(&dir, &lock, &lock_id, &self.budget)?;
        self.verify()?;
        if active_store_path(&self.root.path, &self.key)? == dir.path {
            return Err(BackupError::Busy);
        }
        let target = Directory::open(trash)?;
        let destination = format!("CodeSwitchOS-restored-{id}-{request}");
        let parent = self.root.child("restored-stores")?;
        let original = name(OsStr::new(&id.to_string()))?;
        let leaf = name(OsStr::new(&destination))?;
        dir.verify()?;
        target.verify()?;
        #[cfg(target_os = "macos")]
        let result = unsafe {
            libc::renameatx_np(
                parent.file.as_raw_fd(),
                original.as_ptr(),
                target.file.as_raw_fd(),
                leaf.as_ptr(),
                libc::RENAME_EXCL,
            )
        };
        #[cfg(not(target_os = "macos"))]
        let result = unsafe {
            libc::renameat2(
                parent.file.as_raw_fd(),
                original.as_ptr(),
                target.file.as_raw_fd(),
                leaf.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if result != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        parent.file.sync_all()?;
        target.file.sync_all()?;
        let moved = target.child(&destination)?;
        if moved.id != dir.id {
            return Err(BackupError::Drift);
        }
        Ok(moved.path)
    }
}

fn require_root(
    dir: &Directory,
    record: &activation::Selection,
    key: &[u8; 32],
    budget: &Budget,
    kind: ManagedRootKind,
) -> BackupResult<()> {
    if !activation::generation_mappings(dir, record, key, budget)?
        .iter()
        .any(|m| m.kind == kind)
    {
        return Err(BackupError::InvalidPackage);
    }
    Ok(())
}
fn map_saved(
    dir: &Directory,
    mappings: &[RestoredRootMapping],
    saved: &Path,
) -> Option<(ManagedRootKind, PathBuf)> {
    if !saved.is_absolute()
        || saved.as_os_str().len() > 4096
        || saved.as_os_str().as_bytes().contains(&0)
        || saved.components().any(|p| {
            !matches!(
                p,
                std::path::Component::RootDir | std::path::Component::Normal(_)
            )
        })
    {
        return None;
    }
    mappings.iter().find_map(|m| {
        saved
            .strip_prefix(&m.source_prefix)
            .ok()
            .and_then(|relative| workspaces::inspect_directory(dir, m.kind, relative).ok())
            .map(|path| (m.kind, path))
    })
}
