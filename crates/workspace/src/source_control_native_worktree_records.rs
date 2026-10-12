//! Bounded private worktree-journal inspection, with repeated exact source and
//! physical phase observations. Records are history, never deletion authority.
use super::*;
type JournalSnapshot = (Vec<ManagedWorktree>, Vec<(String, Vec<u8>)>);
fn snapshot(repository: &GitRepository, deadline: Instant) -> ScmResult<JournalSnapshot> {
    let mut rows = Vec::new();
    let mut records = Vec::new();
    for (count, entry) in std::fs::read_dir(repository.common_dir())?.enumerate() {
        check_deadline(deadline)?;
        if count >= 4096 {
            return Err(ScmError::OutputLimit);
        }
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.starts_with("codeswitchos-worktree-") || !name.ends_with(".json") {
            continue;
        }
        if rows.len() >= 128 {
            return Err(ScmError::OutputLimit);
        }
        let bytes = read_optional(&entry.path(), 16384)?.ok_or(ScmError::Changed)?;
        let mut record: ManagedWorktree =
            serde_json::from_slice(&bytes).map_err(|_| ScmError::Protocol)?;
        let path = Path::new(&record.path);
        if !path.is_absolute()
            || record.path.len() > 4096
            || has_control(record.path.as_bytes())
            || !matches!(record.phase.as_str(), "intent" | "ready")
            || record.branch.len() > 4096
            || has_control(record.branch.as_bytes())
            || !matches!(record.base.len(), 40 | 64)
            || !record.base.bytes().all(|b| b.is_ascii_hexdigit())
            || name
                != format!(
                    "codeswitchos-worktree-{:x}.json",
                    Sha256::digest(path.as_os_str().as_bytes())
                )
        {
            return Err(ScmError::Protocol);
        }
        record.phase = match std::fs::symlink_metadata(path) {
            Ok(meta)
                if meta.is_dir()
                    && !meta.file_type().is_symlink()
                    && record.device == Some(meta.dev())
                    && record.inode == Some(meta.ino()) =>
            {
                record.phase
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => "missing".into(),
            _ => "needsInspection".into(),
        };
        rows.push((name.to_owned(), bytes));
        records.push(record);
    }
    rows.sort_by(|a, z| a.0.cmp(&z.0));
    records.sort_by(|a, z| a.path.cmp(&z.path));
    Ok((records, rows))
}
impl NativeGitRead {
    pub fn managed_worktrees(&self, repository: &GitRepository) -> ScmResult<Vec<ManagedWorktree>> {
        let deadline = Instant::now() + Duration::from_secs(10);
        if metadata::open(repository.root())?.id != repository.id {
            return Err(ScmError::Changed);
        }
        let first = snapshot(repository, deadline)?;
        if snapshot(repository, deadline)? != first
            || metadata::open(repository.root())?.id != repository.id
        {
            return Err(ScmError::Changed);
        }
        check_deadline(deadline)?;
        Ok(first.0)
    }
}
