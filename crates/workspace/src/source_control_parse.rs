use super::*;

pub(super) fn status(bytes: &[u8]) -> ScmResult<ScmStatus> {
    let text = std::str::from_utf8(bytes).map_err(|_| ScmError::Protocol)?;
    let mut parts = text.split('\0').filter(|part| !part.is_empty());
    let mut status = ScmStatus {
        root_path: String::new(),
        branch: None,
        head: None,
        state_token: String::new(),
        entries: Vec::new(),
        branches: Vec::new(),
        remotes: Vec::new(),
        upstream: None,
        ahead: 0,
        behind: 0,
        working_copies: Vec::new(),
    };
    while let Some(record) = parts.next() {
        if let Some(oid) = record.strip_prefix("# branch.oid ") {
            if oid != "(initial)" {
                status.head = Some(oid.into());
            }
            continue;
        }
        if let Some(branch) = record.strip_prefix("# branch.head ") {
            if branch != "(detached)" {
                status.branch = Some(branch.into());
            }
            continue;
        }
        if let Some(upstream) = record.strip_prefix("# branch.upstream ") {
            status.upstream = Some(upstream.into());
            continue;
        }
        if let Some(distance) = record.strip_prefix("# branch.ab ") {
            let (ahead, behind) = distance.split_once(' ').ok_or(ScmError::Protocol)?;
            status.ahead = ahead
                .strip_prefix('+')
                .ok_or(ScmError::Protocol)?
                .parse()
                .map_err(|_| ScmError::Protocol)?;
            status.behind = behind
                .strip_prefix('-')
                .ok_or(ScmError::Protocol)?
                .parse()
                .map_err(|_| ScmError::Protocol)?;
            continue;
        }
        if record.starts_with("# ") {
            continue;
        }
        let (xy, path, old_path, conflicted) = match record.as_bytes().first() {
            Some(b'?') => (
                "??",
                record.strip_prefix("? ").ok_or(ScmError::Protocol)?,
                None,
                false,
            ),
            Some(b'1') => {
                let fields = record.splitn(9, ' ').collect::<Vec<_>>();
                if fields.len() != 9 {
                    return Err(ScmError::Protocol);
                }
                (fields[1], fields[8], None, false)
            }
            Some(b'2') => {
                let fields = record.splitn(10, ' ').collect::<Vec<_>>();
                if fields.len() != 10 {
                    return Err(ScmError::Protocol);
                }
                (
                    fields[1],
                    fields[9],
                    Some(parts.next().ok_or(ScmError::Protocol)?),
                    false,
                )
            }
            Some(b'u') => {
                let fields = record.splitn(11, ' ').collect::<Vec<_>>();
                if fields.len() != 11 {
                    return Err(ScmError::Protocol);
                }
                (fields[1], fields[10], None, true)
            }
            _ => return Err(ScmError::Protocol),
        };
        valid_path(path)?;
        if let Some(old) = old_path {
            valid_path(old)?;
        }
        if xy.len() != 2 || !xy.bytes().all(|byte| b".MADRCUT?!".contains(&byte)) {
            return Err(ScmError::Protocol);
        }
        status.entries.push(ScmFileEntry {
            path: path.into(),
            old_path: old_path.map(str::to_owned),
            index_status: xy[..1].into(),
            worktree_status: xy[1..].into(),
            conflicted,
        });
        if status.entries.len() > MAX_FILES {
            return Err(ScmError::OutputLimit);
        }
    }
    Ok(status)
}

pub(super) fn branches(bytes: &[u8]) -> ScmResult<Vec<ScmBranch>> {
    let text = std::str::from_utf8(bytes).map_err(|_| ScmError::Protocol)?;
    text.lines()
        .map(|record| {
            let (name, marker) = record.split_once('\0').ok_or(ScmError::Protocol)?;
            if name.is_empty() || has_control(name.as_bytes()) || !matches!(marker, "*" | " ") {
                return Err(ScmError::Protocol);
            }
            Ok(ScmBranch {
                name: name.into(),
                current: marker == "*",
            })
        })
        .collect()
}

pub(super) fn worktrees(bytes: &[u8]) -> ScmResult<Vec<(String, bool, bool)>> {
    let text = std::str::from_utf8(bytes).map_err(|_| ScmError::Protocol)?;
    let mut result = Vec::new();
    let mut path = None;
    let mut locked = false;
    let mut bare = false;
    for record in text.split('\0') {
        if record.is_empty() {
            if let Some(path) = path.take() {
                result.push((path, locked, bare));
            }
            locked = false;
            bare = false;
        } else if let Some(value) = record.strip_prefix("worktree ") {
            if path.is_some() || has_control(value.as_bytes()) || !Path::new(value).is_absolute() {
                return Err(ScmError::Protocol);
            }
            path = Some(value.into());
        } else if record == "locked" || record.starts_with("locked ") {
            locked = true;
        } else if record == "bare" {
            bare = true;
        }
    }
    if let Some(path) = path {
        result.push((path, locked, bare));
    }
    if result.len() > 128 {
        return Err(ScmError::OutputLimit);
    }
    Ok(result)
}
