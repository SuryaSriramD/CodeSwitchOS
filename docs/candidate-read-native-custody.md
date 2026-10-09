# Saved review read worker custody

This source increment joins the seven actual ReviewReadRequest operations to the
existing setup NativeActivity: Inspect, Open, Classify, RunHistory, RunSteps,
RunInspect and RunClassify. It is layered after candidate worker custody and its
corrected nested candidate_destination deadline ownership. No migration, backup,
application, provider or installation capability is produced.

The exact existing read UUID, native request, kind, manifest and run pins are
occupied before runtime extraction or ReadPermit. Its original deadline starts
at admission and does not reset in the queue. The actual worker handle is retained
before its latch is released under the ledger gate. Native resources and paired
application leases stay held independently of an IPC future. Store/Core source
checks remain in the fixed readers. Task/ledger/runtime links are weak; joins run
outside all task, ledger, runtime and Store locks. Executor waker cloning and Drop
also occur outside the task mutex.

The fixed worker constructs ReadWork and all deadline layers inside the retained
timer scope. It runs only the existing synchronous read/cache callbacks. Inspect
and Open read original receipts and encrypted blobs; RunHistory/Steps inspect
original native journal records. Classify/RunClassify use descriptor-relative
file/xattr and bounded Git metadata observations through candidate_application
and candidate_destination, with the same retained timers. No application advance,
copy materialization, process launcher or detached arbitrary callback is invoked.
Historical data remains incapable of resuming any described operation.

The worker can mint its private completion marker only after the complete native
read stack and permits return, the historical result is saved, and the exact
original review receipt is reread unchanged. That marker alone does not release
anything. Actual outer worker and every timer must join, current service/Core/blob
allocations and paired leases must still match, and the immutable source receipt
must be reread again before heavy resource Arcs are shed. Unknown/panic/error,
missing source or lost handle remains held. One missing output-cache row is never
permission to run again. Light occupied request identity remains in NativeActivity
through cache eviction. This does not prove application-effect settlement.

Stop signals this original's shared cancellation atomics before attempting cache
bookkeeping. A blocked or poisoned broker can return an unavailable status but
cannot suppress the negative signal. The original future may be dropped without
releasing worker, timer or resources. Duplicate commands observe cached original
data only after the current delivery gate below; missing cache refuses rather than recreating the read.

Shedding is not permission to disclose cached review content. The original task
retains weak service/Core/blob identities and the original paired application
lease, rather than strong service or blob Arcs. Every initial reply, exact repeat,
status and Stop response upgrades only those same current runtime allocations.
The fixed native projection then holds one Store dispatch across current Core,
registered project, active lifecycle and exact immutable review receipt checks,
the bounded cache clone, and the same checks again. The runtime lock is released
before Store; the final runtime identity check runs after Store is released.
No join, executor waker or arbitrary resource destructor runs under either gate.
Stop first signals the original atomics; unavailable current content cannot undo
that request. The negative bookkeeping helper does not clone private content.
The Store's existing bounded dispatch wait applies only to the subsequent content
response; the negative signal itself does not wait for Store or runtime.

Mutation CreationView/ReviewOperationView recovery is deliberately different:
those carry original request pins, immutable hashes/counts and command/event
receipts, not review paths, changes or before-images. Their historical receipt
recovery does not grant current content, application or dispatch authority.

Eight active heavy originals are bounded; successful joined reads can shed those
heavy resources without adding a new terminal-family lifetime cap. Existing global
4096 original identities and independent bounded reader/classification caches are
still interim limits, not a total-heap or final beta capacity claim. Standalone
list_application_reviews history workers, generic lookup/page/cache worker calls,
other candidate/application producers and complete all-writer readiness remain
open. No durable read namespace or restart freshness was added. Eighteen authored
source fixtures remain unrun until the parent qualifies an integrated candidate.
