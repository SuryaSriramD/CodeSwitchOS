# Durable execution authority increment

The Rust core now has persistent worker writer reservations, supervisor runs
without project writers, and shared action bookkeeping rules.
**Native execution remains unavailable.** A reservation, prepared action, or
successful bookkeeping receipt is not a native execution permit. This increment
performs no inference, starts no runner, and changes no workspace files.

## API and trust boundary

`execution::ExecutionAuthority` borrows the existing encrypted `Store`. Its
`begin_core` operation returns a private-field `CoreSession` only after a durable
commit. Each startup advances the core generation. Call it once per actual core
lifecycle, not whenever opening another Store handle.

The native desktop now calls this once after acquiring its application lock and opening encrypted storage, and retains the returned core session for that application lifecycle. Reading snapshots or retrying an already running service does not start another generation. Startup bookkeeping does not resume a native process; the dispatcher/runner integration is still pending.

The service, command, session, and observation inputs have no desktop IPC entry
point. Commands and proofs deliberately do not implement `Deserialize`; there
is no renderer-supplied actor field. Only trusted Rust broker/runner code may
construct observations. A runtime's JSON or a model's assertion must first be
correlated and verified by that code. Rust visibility is an API boundary, not
protection against arbitrary native code already running inside the core.

The new module is exported from `crates/orchestrator/src/lib.rs`; no dependency
or database-schema migration is required. Existing `authority.rs` primitives
remain separate and do not become durable merely by constructing them.

## Atomic records

All managed projects using the application database share one
`execution.authority.v1` projection. Its expected-revision compare-and-swap
serializes competing Store handles. Each successful mutation commits the
projection, immutable event, notification outbox, and command receipt in one
existing `Store.commit` transaction.

- Core instance and monotonically increasing core generation.
- Global monotonically increasing writer generation; released records remain.
- Immutable run bindings: assignment/generation, connection/account fingerprint,
  provider/runtime/configuration digest, policy revision, runner instance, and
  optional supervisor team/generation/approved-plan revision.
- Writer scope, physical identity and held/reconciliation-required/released state.
- Prepared, dispatched, unknown and terminal action records with exact dispatch
  identity and observed-result evidence references.
- Typed runner-stop and workspace-reconciliation evidence for release.

Command receipts bind the original complete request digest. Identical retries
return the original snapshot with `duplicate: true` and produce no new events.
Reusing an ID with changed bindings or input is rejected. A receipt must never
cause an external action to be sent again. Historical receipts also pass the
current core-session fence; replaying an old startup cannot reactivate its token.

## Physical writer scope

A scope records its canonical path plus device, inode and creation timestamp,
including ancestor identities. Reservations reject equal roots, ancestor/child
overlap and observed aliases across all active runs in the shared database.
Separate independent directories can hold separate writer reservations.

The service verifies held identities before new reservations and before a
writer prepares or dispatches work. Renaming, replacing or losing a held root
fails closed; a new directory at the old path cannot inherit its authority.
Release evidence must match the recorded scope and its current observation.

These checks do not sandbox processes, close filesystem races against hostile
external actors, or discover shared Git objects/cache/port resources. The future
native runner must hold/revalidate directory handles, enforce access boundaries
and reserve additional shared resources. APFS remount/device-identity changes
or moved roots require a separately verified rebind/recovery flow; this increment
does not silently rewrite identities or release those records.

## Supervisor runs without project writers

`RegisterSupervisor` creates a `SupervisorExecutionRun` in the same authority
projection. It never observes a repository path, reserves a writer, or increments
the worker writer generation. Its immutable binding contains the project,
conversation, team, supervisor identity/generation, account/runtime/configuration,
policy revision and runner identity, plus one explicit phase:

- `Planning { objective_revision, draft_revision }`: objective revision must be
  positive; draft zero represents an initial proposal. No approved plan or worker
  assignment is required or synthesized.
- `Review { approved_plan_revision }`: the approved-plan revision must be positive.

These bindings still record provenance, not current account/plan/permission or
spending eligibility. The production plan registry and atomic dispatch admission
remain separate required work. A private runner scope identifies the supervisor
run generation; it is not proof of a restricted runtime or a sandbox.

