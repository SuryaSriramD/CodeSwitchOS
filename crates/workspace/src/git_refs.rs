//! Bounded local-branch values for comparison evidence, never ownership proof.
//! No Git command, configuration, symbolic-ref following or object read occurs.
use crate::{safe_fs::Root, Error, Result};
use git2::Oid;
use std::{collections::BTreeSet, path::Path};

const PACKED_LIMIT: usize = 1024 * 1024;
const REF_LIMIT: usize = 16_384;
const NAME_LIMIT: usize = 1024;

fn name(value: &str) -> Result<()> {
    if value.len() > NAME_LIMIT
        || !value.starts_with("refs/")
        || !git2::Reference::is_valid_name(value)
    {
        return Err(Error::Integrity);
    }
    crate::safe_fs::relative(Path::new(value))?;
    Ok(())
}
fn oid(bytes: &[u8]) -> Result<Oid> {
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

fn packed(bytes: &[u8], selected: &str) -> Result<Option<Oid>> {
    if bytes.len() > PACKED_LIMIT {
        return Err(Error::SizeLimit);
    }
    // Git fsck treats empty/truncated files as malformed. A missing file is
    // handled separately; neither malformed tails nor unknown traits imply absence.
    if bytes.is_empty() || !bytes.ends_with(b"\n") {
        return Err(Error::Integrity);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Error::Integrity)?;
    let mut seen = BTreeSet::new();
    let mut prior = None;
    let mut peel_allowed = false;
    let mut sorted = false;
    let mut found = None;
    for (index, line) in text[..text.len() - 1].split('\n').enumerate() {
        if index == 0 && line.starts_with('#') {
            let traits = line
                .strip_prefix("# pack-refs with: ")
                .ok_or(Error::Integrity)?;
            let mut declared = BTreeSet::new();
            for value in traits.split_ascii_whitespace() {
                if !matches!(value, "peeled" | "fully-peeled" | "sorted") || !declared.insert(value)
                {
                    return Err(Error::Unsupported("Unknown packed reference header".into()));
                }
            }
            sorted = declared.contains("sorted");
            continue;
        }
        if let Some(value) = line.strip_prefix('^') {
            if !peel_allowed {
                return Err(Error::Integrity);
            }
            oid(value.as_bytes())?;
            peel_allowed = false;
            continue;
        }
        let (value, reference) = line.split_once(' ').ok_or(Error::Integrity)?;
        let value = oid(value.as_bytes())?;
        name(reference)?;
        if seen.len() >= REF_LIMIT {
            return Err(Error::SizeLimit);
        }
        if !seen.insert(reference) || sorted && prior.is_some_and(|old| old >= reference) {
            return Err(Error::Integrity);
        }
        prior = Some(reference);
        peel_allowed = true;
        if reference == selected {
            found = Some(value);
        }
    }
    Ok(found)
}

#[derive(PartialEq, Eq)]
struct Inputs {
    loose: Option<Vec<u8>>,
    packed: Option<Vec<u8>>,
}
fn inputs(root: &Root, reference: &str) -> Result<Inputs> {
    root.verify()?;
    // Any present transaction lock is a reason to retry inspection. Reading with
    // cap zero also refuses a nonempty lock, symlink or non-regular replacement.
    if root.read("packed-refs.lock", 0)?.is_some()
        || root.read(&format!("{reference}.lock"), 0)?.is_some()
    {
        return Err(Error::SourceChanged);
    }
    let loose = root.read(reference, 1024)?.map(|v| v.0);
    let packed = root.read("packed-refs", PACKED_LIMIT as u64)?.map(|v| v.0);
    root.verify()?;
    Ok(Inputs { loose, packed })
}

/// Local branch only; loose values override a packed value. Parse the entire
/// bounded packed file even with a loose value, refusing ambiguous/corrupt tails.
/// Callers retain their original directory identity and outer metadata checks.
pub(crate) fn local_branch(root: &Root, reference: &str) -> Result<Option<Oid>> {
    local_branch_with(root, reference, || {})
}
fn local_branch_with(
    root: &Root,
    reference: &str,
    after_read: impl FnOnce(),
) -> Result<Option<Oid>> {
    name(reference)?;
    if !reference.starts_with("refs/heads/") {
        return Err(Error::Unsupported(
            "Only local branch references can be inspected".into(),
        ));
    }
    let first = inputs(root, reference)?;
    let packed = first
        .packed
        .as_deref()
        .map(|bytes| packed(bytes, reference))
        .transpose()?
        .flatten();
    let loose = first
        .loose
        .as_deref()
        .map(|bytes| oid(bytes.strip_suffix(b"\n").unwrap_or(bytes)))
        .transpose()?;
    after_read();
    if inputs(root, reference)? != first {
        return Err(Error::SourceChanged);
    }
    Ok(loose.or(packed))
}

#[cfg(test)]
#[path = "git_refs_tests.rs"]
mod tests;
