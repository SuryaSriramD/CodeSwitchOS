# Continuous supervisor trigger scans

The existing desktop inbox owner now calls `SupervisorTriggerService::coalesce` after a team's successful evidence ingestion. This is an actual production caller: the retained native background owner reaches `CoordinatorService::poll_team_inboxes`, which performs ingestion and then the trigger scan. Renderer status reads do not perform either operation.

## Selection, bounds and identity

Each poll still visits at most four saved team keys, advances each eligible team's source ingestion by at most 16 events, and advances its supervisor trigger scan by at most 16 recipient positions total across legacy dependency backfill and fresh arrivals. Discovery retains its fair key cursor and wraps after a bounded pass. A failed team does not prevent later teams from being checked, and is retried on a later pass.

The core derives the current supervisor recipient from the approved team after ingestion. Its team revision must equal the originally sampled team revision. Coalescing retains the existing service's exact recipient, team, core and decision guards; after it returns, the pump checks that the same team revision and recipient still exist before publishing status. A changed binding yields a bounded issue rather than stale recipient status. A trigger committed immediately before a later change remains authentic history; this does not authorize work for the old recipient.

The command ID hashes the versioned caller domain, current core instance/generation, exact recipient, team revision, trigger-scan revision and fixed scan limit. Competing identical requests therefore use one request identity. Lost replies leave the original immutable receipts and membership intact; later polls derive the saved cursor rather than replaying its sources. A restarted core derives a new identity from the current core and authentic cursor. No-work coalescing still returns without writing a command, event or scan head; idle polling does not grow trigger history. An old native-only checkpoint has finite dependency backfill work even at the current queue bound. The pump calls coalescing there, and the authenticated optional marker records bounded progress without requiring a new source event.

## Progress reported by the desktop

Ingestion and trigger classification have separate cursors and backlog counts. Existing ingestion counters retain their meanings. `triggerScans` reports each successful scan's exact recipient, team revision, durable progress and optional created trigger ID. It contains no provider output body. `triggerScanUnavailable` can accompany a successful ingestion checkpoint.

The native owner's coverage for one discovery pass separately totals checked trigger teams, teams with entries still to classify, and historical trigger records observed once per checked team. A new pass resets these totals. Classification backlog keeps the existing bounded active-poll cadence; historical trigger counts alone do not. Status reads and Stop continue to use the existing retained owner/application-lock behavior.

`recordedTriggers` is historical record count, not unresolved reviews, supervisor receipt, model acceptance, acknowledgment or dispatched work. A completed discovery pass is an observation across individually checked teams, not simultaneous global freshness. Every poll and scan retains `executionAvailable: false`.

## Evidence and remaining work

The classifier recognizes authenticated structured worker outcome/approval/blocker sources and the five original dependency selection/supersession/reaffirmation/withdrawal/invalidation commands. It derives dependency reasons from exact authenticated routes and original edge receipts, never from text. These commands are observed evidence; they do not establish consumption, refresh, check success or quiescence. Question and approved-check trigger producers remain incomplete.

For legacy heads, backfill and fresh arrivals alternate deterministically when both have work, sharing the existing scan/evidence bounds. The optional marker retains its next lane, so a one-position caller cannot starve fresh arrivals. Public fresh progress remains monotonic; `hasMore` includes unfinished backfill. Original legacy receipts and native trigger bytes remain unchanged. See [the trigger contract](supervisor-triggers.md#dependency-authentication-and-legacy-scan-upgrade).

This component does not create an initial plan, select a model request, create a supervisor native owner, enroll a qualification, dispatch a provider, deliver context, accept a model decision, release a writer or produce reconciliation/quiescence evidence. The separately implemented directed supervisor request/owner and protocol/result paths still require qualified dispatch and original-owner reconciliation for the full supervisor-led context/instruction loop. Initial planning remains separate from these post-approval evidence scans.

## Verified component scope

Encrypted service fixtures exercise original source events through the real pump ingestion and coalescing path, ordered evidence, independent 16-entry limits, competing deterministic requests, lost replies, closed-store reopen with a new core, recipient revocation/replacement, late binding changes, corrupt trigger heads, fair progress, and no idle writes. Synthetic native records include an ignored process-start control and negative outcomes; these are test inputs, not production native evidence. No provider or native process is launched, and no positive acceptance/check/quiescence result is fabricated.

Native owner tests cover independent backlog accumulation/reset, historical counts without busy work, and trigger failure alongside successful ingestion. A compiled Rust fixture optionally writes its actual serialized status to an exclusively created verification artifact; the focused frontend run consumes those unchanged bytes. Frontend cases cover honest labels, malformed recipients/progress/counts, positive execution rejection, native read-only behavior and browser preview. Verification passed on 17 pump, 15 existing trigger, 8 existing inbox, 11 context preview, 14 dependency inbox and 8 native-owner tests: 73 distinct Rust cases, including 12 new cases. All 11 frontend cases passed with zero skips, including the unchanged Rust-emitted status fixture. Strict Clippy for orchestrator and desktop (all targets/features), whole-copy formatting and desktop TypeScript checking passed.

The first frontend wrapper attempt stopped before running tests because pnpm attempted an automatic dependency repair and refused without a terminal. Its failure log is retained. The continuation called the existing local Vitest and TypeScript entrypoints directly; it performed no installation and did not repeat the successful Rust/strict/formatting checks. Both attempts preserved all 790 source/config/fixture input hashes. This results paragraph and the fixture wording clarification were added afterward as a separate documentation-only change.

This is scoped component evidence, not a full assembled application rerun or a live supervisor qualification. The component report and raw attempt reports retain exact named tests, commands, source inventories, wire hash and terminal process states.

## Dependency-trigger extension evidence

The later dependency extension passed the same 17 pump regressions within its 89-case Rust scope and 77 affected frontend cases, plus strict lint, formatting and TypeScript. New tests prove the actual pump upgrades an old native-only cursor without a new dependency command, while bounded alternation preserves fresh-arrival progress. These counts include reused regressions and are separate from the historical component totals above. The [extension report](verification/dependency-review-triggers-component-20260917.json) retains actual encrypted-source/serde provenance and exact source phases. No live runtime or qualification was exercised.
