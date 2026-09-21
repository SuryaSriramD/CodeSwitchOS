# Durable startup context and delivery

`crates/orchestrator/src/context_delivery.rs` and its typed supervisor module `crates/orchestrator/src/supervisor_context_delivery.rs` implement the startup portion of implementation packages F1/F2. It stores a compiler-produced input before dispatch and records subsequent delivery observations independently. It does not launch a provider, authorize inference, qualify an adapter, or send a message.

## Trusted boundary

`ContextDeliveryService::compile_and_queue` accepts a Rust-only `ContextInput` assembled by core retrieval and compiles it internally. It deliberately does not accept a `ContextPackage`, a renderer-supplied manifest, or provider JSON as proof of context construction. Preview still uses the compiler without persistence or delivery effects.

Queueing requires an existing prepared `ModelAttempt` action, a held writer admitted in the current core generation, and complete matching assignment, account, supervisor, approved-plan, policy, and writer-generation bindings. It rejects persistence after dispatch. Draft planning cannot enter this approved-execution path. Simulation packages remain explicitly simulation and are never relabeled as live evidence.

The run's provider/runtime/configuration, runner identity, and physical workspace identity are copied into immutable startup bindings. Logical project, conversation, recipient and workspace identifiers come from trusted context retrieval and are fixed with that package. This foundation cannot independently prove those logical identifiers against project/workspace registries; the dispatcher must supply that association. Context bookkeeping is not an admission check or an execution permit.

## API and ordering

```text
ExecutionAuthority: reserve writer → prepare model action
ContextDeliveryService: compile_and_queue → durable Queued receipt
ExecutionAuthority: record exact dispatch
Trusted adapter: observe exact serialized input → Included
Trusted adapter: correlate official response → ProviderAccepted, when observable
Trusted adapter: correlate qualified acknowledgment → exact acknowledgment coverage
ExecutionAuthority: record action result and reconcile
```

The core-only commands are `QueueContextCommand`, `ObserveContextCommand`, and `RecoverContextCommand`. Each has a bounded command identity and expected per-action delivery revision. Observation constructors require the actual core session, exact run/action/dispatch/runner/writer/recipient/manifest target, an evidence identity, and a strictly increasing observation sequence.

`ContextDeliveryObservation::included` hashes the actual context segment extracted from the provider request and compares its length and SHA-256 with the stored exact UTF-8 input. A successful pipe write does not prove provider acceptance. `provider_accepted` requires a bounded correlated official receipt; a process start, partial stream, exit status, or provider prose cannot manufacture this observation. These constructors are available only to trusted Rust integrations and have no deserialization or desktop IPC path.

The live worker path requires the original current core and held writer binding. It normally persists observations while the action is dispatched. Exactly correlated late Included/ProviderAccepted facts may still be recorded while that action is Unknown, before explicit context recovery is recorded; they cannot restore authority or release the writer. Stale cores and dispatch bindings remain rejected. The separate supervisor path retains its stricter unknown-action fence.

## Supervisor planning and review

The supervisor path uses `compile_and_queue_supervisor`, `observe_supervisor`, `record_supervisor_recovery`, and `supervisor_snapshot` on the same service. Its command and target types are separate: `QueueSupervisorContextCommand`, `ObserveSupervisorContextCommand`, `RecoverSupervisorContextCommand`, and `SupervisorContextDeliveryTarget`. Worker APIs, persisted records, original receipts, and `context.startup.v1` keys are unchanged.

Supervisor queueing requires a prepared supervisor `ModelAttempt`, its current core and run generation, and exact project, conversation, supervisor recipient, team, provider/account, and policy bindings. The recipient roster must identify that root supervisor and its generation. No assignment, workspace, physical scope, or writer generation is manufactured. Simulation cannot enter this live supervisor path.

