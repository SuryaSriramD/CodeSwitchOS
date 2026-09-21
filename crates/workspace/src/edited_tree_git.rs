//! Narrow config-free Git readers. Unsupported index/ref features fail closed.
use super::*;

pub(super) fn validate_metadata(
    root: &Root,
    files: &BTreeMap<String, FileFingerprint>,
    cancellation: Option<&crate::VolumeCancellation>,
) -> Result<()> {
    for name in files.keys() {
        check_cancellation(cancellation)?;
        if name.ends_with(".lock") {
            return Err(Error::SourceChanged);
        }
        if matches!(
            name.as_str(),
            "commondir"
                | "gitdir"
                | "packed-refs"
                | "shallow"
                | "config.worktree"
                | "info/grafts"
                | "objects/info/alternates"
                | "objects/info/http-alternates"
        ) || name.starts_with("worktrees/")
            || name.starts_with("modules/")
            || name.starts_with("reftable/")
            || (name.starts_with("refs/") && !name.starts_with("refs/heads/"))
            || name.starts_with("sharedindex.")
        {
            return Err(Error::Unsupported(
                "Git metadata redirects or unsupported reference storage".into(),
            ));
        }
        if name.starts_with("refs/heads/") {
            if !git2::Reference::is_valid_name(name) {
                return Err(Error::Integrity);
            }
            let bytes = root.read(name, 1024)?.ok_or(Error::SourceChanged)?.0;
            oid_line(&bytes)?;
        }
    }
    check_cancellation(cancellation)?;
    let config = root.read("config", 64 * 1024)?.ok_or(Error::Integrity)?.0;
    let config = std::str::from_utf8(&config).map_err(|_| Error::Integrity)?;
    let mut section = String::new();
    for line in config.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        // Escaped/continued section spelling is deliberately unsupported instead
        // of attempting Git's configuration include/expansion semantics.
        if line.contains('\\') {
            return Err(Error::Unsupported("Escaped Git configuration".into()));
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
                    "Git configuration redirection or extension".into(),
                ));
            }
        } else if section == "core" {
            let (key, value) = line
                .split_once('=')
                .ok_or_else(|| Error::Unsupported("Implicit Git core configuration".into()))?;
            let key = key.trim().to_ascii_lowercase();
            let value = value.trim();
            if matches!(key.as_str(), "worktree" | "alternaterefscommand")
                || (key == "bare" && !value.eq_ignore_ascii_case("false"))
                || (key == "repositoryformatversion" && value != "0")
            {
                return Err(Error::Unsupported(
                    "Git configuration redirection or object format".into(),
                ));
            }
        }
    }
    Ok(())
}

pub(super) fn read_head(
    root: &Root,
    odb: &git2::Odb<'_>,
    limits: EditedTreeLimits,
    cancellation: Option<&crate::VolumeCancellation>,
) -> Result<(HeadObservation, BTreeMap<String, FileFingerprint>)> {
    check_cancellation(cancellation)?;
    let bytes = root.read("HEAD", 1024)?.ok_or(Error::Integrity)?.0;
    let (symbolic_ref, commit) = if let Some(reference) = bytes.strip_prefix(b"ref: ") {
        let reference = std::str::from_utf8(reference.strip_suffix(b"\n").unwrap_or(reference))
            .map_err(|_| Error::Integrity)?;
        safe_fs::relative(Path::new(reference))?;
        if !reference.starts_with("refs/heads/") || !git2::Reference::is_valid_name(reference) {
            return Err(Error::Unsupported(
                "HEAD must name an owned local branch".into(),
            ));
        }
        (
            Some(reference.into()),
            root.read(reference, 1024)?
                .map(|(bytes, _)| oid_line(&bytes))
                .transpose()?,
        )
    } else {
        (None, Some(oid_line(&bytes)?))
    };
    let mut files = BTreeMap::new();
    let tree = if let Some(commit) = commit {
        let bytes = read_object(odb, commit, ObjectType::Commit, 1024 * 1024, cancellation)?;
        let line = bytes
            .split(|b| *b == b'\n')
            .next()
            .ok_or(Error::Integrity)?;
        let tree = oid_line(line.strip_prefix(b"tree ").ok_or(Error::Integrity)?)?;
        let mut total = 0;
        let mut objects = 0;
        walk_tree(
            odb,
            tree,
            "",
            limits,
            &mut files,
            &mut total,
            &mut objects,
            cancellation,
        )?;
        Some(tree.to_string())
    } else {
        None
    };
    Ok((
        HeadObservation {
            symbolic_ref,
            commit: commit.map(|id| id.to_string()),
            tree,
        },
        files,
    ))
}

