# Workspace storage provisioning service

`crates/orchestrator/src/workspace_storage.rs` connects the existing SQLCipher `CoordinatorService` store to dedicated app-owned Keychain keys and the APFS workspace-volume lifecycle. The production backend invokes `codeswitch_storage::app_key` and the actual `WorkspaceVolume` APIs. This is a trusted Rust integration foundation; it has no desktop IPC or provider entry point. Every returned snapshot has `execution_eligible: false`.

## API

```rust
let storage = coordinator.workspace_storage(app_owned_root)?;
let result = storage.execute(&core_session, &command, &VolumeOperationOptions::default())?;
let current = storage.snapshot(volume_id)?;
```

`WorkspaceStorageCommand` contains a bounded command ID, expected projection revision, local-user actor, and one operation:

- `Provision { volume_id, size_mib }` starts a new enrollment.
- `Recover { volume_id }` observes existing enrollment and reconciles an admitted creation; it does not create a key or image.

The root is trusted application configuration, not a command-controlled path. Its parent must already exist and be private; path aliases are resolved through the parent, and a symlink/file at the root is rejected. The host must hold its cross-process application lock before constructing or calling the service. The public method requires the current `CoreSession` and a durable lifecycle permit. Lifecycle intent and every unreleased writer reservation exclude each other through two-sided transactional guards. The process-wide provisioning mutex additionally serializes same-process calls, and stage records retain compare-and-swap checks. A separate cross-process operation lock spans helpers without holding the SQL dispatch gate. Run this synchronous API away from the UI thread.

`workspace_storage_with_backends` and `WorkspaceStorageService::with_backends` accept trusted `WorkspaceKeyVault` and `WorkspaceVolumeBackend` implementations for deterministic tests. Backends are Rust traits, never serialized configuration or data accepted from IPC.

## Dedicated key custody

The production vault uses the fixed service `dev.codeswitchos.desktop.workspace-volume` and canonical account `volume-v1:<volume UUID>`. It rejects any other service or account format before accessing Keychain. This differs from the database key's service/account and never addresses a provider credential store.

Key bytes are held in `Zeroizing<[u8; 32]>` and passed directly to the volume API. They are not serialized into projections, events, receipts, exports, or diagnostics. A domain-separated SHA-256 binding fingerprint is stored privately in the encrypted projection to detect an unexpected replacement of the dedicated random key. Public snapshots and event payloads omit that fingerprint. The production backend reports fixed `Missing`/`Unavailable` categories; raw Keychain/backend diagnostics never enter application records.

Creating a missing key is permitted only before a key binding or creation intent has been recorded and after the physical volume slot is observed vacant. Once a binding exists, every retrieval uses `create_if_missing = false`. Once any image may exist, the service never enrolls a replacement key. A pre-existing image without matching durable enrollment fails closed before any key lookup, even if the volume's own manifest appears app-owned.

## Durable state and receipt contract

A successful first provision retains four storage-projection transactions, enclosed by separate lifecycle intent/start/completion records:

1. **Enrollment intent:** records the volume identity, root, size, request digest and active command before Keychain access.
2. **Key ready:** records the key binding after successful retrieval/enrollment.
3. **Create intent:** durably marks that creation may have started before calling the APFS backend.
4. **Final receipt:** records ready or blocked state and the exact command result after the backend outcome.

Each transaction atomically records its projection and event. Stage revisions are visible through `snapshot`; a normal revision-zero provision returns revision four. Internal stage command IDs are reserved, bounded hashes of the public command ID. The admission receipt permanently binds the original request, including its root and expected revision. Changing input under the same command ID fails before effects. The final receipt returns the original snapshot on an exact duplicate without consulting Keychain or repeating volume creation.

An interrupted effect command cannot obtain another effect permit. Explicit `Recover` with the current revision observes existing state and reads only the existing key; it never generates a replacement key or issues another create. Even an apparently vacant slot after an admitted create remains uncertain. A final receipt remains exactly replayable as metadata without helper access. After a mutating operation reached `Started`, successful recovery observations can update storage metadata but cannot clear the separate lifecycle fence until qualified helper-quiescence evidence exists. Legacy unresolved pre-fence intents are treated conservatively too.

Recover uses the workspace layer's identity-checked, read-only reconciliation. It cannot attach, detach, delete, or recreate an image. It requires the existing key to match its binding, registered app-owned volume metadata, and a settled detached/mounted observation. A blocked command has a stable final receipt; retrying that same command returns the same blocked result. After resolving the cause, issue a new `Recover` command with the current revision. Recovery can supersede an interrupted older command; the superseded request cannot later redispatch an effect.

Missing/replaced keys, occupied slots without enrollment, unavailable backends, and uncertain creation outcomes remain explicit blocked states. Storage readiness is distinct from native execution eligibility, and this service never acquires a provider writer lease or publishes a mount path for execution.

## Production glue and current limits

