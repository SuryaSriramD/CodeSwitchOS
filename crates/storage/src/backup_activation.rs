//! Selecting a restored store is the last publication step. Old generations and
//! interrupted copies stay on disk; no saved execution request is dispatched.
use super::*;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActiveStore {
    #[serde(with = "codec::uuid_serde")]
    pub id: Uuid,
    pub directory: PathBuf,
    #[serde(with = "codec::uuid_serde")]
    pub source_package: Uuid,
    pub managed_workspaces: bool,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Selection {
    version: u32,
    #[serde(with = "codec::uuid_serde")]
    pub(super) id: Uuid,
    #[serde(default)]
    previous: Option<String>,
    #[serde(with = "codec::uuid_serde")]
    source_package: Uuid,
    pub(super) root: Identity,
    pub(super) managed_workspaces: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) root_mappings: Vec<RestoredRootMapping>,
}
pub(super) fn selected(
    base: &Directory,
    key: &[u8; 32],
    budget: &Budget,
) -> BackupResult<Option<Selection>> {
    match fs::symlink_metadata(base.path.join("active-store.enc")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(_) => {}
    }
    let value: Selection = codec::decode_activation(
        key,
        &small(base, "active-store.enc", codec::MAX_SMALL_ENCRYPTED, budget)?,
        &mut || budget.check(),
    )?;
    validate(&value)?;
    let stores = base.child("restored-stores")?;
    let chosen = stores.child(&value.id.to_string())?;
    if chosen.id != value.root {
        return Err(BackupError::Drift);
    }
    let receipt: Selection = codec::decode_activation(
        key,
        &small(
            &chosen,
            "activation.enc",
            codec::MAX_SMALL_ENCRYPTED,
            budget,
        )?,
        &mut || budget.check(),
    )?;
    managed::validate_mappings(&value.root_mappings, &chosen.path)?;
    if receipt != value {
        return Err(BackupError::Drift);
    }
    base.verify()?;
    Ok(Some(value))
}
pub(super) fn validate(value: &Selection) -> BackupResult<()> {
    if !matches!(value.version, 1 | 2)
        || (value.version == 1 && !value.root_mappings.is_empty())
        || (value.version == 2 && value.managed_workspaces != !value.root_mappings.is_empty())
        || value.id.is_nil()
        || value.source_package.is_nil()
        || value.previous.as_ref().is_some_and(|id| {
            Uuid::parse_str(id)
                .ok()
                .is_none_or(|v| v.is_nil() || v.to_string() != *id)
        })
    {
        return Err(BackupError::InvalidPackage);
    }
    Ok(())
}
pub fn active_store_path(base: impl AsRef<Path>, key: &[u8; 32]) -> BackupResult<PathBuf> {
    let budget = Budget::new(BackupOptions::default())?;
    let base = Directory::open(base.as_ref())?;
    Ok(match selected(&base, key, &budget)? {
        Some(record) => base
            .path
            .join("restored-stores")
            .join(record.id.to_string()),
        None => base.path,
    })
}
impl OfflineBackupAccess {
    pub fn activate_restored(
        &self,
        restored: impl AsRef<Path>,
        request: Uuid,
    ) -> BackupResult<ActiveStore> {
        self.verify()?;
        if request.is_nil() {
            return Err(BackupError::InvalidPackage);
        }
        let package = Package::open_kind(restored.as_ref(), &self.key, &self.budget, true)?;
        package.verify(&self.key, &self.budget)?;
        let current = selected(&self.root, &self.key, &self.budget)?;
        let stores = match fs::symlink_metadata(self.root.path.join("restored-stores")) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.root.create_dir("restored-stores")?
            }
            Err(e) => return Err(e.into()),
            Ok(_) => self.root.child("restored-stores")?,
        };
        let path = stores.path.join(request.to_string());
        if current.as_ref().is_some_and(|v| v.id == request) {
            let record = current.unwrap();
            if record.source_package != package.manifest.request_id {
                return Err(BackupError::InvalidPackage);
            }
            return Ok(ActiveStore {
                id: request,
                directory: path,
                source_package: record.source_package,
                managed_workspaces: record.managed_workspaces,
            });
        }
        let previous = current.as_ref().map(|v| v.id.to_string());
        let record = if fs::symlink_metadata(&path).is_ok() {
            let restored = stores.child(&request.to_string())?;
            let value: Selection = codec::decode_activation(
                &self.key,
                &small(
                    &restored,
                    "activation.enc",
                    codec::MAX_SMALL_ENCRYPTED,
                    &self.budget,
                )?,
                &mut || self.budget.check(),
            )?;
            validate(&value)?;
            if value.id != request
                || value.source_package != package.manifest.request_id
                || value.root != restored.id
                || value.previous != previous
            {
                return Err(BackupError::Drift);
            }
            value
        } else {
            let source = package.root.path.clone();
            let manifest = package.manifest.clone();
            restore_open_package(
                package,
                Destination::new(&path)?,
                &self.key,
                request,
                &self.budget,
                &|| self.verify(),
            )?;
            let target = stores.child(&request.to_string())?;
            let verified = Package::open_kind(&source, &self.key, &self.budget, true)?;
            verified.verify(&self.key, &self.budget)?;
            for (kind, archive, v3) in managed::archives(&manifest) {
                workspaces::extract_root(
                    &verified.root,
                    workspaces::ArchiveContext {
                        key: &self.key,
                        request: manifest.request_id,
                        budget: &self.budget,
                    },
                    archive,
                    &target,
                    kind,
                    v3,
                )?;
            }
            let value = Selection {
                version: 2,
                id: request,
                previous: previous.clone(),
                source_package: manifest.request_id,
                root: target.id.clone(),
                managed_workspaces: manifest.managed_workspace_contents_included,
                root_mappings: managed::mappings(&manifest, &verified.attempt, &target.path),
            };
            target.write(
                "activation.enc",
                &codec::encode_activation(&self.key, &value, &mut || self.budget.check())?,
                &self.budget,
            )?;
            target.verify()?;
            value
        };
        boundary("activation_before_selection", &self.budget)?;
        let fresh = Package::open_kind(restored.as_ref(), &self.key, &self.budget, true)?;
        fresh.verify(&self.key, &self.budget)?;
        if fresh.manifest.request_id != record.source_package {
            return Err(BackupError::Drift);
        }
        let target = stores.child(&request.to_string())?;
        if read_file(
            &mut target.read("projects.db")?,
            self.budget.limits.max_database_bytes,
            false,
            &self.budget,
        )?
        .1 != fresh.manifest.database
        {
            return Err(BackupError::Drift);
        }
        verify_records(
            &fresh.pages,
            &target.child("blobs")?,
            &fresh.manifest,
            &self.key,
            &self.budget,
            None,
        )?;
        for (kind, archive, v3) in managed::archives(&fresh.manifest) {
            workspaces::verify_extracted_root(
                &fresh.root,
                workspaces::ArchiveContext {
                    key: &self.key,
                    request: fresh.manifest.request_id,
                    budget: &self.budget,
                },
                archive,
                &target,
                kind,
                v3,
            )?;
        }
        managed::validate_mappings(&record.root_mappings, &target.path)?;
        if record.version == 2
            && record.root_mappings
                != managed::mappings(&fresh.manifest, &fresh.attempt, &target.path)
        {
            return Err(BackupError::Drift);
        }
        self.verify()?;
        if selected(&self.root, &self.key, &self.budget)?
            .as_ref()
            .map(|v| v.id.to_string())
            != previous
        {
            return Err(BackupError::Drift);
        }
        let temp = format!(".active-store-{request}.enc");
        let bytes = codec::encode_activation(&self.key, &record, &mut || self.budget.check())?;
        // A retained temporary file is an interrupted publication, never overwritten.
        self.root.write(&temp, &bytes, &self.budget)?;
        self.verify()?;
        let source = name(OsStr::new(&temp))?;
        let target = name(OsStr::new("active-store.enc"))?;
        if unsafe {
            libc::renameat(
                self.root.file.as_raw_fd(),
                source.as_ptr(),
                self.root.file.as_raw_fd(),
                target.as_ptr(),
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
        self.root.file.sync_all()?;
        self.verify()?;
        let saved = selected(&self.root, &self.key, &self.budget)?.ok_or(BackupError::Drift)?;
        if saved.id != request {
            return Err(BackupError::Drift);
        }
        Ok(ActiveStore {
            id: request,
            directory: path,
            source_package: saved.source_package,
            managed_workspaces: saved.managed_workspaces,
        })
    }
}

