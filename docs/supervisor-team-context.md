# Supervisor phase context and later worker inputs

## Implemented contracts

`TeamContextService` extends the existing shared worker context path with:

- `compile_and_queue_supervisor(session, command, input, options)` for a separately registered supervisor run and its prepared model action.
- `supervisor_snapshot(run_id, action_id)` for the authenticated immutable `SupervisorTeamContextSnapshot`.
- `compile_followup_and_queue(session, previous_run_id, previous_action_id, command, input, options)` for a separately reserved **new** worker run and prepared model action.
- `reconcile_delivery(session, run_id, action_id)` for independent recipient receipt facts from either worker context or supervisor review context.

These methods seal and queue compiler packages. They do not register a run, acquire a writer, admit spending or inference, dispatch input, restore a native owner, or claim provider delivery. The current desktop/native producers remain separate integration work.

## Before approval: planning

The planning phase binds the current team, supervisor generation, objective revision and draft revision, including revision zero before any assignments exist. Its account and policy must match the registered planning run. It has no worker assignment, physical workspace or approved plan revision.

The compiler derives the real objective and a single supervisor roster entry. An existing draft is declared, unapproved proposal metadata in the roster; it is not inserted into approved authority assignments or constraints. The fixed constraints deny shell/repository writes, self-approval, scope expansion and spending. Required policy, selected project evidence and the normal compiler source/byte rules still apply.

Planning creates no approved inbox recipient, ingestion state, recipient selection position or delivery prefix. `recipient` and `ingestion` are `None`, and queue/selection bounds are zero. The separate supervisor context delivery record can retain Included/Accepted/Acknowledged history, but `reconcile_delivery` returns `None` because no approved recipient exists.

## Approved review

Review binds the current approved plan and root supervisor recipient, without a project writer or worker workspace. It derives approved assignments and the same production roster/evidence rules used by worker shared context.

Before sealing, it ingests at most 16 committed project events and scans at most 64 recipient positions, selecting at most 16 not-yet-included updates. The snapshot and selection cursor commit together. Capture time, ingestion cursor, pending source events, rejection count, queue bounds, selected entries and omissions remain explicit. Native child activity remains unavailable unless independently observed.

An excluded or oversized optional entry receives no delivery fact and can be reconsidered by a later new run. Required content that exceeds the byte budget fails compilation. Selection and queueing are not delivery.

## Durable records and receipt authentication

Supervisor seals use `team.context.supervisor.snapshot.v1:{run}:{action}` and the original `supervisorTeamContextSealed` command/event receipt. Each seal binds the original core instance/generation, run/action/run generation, exact phase/team/objective/draft revisions, optional recipient, selection bounds and immutable package. Included entries are reauthenticated against their routed inbox sources.

Queued and observed supervisor delivery remains in `context.supervisor-startup.v1:{run}:{action}`. New stored records retain their original command ID. Authentication loads the original command result/event, compares the current projection to that receipt, validates the exact compiler package and replays bounded, ordered delivery evidence. Legacy records without the command ID remain readable by the original delivery API but cannot supply newly imported recipient facts.

The shared receipt ledger keeps its existing keys and schema. It identifies the worker or supervisor family through the authenticated seal, rejects ambiguous families and binds every Included/Accepted/Acknowledged fact to the original family command, revision and digest. Historical reconciliation reauthenticates that exact command, rather than substituting the newest projection. Included, provider-accepted and acknowledged contiguous prefixes advance independently; missing facts cannot be filled by queue state or another receipt kind.

Existing worker seals omit the additive `continuationOf` field when absent, preserving their serialized schema and request digests. A follow-up seal adds the predecessor run/action/context hash, which identifies historical input and confers no execution authority.

## Retries and restart

Sealing precedes queueing. An exact same-core retry after a seal-only failure uses the stored winning package even if more inbox evidence has arrived. Changed input, options, phase, team or core cannot reuse that identity. Supervisor authority is checked again after ingestion, sealing and queueing; concurrent plan/core changes fail closed.

Historical seals and authenticated delivery facts survive restart. They do not recreate a live supervisor, writer, native transport, session, approval or send permit. Historical receipt reconciliation can advance proved facts after restart, but cannot resend input. The original package always retains `notDelivered`; separate evidence records report actual delivery observations.

## Follow-up prerequisites

The caller must provide a new run ID and action ID. The service requires:

1. The selected predecessor's model action has a recorded terminal Succeeded/Failed/NotExecuted result; its writer is Released with reconciliation evidence.
2. The new run is Held under the current core, with a strictly newer writer generation, a different runner instance and a prepared, undispatched ModelAttempt.
3. The physical scope, approved assignment/generation, supervisor/parent binding, team/approved revision and logical workspace ID match the predecessor. The physical scope is reobserved. The new input binds its own current account, policy and writer generation.
4. No intervening run reserved the same or an overlapping physical scope between the predecessor and the new writer. The overlap check covers canonical ancestry and physical identities. Global generation gaps from other workspaces are allowed. Even an intervening reservation with no ModelAttempt blocks linkage: absence of a model action does not prove there were no other workspace effects. Such a run cannot be silently skipped to reuse older input lineage.
5. The predecessor's sealed package and original delivery receipt authenticate. The new seal records the historical context hash and compiles fresh selected evidence. Previous input bytes remain immutable.

One ModelAttempt per run is preserved. A continuation link cannot reuse an old run, action, permit, native transport or model state; fresh admission and exact input dispatch remain mandatory.

## Verification and remaining integration

Verified in the isolated implementation on 2026-09-16: all 13 new phase/follow-up tests passed; the full orchestrator library passed 135 tests; existing compiler, worker delivery and supervisor delivery integration suites passed 8, 15 and 10 tests respectively. Strict orchestrator Clippy passed for all targets/features with warnings denied. Deterministic coverage includes planning before assignments, unapproved drafts, review without writer authority, exact native protocol input bytes, seal-only retries, stale bindings, exclusions, receipt tampering, independent acknowledgment/acceptance across repeated core restarts, fresh follow-up identity/lineage and intervening reservations. These protocol tests do not launch a provider or prove effective native containment. Final assembled workspace/desktop verification remains separate.

Commands used the repository's `node scripts/native.mjs cargo` wrapper with `CARGO_INCREMENTAL=0` and the shared verification target. Test arguments were `test -p codeswitch-orchestrator --lib team_context::supervisor::tests` and `test -p codeswitch-orchestrator --lib --test context --test context_delivery --test supervisor_context_delivery`; lint arguments were `clippy -p codeswitch-orchestrator --all-targets --all-features -- -D warnings`.

Remaining work includes invoking these APIs from production supervisor planning/review and later-worker request producers, binding fresh native setup/admission and exact transport observations, desktop phase controls and reconciliation presentation, dependency/artifact materialization, automatic supervisor scheduling, and separately qualified real provider execution. This contract slice does not establish a live autonomous supervisor or simultaneous real workers.
