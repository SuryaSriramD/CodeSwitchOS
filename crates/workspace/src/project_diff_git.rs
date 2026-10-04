//! Narrow raw Git readers. No repository configuration or attributes are executed.
use super::*;
pub(super) fn validate_layout(
    root: &Root,
    metadata: &BTreeMap<String, filesystem::Stamp>,
) -> Result<()> {
    for observed_path in metadata.keys() {
        // Reserved names must also be fenced on case-insensitive APFS.
        let path = observed_path.to_ascii_lowercase();
        // libgit2 can allocate unbounded packed delta programs/bases even when
        // the requested object's resolved header is small. This first inspector
        // accepts loose objects only; packed references are a separate format.
        if path.starts_with("objects/pack/") || path == "objects/info/packs" {
            return Err(Error::Unsupported(
                "Packed object databases are not supported by this bounded inspector".into(),
            ));
        }
        if path.ends_with(".lock") {
            return Err(Error::SourceChanged);
        }
        if matches!(
            path.as_str(),
            "commondir"
                | "gitdir"
                | "shallow"
                | "config.worktree"
                | "info/grafts"
                | "objects/info/alternates"
                | "objects/info/http-alternates"
        ) || path.starts_with("worktrees/")
            || path.starts_with("modules/")
            || path.starts_with("reftable/")
            || path.starts_with("sharedindex.")
        {
            return Err(Error::Unsupported(
                "Redirected, shallow, linked or extended Git metadata is unsupported".into(),
            ));
        }
    }
    let bytes = root.read("config", 64 * 1024)?.ok_or(Error::Integrity)?.0;
    let text = std::str::from_utf8(&bytes).map_err(|_| Error::Integrity)?;
    let mut section = String::new();
    for line in text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with(['#', ';']))
    {
        if line.contains('\\') {
            return Err(Error::Unsupported(
                "Escaped Git configuration is unsupported".into(),
            ));
        }
        if line.starts_with('[') {
            if !line.ends_with(']') {
                return Err(Error::Integrity);
            }
            section = line[1..line.len() - 1]
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if matches!(section.as_str(), "include" | "includeif" | "extensions")
                || section.starts_with("include.")
                || section.starts_with("includeif.")
            {
                return Err(Error::Unsupported(
                    "Git configuration includes/extensions are unsupported".into(),
                ));
            }
        } else if section == "core" {
            let (key, value) = line.split_once('=').ok_or_else(|| {
                Error::Unsupported("Implicit core configuration is unsupported".into())
            })?;
            let key = key.trim().to_ascii_lowercase();
            let value = value.trim();
            if matches!(key.as_str(), "worktree" | "alternaterefscommand")
                || (key == "bare" && !value.eq_ignore_ascii_case("false"))
                || (key == "repositoryformatversion" && value != "0")
            {
                return Err(Error::Unsupported(
                    "Git worktree/object redirection is unsupported".into(),
                ));
            }
        }
    }
    Ok(())
}
pub(super) fn object(odb: &git2::Odb<'_>, oid: Oid, kind: ObjectType, cap: u64) -> Result<Vec<u8>> {
    let (size, actual) = odb.read_header(oid)?;
    if actual != kind {
        return Err(Error::Integrity);
    }
    if size as u64 > cap {
        return Err(Error::SizeLimit);
    }
    let value = odb.read(oid)?;
    if value.kind() != kind || value.len() != size || Oid::hash_object(kind, value.data())? != oid {
        return Err(Error::Integrity);
    }
    Ok(value.data().to_vec())
}
fn oid(bytes: &[u8]) -> Result<Oid> {
    let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    if bytes.len() != 40
        || !bytes
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
    {
        return Err(Error::Integrity);
    }
    let value = Oid::from_str(std::str::from_utf8(bytes).map_err(|_| Error::Integrity)?)?;
    if value.is_zero() {
        return Err(Error::Integrity);
    }
    Ok(value)
}
pub(super) fn head(
    root: &Root,
    odb: &git2::Odb<'_>,
    limits: ProjectDiffLimits,
) -> Result<(Option<String>, BTreeMap<String, Descriptor>)> {
    let bytes = root.read("HEAD", 1024)?.ok_or(Error::Integrity)?.0;
    let commit = if let Some(reference) = bytes.strip_prefix(b"ref: ") {
        let reference = std::str::from_utf8(reference.strip_suffix(b"\n").unwrap_or(reference))
            .map_err(|_| Error::Integrity)?;
        safe_fs::relative(Path::new(reference))?;
        if !reference.starts_with("refs/heads/") || !git2::Reference::is_valid_name(reference) {
            return Err(Error::Unsupported(
                "HEAD must name a local branch or commit".into(),
            ));
        }
        if let Some((value, _)) = root.read(reference, 1024)? {
            Some(oid(&value)?)
        } else {
            let mut found = None;
            if let Some((packed, _)) = root.read("packed-refs", 1024 * 1024)? {
                for line in std::str::from_utf8(&packed)
                    .map_err(|_| Error::Integrity)?
                    .lines()
                {
                    if line.is_empty() || line.starts_with(['#', '^']) {
                        continue;
                    }
                    let (id, name) = line.split_once(' ').ok_or(Error::Integrity)?;
                    if !git2::Reference::is_valid_name(name) {
                        return Err(Error::Integrity);
                    }
                    let id = oid(id.as_bytes())?;
                    if name == reference {
                        if found.is_some() {
                            return Err(Error::Integrity);
                        }
                        found = Some(id);
                    }
                }
            }
            found
        }
    } else {
        Some(oid(&bytes)?)
    };
    let files = match commit {
        Some(commit) => tree_for_commit(odb, commit, limits)?,
        None => BTreeMap::new(),
    };
    Ok((commit.map(|c| c.to_string()), files))
}
pub(super) fn tree_for_commit(
    odb: &git2::Odb<'_>,
    commit: Oid,
    limits: ProjectDiffLimits,
) -> Result<BTreeMap<String, Descriptor>> {
    let bytes = object(odb, commit, ObjectType::Commit, 1024 * 1024)?;
    let first = bytes
        .split(|b| *b == b'\n')
        .next()
        .ok_or(Error::Integrity)?;
    let tree = oid(first.strip_prefix(b"tree ").ok_or(Error::Integrity)?)?;
    let mut files = BTreeMap::new();
    walk(odb, tree, "", &mut files, &mut 0, &mut 0, limits)?;
    Ok(files)
}
fn walk(
    odb: &git2::Odb<'_>,
    tree: Oid,
    prefix: &str,
    files: &mut BTreeMap<String, Descriptor>,
    objects: &mut usize,
    total: &mut u64,
    limits: ProjectDiffLimits,
) -> Result<()> {
    *objects += 1;
    if *objects > limits.max_paths || prefix.split('/').count() > 128 {
        return Err(Error::SizeLimit);
    }
    let (size, kind) = odb.read_header(tree)?;
    if kind != ObjectType::Tree {
        return Err(Error::Integrity);
    }
    *total = total.checked_add(size as u64).ok_or(Error::SizeLimit)?;
    if *total > limits.max_total_bytes {
        return Err(Error::SizeLimit);
    }
    let bytes = object(odb, tree, ObjectType::Tree, 4 * 1024 * 1024)?;
    let mut offset = 0;
    let mut names = BTreeSet::new();
    while offset < bytes.len() {
        let nul = bytes[offset..]
            .iter()
            .position(|b| *b == 0)
            .ok_or(Error::Integrity)?
            + offset;
        let header = std::str::from_utf8(&bytes[offset..nul])
            .map_err(|_| Error::Unsupported("Non-UTF8 Git paths cannot be inspected".into()))?;
        let (mode, name) = header.split_once(' ').ok_or(Error::Integrity)?;
        if name.contains('/') || !names.insert(name) {
            return Err(Error::Integrity);
        }
        let path = safe_fs::relative(Path::new(&format!("{prefix}{name}")))?;
        offset = nul.checked_add(21).ok_or(Error::SizeLimit)?;
        let id = Oid::from_bytes(bytes.get(nul + 1..offset).ok_or(Error::Integrity)?)?;
        let mode = u32::from_str_radix(mode, 8).map_err(|_| Error::Integrity)?;
        if mode == 0o40000 {
            walk(odb, id, &format!("{path}/"), files, objects, total, limits)?;
        } else {
            if !matches!(mode, 0o100644 | 0o100755 | 0o120000 | 0o160000) {
                return Err(Error::Unsupported("Unsupported Git tree mode".into()));
            }
            if files.len() >= limits.max_paths
                || files
                    .insert(
                        path,
                        Descriptor {
                            oid: id.to_string(),
                            mode,
                        },
                    )
                    .is_some()
            {
                return Err(Error::SizeLimit);
            }
        }
    }
    Ok(())
}

