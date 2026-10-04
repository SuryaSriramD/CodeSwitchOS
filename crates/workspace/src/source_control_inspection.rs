//! Config-free metadata evidence for human Git recovery. Never starts Git or writes objects.
use super::*;
use serde::Deserialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct IndexEntry {
    pub path: String,
    pub stage: u8,
    pub mode: u32,
    pub oid: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Observation {
    pub head: Option<String>,
    pub head_reference: Option<String>,
    pub parents: Vec<String>,
    pub message_digest: Option<String>,
    pub head_tree_digest: String,
    pub index_digest: String,
    pub unselected_index_digest: String,
    pub selected_index: Vec<IndexEntry>,
    pub selected_head: Vec<IndexEntry>,
    pub target_ref: Option<String>,
    pub target_tree_digest: Option<String>,
    pub config_digest: String,
}
fn index_entries(index: &BTreeMap<String, Vec<(u8, Descriptor)>>) -> Vec<IndexEntry> {
    index
        .iter()
        .flat_map(|(path, entries)| {
            entries.iter().map(|(stage, d)| IndexEntry {
                path: path.clone(),
                stage: *stage,
                mode: d.mode,
                oid: d.oid.clone(),
            })
        })
        .collect()
}
fn tree_entries(tree: &BTreeMap<String, Descriptor>) -> Vec<IndexEntry> {
    tree.iter()
        .map(|(path, d)| IndexEntry {
            path: path.clone(),
            stage: 0,
            mode: d.mode,
            oid: d.oid.clone(),
        })
        .collect()
}
fn digest<T: Serialize + ?Sized>(value: &T) -> Result<String> {
    Ok(hash(&serde_json::to_vec(value)?))
}
fn once(opened: &Opened, selected: &BTreeSet<String>, target: Option<&str>) -> Result<Observation> {
    let limits = ProjectDiffLimits::default();
    opened.root.verify()?;
    opened.git.verify()?;
    opened.objects.verify()?;
    let before = filesystem::metadata(&opened.git, limits)?;
    git::validate_layout(&opened.git, &before)?;
    let (head, tree) = git::head(&opened.git, &opened.odb, limits)?;
    let index = match opened.git.read("index", 16 * 1024 * 1024)? {
        Some((bytes, _)) => git::index(&bytes, limits)?,
        None => BTreeMap::new(),
    };
    let index = index_entries(&index);
    let tree = tree_entries(&tree);
    let head_bytes = opened.git.read("HEAD", 1024)?.ok_or(Error::Integrity)?.0;
    let head_reference = head_bytes.strip_prefix(b"ref: ").map(|bytes| {
        String::from_utf8_lossy(bytes)
            .trim_end_matches('\n')
            .to_owned()
    });
    let mut parents = vec![];
    let mut message_digest = None;
    if let Some(head) = &head {
        let bytes = git::object(
            &opened.odb,
            Oid::from_str(head)?,
            ObjectType::Commit,
            1024 * 1024,
        )?;
        let delimiter = bytes
            .windows(2)
            .position(|w| w == b"\n\n")
            .ok_or(Error::Integrity)?;
        for line in bytes[..delimiter].split(|b| *b == b'\n') {
            if let Some(value) = line.strip_prefix(b"parent ") {
                if parents.len() >= 16 {
                    return Err(Error::SizeLimit);
                }
                parents.push(
                    Oid::from_str(std::str::from_utf8(value).map_err(|_| Error::Integrity)?)?
                        .to_string(),
                );
            }
        }
        message_digest = Some(hash(&bytes[delimiter + 2..]));
    }
    let mut target_ref = None;
    let mut target_tree_digest = None;
    if let Some(name) = target {
        if !name.starts_with("refs/heads/") || !git2::Reference::is_valid_name(name) {
            return Err(Error::Integrity);
        }
        safe_fs::relative(Path::new(name))?;
        // Do not guess an absent loose reference when packed refs may contain it.
        if opened.git.read("packed-refs", 1024 * 1024)?.is_some() {
            return Err(Error::Unsupported(
                "Packed target refs require a separate reconciliation reader".into(),
            ));
        }
        if let Some((bytes, _)) = opened.git.read(name, 1024)? {
            let value = std::str::from_utf8(&bytes)
                .map_err(|_| Error::Integrity)?
                .trim_end_matches('\n');
            let oid = Oid::from_str(value)?;
            target_tree_digest = Some(digest(&tree_entries(&git::tree_for_commit(
                &opened.odb,
                oid,
                limits,
            )?))?);
            target_ref = Some(oid.to_string());
        }
    }
    let config = opened
        .git
        .read("config", 64 * 1024)?
        .ok_or(Error::Integrity)?
        .0;
    let value = Observation {
        head,
        head_reference,
        parents,
        message_digest,
        head_tree_digest: digest(&tree)?,
        index_digest: digest(&index)?,
        unselected_index_digest: digest(
            &index
                .iter()
                .filter(|e| !selected.contains(&e.path))
                .collect::<Vec<_>>(),
        )?,
        selected_index: index
            .into_iter()
            .filter(|e| selected.contains(&e.path))
            .collect(),
        selected_head: tree
            .into_iter()
            .filter(|e| selected.contains(&e.path))
            .collect(),
        target_ref,
        target_tree_digest,
        config_digest: hash(&config),
    };
    if serde_json::to_vec(&value)?.len() > 256 * 1024 {
        return Err(Error::SizeLimit);
    }
    opened.root.verify()?;
    opened.git.verify()?;
    opened.objects.verify()?;
    if filesystem::metadata(&opened.git, limits)? != before {
        return Err(Error::SourceChanged);
    }
    Ok(value)
}
pub(crate) fn observe(
    path: &Path,
    selected: &[String],
    target: Option<&str>,
) -> Result<Observation> {
    if selected.len() > 2000 {
        return Err(Error::SizeLimit);
    }
    let selected = selected
        .iter()
        .map(|p| safe_fs::relative(Path::new(p)))
        .collect::<Result<BTreeSet<_>>>()?;
    let opened = Opened::new(path, ProjectDiffLimits::default())?;
    let first = once(&opened, &selected, target)?;
    if once(&opened, &selected, target)? != first {
        return Err(Error::SourceChanged);
    }
    Ok(first)
}
