# Supervisor decision and proposal status

The approved production plan has an explicit read-only history panel. It shows authenticated supervisor decision records, or the current selected worker's proposed instructions. Empty history remains empty. Browser preview has no simulated production records.

## Meaning of the records

Decision progress is the recorded contiguous decision prefix and its observed queue bound. It is independent of context inclusion, provider acceptance, acknowledgment, pending instruction proposals and successful work. A gap can leave later decisions outside the prefix. Reading does not reconcile or advance that prefix.

Every displayed instruction remains `proposedPendingAdmission`, `notQueued`, and `executionAvailable: false`. The view records no decision, admission, delivery or execution event. Prior-source notes and guidance are untrusted text, rendered as escaped React text. Scope declarations describe the original proposal; they grant no permission.

Decision summaries retain original decision, command, review run/action/generation, context receipt, admission, result and evidence identities. They omit internal admitted attempts and provider/runtime configuration. Worker proposals preserve their exact original instruction, decision, target, sequence, scope and review source.

## Read boundary and pagination

`get_supervisor_instructions` accepts only an expected desktop production selection, team revision, optional current assignment ID, read cursor and a page limit of 1–16. The broker derives the current approved supervisor and worker recipients. It checks current core, selected project/team, selection/team revisions and the exact approved plan, parent and assignment generations before and after reading. A stopped, changed, foreign or historical assignment cannot select current guidance.

Decision pages scan at most 64 authenticated global decision keys and return at most 16 matching the exact current supervisor recipient. Their opaque read cursor pins an authenticated upper key, original core, exact team/recipient binding and decision revision. Later decisions cannot extend that traversal; a changed decision revision requires refresh. Empty partial pages mean no matching record in that page, with more history remaining. Records are ordered by identity, not timestamp.

Worker pages use the instruction service's authenticated contiguous sequence reader. Their cursor pins the original proposal head, exact last instruction, current target and decision revision. New proposals or changed binding require refresh. These are history cursors, never admission capabilities.

The broker independently bounds every forwarded string and nested collection: 16 evidence items and 2 instruction IDs per decision, 2 workers, 256-byte source command IDs, 2 KiB decision notes, 8 KiB guidance, and 16 scope strings of at most 4 KiB each. Source-reference strings and hashes also have fixed bounds. Cursor input is limited to 8 KiB. Authentication failures return fixed safe error text.

The UI uses 8-entry pages and retains one page only. Explicit refresh/next actions issue reads. API, team, plan, parent, assignment or view changes discard late replies. It validates exact echoed requests, recipient bindings, progress, sequence continuity, source identities, nested byte bounds and immutable read-only status before displaying a response. An observation is not an atomic snapshot and grants no execution authority.

## Verification

Synthetic fixture tests cover selected desktop absence, stale/wrong selection and core fences, original successful-review provenance, proposal and no-change decisions, unchanged admission/execution/delivery, bounded authenticated pagination, parent-generation separation and corrupted receipts. Frontend tests cover explicit reads, absent browser support, bounded replacement pagination, partial empty pages, escaped guidance, nested limits, stale replies, rejected authority claims and safe errors. Tests use no provider process, inference, login or credential cache.
