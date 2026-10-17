# Desktop tool decisions

The Tool requests surface exposes requests from a core-owned managed turn and saved request history. It does not launch a provider, enroll a capability or reconstruct a native callback. A separate Worker turns surface now connects the implemented assignment producer, desktop queue broker and exact-frame preview/confirmation UI to the trusted fresh directed Codex setup/submit/drive bridge. Independent enrollment, selected-profile qualification, restored new-journal history and the combined packaged native journey remain required before production execution is available. The desktop configuration registry starts empty.

## One owner for a live turn

`approval_desktop::ApprovalRegistry` contains bounded display summaries and typed User commands. `drive` owns a `ManagedNativeTurn` inside the trusted caller's workspace scope. The workspace, session, live callbacks, prepared frames and response claims remain on that owner thread; the registry does not share or deserialize them.

The owner pumps native observations, applies queued choices through `decide_tool(Actor::User, ...)`, and publishes committed request facts. It releases the status mutex before all database, native, workspace and provider operations. Leaving the Tool requests view neither stops the owner nor discards its commands. The implemented `WorkspaceExecutor` can retain the application lock, service/session/BlobStore owners and mounted repository borrows through a trusted `WorkspaceTask` closure. The closure receives general cancellation and must obtain fresh admission before constructing a turn. That bounded queue is not a renderer execution endpoint. See [desktop workspace preparation](desktop-workspace-preparation.md).

The trusted [native worker bridge](native-worker-setup.md) accepts independently enrolled account/profile/launch configuration and run/action/context records from the implemented assignment producer. The desktop broker queues the producer and bridge inside the retained workspace scope; exact requests cannot create a second task for that job, and dropped closures become reconciliation state. `PreparedNativeWorkerTurn::prepare` records durable setup intent before launch, performs only bounded native initialization and retains the exact sealed turn frame. Intent or Ready history prevents relaunch for the same action after an uncertain reply or restart. A Ready record cannot reconstruct its live owner.

The Worker turns UI now presents the retained input, exact plan/assignment/session/frame/context identities and charge disclosure. `poll_waiting` maintains the owner without model input while the User confirms that review; unknown exposure requires its explicit charge acknowledgment. The confirmation registry journals the exact intent and matching one-turn acknowledgment. An acknowledged confirmation means saved consent, not observed model-input delivery or permission for later turns/tools. `drive` consumes the same frame through fresh admission and passes the same Stop signal into `ApprovalRegistry::drive_with_cancellation`. It does not expose a bare managed turn that could lose this control. Independent enrollment/qualification and packaged verification remain pending.

Registry capacity is bounded. A completed entry can be removed from the in-memory roster to admit later work; durable request records remain available through history. Running owners cannot be replaced by a duplicate dispatch registration. Failing or panicking owners request stop and preserve uncertain effects; this is not a proof of process quiescence or permission to release a writer.

## Typed desktop boundary

| Command | Input and result |
| --- | --- |
| `get_tool_approvals` | Fast in-memory summaries; no input, native callback or admission object. |
| `get_tool_approval_history` | Optional project, bounded cursor and page size; read-only historical summaries under the current core. |
| `decide_tool_request` | Dispatch/request IDs, expected revision, identity digest, command ID and choice; returns the exact request and its queue/result state. |
| `cancel_workspace_preparation` | Separate workspace-owner control with job ID, expected control revision and command ID; requests general stop without requiring an approval request. It cannot construct a native callback. |

Input schemas reject unknown fields. The broker assigns User identity. The renderer cannot supply native RPC, command text, effect content, account, policy, approval ceiling or a replacement callback. Display fields include redacted command/cwd/reason or file changes. Missing or malformed details cannot establish positive approval eligibility.

`userDecisionAvailable` identifies a live request that can receive a User choice. `approveOnceAvailable` is a current-policy hint, not authority. The core repeats exact request, policy, workspace, deadline and generation checks when committing the decision and before response writes. Deny and Stop remain separate; Stop cancels the task and does not send a native decline.

## Exact retries and navigation

A desktop command carries one immutable request and command ID. Repeating that exact command returns or continues its original result. Reusing the ID with another choice, request or revision fails. The frontend retains unresolved IPC requests in memory across navigation and also restores the original request from registry receipts.

Queue state and durable authorization are distinct:

