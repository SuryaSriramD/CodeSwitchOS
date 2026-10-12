//! Immutable native Git Data bodies. Canonical object bytes are checked against
//! local object IDs before any metadata is offered for publication review.
use super::*;
use std::collections::BTreeSet;
const MAX_COMMITS: usize = 64;
const MAX_COMMIT_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublicationGitIdentity {
    pub name: String,
    pub email: String,
    pub timestamp: i64,
    pub offset_minutes: i32,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublicationGitCommit {
    pub oid: String,
    pub tree: String,
    pub parents: Vec<String>,
    pub author: PublicationGitIdentity,
    pub committer: PublicationGitIdentity,
    pub message: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublicationGitDataManifest {
    pub format: u32,
    pub digest: String,
    pub base_commit: String,
    /// Parent-first exact commit metadata, including the selected HEAD last.
    pub commits: Vec<PublicationGitCommit>,
    pub blob_count: usize,
    pub tree_count: usize,
    pub object_bytes: usize,
}
#[derive(Debug)]
pub struct PublicationGitTreeEntry {
    pub name: String,
    pub mode: u32,
    pub oid: String,
}
#[derive(Debug)]
pub enum PublicationGitObject {
    Blob {
        oid: String,
        bytes: Vec<u8>,
    },
    Tree {
        oid: String,
        entries: Vec<PublicationGitTreeEntry>,
    },
    Commit(PublicationGitCommit),
}
/// No deserializer or public constructor. This is immutable data custody, not
/// a credential, permission, approval, native runtime or outbound capability.
pub struct NativePublicationGitData {
    manifest: PublicationGitDataManifest,
    objects: Vec<PublicationGitObject>,
}
impl NativePublicationGitData {
    pub fn manifest(&self) -> &PublicationGitDataManifest {
        &self.manifest
    }
    /// Every child object precedes its tree; parents precede their commits.
    pub fn objects(&self) -> &[PublicationGitObject] {
        &self.objects
    }
}
impl NativePublicationCapture {
    pub fn materialize_git_data(&self) -> ScmResult<NativePublicationGitData> {
        self.revalidate()?;
        let deadline = Instant::now() + Duration::from_secs(10);
        let repo = metadata::repository(&self.repository)?;
        let base = git2::Oid::from_str(&self.snapshot.base_commit).map_err(git)?;
        let mut next = git2::Oid::from_str(&self.snapshot.commit).map_err(git)?;
        let mut commits = Vec::new();
        let mut commit_bytes = 0usize;
        let mut budget = ObjectBudget {
            deadline,
            bytes: 0,
            entries: 0,
            trees: 0,
        };
        let mut seen_commits = BTreeSet::new();
        while next != base {
            check_deadline(deadline)?;
            if commits.len() >= MAX_COMMITS || !seen_commits.insert(next) {
                return Err(ScmError::OutputLimit);
            }
            budget.header(&repo, next, git2::ObjectType::Commit, MAX_COMMIT_BYTES)?;
            let odb = repo.odb().map_err(git)?;
            let raw = odb.read(next).map_err(git)?;
            commit_bytes = commit_bytes
                .checked_add(raw.len())
                .ok_or(ScmError::OutputLimit)?;
            if commit_bytes > MAX_COMMIT_BYTES {
                return Err(ScmError::OutputLimit);
            }
            let commit = parse_commit(next, raw.data())?;
            // The supported publication closure is a linear series from the
            // exact selected base. Merges and extra Git headers need a separate
            // qualified representation; they are never silently rewritten.
            if commit.parents.len() != 1 {
                return Err(unsupported());
            }
            next = git2::Oid::from_str(&commit.parents[0]).map_err(git)?;
            commits.push(commit);
        }
        if commits.is_empty() {
            return Err(unsupported());
        }
        commits.reverse();
        // Bound every logical tree closure as well as unique payload bytes.
        // Reused subtrees cannot hide depth/path expansion in an intermediate
        // commit whose final HEAD/base trees are both small.
        let mut closure_budget = ObjectBudget {
            deadline,
            bytes: 0,
            entries: 0,
            trees: 0,
        };
        for commit in &commits {
            preflight_tree(
                &repo,
                git2::Oid::from_str(&commit.tree).map_err(git)?,
                &mut closure_budget,
            )?;
        }
        let mut collect = Collector {
            repo: &repo,
            budget,
            seen: BTreeSet::new(),
            objects: Vec::new(),
            digest: Sha256::new(),
            blobs: 0,
        };
        collect
            .digest
            .update(b"CodeSwitchOS\0publication-git-data\0v1\0");
        collect.digest.update(base.as_bytes());
        for commit in &commits {
            collect.tree(git2::Oid::from_str(&commit.tree).map_err(git)?, 0)?;
            let bytes = commit_bytes_exact(commit);
            let id = git2::Oid::from_str(&commit.oid).map_err(git)?;
            collect.hash(git2::ObjectType::Commit, id, &bytes)?;
            collect
                .objects
                .push(PublicationGitObject::Commit(commit.clone()));
        }
        let manifest = PublicationGitDataManifest {
            format: 1,
            digest: format!("{:x}", collect.digest.finalize()),
            base_commit: self.snapshot.base_commit.clone(),
            commits,
            blob_count: collect.blobs,
            tree_count: collect.budget.trees,
            object_bytes: collect.budget.bytes,
        };
        check_deadline(deadline)?;
        self.revalidate()?;
        Ok(NativePublicationGitData {
            manifest,
            objects: collect.objects,
        })
    }
}
struct Collector<'a> {
    repo: &'a git2::Repository,
    budget: ObjectBudget,
    seen: BTreeSet<git2::Oid>,
    objects: Vec<PublicationGitObject>,
    digest: Sha256,
    blobs: usize,
}
impl Collector<'_> {
    fn hash(&mut self, kind: git2::ObjectType, id: git2::Oid, bytes: &[u8]) -> ScmResult<()> {
        check_deadline(self.budget.deadline)?;
        if git2::Oid::hash_object(kind, bytes).map_err(git)? != id {
            return Err(ScmError::Changed);
        }
        self.digest.update(kind.str().as_bytes());
        self.digest.update(id.as_bytes());
        self.digest.update((bytes.len() as u64).to_be_bytes());
        self.digest.update(bytes);
        Ok(())
    }
    fn tree(&mut self, id: git2::Oid, depth: usize) -> ScmResult<()> {
        check_deadline(self.budget.deadline)?;
        if depth > MAX_TREE_DEPTH {
            return Err(ScmError::OutputLimit);
        }
        if self.seen.contains(&id) {
            return Ok(());
        }
        self.budget.trees = self
            .budget
            .trees
            .checked_add(1)
            .ok_or(ScmError::OutputLimit)?;
        if self.budget.trees > MAX_TREES {
            return Err(ScmError::OutputLimit);
        }
        self.budget
            .header(self.repo, id, git2::ObjectType::Tree, MAX_TREE_OBJECT)?;
        let tree = self.repo.find_tree(id).map_err(git)?;
        if tree.is_empty() {
            return Err(unsupported());
        }
        self.budget.entries = self
            .budget
            .entries
            .checked_add(tree.len())
            .ok_or(ScmError::OutputLimit)?;
        if self.budget.entries > MAX_TREE_ENTRIES {
            return Err(ScmError::OutputLimit);
        }
        let mut entries = Vec::with_capacity(tree.len());
        let mut bytes = Vec::new();
        for entry in tree.iter() {
            check_deadline(self.budget.deadline)?;
            let name = text(entry.name_bytes())?;
            valid_path(&name)?;
            if name.contains('/') {
                return Err(unsupported());
            }
            let mode = u32::try_from(entry.filemode_raw()).map_err(|_| unsupported())?;
            match mode {
                0o040000 => self.tree(entry.id(), depth + 1)?,
                0o100644 | 0o100755 => self.blob(entry.id())?,
                _ => return Err(unsupported()),
            }
            bytes.extend_from_slice(format!("{mode:o} {name}\0").as_bytes());
            bytes.extend_from_slice(entry.id().as_bytes());
            entries.push(PublicationGitTreeEntry {
                name,
                mode,
                oid: entry.id().to_string(),
            });
        }
        self.hash(git2::ObjectType::Tree, id, &bytes)?;
        self.seen.insert(id);
        self.objects.push(PublicationGitObject::Tree {
            oid: id.to_string(),
            entries,
        });
        Ok(())
    }
    fn blob(&mut self, id: git2::Oid) -> ScmResult<()> {
        if !self.seen.insert(id) {
            return Ok(());
        }
        self.budget
            .header(self.repo, id, git2::ObjectType::Blob, MAX_BLOB_OBJECT)?;
        let blob = self.repo.find_blob(id).map_err(git)?;
        self.hash(git2::ObjectType::Blob, id, blob.content())?;
        self.blobs += 1;
        self.objects.push(PublicationGitObject::Blob {
            oid: id.to_string(),
            bytes: blob.content().to_vec(),
        });
        Ok(())
    }
}
fn parse_commit(id: git2::Oid, bytes: &[u8]) -> ScmResult<PublicationGitCommit> {
    let raw = std::str::from_utf8(bytes).map_err(|_| unsupported())?;
    let (header, message) = raw.split_once("\n\n").ok_or_else(unsupported)?;
    if message.len() > 16 * 1024
        || message
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err(unsupported());
    }
    let mut lines = header.lines();
    let tree = oid_line(lines.next().ok_or_else(unsupported)?, "tree ")?;
    let mut parents = Vec::new();
    let mut line = lines.next().ok_or_else(unsupported)?;
    while line.starts_with("parent ") {
        if parents.len() >= 64 {
            return Err(ScmError::OutputLimit);
        }
        parents.push(oid_line(line, "parent ")?);
        line = lines.next().ok_or_else(unsupported)?;
    }
    let author = identity(line.strip_prefix("author ").ok_or_else(unsupported)?)?;
    let committer = identity(
        lines
            .next()
            .and_then(|s| s.strip_prefix("committer "))
            .ok_or_else(unsupported)?,
    )?;
    if lines.next().is_some() {
        return Err(unsupported());
    }
    let commit = PublicationGitCommit {
        oid: id.to_string(),
        tree,
        parents,
        author,
        committer,
        message: message.into(),
    };
    if commit_bytes_exact(&commit) != bytes
        || git2::Oid::hash_object(git2::ObjectType::Commit, bytes).map_err(git)? != id
    {
        return Err(unsupported());
    }
    Ok(commit)
}
fn oid_line(line: &str, prefix: &str) -> ScmResult<String> {
    let value = line.strip_prefix(prefix).ok_or_else(unsupported)?;
    if value.len() != 40
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(unsupported());
    }
    Ok(git2::Oid::from_str(value).map_err(git)?.to_string())
}
fn identity(raw: &str) -> ScmResult<PublicationGitIdentity> {
    let (rest, offset) = raw.rsplit_once(' ').ok_or_else(unsupported)?;
    let (person, seconds) = rest.rsplit_once(' ').ok_or_else(unsupported)?;
    let (name, email) = person.rsplit_once(" <").ok_or_else(unsupported)?;
    let email = email.strip_suffix('>').ok_or_else(unsupported)?;
    if name.is_empty()
        || name.len() > 256
        || name.trim() != name
        || name.chars().any(|c| c.is_control() || c == '<' || c == '>')
        || email.is_empty()
        || email.len() > 256
        || !email.contains('@')
        || email
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '<' || c == '>')
        || offset.len() != 5
        || !matches!(offset.as_bytes()[0], b'+' | b'-')
        || !offset.as_bytes()[1..].iter().all(u8::is_ascii_digit)
        || offset == "-0000"
    {
        return Err(unsupported());
    }
    let timestamp: i64 = seconds.parse().map_err(|_| unsupported())?;
    if !(0..=253_402_300_799).contains(&timestamp) || timestamp.to_string() != seconds {
        return Err(unsupported());
    }
    let hours: i32 = offset[1..3].parse().map_err(|_| unsupported())?;
    let minutes: i32 = offset[3..5].parse().map_err(|_| unsupported())?;
    if hours > 23 || minutes > 59 {
        return Err(unsupported());
    }
    let offset_minutes = (hours * 60 + minutes) * if offset.starts_with('-') { -1 } else { 1 };
    Ok(PublicationGitIdentity {
        name: name.into(),
        email: email.into(),
        timestamp,
        offset_minutes,
    })
}
fn identity_text(who: &PublicationGitIdentity) -> String {
    let offset = who.offset_minutes.abs();
    format!(
        "{} <{}> {} {}{:02}{:02}",
        who.name,
        who.email,
        who.timestamp,
        if who.offset_minutes < 0 { '-' } else { '+' },
        offset / 60,
        offset % 60
    )
}
fn commit_bytes_exact(commit: &PublicationGitCommit) -> Vec<u8> {
    let mut bytes = format!("tree {}\n", commit.tree);
    for parent in &commit.parents {
        bytes.push_str(&format!("parent {parent}\n"));
    }
    bytes.push_str(&format!(
        "author {}\ncommitter {}\n\n{}",
        identity_text(&commit.author),
        identity_text(&commit.committer),
        commit.message
    ));
    bytes.into_bytes()
}

#[cfg(test)]
#[path = "source_control_native_publication_git_data_tests.rs"]
mod tests;
