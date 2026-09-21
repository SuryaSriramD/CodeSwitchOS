# Restricted supervisor read tools

This Rust-only integration seam exposes `team.snapshot` and `evidence.read` for one freshly submitted supervisor action. It is not registered with a provider or the renderer. A future managed native supervisor must retain this owner and drop it when its transport ends. No native supervisor enrollment or execution is enabled by this module.

## Owner and authority

`AdmissionService::submit_supervisor_with_reads` consumes the existing fresh `DispatchPermit`, delegates to the existing one-time submission/claim implementation, and invokes its trusted transport callback once. Only success returns a private-field, non-cloneable, non-serializable `LiveSupervisorReads` borrowing its original Store and CoreSession. Duplicate admission, a saved claimed UUID, a receipt or a renderer/model payload cannot recreate it. Callback failure returns no owner; ordinary reconciliation handles the retained claim. The seam neither creates admission nor bypasses any qualification, policy, account or charge gate.

Each read authenticates the exact action's original sealed shared context and rechecks the current claimed attempt, active supervisor run, dispatched action, core generation, parent/plan generations, connection, policy, profile and exact admitted context before and after reading. Stop, terminal action result, replacement, restart, revocation or changed authority rejects the read. The checks use direct plan/execution registries; they do not hydrate desktop evidence or hold a dispatch lock while reading history. Existing profile qualification validation may inspect its already registered runtime identities; callers cannot supply filesystem paths.

## Tool contracts

Arguments are a strict tagged object: `{"tool":"team.snapshot"}` or `{"tool":"evidence.read","sequence":1,"updateId":"…"}`. Unknown fields and tools reject. There are no actor, project, team, run, action, recipient, account, arbitrary projection, query or path arguments.

The snapshot contains current normalized durable roster activity, objective/draft metadata and at most 16 evidence handles from this action's immutable sealed input. It does not ingest new events. A planning action receives only its supervisor and objective/draft metadata; no approved worker authority is invented, and `evidence.read` is unavailable. A review action reads only its exact current approved team.

Evidence retrieval requires both the sealed sequence and update identity. A routed entry that was not sealed into this action is unavailable, even if the same supervisor may otherwise read it. The facade derives the recipient and delegates to existing authenticated scoped retrieval. The response preserves original event/source identity, source access classification, redaction and truncation; notes are untrusted data. Reads do not queue or deliver instructions, move a delivery/decision cursor, authorize a tool, start inference or change a writer.

JSON input is capped at 1 KiB and responses at 64 KiB. Snapshots contain at most three roster members. Objective text is capped at 4 KiB, each roster text field at 2 KiB, source detail at 8 KiB and source references at fixed identity bounds. Truncated text carries an explicit flag. Every response is labeled read-only and `executionAvailable: false`; it is an observation, not an atomic permission grant or proof of comprehension.

Tests use explicit synthetic admission fixtures without native processes, inference, login or credential reads. They exercise exact source/redaction, omitted/foreign handles, old actions, Stop/restart, revoked profile/account/policy, response races, strict argument shape, bounded detail and failed submission returning no owner.
