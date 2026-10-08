# Shared execution continuity contract

Source design, 2026-10-08. Schema 9 is reserved by the parent for the compatibility fence; storage owns the atomic receipt implementation and the parent owns migration registration. This document does not qualify a migration, writer census, backup, or installer.

## One storage boundary for every producer

Every original commit passes one private `PreparedCommit::apply` boundary. The wrapper creates an immutable storage-derived continuity receipt in the **same SQL transaction** as the unchanged original commit. Only the six closed producer families may change `execution.authority.v1`; a seventh caller cannot opt out by selecting a generic commit method. Generic callers cannot write protected continuity projection or command namespaces. A private nonrecursive apply path is used only for storage-generated records.

The original command ID, fingerprint, primary response, events and inventory bytes remain unchanged. A duplicate original command authenticates its exact original continuity receipt and returns historical evidence without another receipt or mutation. A historical pre-upgrade duplicate never receives a fabricated continuity receipt. Lost acknowledgment, missing counterpart, altered original rows, missing heads and retained-only anchors cannot become a new unused command.

The current six producer families are:

| Producer | Actual mutation path | Original evidence retained |
| --- | --- | --- |
| Core, worker, supervisor | `execution.rs::ExecutionAuthority::commit` → generic guarded primary commit | Original caller command ID, `StoredExecution`, `application:execution` / `executionAuthorityChanged` |
| Worker/supervisor inference admission | `admission.rs::AdmissionService::admit` → `ExecutionAuthority::dispatch_update` → generic companion commit | Admission primary and original command; exact `MarkDispatched` or `MarkSupervisorDispatched` event; trigger companions remain in that same commit |
| Direct-chat, human workspace, native file writer | `direct_chat.rs::commit` → inventoried per-run primary plus execution companion | `direct-chat-writer:<run>:<revision>`, native writer record, original reservation event |
| SCM | `source_control.rs::commit` with `source_control/ownership.rs::{reserve,transition,recover}` companion | `scm:<request>:<revision>`, original operation/owner, operation event. Read-only reconciliation findings guard execution but do not write it |
| Native checks | `integration_checks.rs::flush` with `execution_checks.rs::{reserve,advance}` companion | Original check journal, exact progress/reservation events and prepared check ledger. The legacy test branch also passes the engine |
| Application/volume journal | `execution_application.rs::Companion::commit` with its private companion producer | Original application journal or Stop primary, source identity, progress/fence/changed/seal events; both inventoried and retained compatibility commit paths pass the engine |

Other references that only add an execution `ProjectionGuard` do not create an execution transition. Native dispatch result/release changes call `ExecutionAuthority`; they are not an independent seventh write path. Archive transaction batches also call `PreparedCommit::apply`, so their exact domain originals cannot bypass the wrapper.

## Compatibility and the original anchor

Schema 8 readers query a fixed list of named format rows and ignore additional names. A new format name alone therefore cannot prevent an older binary from changing execution without receipts. Schema 9 is the central compatibility boundary: schema 8 binaries must refuse its database before normal writes. Backup inspection/restore preserves the recorded lineage; restoration cannot create a fresh origin.

Only storage's actual new-database initialization from schema 0, in the original creation transaction, may create a `FreshStore` continuity anchor. Every preexisting database receives `LegacyUnproven`, retaining its actual baseline execution revision and bytes/digest when present. A missing or empty current projection, no displayed work, or a newly generated Core is not fresh-store evidence. Later valid receipts cannot convert a legacy anchor to a complete origin. An explicit independent legacy reconciliation producer remains future work.

The anchor is a fixed immutable command plus protected primary. Each subsequent receipt has a deterministic fixed command identity derived from the original command ID's hash; the protected shared head's result revision supplies the independent dense continuity sequence. `Changed` binds the execution advance and a separate private after-snapshot source; `Unchanged` binds identical execution revisions/digests without repeating the full snapshot. The storage reader must authenticate the fixed anchor and the complete bounded union of primary/head, immutable command bodies, command inventory records and inventory commit seals. Numeric continuity and the prior receipt hash must both hold. A retained-only or malformed suffix, missing interior receipt, rolled-back head or unmatched current execution bytes makes the observation unproven.

