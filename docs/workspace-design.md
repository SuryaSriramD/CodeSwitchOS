# Workspace and encrypted-volume foundation

`codeswitch-workspace` supplies repository snapshot/provisioning primitives and an encrypted APFS disk-image lifecycle wrapper. It is not exposed through desktop IPC and does not admit real provider work. This increment supports the repository and workspace-storage prerequisites in implementation-plan milestones 1, 5, and 7; native process containment, integration/adoption, and the full beta gate remain separate.

## Repository API and baseline contract

```rust
capture(source: &Path, selected: &[PathBuf], limits: SnapshotLimits) -> Result<Snapshot>
snapshot.verify_source() -> Result<DriftReport>
materialize(snapshot: &Snapshot, destination: &Path) -> Result<ManagedRepository>
```

Capture reads the source HEAD tree through libgit2 object APIs and overlays only the explicitly selected regular files with their current working-tree bytes. Selected tracked deletions are omitted. Selected untracked files are included. Unselected dirty tracked files retain their committed HEAD bytes in the managed baseline. An unborn repository is supported. Staged versus unstaged distinctions are not imported; selection captures current file bytes.

The snapshot records the original HEAD, selected paths, source directory identity, content digest, executable modes, and observed fingerprints for all original tracked and selected paths. It compares observations before and after capture and checks the selected bytes against the final observation. Subsequent verification reports changed HEAD, replaced source root, and changed observed paths. Unselected untracked files and index-only edits are outside that drift scope. The snapshot content digest binds captured bytes/modes and source HEAD; source observations are additional metadata and must be protected by the application's authenticated persistence boundary. Hashing streams the existing serialization format into SHA-256 rather than allocating a second large JSON buffer, preserving existing baseline IDs. Selection counts and captured byte limits are checked before hashing.

Materialization builds a new repository, fresh object database, independent index, and deterministic synthetic root commit. Two repositories materialized from one snapshot have the same baseline commit/tree. The original HEAD is recorded as provenance; original history and Git configuration are not cloned. The output does not use worktrees, alternates, shared object directories, object hardlinks, or a remote. Provisioning happens in a private temporary directory and is published with a no-replace rename. Existing files, directories, or symlinks at the destination are never overwritten.

No Git executable, checkout, credential helper, fsmonitor, textconv, clean/smudge filter, hook, or candidate script is invoked. Blob objects are written directly from supplied bytes, and working files are created directly. Repository initialization disables external templates; the managed repository uses an empty local hook directory. This describes provisioning operations. Future agent-issued Git/build commands require their own runtime authorization and containment qualification.

## Path handling and current limits

- Source file reads use directory-relative `openat` with `O_NOFOLLOW` at every path component, bounded reads, file identity checks, and source-root identity checks.
- Absolute paths, traversal, empty path components, `.git` aliases, control/selected ignorable characters, non-UTF8 paths, excessive depth, symlinks, submodules, and special files are rejected. Symlinks are not dereferenced or copied in this increment. A tracked symlink or submodule blocks capture; support must be explicitly added and qualified before such projects are eligible.
- Executable bits are preserved; files and provisioned roots have private owner permissions. Git does not preserve ACLs, extended attributes, resource forks, or arbitrary filesystem metadata, and this snapshot does not add them.
- Default limits are 32 MiB per file, 256 MiB captured content, and 50,000 files. Oversized or unsupported inputs fail before publication. Default capture is intended for source trees, not arbitrary build products.
- `Snapshot` holds plaintext bytes in process memory. Its serialized contents belong only in encrypted application storage. The caller must materialize under the verified encrypted workspace volume and coordinate one managed writer per repository. The primitive alone does not prove that the caller used that volume or that another host process is confined.

## Encrypted APFS image lifecycle

```rust
WorkspaceVolume::initialize_root(path: &Path) -> Result<()>
WorkspaceVolume::create(app_root: &Path, id: Uuid, size_mib: u64, key: &[u8; 32])
    -> Result<WorkspaceVolume>
WorkspaceVolume::open(app_root: &Path, id: Uuid) -> Result<WorkspaceVolume>
volume.attach(key: &[u8; 32]) -> Result<MountedVolume>
mounted.verify() -> Result<()>
mounted.detach() -> Result<WorkspaceVolume>
WorkspaceVolume::status(app_root: &Path, id: Uuid) -> Result<VolumeStatus>
WorkspaceVolume::reconcile(app_root: &Path, id: Uuid) -> Result<VolumeReconciliation>
```

The wrapper creates an AES-256 encrypted sparse disk image containing APFS. This is encryption of the disk-image container; it does not claim to configure host FileVault. A dedicated random 32-byte volume key is supplied by the caller. Its hex representation, terminated with NUL as required by `hdiutil`, travels through a pipe to `-stdinpass`. Keys are never passed in arguments or retained by volume handles. Application Keychain enrollment/recovery for that dedicated key remains an integration task.

Only a newly initialized private root with an ownership marker is accepted. Each image has a UUID-named container, recorded device/inode identities, a manifest, and an exclusive lifecycle lock. The mountpoint is the stable app-owned `mounted` path inside that container. Reopening validates ownership, filesystem identity, and encryption. Attachment validates the exact image/mount mapping through `hdiutil info -plist`, APFS filesystem type/device/mountpoint through `diskutil info -plist`, and a recorded APFS volume UUID. For mounted images, encryption is checked using the live `image-encrypted` flag: this host's `hdiutil isencrypted` can return busy when DiskImages holds the backing file open.

