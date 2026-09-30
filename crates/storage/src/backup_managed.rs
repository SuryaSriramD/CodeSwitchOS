//! Fixed managed roots and authenticated recovery mappings. A saved prefix is
//! provenance for inspection, never authority to open the old source path.
use super::*;
use codec::ManagedRootRecord;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ManagedRootCoverage {
    pub kind: ManagedRootKind,
    pub included: bool,
    pub entry_count: u64,
    pub plaintext_bytes: u64,
    pub archive_bytes: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RestoredRootMapping {
    pub kind: ManagedRootKind,
    pub source_prefix: PathBuf,
    pub restored_prefix: PathBuf,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoredArtifactLocation {
    pub kind: ManagedRootKind,
    pub record_id: Option<String>,
    pub project_id: Option<String>,
    pub saved_root: PathBuf,
    pub restored_root: Option<PathBuf>,
    pub inspection_only: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RestoredEntryKind {
    File,
    Directory,
    Symlink,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoredDirectoryEntry {
    pub name: String,
    pub relative_path: String,
    pub kind: RestoredEntryKind,
    pub bytes: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RestoredDirectoryCursor {
    pub after_name: String,
    pub directory_token: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoredDirectoryPage {
    pub kind: ManagedRootKind,
    pub relative_path: String,
    pub entries: Vec<RestoredDirectoryEntry>,
    pub next_cursor: Option<RestoredDirectoryCursor>,
}

pub(super) fn coverage(m: &Manifest) -> Vec<ManagedRootCoverage> {
    if m.version < 3 {
        return m
            .workspaces
            .as_ref()
            .map(|a| {
                vec![ManagedRootCoverage {
                    kind: ManagedRootKind::Workspaces,
                    included: true,
                    entry_count: 0,
                    plaintext_bytes: 0,
                    archive_bytes: a.bytes,
                }]
            })
            .unwrap_or_default();
    }
    m.managed_roots
        .iter()
        .map(|r| ManagedRootCoverage {
            kind: r.kind,
            included: r.archive.is_some(),
            entry_count: r.entry_count,
            plaintext_bytes: r.plaintext_bytes,
            archive_bytes: r.archive.as_ref().map_or(0, |a| a.bytes),
        })
        .collect()
}
pub(super) fn archives(m: &Manifest) -> Vec<(ManagedRootKind, &FileRecord, bool)> {
    if m.version < 3 {
        return m
            .workspaces
            .as_ref()
            .map(|a| vec![(ManagedRootKind::Workspaces, a, false)])
            .unwrap_or_default();
    }
    m.managed_roots
        .iter()
        .filter_map(|r| r.archive.as_ref().map(|a| (r.kind, a, true)))
        .collect()
}
pub(super) fn validate_sources(m: &Manifest, attempt: &Attempt) -> BackupResult<()> {
    for root in &m.managed_roots {
        if Path::new(&root.source_prefix)
            != Path::new(&attempt.source_path).join(root.kind.directory_name())
        {
            return Err(BackupError::InvalidPackage);
        }
    }
    Ok(())
}
pub(super) fn mappings(
    m: &Manifest,
    attempt: &Attempt,
    destination: &Path,
) -> Vec<RestoredRootMapping> {
    if m.version < 3 {
        return m
            .workspaces
            .as_ref()
            .map(|_| {
                vec![RestoredRootMapping {
                    kind: ManagedRootKind::Workspaces,
                    source_prefix: Path::new(&attempt.source_path).join("workspaces"),
                    restored_prefix: destination.join("workspaces"),
                }]
            })
            .unwrap_or_default();
    }
    m.managed_roots
        .iter()
        .filter(|r| r.archive.is_some())
        .flat_map(|r| {
            std::iter::once(&r.source_prefix)
                .chain(&r.source_aliases)
                .map(move |p| RestoredRootMapping {
                    kind: r.kind,
                    source_prefix: PathBuf::from(p),
                    restored_prefix: destination.join(r.kind.directory_name()),
                })
        })
        .collect()
}
pub(super) fn validate_mappings(
    mappings: &[RestoredRootMapping],
    destination: &Path,
) -> BackupResult<()> {
    if mappings.len() > 195 {
        return Err(BackupError::LimitExceeded);
    }
    let mut seen = BTreeSet::new();
    let mut counts = BTreeMap::new();
    for mapping in mappings {
        let source = &mapping.source_prefix;
        let count = counts.entry(mapping.kind).or_insert(0);
        *count += 1;
        if *count > 65 {
            return Err(BackupError::LimitExceeded);
        }
        if !source.is_absolute()
            || source.as_os_str().len() > 4096
            || source.as_os_str().as_bytes().contains(&0)
            || source.file_name().and_then(|v| v.to_str()) != Some(mapping.kind.directory_name())
            || source.components().any(|p| {
                !matches!(
                    p,
                    std::path::Component::RootDir | std::path::Component::Normal(_)
                )
            })
            || mapping.restored_prefix != destination.join(mapping.kind.directory_name())
            || !seen.insert(source.clone())
        {
            return Err(BackupError::InvalidPackage);
        }
    }
    let paths = seen.iter().collect::<Vec<_>>();
    if paths.iter().enumerate().any(|(i, p)| {
        paths
            .iter()
            .skip(i + 1)
            .any(|q| p.starts_with(q) || q.starts_with(p))
    }) {
        return Err(BackupError::InvalidPackage);
    }
    Ok(())
}
pub(super) struct Captures {
    roots: Vec<(ManagedRootKind, Option<workspaces::Capture>)>,
}
pub(super) fn capture(
    root: &Directory,
    target: &Directory,
    key: &[u8; 32],
    request: Uuid,
    budget: &Budget,
) -> BackupResult<(Captures, Vec<ManagedRootRecord>)> {
    let inherited = activation::source_mappings(root, key, budget)?;
    let mut roots = vec![];
    let mut records = vec![];
    let (mut entries, mut bytes, mut archived) = (0u64, 0u64, 0u64);
    for kind in ManagedRootKind::ALL {
        let capture = workspaces::capture_root(
            root,
            target,
            workspaces::ArchiveContext {
                key,
                request,
                budget,
            },
            kind,
            true,
            workspaces::CaptureLimits {
                entries: 100_000 - entries,
                plaintext_bytes: (32u64 << 30) - bytes,
                archive_bytes: (32u64 << 30) - archived,
            },
        )?;
        let source_prefix = root
            .path
            .join(kind.directory_name())
            .to_str()
            .ok_or(BackupError::InvalidPackage)?
            .to_owned();
        let source_aliases = inherited
            .iter()
            .filter(|m| m.kind == kind && m.source_prefix != Path::new(&source_prefix))
            .map(|m| {
                m.source_prefix
                    .to_str()
                    .map(str::to_owned)
                    .ok_or(BackupError::InvalidPackage)
            })
            .collect::<BackupResult<BTreeSet<_>>>()?
            .into_iter()
            .collect::<Vec<_>>();
        if source_aliases.len() > 64 {
            return Err(BackupError::LimitExceeded);
        }
        let entry_count = capture.as_ref().map_or(0, |c| c.entry_count);
        let plaintext_bytes = capture.as_ref().map_or(0, |c| c.plaintext_bytes);
        let archive = capture.as_ref().map(|c| c.record.clone());
        entries = entries
            .checked_add(entry_count)
            .ok_or(BackupError::LimitExceeded)?;
        bytes = bytes
            .checked_add(plaintext_bytes)
            .ok_or(BackupError::LimitExceeded)?;
        archived = archived
            .checked_add(archive.as_ref().map_or(0, |a| a.bytes))
            .ok_or(BackupError::LimitExceeded)?;
        if entries > 100_000 || bytes > (32 << 30) || archived > (32 << 30) {
            return Err(BackupError::LimitExceeded);
        }
        records.push(ManagedRootRecord {
            kind,
            source_prefix,
            source_aliases,
            archive,
            entry_count,
            plaintext_bytes,
        });
        roots.push((kind, capture));
    }
    Ok((Captures { roots }, records))
}
pub(super) fn verify_source(
    root: &Directory,
    captures: &Captures,
    budget: &Budget,
) -> BackupResult<()> {
    for (kind, capture) in &captures.roots {
        workspaces::verify_source_root(root, capture, budget, *kind)?;
    }
    Ok(())
}
