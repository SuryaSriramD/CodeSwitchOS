# Artifact-bound approved-check intents

`CoordinatorService::artifact_check_requests()` records a bounded Rust-only User request for one exact published worker artifact and one exact approved project check. It performs no native launch, source inspection, blob read, materialization, resource reservation, model call or validation. There is no renderer endpoint or supervisor tool.

Every record remains `pendingPrerequisites` with `executionAvailable: false`. A check whose catalog target is `worker` is intended to inspect that worker's immutable output in a **separate validation allocation**. This request never authorizes running it in the publication source workspace.

## API and exact bindings

- `request_user(session, request)` is a trusted Rust User-broker boundary. No actor, shell text, environment value, path override, result, workspace owner or dispatch permit can be supplied. A future supervisor tool must prove its own live admitted owner; it cannot infer User authority and call this method.
- `receipt(session, project_id, command_id)` authenticates the original immutable intent after lost replies, project changes or core restart.
- `inspect(session, request_id)` retains the original receipt and adds fixed current blockers. It never mutates history or moves delivery/admission state.

The inert request pins current project and production selection revisions, team revision, approved plan revision/hash, assignment ID/generation; artifact ID/version, snapshot ID, capture/archive/working-tree digests; check ID, catalog revision, definition revision/hash and authorization generation. The core resolves the exact literal structured definition from the approved catalog. Plan acceptance prose and supervisor proposals are never converted into commands.

Fresh creation requires the exact current approved team and assignment, authenticated settled artifact publication from its exact original prepared job, and current User approval of a Worker-target definition. Its record includes original artifact-publication, proposal and approval command/event provenance plus the requesting core and current parent/worker identities. `Settled` publication is only settlement of that read-only publication operation; it does not prove source-writer quiescence or release.

For the supported two-assignment A→B plan, a dependent artifact is eligible only with authenticated [first-use consumption](artifact-consumption.md): B’s completed repository-consumption receipt authenticates the original selected A artifact/version, and B’s publication must carry that receipt’s exact consumption pin. Fresh requests and current-input inspection require that selection to remain current; missing or stale proof fails with `Exact current dependency consumption proof is required for check requests`. The plan DAG or an empty dependency map cannot substitute. Optional newer artifact publication leaves the explicitly selected older version valid; it does not repin or rematerialize B. This initial slice conservatively invalidates current-input inspection after *any* catalog revision change, including an unrelated check; it never silently repins an approval.

## Storage, retries and invalidation

At most 64 immutable request records are stored per project. Each record is revision 1, capped at 32 KiB including the approved definition. The bounded index, original record and two provenance events commit atomically. The fresh commit guards current core, project, selection, team, catalog/definition, authenticated artifact journal/head revisions and, for dependent output, exact current dependency/consumption evidence; the index companion is compared in the same transaction. No source or blob I/O occurs while the dispatch gate is held.

Reads authenticate each record against the original command receipt and event, then verify the complete bounded contiguous index against its immutable receipt prefixes. Missing, changed, orphaned or rolled-back projections, missing prefix evidence, malformed records and capacity overflow fail closed. Request digests use canonical JSON values, so field-order changes during persistence cannot alter logical identity. Reusing an ID with changed inputs is rejected.

An identical retry returns only its original historical acknowledgment, even if Stop or revocation has since occurred. It cannot create another request or renew authority. The separate inspection reports current project/selection, plan/assignment, approval or artifact blockers; after restart it also reports the changed originating core. Errors never overwrite saved history. Every view additionally reports the separate validation allocation and native check admission prerequisites; there is no execution-ready or successful-check state.

## Remaining execution prerequisites

Actual execution needs an artifact-derived, independently reserved validation workspace with a retained physical owner, authenticated dependency materialization/eligibility, qualified native command admission and resource policy, sticky Stop/uncertain-process recovery, exact runtime/configuration/input observations, and independently recorded results. Existing Worker/Supervisor inference admission and capture-based Worker/Integration workspace jobs are not repurposed as validation authority. A future consumer must revalidate all input/approval/current-scope bindings atomically at its own admission and dispatch boundaries; reading this historical request is insufficient.

Tests reuse the existing synthetic artifact publication fixture. They exercise genuine publication and catalog receipts, exact input/provenance, lost acknowledgment and restart, Stop/revocation/reapproval, unsupported dependencies, optional newer artifacts, unsettled publication, all fresh commit guards, missing/altered/rolled-back evidence, bounded capacity and project switching. They make no real Keychain, APFS, runner, provider or model calls.