The queue command also supplies the exact `SupervisorRunPhase` selected by trusted retrieval. Planning binds objective revision plus draft revision; draft revision zero supports the first proposal before an approved plan exists. The compiled package must use `DraftPlanning` with the matching draft revision, no approved plan, and no approved assignments. Review binds the exact approved-plan revision and uses `ApprovedExecution` context for a root supervisor without worker workspace authority. Switching between those phases requires another prepared run and another immutable package.

The immutable supervisor startup record retains the complete `SupervisorRunBindings`, including objective/draft or approved-plan revision and provider runtime/configuration. The compiler's existing schema 2 hashes the exact objective text and context; the objective revision is additionally bound in the durable queue command and run record. Trusted retrieval must establish that the objective text belongs to that revision. These records do not independently establish a live objective, plan, connection, policy, or spending registry's current eligibility. Registration, queueing, and receipt replay are not inference admission or proof of native restrictions.

```text
ExecutionAuthority: register supervisor planning/review run → prepare supervisor model action
ContextDeliveryService: compile_and_queue_supervisor → durable Queued receipt
ExecutionAuthority: record exact supervisor dispatch
Trusted adapter: observed serialized context → Included → qualified acceptance/acknowledgment
ExecutionAuthority: resolve result → prove runner stop and reconcile broker effects → close run
```

Supervisor records use `context.supervisor-startup.v1:<run>:<action>` and the same atomic execution-projection guard as workers. Both typed paths call one evidence reducer, preserving identical exact-byte inclusion, separate acceptance, bounded observations, and qualified acknowledgment semantics. A supervisor run does not gain a physical workspace merely because its context describes worker progress.

A restarted core or unknown supervisor action fences new observations immediately. Recovery preserves the exact package and historical delivery observations. A terminal result alone does not clear recovery; the supervisor run must close with trusted runner-stop and broker-effects reconciliation evidence. Subsequent core restarts keep closed, reconciled records historical. Supervisor receipt replay cannot be used as a new dispatch permit.

## Truthful states and coverage

| State or field | Evidence it represents |
| --- | --- |
| `Queued` | The exact package is durably available for a prepared action. No input has been observed as sent. |
| `Included` | The exact context segment was observed in the submitted provider request. |
| `ProviderAccepted` | A correlated official protocol response accepted the submitted input. |
| `acknowledged_event_ids` | Only the exact included events identified by qualified acknowledgment observations. |
| `Acknowledged` / `whole_manifest_acknowledged` | A qualified acknowledgment identifies the complete exact manifest. |
| `recovery_required` / `recovery` | The execution or core lifecycle requires reconciliation; historical receipts cannot imply current success. |

Acknowledgment capability is fixed at queue time from the trusted adapter profile: `Unavailable`, `ExactEventIds`, or `ExactManifest`. Unavailable acknowledgment remains unavailable. Omitted events cannot be acknowledged. Event acknowledgments are incremental disjoint unions; duplicate event IDs under a new command are rejected. Exact duplicate commands return their original receipt.

Some protocols may lack a separate acceptance response. Event acknowledgment can follow `Included` directly and records only the exact acknowledged IDs, leaving whole-package status at `Included`. A later explicit acceptance response can still advance it. A qualified whole-manifest acknowledgment may advance directly from `Included` to `Acknowledged`; the evidence remains the actual acknowledgment, without inventing a separate acceptance response. Event receipts, even for every included event, do not acknowledge the authority/roster portion of the package.

No acknowledgment proves understanding. This module does not advance a shared recipient watermark and does not materialize dependency code. Artifact consumption requires its separate authorized operation.

## Persistence, concurrency and recovery

One `context.startup.v1:<run>:<action>` projection owns each immutable startup package and its bounded delivery record. SQLCipher stores the package, observation history and original command receipt. Small metadata-only events use the application scope `application:context-delivery`; they never become project execution evidence automatically. The compiler manifest remains byte-for-byte unchanged, including `deliveryStatus: notDelivered`. Delivery belongs to the separate record.

