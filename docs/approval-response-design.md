# Durable native approval responses

**Status: B2.2 is partial.** Provider lifecycle, guarded transport, durable
User decisions/outbox, opt-in managed waiting, bounded workspace capability
ceilings, a trusted desktop owner/registry, typed controls and read-only history
are implemented and component-tested. Startup now interrupts old tool requests.
Default managed submission still stops without replying. Fresh assignment preparation,
a scoped desktop mounted-workspace owner, a trusted closure queue, general
turn cancellation, the assignment request producer, desktop queue broker,
exact-frame preview/confirmation UI and trusted fresh directed Codex
setup/submit/drive bridge are implemented. Independent account/profile/prior-scope
qualification and enrollment, restored history/reconciliation for the new
preparation/confirmation journals, and the combined packaged native approval
journey remain pending. The desktop configuration registry starts empty.
Synthetic fixtures do not establish native containment or enable live approval
execution.

## Supported contract

The implemented core route provides durable responses for the managed worker
bridge and supported Codex command/file-change requests: **Approve once**,
**Deny**, and **Stop task**.
Approve once must remain inside the current approved assignment, tool policy,
workspace authority and separately qualified execution profile. Protocol support
alone cannot grant permission or expand a profile's access.

Claude stdio approvals, network grants, terminal-input grants, session-wide
permission changes and unsupported request forms remain unavailable. They retain
the current stop-and-reconcile behavior. Native supervisor approvals require a
separate role contract; this increment does not grant the supervisor shell or
repository-write access.

## Existing APIs and remaining integration

| Component | Existing implementation | Remaining gate |
| --- | --- | --- |
| Provider sessions | Sealed live inspection, reply metadata, single preparation/claim, current/write validation and late receipts; 26 session tests pass. Grant/amendment forms cannot receive Accept once | A provider token is not core execution authority; qualify actual supported request forms. |
| Transport | Capacity-before-claim, live checks before independently guarded writes, exact reply metadata/receipts; 12 actual-pipe tests pass | Qualify the actual runtime and verify the implemented desktop broker/worker bridge through the mounted scope. |
| Admission and tool policy | Current managed write guard; legacy exact-effect ceilings and optional versioned, qualified workspace capabilities | Establish real containment evidence and a trusted prior-user-scope enrollment workflow. Plan prose and inference limits cannot supply either. |
| Durable core service | Redacted bounded requests, one User authorization/decision/outbox transaction, single-use claims, guarded writes, independent receipts and fenced-core interruption; 16 integration tests pass | Qualify production profiles and verify their exact native turn through the implemented trusted workspace queue. |
| Dispatcher | Explicit opt-in waiting, User routing, bounded fresh reads before replies, retained frames/claims and receipts; 7 actual-helper integration tests pass. Default submission still stops | The worker bridge passes its shared Stop signal into this owner; qualify actual providers and verify the combined packaged handoff. |
| Trusted worker setup | Assignment producer creates durable run/action/context identities; fresh directed Codex initialization, no-relaunch intent, retained exact frame, separate User acknowledgment and consuming `drive` | Independently enroll qualified configuration and prior user scope. First-use dependent input now requires the exact authenticated consumption receipt and original retained workspace owner. Mid-work dependency refresh, native resume and other execution profiles remain separate work. |
| Storage and restart | Atomic commits, exact receipts and response state; application startup interrupts old tool callbacks and retains uncertain claims without replay | Restore bounded history/reconciliation for the newer worker-request/review/confirmation journals and qualify packaged/native restart. History remains evidence only. |
| Desktop | `ApprovalRegistry`, general cancellation, typed decisions/history, scoped workspace executor, queue broker and exact-frame confirmation UI | Enroll independently qualified scope/configuration and prove the combined packaged journey. The production configuration registry starts empty. See [desktop tool decisions](desktop-tool-approvals.md) and [workspace preparation](desktop-workspace-preparation.md). |

### Implemented trusted setup and exact-frame handoff

