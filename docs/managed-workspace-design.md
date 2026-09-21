# Managed workspace preparation

## Implemented boundary

The trusted Rust core can now retrieve an existing enrolled volume key, hold the corresponding mounted volume, and prepare independent repositories from a previously captured `Snapshot`. Worker and integration repository paths are generated from workspace UUIDs beneath the verified mounted root. The API does not accept a destination path in a command.

This joins the encrypted volume and snapshot primitives to durable orchestration. It does not grant writer authority, qualify a provider, authorize inference, or claim that a previously observed mount remains live after a handle is dropped.

Implementation: [managed_workspace.rs](../crates/orchestrator/src/managed_workspace.rs). Tests: [managed_workspace.rs](../crates/orchestrator/tests/managed_workspace.rs).

## Trusted API and lifetime

The application constructs `ManagedWorkspaceService` with its configured private storage root. `CoordinatorService::managed_workspaces` selects the production Keychain/APFS backends. `with_backends` exists for trusted Rust fixtures. Neither constructor nor its backend traits are exposed as desktop IPC.

1. `mount(&CoreSession, &MountCommand, &VolumeOperationOptions)` returns a `MountResult` containing a durable observation and, when mounted, a `ManagedVolume`.
2. `ManagedVolume::prepare(&CoreSession, &PrepareWorkspaceCommand, &Snapshot, &VolumeOperationOptions)` returns a durable repository observation and a `PreparedWorkspace` when the exact baseline is verified.
3. `PreparedWorkspace::root()` provides the actual repository path for a separately admitted dispatcher. `verify_identity()` checks the retained directory, current volume, and mount generation without claiming that executed work still matches the original baseline.
4. Retain both the mounted volume and the borrowing repository handle for the entire separately admitted execution. The Rust borrow prevents dropping the mounted handle while the repository reference is in use.

The production mount holds `MountedVolume`'s exclusive lifecycle lease. Directory descriptors pin the observed roots. Identity checks include canonical path, inode, creation time, device, and private directory mode; the durable repository identity uses the volume UUID plus inode and creation time so a legitimate remount can change its device number.