`MacWorkspaceKeyVault` calls the real Security.framework-backed key helper. `ApfsWorkspaceVolumeBackend` validates existing roots through `WorkspaceVolume::validate_root`, creates a root only when absent, invokes `create_with_options`, reads durable status, and invokes `reconcile_with_options`. It uses the existing volume helper deadlines/cancellation/output limits and volume lifecycle lease. Those helpers retain uncertain metadata rather than guessing a device to detach.

Already-cancelled requests or invalid helper budgets fail before key enrollment. Cancellation/deadlines inside `hdiutil`/`diskutil` are handled by the workspace layer. A platform Keychain call itself is synchronous and is not interrupted by the helper cancellation token; foreground Keychain UX and shutdown coordination need packaged-app qualification. Holding the application's cross-process lock is a caller contract, as for the existing `CoordinatorService`.

This increment does not mount/unlock a workspace for a runner, materialize repositories from the service, enroll keys through desktop IPC, migrate a moved/restored root, repair an unknown create, or qualify native containment. Remaining integration gates are packaged Keychain enrollment/missing-key/lock/recovery UX, coordinator-to-volume mount lifetime, actual per-workspace writer leases, encrypted snapshot/materialization routing, and coordinated application/database/image crash and backup recovery. No provider credential/cache reads or provider settings changes are part of this service.

## Upstream capture persistence and restart recovery

The implemented [capture archive service](workspace-recovery-plan.md#1-implemented-encrypted-capture-archive) supplies encrypted baselines for later materialization. It now journals the exact user request before source capture and stages the complete ordered archive manifest before publishing encrypted chunks. Capture metadata, baseline selection and pending-journal settlement commit atomically. The fixed pending index supports bounded startup discovery without scanning a source repository or blob directory.

A restarted desktop restores the original request descriptor under its new core and application lock. Explicit retry authenticates only the exact listed chunks; changed source files and a different UI selection cannot change the original command. Complete publications recover without source access. Incomplete captures receive a durable `Interrupted` outcome and require a new user capture command; unknown database/read outcomes preserve the original pending request. Existing receipts never select an older baseline again.

This is capture recovery, not a mounted-volume handle or writer lease. Provision/unlock/materialization desktop ownership, edited-tree recovery, remount proofs, helper quiescence and coordinated database/blob/image backup remain separate work. Capture's focused verification passed 21 archive tests, 4 broker integrations and all 15 desktop library tests, plus scoped Clippy; the log is `/tmp/codeswitchos-capture-restart-tests-20260916.log`. These use synthetic keys and repositories, with real SQLCipher/BlobStore process-exit boundaries; they do not establish live Keychain/APFS or packaged-native qualification.

## Validation evidence

All **13 new service tests passed** using generated directories, SQLCipher fixture databases, fixed synthetic keys, and injected trusted backends. Coverage includes:

- Correct dedicated namespace and key separation, with durable stage visibility from a second Store handle before key and volume effects.
- Exact duplicate receipts, changed-input/cross-volume command reuse rejection, stale revisions, and simultaneous requests through separate Store handles.
- Key unavailability before creation, missing/replaced keys after creation, occupied images without enrollment, and no raw key serialization.
- Simulated interruption immediately after key enrollment, before the volume effect, and after a completed volume effect; reopening the store preserves the appropriate intent and never repeats create.
- Stable receipts for uncertain outcomes, recovery supersession, invalid authority/budgets, and cancellation before admission.
- Production namespace rejection and app-owned root/slot inspection without accessing Keychain or creating an image.

The service's interruption tests inject Rust panics around synthetic backend effects; they are not process-kill or power-loss qualification. Existing workspace tests separately cover a real SIGKILL after a durable lifecycle intent and a live APFS fixture. Neither is relabeled as proof of this complete provisioning flow. No live Keychain fixture or new APFS image was used for these service tests.

Final checks also passed for both complete crates: **50 orchestrator tests and 16 workspace tests**, with the two workspace opt-in/internal entry points excluded from ordinary test discovery. Targeted Clippy with `-D warnings` and formatting checks passed. Combined log: `/tmp/codeswitchos-workspace-service-fulltest.log`; targeted log: `/tmp/codeswitchos-workspace-service-test.log`. Run:

```sh
CARGO_TARGET_DIR=/tmp/codeswitchos-target cargo test -p codeswitch-orchestrator --test workspace_storage
```

## Current lifecycle-fence checks

The 13 storage integration tests were rerun after current-core lifecycle admission became mandatory, together with 10 managed-workspace tests and 40 library tests. Recovery fixtures now distinguish observed ready metadata from permission to create, mount or reserve a writer. Interrupted key enrollment can retrieve the same existing key but cannot automatically create a volume. Ordinary observation retries can settle only when no earlier mutating uncertainty remains. See [the recovery plan](workspace-recovery-plan.md#3-implemented-core-allocation-records-and-writer-fences) for liveness-lock limits, whole-volume allocation scope and remaining native qualification. No live Keychain/APFS actions were used in this revalidation.