`PreparedNativeWorkerTurn::prepare` accepts an existing executable workspace
borrow, exact worker run/action/context records from the implemented assignment
producer and independently enrolled account/profile/launch configuration. The
desktop broker queues the producer and native bridge inside the retained owner;
it accepts only a job ID, expected job revision and command ID. The producer
journals original identities and fixed child commands before reserving a writer
or preparing an action. Duplicate requests cannot queue another worker, and a
dropped closure leaves reconciliation state. The bridge shortens the existing borrow; read-only
inspection handles cannot enter this path. The bridge records setup intent before
starting the anchored helper. Intent or Ready history prevents another setup for
the same action after restart or an uncertain acknowledgment. Saved metadata
cannot recreate the transport or frame.

Only bounded initialization and fresh-session-open messages may use the setup
write gate. Each write rechecks current managed authority, exact launch and Stop;
native preflight runs before the dispatch gate. Opening the native session sends
no model input and grants no inference permission. The bridge then retains one
sealed frame, including its native session identity. When required for unknown
charge exposure, a separately recorded User acknowledgment must bind that exact
frame digest; the bridge never manufactures consent.

While confirmation is pending, `poll_waiting` services the watchdog and rejects
Stop, revoked authority or unexpected native events without submitting model
input. `drive` consumes the retained object through fresh admission, then invokes
`ApprovalRegistry::drive_with_cancellation` with the original shared Stop signal.
Only the current admission revision and acknowledgment reference can change at
submission. No bare turn is returned to separate writes from cancellation, and
failed or uncertain submission cannot reconstruct a replacement frame. This
bridge supports the first fresh individually directed Codex turn for an approved
assignment. A dependent assignment additionally requires the exact current
[first-use consumption](artifact-consumption.md) receipt and the original retained
dependent workspace owner; a reference or approved dependency edge alone cannot
supply that input. The producer, desktop broker and confirmation UI are implemented; independent enrollment/qualification and
the combined packaged native journey remain pending. See [native worker setup](native-worker-setup.md).

The Worker turns UI shows retained input, exact plan/assignment/session/frame/context
identities, charge disclosure and separate Run/Stop controls. Unknown charge
exposure requires an explicit checkbox for that exact review; truncated or
metered input cannot be confirmed. The core journals the exact User intent and
matching one-turn acknowledgment. An `acknowledged` confirmation receipt means
durable consent, not model-input delivery or tool permission. Exact requests and
command IDs survive navigation/lost replies; polling and Stop stay independent
of a blocked confirmation. Cached status cannot reconstruct a live owner or
permit another preparation. This confirmation route is separate from the
per-effect tool decisions described below.

### Implemented prerequisite: live-request validity

`CodexSession::answer_approval` now delegates to preparation without consuming the
pending request or applying a cancel effect. The exact reply may be prepared and
claimed once. Current-request and write validation reject unsent replies after
native resolution, item/turn completion, interruption or fencing. A private
session-instance identity also rejects frames from another identical session.

The available lifecycle is `prepare_approval_reply` → `claim_approval_reply` →
`validate_approval_reply_write` → `record_approval_reply_written`.
`validate_approval_reply_current` is also available before claiming. The opaque
claim is neither cloneable nor deserializable. `ApprovalReplyClaim::frame()`
exposes its privately retained sealed reply; the transport consumes it through
`record_claimed_approval_reply_written`. Bounded tombstones let a late
correlated full-write observation consume the original claim after invalidation,
without reviving the request or interrupting a later action. A prepared response
is not proof of authorization or delivery.

`inspect_approval_request` produces a nonserializable `ValidatedApprovalRequest`
without preparing a response. `validate_approval_request_current` checks its
private session identity and pending native lifecycle. `matches_reply` correlates
it with sealed reply metadata; equal public request data from another protocol
instance does not match. Immutable correlation may survive resolution, but live
validity does not.

The adapter also marks Accept once unsupported when either a command or file-change
request carries `grantRoot`, `environmentId`, `networkApprovalContext`,
`proposedExecpolicyAmendment` or `proposedNetworkPolicyAmendments`. Recognizing a
field name is not support for granting its permissions. Unknown forms remain
blocked; this change narrows positive replies and does not qualify a new provider
capability.

### Implemented transport integration

`OutboundFrame::approval_reply()` exposes sealed request/profile/choice metadata;
only the adapter constructs it. `NativeTransport::queue_control(&frame)` retains
the exact reply and opaque claim only after queue capacity is available. Busy
does not create a claim, so an unqueued frame can be retried unchanged. Foreign
session frames, stale callbacks and already-claimed replies cannot acquire
another submission owner.