/// Retained generation metadata supplies historical aliases even when the
/// original backup volume is disconnected. Never open a saved source prefix.
pub(super) fn source_mappings(
    root: &Directory,
    key: &[u8; 32],
    budget: &Budget,
) -> BackupResult<Vec<RestoredRootMapping>> {
    match fs::symlink_metadata(root.path.join("activation.enc")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.into()),
        Ok(_) => {}
    }
    let record: Selection = codec::decode_activation(
        key,
        &small(root, "activation.enc", codec::MAX_SMALL_ENCRYPTED, budget)?,
        &mut || budget.check(),
    )?;
    validate(&record)?;
    if record.root != root.id
        || root.path.file_name().and_then(|v| v.to_str()) != Some(record.id.to_string().as_str())
    {
        return Err(BackupError::Drift);
    }
    generation_mappings(root, &record, key, budget)
}
pub(super) fn generation_mappings(
    root: &Directory,
    record: &Selection,
    key: &[u8; 32],
    budget: &Budget,
) -> BackupResult<Vec<RestoredRootMapping>> {
    if record.version == 2 {
        managed::validate_mappings(&record.root_mappings, &root.path)?;
        return Ok(record.root_mappings.clone());
    }
    let manifest = codec::decode_manifest(
        key,
        &small(root, "recovery.enc", codec::MAX_SMALL_ENCRYPTED, budget)?,
        &mut || budget.check(),
    )?;
    let attempt_bytes = small(
        root,
        "backup-attempt.enc",
        codec::MAX_SMALL_ENCRYPTED,
        budget,
    )?;
    if hex::encode(Sha256::digest(&attempt_bytes)) != manifest.attempt_sha256
        || manifest.request_id != record.source_package
    {
        return Err(BackupError::InvalidPackage);
    }
    let attempt = codec::decode_attempt(key, &attempt_bytes, &mut || budget.check())?;
    if attempt.request_id != manifest.request_id
        || attempt.source_identity != manifest.source_identity
        || attempt.kind != AttemptKind::Backup
    {
        return Err(BackupError::InvalidPackage);
    }
    managed::validate_sources(&manifest, &attempt)?;
    let mappings = managed::mappings(&manifest, &attempt, &root.path);
    managed::validate_mappings(&mappings, &root.path)?;
    Ok(mappings)
}