The receipt chain alone is insufficient. A deleted tail receipt and coherent execution/head rollback can leave the original command as an independent survivor. A complete observation therefore also requires an independently captured global original-command union and exact P↔Q accounting. Missing Q cannot mean “did not change execution”: check journals and admission primaries include legitimate non-execution commits that cannot be distinguished from event kind alone. The approved direction is Changed/Unchanged receipts for **every original commit**, including nonclosed generic commands, with bounded global commands/command-inventory/inventory-commit discovery. Any unlocatable, unclassified or orphan original blocks completeness. An uninventoried command body by itself cannot certify that its primary key was never changed from a closed family. No `FreshComplete` cutover result is permitted before this independent coverage is implemented.

## Storage-derived receipt and read seam

The storage implementation chooses the final wire field names. Each receipt binds:

- Format, anchor digest and preceding exact receipt digest.
- Actual before/after execution key revisions and exact projection digests read from the transaction.
- A commitment to the separate private full actual after-execution value, so a historical companion's execution state is available independently of its unrelated original primary.
- Exact original primary key, command ID, request fingerprint and commit result.
- Actual immutable original command content and event identity/schema/sequence/content hashes. The opaque read capture supplies the verified original primary and event values; caller JSON does not attest these facts.

Protected Q records contain commitments and original identities, not private execution paths. A Changed transition atomically writes a separate bounded private snapshot source; that source has shared application content with unresolved project attribution and remains an explicit cleanup blocker. Removing or losing it makes continuity unproven, even if the current execution bytes match its recorded digest. A path/hash cannot recreate the source. P, Q and the private source share the existing aggregate commit byte limit. The full after-value and receipt metadata count toward authenticated reader limits; no field is silently truncated. The initial complete read is deliberately bounded to 4096 retained originals plus the fixed anchor, 32 MiB and the native deadline. This is a global lifetime bound, not an active-writer count. Overflow is an explicit incomplete observation, not permission to discard old unresolved history. Resumable continuity proof is separate work.

The proposed Store API returns an opaque same-instance, keyed observation under the caller's original `DispatchGuard`, with read-only accessors for lineage, exact execution projection, ordered transitions and original evidence. Exact revalidation checks the captured snapshot without rebinding it to newer evidence. It creates no Core, lease, process owner, publication grant or deserializable capability.

## Native interpretation

The native consumer decodes exact bounded `StoredExecution` values, checks the receipt revisions and current original Core, and validates the complete Core-start/restart transformation. It also correlates the six producer families with their exact original key/command/events and confines each change to that producer's execution domain and appropriate generation counter. Unknown producer formats or cross-domain changes remain unproven.

Historical operation DTOs are private observations. They must never become production `ExecutionOperation`, `ActionResultProof`, `ReconciliationProof`, `SupervisorReconciliationProof` or an original runner token. The reader does not call the live transition function, which can observe filesystem identities and process-related facts.

This slice removes only the shared-continuity gap when its fresh chain is complete. It does not classify worker/supervisor settlement, settle an ordinary request, or certify live producer exclusion. Existing SCM/check/application/direct-chat retained-family consumers remain independently required. Worker/supervisor original request and effect joins, other workspace/volume producers, pending publications/admissions and actual live producer roots remain explicit census gaps.

## Required qualification

Storage fixtures must cover real schema-0 origin versus prior-store lineage; older schema refusal; primary and companion writes; protected namespace refusal; unchanged original fingerprints/results; duplicate commands without rewriting receipts; atomic rollback across original/receipt/archive-batch failures; lost committed acknowledgment; missing head plus receipt body; retained inventory/commit-only tails; missing intermediate records; forged or rolled-back heads; bounds and foreign Store/guard rejection.

Native fixtures must cover exact Core restart fencing, stale Core refusal, preserved released owners, changed or omitted unknown owners, unsupported event schema/operation, a companion changing another family's map, admission limited to its exact worker/supervisor dispatch, and legacy/unproven observations that never become complete. Tests of an observation cannot substitute for original native resource custody or all-writer exclusion.