Before every remaining approval chunk, the transport checks live request validity
and then invokes the caller's independent authority guard. Already-decoded
provider messages delay queueing or return `WaitingForObservations` at write time;
the caller polls before retrying. Polling never sends the queued response. A valid
protocol claim cannot bypass denied core authority.

Only complete, matching `InputWritten` receipts consume the retained claim.
`ChunkWrite::approval_reply()` and `FrameWritten.approval_reply` carry the original
request, profile and choice. The latter uses boxed, non-serializable metadata;
untrusted request details require redaction before storage or display. Native
resolution may precede the final receipt without reviving the callback. These
receipts have `ApprovalReply` operation, no startup input/profile digests and
cannot advance startup context Included. The durable service now supplies the
independent guard in synthetic assembled fixtures. The explicit managed opt-in
uses this same path; default submission retains stop-without-reply behavior.

## Implemented durable core service

`crates/orchestrator/src/tool_approvals.rs` supplies trusted Rust APIs and no IPC
commands. `ToolApprovalService` borrows the current `ManagedWorkerAdmission` and
`CoreSession`; its per-dispatch projection stores at most 64 requests. Each
record binds:

- Project/team, exact approved plan and assignment/parent generations.
- Core instance/generation, run/action/dispatch and runner instance.
- A digest of exact native session, turn, request, callback and item IDs; raw IDs remain in the live token.
- Exact request and item digests, including the original proposed changes.
- Profile ID/hash, launch digest, account generation and policy revision.
- Workspace identity/generation, exact decision/response and expiration deadline.
- Redacted command/cwd/reason or file changes needed for review.

`inspect` returns a nonserializable `LiveToolApproval`; retain it through uncertain
`observe` commits and all subsequent work. It holds the original sealed callback
and monotonic deadline. `observe` stores bounded redacted review data and exact
identity hashes. Reinspection cannot reset a stored deadline. Oversized review
details are omitted and positive approval stays unavailable for that record.
Restored JSON cannot reconstruct a live callback.

### Exact effects and qualified workspace capabilities

`record_qualified_policy` accepts a trusted, non-deserializable qualification
observation tied to the project, exact profile and current admission-policy
revision. The original maximum-64 exact command/cwd or file-effect digest ceiling
remains supported. Legacy policy serialization and command-receipt digests are
unchanged; old records deserialize without the new optional capability field.

`QualifiedToolPolicyObservation::observed_workspace_capabilities` adds a version-1
`QualifiedWorkspaceCapabilities` ceiling for newly proposed effects. It binds:

- The held managed workspace, physical root, volume/snapshot/capture identities
  and three enrollment/mount/repository revision guards.
- The exact registered execution profile, launch-qualified configuration,
  read/write access, current project policy, containment/runtime evidence and expiry.
- A concrete `PriorUserToolScope` with scope ID, revision, evidence reference and
  bounded command/file rules. The same scope revision cannot acquire a different
  meaning, and replacement cannot roll that current scope version backward.

This is a trusted qualification contract, not a new renderer enrollment API.
Evidence UUIDs and enum values do not manufacture prior consent or native
containment. **Production capability enrollment remains unavailable until real
native evidence and a trusted prior-user-scope workflow exist.** Scope cannot be
inferred from an assignment's prose, provider metadata or an inference budget.

Command capability covers opaque command text, with a configured maximum up to
32 KiB. It uses no shell-prefix, regex or argv parser as an authority boundary.
The independently qualified runtime must confine all actual tool effects,
subprocesses and host-service IPC to the profile's filesystem scope and fixed
runtime resources, protect repository metadata and credentials, contain redirects
and hardlinks, deny network access and deny permission escalation. A command's
cwd alone cannot prove any of those properties.

File capability covers a configured set of add/update/delete effects in the
exact managed workspace, capped at 32 files and 32 KiB of total diff text. The
core rejects traversal/outside paths, `.git` and `.codeswitch-` metadata, duplicate
relative target names, redirected paths, multi-link/nonregular files and unsupported kind
attributes, renames, mode changes or binary-patch forms. Existing path components
are checked with descriptor-relative `O_NOFOLLOW` opens. These checks classify
the current request; they do not provide containment against later races. Separate
qualification must establish redirect/hardlink confinement and that the native
file tool applies only the exact approved file list, kinds and content. Narrow
lexical path grants are deliberately not offered as a sandbox.

