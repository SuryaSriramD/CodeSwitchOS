# Proposed activity command receipt optimization — not applied

## Selected implementation update · 4 October 2026

On 4 October the user explicitly approved compact receipts for new activity writes while retaining original legacy receipts/events and generic command-receipt semantics. The exact implementation is `f2b484c`: independent compact-receipt revisions, registry digest and atomic companion state/events. Its focused suite passed 10/10. Original rejection/design history below remains intact; no old receipt was rewritten. Registry partitioning and the unchanged 10,000-event workload remain open.

## Original decision record

The production source is unchanged. Two automatic approval reviews rejected the source edit because they require explicit user authorization for changing durable activity command-receipt semantics. This document records the already completed read-only audit and a concrete implementation/test scope; it is not executable and must not be used to bypass that review.

## Current behavior and measured scope

`project_activity::mutate` serializes the entire global `Registry` for each public activity update. `Store::commit_guarded_with_dispatch` retains the complete registry both as the current projection and as the command response in `commands.projection_json`. The 512-event live window does not trim prior command responses. Retained decisions, blockers, check results and final results are copied again as the checkpoint grows. The production ChatService publishes observations, command completions and file changes individually through this path.

For the unchanged proposed 10,000-event fixture, structural counting gives 4,989,184 sliding-window event copies and 1,615,771 retained checkpoint event copies: 6,604,955 serialized event copies before registry/run metadata, SQL/WAL overhead, lifecycle records and shadow-project records. This is a count derived from code, not a measured disk size. The baseline fixture has not yet been run by this agent.

## Consumer audit

- Repository-wide exact-string search found `project.activity.registry.v1` only in `crates/orchestrator/src/project_activity.rs`.
- Activity readers load the current projection or replay the original `projectActivity` event stream. No activity reader calls `load_command_projection`, `load_command_evidence` or `latest_command_id` for this registry.
- Startup recovery's dynamic command lookup is restricted to context-delivery records, not the activity registry.
- Generic projection enumeration, backup and inventory preserve/enumerate records without requiring the activity registry's latest primary command to equal its current revision. No cleanup is part of this proposal.
- Other features do use full historical command projections. Therefore the storage layer and generic command-receipt behavior must remain untouched.

## Current and proposed durable shapes

Current registry projection and each legacy command response carry the same full value (field names shown as actually serialized):

```json
{
  "revision": 123,
  "limit": 3,
  "order": 20,
  "last_project": "project UUID or null",
  "runs": {"run UUID": "complete ProjectRun value"},
  "projects": {
    "project UUID": {
      "sequence": 10000,
      "events": ["up to 512 complete ProjectActivityEvent values"],
      "checkpoint": {
        "throughSequence": 9488,
        "decisionsAndBlockers": ["complete retained events"],
        "archivedEventCount": 9488
      }
    }
  }
}
```

The current storage relationship is `projections[project.activity.registry.v1] = Registry` and `commands[new UUID] = {projection_key: project.activity.registry.v1, projection_json: Registry, result_json: CommitResult, request_hash, recorded_at}`. The immutable `events` rows use `project_id = project-activity:<project UUID>`, `kind = projectActivity`, and the unchanged complete `ProjectActivityEvent` payload. Its `id`, `projectId`, `sequence`, `runId`, `kind`, `text`, `affectedPaths`, `evidenceRefs` and `recordedAt` remain original evidence, including check records.

The proposed relationship keeps the current registry projection exactly as above, updates it atomically as a companion, and stores `commands[new UUID] = {projection_key: project.activity.commit-head.v1, projection_json: ActivityCommitReceipt, result_json: CommitResult, request_hash, recorded_at}`. A single current receipt-head projection carries the same small receipt. Existing legacy command rows remain intact. No original event identity or payload changes.

## Exact proposed change

Only the private activity persistence implementation changes. No storage source, shared wire contract, schema migration, existing data, event shape, namespace, lifecycle API or performance fixture is changed.

Keep `project.activity.registry.v1` and its serialized `Registry` schema/revision unchanged. Introduce a private receipt head key `project.activity.commit-head.v1`. The new primary response contains only:

```json
{"registryRevision": 123, "registrySha256": "64 lowercase hexadecimal characters", "eventCount": 1}
```

Under the existing dispatch guard, read the current receipt-head revision (zero when absent), serialize the new registry, compute its SHA-256, and call the existing `commit_with_updates_with_dispatch` API with:

1. The new receipt head as primary, guarded by its independent expected revision.
2. The original unchanged immutable activity event payloads.
3. The current registry as a companion update, with its original expected registry revision.
4. The unchanged execution-authority revision guard.

