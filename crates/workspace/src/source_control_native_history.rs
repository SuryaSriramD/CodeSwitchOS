//! Fixed native immutable history. No revwalk's hidden whole-graph preload,
//! workdir traversal, command transport, external callbacks or index writes.
use super::*;
use git2::{ObjectType, Oid};
use std::collections::{BTreeMap, BTreeSet};
#[path = "source_control_native_history_refs.rs"]
mod refs;
const COMMITS: usize = 100_000;
const EDGES: usize = 400_000;
const OBJECT: usize = 256 * 1024;
const BYTES: usize = 32 * 1024 * 1024;
struct Budget {
    deadline: Instant,
    bytes: usize,
}
impl Budget {
    fn new() -> Self {
        Self {
            deadline: Instant::now() + Duration::from_secs(10),
            bytes: 0,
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
fn object(repo: &Repository, id: Oid, b: &mut Budget) -> ScmResult<(ObjectType, Vec<u8>)> {
    b.add(0)?;
    let odb = repo.odb().map_err(git)?;
    let (size, kind) = odb.read_header(id).map_err(git)?;
    if size > OBJECT || !matches!(kind, ObjectType::Commit | ObjectType::Tag) {
        return Err(unsupported());
    }
    // Header/read itself may allocate inside libgit2 before return; this caps
    // declared content and every Rust copy, not native internal peak heap.
    b.add(size.checked_mul(2).ok_or(ScmError::OutputLimit)?)?;
    let raw = odb.read(id).map_err(git)?;
    if raw.kind() != kind
        || raw.len() != size
        || Oid::hash_object(kind, raw.data()).map_err(git)? != id
    {
        return Err(ScmError::Changed);
    }
    if raw.data().contains(&0) {
        return Err(unsupported());
    }
    b.add(0)?;
    Ok((kind, raw.data().to_vec()))
}
fn commit_target(repo: &Repository, mut id: Oid, b: &mut Budget) -> ScmResult<Oid> {
    let mut seen = BTreeSet::new();
    let mut expected = None;
    for _ in 0..8 {
        if !seen.insert(id) {
            return Err(unsupported());
        }
        let (kind, raw) = object(repo, id, b)?;
        if expected.is_some_and(|expected| expected != kind) {
            return Err(unsupported());
        }
        if kind == ObjectType::Commit {
            return Ok(id);
        }
        let mut lines = raw.split(|v| *v == b'\n');
        let first = lines.next().ok_or_else(unsupported)?;
        let target = first.strip_prefix(b"object ").ok_or_else(unsupported)?;
        if target.len() != 40 {
            return Err(unsupported());
        }
        expected = Some(match lines.next().ok_or_else(unsupported)? {
            b"type commit" => ObjectType::Commit,
            b"type tag" => ObjectType::Tag,
            _ => return Err(unsupported()),
        });
        if lines
            .next()
            .and_then(|line| line.strip_prefix(b"tag "))
            .is_none_or(|name| name.is_empty() || name.contains(&0))
        {
            return Err(unsupported());
        }
        id = Oid::from_str(std::str::from_utf8(target).map_err(|_| unsupported())?).map_err(git)?;
    }
    Err(unsupported())
}
fn string(bytes: &[u8], limit: usize) -> ScmResult<String> {
    if bytes.len() > limit || bytes.contains(&0) {
        return Err(unsupported());
    }
    Ok(std::str::from_utf8(bytes)
        .map_err(|_| unsupported())?
        .to_owned())
}
struct Node {
    parents: Vec<Oid>,
    time: i64,
    view: HistoryCommit,
}
pub(super) fn date(time: git2::Time) -> ScmResult<String> {
    let offset = time.offset_minutes();
    if !(-1439..=1439).contains(&offset) {
        return Err(unsupported());
    }
    let seconds = time
        .seconds()
        .checked_add(i64::from(offset) * 60)
        .ok_or_else(unsupported)?;
    // Gregorian civil date from the shifted Unix day; no process-global
    // timezone, locale, system clock or formatter configuration is consulted.
    let day = seconds.div_euclid(86_400) + 719_468;
    let era = day.div_euclid(146_097);
    let doe = day - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let date = doy - (153 * mp + 2) / 5 + 1;
    year += i64::from(month <= 2);
    if !(0..=9999).contains(&year) {
        return Err(unsupported());
    }
    let tod = seconds.rem_euclid(86_400);
    Ok(format!(
        "{year:04}-{month:02}-{date:02}T{:02}:{:02}:{:02}{}{:02}:{:02}",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60,
        if offset < 0 { '-' } else { '+' },
        offset.unsigned_abs() / 60,
        offset.unsigned_abs() % 60
    ))
}
// Pinned libgit2 keeps the final header LF, while message_raw_bytes preserves
// leading message newlines. Reject NULs before C-string truncation can erase a
// tail. This is same-call byte equality, never a reusable parsed-cache proof.
pub(super) fn verify_parsed(commit: &git2::Commit<'_>, raw: &[u8]) -> ScmResult<usize> {
    if raw.contains(&0) {
        return Err(unsupported());
    }
    let header_end = raw
        .windows(2)
        .position(|v| v == b"\n\n")
        .ok_or_else(unsupported)?;
    if commit.raw_header_bytes() != &raw[..header_end + 1]
        || commit.message_raw_bytes() != &raw[header_end + 2..]
    {
        return Err(ScmError::Changed);
    }
    Ok(header_end)
}
fn node(repo: &Repository, id: Oid, s: &refs::Snapshot, b: &mut Budget) -> ScmResult<Node> {
    let (kind, raw) = object(repo, id, b)?;
    if kind != ObjectType::Commit {
        return Err(unsupported());
    }
    // The parsed-object lookup may use a different cache/backend read. Charge
    // it separately and compare its raw bytes before trusting any metadata.
    b.add(raw.len().checked_add(512).ok_or(ScmError::OutputLimit)?)?;
    let commit = repo.find_commit(id).map_err(git)?;
    let header_end = verify_parsed(&commit, &raw)?;
    // Use the hash-verified raw headers for ancestry, not a libgit2 shallow
    // cache that may have been initialized at a different filesystem instant.
    let mut exact_parents = Vec::new();
    for line in raw[..header_end].split(|v| *v == b'\n') {
        if let Some(parent) = line.strip_prefix(b"parent ") {
            if parent.len() != 40 || exact_parents.len() >= 128 {
                return Err(unsupported());
            }
            exact_parents.push(
                Oid::from_str(std::str::from_utf8(parent).map_err(|_| unsupported())?)
                    .map_err(git)?,
            );
        }
        if let Some(encoding) = line.strip_prefix(b"encoding ") {
            if !encoding.eq_ignore_ascii_case(b"utf-8") {
                return Err(unsupported());
            }
        }
    }
    let parents = if s.shallow.contains(&id) {
        vec![]
    } else {
        exact_parents
    };
    let labels = s.decorations.get(&id);
    b.add(labels.map_or(0, |names| names.iter().map(String::len).sum::<usize>()))?;
    let author = commit.author();
    let view = HistoryCommit {
        id: id.to_string(),
        parents: parents.iter().map(ToString::to_string).collect(),
        author: string(author.name_bytes(), 4096)?,
        authored_at: date(author.when())?,
        subject: string(commit.summary_bytes().unwrap_or_default(), 64 * 1024)?,
        refs: labels.cloned().unwrap_or_default(),
    };
    b.add(0)?;
    Ok(Node {
        parents,
        time: commit.time().seconds(),
        view,
    })
}
fn graph(repo: &Repository, s: &refs::Snapshot, b: &mut Budget) -> ScmResult<Vec<HistoryCommit>> {
    let mut nodes = BTreeMap::new();
    let mut pending = s.roots.clone();
    let mut scheduled = pending.clone();
    let mut edges = 0usize;
    while let Some(id) = pending.pop_first() {
        b.add(0)?;
        if nodes.len() >= COMMITS {
            return Err(ScmError::OutputLimit);
        }
        let next = node(repo, id, s, b)?;
        edges = edges
            .checked_add(next.parents.len())
            .ok_or(ScmError::OutputLimit)?;
        if edges > EDGES {
            return Err(ScmError::OutputLimit);
        }
        for parent in &next.parents {
            if scheduled.insert(*parent) {
                pending.insert(*parent);
            }
        }
        if scheduled.len() > COMMITS {
            return Err(ScmError::OutputLimit);
        }
        nodes.insert(id, next);
    }
    // All reachable children are known before emission. Time/OID are stable
    // tie-breaks only; no parent can appear before one of its children.
    let mut children: BTreeMap<Oid, usize> = nodes.keys().map(|id| (*id, 0)).collect();
    for n in nodes.values() {
        for parent in &n.parents {
            let value = children.get_mut(parent).ok_or(ScmError::Protocol)?;
            *value = value.checked_add(1).ok_or(ScmError::OutputLimit)?;
        }
    }
    let mut ready = BTreeSet::new();
    for (id, count) in &children {
        if *count == 0 {
            ready.insert((nodes[id].time, *id));
        }
    }
    let mut ordered = Vec::with_capacity(nodes.len());
    while let Some((_, id)) = ready.pop_last() {
        b.add(0)?;
        let value = nodes.remove(&id).ok_or(ScmError::Protocol)?;
        for parent in &value.parents {
            let count = children.get_mut(parent).ok_or(ScmError::Protocol)?;
            *count = count.checked_sub(1).ok_or(ScmError::Protocol)?;
            if *count == 0 {
                ready.insert((nodes[parent].time, *parent));
            }
        }
        ordered.push(value.view);
    }
    if !nodes.is_empty() {
        return Err(ScmError::Protocol);
    }
    Ok(ordered)
}
fn output_bound(value: &HistoryPage) -> ScmResult<()> {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_add(bytes.len())
                .filter(|n| *n <= MAX_OUTPUT)
                .ok_or_else(|| std::io::Error::other("history output limit"))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Count(0), value).map_err(|_| ScmError::OutputLimit)
}
impl NativeGitRead {
    pub fn history_page(
        &self,
        repository: &GitRepository,
        cursor: Option<&HistoryCursor>,
        limit: usize,
    ) -> ScmResult<HistoryPage> {
        if !(1..=100).contains(&limit) || cursor.is_some_and(|c| c.offset > COMMITS) {
            return Err(ScmError::Invalid("History page exceeds its limit".into()));
        }
        let mut budget = Budget::new();
        let repo = metadata::repository(repository)?;
        let before = refs::snapshot(&repo, repository, &mut budget)?;
        if cursor.is_some_and(|c| c.refs_token != before.token) {
            return Err(ScmError::Changed);
        }
        let offset = cursor.map_or(0, |c| c.offset);
        let all = graph(&repo, &before, &mut budget)?;
        let next_cursor = (all.len() > offset + limit).then(|| HistoryCursor {
            refs_token: before.token.clone(),
            offset: offset + limit,
        });
        let commits = all.into_iter().skip(offset).take(limit).collect();
        let after = refs::snapshot(&repo, repository, &mut budget)?;
        if before.token != after.token || metadata::open(repository.root())?.id != repository.id {
            return Err(ScmError::Changed);
        }
        budget.add(0)?;
        let page = HistoryPage {
            refs_token: before.token,
            commits,
            next_cursor,
        };
        output_bound(&page)?;
        budget.add(0)?;
        Ok(page)
    }
    /// Metadata-only reread for the exact page's guarded native publication.
    pub fn history_token(&self, repository: &GitRepository) -> ScmResult<String> {
        let mut budget = Budget::new();
        let repo = metadata::repository(repository)?;
        let first = refs::snapshot(&repo, repository, &mut budget)?;
        if refs::snapshot(&repo, repository, &mut budget)?.token != first.token
            || metadata::open(repository.root())?.id != repository.id
        {
            return Err(ScmError::Changed);
        }
        budget.add(0)?;
        Ok(first.token)
    }
}

#[cfg(test)]
pub(super) fn exhausted_graph(repo: &Repository, repository: &GitRepository) -> ScmResult<()> {
    let mut budget = Budget::new();
    let snapshot = refs::snapshot(repo, repository, &mut budget)?;
    budget.bytes = BYTES;
    graph(repo, &snapshot, &mut budget).map(|_| ())
}