pub(super) fn index(
    bytes: &[u8],
    limits: ProjectDiffLimits,
) -> Result<BTreeMap<String, Vec<(u8, Descriptor)>>> {
    if bytes.len() < 32 || bytes.len() as u64 > 16 * 1024 * 1024 || &bytes[..4] != b"DIRC" {
        return Err(Error::Integrity);
    }
    let version = u32::from_be_bytes(bytes[4..8].try_into().unwrap());
    if !matches!(version, 2 | 3) {
        return Err(Error::Unsupported(
            "Only Git index versions 2 and 3 are observed".into(),
        ));
    }
    let count = u32::from_be_bytes(bytes[8..12].try_into().unwrap()) as usize;
    if count > limits.max_paths.saturating_mul(3) {
        return Err(Error::SizeLimit);
    }
    let end = bytes.len() - 20;
    if sha1::Sha1::digest(&bytes[..end]).as_slice() != &bytes[end..] {
        return Err(Error::Integrity);
    }
    let mut offset = 12usize;
    let mut previous = None;
    let mut index = BTreeMap::<String, Vec<(u8, Descriptor)>>::new();
    for _ in 0..count {
        let start = offset;
        let fixed = bytes
            .get(offset..offset.checked_add(62).ok_or(Error::SizeLimit)?)
            .filter(|_| offset + 62 <= end)
            .ok_or(Error::Integrity)?;
        let mode = u32::from_be_bytes(fixed[24..28].try_into().unwrap());
        if !matches!(mode, 0o100644 | 0o100755 | 0o120000 | 0o160000) {
            return Err(Error::Unsupported(
                "Only regular Git index files are observed".into(),
            ));
        }
        let oid = git2::Oid::from_bytes(&fixed[40..60])?;
        let flags = u16::from_be_bytes(fixed[60..62].try_into().unwrap());
        let stage = ((flags >> 12) & 3) as u8;
        offset += 62;
        if flags & 0x4000 != 0 {
            if version != 3 {
                return Err(Error::Integrity);
            }
            let extension = bytes
                .get(offset..offset + 2)
                .filter(|_| offset + 2 <= end)
                .ok_or(Error::Integrity)?;
            if extension != [0, 0] {
                return Err(Error::Unsupported(
                    "Sparse, skip-worktree or intent-to-add index flags".into(),
                ));
            }
            offset += 2;
        }
        let remaining = bytes.get(offset..end).ok_or(Error::Integrity)?;
        let length = remaining
            .iter()
            .take(4097)
            .position(|b| *b == 0)
            .ok_or(Error::Integrity)?;
        if flags & 0xfff != 0xfff && usize::from(flags & 0xfff) != length {
            return Err(Error::Integrity);
        }
        let path = safe_fs::relative(Path::new(
            std::str::from_utf8(&remaining[..length]).map_err(|_| Error::Integrity)?,
        ))?;
        let order = (path.clone(), stage);
        if previous.as_ref().is_some_and(|previous| previous >= &order) {
            return Err(Error::Integrity);
        }
        previous = Some(order);
        offset += length + 1;
        let padding = (8 - (offset - start) % 8) % 8;
        if bytes
            .get(offset..offset + padding)
            .filter(|p| offset + padding <= end && p.iter().all(|b| *b == 0))
            .is_none()
        {
            return Err(Error::Integrity);
        }
        offset += padding;
        // A file and one of its descendants cannot both occupy the same
        // index stage. Different conflict stages may legitimately describe a
        // directory/file conflict, so check each stage independently.
        for (slash, _) in path.match_indices('/') {
            if index
                .get(&path[..slash])
                .is_some_and(|entries| entries.iter().any(|entry| entry.0 == stage))
            {
                return Err(Error::Integrity);
            }
        }
        let entries = index.entry(path).or_default();
        if stage == 0 && !entries.is_empty()
            || stage > 0 && entries.iter().any(|entry| entry.0 == 0)
        {
            return Err(Error::Integrity);
        }
        entries.push((
            stage,
            Descriptor {
                oid: oid.to_string(),
                mode,
            },
        ));
        if index.len() > limits.max_paths {
            return Err(Error::SizeLimit);
        }
    }
    while offset < end {
        let header = bytes
            .get(offset..offset + 8)
            .filter(|_| offset + 8 <= end)
            .ok_or(Error::Integrity)?;
        if !matches!(&header[..4], b"TREE" | b"REUC") {
            return Err(Error::Unsupported("Unsupported Git index extension".into()));
        }
        let length = u32::from_be_bytes(header[4..].try_into().unwrap()) as usize;
        offset = offset
            .checked_add(8)
            .and_then(|n| n.checked_add(length))
            .filter(|n| *n <= end)
            .ok_or(Error::Integrity)?;
    }
    Ok(index)
}
