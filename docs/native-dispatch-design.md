# Managed native turn bridge

This increment connects the existing admission service, mounted workspace borrow,
native protocol state machine, private runner and durable context observations
for one worker action. The desktop still keeps provider execution unavailable.
The bridge does not establish live account/billing eligibility, containment,
supervisor tooling or reconciled code effects. A trusted opt-in managed path
uses the durable tool-decision service for supported approval replies; default
submission continues to stop without replying.

## Ownership

- `ManagedWorkspaceExecution` borrows the prepared repository and mounted volume.
  It checks exact Store identity, project/assignment/workspace binding, physical
  directory ancestry and current enrollment/mount/repository revisions.
- `ManagedWorkerAdmission` retains that borrow and bounded verification options.
  Its reservation and claim include all three workspace revision guards. The
  managed snapshot and observed launch configuration participate in the immutable
  attempt and native input bindings.
- `NativeTransport` attaches to a fresh `RunnerClient` before any observations
  can be consumed. It decodes stdout, keeps stderr separate, and maps native
  responses to the one prepared action. It cannot grant execution authority.
- `ManagedNativeTurn` consumes the wrapper, exact sealed frame and initialized
  transport. It verifies the inherited directory identity and full registered
  command/policy digest, admits and claims once, and owns the transport until stop.

`NativeProfileObservation::observed_launch` binds the explicit program path,
arguments, environment and runner policy to a trusted profile observation.
Legacy profiles without this binding cannot enter the managed native bridge.
Matching that digest is configuration correlation: qualifying the executable,
effective configuration, credential precedence and actual OS boundaries remains
the caller's separate prerequisite. There is no profile-enrollment IPC that can
turn a renderer-supplied hash into eligibility.

## Actual writes and delivery

`NativeTransport::poll()` drains bounded observations and services runner
liveness; it never sends a queued native frame. `write_next_chunk()` attempts at
most 16 KiB, holding the guard returned by its trusted caller for that short write.
The bridge revalidates the claimed attempt before every chunk and also checks
authority while awaiting output after all input is sent. The database dispatch
gate for a chunk is released before polling. Observation commits acquire their
own short gate; no database transaction or dispatch gate spans an output wait.

The distinct boundaries are:

1. Admission and exact dispatch intent commit atomically.
2. The single-use permit is claimed durably.
3. The exact sealed frame is queued locally.
4. Each chunk is accepted by the private helper channel.
5. `InputWritten` receipts establish the complete child-pipe write.
6. A matching native response establishes provider acceptance where supported.

Only step 5 for the admitted `StartTurn` advances context to Included. Handshake
and approval-response receipts cannot advance startup context. Provider acceptance may arrive before
the final helper receipt; it is retained independently and applied to context
after inclusion. An exact input echo stays explicit receipt evidence and does
not manufacture an exact-manifest acknowledgment or understanding.

A refused backpressure write sends zero bytes and retains its cursor. A returned
control sequence, partial write or uncertain outcome is never permission to
resend those bytes. Revocation cancels further writes and requests stop. Every
future model turn requires fresh admission; the present helper cannot change its
immutable action binding. Native session IDs are retained for later explicit,
supported resume under a new run, not automatic reconnection after a crash.

## Durable evidence and uncertainty

Each native observation commits its event and `NativeDispatchRecord` projection
with a current execution-generation guard. The record retains exact action,
input/launch digests, native identifiers, input receipts, provider status,
approval blocking, stop/fault state and terminal metadata. It exposes no method
to recreate a live dispatcher from persisted JSON.

The public record advances only after a commit is acknowledged or an exact retry
confirms it. An immutable pending candidate retains the next record, event kind,
payload and required context/Unknown follow-up while persistence is uncertain.
The dispatcher also retains one bounded batch of drained transport observations;
it finishes that batch before polling for more. A failed commit therefore leaves
the candidate and subsequent observations available to the same live handle.

An uncertain commit acknowledgment retries the same observation identity. Its
digest binds the event kind, redacted payload and candidate record. Reuse succeeds
only when both the durable command receipt and current projection match exactly,
under the current core generation. Different facts or a superseding writer are
rejected. This deduplicates journal writes; it never resubmits provider input or
creates an execution permit.

A tick that cannot durably process an observation immediately stops further
writes and requests transport cancellation, even when recording that stop must
wait for storage to recover. The internal stopping flag is distinct from the
public committed stop state. Retrying the live handle flushes pending facts and
the stop notice without restarting work. A stop request and an Unknown action
are not proof that the process has exited.

The existing context service owns Included/ProviderAccepted transitions. Their
commits remain separate from the native observation journal. The live handle
retains a pending context synchronization flag and retries from durable context
state before processing later observations. Exactly correlated late facts can
advance context after the action becomes Unknown when the original core and
held writer binding still match and explicit context recovery has not been
recorded. They preserve Unknown and recovery requirements; they cannot revive a
write guard, release the reservation or authorize another turn.

If the app fails between the journal and context commits, the journal retains
what was committed while the context projection may lag. A fresh core cannot
reuse the in-memory pending candidate or reconnect from the stored record.
`ContextDeliveryService::reconcile_native_history` now repairs historical
Included/ProviderAccepted facts through a separate core-only path. It never
reconnects, resends input, creates acknowledgment or restores execution authority.

`Store::load_command_evidence` reads one command's original projection and exact
event range in one database snapshot. Recovery traverses deterministic native
observation command IDs, at most 128 new revisions per call. A saved cursor is
bound to its exact reconciliation receipt/event; continuation revalidates the
boundary and cached source receipts with at most seven additional reads. A
missing command/event, changed manifest, inconsistent digest chain or changed
source binding fails without advancing that page. The latest projection flags
alone cannot supply evidence.

