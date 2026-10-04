//! Bounded, config-free inspection of an original standard Git checkout.
//! Matching repeated reads detect ordinary drift; this is not an atomic snapshot,
//! quiescence proof, integration approval, or permission to write any repository.
use crate::{
    safe_fs::{self, Root},
    Error, Result,
};
use git2::{ObjectType, Oid};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[path = "project_diff_fs.rs"]
mod filesystem;
#[path = "project_diff_git.rs"]
mod git;
#[path = "source_control_inspection.rs"]
pub(crate) mod scm;
#[cfg(test)]
#[path = "project_diff_tests.rs"]
mod tests;

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDiffLimits {
    pub max_paths: usize,
    pub max_changes: usize,
    pub max_file_bytes: u64,
    pub max_total_bytes: u64,
    pub max_patch_bytes: usize,
    pub max_lines: usize,
}
impl Default for ProjectDiffLimits {
    fn default() -> Self {
        Self {
            max_paths: 10_000,
            max_changes: 200,
            max_file_bytes: 256 * 1024,
            max_total_bytes: 64 * 1024 * 1024,
            max_patch_bytes: 64 * 1024,
            max_lines: 4_000,
        }
    }
}
impl ProjectDiffLimits {
    fn validate(self) -> Result<()> {
        let cap = Self::default();
        if self.max_paths == 0
            || self.max_paths > cap.max_paths
            || self.max_changes == 0
            || self.max_changes > cap.max_changes
            || self.max_file_bytes == 0
            || self.max_file_bytes > cap.max_file_bytes
            || self.max_total_bytes == 0
            || self.max_total_bytes > cap.max_total_bytes
            || self.max_patch_bytes == 0
            || self.max_patch_bytes > cap.max_patch_bytes
            || self.max_lines == 0
            || self.max_lines > cap.max_lines
        {
            return Err(Error::SizeLimit);
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ProjectDiffLayer {
    Staged,
    Working,
}
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ProjectDiffChange {
    Added,
    Modified,
    Deleted,
    Renamed,
    Conflicted,
    Unavailable,
}
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ProjectDiffContent {
    Text,
    Binary,
    TooLarge,
    UnsafePath,
    Conflicted,
    Unavailable,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDiffEntry {
    pub id: String,
    pub path: String,
    pub old_path: Option<String>,
    pub layer: ProjectDiffLayer,
    pub change: ProjectDiffChange,
    pub content: ProjectDiffContent,
    pub old_bytes: Option<u64>,
    pub new_bytes: Option<u64>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDiffInspection {
    pub inspection_digest: String,
    pub head: Option<String>,
    pub index_digest: String,
    pub entries: Vec<ProjectDiffEntry>,
    pub total_changes: usize,
    pub truncated: bool,
    pub visited_paths: usize,
    pub limits: ProjectDiffLimits,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFileDiff {
    pub inspection_digest: String,
    pub entry: ProjectDiffEntry,
    pub patch: Option<String>,
    pub patch_truncated: bool,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
struct Descriptor {
    oid: String,
    mode: u32,
}
impl Descriptor {
    fn regular(&self) -> bool {
        matches!(self.mode, 0o100644 | 0o100755)
    }
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
struct Working {
    descriptor: Option<Descriptor>,
    bytes: u64,
    content: ProjectDiffContent,
    stamp: filesystem::Stamp,
}
#[derive(Clone, Serialize, PartialEq, Eq)]
struct Scan {
    root_identity: (u64, u64),
    git_identity: (u64, u64),
    metadata: BTreeMap<String, filesystem::Stamp>,
    head: Option<String>,
    index_digest: String,
    head_files: BTreeMap<String, Descriptor>,
    index: BTreeMap<String, Vec<(u8, Descriptor)>>,
    working: BTreeMap<String, Working>,
    directories: BTreeMap<String, filesystem::Stamp>,
    rules: BTreeMap<String, String>,
    visited: usize,
}
struct Opened {
    root: Root,
    git: Root,
    objects: Root,
    odb: git2::Odb<'static>,
}
impl Opened {
    fn new(path: &Path, limits: ProjectDiffLimits) -> Result<Self> {
        let root = Root::open(path)?;
        let git = Root::open(&root.path.join(".git")).map_err(|_| {
            Error::Unsupported(
                "A standard checkout with a physical .git directory is required".into(),
            )
        })?;
        let metadata = filesystem::metadata(&git, limits)?;
        git::validate_layout(&git, &metadata)?;
        let objects = Root::open(&git.path.join("objects"))?;
        let odb = git2::Odb::new()?;
        // libgit2 requires a path (macOS cannot traverse /dev/fd directory
        // children). Hold identities and recheck the no-redirect inventory;
        // verify every requested object OID. This is ordinary drift detection,
        // not an atomic or adversarial-filesystem snapshot.
        odb.add_disk_alternate(objects.path.to_str().ok_or(Error::Integrity)?)?;
        Ok(Self {
            root,
            git,
            objects,
            odb,
        })
    }
    fn scan(&self, limits: ProjectDiffLimits) -> Result<Scan> {
        self.root.verify()?;
        self.git.verify()?;
        self.objects.verify()?;
        let metadata = filesystem::metadata(&self.git, limits)?;
        git::validate_layout(&self.git, &metadata)?;
        let (head, head_files) = git::head(&self.git, &self.odb, limits)?;
        let index_bytes = self.git.read("index", 16 * 1024 * 1024)?.map(|p| p.0);
        let index = match &index_bytes {
            Some(bytes) => git::index(bytes, limits)?,
            None => BTreeMap::new(),
        };
        let tracked = head_files.keys().chain(index.keys()).cloned().collect();
        let gitlinks = head_files
            .iter()
            .filter(|(_, d)| d.mode == 0o160000)
            .map(|(p, _)| p.clone())
            .chain(
                index
                    .iter()
                    .filter(|(_, v)| v.iter().any(|(_, d)| d.mode == 0o160000))
                    .map(|(p, _)| p.clone()),
            )
            .collect();
        let work = filesystem::working(&self.root, &self.git, &tracked, &gitlinks, limits)?;
        self.root.verify()?;
        self.git.verify()?;
        self.objects.verify()?;
        if filesystem::metadata(&self.git, limits)? != metadata {
            return Err(Error::SourceChanged);
        }
        Ok(Scan {
            root_identity: safe_fs::identity(&self.root.directory.metadata()?),
            git_identity: safe_fs::identity(&self.git.directory.metadata()?),
            metadata,
            head,
            index_digest: hash(&serde_json::to_vec(&index_bytes)?),
            head_files,
            index,
            working: work.files,
            directories: work.directories,
            rules: work.rules,
            visited: work.visited,
        })
    }
}
fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
fn digest(scan: &Scan) -> Result<String> {
    Ok(hash(&serde_json::to_vec(scan)?))
}

/// Read twice and compare the bounded inspection. No index, worktree, config,
/// reference, hook, provider, filter or external diff command is written/run.
pub fn inspect_project_diff(path: &Path) -> Result<ProjectDiffInspection> {
    inspect_with(path, ProjectDiffLimits::default(), || {})
}
fn inspect_with(
    path: &Path,
    limits: ProjectDiffLimits,
    between: impl FnOnce(),
) -> Result<ProjectDiffInspection> {
    limits.validate()?;
    let opened = Opened::new(path, limits)?;
    let scan = opened.scan(limits)?;
    let inspection = assemble(&opened, &scan, limits)?;
    between();
    if opened.scan(limits)? != scan {
        return Err(Error::SourceChanged);
    }
    Ok(inspection)
}
/// Re-observe the exact inspection before opening a retained entry identifier.
/// A path from the renderer is never used to read the filesystem.
pub fn inspect_project_file_diff(
    path: &Path,
    expected_digest: &str,
    entry_id: &str,
) -> Result<ProjectFileDiff> {
    let limits = ProjectDiffLimits::default();
    if expected_digest.len() != 64 || entry_id.len() != 64 {
        return Err(Error::Integrity);
    }
    let opened = Opened::new(path, limits)?;
    let scan = opened.scan(limits)?;
    if digest(&scan)? != expected_digest {
        return Err(Error::SourceChanged);
    }
    let inspection = assemble(&opened, &scan, limits)?;
    let entry = inspection
        .entries
        .into_iter()
        .find(|e| e.id == entry_id)
        .ok_or(Error::Integrity)?;
    let (patch, patch_truncated) = if entry.content == ProjectDiffContent::Text {
        let (old, new) = entry_bytes(&opened, &scan, &entry, limits)?;
        patch(&entry, &old, &new, limits)?
    } else {
        (None, false)
    };
    if opened.scan(limits)? != scan {
        return Err(Error::SourceChanged);
    }
    Ok(ProjectFileDiff {
        inspection_digest: expected_digest.into(),
        entry,
        patch,
        patch_truncated,
    })
}
fn change(a: Option<&Descriptor>, b: Option<&Descriptor>) -> Option<ProjectDiffChange> {
    match (a, b) {
        (None, None) => None,
        (None, Some(_)) => Some(ProjectDiffChange::Added),
        (Some(_), None) => Some(ProjectDiffChange::Deleted),
        (Some(a), Some(b)) if a == b => None,
        _ => Some(ProjectDiffChange::Modified),
    }
}
fn assemble(
    opened: &Opened,
    scan: &Scan,
    limits: ProjectDiffLimits,
) -> Result<ProjectDiffInspection> {
    let paths: BTreeSet<_> = scan
        .head_files
        .keys()
        .chain(scan.index.keys())
        .chain(scan.working.keys())
        .cloned()
        .collect();
    if paths.len() > limits.max_paths {
        return Err(Error::SizeLimit);
    }
    let mut raw = Vec::new();
    for path in paths {
        let head = scan.head_files.get(&path);
        let indices = scan.index.get(&path);
        let index = indices
            .and_then(|e| e.iter().find(|(stage, _)| *stage == 0))
            .map(|(_, d)| d);
        let work = scan.working.get(&path);
        let working = work.and_then(|w| w.descriptor.as_ref());
        let conflict = indices.is_some_and(|e| e.iter().any(|(stage, _)| *stage != 0));
        if conflict {
            raw.push(new_entry(
                &path,
                ProjectDiffLayer::Staged,
                ProjectDiffChange::Conflicted,
            ));
            continue;
        }
        if let Some(c) = change(head, index) {
            raw.push(new_entry(&path, ProjectDiffLayer::Staged, c));
        }
        if work.is_some_and(|w| w.descriptor.is_none()) {
            raw.push(new_entry(
                &path,
                ProjectDiffLayer::Working,
                ProjectDiffChange::Unavailable,
            ));
        } else if let Some(c) = change(index, working) {
            raw.push(new_entry(&path, ProjectDiffLayer::Working, c));
        }
    }
    // Only byte-identical renames are inferred. Ambiguous/edited pairs stay add/delete.
    for layer in [ProjectDiffLayer::Staged, ProjectDiffLayer::Working] {
        let mut pairs = Vec::new();
        for (i, deleted) in raw
            .iter()
            .enumerate()
            .filter(|(_, e)| e.layer == layer && e.change == ProjectDiffChange::Deleted)
        {
            let old = descriptor(scan, &deleted.path, layer, false);
            let matches: Vec<_> = raw
                .iter()
                .enumerate()
                .filter(|(_, e)| {
                    e.layer == layer
                        && e.change == ProjectDiffChange::Added
                        && descriptor(scan, &e.path, layer, true) == old
                })
                .map(|(j, _)| j)
                .collect();
            if old.is_some() && matches.len() == 1 {
                pairs.push((i, matches[0]));
            }
        }
        let mut removed = BTreeSet::new();
        for (i, j) in &pairs {
            if pairs.iter().filter(|(_, target)| target == j).count() == 1 {
                raw[*j].old_path = Some(raw[*i].path.clone());
                raw[*j].change = ProjectDiffChange::Renamed;
                removed.insert(*i);
            }
        }
        raw = raw
            .into_iter()
            .enumerate()
            .filter_map(|(i, e)| (!removed.contains(&i)).then_some(e))
            .collect();
    }
    let total_changes = raw.len();
    raw.truncate(limits.max_changes);
    let mut total = 0;
    for entry in &mut raw {
        entry.id = hash(&serde_json::to_vec(&(
            entry.layer,
            &entry.path,
            &entry.old_path,
        ))?);
        if entry.change == ProjectDiffChange::Conflicted {
            entry.content = ProjectDiffContent::Conflicted;
            continue;
        }
        let (old, new) = entry_sides(opened, scan, entry, limits, &mut total)?;
        entry.old_bytes = old.size;
        entry.new_bytes = new.size;
        entry.content = combine(old.kind, new.kind);
    }
    Ok(ProjectDiffInspection {
        inspection_digest: digest(scan)?,
        head: scan.head.clone(),
        index_digest: scan.index_digest.clone(),
        entries: raw,
        total_changes,
        truncated: total_changes > limits.max_changes,
        visited_paths: scan.visited,
        limits,
    })
}
fn new_entry(path: &str, layer: ProjectDiffLayer, change: ProjectDiffChange) -> ProjectDiffEntry {
    ProjectDiffEntry {
        id: String::new(),
        path: path.into(),
        old_path: None,
        layer,
        change,
        content: ProjectDiffContent::Unavailable,
        old_bytes: None,
        new_bytes: None,
    }
}
fn descriptor<'a>(
    scan: &'a Scan,
    path: &str,
    layer: ProjectDiffLayer,
    new: bool,
) -> Option<&'a Descriptor> {
    match (layer, new) {
        (ProjectDiffLayer::Staged, false) => scan.head_files.get(path),
        (ProjectDiffLayer::Working, true) => {
            scan.working.get(path).and_then(|w| w.descriptor.as_ref())
        }
        _ => scan
            .index
            .get(path)
            .and_then(|v| v.iter().find(|(stage, _)| *stage == 0))
            .map(|(_, d)| d),
    }
}
struct Side {
    kind: ProjectDiffContent,
    size: Option<u64>,
    bytes: Vec<u8>,
}
fn side(
    opened: &Opened,
    scan: &Scan,
    path: &str,
    layer: ProjectDiffLayer,
    new: bool,
    limits: ProjectDiffLimits,
    total: &mut u64,
) -> Result<Side> {
    if layer == ProjectDiffLayer::Working && new {
        if let Some(work) = scan.working.get(path) {
            if work.content != ProjectDiffContent::Text
                && work.content != ProjectDiffContent::Binary
            {
                return Ok(Side {
                    kind: work.content,
                    size: Some(work.bytes),
                    bytes: vec![],
                });
            }
            let bytes = opened
                .root
                .read(path, limits.max_file_bytes)?
                .ok_or(Error::SourceChanged)?
                .0;
            if work.descriptor.as_ref().map(|d| &d.oid)
                != Some(&Oid::hash_object(ObjectType::Blob, &bytes)?.to_string())
            {
                return Err(Error::SourceChanged);
            }
            *total += bytes.len() as u64;
            if *total > limits.max_total_bytes {
                return Err(Error::SizeLimit);
            }
            return Ok(Side {
                kind: content(&bytes),
                size: Some(bytes.len() as u64),
                bytes,
            });
        }
    }
    let Some(d) = descriptor(scan, path, layer, new) else {
        return Ok(Side {
            kind: ProjectDiffContent::Text,
            size: Some(0),
            bytes: vec![],
        });
    };
    if !d.regular() {
        return Ok(Side {
            kind: ProjectDiffContent::UnsafePath,
            size: None,
            bytes: vec![],
        });
    }
    let oid = Oid::from_str(&d.oid)?;
    let (size, kind) = opened.odb.read_header(oid)?;
    if kind != ObjectType::Blob {
        return Err(Error::Integrity);
    }
    if size as u64 > limits.max_file_bytes {
        return Ok(Side {
            kind: ProjectDiffContent::TooLarge,
            size: Some(size as u64),
            bytes: vec![],
        });
    }
    let bytes = git::object(&opened.odb, oid, ObjectType::Blob, limits.max_file_bytes)?;
    *total += bytes.len() as u64;
    if *total > limits.max_total_bytes {
        return Err(Error::SizeLimit);
    }
    Ok(Side {
        kind: content(&bytes),
        size: Some(size as u64),
        bytes,
    })
}
fn entry_sides(
    opened: &Opened,
    scan: &Scan,
    e: &ProjectDiffEntry,
    limits: ProjectDiffLimits,
    total: &mut u64,
) -> Result<(Side, Side)> {
    Ok((
        side(
            opened,
            scan,
            e.old_path.as_deref().unwrap_or(&e.path),
            e.layer,
            false,
            limits,
            total,
        )?,
        side(opened, scan, &e.path, e.layer, true, limits, total)?,
    ))
}
fn entry_bytes(
    opened: &Opened,
    scan: &Scan,
    e: &ProjectDiffEntry,
    limits: ProjectDiffLimits,
) -> Result<(Vec<u8>, Vec<u8>)> {
    let (a, b) = entry_sides(opened, scan, e, limits, &mut 0)?;
    Ok((a.bytes, b.bytes))
}
fn content(bytes: &[u8]) -> ProjectDiffContent {
    if bytes.contains(&0) || std::str::from_utf8(bytes).is_err() {
        ProjectDiffContent::Binary
    } else {
        ProjectDiffContent::Text
    }
}
fn combine(a: ProjectDiffContent, b: ProjectDiffContent) -> ProjectDiffContent {
    for k in [
        ProjectDiffContent::UnsafePath,
        ProjectDiffContent::Unavailable,
        ProjectDiffContent::TooLarge,
        ProjectDiffContent::Conflicted,
        ProjectDiffContent::Binary,
    ] {
        if a == k || b == k {
            return k;
        }
    }
    ProjectDiffContent::Text
}
fn patch(
    entry: &ProjectDiffEntry,
    old: &[u8],
    new: &[u8],
    limits: ProjectDiffLimits,
) -> Result<(Option<String>, bool)> {
    if old.split(|b| *b == b'\n').count() > limits.max_lines
        || new.split(|b| *b == b'\n').count() > limits.max_lines
    {
        return Ok((None, true));
    }
    let mut options = git2::DiffOptions::new();
    options.context_lines(3).disable_pathspec_match(true);
    let mut patch = git2::Patch::from_buffers(
        old,
        Some(Path::new(entry.old_path.as_deref().unwrap_or(&entry.path))),
        new,
        Some(Path::new(&entry.path)),
        Some(&mut options),
    )?;
    let mut output = String::new();
    let mut truncated = false;
    patch
        .print(&mut |_, _, line| {
            let origin = match line.origin() {
                ' ' | '-' | '+' => Some(line.origin()),
                _ => None,
            };
            let bytes = line.content();
            let add = bytes.len() + usize::from(origin.is_some());
            if output.len() + add > limits.max_patch_bytes {
                truncated = true;
                return false;
            }
            if let Some(c) = origin {
                output.push(c);
            }
            output.push_str(&String::from_utf8_lossy(bytes));
            true
        })
        .or_else(|e| if truncated { Ok(()) } else { Err(e) })?;
    Ok((Some(output), truncated))
}
