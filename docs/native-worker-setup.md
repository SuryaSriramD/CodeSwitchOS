# Native worker setup and exact turn confirmation

The trusted [worker bridge](../crates/orchestrator/src/native_worker.rs) connects an already prepared workspace to native protocol initialization, exact-frame admission and the existing approval owner. The assignment request producer, desktop queue broker and exact turn-confirmation UI are now implemented around it. This path supports the first fresh, individually directed Codex turn for an approved assignment. In trusted Rust, a dependent assignment also requires authenticated [first-use consumption](artifact-consumption.md) of its explicitly selected producer artifact/version and the same retained dependent workspace owner. Actual runtime/account/billing/containment qualification and trusted configuration enrollment remain required before production execution is available. The desktop configuration registry starts empty; installed software or a displayed connection cannot populate it with authority.

## Assignment request producer and desktop queue

`CoordinatorService::prepare_assignment_worker` in the [request producer](../crates/orchestrator/src/worker_request.rs) accepts a workspace job ID, its expected durable revision and an idempotency command ID. It runs inside the existing live mounted-workspace scope. Provider configuration comes separately from trusted Rust code, not renderer fields. The producer rechecks the selected project/team, exact approved assignment and generation, authenticated capture/allocation, physical scope, current core and independently enrolled account/profile/launch configuration. For the supported A→B plan, required input is resolved from B’s completed consumption receipt and actual artifact-derived initial tree, while the original common capture remains lineage. The exact selected A version must still be current; missing or stale proof is refused. These pins enter required worker-context metadata. Ordinary desktop preparation does not select or materialize dependencies: a dependent desktop adapter must retain the same `with_dependency_owner` callback through preparation, confirmation and the worker turn.

Before reserving a writer or preparing an action, the producer journals generated run/action/dispatch/runner identities, the exact request/configuration and fixed child command identities/revisions. It then reserves the writer, prepares the model action and queues bounded assignment/team context through existing services. Guards bind the plan, workspace and current authority at each stage. An interrupted preparation cannot invent another run or silently repeat setup. A completed same-core request may reopen only its original eligible prepared record; native setup retains its separate no-relaunch fence. Configuration changes, changed command fields or another core require reconciliation.

The [desktop broker](../apps/desktop/src-tauri/src/worker_dispatch.rs) accepts at most one request for each retained workspace job. It reserves the exact in-memory request before queueing a trusted closure in `WorkspaceExecutor`. Duplicate commands return the original receipt; another command cannot queue a second task for that job. A rejected or dropped closure marks its request reconciliation-required instead of leaving it queued. Preparation phases are status only; they never create a profile, permit or permission.

The queued closure invokes the producer, native setup and `drive_worker_turn` on the existing owner stack. The workspace owner retains the application lock, service/session/blob owners and real volume/repository borrows. Registry locks protect bounded metadata only and are released before native/storage work, queue submission or closure destruction. Preparation runs off the UI thread. Stop uses the same cancellation signal as the mounted owner and does not require a pending tool request.

The configuration map is Rust-only, limited to independently qualified registrations and empty after restart. The implemented broker does not provide an enrollment screen, inspect credentials to manufacture eligibility, or fall back to a synthetic profile. Without a registration, the preparation UI displays an explicit unavailable reason.

## Ownership and setup

The request producer supplies core-owned run/action/context records and an independently enrolled account/profile/launch configuration. Renderer input cannot enroll those facts. The bridge neither fabricates qualification nor creates user consent.

```text
scoped mounted workspace owner
  → exact assignment request and durable run/action/context preparation
  → shortened borrow of its execution handle
  → current managed admission and exact launch binding
  → durable setup intent for this run/action
  → anchored private runner and bounded initialization
  → retained native session, transport and sealed turn frame
  → separately recorded exact user acknowledgment when required
  → fresh admission and one frame submission
  → tool decisions, general cancellation and durable observations
```

`ManagedWorkspaceExecution::reborrow` shortens the existing live borrow; it cannot outlive the original owner. Inspection handles cannot use this API. The bridge records setup intent before starting the helper. An existing intent or ready record prevents another setup for the same action, including after restart or an uncertain reply. Saved metadata cannot reconstruct a live transport or frame.

Only initialize, initialized and fresh-session-open control messages may pass the setup write gate. Every bounded write rechecks current plan, assignment, account, profile, policy, capacity, launch configuration, held workspace and cancellation. Native metadata preflight runs before acquiring the database dispatch gate; helper-free checks run under it. Initialization has a bounded deadline. Dependent setup, admission and each input/tool dispatch also recheck the exact consumption and selected-version guards. Invalidation during a silent active turn requests Stop and drains the original transport; it cannot prevent every write by a child already stopping, prove descendant quiescence or release its writer. Opening a session does not authorize inference.

## Prepare, confirm, submit

`PreparedNativeWorkerTurn` owns the exact sealed frame after initialization. `frame_digest()` identifies those bytes, including their native session identity. For unknown charge exposure, the user acknowledgment must bind that digest; an acknowledgment of generic prompt text or a reconstructed frame is insufficient.

While confirmation is pending, the owner calls `poll_waiting()` to keep the watchdog serviced and detect cancellation, revoked authority or unexpected native events. Polling sends no model input. The public `drive` method consumes the retained object once; it accepts only the current admission revision and the separately recorded acknowledgment reference. Its private submission step still validates the complete request through admission. Failed or uncertain submission does not create a replacement frame.