The service validates the original core/run/action/runner, claimed admission,
writer generation, immutable context and frame hashes. Full-write byte counts
match the admitted serialized frame, not just the context text. Acceptance can
precede the write observation but cannot advance Queued by itself. Its native ID
comes from the acceptance revision's receipt even if later events changed the
latest ID. Existing live delivery facts are checked and preserved. Each import
retains source provenance separately from the core performing reconciliation.
Current execution, admission and frozen journal revisions guard the commit.
Unknown outcomes, reconciliation-required leases, claimed attempts and existing
recovery markers remain intact. Recovery can itself survive another core restart.

### Startup scheduling and exact retries

`StartupRecoveryService` now schedules that worker-only historical repair.
`CoordinatorService::startup_recovery_status` and `advance_startup_recovery`
expose its metadata-only contract to the trusted desktop owner. Startup first
commits a new core generation, fencing old execution. The scheduler then
interrupts old worker tool requests before importing any startup context;
claimed replies remain uncertain and cannot acquire another sender.

The scheduler persists its own revision, core binding, scan phase, key cursor,
upper key bound and one pending source operation. Indexed prefix enumeration
reads keys only. Each step inspects/stages one record, applies its retained
operation or one history page of at most 128 new native observations, or changes
phase. The native importer retains its bounded checkpoint/source verification.
Existing execution/admission aggregate snapshots are still read by their services.

A source operation's exact command ID, revision and target commit before the
operation runs. If its commit succeeds before scheduler acknowledgment, the
retry obtains the original receipt rather than starting another page. If a
concurrent importer has already committed later pages, the scheduler verifies
the latest checkpoint before guarding and recording that progress. Duplicate
scheduler commands return current durable status without doing new work.
Competing owners cannot duplicate imported facts. A later core restarts bounded
metadata enumeration for newly eligible records while preserving each native
history cursor and original source provenance.

`validate_native_history_checkpoint` checks completed and continuing history
against its original context receipt and cached native sources; projection flags
cannot mark a corrupted history complete. Known invalid source/evidence becomes
a fixed-code issue, and scanning continues to later records. At most 32 issue
samples are exposed alongside the full unresolved count. Generic database, IO
or dispatch errors remain retryable, preserve the pending operation and are not
converted into a skipped record by inspecting an error string. `NeedsAttention`
is the terminal result of a completed pass with unresolved issues.

Desktop background ownership, typed status/retry commands and status UI are
written. The owner retains the current core/service and application lock,
performs no database work under its status/UI mutex, and retains the exact
pending command for explicit Retry after failure. Navigation does not stop it.
The packaged native recovery journey has not yet been verified. This path never
reconnects a provider, reconstructs a callback, validates effects, releases a
writer or changes `executionAvailable` from false. Native supervisor recovery
remains separate task G. See [context delivery](context-delivery-design.md#bounded-startup-recovery-owner).

The focused recovery command passes **17 tests**: eight scheduler regressions
and nine existing native recovery regressions. A separate storage key-enumeration
test also passes, and scoped orchestrator/storage library and admission Clippy
passes with warnings denied. Tests include actual-helper interruptions,
synthetic receipt histories, exact nested retries, competing Stores, restart
mid-history, missing/corrupt evidence and acceptance-before-write ordering.
They perform no provider inference and are not a new assembled verification total.

Provider completion does not validate repository contents. On observed process
termination, transport fault or a persisted stop request, the bridge schedules
the action to become Unknown after processing pending observations and context
updates. A fatal helper/result-channel loss can supply a fault without a terminal
observation; this also marks Unknown without inventing terminal metadata. The
transport retains the original runner failure even after cancellation has fenced
input, so later empty polls cannot hide the reason a terminal is unavailable. The
writer/reservation remains held until independent process and workspace
reconciliation. A core-generation change fences the old bridge; it can request
cancellation but cannot persist new observations or revive an old permit.

Default managed submission stops on a native approval request and retains its
redacted request identity and details. Explicit `submit_with_user_approvals`
uses the component-tested durable decision/outbox and bounded waiting path for
supported Codex forms. Trusted desktop approval ownership/controls, broader
qualified capability ceilings and actual-provider qualification remain B2.2.
No request is accepted automatically to make a test or task finish.

The lower-level transport now retains one exact approval frame and opaque
protocol claim after queue capacity becomes available. It validates the live
request before each remaining write and then invokes the independent caller
authority guard. Buffered native messages must be polled before an approval
write proceeds. Complete correlated input receipts consume the claim even when
native resolution arrived first; `FrameWritten.approval_reply` retains its exact
request/profile/choice separately from startup input metadata. This is tested
with synthetic children and used by the explicit managed opt-in. Durable User
decisions, response outbox and bounded waiting are implemented; the remaining
application and qualification work is described in [B2.2](approval-response-design.md).

Complete normalized messages are screened before persistence. Text deltas,
input replays and stderr fragments record byte counts without retaining their
content, because a secret may span fragment boundaries. Terminal raw capture is
excluded from durable records. This uses the existing known-pattern screen and
does not complete the full credential-leak qualification gate or raw diagnostic
export pipeline.

## Qualification still required

The assembled fixtures use real encrypted stores, independent repositories,
the actual private helper and a synthetic native child. Mount and provider
qualification facts in those tests are explicit fixtures; no model inference,
provider login or credential-cache access is part of them.

Remaining product work includes admitted transport initialization, live profile
qualification, the supervisor dispatch/recovery path, desktop native approval
controls and broader tool ceilings, packaged journal/context recovery,
encrypted-workspace controls, edited-tree reconciliation and deterministic
code/check outcomes. The descriptor launch
closes cwd redirection; it does not establish filesystem/network containment,
escaped-descendant cleanup or watchdog-death guarantees.