`PrepareSupervisorAction` accepts only `ModelAttempt`. Generic project tool
actions are rejected; later coordination tools must enter their scoped broker.
Worker and supervisor attempts share preparation/result rules and a global
dispatch-ID namespace, while their targets and proof types stay distinct.
Neither a worker target nor a coincidentally equal generation can address a
supervisor action. Each run contains at most one model attempt.

Only one unclosed supervisor attempt may exist for a team, including across
supervisor-generation changes. Independent teams and worker writers remain
available. Registered team project/conversation lineage cannot change; an older
supervisor generation cannot be reinstated. After restart, active supervisors
become `ReconciliationRequired`, dispatched actions become `Unknown`, and old
tokens cannot dispatch, even when the action was still only prepared.

`RecordSupervisorResult` and `ReconcileSupervisor` require current-core,
exact-run observations. Closing additionally requires runner/descendant stop
and reconciliation of broker effects, with all actions terminal. A supervisor
can have pending effects without ever owning a checkout; exit alone is not
closure. Closed runs remain immutable history. Their next attempt receives a
new supervisor-run generation and does not consume a writer generation.

The projection adds default-empty `supervisorRuns` and default-zero
`lastSupervisorRunGeneration`. Empty additions are omitted when serialized, so
legacy worker snapshots and original command receipt bytes remain stable.
Missing fields never promote a worker record into supervisor authority. Native
desktop startup already fences both kinds through the existing `begin_core` call.

## Action and recovery sequence

1. Commit the writer reservation and immutable run provenance.
2. Commit `PrepareAction`. One run can contain one submitted model attempt and
   its separately identified tool actions; another model attempt uses a new run.
3. Commit `MarkDispatched` with a unique dispatch ID **before** sending anything
   externally. This state means sending may have happened, not observed success.
4. Record a matching typed runner observation as succeeded, failed, or observed
   not executed. Provider completion is still distinct from product validation.
5. Release only after every action has a terminal observed result and matching
   runner-descendant-stop plus workspace-reconciliation evidence exists.

Restart marks every held lease reconciliation-required and every dispatched
action unknown. Prepared actions remain recorded and cannot resume dispatch
under the new core. Old core tokens are fenced. Timeouts, process exit alone,
lease expiry, missing messages and database reopen never release a writer.

Unknown actions cannot transition back to prepared/dispatched. A trusted
reconciler can resolve an exact action using observed evidence; it must not infer
nonexecution from silence. Even resolved actions do not reactivate an old lease.
After reconciliation and release, a new run gets a higher writer generation.

## Verification and remaining gates

`crates/orchestrator/tests/execution.rs` exercises encrypted database reopen,
separate-Store concurrency, duplicate-command races, old startup/session fences,
immutable provenance, alias/ancestor overlap, root replacement, generation and
proof mismatch, unknown dispatch and prepared-action recovery.

`tests/supervisor_execution.rs` adds 11 SQLCipher-backed tests for empty-draft
planning, worker independence, invalid phases, scope/proof denial, one supervisor
per team, lineage, actual database reopen, concurrent registration/dispatch,
cross-role dispatch uniqueness and legacy JSON/receipt compatibility. Synthetic
proof constructors in tests do not establish native containment.

The opt-in supervisor duplex fixture connects registration, queued planning
context, actual fixed-process stdin/stdout streaming and coordinator-SIGKILL
recovery with zero project writers. See [dispatch fixtures](dispatch-fixture-design.md).

This is not the full native/core crash qualification. No test claims hostile
process containment or live provider correctness. Remaining work includes:

- Qualified native runner/watchdog, directory handles and complete cancellation.
- Atomic current account/plan/policy admission with reservations and budget
  consumption; these stored bindings alone do not prove current eligibility.
- Full budget engine, credential-precedence and unknown-charge restrictions.
- Verified evidence ingestion: proof IDs here reference trusted observations;
  this increment cannot independently establish their underlying native facts.
- Dispatcher reconciliation and durable event delivery, cross-resource
  authority, remount recovery, retention and bounded projection compaction.

Every real inference/command path must remain disabled until its required gates
are integrated. No user-approved plan or supervisor tool can bypass them.