The host must hold its cross-process application lock. These public entrypoints now also require the current core session and acquire durable lifecycle intent before calling helpers. Every unreleased overlapping writer reservation blocks the operation, including prepared and unadmitted work; unknown allocation scope excludes all writers. Reservation, admission and dispatch checks guard the lifecycle revision in the opposite direction. Native lifecycle helpers run outside the SQL dispatch gate with a separate held operation-liveness lock. See [workspace recovery plan](workspace-recovery-plan.md#3-implemented-core-allocation-records-and-writer-fences) for exact transitions, allocation scope and pending quiescence qualification.

Drop releases handles and never detaches a volume. This package introduces no force-detach operation or arbitrary device operation. Explicit stopped-writer shutdown, durable detach coordination, and backup orchestration remain separate work.

## Managed admission preflight

The borrowed `ManagedWorkspaceExecution` now supports two core-only steps. `preflight(options)` performs the bounded native mount observation before the shared dispatch gate is acquired and returns an opaque `ManagedWorkspacePreflight` borrowing that exact execution handle. It records the enrollment, mount and repository revisions and is neither Clone nor deserializable. Another wrapper over the same prepared repository cannot use it.

`verify_scope_current(preflight, store, binding, physical_scope, options)` runs beneath the gate without native helpers. It checks the exact handle, current enrollment/mount/repository projections, held image and root identities, directory descriptors, paths, ancestry and admitted physical scope. Production `MountedVolume::verify_local_identity` supplies the image/mount checks without invoking `hdiutil` or `diskutil`; trusted synthetic mount backends must provide a separate helper-free check too.

`ManagedWorkerAdmission` obtains fresh preflight evidence for prepare/admit and launch verification, before claim, and before every transport chunk. Once the gate is held, it also rechecks current core, plan, account, profile, context, policy/capacity and lifecycle exclusion. Admission and claim keep their transactional revision guards; each continuing write holds the returned dispatch guard through actual input IO. Changes made while native observation is blocked are therefore checked before sending input. The existing public `verify` and `verify_scope` retain full native observation and are not called by the guarded admission path.

The borrowed volume/repository handles and bounded cancellation options remain alive through dispatch. Preflight does not authorize execution, prove pristine content, establish helper/runner quiescence, or qualify native containment. Local filesystem identity checks still run under the dispatch gate. Edited-tree recovery, remount proof and uncertain-effect fence release remain separate requirements.

## Key and mount recovery

`WorkspaceStorageService::existing_verified_key` accepts only a ready, unblocked enrollment at the requested revision. It requests the dedicated Keychain item with `create_if_missing = false` and compares its domain-separated fingerprint with the enrolled binding. Missing, changed, or unavailable keys prevent unlocking and receipt replay. Key bytes remain in a zeroizing buffer and never enter events, projections, command digests, or repository metadata.

A mount intent commits before an attach can start. Intent and completion commits guard the enrollment revision inside the storage transaction. Repository commits similarly guard both mount and enrollment revisions; changed enrollment fences existing handles. The command ID, exact input digest, enrollment revision, app root, and volume identity are durable. The underlying volume primitive additionally journals each external helper operation.

An interrupted command observes/reconciles the existing image and can reclaim an already mounted exact match. It never repeats attach automatically. Explicit recovery can record observed detached state. After a previously mutating operation started, that observation alone cannot clear its lifecycle fence or authorize a fresh attach; independent helper-quiescence proof is still required. Uncertain identities remain blocked. A receipt recreates no live authority by itself: replay must obtain a new observed mount handle and verify its exact identity. Superseded receipts cannot restore old handles.

## Repository materialization and recovery

Commands bind project, optional worker assignment, workspace kind, volume UUID, snapshot content ID, and a digest covering the complete captured snapshot, including source observations and selected paths. The snapshot verifies its own bytes before intent admission. Preparation does not reread the user's original repository. Source drift checks belong to the caller's baseline selection/approval flow.

A durable materialization intent precedes repository creation. Creation uses the existing raw-object, independent-repository primitive, with atomic no-replace publication beneath the mounted root. Each workspace has its own index and object storage. No original or sibling metadata is shared.

After uncertainty, recovery inspects the destination without another materialization attempt. A complete published baseline can be verified and observed; absence is recorded separately. Neither observation releases a fence for a prior uncertain mutating operation. A fresh create remains blocked until independent quiescence and reconciliation are established. Partial, occupied, changed, redirected, or replaced output remains untouched and unavailable. Once a published repository identity has been recorded, its disappearance never permits replacement under that identity.

`reopen_baseline` is read-only. It validates the snapshot-bound manifest, deterministic baseline commit/tree/blob contents, HEAD, index, and all working files. It rejects foreign Git stores, alternates, hardlinks, symlinks, special files, conflicts, changed content, and extra files. An in-memory object reader accesses the local object directory without repository/config discovery. File enumeration uses directory descriptors with entry/byte limits; content reads retain no-follow path checks. No checkout, hooks, filters, config includes, source reads, or object writes are performed by reopen.

Reopen currently requires a pristine baseline. Reopening a workspace after legitimate worker edits needs the later execution/result and drift-reconciliation flow. This package does not label a modified workspace as ready merely because its baseline manifest still exists.

The caller must retain the captured snapshot in encrypted application storage if it needs to recover after process restart. This package persists its exact identity, not another copy of potentially large source bytes.

## Verification and limits

Ten ordinary orchestration tests use synthetic Keychain/mount backends and actual Git repositories. They cover committed intent before effects, independent worker/integration repositories, source preservation, exact receipt replay, changed keys and identities, interrupted publication/confirmed absence, read-only reopen rejection, competing Store handles, and enrollment changes fencing held repositories. The original preparation increment also passed sixteen ordinary workspace tests. The ordinary tests do not mount a live APFS image or access the user's Keychain.

A historical opt-in native fixture passed after the preparation increment's guarded-commit changes on 2026-09-16, before the later lifecycle/preflight changes:

```sh
CARGO_TARGET_DIR=/tmp/codeswitchos-target node scripts/native.mjs cargo test -p codeswitch-orchestrator --test managed_workspace native_managed_apfs_repositories_roundtrip -- --ignored --nocapture
```

This fixture uses an in-memory random dedicated key, real SQLCipher enrollment, a real encrypted 256 MiB APFS image, two worker repositories and an integration repository from one capture, database/handle reopen, exact baseline verification, stable path/UUID/inode, and verified non-force detach. The final run completed in 6.50 seconds. It accesses no Keychain, provider, or user repository. The detached synthetic fixture remains at `/var/folders/xc/s78np0812b12p6338l0ndvsm0000gn/T/codeswitch-managed-apfs-4WxRHN`, volume `e088e90c-884b-4468-ac46-9fca2378384b`. An earlier passing fixture at `/var/folders/xc/s78np0812b12p6338l0ndvsm0000gn/T/codeswitch-managed-apfs-FivQKr` was also verified detached.

At that preparation increment, targeted tests for managed preparation and workspace enrollment passed (10 + 13), and Clippy with all targets/features and warnings denied passed for the workspace/orchestrator crates. Source formatting checks passed.

Remaining qualification includes the integrated native Keychain/desktop journey, process-level mounted-volume recovery, power-loss persistence, live qualification of dispatcher/writer integration, containment against hostile concurrent processes, post-execution drift recovery, controlled detach, consistent workspace backups, and performance on production-size repositories. Helper deadlines/cancellation apply to volume helper calls; repository work is bounded by snapshot/file limits and has no mid-materialization cancellation API yet. All returned records keep `executionEligible: false`.

## Lifecycle-fence revalidation

The current-core signatures and mandatory wrappers were rechecked with 10 managed integrations, 13 storage integrations and 40 library tests, including 10 new lifecycle/allocation cases. Earlier live APFS evidence above predates this change; no new live native fixture was run. The service still returns storage handles and `executionEligible: false`, and does not provide an edited-workspace reopen or a qualified uncertain-helper fence release.

## Preflight revalidation

The 3A.1 increment passed 42 orchestrator library tests, 67 admission integrations, 10 managed integrations, 13 storage integrations and 19 workspace library tests (151 focused tests; three native fixtures ignored). New tests pause a synthetic mount observer while a separate SQLCipher Store commits and revokes a profile, then prove claim/write revalidation rejects revoked authority. They also reject a preflight from another wrapper, a changed repository revision and actual directory replacement without another native helper call under the gate.

Workspace library Clippy and scoped formatting/diff checks passed. Scoped orchestrator Clippy encountered an unrelated capture-journal warning; the later fix was not rerun in this scoped verification. The combined test log is `/tmp/codeswitchos-admission-preflight-20260916.log`. This is focused fixture evidence, not an updated full aggregate or live Keychain/APFS/provider qualification.
