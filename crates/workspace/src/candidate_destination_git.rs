//! Original checkout metadata only; never opens an object database or interprets
//! Git config/includes, hooks, filters or executable helpers.
use super::*;
#[derive(PartialEq, Eq, Serialize)]
pub(super) struct GitFacts {
    pub head: Option<String>,
    pub index_hash: Option<String>,
    pub index: BTreeMap<String, Vec<CandidateDestinationIndexEntry>>,
}
fn unsupported() -> Error {
    Error::Unsupported("Original checkout uses unsupported Git metadata".into())
}
fn oid(bytes: &[u8]) -> Result<String> {
    if bytes.len() != 40
        || !bytes
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
        || bytes.iter().all(|b| *b == b'0')
    {
        return Err(Error::Integrity);
    }
    String::from_utf8(bytes.to_vec()).map_err(|_| Error::Integrity)
}
fn line_oid(bytes: &[u8]) -> Result<String> {
    oid(bytes.strip_suffix(b"\n").unwrap_or(bytes))
}
fn reference(bytes: &[u8]) -> Result<String> {
    if bytes.len() > 4096 {
        return Err(Error::SizeLimit);
    }
    let r = std::str::from_utf8(bytes).map_err(|_| Error::Integrity)?;
    if !r.starts_with("refs/heads/") || !git2::Reference::is_valid_name(r) {
        return Err(unsupported());
    }
    safe_fs::relative(Path::new(r))?;
    Ok(r.into())
}
pub(super) fn observe(root: &Root, control: &Control, trace: &mut Trace) -> Result<GitFacts> {
    for p in [
        ".git/commondir",
        ".git/gitdir",
        ".git/shallow",
        ".git/config.worktree",
        ".git/info/grafts",
    ] {
        if metadata(root, p, 64 * 1024, control, trace)?.is_some() {
            return Err(unsupported());
        }
    }
    let config =
        metadata(root, ".git/config", 64 * 1024, control, trace)?.ok_or(Error::Integrity)?;
    validate_config(&config)?;
    let head = metadata(root, ".git/HEAD", 8192, control, trace)?.ok_or(Error::Integrity)?;
    let packed = metadata(root, ".git/packed-refs", 8 * 1024 * 1024, control, trace)?;
    let refs = packed
        .as_ref()
        .map(|p| packed_refs(p, control))
        .transpose()?
        .unwrap_or_default();
    let head = if let Some(r) = head.strip_prefix(b"ref: ") {
        let r = reference(r.strip_suffix(b"\n").unwrap_or(r))?;
        match metadata(root, &format!(".git/{r}"), 1024, control, trace)? {
            Some(v) => Some(line_oid(&v)?),
            None => refs.get(&r).cloned(),
        }
    } else {
        Some(line_oid(&head)?)
    };
    let bytes = metadata(root, ".git/index", INDEX_BYTES as u64, control, trace)?;
    let index = bytes
        .as_ref()
        .map(|b| index(b, control))
        .transpose()?
        .unwrap_or_default();
    Ok(GitFacts {
        head,
        index_hash: bytes.map(|b| hex::encode(Sha256::digest(b))),
        index,
    })
}
fn validate_config(bytes: &[u8]) -> Result<()> {
    let text = std::str::from_utf8(bytes).map_err(|_| unsupported())?;
    let mut section = String::new();
    for raw in text.lines() {
        let s = raw.trim();
        if s.is_empty() || s.starts_with(['#', ';']) {
            continue;
        }
        if s.contains('\\') {
            return Err(unsupported());
        }
        if s.starts_with('[') {
            if !s.ends_with(']') {
                return Err(unsupported());
            }
            section = s[1..s.len() - 1]
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if matches!(section.as_str(), "include" | "includeif" | "extensions")
                || section.starts_with("include.")
                || section.starts_with("includeif.")
            {
                return Err(unsupported());
            }
        } else if section == "core" {
            let (key, value) = s.split_once('=').ok_or_else(unsupported)?;
            let key = key.trim().to_ascii_lowercase();
            let value = value.trim();
            if matches!(key.as_str(), "worktree" | "alternaterefscommand")
                || key == "bare" && !value.eq_ignore_ascii_case("false")
                || key == "repositoryformatversion" && value != "0"
            {
                return Err(unsupported());
            }
        }
    }
    Ok(())
}
fn packed_refs(bytes: &[u8], control: &Control) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    let mut path_bytes = 0usize;
    for line in bytes.split(|b| *b == b'\n') {
        control.check("packedRef")?;
        if line.is_empty() || line.starts_with(b"#") {
            continue;
        }
        if let Some(peeled) = line.strip_prefix(b"^") {
            oid(peeled)?;
            continue;
        }
        if line.len() > 4096 + 41 {
            return Err(Error::SizeLimit);
        }
        let (id, r) = line.split_at_checked(40).ok_or(Error::Integrity)?;
        let r = r.strip_prefix(b" ").ok_or(Error::Integrity)?;
        let r = std::str::from_utf8(r).map_err(|_| Error::Integrity)?;
        if !r.starts_with("refs/") || !git2::Reference::is_valid_name(r) {
            return Err(unsupported());
        }
        safe_fs::relative(Path::new(r))?;
        path_bytes = path_bytes.checked_add(r.len()).ok_or(Error::SizeLimit)?;
        if out.len() >= MAX_PATHS || path_bytes > PATH_BYTES {
            return Err(Error::SizeLimit);
        }
        if out.insert(r.into(), oid(id)?).is_some() {
            return Err(Error::Integrity);
        }
    }
    Ok(out)
}
pub(super) fn index(
    bytes: &[u8],
    control: &Control,
) -> Result<BTreeMap<String, Vec<CandidateDestinationIndexEntry>>> {
    if bytes.len() < 32 || bytes.len() > INDEX_BYTES || &bytes[..4] != b"DIRC" {
        return Err(Error::Integrity);
    }
    let version = u32::from_be_bytes(bytes[4..8].try_into().unwrap());
    if !matches!(version, 2 | 3) {
        return Err(unsupported());
    }
    let count = u32::from_be_bytes(bytes[8..12].try_into().unwrap()) as usize;
    if count > MAX_PATHS * 3 {
        return Err(Error::SizeLimit);
    }
    let end = bytes.len() - 20;
    if sha1::Sha1::digest(&bytes[..end]).as_slice() != &bytes[end..] {
        return Err(Error::Integrity);
    }
    let mut index: BTreeMap<String, Vec<CandidateDestinationIndexEntry>> = BTreeMap::new();
    let mut offset = 12usize;
    let mut previous = None;
    let mut path_bytes = 0usize;
    for _ in 0..count {
        control.check("indexEntry")?;
        let start = offset;
        let fixed = bytes
            .get(offset..offset.checked_add(62).ok_or(Error::SizeLimit)?)
            .filter(|_| offset + 62 <= end)
            .ok_or(Error::Integrity)?;
        let mode = u32::from_be_bytes(fixed[24..28].try_into().unwrap());
        // Never label symlinks/gitlinks/sparse directories as regular-file data.
        if !matches!(mode, 0o100644 | 0o100755) {
            return Err(unsupported());
        }
        let object = hex::encode(&fixed[40..60]);
        oid(object.as_bytes())?;
        let flags = u16::from_be_bytes(fixed[60..62].try_into().unwrap());
        let stage = ((flags >> 12) & 3) as u8;
        offset += 62;
        if flags & 0x4000 != 0 {
            if version != 3
                || bytes.get(offset..offset + 2).filter(|_| offset + 2 <= end) != Some(&[0, 0][..])
            {
                return Err(unsupported());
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
        path_bytes = path_bytes.checked_add(path.len()).ok_or(Error::SizeLimit)?;
        if path_bytes > PATH_BYTES {
            return Err(Error::SizeLimit);
        }
        let order = (path.clone(), stage);
        if previous.as_ref().is_some_and(|p| p >= &order) {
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
        for (slash, _) in path.match_indices('/') {
            if index
                .get(&path[..slash])
                .is_some_and(|v| v.iter().any(|e| e.stage == stage))
            {
                return Err(Error::Integrity);
            }
        }
        let entries = index.entry(path).or_default();
        if stage == 0 && !entries.is_empty() || stage != 0 && entries.iter().any(|e| e.stage == 0) {
            return Err(Error::Integrity);
        }
        entries.push(CandidateDestinationIndexEntry {
            stage,
            git_object_id: object,
            executable: mode == 0o100755,
            assume_valid: flags & 0x8000 != 0,
        });
        if index.len() > MAX_PATHS {
            return Err(Error::SizeLimit);
        }
    }
    while offset < end {
        control.check("indexExtension")?;
        let h = bytes
            .get(offset..offset + 8)
            .filter(|_| offset + 8 <= end)
            .ok_or(Error::Integrity)?;
        if !matches!(&h[..4], b"TREE" | b"REUC") {
            return Err(unsupported());
        }
        let n = u32::from_be_bytes(h[4..8].try_into().unwrap()) as usize;
        offset = offset
            .checked_add(8)
            .and_then(|v| v.checked_add(n))
            .filter(|v| *v <= end)
            .ok_or(Error::Integrity)?;
    }
    Ok(index)
}
