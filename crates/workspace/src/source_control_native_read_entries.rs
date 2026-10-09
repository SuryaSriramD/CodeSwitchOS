//! Exact index-stage and exact-object status interpretation. No similarity
//! traversal, conflict resolution, index update, or subprocess is performed.
use super::*;
use std::collections::BTreeMap;

pub(super) fn conflicts(
    repo: &Repository,
    deadline: Instant,
) -> ScmResult<BTreeMap<String, (&'static str, &'static str)>> {
    let index = repo.index().map_err(git)?;
    if index.len() > MAX_FILES {
        return Err(ScmError::OutputLimit);
    }
    let mut paths = BTreeMap::<String, u8>::new();
    for entry in index.iter() {
        check_deadline(deadline)?;
        let path = text(&entry.path)?;
        valid_path(&path)?;
        // Public Git index stage encoding, also used by git2's get_path(stage).
        let stage = ((entry.flags >> 12) & 3) as u8;
        let bit = 1 << stage;
        let held = paths.entry(path).or_default();
        if *held & bit != 0 {
            return Err(unsupported());
        }
        *held |= bit;
    }
    let mut result = BTreeMap::new();
    for (path, stages) in paths {
        if stages == 1 {
            continue;
        }
        if stages & 1 != 0 {
            return Err(unsupported());
        }
        let codes = match stages >> 1 {
            1 => ("D", "D"), // ancestor only: both deleted
            2 => ("A", "U"), // ours only: added by us
            3 => ("U", "D"), // ancestor + ours: deleted by them
            4 => ("U", "A"), // theirs only: added by them
            5 => ("D", "U"), // ancestor + theirs: deleted by us
            6 => ("A", "A"), // ours + theirs: both added
            7 => ("U", "U"), // all stages: both modified
            _ => return Err(unsupported()),
        };
        result.insert(path, codes);
    }
    Ok(result)
}

pub(super) fn exact_renames(
    repo: &Repository,
    files: &mut Vec<ScmFileEntry>,
    deadline: Instant,
) -> ScmResult<()> {
    if !files.iter().any(|entry| entry.index_status == "A")
        || !files
            .iter()
            .any(|entry| entry.index_status == "D" && !entry.conflicted)
    {
        return Ok(());
    }
    let index = repo.index().map_err(git)?;
    let tree = repo
        .head()
        .and_then(|head| head.peel_to_tree())
        .map_err(git)?;
    let mut added = BTreeMap::<(git2::Oid, u32), Vec<usize>>::new();
    let mut deleted = BTreeMap::<(git2::Oid, u32), Vec<usize>>::new();
    for (position, entry) in files.iter().enumerate() {
        check_deadline(deadline)?;
        if entry.conflicted {
            continue;
        }
        if entry.index_status == "A" {
            let value = index
                .get_path(Path::new(&entry.path), 0)
                .ok_or(ScmError::Changed)?;
            if !matches!(value.mode, 0o100644 | 0o100755) {
                continue;
            }
            added
                .entry((value.id, value.mode))
                .or_default()
                .push(position);
        } else if entry.index_status == "D" && entry.worktree_status == "." {
            let value = tree.get_path(Path::new(&entry.path)).map_err(git)?;
            if value.kind() != Some(git2::ObjectType::Blob) {
                return Err(unsupported());
            }
            if !matches!(value.filemode(), 0o100644 | 0o100755) {
                continue;
            }
            deleted
                .entry((value.id(), value.filemode() as u32))
                .or_default()
                .push(position);
        }
    }
    let mut removed = BTreeSet::new();
    for (identity, adds) in added {
        check_deadline(deadline)?;
        let Some(deletes) = deleted.get(&identity) else {
            continue;
        };
        // Equal content cannot choose between several possible source/target
        // paths. Those entries truthfully remain independent additions/deletes.
        if adds.len() != 1 || deletes.len() != 1 {
            continue;
        }
        let old = files[deletes[0]].path.clone();
        files[adds[0]].index_status = "R".into();
        files[adds[0]].old_path = Some(old);
        removed.insert(deletes[0]);
    }
    let mut position = 0usize;
    files.retain(|_| {
        let keep = !removed.contains(&position);
        position += 1;
        keep
    });
    Ok(())
}
