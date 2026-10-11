use super::*;
pub(super) struct Snapshot {
    pub token: String,
    pub roots: BTreeSet<Oid>,
    pub decorations: BTreeMap<Oid, Vec<String>>,
    pub shallow: BTreeSet<Oid>,
}
fn resolved(reference: &git2::Reference<'_>) -> ScmResult<Oid> {
    reference
        .resolve()
        .map_err(git)?
        .target()
        .ok_or_else(unsupported)
}
pub(super) fn snapshot(
    repo: &Repository,
    repository: &GitRepository,
    b: &mut Budget,
) -> ScmResult<Snapshot> {
    b.add(0)?;
    b.add(2 * 1024 * 1024)?; // fixed pre-read maximum for both ancestry files
    if read_optional(&repository.common_dir().join("info/grafts"), 1024 * 1024)?.is_some() {
        return Err(unsupported());
    }
    let shallow_bytes =
        read_optional(&repository.common_dir().join("shallow"), 1024 * 1024)?.unwrap_or_default();

    let mut shallow = BTreeSet::new();
    for row in shallow_bytes
        .split(|v| *v == b'\n')
        .filter(|v| !v.is_empty())
    {
        if row.len() != 40
            || !shallow.insert(
                Oid::from_str(std::str::from_utf8(row).map_err(|_| unsupported())?).map_err(git)?,
            )
        {
            return Err(unsupported());
        }
    }
    let mut rows = BTreeMap::new();
    for reference in repo.references().map_err(git)? {
        b.add(0)?;
        if rows.len() >= 20_000 {
            return Err(ScmError::OutputLimit);
        }
        let reference = reference.map_err(git)?;
        let name = string(reference.name_bytes(), 4096)?;
        if name.starts_with("refs/replace/") {
            return Err(unsupported());
        }
        let symbolic = reference
            .symbolic_target_bytes()
            .map(|v| string(v, 4096))
            .transpose()?;
        let target = resolved(&reference)?;
        b.add(name.len() + symbolic.as_ref().map_or(0, String::len) + 64)?;
        if rows.insert(name, (target, symbolic)).is_some() {
            return Err(ScmError::Protocol);
        }
    }
    let head = repo.find_reference("HEAD").map_err(git)?;
    let head_symbolic = head
        .symbolic_target_bytes()
        .map(|v| string(v, 4096))
        .transpose()?;
    let head_id = match head.resolve() {
        Ok(v) => Some(v.target().ok_or_else(unsupported)?),
        Err(e)
            if matches!(e.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound)
                && head_symbolic.is_some() =>
        {
            None
        }
        Err(e) => return Err(git(e)),
    };
    let mut digest = Sha256::new();
    // This is an ephemeral cursor domain, not a persisted schema. Old CLI
    // offsets cannot accidentally select a page in this native graph order.
    digest.update(b"CodeSwitchOS/native-history/topological-time-oid/v1\0");
    digest_part(&mut digest, repository.id().as_bytes());
    digest_part(&mut digest, &shallow_bytes);
    digest_part(
        &mut digest,
        head_symbolic.as_deref().unwrap_or("").as_bytes(),
    );
    digest_part(
        &mut digest,
        head_id
            .map(|v| v.to_string())
            .unwrap_or_default()
            .as_bytes(),
    );
    let mut roots = BTreeSet::new();
    let mut decorations: BTreeMap<Oid, Vec<String>> = BTreeMap::new();
    for (name, (target, symbolic)) in &rows {
        digest_part(&mut digest, name.as_bytes());
        digest_part(&mut digest, target.as_bytes());
        digest_part(&mut digest, symbolic.as_deref().unwrap_or("").as_bytes());
        let id = commit_target(repo, *target, b)?;
        roots.insert(id);
        let label = if head_symbolic.as_deref() == Some(name.as_str()) && head_id == Some(*target) {
            format!(
                "HEAD -> {}",
                name.strip_prefix("refs/heads/").unwrap_or(name)
            )
        } else if let Some(name) = name.strip_prefix("refs/tags/") {
            format!("tag: {name}")
        } else {
            name.strip_prefix("refs/heads/")
                .or_else(|| name.strip_prefix("refs/remotes/"))
                .unwrap_or(name)
                .to_owned()
        };
        decorations.entry(id).or_default().push(label);
    }
    if let Some(id) = head_id {
        let id = commit_target(repo, id, b)?;
        roots.insert(id);
        if head_symbolic.is_none() {
            decorations.entry(id).or_default().push("HEAD".into());
        }
    }
    for names in decorations.values_mut() {
        names.sort();
        names.dedup();
    }
    b.add(0)?;
    Ok(Snapshot {
        token: hex::encode(digest.finalize()),
        roots,
        decorations,
        shallow,
    })
}