`drive` passes the same general Stop flag to `ApprovalRegistry::drive_with_cancellation`. The bridge cannot return a bare turn that loses this cancellation binding. Existing approve, deny, response receipt and late-observation behavior remains in that owner. Setup completion, provider acceptance, tool outcome, code validation and writer release remain distinct facts.

## Implemented exact confirmation registry and UI

`CoordinatorService::drive_worker_turn` connects the retained turn to the [confirmation registry](../crates/orchestrator/src/worker_turn_desktop.rs). It persists an immutable review before exposing the live owner. The review binds project/team/assignment and generation, approved plan revision/hash, workspace/run/action/dispatch, account/runtime, native session, frame digest, context manifest/input hashes, charge disclosure and expiry. The registry holds at most 64 turn entries and 16 commands of each control kind per entry; the bounded redacted input preview is limited to 64 KiB. Truncation prevents confirmation. A saved review cannot reconstruct a native frame or live callback.

The owner continues `poll_waiting` while awaiting a User choice. Confirmation has a bounded deadline, and stale owner validation removes confirmation availability. The exact typed command binds dispatch, expected review revision, review digest, command ID and charge acknowledgment. Unknown charge exposure requires an explicit acknowledgment for that exact frame; metered execution stays unavailable. The trusted core journals the User intent and records its matching one-turn acknowledgment through admission, then submits the original retained frame under fresh checks. No renderer actor, raw command, profile, configuration or replacement input is accepted.

Confirmation receipts distinguish `queued`, `applying`, `acknowledged`, `rejected` and `reconciliationRequired`. **Acknowledged means durable User consent; it does not establish that model input was sent.** Duplicate exact commands return the saved state without another submission. Conflicting commands fail. Uncertain persistence stops the owner and preserves reconciliation rather than reconstructing a frame or replaying input. Terminal receipts remain terminal for this registry owner.

Stop is a separate typed command with dispatch, expected revision and command ID. An older revision can still stop that same immutable owner; a future revision fails. It signals cancellation without native or storage IO under the status lock. Its receipt records requested cancellation or an already-ended/reconciliation state, never process quiescence or successful effects. The general workspace Stop signal remains shared through setup, confirmation waiting, admission and tool-decision driving.

### Desktop commands and behavior

| Command | Boundary |
| --- | --- |
| `get_worker_launches` | Bounded workspace/configuration/request summaries; creates no task or authority. |
| `prepare_worker_turn` | Job ID, expected job revision and command ID; queues one trusted preparation closure. |
| `get_worker_turns` | Current bounded review/status snapshots; returns no native frame, callback or permit. |
| `get_worker_history` | Read-only authenticated saved request/review/confirmation facts, with bounded cursor pagination and no live controls. |
| `confirm_worker_turn` | Exact review identity, revision, command ID and charge acknowledgment; queues a User intent for its live owner. |
| `stop_worker_turn` | Exact dispatch/control request; signals Stop independently of confirmation and native IO. |

[WorkerLaunches](../apps/desktop/src/WorkerLaunches.tsx) provides explicit preparation for an eligible ready workspace. Its API-scoped request, receipts and mutation epoch survive navigation. A delayed pre-receipt status cannot restore preparation availability, and an older queued reply cannot overwrite a later terminal phase. Metadata restoration never queues a task.

[WorkerTurns](../apps/desktop/src/WorkerTurns.tsx) displays actual retained input, exact identifiers and charge disclosure, with separate **Run this turn** and **Stop** controls. The unknown-charge checkbox applies only to that review. Exact command IDs and checkbox values survive navigation and lost replies. Status polling remains independent of blocked confirmation/Stop calls; one owner's blocked control does not block another owner's Stop. A failed status read disables Run without claiming the owner disappeared. Cached facts or saved receipts cannot restore actionability; expired, truncated, changed, metered or ownerless reviews remain unavailable. Browser preview creates no substitute turn.

## Restart and remaining qualification

Preparation, setup, review and confirmation journals preserve original identities and evidence. The live desktop configuration/turn registries are not restored as executable owners. Restart cannot recreate a transport, refresh consent, repeat a queued closure or reuse an uncertain native launch. The [bounded history reader and startup audit](worker-history-recovery.md) now restore saved facts in a separate read-only panel. Historical consent remains separate from input delivery, effects and permission to resume. Packaged restart verification remains required.

- Qualify actual runtime, executable, account/billing, containment and prior-user tool scope; enroll only supported profiles.
- Verify the complete packaged workspace-job → desktop queue → native setup → confirmation → approve/deny/Stop journey with the independently qualified selected provider, including blocked IO, failure, exact retries and restart.
- Verify preparation/confirmation history and startup reconciliation in the packaged restart journey, preserving uncertainty and independent live controls.
- Complete independent quiescence proof, uncertain-fence release, edited-workspace executable activation, remount adoption and controlled detach. Read-only same-scope inspection does not supply those permissions.
- Add supported native resume, Claude execution, restricted supervisor turns and concurrent workers through their separate qualification gates. Authenticated first-use dependency consumption is implemented as a separate prerequisite; mid-work contract-change delivery, safe updated materialization and renewed dependent eligibility remain unfinished.

## Evidence boundary

The [earlier native setup/inspection report](verification/native-setup-inspection-integration-20260916.json) remains historical evidence for the bridge before this producer/desktop-confirmation increment. It records the blocked final native inspection separately from prior-bundle responsive navigation during Keychain wait. Current verification belongs in the [implementation status](../Progress.md#current-completion-baseline); this design does not assert a new assembled total.

The focused tests use the actual private helper and encrypted core services with synthetic native children, mounts and qualification facts. They establish bridge behavior, not a live provider, packaged desktop execution, general containment or complete workspace recovery.