Every positive decision still binds the exact request/item/action and effect
digest, then pins the ceiling revision. Claim, queue and each remaining write
recheck the current ceiling and live managed authority. Missing, insufficient,
expired, revoked or mismatched scope/profile/workspace evidence blocks approval;
policy replacement after a decision blocks its response. Broader capability
coverage never converts Approve once into a standing tool grant.

`approve_once_available` derives a read-only UI hint from the retained live
request, current managed checks and actual ceiling. It issues no decision, claim
or write permit, and the User decision repeats all checks.

**Approve once is one user operation.** `decide` validates the live request and
current managed authority, then atomically persists its exact effect authorization,
choice, native-response intent, event and command receipt. It does not ask for a
separate grant followed by another approval. Identical repeated commands return
the original receipt; conflicting choices fail. A stored user decision cannot
expand its qualified profile or policy ceiling. **Deny** needs no positive effect
ceiling; **Stop** records invalidation and produces no native reply. The managed
owner performs cancellation for Stop.

The implemented typed desktop command carries dispatch/approval IDs, expected
revision, identity digest, choice and idempotency command ID. The trusted broker
assigns `Actor::User` and routes the intent to its retained live owner. The renderer
cannot supply an actor, command, native RPC, capability, profile or replacement
request body. Supervisor/model output
cannot approve a request.

Before committing a positive decision, validate both the exact live request and
current tool policy. In particular, `accept_once_supported` means the adapter
understands the response form; it does not establish that the requested command
or file change is authorized. Unsupported or out-of-scope effects stay blocked.

## State and observation contract

Request lifecycle and response delivery are separate fields/facts. They need not
arrive in a single linear order.

| State or fact | Meaning |
| --- | --- |
| Awaiting decision | Request durably recorded; no response authorized. |
| Decision committed | Exact user choice and response intent committed atomically. |
| Response claimed | One live owner holds a single-use submission claim for one exact reply. |
| Response queued | Bytes retained locally; no delivery claim. |
| Response written | Every matching child-input receipt for the exact reply was observed. |
| Native request resolved | Matching native resolution was observed, when supported. |
| Expired / invalidated / interrupted | Further response submission is prohibited. |
| Submission uncertain | A claimed or possibly written response requires reconciliation. |

`ApprovalResolved` does not identify which choice the provider applied and does
not prove tool success. Preserve resolution independently, including when it
precedes the final input receipt. Tool execution observations, code validation,
process quiescence and writer release remain separate responsibilities.

## Implemented submission APIs and managed wiring

The durable service implements the following contract. The opt-in managed owner
retains each live request, frame, claim and stable retry command through it:

1. Drain already-received lifecycle events and pending durable observations.
   Recheck the request, current authority and deadline.
2. `decide` atomically commits the exact user decision, effect authorization,
   response intent, event and original command receipt. Conflicting decisions fail; duplicate commands return their
   receipt without creating another response or permission.
3. `prepare_response` prepares one sealed typed reply. `claim_response` commits
   its exact wire digest and a single-use durable outbox claim before queueing or
   writing. This durable claim is separate
   from the adapter's local protocol claim. Retain the frame with its live owner;
   rebuilding it is not a retry strategy.
4. `queue_response` checks the committed claim, current authority, exact launch
   and inherited directory identity, then calls `queue_control` to acquire the
   local protocol claim. A `Busy` call queues nothing and creates no new claim; defer
   the same unqueued frame while earlier receipts or buffered observations drain.
   A provider may request approval before all startup-input receipts arrive.
5. `write_guard` validates, before each bounded write, sealed reply correlation, the committed
   choice/claim, live request state, deadline, current profile/policy and held
   workspace under the short dispatch guard. Release database connection locks
   before returning the write guard and release that guard before polling.
6. `record_written` records actual `FrameWritten` evidence against the response
   entry, checking exact metadata, binding, wire digest and full byte count.
   Approval writes must not advance startup-context Included or count as another
   model turn.
7. `record_resolved` records matching native resolution independently, including
   resolution before the final write receipt. Never infer successful tool
   execution from queueing, child-input writes or resolution.

