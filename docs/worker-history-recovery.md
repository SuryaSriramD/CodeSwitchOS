# Saved worker request, review and consent history

The worker history reader exposes saved preparation, exact turn review and consent records after navigation or a core restart. These are read-only facts. It cannot recreate a native frame, enqueue a closure, launch or resume a provider, renew consent, restore an executable owner, or release a workspace writer.

The implementation extends [native worker setup and confirmation](native-worker-setup.md), [startup history recovery](startup-recovery-design.md) and [native delivery recovery](native-dispatch-design.md). Tool-response history remains a separate surface described in [desktop tool approvals](desktop-tool-approvals.md).

## Core and desktop API

[`CoordinatorService::worker_history`](../crates/orchestrator/src/worker_history.rs) takes the trusted current `CoreSession` and a `WorkerHistoryInput`:

| Field | Meaning |
| --- | --- |
| `projectId` | Optional project filter; `null` includes all accessible saved projects, including unattributed invalid records. |
| `after` | Optional continuation cursor returned by the same reader. |
| `limit` | Integer from 1 through 16. |

The desktop command is `get_worker_history` with `{ request }`. The renderer supplies no actor, core, command ID, execution request or replacement record. [`CoordinatorApi.getWorkerHistory`](../apps/desktop/src/api.ts) returns `WorkerHistoryPage { items, nextCursor }`. Browser preview reports this native-only feature as unavailable.

The limit counts **enumerated storage keys**, not matching rows. Enumeration uses an indexed literal `worker.` prefix, a continuation key and a fixed upper watermark. Unrelated keys and records outside the project filter can therefore produce an empty page with a next cursor. Clients must permit that page to continue. New records are discovered by refreshing from the beginning; a cursor is not a continuously updating feed.

Cursors are bound to the current core identity/generation and project filter, bounded to 2,048 bytes, and validated by the reader. Current core checks surround the read. Changing cores or filters requires a fresh first page. Companion projection guards detect changed source/admission/context records during classification. A read failure does not manufacture an empty successful result or executable fallback.

## Records and evidence

Each item represents one original journal of kind `request`, `review` or `confirmation`. The same dispatch may have multiple rows. Missing companions and malformed evidence remain visible as incomplete, reconciliation-required or invalid records; they are not silently combined into a successful attempt.

`WorkerHistoryItem` includes:

- Original project/run/action/dispatch and core identity when verified.
- The prepared assignment view, saved review or confirmation request when available.
- The original request command, acknowledgment ID and `acknowledgmentRecorded` flag.
- Separate admission, input-write, provider-acceptance and terminal-observation fields.
- Exact source command IDs, event IDs/sequences, committed revisions and event kinds.
- A fixed issue code and `executionAvailable: false`.

The reader verifies the original command receipt, associated event and immutable projection rather than trusting a current summary flag. Request, review, confirmation and admission identities must agree. A consent journal alone does not establish that its admission acknowledgment committed. Recorded dispatch observations must match their original claim, frame/context identities and observation receipt.

For an older core, historical input-written and provider-accepted facts come from the independently authenticated, bounded native-context recovery checkpoint. A tail observation receipt cannot establish the entire earlier delivery chain. Missing or incomplete checkpoint evidence remains unresolved. The reader performs bounded companion receipt/checkpoint lookups; it does not scan the whole native journal for each history row.

Saved reviews explicitly have `live`, `confirmAvailable` and `stopAvailable` set to false. Their phase is reconciliation-required, even when the original review described a live waiting turn. User-visible content is redacted through the core's text handling. Issue messages are fixed codes; database errors and raw native messages are not rendered as history details.

### Facts that stay separate

| Saved fact | What it establishes |
| --- | --- |
| Preparation record | The original identities and preparation stage were committed. |
| User consent intent | The exact typed User choice was journaled. |
| `acknowledgmentRecorded` | The matching admission acknowledgment committed. It does not prove submission. |
| Input written | A verified input-write observation exists. |
| Provider accepted | A separate verified provider-acceptance observation exists. |
| Terminal recorded | A native terminal observation was recorded. It does not prove successful code or safe effects. |
| `effects: "unknown"` | Effects still need independent reconciliation. |

Neither a historical acknowledgment nor successful history recovery grants permission for another turn. No displayed state proves process quiescence, validated output, account qualification or writer release.

## Startup order and retry

The existing desktop recovery owner runs after `begin_execution_lifecycle` commits the new core generation and fences old execution. Its durable phase order is now:

```text
interruptingApprovals
  → recoveringContext
  → recoveringWorkerHistory
  → complete or needsAttention
```

Old tool requests are interrupted before native delivery import. Worker journal classification then uses those reconciled context facts. The scheduler enumerates one key per step, persists its cursor/watermark, and records the source classification and exact provenance with companion projection guards. Unrelated namespace keys consume a bounded step without becoming a worker-history count.

The new `reconciledWorkerHistories` counter means worker journal records checked; it does not count completed work or restored agents. Invalid evidence yields the fixed `invalidWorkerHistory` issue. Older records that still need reconciliation can yield `ineligibleHistory`. The scan continues, and `needsAttention` is a completed pass with unresolved issues.

The scheduler retains its existing exact command/revision retry and nested-receipt handling. General database, IO and dispatch failures pause for retry; they are not treated as permission to skip a source. A new core resets enumeration, while authenticated delivery checkpoints retain their own verified progress. The recovery view shows the new phase, counter and safe issue label without adding execution controls.

## History UI and live controls

[`WorkerHistory`](../apps/desktop/src/WorkerHistory.tsx) is a separate panel beneath the live native-turn view. It retains only one page of at most 16 rows. Next-page reads replace that page; failed reads preserve the displayed page and offer an exact-cursor retry. Refresh restarts enumeration. Project/API changes discard old cursors and ignore late replies. Navigating away stops that panel's read handling without stopping the core recovery owner.

History reads are independent of live status polling and confirmation/Stop requests. A blocked first page or later page cannot disable an otherwise eligible live control or delay Stop. Saved rows have no action handlers, even if an inconsistent response contains embedded live flags. History is never inserted into the live owner or command caches.

The panel distinguishes consent intent, recorded admission acknowledgment, delivery observations and unknown effects. It shows identifiers and provenance under details, with at most 16 source references displayed per row. Orphan rows remain inspectable. It accepts empty filtered pages with continuation and rejects oversized or nonadvancing pages.

## Verification and remaining limits

Frontend verification for this increment passed `pnpm check`: 165 tests across 14 files, TypeScript and the production build. The log is `/tmp/codeswitchos-r1-runtime-frontend-20260916.log`. History tests cover bounded/empty-page pagination, exact cursor retry, stale project replies, orphan evidence, consent distinctions, poisoned action flags and independence from blocked live/history requests. Current assembled Rust and packaged evidence belongs in [implementation status](../Progress.md#current-completion-baseline).

This read-only path does not qualify an installed runtime/account, enroll launch configuration, provide native resume or Claude/supervisor execution, settle unknown effects, release uncertain workspace fences, or complete remount/edited-workspace execution recovery. Those remain separate gates in the [implementation plan](../Progress.md#delivery-phases) and [workspace recovery plan](workspace-recovery-plan.md). A packaged Keychain/APFS/provider recovery journey requires its own verification; UI and encrypted-store fixtures do not establish it.
