//! Borrowed native exclusion around one filesystem mutation. This adds no
//! writer, allocation, adoption, retry or deletion capability.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotMutationKind {
    CreateDirectory,
    CreateFile,
    WriteChunk,
    Synchronize,
    Flush,
}

/// The native caller retains its actual exclusion guard until this value drops.
/// A serialized approval or previously observed revision cannot implement that
/// obligation. This marker deliberately exposes no filesystem or store handle.
pub trait SnapshotMutationGuard {}

/// Trusted Rust-only callback; never constructed from IPC or retained history.
/// A successful entry must retain the same exclusion as lifecycle revocation.
/// Each WriteChunk is at most 64 KiB; directory/file creation also retains its
/// original descriptor before the guard is released. No whole-copy lock is
/// required. Callers must independently retain original partial-effect owners.
pub trait SnapshotMutationGate {
    fn enter(&self, kind: SnapshotMutationKind) -> Result<Box<dyn SnapshotMutationGuard + '_>>;
}

pub(super) fn enter(
    gate: Option<&dyn SnapshotMutationGate>,
    kind: SnapshotMutationKind,
) -> Result<Option<Box<dyn SnapshotMutationGuard + '_>>> {
    gate.map(|gate| gate.enter(kind)).transpose()
}