Every mutation uses both the record's revision and an execution-projection revision guard checked inside the same immediate SQLite transaction. A competing core restart, action transition or reservation changes that guard and prevents a stale commit. Separate store handles therefore cannot double-queue or double-advance a delivery. Stable request digests reject command identity reuse with changed input and retrieve the original response after a lost acknowledgment.

`snapshot` compares the historical record against current durable execution authority. It reports recovery immediately after a core restart or unknown action, even before recovery is written. `record_recovery` durably records the established reason without replaying delivery, adding acknowledgment, or rewriting known historical inclusion. Once execution proves a terminal action and releases its reconciled writer, the current recovery requirement clears; historical recovery and delivery evidence remain unchanged. A fenced core cannot submit observations or obtain an old receipt as new authority. New execution attempts require fresh runs and fresh startup packages.

The compiler enforces its existing input/output bounds. Delivery adds a 4 MiB serialized-record limit, at most 64 observations, 256-byte logical IDs/official receipt IDs, and disjoint event acknowledgment sets drawn only from the bounded compiled package. Overflow is an explicit error that preserves all committed observations; adapters should batch event IDs where their protocol supports it. Repeated packages across command receipts remain bounded per action; a large-scale immutable-blob layout remains a future optimization.

### Historical native recovery after restart

`reconcile_native_history(session, ReconcileNativeContextCommand)` imports committed worker journal facts into the existing context record under a current core. It is separate from `observe`, whose original-core/live-writer checks remain unchanged. The optional `nativeReconciliation` field records the frozen journal, bounded scan cursor, exact source event/command IDs, original source core and the reconciling core. It is historical evidence only.

Each call reads at most 128 new command receipts plus at most seven bounded checkpoint/source lookups. The original receipt anchors a continued cursor. Immutable context hash/envelope checks, exact native event/digest-chain checks, and replay of existing delivery evidence reject substituted context, cursors or acceptance IDs. A committed full-frame write is required before Included; native acceptance alone leaves Queued unchanged. The acceptance ID belongs to its original receipt, even when a later observation changes the latest native turn ID.

Context revision plus execution/admission/native-journal revision guards prevent stale or concurrent recovery writes. Identical retries return their original result. A later core can continue a saved page; the prior core cannot. `validate_native_history_checkpoint` performs the same binding, original-receipt and cached-source checks without adding facts, including for an already completed cursor. No input is replayed, no acknowledgment is manufactured, and no Unknown outcome, claimed admission or reconciliation-required writer is cleared.

### Bounded startup recovery owner

`StartupRecoveryService` in `crates/orchestrator/src/startup_recovery.rs` schedules worker history repair. The desktop uses `CoordinatorService::startup_recovery_status` and `advance_startup_recovery`, so it does not receive Store access. The Rust-only `RecoveryStepCommand` contains an idempotency command ID and expected scheduler revision; it is not deserializable from renderer/provider input.

The existing startup owner first commits `ExecutionAuthority::begin_core`, fencing previous execution. The scheduler requires that exact current `CoreSession`; it does not begin another lifecycle. Its ordered phases are:

1. **Interrupting approvals:** enumerate prior worker tool-request records and call `recover_fenced_requests`. Outstanding requests become interrupted, and unconfirmed claims remain uncertain. No callback, response frame or send permit is reconstructed.
2. **Recovering context:** enumerate worker startup records and apply the historical importer to eligible unresolved actions. Supervisor records use a different prefix and remain outside this scheduler.
3. **Complete / Needs attention:** finish the enumeration, reporting unresolved source/evidence issues separately. Both outcomes leave execution unavailable; neither reconciles effects or releases a writer.

`Store::projection_keys_page` performs an indexed literal-prefix key scan with a saved lexicographic cursor and upper bound. The scheduler requests one source key per step. Each call stages one source operation, applies one retained operation or at most 128 new native observations, or changes phase. It does not load all per-action projections at once. Existing execution/admission services still read their aggregate snapshots; this change does not paginate those aggregates.