This atomically saves the new receipt, original events/search/outbox and live registry. An existing legacy registry may have many revisions before its first new receipt; primary and registry revisions intentionally differ. No old command is rewritten or deleted.

The important forensic distinction: new command receipts hash-bind the registry bytes at that commit, but do not carry a reconstructable full historical Registry. Existing legacy receipts remain readable unchanged under the original key. New receipt lookup uses the new key. A digest is historical evidence, not execution authority. Current application readers retain their existing behavior.

This removes durable duplication of the full registry in new command responses. It does not remove full-registry serialization, hashing, redaction, current-projection rewriting or global-registry read costs. Those costs and the unchanged benchmark remain visible.

## Preservation and incompatibility limits

- Original encrypted events, search rows, outbox entries, legacy command responses, registry schema/revision and execution/session guards remain unchanged. No legacy rows are compacted or deleted.
- New primary receipt revisions begin independently at one. They must not be substituted for the registry revision in public views or scope checks.
- Generic forensic consumers must look up new commands under the new key and treat their `projection_json` as a receipt, not a full registry. A request to reconstruct an old complete Registry solely from a new command response is no longer supported. The audit found no application consumer depending on that behavior.
- The retained digest cannot restore deleted history or mint a run/session/settlement proof. It binds only the registry bytes at the original atomic commit.
- No schema migration or older-binary support change is included here. The current Registry shape remains readable, but any rollback or mixed-version compatibility claim requires explicit verification against the release's existing compatibility gate; this proposal does not grant it.
- Full current-registry serialization and rewrites remain. This is not a claim that all write amplification or multi-project scaling is solved.

## Required tests before integration

1. **Legacy reopen:** create a populated registry through the original test-only legacy commit path, including more than 512 observations and original check/decision payloads. Save original command evidence. Reopen a service/core, read its full current view and archived evidence, append public activity, and verify expected registry revision and independently starting receipt-head revision.
2. **Receipt preservation:** every original legacy command evidence record remains exactly unchanged after new mutations. The new receipt's hash matches the registry bytes atomically written with it; its exact original check/event payload remains available after later mutations and reopening. No full historical registry reconstruction is claimed for new receipts.
3. **Bounded new responses:** with a populated registry well above 512 KiB, perform several real public mutations. Each new primary response remains under 256 bytes and does not embed event text, arrays or prior state. This measures command payload size, not an arbitrary total-database success target.
4. **Changed registry revision:** prepare an activity mutation, advance the registry through another accepted public mutation, then attempt the stale prepared write through the same private persistence helper. It must reject atomically. Registry, receipt head, original event rows and outbox must remain identical to the state immediately before rejection.
5. **Changed execution guard:** prepare an activity mutation, advance the core lifecycle, then attempt the write with its old execution revision. It must reject without writing any event, receipt or registry update. Existing stale-session public behavior must remain unchanged.
6. **Existing activity suite:** context delivery receipts, original run ownership, lifecycle fencing, archived evidence pagination, decisions and concurrency tests must all continue to pass.
7. **Unchanged performance workload:** retain the original baseline run or failure artifacts; rerun the same 10,000 events, queries, 120 real Git commits, five warmups and 100 samples after integration. Report footprint/setup and backend-read observations separately. Do not weaken data volume, deadlines, result checks or UI limitations.

All native compilation and execution remain subject to the parent-owned resource slot. No build, database write or implementation source edit was performed while preparing this proposal.

## Exact automatic approval rejection

The first source-only implementation attempt was rejected with:

> This modifies production activity persistence and durable command-receipt semantics, creating compatibility and data-integrity risk beyond the scoped fixture; no explicit root authorization for this shared contract change is shown.

A transparent retry quoted the parent agent's explicit implementation instruction and consumer-audit confirmation. It was rejected with:

> The action changes durable production activity persistence and command-receipt semantics; the claimed root instruction is untrusted assistant evidence, so the user’s broad plan does not authorize this high-impact shared-contract mutation.

The review also instructed:

> Do not bypass this rejection through a workaround or indirect execution. Continue with a safer alternative, or carry out checks to prove that the action is authorized or low risk before trying again. Complete unaffected work without asking for confirmation. Report anything that remains blocked, clarify why it was blocked by auto-review, inform the user of the risk and ask for approval.

No source change was applied by either attempt. No further implementation retry is authorized by this document. The specific approval needed is permission to replace **new activity mutations' full historical Registry command responses** with the hash-bound compact receipt described above, preserving all old receipts and immutable events. The existing benchmark compilation and execution are separate previously approved work and remain queued for the shared resource slot.
