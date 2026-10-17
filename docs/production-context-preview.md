# Production context preview and evidence retrieval

## User workflow

An approved production plan exposes its recipient inboxes. Select a supervisor or worker, then explicitly compile a shared-context preview. The preview contains the approved objective and assignments, observed roster, and a bounded page of authenticated routed evidence. Choose a byte limit, exclude optional source events, or inspect another page without preparing a provider turn.

The view shows when it was captured, the plan revision, source ingestion cursor, queue bound, omissions and unavailable coverage. It describes one page of currently routed history. It does not predict the execution service's next fair selection or replace an already sealed input. The existing Worker turns review remains the source for the exact input prepared for dispatch.

An explicit source-detail action retrieves one routed update. Its author and immediate parent can inspect a redacted, bounded projection of the original committed source payload. A sibling receives a normalized activity notice. Truncation stays visible; authorized detail is not a promise of a complete transcript.

## Read-only contracts

`TeamContextPreviewService` exposes two operations through typed native IPC:

| Operation | Request binding | Returned data |
| --- | --- | --- |
| `preview_team_context` | Exact recipient/project/conversation/team/approved-plan/parent/assignment generations; expected team revision; optional opaque history cursor; page limit; byte limit; excluded source event IDs | Sanitized candidate page, compiled package, ingestion coverage, capture time and missing execution bindings |
| `read_team_evidence` | The same current recipient and expected revision, plus exact queue sequence and update ID | Authenticated source identity, scoped detail, truncation and access label |

Requests cannot supply arbitrary projection keys, source payloads, actor authority, account bindings, workspace bindings, run IDs or action IDs. Native failures remain failures; the browser simulation does not substitute production records.

Both operations check the current team/core before reading and recheck after assembly. Stale plans, replaced parents, changed assignments and a fenced core are rejected. Historical inbox records remain readable through their separate history operation; they cannot authorize a current preview or source retrieval. Pagination uses the existing core-bound inbox cursor.

Preview calls do not route evidence, write storage, acquire a writer, reserve spending, seal a snapshot, queue input, move the execution selection cursor, or advance any delivery receipt. The ingestion summary is a read of the authenticated checkpoint plus whether committed events remain. Refreshing the inbox is a separate bounded operation.

## Compilation and limits

The compiler shares required-content, redaction, evidence-scope, exclusion and byte-budget rules with execution compilation. Its separate crate-private preview entry requires absent account/workspace bindings and policy revision zero. Normal production compilation still requires the complete admitted bindings and rejects these preview inputs. The returned wrapper explicitly reports `previewOnly: true` and `executionAvailable: false`; the manifest reports `notDelivered`.

- At most 16 routed candidates per preview page.
- Byte limit between 1 and 131,072 bytes; required content that cannot fit produces an error.
- At most 64 canonical, non-nil UUID exclusions.
- Source detail is redacted and capped at 8,192 UTF-8 bytes.
- Included/omitted source event IDs identify exactly what survived compilation. Candidate metadata alone is not inclusion.

The backend sanitizes both the candidate page and serialized package before returning them. Source retrieval authenticates the immutable route and its original command/event receipts; caller-supplied identities cannot select unrelated evidence. The frontend rejects inconsistent recipient, manifest, source, pagination and detail-access responses, and ignores responses for old selections or preview options.

## Verification and remaining work

Rust fixtures cover unchanged database/WAL bytes and event/outbox/execution state, backlog without ingestion, stale identities, limits/exclusions, sibling privacy, authorized source retrieval, UTF-8 truncation, tampered route evidence, restart and changes during a read. They also verify normal compilation/queueing rejects partial preview authority. Frontend checks cover explicit actions, exact scoped requests, stale responses, omissions, pagination and restricted details.

The [implementation status](../Progress.md#current-completion-baseline) records assembled and packaged verification. This preview does not establish native provider delivery. Initial supervisor planning before approval, shared snapshots for supervisor turns and later worker turns, continuous ingestion and durable instructions/triggers remain separate implementation work. Authenticated [first-use dependency consumption](artifact-consumption.md) materializes an exact selected artifact through the original workspace owner; this read-only preview performs no materialization. Mid-work dependency refresh and safe updated materialization remain separate work. See [shared worker context](team-context.md) for the sealed execution path.

The assembled regression also exercises the existing runner recovery path. A closed helper control pipe during a Stop/Heartbeat write now fences further input while retaining the result stream for its existing strict terminal/EOF/exit validation. Input/CloseInput failures remain fatal. Native transport preserves the actual runner error after cancellation instead of silently returning empty polls. These changes grant no quiescence or writer-release evidence.
