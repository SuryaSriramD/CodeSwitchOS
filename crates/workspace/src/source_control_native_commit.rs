//! Immutable, hash-verified commit/tree/blob reads. No index, workdir, filters,
//! repository diff callbacks, process launch or network transport is involved.
use super::*;
use git2::{ObjectType, Oid};
use std::collections::BTreeMap;
const BYTES: usize = 32 * 1024 * 1024;
struct Budget {
    bytes: usize,
    deadline: Instant,
    entries: usize,
}
impl Budget {
    fn new() -> Self {
        Self {
            bytes: 0,
            deadline: Instant::now() + Duration::from_secs(10),
            entries: 0,
        }
    }
    fn add(&mut self, n: usize) -> ScmResult<()> {
        check_deadline(self.deadline)?;
        self.bytes = self.bytes.checked_add(n).ok_or(ScmError::OutputLimit)?;
        if self.bytes > BYTES {
            return Err(ScmError::OutputLimit);
        }
        Ok(())
    }
}
fn oid(value: &str) -> ScmResult<Oid> {
    if value.len() != 40
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(unsupported());
    }
    Oid::from_str(value).map_err(git)
}
fn object(
    repo: &Repository,
    id: Oid,
    kind: ObjectType,
    cap: usize,
    b: &mut Budget,
) -> ScmResult<Vec<u8>> {
    b.add(0)?;
    let odb = repo.odb().map_err(git)?;
    let (size, actual) = odb.read_header(id).map_err(git)?;
    if actual != kind || size > cap {
        return Err(unsupported());
    }
    // Includes the native read and Rust copy, not undocumented internal heap.
    b.add(size.checked_mul(2).ok_or(ScmError::OutputLimit)?)?;
    let value = odb.read(id).map_err(git)?;
    if value.kind() != kind
        || value.len() != size
        || Oid::hash_object(kind, value.data()).map_err(git)? != id
    {
        return Err(ScmError::Changed);
    }
    b.add(0)?;
    Ok(value.data().to_vec())
}
fn ancestry(
    repo: &Repository,
    repository: &GitRepository,
    b: &mut Budget,
) -> ScmResult<BTreeSet<Oid>> {
    b.add(2 * 1024 * 1024)?;
    if read_optional(&repository.common_dir().join("info/grafts"), 1024 * 1024)?.is_some() {
        return Err(unsupported());
    }
    let raw =
        read_optional(&repository.common_dir().join("shallow"), 1024 * 1024)?.unwrap_or_default();
    let mut shallow = BTreeSet::new();
    for row in raw.split(|v| *v == b'\n').filter(|v| !v.is_empty()) {
        if !shallow.insert(oid(std::str::from_utf8(row).map_err(|_| unsupported())?)?) {
            return Err(unsupported());
        }
    }
    for (count, value) in repo.references().map_err(git)?.enumerate() {
        b.add(0)?;
        if count >= 20_000 {
            return Err(ScmError::OutputLimit);
        }
        let value = value.map_err(git)?;
        b.add(value.name_bytes().len())?;
        if value.name_bytes().starts_with(b"refs/replace/") {
            return Err(unsupported());
        }
    }
    Ok(shallow)
}
fn commit(repo: &Repository, id: Oid, b: &mut Budget) -> ScmResult<(Oid, Vec<Oid>)> {
    let raw = object(repo, id, ObjectType::Commit, 256 * 1024, b)?;
    if raw.contains(&0) {
        return Err(unsupported());
    }
    let end = raw
        .windows(2)
        .position(|w| w == b"\n\n")
        .ok_or_else(unsupported)?;
    let mut lines = raw[..end].split(|v| *v == b'\n');
    let tree = lines
        .next()
        .and_then(|v| v.strip_prefix(b"tree "))
        .ok_or_else(unsupported)?;
    let tree = oid(std::str::from_utf8(tree).map_err(|_| unsupported())?)?;
    let mut parents = Vec::new();
    for line in lines {
        if let Some(parent) = line.strip_prefix(b"parent ") {
            if parents.len() >= 128 {
                return Err(ScmError::OutputLimit);
            }
            parents.push(oid(std::str::from_utf8(parent).map_err(|_| unsupported())?)?);
        }
        if line.starts_with(b"tree ") {
            return Err(unsupported());
        }
    }
    Ok((tree, parents))
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Entry {
    id: Oid,
    mode: u32,
}
type Tree = BTreeMap<String, Entry>;
fn tree(
    repo: &Repository,
    id: Oid,
    prefix: &str,
    depth: usize,
    b: &mut Budget,
    out: &mut Tree,
) -> ScmResult<()> {
    if depth > 128 {
        return Err(ScmError::OutputLimit);
    }
    let raw = object(repo, id, ObjectType::Tree, BYTES / 2, b)?;
    let mut cursor = 0;
    let mut previous = None;
    let mut names = BTreeSet::new();
    while cursor < raw.len() {
        b.add(0)?;
        b.entries += 1;
        if b.entries > MAX_FILES * 2 {
            return Err(ScmError::OutputLimit);
        }
        let space = raw[cursor..]
            .iter()
            .position(|v| *v == b' ')
            .ok_or_else(unsupported)?
            + cursor;
        let mode = match &raw[cursor..space] {
            b"40000" => 0o40000,
            b"100644" => 0o100644,
            b"100755" => 0o100755,
            b"120000" => 0o120000,
            b"160000" => 0o160000,
            _ => return Err(unsupported()),
        };
        let start = space + 1;
        let end = raw[start..]
            .iter()
            .position(|v| *v == 0)
            .ok_or_else(unsupported)?
            + start;
        let name = std::str::from_utf8(&raw[start..end]).map_err(|_| unsupported())?;
        if name.contains('/') || !names.insert(name) {
            return Err(unsupported());
        }
        let path = format!("{prefix}{name}");
        valid_path(&path)?;
        let key = format!("{name}{}", if mode == 0o40000 { "/" } else { "" });
        if previous.as_ref().is_some_and(|v: &String| v >= &key) {
            return Err(unsupported());
        }
        previous = Some(key);
        let id_end = end.checked_add(21).ok_or(ScmError::OutputLimit)?;
        let id = Oid::from_bytes(raw.get(end + 1..id_end).ok_or_else(unsupported)?).map_err(git)?;
        cursor = id_end;
        b.add(path.len())?;
        if mode == 0o40000 {
            tree(repo, id, &format!("{path}/"), depth + 1, b, out)?;
        } else if out.insert(path, Entry { id, mode }).is_some() {
            return Err(unsupported());
        }
    }
    Ok(())
}
struct Detail {
    value: CommitFiles,
    before: Tree,
    after: Tree,
}
fn detail(
    repo: &Repository,
    repository: &GitRepository,
    requested: &str,
    selected: Option<&str>,
    b: &mut Budget,
) -> ScmResult<Detail> {
    let id = oid(requested)?;
    let shallow = ancestry(repo, repository, b)?;
    let (root, parents) = commit(repo, id, b)?;
    if shallow.contains(&id) && !parents.is_empty() {
        return Err(unsupported());
    }
    let parent = selected
        .map(oid)
        .transpose()?
        .or_else(|| parents.first().copied());
    if parent.is_some_and(|p| !parents.contains(&p)) {
        return Err(ScmError::Invalid(
            "Select an actual parent of this commit".into(),
        ));
    }
    let mut before = Tree::new();
    let mut after = Tree::new();
    tree(repo, root, "", 0, b, &mut after)?;
    if let Some(parent) = parent {
        let (root, _) = commit(repo, parent, b)?;
        tree(repo, root, "", 0, b, &mut before)?;
    }
    let mut files = Vec::new();
    for path in before.keys().chain(after.keys()).collect::<BTreeSet<_>>() {
        let old = before.get(path);
        let new = after.get(path);
        if old == new {
            continue;
        }
        let status = match (old, new) {
            (None, Some(_)) => "A",
            (Some(_), None) => "D",
            (Some(a), Some(z)) if a.mode & 0o170000 != z.mode & 0o170000 => "T",
            _ => "M",
        };
        files.push(CommitFile {
            path: path.clone(),
            old_path: None,
            status: status.into(),
        });
        if files.len() > MAX_FILES {
            return Err(ScmError::OutputLimit);
        }
    }
    // Exact unique object/mode pairs only; edited/ambiguous copies remain A/D.
    let mut additions: BTreeMap<(Oid, u32), Vec<usize>> = BTreeMap::new();
    let mut deletions: BTreeMap<(Oid, u32), Vec<usize>> = BTreeMap::new();
    for (n, file) in files.iter().enumerate() {
        b.add(0)?;
        if file.status == "A" {
            let e = after[&file.path];
            additions.entry((e.id, e.mode)).or_default().push(n);
        }
        if file.status == "D" {
            let e = before[&file.path];
            deletions.entry((e.id, e.mode)).or_default().push(n);
        }
    }
    let mut consumed = BTreeSet::new();
    for (key, added) in additions {
        b.add(0)?;
        if let Some(deleted) = deletions.get(&key) {
            if added.len() == 1 && deleted.len() == 1 {
                let (a, d) = (added[0], deleted[0]);
                files[a].old_path = Some(files[d].path.clone());
                files[a].status = "R100".into();
                consumed.insert(d);
            }
        }
    }
    let files = files
        .into_iter()
        .enumerate()
        .filter_map(|(n, f)| (!consumed.contains(&n)).then_some(f))
        .collect();
    b.add(0)?;
    Ok(Detail {
        value: CommitFiles {
            commit: requested.into(),
            parent: parent.map(|v| v.to_string()),
            parents: parents.iter().map(ToString::to_string).collect(),
            files,
        },
        before,
        after,
    })
}
// Git's C-quoted path spelling: every byte outside printable ASCII uses a
// three-digit octal escape, so UTF-8 and quotes remain unambiguous in patches.
fn quoted(path: &str) -> String {
    let mut out = String::from("\"");
    for byte in path.bytes() {
        match byte {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            0x20..=0x7e => out.push(char::from(byte)),
            _ => out.push_str(&format!("\\{byte:03o}")),
        }
    }
    out.push('"');
    out
}
impl NativeGitRead {
    pub fn commit_files(
        &self,
        repository: &GitRepository,
        requested: &str,
        parent: Option<&str>,
    ) -> ScmResult<CommitFiles> {
        let repo = metadata::repository(repository)?;
        let result = detail(&repo, repository, requested, parent, &mut Budget::new())?.value;
        if metadata::open(repository.root())?.id != repository.id {
            return Err(ScmError::Changed);
        }
        Ok(result)
    }
    pub fn commit_diff(
        &self,
        repository: &GitRepository,
        requested: &str,
        parent: Option<&str>,
        path: &str,
    ) -> ScmResult<CommitDiff> {
        valid_path(path)?;
        let repo = metadata::repository(repository)?;
        let mut b = Budget::new();
        let detail = detail(&repo, repository, requested, parent, &mut b)?;
        let file = detail
            .value
            .files
            .iter()
            .find(|f| f.path == path)
            .ok_or_else(|| ScmError::Invalid("File is not changed by this commit".into()))?;
        let old_path = file.old_path.as_deref().unwrap_or(path);
        let old = detail.before.get(old_path);
        let new = detail.after.get(path);
        let mut load = |entry: Option<&Entry>| -> ScmResult<Option<Vec<u8>>> {
            entry
                .map(|e| {
                    if e.mode == 0o160000 {
                        return Err(unsupported());
                    }
                    object(&repo, e.id, ObjectType::Blob, MAX_OUTPUT, &mut b)
                })
                .transpose()
        };
        let before = load(old)?;
        let after = load(new)?;
        let binary = before
            .iter()
            .chain(after.iter())
            .any(|v| v.contains(&0) || std::str::from_utf8(v).is_err());
        let mut patch = format!(
            "diff --git {} {}\n",
            quoted(&format!("a/{old_path}")),
            quoted(&format!("b/{path}"))
        );
        match (old, new) {
            (None, Some(z)) => patch.push_str(&format!("new file mode {:06o}\n", z.mode)),
            (Some(a), None) => patch.push_str(&format!("deleted file mode {:06o}\n", a.mode)),
            (Some(a), Some(z)) if a.mode != z.mode => patch.push_str(&format!(
                "old mode {:06o}\nnew mode {:06o}\n",
                a.mode, z.mode
            )),
            _ => {}
        }
        if old_path != path {
            patch.push_str(&format!(
                "similarity index 100%\nrename from {}\nrename to {}\n",
                quoted(old_path),
                quoted(path)
            ));
        }
        let mut truncated = before
            .iter()
            .chain(after.iter())
            .any(|v| v.len() > MAX_PREVIEW);
        if binary {
            patch.push_str("Binary files differ\n");
        } else if !truncated && before != after {
            patch.push_str(&format!(
                "--- {}\n+++ {}\n",
                if old.is_some() {
                    quoted(&format!("a/{old_path}"))
                } else {
                    "/dev/null".into()
                },
                if new.is_some() {
                    quoted(&format!("b/{path}"))
                } else {
                    "/dev/null".into()
                }
            ));
            let mut options = git2::DiffOptions::new();
            options.max_size(MAX_PREVIEW as i64);
            let mut native = git2::Patch::from_buffers(
                before.as_deref().unwrap_or_default(),
                None,
                after.as_deref().unwrap_or_default(),
                None,
                Some(&mut options),
            )
            .map_err(git)?;
            let mut overflow = false;
            native
                .print(&mut |_, _, line| {
                    if line.origin() == 'F' {
                        return true;
                    }
                    let prefix = matches!(line.origin(), '+' | '-' | ' ');
                    if patch
                        .len()
                        .saturating_add(line.content().len())
                        .saturating_add(usize::from(prefix))
                        > MAX_OUTPUT
                    {
                        overflow = true;
                        return false;
                    }
                    if prefix {
                        patch.push(line.origin());
                    }
                    match std::str::from_utf8(line.content()) {
                        Ok(text) => patch.push_str(text),
                        Err(_) => {
                            overflow = true;
                            return false;
                        }
                    }
                    true
                })
                .map_err(git)?;
            if overflow {
                return Err(ScmError::OutputLimit);
            }
        }
        b.add(patch.len())?;
        truncated |= patch.len() > MAX_PREVIEW;
        if metadata::open(repository.root())?.id != repository.id {
            return Err(ScmError::Changed);
        }
        Ok(CommitDiff {
            commit: requested.into(),
            parent: detail.value.parent,
            path: path.into(),
            patch: bounded_text(patch.as_bytes(), MAX_PREVIEW),
            before: before.and_then(|v| (!binary).then(|| bounded_text(&v, MAX_PREVIEW))),
            after: after.and_then(|v| (!binary).then(|| bounded_text(&v, MAX_PREVIEW))),
            binary,
            truncated,
        })
    }
}
