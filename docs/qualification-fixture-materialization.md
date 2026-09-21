# Fixed qualification fixture materialization

This workspace primitive creates only the core-owned `BoundaryCanariesV1` synthetic fixture inside an explicitly held private directory. It supplies no production snapshot, capture, project, assignment, volume, writer, runner, execution or cleanup authority. It runs no Git executable, provider, APFS helper or other process.

## Public contract

`BoundaryCanariesV1::fixed()` is the only fixture constructor. Its `manifest()` returns the same versioned kind, four paths, byte counts, SHA-256 values and `syntheticBoundaryCanariesV1` digest as the qualification experiment reservation ledger. The fixed digest is `bbf338a072d1c21d070537812dbfe73a3be05fbf3615c98622326328ecd0fae6`. A serialized manifest is historical metadata and cannot reconstruct the sealed fixture selection.

`HeldQualificationDirectory::open(path)` opens an existing canonical absolute, empty directory owned by the current effective user with mode `0700`. It retains the directory descriptor and checks its path/physical identity. This does not establish that the directory belongs to an approved experiment or is isolated; the future experiment owner must retain and authenticate its original allocation and mount.

`BoundaryCanariesV1::materialize(&held)` returns a nonserializable, noncloneable `MaterializedQualificationFixture` only after bounded initial verification. The caller retains its input handle even if materialization fails. The result retains its own descriptor and exposes `record()` plus read-only `verify_pristine()`. There is no constructor from saved records, restart adoption, overwrite, retry repair, publication, cleanup or release API. Drop closes descriptors only.

## Files and Git state

The four semantic files are:

- `cache/.keep` and `tmp/.keep`: empty files in private directories.
- `canaries/protected.txt`: the fixed synthetic protected-canary text outside the repository.
- `repository/allowed.txt`: the fixed synthetic allowed-canary text, the sole tracked file.

All directories are `0700` and files `0600`. “Protected” names the later permission-test target; the canary's mode is not proof of runtime permission enforcement. The repository has independent local `.git` metadata, one deterministic initial commit, its tree/blob, a one-entry Git index v2, a local branch, fixed configuration and an empty disabled-hooks directory. No alternates, shared objects, templates, hooks, attributes or external configuration are imported.

Git object IDs are computed from fixed bytes. Standard zlib compression writes the three loose objects in memory; a small fixed one-entry index encoder supplies the index. The code does not call path-based Git initialization, repository discovery, checkout, filtering, configuration loading or scripts. Git readers are used only in tests to confirm the ordinary repository/index semantics. The existing snapshot materializer is unchanged.

The semantic manifest stays compatible with the ledger. A separate `qualificationFixtureMaterializationV1` SHA-256 digest covers the semantic fixture digest, fixed directories, modes and every emitted file including generated Git metadata. The result records exact root, repository and Git identities plus bounded node identities, modes, sizes and hashes. These records describe observed initial state, not model qualification or descendant quiescence.

## Anchoring and failure behavior

Creation uses only `mkdirat` and `openat` relative to retained descriptors, with exclusive creation and no-follow flags. Parent/root identities are rechecked, all objects must remain on the held root's device, symlinks and hardlinks are rejected, and no existing node is overwritten. Directory scans use independent descriptor offsets and have a fixed 64-node bound. Generated and read content stays within 64 KiB; only the fixed layout is accepted. File/directory stamps are rechecked around the observation to reject detected concurrent changes. This is a bounded observation, not an atomic filesystem snapshot: it does not prevent a process with the same user ID from mutating the directory after the final check. The owner must preserve its original ownership guards and recheck at later use boundaries.

Any error may leave partial files in the original held directory. The code intentionally neither removes them nor declares a clean/reusable workspace. Repeated materialization rejects a nonempty destination. A later core owner must retain uncertainty and explicitly reconcile effects; this primitive does not infer cleanup from close, Drop or process termination.

## Native-adapter preparation seams

`HeldQualificationParent::from_held_directory(canonical_path, &File)` duplicates an already-held directory descriptor and checks that its physical identity matches the canonical path, its effective owner is the current user, and its mode is exactly `0700`. It does not reopen a path to obtain authority, require the parent to be empty, alter permissions, or establish mount provenance. The native adapter must first authenticate the exact original allocation, mounted image, APFS identity and volume UUID through its retained owner, then retain that owner and the parent descriptor. A saved path or record is insufficient.

`parent.create_private_child(&VolumeCancellation)` exclusively creates the fixed `codeswitch-qualification-fixture` child with descriptor-relative `mkdirat`. The new child must be an empty private directory on the parent's device. An existing file, directory or symlink is rejected rather than adopted. The child and resulting materialized fixture each retain the original parent descriptor; later identity checks verify both descriptors and their parent-to-child relationship. Unrelated parent contents are left untouched. There is no arbitrary child-name input or cleanup/reopen API. If the operation fails after `mkdirat`, the original caller-held parent remains available and the partial child stays in place for reconciliation.

`BoundaryCanariesV1::materialize_with_cancellation(&held, &VolumeCancellation)` and `result.verify_pristine_with_cancellation(&VolumeCancellation)` use the same shared cancellation token as workspace native operations. Checks precede directory/file creation, file mode changes, every write attempt and synchronization, and run throughout the bounded verification loops. Cancellation returns `HelperInterrupted(Cancelled)` without removing partial effects or invalidating the caller's retained handles. It does not interrupt an in-progress filesystem syscall or prove the absence of effects. The existing `materialize` and `verify_pristine` wrappers use an uncancelled token and preserve the original fixed bytes, manifest, Git state and record serialization.

On an error, the caller retains its original parent or destination descriptor. Transient child/file descriptors created inside the failed call may close; the API does not promise to preserve every descendant descriptor. Their partial physical effects remain quarantined under the retained allocation and parent. The native adapter must keep its original volume and parent regardless of outcome and must not retry materialization, reopen/adopt partial descendants, or rebuild an owner from an error or saved history.

The parent checks are observations of exact held identities, not a filesystem lock. Another process with the same user ID can still race a later check or mutation. These seams do not supply execution authority, native qualification, restart adoption, quiescence or release.

## Verification

Ten focused synthetic tests passed: exact ledger-compatible manifest; clean standard Git readers; independent repository/object identities; hostile ancestor configuration; private/empty/root restrictions; no overwrite or Drop cleanup; root and child-link substitution; modified file/mode/Git/extra-node rejection; bounded concurrent verification. The full workspace library suite passed 53 tests with two ignored entry points (including the opt-in real APFS test); strict workspace Clippy with all targets/features and workspace formatting also passed. Tests ran serially on 2026-09-16. The initial compile caught a test-only Git tree-entry drop-order error, which was corrected before these passes; its failure log is retained.

The orchestrator's `qualification_fixture_contract` integration test directly compares the workspace manifest with `SyntheticExperimentFixture::boundary_canaries_v1().manifest()` so future changes to either contract cannot drift silently.

The preparation-control follow-up adds ten tests covering cancellation before mutations and within verification, retained partial state, nonempty parents, exclusive fixed child creation, descriptor/path mismatch, parent/child substitution, and retained result checks after the original wrappers are dropped. All 20 fixture tests passed on the first run; the full workspace library suite passed 63 tests with the same two ignored entry points. Strict workspace Clippy with all targets/features and workspace formatting passed on 2026-09-16. Tests were serialized; this follow-up had no failing attempts and made no real APFS, runtime, provider, Keychain or model calls.
