# Durable shared-work inboxes

## Implemented scope

`crates/orchestrator/src/team_inbox.rs` implements F2.1 using production approved plans, execution records and exact committed event receipts. It routes observed evidence into durable per-agent queues. The [F2.2 worker integration](team-context.md) now compiles these queues into exact worker input and reconciles delivery receipts. [Supervisor planning/review and later-worker input contracts](supervisor-team-context.md) extend that path. Automatic triggers and instruction execution remain subsequent work.

Supported sources are user-approved production plans and committed native worker observations. The core derives the supervisor and up to two worker recipients from the approved team, including plan hash/revision, assignment identity, immediate parent and generations. Simulation events, arbitrary caller prose and caller-supplied recipient lists cannot grant routing authority.

Worker activity is shared as fixed compact summaries. Raw worker payloads, model claims and tool output are not copied into peer inboxes. Source references retain original provenance and an explicit detail scope for later authorized retrieval. Every update remains evidence: `instruction=false`, with no provider input or execution action created by routing.

## Atomic routing and recovery

One source creates a stable logical update. A single Store transaction commits its immutable route record, event/outbox, recipient entries and queue heads. Exact retries and lost acknowledgments return the original route; concurrent writers cannot assign duplicate positions or partially fan out an update.

Each recipient queue has its own monotonic sequence. The original global source-event sequence is retained separately. Routing an older source after a newer one still appends a queue entry, so event reordering cannot silently discard it.

Queued, included, provider-accepted and acknowledged cursors are separate. Routing advances only queued state; the independent F2.2 delivery ledger supplies authenticated per-update facts and contiguous receipt prefixes. New routing never resets those facts. Reading history, opening the panel and generating a preview cannot advance delivery. The displayed backlog beyond the Included prefix may contain later updates with out-of-order receipts.

The bounded production reconciler scans up to 16 committed project events per request. It commits routing before its ingestion checkpoint. An interruption between them revisits the same source and retrieves the original route. Operational storage failures retain retry; malformed or stale source bindings are recorded as rejected events. The scanner ignores its own routed-event payloads and emits no self-feeding progress events.

New plan approvals record their original command ID in `teamPlanChanged`, allowing the scanner to authenticate their original receipt. Older approval events without that field receive `missingSourceIdentity`; the scanner does not fabricate a receipt. Previously routed queues remain readable as history when plan/parent bindings change. A stale event cannot authorize work for a new generation.

## Desktop integration

An approved production plan displays **Shared work context**. Explicit Refresh shared evidence performs one bounded ingestion batch, resolves current recipients and reads an inbox page. If more events remain, another explicit refresh continues the scan. Preparing a fresh worker snapshot also performs one bounded ingestion batch without requiring this UI refresh. A separate [core-owned desktop collector](team-inbox-ingestion.md) now discovers saved approved teams independently of this panel, visiting at most four teams and sixteen source events per eligible team per poll. The read-only status indicator reports observed scan coverage and backlog. It does not refresh the visible page or create delivery facts.

The agent selector and page controls read at most 16 queue entries at a time. They show source order, queue order, observed evidence, current versus historical bindings, pending counts and each separate delivery cursor. Page navigation replaces the displayed page; it does not accumulate an unbounded client history. API/team/revision changes discard old responses. Refreshing this view starts zero model turns and issues zero instructions.

Native commands:

- `reconcile_team_inbox({request:{teamId,maxEvents}})`
- `get_team_inbox_recipients({teamId})`
- `get_team_inbox({request:{recipient,after,limit}})`
- `get_team_inbox_ingestion_status()` — read-only desktop-owner status

The renderer cannot call the trusted route service with invented source observations. Read cursors pin the exact recipient, upper queue position and current core; old-core cursors are rejected and a new history read is required.

## Verification and remaining work

Eight Rust tests use production registries and real encrypted storage. They cover approved-plan fanout, native-event ordering and restricted peer summaries, concurrent duplicate routes, before/after-commit faults, stale/cross-team identities, bounded snapshot pagination, malformed source/projection evidence and ingestion failure between route and checkpoint.

Thirty-six inbox frontend tests cover bounded refresh/pagination, nonzero receipt prefixes, independent acceptance/acknowledgment, unchanged routing revision with delivery progress, historical state, stale replies and exact roster/parent/source validation. Legitimate sibling activity is visible while restricted details remain hidden. API tests verify typed native marshalling. These tests do not establish packaged interaction or delivery to a live provider.

A separate [production preview and scoped retrieval](production-context-preview.md) now inspects current recipient evidence without ingestion or receipt changes. Supervisor/follow-up input contracts and continuous ingestion are implemented; production native producers, F2.3 triggers/instructions and F2.4 hierarchy/activity views remain. Artifact materialization and authenticated native-child routing retain their own gates. A stored or displayed update never proves an agent received or understood it.
