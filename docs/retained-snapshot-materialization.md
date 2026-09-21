# Retained snapshot repository materialization

`RetainedSnapshotMaterializer` is a workspace-only, one-shot data producer for a distinct `validation-{UUID}` child. The trusted caller supplies an original held parent directory descriptor and separately authenticates and retains its volume, allocation and application lock. A path, descriptor or serialized observation does not supply that authority. This primitive does not adopt a worker workspace, run a check, launch a process, release a writer, prove quiescence, detach or clean up.

The existing `materialize` API is unchanged. This additive producer writes the exact immutable Snapshot entries into an independent clean repository. Included files that were untracked in the source become tracked baseline files. Deleted source paths stay absent; executable state is preserved as Git mode `100755` versus `100644` and private on-disk mode `0700` versus `0600`. No `.git` data is copied from the source. The resulting repository uses the same tree/commit semantics and baseline manifest as the existing producer.

## API and lifetime

- `from_held_parent(path, BorrowedFd, destination_id, policy)` clones the supplied descriptor, checks its exact canonical path/device/inode, directory type, current user and private `0700` mode. It performs no writes and accepts no arbitrary relative destination.
- `materialize(&mut self, snapshot, options)` latches its single attempt before validation. Success returns a data observation; any error permanently prevents another materialization attempt with that owner.
- `observation()` exposes acknowledged local completion only. `retention()` distinguishes attempted/mutation-attempted, retained root/current-file descriptors and completed state.
- `verify(snapshot, options)` verifies the retained tree and exact source snapshot/capture identity without reopening ownership or resetting its operation deadline. Serialized observations cannot reconstruct this object.

The original parent remains held throughout. The new root descriptor is retained before its chmod/sync/verification steps; the current directory/file descriptor stays owned on partial failure. A mutation attempt is recorded conservatively before the exclusive root mkdir. Failed syscalls may have partial effects. Drop closes descriptors and wakes any deadline bridge; it never deletes files or performs cleanup. No failed result converts into a live repository/execution owner.

All mutation paths use descriptor-relative exclusive `mkdirat`/`openat`, no-follow checks, literal components and exact retained ancestor identities. The producer never calls Git CLI, hooks, external diff, checkout, filters, provider processes or native volume helpers. It manually generates bounded loose objects, a Git v2 index, fixed configuration/HEAD/ref and the existing baseline manifest. Git object SHA-1 is a format identifier, not an authority digest; snapshots retain their existing SHA-256 identity. Duplicate identical blobs share storage; conflicting content under an object identifier is rejected.

## Bounds and disk accounting

The hard content ceilings are the existing default Snapshot limits: 50,000 files, 32 MiB per file and 256 MiB total working bytes. Additional limits are 50,000 directories, 16 MiB of working-file path text, 16 MiB of distinct directory-path text, 32 MiB of aggregate tree bytes and 32 MiB of index bytes. Existing literal path/depth/type validation applies. The baseline manifest is at most 64 KiB. Unsupported filesystem aliases fail through exclusive creation and exact verification, leaving the original partial tree retained.

The policy defaults to a 2 GiB charged-byte cap and a 64 MiB available-space reserve. Caps cannot exceed 4 GiB; the reserve cannot be smaller than 64 MiB. Before any mutation, checked arithmetic estimates:

- Every working file, rounded to an allocation unit.
- Every deduplicated loose Git blob/tree/commit, conservatively bounded by twice its raw bytes plus 1 KiB of framing.
- Git index, refs, config, HEAD and manifest.
- Two allocation units of metadata allowance per file, and three per directory including the root.

The allocation unit is validated `f_frsize`, the fundamental unit used by `f_bavail`; `f_bsize` is not used as an allocation charge. Free bytes are checked `f_bavail × f_frsize`, available to a non-root caller. Writes charge before creation/chunk attempts, never refill charged amounts on short/error writes, and cannot exceed the original estimate or policy cap. The reserve is checked throughout writes and on completion. Completed file block counts (`st_blocks × 512`) are also checked against their charged payload/metadata allowance.

These are conservative application accounting and observations of current available space, **not a physical reservation or proof of a filesystem's total metadata/COW cost**. Other writers can consume disk space; a filesystem error or lost reserve fails closed with partial effects retained. The future orchestrator owner must separately reserve its permitted storage scope and capacity.

## Cancellation and verification

The caller passes its remaining shared budget in `VolumeOperationOptions` and the same sticky token used for archive decoding and lifecycle work. Materialization latches `min(remaining, 300 seconds)` once. A deadline bridge propagates expiry into that token while existing snapshot hashing runs; regular filesystem/hash/compression/index loops check between bounded chunks and nodes. A syscall already in progress cannot be interrupted. A different token supplied to verification is propagated to the original sticky token with a bounded 10 ms polling interval. Verification uses the earlier of the original deadline and the supplied remaining deadline; an expired original owner cannot be refreshed.

Final reads check exact directory child sets, regular-file type, private/executable mode, UID, link count, length, physical identity and SHA-256 bytes. They repeat file and directory stamps and retained-root ancestry checks to reject detected drift. This is a bounded repeated observation, not an atomic or adversarial filesystem snapshot; independent later edits remain possible. It supplies no integration approval, writer release or execution authority.

## Component verification

Focused tests use ordinary temporary directories and synthetic snapshots. They cover interoperability with the existing baseline verifier and libgit2 index/status reader; exact files, binary bytes, executable modes, included untracked files and deletions; empty trees and blob deduplication; replaced parents/roots and alias collisions; retained mkdir/file failure and panic paths; Stop/deadline behavior; invalid snapshots; and preflight/in-write space/accounting failures. No APFS image, Keychain, provider or model operation is invoked. Final named counts and logs are recorded in the component handoff after scoped checks finish.

The next integration is a separately authenticated original-owner validation-workspace journal. This module adds no artifact selection, current-project approval, resource reservation, lifecycle settlement or check execution policy by itself.
