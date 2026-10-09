# Actual archive publication custody in the native activity ledger

This slice joins the real pending container to the existing setup-created
`NativeActivity`. It does not activate an archive, settle a writer, issue a
backup capability, or clear any existing `MissingCoverage` category.

## Original custody

Production setup constructs `DirectChatBroker::with_activity` using the same
ledger as the other native producers. The broker mints one process-local
container identity. Its first service open admits that identity, binds the exact
service/Core/blob Arcs and paired application-lock lease, and installs the actual
`Arc<Mutex<PendingPublications>>` before journal recovery or outbox writes.
Failed service initialization retains the original ledger entry; another open
cannot silently create a replacement identity. Storage-mode reads still precede
legacy writes, and Frozen/Activated legacy startup refusal is unchanged.

The resource entry strongly owns the container. The container owns the existing
boxed Send/append/update/domain recipes and Backend. An actual Send continues to
own its native original, reservation, run, Fresh result, startup process/guarded
network owner, and any uncertain child update/evidence/bookkeeping ticket.
The container only weakly references the ledger and its Resources; ChatService
separately owns the activity ticket. Thus a lost service preserves those actual
objects in the original app ledger without introducing a reference cycle.
Dropping the entire app-instance owner remains process teardown, not settlement
or a restart capability.

## Collection and effects

Startup remains a held obligation until actual initialization returns. No
empty-container observation during startup can stand in for absence. All new
pending entries refuse after collection closes. Existing original operations
can continue under their unchanged native gates, but invalidate activity
observations before their first mutation/effect, including failed attempts.
Successful standalone receipt recovery removes only that exact recipe. Send
owners remain retained as before. No new UUID or request is minted on retry.

Collection snapshots every registered ArchivePublications entry and the actual
container, using nonblocking container locks outside the activity mutex. It
rechecks exact ledger generation/resource pointers after capture and again after
snapshot comparison. Missing/unbound/locked/poisoned containers refuse. Lost or
returned owners remain nonempty obligations even if their container has no
recipes. New admission stays closed; there is no flag-only positive barrier.

Lock order is pending-container then activity, with neither activity lock held
across Store/provider work nor collector activity lock held while inspecting a
container. The original one-way Stop control is independent: collection failure,
lost ticket, Core/body failure, or ledger lock cannot prevent direct cancellation.
The startup cleanup path only records a best-effort observation invalidation.

## Scope and remaining prerequisites

The empty observation describes only this fixed, integrated producer in the
original app instance. It does not authenticate persisted native-owner absence
on restart, close ordinary/helper/evaluation admission gaps, account for legacy
ChatService or Demo effects outside the pending container, or reconcile other
live task/process families. Existing durable census/origin accounting, current
Core/lifecycle fences, frozen migration stamp and all producer/consumer cutover
requirements remain mandatory. No format4 writer/activation issuer is added.

## Authored verification (not run here)

Thirteen joined fixtures exercise actual archive updates and native sends:
closed admission before new writes/resource cloning; exact committed lost-ACK
recovery without a second transition; retained writer/run/Fresh and negative
control after owner loss; startup failure and fixed-ID retry refusal; poisoned
and locked containers; complete fixed-member enumeration; foreign original and
collection rejection; failed-operation observation invalidation; paired-lock
retention with no memory cycle; and actual ChatService initialization success
and failure. Provider processes are not launched by these fixtures.

Parent validation selector: desktop `archive_codec::pending::activity::tests`.
Also rerun the existing pending/send/runtime/control and ChatService startup
cohorts plus strict workspace/all-target Clippy. Specialist checks are formatting,
source review and central-patch applicability only.
