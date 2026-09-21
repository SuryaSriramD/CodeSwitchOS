//! Immutable working-file bytes, not source quiescence or managed authority.
use super::*;
use std::os::fd::BorrowedFd;

/// A sealed data result from exact held-directory reads. No Deserialize, Clone,
/// writer/owner conversion, source mutation, or publication/adoption methods.
/// Snapshot data can be archived independently; it cannot attest its own origin.
///
/// ```compile_fail
/// use codeswitch_workspace::CapturedWorkerOutput;
/// let output: CapturedWorkerOutput = serde_json::from_str("{}").unwrap();
/// ```
pub struct CapturedWorkerOutput {
    observation: EditedTreeObservation,
    snapshot: Snapshot,
}

impl CapturedWorkerOutput {
    pub fn observation(&self) -> &EditedTreeObservation {
        &self.observation
    }
    /// The existing bounded streaming archive codec preserves exact bytes and
    /// executable flags. Its Git history is not the source repository's history.
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }
    pub fn working_tree_digest(&self) -> &str {
        &self.observation.record().working_tree_digest
    }
}

/// Seal every regular working file, excluding `.git`, from the bounded first
/// working pass. The full fresh observation must equal the opaque expected
/// observation; that type has no public constructor or deserializer.
///
/// Callers must authenticate the baseline/managed origin and hold the existing
/// writer-excluding lifecycle fence. This low-level data function supplies none
/// of those authorities. Matching reads are not an atomic snapshot or proof that
/// external/native descendants stopped. Later source edits cannot change output.
pub fn capture_worker_output(
    baseline: &Snapshot,
    managed: &ManagedRepository,
    held_root: BorrowedFd<'_>,
    expected: &EditedTreeObservation,
    limits: EditedTreeLimits,
    cancellation: &crate::VolumeCancellation,
) -> Result<CapturedWorkerOutput> {
    capture_inner(
        baseline,
        managed,
        held_root,
        expected,
        limits,
        &mut || {},
        cancellation,
    )
}

fn capture_inner(
    baseline: &Snapshot,
    managed: &ManagedRepository,
    held_root: BorrowedFd<'_>,
    expected: &EditedTreeObservation,
    limits: EditedTreeLimits,
    between_passes: &mut impl FnMut(),
    cancellation: &crate::VolumeCancellation,
) -> Result<CapturedWorkerOutput> {
    check_cancellation(Some(cancellation))?;
    if expected.record().index_has_conflicts || expected.record().paths.iter().any(|p| p.conflicted)
    {
        return Err(Error::Unsupported("Conflicted worker output".into()));
    }
    let (observation, entries) = edited::observe_retaining(
        baseline,
        managed,
        held_root,
        limits,
        between_passes,
        cancellation,
    )?;
    if observation != *expected {
        return Err(Error::SourceChanged);
    }
    // Build only from retained bytes. Never call path-based capture(), whose
    // HEAD-plus-selected-path semantics would miss untracked files or deletions.
    let record = observation.record();
    let mut observed = record
        .paths
        .iter()
        .map(|p| (p.path.clone(), None))
        .collect::<BTreeMap<_, _>>();
    for entry in &entries {
        check_cancellation(Some(cancellation))?;
        let expected_file = record
            .paths
            .binary_search_by(|p| p.path.cmp(&entry.path))
            .ok()
            .and_then(|n| record.paths[n].working.as_ref())
            .ok_or(Error::Integrity)?;
        if expected_file.content_hash != hex::encode(Sha256::digest(&entry.data))
            || expected_file.bytes != entry.data.len() as u64
            || expected_file.executable != entry.executable
        {
            return Err(Error::Integrity);
        }
        observed.insert(entry.path.clone(), Some(entry_fingerprint(entry)));
    }
    if entries.len() != record.working_file_count
        || entries.iter().map(|e| e.data.len() as u64).sum::<u64>() != record.working_raw_bytes
    {
        return Err(Error::Integrity);
    }
    let source_head = record.head.commit.clone();
    let snapshot = Snapshot {
        version: 1,
        id: content_id_with_cancellation(&source_head, &entries, Some(cancellation))?,
        source_root: record.root.clone(),
        source_identity: (record.root_identity.device, record.root_identity.inode),
        source_head,
        // Include observed absences, so subsequent source diagnostics retain
        // tracked deletions. Absence is not replaced with baseline/HEAD bytes.
        selected_paths: observed.keys().cloned().collect(),
        observed,
        entries,
        limits: SnapshotLimits {
            max_files: limits.max_files,
            max_file_bytes: limits.max_file_bytes,
            max_total_bytes: limits.max_total_bytes,
        },
    };
    snapshot.validate_with_cancellation(Some(cancellation))?;
    // Enforce the existing 16 MiB archive metadata bound before returning a
    // product that promises it can be encoded. The sink stores no plaintext.
    snapshot.write_archive_cancellable(&mut std::io::sink(), Some(cancellation))?;
    check_cancellation(Some(cancellation))?;
    Ok(CapturedWorkerOutput {
        observation,
        snapshot,
    })
}

/// The existing observer keeps its compatibility surface. The new archive
/// producer narrows unsupported storage before ODB reads: final-object limits
/// cannot bound libgit2's packed delta base/program allocations. Physical loose
/// metadata file/aggregate limits are already enforced by the observer scan.
pub(super) fn validate_output_metadata(files: &BTreeMap<String, FileFingerprint>) -> Result<()> {
    for name in files.keys() {
        let lower = name.to_ascii_lowercase();
        if lower.starts_with("objects/pack/")
            || matches!(
                lower.as_str(),
                "commondir" | "gitdir" | "objects/info/alternates" | "objects/info/http-alternates"
            )
        {
            return Err(Error::Unsupported(
                "Packed or redirected output objects".into(),
            ));
        }
        // On case-insensitive volumes libgit2's lowercase paths can resolve
        // differently spelled entries. Require canonical reserved components.
        for prefix in ["objects/", "objects/info/", "refs/", "refs/heads/"] {
            if lower.starts_with(prefix) && !name.starts_with(prefix) {
                return Err(Error::Unsupported("Noncanonical Git metadata path".into()));
            }
        }
        let canonical = match lower.as_str() {
            "head" => Some("HEAD"),
            "index" => Some("index"),
            "config" => Some("config"),
            "codeswitch-baseline.json" => Some("codeswitch-baseline.json"),
            _ => None,
        };
        if canonical.is_some_and(|canonical| name != canonical) {
            return Err(Error::Unsupported("Noncanonical Git metadata path".into()));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "worker_output_tests.rs"]
mod tests;
