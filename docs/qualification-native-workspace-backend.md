# Native experiment workspace backend

This Rust-only adapter connects the [experiment journal](qualification-experiment-workspace.md) to dedicated experiment key enrollment, original retained volumes and the fixed synthetic fixture. It supplies physical preparation interfaces. It exposes no renderer start command, runtime/provider/model launch, qualification enrollment, cleanup, detach, capacity release or restart adoption. Development tests inject key/volume boundaries; they do not invoke Keychain or APFS.

## Construction and authority

`NativeExperimentResources::from_application_owner(application_directory, application_lock)` takes a trusted Rust application-data path and an already-cloned actual application-lock file. Construction is infallible and does no IO. The file must come from the application's original held ownership lock. A matching file path or generic keepalive is not independent proof of that ownership.

`ExperimentWorkspaceService::begin_native(session, fresh_permit, resources)` consumes the unique fresh reservation permit and returns an opaque `NativeExperimentWorkspaceOwner`. The production backend and its platform implementation are private. Callers cannot extract or directly invoke them through the public backend trait. The owner exposes only the journal's `record`, `persistence_pending`, `advance`, `stop_token`, `request_stop`, and path-free in-memory `facts`. It cannot be cloned, deserialized or reconstructed from history.

The journal authenticates the exact Store, original core, reservation receipt, experiment/volume/workspace IDs and candidate/fixture digests before every effect. Its dispatch gate remains held through the callback; no SQLite transaction remains open. The adapter never calls Store or core services from a callback. Candidate fields remain intended metadata and previously measured file identities. Preparation does not derive a native permission profile from them, launch those files or claim that their effective configuration is qualified.

## Fixed sequence and retained state

After durable `AllocationStarted`, one allocation callback:

1. Opens and retains the original application directory, requiring a canonical absolute current-user directory with mode `0700`. The supplied `application.lock` descriptor must match the path's regular, single-link, current-user file on that device. Group/world write permission is rejected; group/world read permission is allowed for compatibility with the existing nonsecret application lock.
2. Observes host free space through the held directory. This is an observation, not disk allocation or a quota. A reported value below the 256 MiB policy reservation rejects preparation.
3. Creates the fixed `qualification-experiment-volumes` child exclusively beneath the original parent descriptor. Existing children are rejected. The root marker retains the workspace library's existing private format; its original file descriptor and exact bytes/identity are retained and rechecked.
4. Starts one add-only dedicated experiment key enrollment, bound to the exact experiment/volume IDs and reservation digest. The worker receives an `Arc` retaining the actual application-lock file. A late completion keeps that lock even after the original adapter is dropped.
5. Uses only the original newly generated key from an exact Added result to create the reserved 256 MiB volume through the retained API. `Added` supplies key material, never authority: the already-durable `AllocationStarted` authorizes this fixed key-plus-create sequence. There is no separate post-key journal state in this slice.

The allocation observation is committed only after the original detached-volume result is held and checked. After durable `PreparationStarted`, one preparation callback consumes that original volume through retained attach, verifies its original mount, opens and pins the mount directory between native checks, exclusively creates the fixed private fixture child, and materializes/verifies `BoundaryCanariesV1` with shared cancellation. The original mount, directory descriptors, parent, child and sealed fixture remain in backend fields. No production snapshot, capture or assignment binding is fabricated.

Root, key, volume, mount and fixture resources are staged before subsequent fallible work. An attach failure retains the consumed original volume inside its opaque failure object. Other partial failure objects remain owned by the backend. Transient local descriptors can close on failure; original anchors and all observable physical effects remain quarantined. Drop does not delete, detach, settle or replenish the durable reservation.

## Root identity and path limits

`ExperimentVolumeRoot::create_from_held_parent` is a separate workspace primitive using exclusive `mkdirat`/`openat`, no-follow flags, current-user private modes, original parent/root descriptors and an original marker descriptor. It never opens an existing root as a fresh owner. Marker verification reads the identity-checked descriptor, compares metadata before and after, and checks its final directory-relative identity. An equal-byte replacement is rejected.

`ExperimentVolumeRoot::create_volume_retained` passes a clone of that exact verified root descriptor and original marker into the retained volume initializer. The legacy path-based API remains unchanged. The adapter keeps the original root while native operations run. Native macOS helpers still take paths; pre/post checks are bounded identity observations, not protection against arbitrary same-user path races or proof of runtime containment.

## Stop, deadlines and persistence failures

One 60-second total preparation budget starts at the first allocation callback and persists across journal turns and acknowledgment retries. Key enrollment is capped at the smaller of ten seconds and the remaining budget. Create, attach and native mount checks receive the remaining budget and the original shared `VolumeCancellation`.

One retained deadline worker signals that same cancellation token at expiry, allowing root/fixture mutation checkpoints to stop between filesystem calls even when an earlier call exceeded the deadline. It creates no per-check threads. Completion or Drop wakes it without joining. The retained volume APIs check cancellation at entry and helper boundaries; their local container, lease and manifest steps can finish before the next checkpoint. Required uncertainty publication may also occur after cancellation. This does not promise that every later filesystem write stops at the deadline. A filesystem syscall already in progress cannot be interrupted, and helper exit does not establish absence of OS-service effects. Boundedness claims apply to polling/helper supervision and the explicitly cooperative root/fixture checkpoints.

All adapter errors and contained panics cancel the original token and permanently abandon pending key enrollment. This includes Stop racing a pending key poll before its wait. Late Added observations remain historical and cannot supply a consumable key. An already-consumed key is still only an owned resource; it grants no later action authority.

The journal retains exact immutable pending observations and original resources across commit/acknowledgment failures. Retrying `advance` flushes that exact record and never repeats a key add, create, attach or materialization. A changed core cannot publish or continue preparation. Saved history cannot reconstruct the owner. Prepared evidence remains distinct from native runtime qualification and quiescence.

## Verification

Eight root tests cover descriptor/marker identity, fixed exclusive creation, cancellation and partial failures, panic retention, parent substitution and equal-byte marker replacement. Thirteen adapter tests use private synthetic key/volume implementations while exercising real root and fixture filesystem code. They cover journal ordering, lost acknowledgments, retained failures, shared Stop, total budget propagation, late key completion with a real advisory application lock, changed-core fencing and original-resource refusal after replacement.

Isolated component verification passed 84 workspace library tests, 25 journal/adapter tests, ten reservation-ledger tests, three reservation-view tests and the cross-crate fixture-manifest test. Three ignored entrypoints include the opt-in native APFS test and two crash-child helpers exercised by their parent tests. Strict Clippy for workspace and orchestrator across all features/targets passed. These checks do not establish actual Keychain, APFS, provider or runtime qualification; assembled verification remains separate.