A successful fresh claim commit returns an opaque `ToolResponseClaim`; duplicate
receipts return no claim. A commit error or lost acknowledgment never mints a
replacement capability by inspecting a receipt. Retain the exact frame and claim
for an unqueued Busy retry. Invalidation may mark a claimed response uncertain;
a later exact full-write receipt remains evidence without restoring validity.

The service checks stored projection revision/dispatch identity and current
admitted-attempt equality before granting authority. `recover_fenced_requests`
marks old callbacks interrupted and unconfirmed claims uncertain; it returns only
historical records. The startup recovery service now invokes this repair for old
tool-request journals before repairing historical worker delivery; it never
reconstructs a callback, response claim or send permission.

The service uses guarded commit variants while holding the dispatch gate; do not
recursively enter an ordinary Store mutation while it is held. Retain staged
records/events across persistence errors, exposing only committed public state.
Request cancellation on such errors as the current bridge does.

Only an explicit `InputBackpressure` refusal may retry its unchanged unsent byte
range. A returned control sequence, partial write or uncertain result is never
permission to resend. Generic at-least-once notification delivery is unsuitable
for native response execution.

## Opt-in managed waiting, denial and invalidation

`ManagedNativeTurn::submit_with_user_approvals` accepts a trusted, nonserializable
`UserApprovalOptions::bounded` value. `submit` remains unchanged. Opt-in enables
waiting and typed User decisions, never permission; missing ceilings still block
Approve once. `decide_tool` accepts exact approval ID, identity digest, revision,
choice and command ID from the trusted User route. `tool_approvals` returns core
review evidence; the implemented desktop registry projects bounded redacted UI
fields and derives `approveOnceAvailable` from the current policy check.

Before preparing or writing a response, the owner flushes retained observations,
performs a fresh bounded native poll, and drains that batch. Current local
authority is checked afterward under the short managed dispatch guard. Matching
native resolution/item/turn completion invalidates the reply before remaining
writes. Fresh polling cannot eliminate unobserved provider races; real native
stale-response behavior still requires qualification.

Supported requests may wait for a user decision while the bridge continues
bounded output polling, heartbeat service and authority checks. This is not a
claim that every provider activity is paused. Queue limits must remain explicit
and no larger than the adapter's existing 64-pending-approval bound; overflow
stops the action rather than silently dropping a request.

The implemented live service caps a deadline at 60 seconds, reduced by the trusted
owner's remaining-runtime value and current profile/acknowledgment expiry. It
checks both persisted wall-clock time and monotonic elapsed time. The independent
runner watchdog is unchanged. The opt-in bridge calls `validate_pending` after draining lifecycle observations
and cancels on timeout or lost authority; it never defaults to approval or extends
the original runtime. `RunnerClient::remaining_runtime` uses a conservative
launch-time deadline, excluding startup/finish grace; `NativeTransport` forwards
that bound instead of resetting a clock when the approval owner is created.

**Deny** submits a scoped native decline only while the exact callback and
current authority remain valid. **Stop task** cancels the runner. Revocation,
fencing, stale authority or unsupported forms also cancel rather than using a
stale response channel. Denying one request does not claim the whole task or all
its effects were prevented.

Observed request resolution, item/turn completion, changed request content or
cancellation invalidates pending replies. Check again before actual writes. If
bytes may already have been submitted, preserve uncertainty and stop; never
report that an effect was prevented. An unobserved provider race cannot be
turned into a success claim; exact native IDs must never authorize another item
or action.

## Restart and desktop ownership

After restart, pending decisions are interrupted and claimed responses are
uncertain. Neither is automatically replayed into a new native session. Restored
outbox records remain evidence for reconciliation. A later model turn requires
fresh admission and a new live callback before a new tool decision can apply.

Within the same live core, an unclaimed committed decision may proceed only if
its original request is still pending and current checks pass. A duplicate user
receipt cannot recreate a consumed claim. Expired deadlines are not reset.

The managed library owner now retains the mounted-workspace lifetime, each live
request, exact prepared frame and opaque response claim. An ephemeral service
borrows its admission fields for each operation. It retains pending request,
write and resolution observations across errors before publishing their native
journal summaries. `record_interrupted_request` can finish evidence-only request
bookkeeping after cancellation even if the initial observation commit failed;
it cannot revive a callback. Both tick and decision-poll persistence failures
request runtime stop. Exact historical decision receipts remain readable after
Stop without preparing another response.

