//! Read-only findings, never a completion receipt or writer-release capability.
use super::*;
use crate::project_diff::scm::{self, Observation};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScmPreimage {
    binding: RepositoryBinding,
    selected: Vec<String>,
    target: Option<String>,
    metadata: Option<Observation>,
    worktree: Option<WorktreeObservation>,
    unavailable: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RepositoryBinding {
    id: String,
    root: PathBuf,
    git: PathBuf,
    common: PathBuf,
}
impl RepositoryBinding {
    fn reopen(&self) -> ScmResult<GitRepository> {
        let root = DirectoryIdentity::open(&self.root)?;
        let dot = root.path.join(".git");
        let metadata = std::fs::symlink_metadata(&dot)?;
        if metadata.file_type().is_symlink() {
            return Err(ScmError::Changed);
        }
        let git_path = if metadata.is_dir() {
            dot
        } else {
            let bytes = read_optional(&dot, 8192)?.ok_or(ScmError::Changed)?;
            let pointer = line(&bytes)?;
            root.path
                .join(pointer.strip_prefix("gitdir: ").ok_or(ScmError::Protocol)?)
        }
        .canonicalize()?;
        if git_path != self.git {
            return Err(ScmError::Changed);
        }
        let common_path = match read_optional(&git_path.join("commondir"), 8192)? {
            Some(bytes) => git_path.join(line(&bytes)?).canonicalize()?,
            None => git_path.clone(),
        };
        if common_path != self.common {
            return Err(ScmError::Changed);
        }
        let git = DirectoryIdentity::open(&git_path)?;
        let common = DirectoryIdentity::open(&common_path)?;
        let mut hash = Sha256::new();
        for item in [&root, &git, &common] {
            digest_part(&mut hash, item.path.as_os_str().as_bytes());
            hash.update(item.dev.to_le_bytes());
            hash.update(item.ino.to_le_bytes());
        }
        let id = format!("{:x}", hash.finalize());
        if id != self.id {
            return Err(ScmError::Changed);
        }
        Ok(GitRepository {
            root,
            git,
            common,
            id,
        })
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScmFinding {
    pub area: String,
    pub result: String,
    pub summary: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScmReconciliationFindings {
    pub evidence_digest: String,
    pub findings: Vec<ScmFinding>,
    pub settlement_verified: bool,
}
fn finding(area: &str, result: &str, summary: impl Into<String>) -> ScmFinding {
    ScmFinding {
        area: area.into(),
        result: result.into(),
        summary: summary.into(),
    }
}
fn compared(area: &str, matches: bool, yes: &str, no: &str) -> ScmFinding {
    finding(
        area,
        if matches { "matches" } else { "differs" },
        if matches { yes } else { no },
    )
}
fn error_summary(error: impl std::fmt::Display) -> String {
    bounded_text(error.to_string().as_bytes(), 512)
}
fn hash_value(value: &impl Serialize) -> ScmResult<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(|_| ScmError::Protocol)?)
    ))
}
/// Captured only by native prepare. Failure to inspect does not fabricate a baseline.
pub fn capture_scm_preimage(
    repository: &GitRepository,
    status: &ScmStatus,
    action: &ScmAction,
) -> ScmPreimage {
    let mut selected = BTreeSet::new();
    if let ScmAction::Stage { paths } | ScmAction::Unstage { paths } = action {
        for path in paths {
            selected.insert(path.clone());
            if let Some(entry) = status.entries.iter().find(|entry| &entry.path == path) {
                if matches!(action, ScmAction::Unstage { .. }) || entry.worktree_status == "R" {
                    if let Some(old) = &entry.old_path {
                        selected.insert(old.clone());
                    }
                }
            }
        }
    }
    let target = match action {
        ScmAction::CreateBranch { name } | ScmAction::SwitchBranch { name } => {
            Some(format!("refs/heads/{name}"))
        }
        _ => None,
    };
    let mut image = ScmPreimage {
        binding: RepositoryBinding {
            id: repository.id.clone(),
            root: repository.root.path.clone(),
            git: repository.git.path.clone(),
            common: repository.common.path.clone(),
        },
        selected: selected.into_iter().collect(),
        target,
        metadata: None,
        worktree: None,
        unavailable: None,
    };
    let result = (|| {
        repository.verify()?;
        match action {
            ScmAction::CreateWorktree {path, ..} | ScmAction::RemoveWorktree {path} => image.worktree = Some(worktree_observation(repository, path, None)?),
            ScmAction::Push {..} | ScmAction::Fetch {..} | ScmAction::Pull => return Err(ScmError::Invalid("Remote/transport outcomes require independent native receipts; no network inspection was run".into())),
            _ => image.metadata = Some(scm::observe(repository.root(), &image.selected, image.target.as_deref()).map_err(|error| ScmError::Invalid(error_summary(error)))?),
        }
        repository.verify()?;
        Ok::<_, ScmError>(())
    })();
    if let Err(error) = result {
        image.metadata = None;
        image.worktree = None;
        image.unavailable = Some(error_summary(error));
    }
    image
}
/// No Git process, hook, filter, external diff, signing helper or network request is started.
pub fn inspect_scm_reconciliation(
    preimage: Option<&ScmPreimage>,
    action: &ScmAction,
    repository_id: &str,
) -> ScmReconciliationFindings {
    let mut findings = vec![];
    let mut observed_digest = None;
    let observed = (|| {
        let Some(before) = preimage else {
            findings.push(finding(
                "preimage",
                "unavailable",
                "The historical request has no authenticated prelaunch metadata observation.",
            ));
            return Ok(());
        };
        if before.binding.id != repository_id {
            return Err(ScmError::Changed);
        }
        let repository = before.binding.reopen()?;
        if let Some(reason) = &before.unavailable {
            findings.push(finding("preimage", "unavailable", reason.clone()));
        }
        match action {
            ScmAction::Push {..} | ScmAction::Fetch {..} | ScmAction::Pull => findings.push(finding("remote", "unavailable", "No authenticated transport/remote completion evidence is available. No network probe or operation replay was performed.")),
            ScmAction::CreateWorktree {path, ..} | ScmAction::RemoveWorktree {path} => {
                let after = worktree_observation(&repository, path, before.worktree.as_ref())?;
                observed_digest = Some(hash_value(&after)?);
                if let Some(previous) = &before.worktree {
                    match action {
                        ScmAction::CreateWorktree {name, base, ..} => findings.push(compared("worktree", previous.path==after.path && !previous.exists && previous.receipt_digest.is_none() && after.exists && after.registered && after.managed_ready && after.branch.as_deref()==Some(name.as_str()) && after.head.as_deref()==Some(base.as_str()) && after.managed_base.as_deref()==Some(base.as_str()), "The requested path, shared-Git registration, branch/base and managed directory identity match.", "The requested worktree registration or managed identity is absent, partial, replaced or different.")),
                        ScmAction::RemoveWorktree {..} => findings.push(compared("worktree", previous.path==after.path && previous.exists && previous.registered && previous.managed_ready && !after.exists && !after.registered && after.receipt_digest.is_none() && after.head==previous.head, "The original path, recorded registration and managed receipt are absent; its branch ref is retained.", "The original removal preconditions or current path/registration/branch observations do not match.")),
                        _ => unreachable!(),
                    }
                } else {findings.push(finding("worktree", "unavailable", "No bounded prelaunch worktree identity was captured."));}
                findings.push(finding("worktreeContents", "unavailable", "Registration observations do not establish immutable file contents or ended writers."));
            }
            _ => {
                let after = scm::observe(repository.root(), &before.selected, before.target.as_deref()).map_err(|error| ScmError::Invalid(error_summary(error)))?;
                observed_digest = Some(hash_value(&after)?);
                let Some(previous) = &before.metadata else {findings.push(finding("preimage", "unavailable", "A comparable prelaunch index/ref/commit observation is unavailable."));return Ok(());};
                findings.push(compared("configuration", after.config_digest==previous.config_digest, "Repository configuration matches the prelaunch observation.", "Repository configuration changed since the prelaunch observation."));
                match action {
                    ScmAction::Stage {..} => {
                        findings.push(compared("unselectedIndex", after.unselected_index_digest==previous.unselected_index_digest, "Index entries outside the original selected paths are unchanged.", "Index entries outside the original selected paths changed."));
                        findings.push(finding("selectedIndex", "observed", if after.selected_index==previous.selected_index {"The selected index entries still match their prelaunch values."} else {"The selected index entries changed since the prelaunch observation."}));
                        findings.push(finding("stageTarget", "unavailable", "Git clean filters/attributes may transform staged bytes. No filter was executed and no target blob was inferred from worktree text."));
                    }
                    ScmAction::Unstage {..} => findings.push(compared("index", after.head==previous.head && after.head_reference==previous.head_reference && after.selected_index==previous.selected_head && after.unselected_index_digest==previous.unselected_index_digest, "Selected index entries match the original HEAD (including deletions); unrelated index entries and HEAD are unchanged.", "Selected index, unrelated entries or HEAD differ from the original unstage target.")),
                    ScmAction::Commit {message} => {
                        let expected_message = format!("{}\n", message.trim_end_matches('\n'));
                        let parents = previous.head.iter().cloned().collect::<Vec<_>>();
                        findings.push(compared("commit", after.head!=previous.head && after.parents==parents && after.head_tree_digest==previous.index_digest && after.head_reference==previous.head_reference && after.message_digest==Some(format!("{:x}",Sha256::digest(expected_message.as_bytes()))), "Current HEAD has the captured parent, staged tree, exact message bytes and original reference.", "Current HEAD does not match the captured parent/index tree/message/reference. Message similarity alone is not proof."));
                    }
                    ScmAction::CreateBranch {..} => findings.push(compared("reference", previous.target_ref.is_none() && previous.head.is_some() && after.target_ref==previous.head && after.head==previous.head && after.head_reference==previous.head_reference && after.index_digest==previous.index_digest, "The previously absent branch points to the captured HEAD; HEAD and index are unchanged.", "The branch ref, original HEAD or index differs from the requested branch-creation state.")),
                    ScmAction::SwitchBranch {..} => findings.push(compared("reference", previous.target_ref.is_some() && after.head==previous.target_ref && after.head_reference==before.target && after.target_ref==previous.target_ref && Some(after.index_digest.clone())==previous.target_tree_digest, "HEAD and index match the captured target branch and tree.", "HEAD, target ref or index differs from the captured branch-switch target.")),
                    _ => unreachable!(),
                }
            }
        }
        repository.verify()?;
        Ok::<_, ScmError>(())
    })();
    if let Err(error) = observed {
        findings = vec![finding("inspection", "unavailable", error_summary(error))];
        observed_digest = None;
    }
    findings.push(finding("settlement", "unavailable", "Matching Git state does not prove that the original process or its hooks ended. Ownership remains unknown and reserved; this request cannot be replayed."));
    let evidence_digest =
        hash_value(&(repository_id, action, preimage, &observed_digest, &findings))
            .unwrap_or_default();
    ScmReconciliationFindings {
        evidence_digest,
        findings,
        settlement_verified: false,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WorktreeObservation {
    path: String,
    exists: bool,
    identity: Option<(u64, u64)>,
    git_dir: Option<PathBuf>,
    git_identity: Option<(u64, u64)>,
    registered: bool,
    branch: Option<String>,
    head: Option<String>,
    receipt_digest: Option<String>,
    managed_ready: bool,
    managed_base: Option<String>,
}
fn worktree_once(
    repo: &GitRepository,
    value: &str,
    previous: Option<&WorktreeObservation>,
) -> ScmResult<WorktreeObservation> {
    use crate::safe_fs::Root;
    let requested = Path::new(value);
    if !requested.is_absolute() || value.len() > 4096 || has_control(value.as_bytes()) {
        return Err(ScmError::Protocol);
    }
    let parent = requested
        .parent()
        .ok_or(ScmError::Protocol)?
        .canonicalize()?;
    let path = parent.join(requested.file_name().ok_or(ScmError::Protocol)?);
    if path.starts_with(repo.common_dir()) || path == repo.root() {
        return Err(ScmError::Changed);
    }
    let common = Root::open(repo.common_dir()).map_err(|_| ScmError::Changed)?;
    let receipt_name = format!(
        "codeswitchos-worktree-{:x}.json",
        Sha256::digest(path.as_os_str().as_bytes())
    );
    let receipt = common
        .read(&receipt_name, 16384)
        .map_err(|_| ScmError::Changed)?
        .map(|v| v.0);
    let managed = receipt
        .as_ref()
        .map(|bytes| {
            serde_json::from_slice::<ManagedWorktree>(bytes).map_err(|_| ScmError::Protocol)
        })
        .transpose()?;
    let mut result = WorktreeObservation {
        path: path.to_string_lossy().into_owned(),
        exists: false,
        identity: None,
        git_dir: previous.and_then(|p| p.git_dir.clone()),
        git_identity: None,
        registered: false,
        branch: previous.and_then(|p| p.branch.clone()),
        head: None,
        receipt_digest: receipt.as_ref().map(|b| format!("{:x}", Sha256::digest(b))),
        managed_ready: false,
        managed_base: None,
    };
    match std::fs::symlink_metadata(&path) {
        Ok(metadata) => {
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                return Err(ScmError::Changed);
            }
            result.exists = true;
            result.identity = Some((metadata.dev(), metadata.ino()));
            let pointer = read_optional(&path.join(".git"), 8192)?.ok_or(ScmError::Changed)?;
            let pointer = line(&pointer)?;
            let git = path
                .join(pointer.strip_prefix("gitdir: ").ok_or(ScmError::Protocol)?)
                .canonicalize()?;
            if !git.starts_with(repo.common_dir().join("worktrees")) {
                return Err(ScmError::Changed);
            }
            result.git_dir = Some(git);
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    if let Some(git) = &result.git_dir {
        if !git.starts_with(repo.common_dir().join("worktrees")) {
            return Err(ScmError::Changed);
        }
        match std::fs::symlink_metadata(git) {
            Ok(_) => {
                let held = Root::open(git).map_err(|_| ScmError::Changed)?;
                let pointer = held
                    .read("gitdir", 8192)
                    .map_err(|_| ScmError::Changed)?
                    .ok_or(ScmError::Changed)?
                    .0;
                let common_pointer = held
                    .read("commondir", 8192)
                    .map_err(|_| ScmError::Changed)?
                    .ok_or(ScmError::Changed)?
                    .0;
                if Path::new(&line(&pointer)?) != path.join(".git")
                    || git.join(line(&common_pointer)?).canonicalize()? != repo.common_dir()
                {
                    return Err(ScmError::Changed);
                }
                let head = held
                    .read("HEAD", 1024)
                    .map_err(|_| ScmError::Changed)?
                    .ok_or(ScmError::Changed)?
                    .0;
                let head = line(&head)?;
                let branch = head
                    .strip_prefix("ref: refs/heads/")
                    .ok_or(ScmError::Protocol)?;
                if !git2::Reference::is_valid_name(&format!("refs/heads/{branch}")) {
                    return Err(ScmError::Protocol);
                }
                result.branch = Some(branch.into());
                result.registered = true;
                let metadata = held.directory.metadata()?;
                result.git_identity = Some((metadata.dev(), metadata.ino()));
                held.verify().map_err(|_| ScmError::Changed)?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    if let Some(branch) = &result.branch {
        if common
            .read("packed-refs", 1024 * 1024)
            .map_err(|_| ScmError::Changed)?
            .is_some()
        {
            return Err(ScmError::Invalid(
                "Packed worktree branch refs are unavailable to this bounded inspector".into(),
            ));
        }
        result.head = common
            .read(&format!("refs/heads/{branch}"), 1024)
            .map_err(|_| ScmError::Changed)?
            .map(|v| line(&v.0))
            .transpose()?;
    }
    if let Some(head) = &result.head {
        git2::Oid::from_str(head).map_err(|_| ScmError::Protocol)?;
    }
    if let Some(managed) = managed {
        result.managed_base = Some(managed.base.clone());
        result.managed_ready = managed.path == result.path
            && managed.phase == "ready"
            && result.identity == managed.device.zip(managed.inode)
            && result.branch.as_deref() == Some(managed.branch.as_str());
    }
    common.verify().map_err(|_| ScmError::Changed)?;
    repo.verify()?;
    Ok(result)
}
fn worktree_observation(
    repo: &GitRepository,
    path: &str,
    previous: Option<&WorktreeObservation>,
) -> ScmResult<WorktreeObservation> {
    let first = worktree_once(repo, path, previous)?;
    if worktree_once(repo, path, previous)? != first {
        return Err(ScmError::Changed);
    }
    Ok(first)
}