Before applying a source operation, the scheduler durably saves its exact child command ID, expected source revision and target. A lost acknowledgment between child commit and scheduler commit retries that original command. If another legitimate importer has advanced the context, the scheduler proves the original receipt, validates the latest checkpoint and guards that revision; it does not loop against an obsolete source revision. Duplicate scheduler commands perform no new work and return the newest durable status. Competing Store owners converge through scheduler/source/execution revision guards.

A new core revalidates the stored scheduler checkpoint and starts a new bounded metadata scan, catching records inserted behind an earlier key cursor. The per-context native receipt cursor and committed source facts remain intact, so already verified native history is not replayed from its beginning. Neither navigation nor a core restart discards a child commit that preceded the scheduler's acknowledgment.

The metadata-only `StartupRecoveryView` includes the current core binding, phase, counters, current logical IDs and receipt progress, up to 32 fixed-code issue samples, and an explicit `executionAvailable: false`. The unresolved count remains complete when samples are truncated. Invalid source bindings or immutable historical evidence become per-record issues and do not prevent later records from being inspected. Explicit historical receipt integrity/JSON/idempotency failures are classified by error type; generic database, IO and dispatch failures remain retryable and preserve pending work. Raw error text, tool bodies, filesystem paths, keys and execution capabilities are absent from the view.

Desktop background wiring is written in `apps/desktop/src-tauri/src/recovery.rs`: one owner retains the service, current session and a duplicate of the held application-lock descriptor, advances one step at a time without a UI/status mutex around database work, and retains the exact pending command on failure for explicit Retry. Renderer navigation does not own or cancel it. Typed status/retry IPC and sequential frontend status polling are written; the packaged native recovery journey has not yet been verified. Native supervisor dispatch/recovery remains task G.

## Verification and remaining integration

The latest focused command, `cargo test -p codeswitch-orchestrator --test admission recovery --all-features`, passed **17 tests**: eight scheduler regressions and nine existing native recovery regressions. They cover approval interruption before import, child-commit acknowledgment loss, a later concurrent checkpoint, another restart mid-history, competing Stores, bounded issue continuation and rejected altered/completed cursors. The storage prefix-enumeration test passed separately. Scoped orchestrator/storage library and admission Clippy passed with warnings denied. These are overlapping component checks, not a new full-workspace or packaged verification total.

The focused suites pass 15 worker-context tests and 9 supervisor-context tests, with scoped Clippy `-D warnings` and formatting checks.

The focused encrypted fixture tests cover preview without writes, immutable replay, exact-byte inclusion, independent acceptance/acknowledgment, partial and unavailable coverage, incremental receipts, observation bounds, mismatched bindings, dispatch ordering, stale generations, unknown outcomes, changed duplicate commands, original receipts, and separate-store races. A concurrent restart test verifies that a delivery event cannot commit after its core fence; a completed-recovery test preserves history after execution reconciliation and writer release. Additional supervisor fixtures cover initial planning without a writer, approved review, exact logical and phase bindings, root roster generations, immutable replay, acceptance/acknowledgment separation, unavailable acknowledgment, unknown/restart fencing, closure recovery, and concurrent queue/restart operations. A worker fixture checks that its existing stored schema and receipts remain unchanged and invisible to the separate supervisor lookup. These are synthetic protocol observations, not provider qualification.

Remaining integration includes packaged startup/retry recovery verification, qualified provider observation sources, native supervisor request/delivery/recovery integration, durable project/assignment retrieval and its revision guards, recipient-level freshness projection, supported next-turn updates, and actual adapter-specific acknowledgment profiles. Current official profiles must retain `Unavailable` until qualified. The fixture runner may queue a package while keeping it `Queued` when its stdin does not actually carry model context.
