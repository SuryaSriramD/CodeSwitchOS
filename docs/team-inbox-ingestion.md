# Continuous shared-evidence ingestion

The core pump discovers saved approved production teams independently of the renderer's selected project or tab. It routes existing authenticated evidence through the [team inbox service](team-inbox.md). It does not create instructions, invoke a model, submit a tool response, spend funds, reserve a writer or advance delivery/acceptance/acknowledgment merely because it ran.

`CoordinatorService::poll_team_inboxes(session, &mut TeamInboxScan)` visits at most four literal `plans.team.v1.<canonical UUID>` keys. Each approved, registered team receives at most sixteen source events through the existing reconcile API. Empty, draft and stopped teams are skipped. Invalid keys, unavailable teams and failed ingestion are reported with bounded fixed codes. A failed team does not prevent discovery of later teams and is retried on a later pass; discovery never substitutes for a team's authenticated source checkpoint.

## Fair discovery and restart

The opaque Rust-only `TeamInboxScan` binds the current core and holds the key cursor and captured high key. Completing that finite range starts another pass. Teams inserted behind the cursor or above the high key are discovered on a later pass. One busy team receives its bounded batch and cannot monopolize discovery.

Discovery position is in memory and starts over after restart. Each team's existing SQLCipher ingestion checkpoint and route receipt remain durable, so a new core continues source ingestion without replaying routed facts. Concurrent foreground refresh and background polling use those same idempotent commits. No scheduler event or checkpoint is written just to scan; idle polls do not create an endless stream of their own events.

Every batch checks the current core before, between and after team work. A stale owner stops. A partial batch may already have committed legitimate source facts before a later error; a retry rereads the durable per-team checkpoints. No old core or saved discovery cursor grants execution authority.

## Desktop ownership and status

The desktop starts one `InboxIngestion` owner after opening the encrypted store and beginning the execution lifecycle. The worker owns the service, current session and a duplicated already-held application-lock descriptor. Store work runs outside status/runtime/UI mutexes. Navigation and dropped status requests do not own or stop the collector.

The unique runtime owner and application exit request stop through a condition variable. Stop does not join a blocked operation on the UI thread. An active bounded Store call can finish while retaining the application lock; the thread then exits without starting another poll. Stale-core detection also ends the owner. General discovery/storage failures retain its position and retry after a pause. An OS thread-spawn failure leaves desktop startup available and reports `stopped` / `ownerFailed`; returning the owner handle is not a claim that ingestion is running.

`get_team_inbox_ingestion_status` is a read-only native command with no arguments. It reads a short status mutex and neither probes storage nor triggers ingestion. It exposes:

- `phase`: `idle`, `running`, `partial`, `waiting`, `retrying` or `stopped`.
- `lastBatch`: at most four visited team checkpoints and fixed-code issues, with the core binding, discovery pass and page completion flag.
- `coverage`: counts accumulated only for the current/latest discovery pass, including visited candidates, eligible teams, observed backlog, failures and whether that finite pass finished.
- `error`: `storageUnavailable`, `ownerFenced`, `ownerFailed` or null.

Coverage is an observation made during visits. A completed pass does not mean all teams are synchronized: source events can arrive afterward, a team's sixteen-event budget can leave backlog, and some records can remain unreadable. Per-team issue codes are `invalidTeamKey`, `teamUnavailable` and `ingestionUnavailable`; raw database errors, source bodies and paths do not enter status. The status response never changes delivery or execution eligibility.

The owner pauses between bounded batches and uses a longer idle/error interval. This bounds work per call and avoids a tight loop; it is not a wall-clock guarantee against all operating-system or storage delays.

## Verification boundary

Core fixtures cover saved-team discovery, fixed work budgets, fair wrap and newly inserted teams, malformed-record nonstarvation, restart continuation, idle stability, stale core fencing and competing readers. Desktop fixtures cover responsive status during blocked work, application-lock retention through stop, partial-pass reporting, operational retry and duplicate-owner rejection. These tests use encrypted temporary Stores or synthetic owner backends. They do not qualify a packaged native session or prove that a provider received the evidence. Exact compiled delivery remains governed by [team context](team-context.md) and [context receipts](context-delivery-design.md).

Implementation: [core pump](../crates/orchestrator/src/team_inbox_pump.rs), [pump tests](../crates/orchestrator/src/team_inbox_pump_tests.rs), [desktop owner](../apps/desktop/src-tauri/src/inbox_ingestion.rs), and [owner tests](../apps/desktop/src-tauri/src/inbox_ingestion_tests.rs).