An already mounted image can be reclaimed only when its exact image, owner, mountpoint, and volume identity match. `MountedVolume::verify` repeats those checks. Detach revalidates identity and invokes ordinary `hdiutil detach` for that matched device; it never uses force. The caller must stop all managed writers first. Drop does not detach automatically. If a command succeeds but identity checks fail, the wrapper leaves the device for explicit reconciliation rather than guessing a device to detach.

### Helper deadlines and durable lifecycle states

Existing methods use safe defaults. `create_with_options`, `open_with_options`, `attach_with_options`, `verify_with_options`, `detach_with_options`, and `reconcile_with_options` accept `&VolumeOperationOptions`: a total operation timeout, a per-helper combined stdout/stderr byte bound, and a cloneable `VolumeCancellation`. Defaults are 60 seconds and 4 MiB; accepted limits are greater than zero through 300 seconds and 1 byte through 16 MiB. Calling `cancel()` on the shared cancellation handle interrupts helper supervision. A new total deadline is created for each public operation, shared by all its helper invocations.

Stdout and stderr are drained nonblockingly with bounded read quanta. Limits include discarded stderr. Input is a fixed 65-byte nonblocking pipe write for the NUL-terminated key. A helper deadline, cancellation, or excessive output terminates its dedicated process group while its leader is still owned/unreaped. Delayed reaping is handed to a background reaper, so the operation does not block on a synchronous wait or inherited pipe handles. A successfully exited helper may have handed a disk to an OS service; its process group is not killed on success. Helpers' stderr and stdin are never included in errors. Errors report a fixed interruption kind or the verb, exit code and signal.

Each create/attach/detach records and synchronizes its operation UUID and pending state **before** invoking `hdiutil`. Successful validation records `detached` or `mounted` and clears the pending operation. A helper error or failed postcondition records `reconciliation_required`; a process crash can leave `creating`, `attaching`, or `detaching`. Operation IDs are preserved if completion publication fails. Ordinary open/use rejects unresolved operations.

`status` reads durable metadata without launching a helper. A held volume/mount handle exposes `durable_status()` without competing for its own exclusive lease. These values describe persisted authority, not an independently verified live-device state. `reconcile` only inspects exact image ownership, registered image identity, encryption, mountpoint, filesystem and APFS UUID, then records the observed settled state. It never creates, attaches, detaches or deletes an image. An interrupted create with no recorded successful-create image identity remains unresolved; a file that happens to exist at the intended path is not adopted. Version-1 manifests are upgraded only after identity verification. Reconciliation may itself time out and leaves the prior pending state intact.

The wrapper does not configure native execution restrictions. Encrypted storage is readable while mounted, and a separate native boundary must control original/sibling paths, credentials, caches, hooks, MCP/tools, detached children, and networking. Remaining lifecycle work includes full process/power-loss and busy-writer qualification, authenticated operation/image identity recovery policy for unresolved creation, backup/restore identity migration, clean install/uninstall, and coupling shutdown to actual process and workspace leases. The helper budget does not promise a deadline for stalled kernel/filesystem I/O. Mounted-image backup is not implemented.

## Verified scope

On the Apple Silicon development host:

- **16 ordinary tests passed.** The original repository/path/ownership tests remain, plus streaming-hash compatibility, helper deadlines, cancellation, combined output limits, inherited-pipe handling, process-group cancellation, unknown-create refusal, durable operation IDs, failed completion publication, and restart state after a synthetic child is actually killed by SIGKILL. That last test checks signal 9 and the durable pending detach intent; it does not attach a disk image.
- **The opt-in live APFS fixture passed again after the helper/lifecycle changes.** It created one 256 MiB encrypted sparse image using a generated fixture key, wrote/synchronized a synthetic marker, detached, checked that the marker was not visible in backing image bytes, rejected a wrong key, required reconciliation after that failed attach, reopened at the same path/volume UUID, verified data, reclaimed an exact matching mount after handle loss, and detached. This is handle-loss and failed-attach reconciliation, not a simulated power failure or sandbox containment test.
- `cargo clippy -p codeswitch-workspace --all-targets -- -D warnings` and formatting checks passed.

The latest successful fixture was retained under `/var/folders/xc/s78np0812b12p6338l0ndvsm0000gn/T/codeswitch-apfs-fixture-wP0Cdf`; its key was zeroized after the test. Logs are `/tmp/codeswitchos-workspace-apfs-lifecycle.log` and `/tmp/codeswitchos-workspace-lifecycle-test.log`. The earlier successful fixture under `codeswitch-apfs-fixture-1w8E0M` records only the prior implementation. No original user repository, provider credential store, or unrelated mounted image was modified. The synthetic crash-child test is an internal ignored entry point; ordinary tests launch it explicitly with their own generated directory.

Run fixture-only checks deliberately; ordinary unit tests skip the disk-image test:

```sh
CARGO_TARGET_DIR=/tmp/codeswitchos-target cargo test -p codeswitch-workspace
CARGO_TARGET_DIR=/tmp/codeswitchos-target cargo test -p codeswitch-workspace \
  encrypted_apfs_fixture_roundtrip -- --ignored --nocapture
```

Primary implementation references: [libgit2 repository initialization](https://libgit2.org/docs/reference/main/repository/git_repository_init_ext.html), [direct blob creation](https://libgit2.org/docs/reference/main/blob/git_blob_create_from_buffer.html), and [commit creation](https://libgit2.org/docs/reference/main/commit/git_commit_create.html). The `hdiutil` flags and NUL-terminated stdin contract were checked against the installed macOS `man hdiutil` and `hdiutil create/attach/detach/isencrypted -help` output.
