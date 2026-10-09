use super::*;
fn blob(repo: &Repository, id: git2::Oid) -> ScmResult<Vec<u8>> {
    let (bytes, kind) = repo.odb().map_err(git)?.read_header(id).map_err(git)?;
    if kind != git2::ObjectType::Blob || bytes > MAX_OUTPUT {
        return Err(ScmError::OutputLimit);
    }
    let blob = repo.find_blob(id).map_err(git)?;
    if blob.size() != bytes {
        return Err(ScmError::Changed);
    }
    Ok(blob.content().to_vec())
}
pub(super) fn read(
    reader: &NativeGitRead,
    repository: &GitRepository,
    token: &str,
    path: &str,
    layer: ScmLayer,
) -> ScmResult<ScmDiff> {
    valid_path(path)?;
    let before_status = reader.status(repository)?;
    if token.len() != 64 || before_status.state_token != token {
        return Err(ScmError::Changed);
    }
    let entry = before_status
        .entries
        .iter()
        .find(|e| e.path == path)
        .ok_or_else(unsupported)?;
    if entry.conflicted {
        return Err(ScmError::Invalid(
            "Resolve the index conflict before opening a two-sided diff".into(),
        ));
    }
    let old_path = entry.old_path.as_deref().unwrap_or(path);
    let renamed = entry.old_path.is_some() && matches!(layer, ScmLayer::Staged);
    let repo = metadata::repository(repository)?;
    let index = repo.index().map_err(git)?;
    let index_entry = index.get_path(Path::new(path), 0);
    let before = match layer {
        ScmLayer::Staged => match repo.head().and_then(|h| h.peel_to_tree()) {
            Ok(tree) => match tree.get_path(Path::new(old_path)) {
                Ok(value) => Some(blob(&repo, value.id())?),
                Err(e) if e.code() == ErrorCode::NotFound => None,
                Err(e) => return Err(git(e)),
            },
            Err(e) if matches!(e.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => None,
            Err(e) => return Err(git(e)),
        },
        ScmLayer::Working => index_entry
            .as_ref()
            .map(|e| blob(&repo, e.id))
            .transpose()?,
    };
    let after = match layer {
        ScmLayer::Staged => index_entry
            .as_ref()
            .map(|e| blob(&repo, e.id))
            .transpose()?,
        ScmLayer::Working => working_bytes(repository, path, MAX_FILE)?,
    };
    let binary = before
        .iter()
        .chain(after.iter())
        .any(|v| v.contains(&0) || std::str::from_utf8(v).is_err());
    // Bound both exact sides before the one-path native patch. The pinned
    // library has only its built-in CRLF/ident filters; selected custom filters
    // were refused by status preflight. No custom callbacks, external drivers,
    // textconv, hooks, transport or index-update option are installed here.
    if before
        .iter()
        .chain(after.iter())
        .any(|v| v.len() > MAX_PREVIEW)
    {
        return Err(ScmError::OutputLimit);
    }
    let mut options = git2::DiffOptions::new();
    options
        .update_index(false)
        .ignore_submodules(true)
        .disable_pathspec_match(true)
        .pathspec(path)
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true)
        .max_size(MAX_PREVIEW as i64);
    if renamed {
        options.pathspec(old_path);
    }
    let tree = match repo.head().and_then(|h| h.peel_to_tree()) {
        Ok(tree) => Some(tree),
        Err(e) if matches!(e.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => None,
        Err(e) => return Err(git(e)),
    };
    let mut diff = match layer {
        ScmLayer::Staged => {
            repo.diff_tree_to_index(tree.as_ref(), Some(&index), Some(&mut options))
        }
        ScmLayer::Working => repo.diff_index_to_workdir(Some(&index), Some(&mut options)),
    }
    .map_err(git)?;
    if renamed {
        // Exactly the two already-authorized paths, exact OID matching only;
        // never a repository-wide similarity scan or external diff driver.
        if diff.deltas().len() != 2
            || diff.deltas().any(|delta| {
                [delta.old_file(), delta.new_file()]
                    .iter()
                    .filter_map(|file| file.path_bytes())
                    .any(|p| p != path.as_bytes() && p != old_path.as_bytes())
            })
        {
            return Err(ScmError::Changed);
        }
        let mut find = git2::DiffFindOptions::new();
        find.renames(true)
            .exact_match_only(true)
            .rename_threshold(100)
            .rename_limit(1);
        diff.find_similar(Some(&mut find)).map_err(git)?;
        if diff.deltas().len() != 1
            || diff.deltas().any(|delta| {
                delta.status() != git2::Delta::Renamed
                    || delta.old_file().path_bytes() != Some(old_path.as_bytes())
                    || delta.new_file().path_bytes() != Some(path.as_bytes())
                    || delta.old_file().id() != delta.new_file().id()
            })
        {
            return Err(ScmError::Changed);
        }
    } else if diff.deltas().len() > 1
        || diff.deltas().any(|delta| {
            [delta.old_file(), delta.new_file()]
                .iter()
                .filter_map(|file| file.path_bytes())
                .any(|p| p != path.as_bytes())
        })
    {
        return Err(unsupported());
    }
    let mut patch = Vec::new();
    let mut overflow = false;
    let printed = diff.print(git2::DiffFormat::Patch, |_, _, line| {
        let prefix = matches!(line.origin(), '+' | '-' | ' ');
        let Some(size) = patch
            .len()
            .checked_add(line.content().len())
            .and_then(|n| n.checked_add(usize::from(prefix)))
        else {
            overflow = true;
            return false;
        };
        if size > MAX_OUTPUT {
            overflow = true;
            return false;
        }
        if prefix {
            patch.push(line.origin() as u8);
        }
        patch.extend_from_slice(line.content());
        true
    });
    if overflow {
        return Err(ScmError::OutputLimit);
    }
    printed.map_err(git)?;
    if reader.status(repository)?.state_token != token {
        return Err(ScmError::Changed);
    }
    let truncated = patch.len() > MAX_PREVIEW;
    Ok(ScmDiff {
        state_token: token.into(),
        path: path.into(),
        layer,
        patch: bounded_text(&patch, MAX_PREVIEW),
        before: before.and_then(|v| (!binary).then(|| bounded_text(&v, MAX_PREVIEW))),
        after: after.and_then(|v| (!binary).then(|| bounded_text(&v, MAX_PREVIEW))),
        binary,
        truncated,
    })
}
