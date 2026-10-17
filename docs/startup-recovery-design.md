# Startup history recovery

The application runs bounded history recovery after opening encrypted storage and committing a new core generation. It interrupts old tool requests, repairs historical context-delivery records, then inspects saved worker request/review/confirmation journals. It never starts a provider, resends provider input, releases a workspace writer or restores old execution authority.

This is part of task 3B. Native supervisor recovery and a qualified provider resume journey remain separate work. Test and packaged-application evidence are recorded in [implementation status](../Progress.md#current-completion-baseline).

## Startup and ownership

1. Acquire the application lock and open SQLCipher and encrypted blobs with the existing key.
2. Call `begin_execution_lifecycle` to durably fence the previous core. Unreleased writers require reconciliation and dispatched actions become Unknown.
3. Restore pending capture descriptors from their durable journal. Archive authentication and selection remain an explicit background capture retry; history recovery does not perform them.
4. Start one `RecoveryJob` with the current `CoordinatorService`, `CoreSession` and a duplicate of the already-locked application descriptor.
5. Publish the ready desktop runtime without waiting for the history pass to finish.

The background owner retains the application lock while a source operation runs, even if the renderer navigates away. A concurrent start shares the existing job. A ready runtime is not replaced during retry. The owner has a separate status mutex; database operations and receipt verification never hold it.

`DesktopState` holds a separate reference to the same job. `get_recovery_status` reads it without acquiring the foreground runtime/database mutex. `retry_recovery` returns immediately for running/finished jobs; an interrupted job is resumed through a blocking worker. Renderer inputs cannot supply a core, actor, source key, command identity or replacement execution permit.

## Durable service

`StartupRecoveryService` exposes:

- `status(&CoreSession)`: read the current metadata view.
- `step(&CoreSession, &RecoveryStepCommand)`: perform one bounded state transition.
- Matching `CoordinatorService::startup_recovery_status` and `advance_startup_recovery` methods for the desktop owner.

The current committed core is checked before and after source work. Each step either stages one source, applies one retained operation/page, or advances the scan phase. The state machine is:

```mermaid
stateDiagram-v2
    [*] --> InterruptingApprovals
    InterruptingApprovals --> RecoveringContext: old request scan completes
    RecoveringContext --> RecoveringWorkerHistory: context scan completes
    RecoveringWorkerHistory --> Complete: no unresolved records
    RecoveringWorkerHistory --> NeedsAttention: unresolved records remain
```

The storage reader enumerates keys by a literal indexed prefix, after-cursor and fixed upper watermark. It reads metadata without loading every per-action projection. The scheduler selects one key per step; the underlying page API caps requests at 128 keys. Existing aggregate execution/admission projections are still read by their services; this does not claim those aggregates are paginated.

## Exact retry and restart

Before invoking a child recovery operation, the scheduler commits its source identity/revision, original child command ID and bounded page arguments. If the child commit succeeds but the scheduler fails before recording it, the next step uses that original receipt. It does not create a new operation or repeat provider input.

Context recovery uses the [historical receipt importer](native-dispatch-design.md), with at most 128 new journal observations per page plus bounded checkpoint lookups. A completed checkpoint is verified against its original receipts. If another legitimate recovery page has already advanced it, the scheduler validates the latest checkpoint and guards its current revision; it does not loop on an obsolete child receipt.

The subsequent [worker history pass](worker-history-recovery.md) reads one source key per scheduler step and records bounded audit progress. It authenticates original request, setup, review, consent and available outcome receipts. Invalid evidence is reported independently from operational storage failures. This pass does not create missing consent, infer successful effects or recreate live controls; the independent read-only history endpoint pages through at most 16 keys per request.

A new core resets metadata enumeration to discover records behind the old cursor. The per-delivery native receipt cursor remains durable and is validated before reuse. Old approval interruption completes before that core starts context import. Fresh-core adoption does not turn a stored cursor into authority.

The desktop owner retains the exact outer command ID and expected revision across an error or caught panic. It retries that command before reading a potentially newer revision. An exact old receipt returns current verified progress, allowing competing owners or delayed replies to converge.

## Errors and visible progress

Database, dispatch and general IO failures pause the owner with **Retry history recovery**. The pending operation is retained. A typed missing/invalid historical record becomes a fixed-code issue and the scan continues to other records. `NeedsAttention` means the pass finished with unresolved records, rather than that all source evidence was repaired.

The view includes the core generation, recovery revision, counters, bounded current-record progress and up to 32 issue samples. The total unresolved count includes samples omitted from the view. Errors never expose raw provider messages, credential content, repository paths or database text through this status surface.

The **Recovery** navigation view polls one request at a time, stops after a terminal pass, ignores replies after unmount and rejects older revisions or an inconsistent core identity. Returning to the view reads current progress; it does not create a recovery job. Browser preview does not simulate native recovery.

Interrupted approvals, complete reply writes, native acceptance, context inclusion and code validation remain separate facts. The recovery view always reports `executionAvailable: false`. No successful recovery count means the provider completed a tool or that an execution tree is quiescent.

## Verification boundaries

Component tests cover empty startup, approval-before-context ordering, lost child acknowledgments, second-core pagination, concurrent owners, completed-checkpoint corruption, bounded issue samples and scheduler checkpoint integrity. Desktop owner tests cover blocked-work status responsiveness, application-lock retention, exact retries after errors/panics and rejection of another core. Frontend tests cover navigation, sequential polling, late/stale replies, interrupted retry and unresolved records.

These are encrypted-store, process-owner and UI fixtures. They do not prove the packaged Keychain/APFS/provider recovery journey, the full application crash gate or supervisor recovery. Those gates remain in the implementation plan.