The implemented `approval_desktop::ApprovalRegistry` holds bounded summaries and
typed User intent. Its scoped owner retains the managed turn, borrowed
workspace/session, live callbacks, frames and claims on one worker thread. Status
locks are released before database, workspace or native operations. The Tool
requests view cannot destroy the owner through navigation or reconstruct it from
JSON.

The fresh-workspace `WorkspaceExecutor` now retains the application-lock descriptor,
service/session/BlobStore owners and real mounted repository borrows through a
trusted `WorkspaceTask` closure. Its durable preparation journal pins the approved
assignment and team capture, records stable resource/child-operation identities
before effects, and refuses to advance past original lifecycle uncertainty. The
bounded closure queue accepts no renderer-supplied closure, profile or permit.
The implemented assignment producer and desktop broker queue one exact request
through it. The native worker bridge performs bounded fresh setup, retains the
exact frame for the implemented confirmation UI, and consumes it through the
approval owner. Independent qualification/scope enrollment and the combined
packaged native handoff remain pending.

`drive_with_cancellation` consumes the scoped owner's general stop signal even
when no tool request exists. It latches cancellation, skips unstarted decisions,
fences native writes and retains late observations/exact receipts through a bounded
drain. Stop never synthesizes an approval or a decline. A blocked synchronous call
must return before the next check; the control acknowledgment is not proof of
process/OS-service quiescence or authority to release a writer.

Workspace startup/status restore exposes historical/reconciliation metadata only.
Original lifecycle provenance and durable encrypted edited-tree evidence are now
available. A sealed read-only inspection handle can collect edited evidence after
the old executable handle ends, within the same mounted physical scope and with
writer/lifecycle exclusion. It cannot enter admission or become an executable
handle. A different boot or saved observation cannot reconstruct a live workspace,
repeat an effect, rebind a remount, detach, release uncertainty or activate an
edited repository. See [workspace lifecycle and recovery](workspace-recovery-plan.md).

The newer worker-request, retained-review and turn-confirmation journals still
need bounded restored history and startup reconciliation. The current desktop
registries preserve exact intents across navigation within the same process;
they do not restore native owners after restart. Existing worker delivery and
tool-request history recovery does not fill this journal-specific gap.

Typed Tauri commands expose current summaries, bounded read-only history and
exact User decisions. `userDecisionAvailable` identifies a live choice;
`approveOnceAvailable` is only a current-policy hint. Deny and Stop remain distinct.
The frontend retains unresolved exact requests/command IDs through navigation
and lost IPC responses, restores registry receipts, rejects stale revisions and
disables historical/expired/closed requests. `reconciliationRequired` distinguishes
an uncertain result whose owner is gone from a same-owner retry. No UI action
accepts a native RPC, effect body, policy ceiling or callback. See the
[desktop owner, command and retry contract](desktop-tool-approvals.md).

## Verified component evidence

- The provider session suite passes **26 tests**, including single preparation/
  claim, changed request/item/action details, foreign instances, invalidation,
  bounded tombstones, late receipt handling, nonconsuming sealed live inspection,
  and command/file grant-amendment exclusion.
- The durable service passes **16 integration tests** over real encrypted storage
  and explicitly synthetic managed/profile qualification. They cover missing or
  insufficient ceilings, one User transaction and duplicate receipts, conflicting
  concurrent decisions, Deny/Stop, policy/account/native invalidation, deadline
  reset prevention, uncertain claim acknowledgment, restart without replay and
  projection revision/dispatch/admission corruption. Actual-helper fixtures prove
  guarded approve/deny once, refusal of short full-write receipts, separate native
  resolution and post-queue policy replacement preventing any response/effect. The six new
  capability cases cover new opaque commands and file diffs under one exact User
  decision; required containment facts and read-only rejection; monotonic concrete
  prior scope; stale workspace enrollment; bounds, evidence, expiry and revocation;
  descriptor-relative unsafe-file rejection; and legacy policy/receipt compatibility.
- The transport suite passes **12 actual-pipe tests**. Its four new approval tests
  cover Busy before claiming, no response from polling, exact guarded accept/deny
  once, resolution/item/turn completion before writing, denied authority, foreign
  or abandoned claims, and native resolution before the held write receipt.
  Synthetic tool markers appear only on acceptance. Current typed approval
  replies fit in one chunk; tests do not invent oversized approval responses.
