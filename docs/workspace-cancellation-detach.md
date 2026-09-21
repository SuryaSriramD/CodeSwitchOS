# Original-intent cancellation and controlled detach

This increment adds two bounded core paths: cancel an authenticated lifecycle intent that never started, and detach an already-safe live managed volume. Neither path proves general native quiescence, releases a writer, activates an edited workspace, or reopens a volume after restart. The [desktop original-intent broker and recovery controls](desktop-workspace-intent-recovery.md) now expose the first path for authenticated current approved assignments. Desktop consuming-detach ownership and controls remain pending.

The broader dependencies remain in the [workspace recovery plan](workspace-recovery-plan.md). Existing [edited inspection](../crates/orchestrator/src/workspace_inspection.rs) and [durable observation](../crates/orchestrator/src/workspace_observation.rs) remain evidence-only.

## Original intent cancellation

`WorkspaceLifecycleService::inspect_recovery(session, operation_id)` returns a bounded advisory classification and current revisions. `OriginalUnstartedIntent` means that the original intent receipt is intact and its operation lock was available during that read. It does not guarantee that a later cancellation will succeed. Target metadata, physical identity, writers and revisions are checked again by the mutation.

`cancel_unstarted(session, &CancelUnstartedLifecycleCommand)` accepts an exact command ID, operation ID, operation revision and lifecycle-registry revision. Commands are trusted Rust values, not deserializable authority from the renderer.

Cancellation requires all of the following:

- The current core session and exclusive operation-owner lock.
- The original revision-1 `Intent`, its immutable mutation origin and exact `lifecycleIntent` command receipt/event.
- No `Started` transition, recovery revision, observation-only claim, uncertainty requirement or prior effect evidence.
- The original target metadata revisions/digests and physical scope, with no overlapping unreleased writer. A missing physical scope conservatively excludes all unreleased writers.

One SQLCipher commit writes the cancellation receipt, changes the operation to `Settled`, and removes only its lifecycle-registry entry. Execution and target revisions guard that commit. The original operation/claim/core provenance is retained; the cancellation receipt separately identifies the current cancelling core. No execution result or writer release is produced.

A fresh core may cancel an intact original intent after its previous owner ends. Acquiring a lock or observing owner death alone is insufficient. Recovered `Intent` records and all `Started` or uncertain operations remain fenced. Exact duplicate commands return their original authenticated cancellation receipt without repeating a mutation; changed input under that command ID is rejected. A cancellation receipt remains historical after subsequent core changes.

## Consuming detach of a live volume

`ManagedVolume::detach(self, session, &DetachWorkspaceCommand, options)` consumes the existing held mount. The command binds its volume ID, mount revision and lifecycle-registry revision. It does not accept renderer-supplied native identity or proof. The sealed `DetachableWorkspaceMount` implementation invokes the existing non-force native detach primitive; external implementations cannot fabricate its completion.

Before native IO the service verifies enrollment, the held directory/mount and physical scope, allocation/volume UUID consistency, current core, and absence of overlapping lifecycle work or unreleased writers, including `Prepared` and `Unknown` writers. It acquires the stable lifecycle operation and records `Started`. A guarded atomic commit then writes the exact detach `Intent` and mount transition. Native observation runs outside the Store dispatch gate; the gate encloses only local identity checks and the intent commit.

All repository/execution borrows must end before consuming the volume. Its mounted-directory descriptor is dropped before the non-force unmount so the service's own directory hold does not make that operation busy. The lifecycle owner lock remains held. On successful native detach the returned volume/image ownership lease remains held across the final observation commit and the outer lifecycle settlement attempt. If settlement fails, dropping that lease releases only the OS ownership lock; the durable unresolved lifecycle fence stays in force.

The service then commits an exact `ObservedDetached` record and mount transition, followed by lifecycle settlement. `managed_detach_receipt(store, session, command)` reads the historical result without invoking a helper. It authenticates the detach command/event and, before reporting `lifecycle_settled: true`, the exact outer settlement receipt. A cached phase flag is insufficient. Every receipt reports execution unavailable.

## Failure and restart behavior

| Durable boundary | Allowed interpretation and next step |
| --- | --- |
| Original revision-1 intent; owner ended before `Started` | Guarded original-intent cancellation may succeed. |
| `Started`, even if the inner detach intent never committed | Remains uncertain; original-intent cancellation is refused. |
| Detach `Intent`; native error, interruption or core change | Native completion is unknown. Keep the lifecycle fence; never redispatch the original command. |
| `ObservedDetached`; outer settlement failed | Historical detach observation is available with `lifecycle_settled: false`. No automatic settlement, reattach or replay. |
| Detach observation and outer settlement committed | Exact history is readable. The consumed mount does not become a new executable handle. |

The same command never repeats native detach. An uncertain final commit can return only its exact already-committed result; otherwise it fails closed. A new core can inspect receipts but cannot reconstruct the consumed native handle or release an unresolved fence from metadata. User files are not reset, checked out, deleted or rewritten by this path.

## Evidence and remaining work

Focused tests use encrypted Stores, real temporary directories and a sealed synthetic detach backend. They cover original/recovered intents, owner exclusion, stale cores and metadata, Prepared/Unknown writer rejection, intent-before-IO, Store progress during external work, exact history, cached-evidence corruption, and native/commit/outer-settlement uncertainty. These component tests do **not** establish actual APFS detach behavior, native helper containment, Keychain availability or packaged recovery qualification.

A separate opt-in [native fixture](verification/parallel-context-recovery-integration-20260916.json) subsequently passed real encrypted APFS provisioning, three independent repositories, exact baseline reopen and journaled consuming non-forced detach with an authenticated historical receipt. It used a synthetic in-memory key. It does not establish Keychain enrollment, escaped-descendant quiescence, edited activation/remount or the packaged recovery journey.

Still required: independently qualified quiescence for started/unknown work; guarded old-writer release; controlled remount and edited-workspace activation with authenticated original/current identities; desktop consuming-detach and broader owner recovery integration; and a qualified real native recovery journey. PID death, an unlocked file, boot change, successful metadata reads and synthetic fixtures do not satisfy these dependencies.

Implementation: [lifecycle recovery](../crates/orchestrator/src/workspace_lifecycle_recovery.rs), [managed detach](../crates/orchestrator/src/managed_workspace_detach.rs), [cancellation tests](../crates/orchestrator/src/workspace_lifecycle_recovery_tests.rs), and [detach tests](../crates/orchestrator/src/managed_workspace_detach_tests.rs).