- `queued` / `applying`: the live owner has accepted the UI intent; authorization is not yet acknowledged as committed.
- `applied`: the exact core decision committed. Native response delivery and tool effects remain separate facts.
- `rejected`: the command did not obtain authorization under the current request/scope.
- `retryRequired`: its original owner can retry the same command to reconcile an uncertain result.
- `reconciliationRequired`: the owner is gone and the result remains uncertain. Do not offer a retry that could reconstruct authority or replay a response.

A lost IPC response retains the original choice. Polling or navigation never creates a replacement decision ID. The view rejects older request revisions, omits stale responses after unmount and does not display raw error strings. An expired or closed request cannot be approved by an old page; the core independently enforces that rule.

## General cancellation without an approval request

`ApprovalRegistry::drive_with_cancellation` accepts a trusted `Arc<AtomicBool>` from the scoped owner. It checks that signal before the first tick, before queued decisions and after bounded owner calls. Once observed, cancellation stays latched even if a caller later resets its signal. The registry closes decision availability, skips unstarted decisions and cancels the managed turn; it does not invent an approval ID or send a native decline.

The owner continues a bounded drain to retain late observations and exact decision receipts. An uncertain decision may be resolved by its original durable receipt, without resubmitting the native response. If no terminal observation arrives within the drain window, the owner reports reconciliation rather than claiming quiescence or releasing the writer. A blocked synchronous call must return before the next cancellation check; this does not promise immediate Keychain interruption or proof that delegated OS work stopped.

The workspace owner's Stop control signals both helper cancellation and this general turn signal. Its acknowledgment records the control request only. The implemented desktop queue/worker bridge uses that same signal during setup, confirmation waiting, submission and approval driving. The combined prepared APFS workspace/real-provider cancellation journey remains unqualified. In Worker turns, blocked confirmation or one owner's Stop does not block another owner's control or status polling.

## Restart and history

The startup recovery service interrupts old pending requests before repairing historical worker delivery. The history reader pages through a fixed projection-key range, validates the current core and returns no actionable owner. Some historical records may remain pending until startup reconciliation reaches them; their UI controls are still disabled.

Interrupted callbacks, uncertain responses, explicit provider resolution and fully written response receipts remain distinct. A written response does not prove the command ran successfully. No history read reconstructs a response claim, resumes inference or releases a workspace writer. Workspace startup/status restoration also reads metadata only: a saved Prepared job cannot reconstruct its mounted borrow, enqueue a task or repeat provisioning/attach. Native setup history likewise blocks automatic relaunch rather than restoring a frame. Read-only inspection can now collect edited evidence after the old execution handle ends, within the same mounted physical scope and subject to writer/lifecycle exclusion. Its sealed handle cannot enter admission. Edited executable rebind, remount adoption, detach and uncertain-helper release remain separate work.

The newer worker-request, retained-review and turn-confirmation journals still need bounded restored history and startup reconciliation. Current Worker turns restores exact in-memory requests/receipts across navigation, not a live owner after process restart. Existing tool-request history and startup delivery repair cannot substitute for that missing journal-specific recovery.

## Verification scope

Frontend tests cover typed request boundaries, the three choices, exact retry after a lost response and navigation, restored command receipts, unsupported/expired/resolved requests, read-only history, sequential polling and bounded pagination. Rust owner and actual-helper fixtures additionally cover cancellation with no pending approval, cancellation during blocked work, skipped queued decisions, late receipt reconciliation and bounded drain without terminal evidence. These fixtures use synthetic providers and qualification facts.

The [earlier assembled report](verification/tool-approval-workspace-integration-20260916.json) records **473 Rust and 102 frontend tests**. The [workspace owner report](verification/workspace-owner-integration-20260916.json), **521 Rust / 114 frontend**, and later [native setup/inspection report](verification/native-setup-inspection-integration-20260916.json), **534 Rust / 114 frontend**, are also historical baselines before the producer/confirmation increment. Current aggregate results belong in [implementation status](../Progress.md#current-completion-baseline); no new total is asserted here.

Fresh mounted-workspace ownership, the assignment producer, desktop queue broker, exact-frame confirmation UI and trusted fresh Codex bridge are implemented. Independent enrollment, actual capability qualification, restored new-journal history, packaged approval/recovery and the combined native journey remain separate gates. See [durable approval responses](approval-response-design.md), [native worker setup](native-worker-setup.md), [desktop workspace preparation](desktop-workspace-preparation.md), [workspace recovery boundaries](workspace-recovery-plan.md), [startup recovery](startup-recovery-design.md) and the [implementation plan](../Progress.md#delivery-phases).