fn read_object(
    odb: &git2::Odb<'_>,
    oid: git2::Oid,
    kind: ObjectType,
    limit: u64,
    cancellation: Option<&crate::VolumeCancellation>,
) -> Result<Vec<u8>> {
    check_cancellation(cancellation)?;
    let (size, observed_kind) = odb.read_header(oid)?;
    if observed_kind != kind {
        return Err(Error::Integrity);
    }
    if size as u64 > limit {
        return Err(Error::SizeLimit);
    }
    check_cancellation(cancellation)?;
    let object = odb.read(oid)?;
    check_cancellation(cancellation)?;
    if object.kind() != kind
        || object.len() != size
        || git2::Oid::hash_object(kind, object.data())? != oid
    {
        return Err(Error::Integrity);
    }
    Ok(object.data().to_vec())
}
#[allow(clippy::too_many_arguments)]
fn walk_tree(
    odb: &git2::Odb<'_>,
    oid: git2::Oid,
    prefix: &str,
    limits: EditedTreeLimits,
    files: &mut BTreeMap<String, FileFingerprint>,
    total: &mut u64,
    objects: &mut usize,
    cancellation: Option<&crate::VolumeCancellation>,
) -> Result<()> {
    check_cancellation(cancellation)?;
    *objects = objects.checked_add(1).ok_or(Error::SizeLimit)?;
    if prefix.split('/').count() > 128
        || *objects > limits.max_files.saturating_mul(8).saturating_add(1024)
    {
        return Err(Error::SizeLimit);
    }
    let bytes = read_object(odb, oid, ObjectType::Tree, 16 * 1024 * 1024, cancellation)?;
    let mut offset = 0;
    let mut names = BTreeSet::new();
    while offset < bytes.len() {
        check_cancellation(cancellation)?;
        let nul = bytes[offset..]
            .iter()
            .position(|b| *b == 0)
            .ok_or(Error::Integrity)?
            + offset;
        let header = std::str::from_utf8(&bytes[offset..nul]).map_err(|_| Error::Integrity)?;
        let (mode, name) = header.split_once(' ').ok_or(Error::Integrity)?;
        if name.contains('/') || !names.insert(name.to_owned()) {
            return Err(Error::Integrity);
        }
        let path = safe_fs::relative(Path::new(&format!("{prefix}{name}")))?;
        offset = nul.checked_add(21).ok_or(Error::SizeLimit)?;
        let id = git2::Oid::from_bytes(bytes.get(nul + 1..offset).ok_or(Error::Integrity)?)?;
        match mode {
            "40000" => walk_tree(
                odb,
                id,
                &format!("{path}/"),
                limits,
                files,
                total,
                objects,
                cancellation,
            )?,
            "100644" | "100755" => {
                let file = blob(odb, id, mode == "100755", limits, total, cancellation)?;
                if files.len() >= limits.max_files || files.insert(path, file).is_some() {
                    return Err(Error::SizeLimit);
                }
            }
            _ => {
                return Err(Error::Unsupported(
                    "Symlink, submodule or special Git tree entry".into(),
                ))
            }
        }
    }
    Ok(())
}
fn blob(
    odb: &git2::Odb<'_>,
    oid: git2::Oid,
    executable: bool,
    limits: EditedTreeLimits,
    total: &mut u64,
    cancellation: Option<&crate::VolumeCancellation>,
) -> Result<FileFingerprint> {
    let bytes = read_object(
        odb,
        oid,
        ObjectType::Blob,
        limits.max_file_bytes,
        cancellation,
    )?;
    *total = total
        .checked_add(bytes.len() as u64)
        .ok_or(Error::SizeLimit)?;
    if *total > limits.max_total_bytes {
        return Err(Error::SizeLimit);
    }
    FileFingerprint::new(&bytes, executable)
}
fn oid_line(bytes: &[u8]) -> Result<git2::Oid> {
    let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    if bytes.len() != 40
        || !bytes
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
    {
        return Err(Error::Integrity);
    }
    let oid = git2::Oid::from_str(std::str::from_utf8(bytes).map_err(|_| Error::Integrity)?)?;
    if oid.is_zero() {
        return Err(Error::Integrity);
    }
    Ok(oid)
}

pub(super) fn read_index(
    bytes: &[u8],
    odb: &git2::Odb<'_>,
    limits: EditedTreeLimits,
    cancellation: Option<&crate::VolumeCancellation>,
) -> Result<BTreeMap<String, Vec<GitIndexEntry>>> {
    check_cancellation(cancellation)?;
    if bytes.len() < 32 || bytes.len() as u64 > limits.max_index_bytes || &bytes[..4] != b"DIRC" {
        return Err(Error::Integrity);
    }
    let version = u32::from_be_bytes(bytes[4..8].try_into().unwrap());
    if !matches!(version, 2 | 3) {
        return Err(Error::Unsupported(
            "Only Git index versions 2 and 3 are observed".into(),
        ));
    }
    let count = u32::from_be_bytes(bytes[8..12].try_into().unwrap()) as usize;
    if count > limits.max_files.saturating_mul(3) {
        return Err(Error::SizeLimit);
    }
    let end = bytes.len() - 20;
    if sha1::Sha1::digest(&bytes[..end]).as_slice() != &bytes[end..] {
        return Err(Error::Integrity);
    }
    let mut offset = 12usize;
    let mut previous = None;
    let mut index = BTreeMap::<String, Vec<GitIndexEntry>>::new();
    let mut total = 0;
    for _ in 0..count {
        check_cancellation(cancellation)?;
        let start = offset;
        let fixed = bytes
            .get(offset..offset.checked_add(62).ok_or(Error::SizeLimit)?)
            .filter(|_| offset + 62 <= end)
            .ok_or(Error::Integrity)?;
        let mode = u32::from_be_bytes(fixed[24..28].try_into().unwrap());
        if !matches!(mode, 0o100644 | 0o100755) {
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
                .is_some_and(|entries| entries.iter().any(|entry| entry.stage == stage))
            {
                return Err(Error::Integrity);
            }
        }
        let entries = index.entry(path).or_default();
        if stage == 0 && !entries.is_empty()
            || stage > 0 && entries.iter().any(|entry| entry.stage == 0)
        {
            return Err(Error::Integrity);
        }
        entries.push(GitIndexEntry {
            stage,
            assume_valid: flags & 0x8000 != 0,
            file: blob(odb, oid, mode == 0o100755, limits, &mut total, cancellation)?,
        });
        if index.len() > limits.max_files {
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