- The opt-in managed bridge passes **7 actual-helper/synthetic-child tests**:
  Approve once/Deny/Stop and duplicate receipts, missing ceilings, timeout and
  account revocation, initial request failures before/after commit, full-write
  acknowledgment loss without resending, early decision-poll persistence failure,
  and buffered native resolution/item/turn invalidation after a user decision.
  They preserve Unknown effects, the claimed attempt and separate startup delivery.
- The existing default managed approval-blocking regression also passes within
  the broader admission run. Default submission still records redacted details
  and stops without a response or tool marker.
- The scoped desktop registry/owner and typed frontend route have component
  fixtures for exact retries, cancellation/navigation, current-policy availability,
  history and owner-loss reconciliation. Their detailed contract and evidence are
  recorded in [desktop tool decisions](desktop-tool-approvals.md).
- The earlier assembled report records **473 Rust and 102 frontend tests**, with
  full-workspace Clippy clean; those totals predate the workspace-owner,
  lifecycle-provenance, durable-observation and general-cancellation increment.
  See [historical evidence](verification/tool-approval-workspace-integration-20260916.json).
  Scoped capability evidence is recorded in
  `/tmp/codeswitchos-tool-capability-tests-20260916.log` (16 approval-service and
  26 session tests; orchestrator/provider Clippy with all targets/features and
  warnings denied). Final source hashes, frontend totals and packaged evidence
  are recorded by the [implementation status](../Progress.md#current-completion-baseline). The
  subsequent [workspace owner integration report](verification/workspace-owner-integration-20260916.json)
  records **521 Rust and 114 frontend tests**. The later
  [native setup and inspection report](verification/native-setup-inspection-integration-20260916.json)
  records **534 Rust and 114 frontend tests**. Both are historical baselines before
  the producer/desktop-confirmation increment. Current totals and verification
  belong in [implementation status](../Progress.md#current-completion-baseline); no new total is
  asserted here.

These are component/assembled synthetic results, not native containment,
credential/billing or packaged-provider qualification.

## Remaining production acceptance and qualification limits

The core service, workspace capability model, desktop tool-decision owner/UI,
fresh mounted workspace owner/task queue, assignment producer, desktop worker
broker, exact-frame preview/confirmation UI, trusted Codex setup/submit/drive
bridge, general cancellation and tool-request startup interruption now exist.
Remaining work is independently qualified production scope/profile enrollment,
restored new-journal history/reconciliation, selected actual-provider
qualification, and the combined packaged native journey. Fresh setup and read-only same-scope inspection do not
provide edited-workspace executable rebind, remount adoption, detach or quiescence
release. The following contracts must remain true
through those layers before any live profile is enabled:

- Exact durable user decisions drive the tested approve/deny transport. The
  synthetic tool marker appears only after matching acceptance, and no decision
  produces a second model input.
- Duplicate/conflicting decisions yield at most one claimed response.
- Multiple bounded requests retain separate request/item identities.
- Resolution, completion, timeout or revocation between decision, queue and
  write prevents remaining submission and preserves uncertainty where needed.
- Busy/backpressure, lost receipts and commit failures preserve exact state
  without resending accepted or uncertain bytes.
- Restart does not replay any response or revive old request authority.
- Unsupported/Claude requests remain blocked; redacted details and fragment
  handling retain existing credential-screening behavior.

These fixtures must use synthetic children and qualification facts until the
selected actual provider profile is explicitly qualified. They do not establish
credential precedence, billing eligibility, native stale-response behavior,
tool containment, writable Claude support, managed-volume recovery or the complete
packaged application recovery journey. Live approval execution remains
unavailable until its relevant gates pass.

Related contracts: [managed native dispatch](native-dispatch-design.md),
[provider sessions](provider-session-design.md),
[execution admission](execution-admission.md),
[desktop tool decisions](desktop-tool-approvals.md),
[native worker setup](native-worker-setup.md),
[desktop workspace preparation](desktop-workspace-preparation.md),
[workspace lifecycle and recovery](workspace-recovery-plan.md),
[startup recovery](startup-recovery-design.md) and
[implementation plan](../Progress.md#delivery-phases).
