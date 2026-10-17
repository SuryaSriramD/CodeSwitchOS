# Atomic execution admission

`crates/orchestrator/src/admission.rs` connects durable plan approval, execution
actions, provider/account bindings, queued context and shared attempt limits.
It uses native protocol builders from `crates/providers/src/session/` and the
storage transaction/dispatch gate. These services make no model calls themselves.

## Trust and profile observations

The native broker supplies the current `CoreSession`, the user actor for settings
and acknowledgments, and qualification observations. These authority entry points
are Rust types, not renderer/provider-deserializable commands. A displayed account
label, a provider completion message, or a historical receipt cannot authorize
execution.

`NativeProfileObservation::observed` compares the sealed `SessionProfile` with
its recorded provider, version, configuration digest and profile digest. It
observes the canonical physical working directory and records its identity and
access mode. Supervisor profiles cannot request workspace-write access. The
observation's credential, billing and containment evidence must be established
by a trusted native qualifier; UUID references and configuration hashes do not
establish those facts. No desktop endpoint enrolls executable profiles today.

Each worker's profile directory must equal its current physical writer scope,
including ancestry and creation identity. A directory descriptor is held while
checking admission/submission. This detects observed replacement and path drift;
it does not establish encrypted APFS provenance, prevent a later path lookup
race, or enforce filesystem/network containment. Production dispatch still needs
the borrowed managed-volume/workspace handle and a suitably anchored runner.

## One attempt

1. Prepare a worker or supervisor model action and queue its exact context.
   `prepare_turn` checks the current plan/run/profile and returns correlation and
   input data. This output grants no execution rights.
2. A native session builder consumes `TurnIntent` and constructs a sealed
   `StartTurn` frame. The frame retains its exact bytes, input digest, profile and
   run/action/dispatch binding. Other frame kinds cannot masquerade as turns.
3. `admit` checks current core, role, plan, assignment/recipient, account, profile,
   policy, context and shared capacity. It commits the reservation, action dispatch
   intent, required acknowledgment consumption and events in one SQLCipher
   transaction, guarded by the referenced projections.
4. Only a new commit returns a private, non-cloneable `DispatchPermit`. Duplicate
   commands return their original receipt with no permit. Durable records contain
   the intent digest, never a deserializable permit or reusable runtime binding.
5. `submit_once` consumes the permit, acquires the database dispatch gate, then
   rechecks authority, exact bytes/profile/directory and current capacity. It
   commits `Claimed` before one short trusted transport callback while retaining
   that gate. Profile and acknowledgment deadlines are checked again after the
   durable commit and directory verification. A duplicate or expired claim cannot
   call the transport.
6. Transport submission is not provider acceptance, acknowledgment, validated
   output or reconciled effects. Those require separately correlated observations.
   Callback failure or coordinator loss leaves an uncertain claimed/dispatched
   attempt; restart cannot recreate its permit or automatically resend it.
7. Reconciliation frees active capacity only after the matching execution run is
   independently closed and its worker lease released, where applicable. Lifetime
   attempt counts are not refunded.

## Revocation and concurrency

All cooperating `Store` mutations use the same cross-process advisory dispatch
gate. A policy/account/plan/core change either commits before the final admission
checks or follows the short claimed submission. A previously submitted attempt
still requires the execution lifecycle's cancellation/reconciliation when its
authority is withdrawn; the gate itself does not stop a process.

The SQLite transaction ends before the callback, preserving the claim across a
crash. The callback must not wait for model output, open another store, or perform
a normal database mutation while holding the gate. It must use bounded transport
submission and return promptly. Reads on already-open store handles are allowed.

Each active worker slot records the team, assignment and worker identity. Another
run or physical directory cannot execute the same assignment or logical worker
until the earlier attempt is reconciled. Plan revision changes do not erase an
occupied slot. Supervisory run occupancy is enforced by the execution service.

Shared account usage follows provider plus account fingerprint, rather than a
replaceable connection UUID. Reconnecting the same observed account preserves its
unresolved and lifetime usage. Connection generation is still checked separately
for execution authority. Fingerprint stability across all real provider account
journeys remains part of native qualification.

## Spending semantics

Project/account active and lifetime attempt limits are scheduling controls, not
currency caps or provider quota measurements. Unknown charge exposure blocks
unattended inference. An individually directed turn needs a fresh acknowledgment
bound to its subject, project, profile, policy and exact serialized request; it is
consumed atomically with admission and checked for expiry again at submission.

Native descendants, other inference roles and full hierarchy budgets still need
their own integration through this admission path. No implicit API fallback or
unlimited follow-up authorization is introduced.

## Verification scope

`tests/admission.rs` uses real encrypted stores, plans, execution/context services
and sealed native-frame builders with explicitly synthetic qualification facts.
It covers supervisor and worker admission, exact input/scope, current revocation,
duplicate receipts/permits, shared capacities, reconnects, expiry and uncertain
submission. `admission_workspace.rs` tests actual directory identity changes.
Storage gate tests cover cooperating handles/processes and crash release.

See [implementation status](../Progress.md#current-completion-baseline) for the latest executed
checks. This service is a foundation for production transport, approval UI,
mounted-workspace enforcement and live profile qualification; it does not prove
the complete provider or parallel-agent journey.
