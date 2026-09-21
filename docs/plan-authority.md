# Durable team plans and approval authority

`crates/orchestrator/src/plans.rs` implements production team, supervisor, draft,
approval, and assignment records in SQLCipher. This service is separate from the
desktop coordination simulation. It makes no inference calls and does not grant
runtime execution eligibility.

## Trusted entry point

The native broker constructs `PlanCommand` and `PlanActor`; neither supports
`Deserialize`. Provider tool arguments, renderer JSON, and retrieved evidence
cannot supply their own authoritative actor. The broker must derive the actor
from an authenticated local user interaction or the admitted current supervisor
session. A supervisor may only propose a plan. Registering a team, approving a
plan, replacing its supervisor, changing its objective, and stopping it require
the user. No policy, budget, executable tool, or permission mutation is offered
by this API.

`PlanRegistry::execute(&CoreSession, &PlanCommand)` checks the committed core
instance/generation, current actor, command identity, and expected team revision.
The team commit guards the execution-authority revision inside the same SQLite
write transaction. A racing restart either follows an already committed plan
change or rejects the old core's commit. Old core tokens cannot fetch a receipt
as renewed authority.

## Team and plan lifecycle

1. `Register` creates an empty team with a nonempty user objective, project and
   conversation IDs, selected supervisor ID/provider, and generation 1. Empty
   means there are no assignments or invented approved plan. Initial planning
   binds objective revision 1 and draft revision 0.
2. `Propose` takes one or two assignments against the exact current team and
   draft revisions. One worker supports the initial implementation slice; two
   workers support the required parallel topology. The proposal records its
   broker-established user/supervisor actor and core provenance.
3. The registry screens known secret patterns, validates bounded metadata and a
   dependency DAG, calculates stable positive assignment generations, sorts
   assignment IDs/dependencies, and hashes the exact resulting draft. The hash
   includes project, conversation, team, supervisor identity/provider/generation,
   objective revision/text, draft revision, and full assignment metadata.
4. `Approve` requires the exact current draft revision and content hash from
   the user's reviewed draft. Approval cannot authorize a replacement draft.
   The approved-plan revision equals the draft revision; the projection revision
   is a separate concurrency counter. Worker assignment IDs remain unchanged.
5. Any new proposal revokes current approval and requires a fresh exact user
   approval. Changed assignment content increments that assignment's generation.
   Unchanged assignments retain their generations within consecutive drafts;
   the changed approved-plan revision still fences old plan bindings. Removing
   then reintroducing an assignment ID increments its generation. A bounded
   durable history prevents generation reuse across draft withdrawal/replacement.
6. Objective changes increment objective revision and withdraw the current draft
   and approval. Replacing a supervisor increments its generation, withdraws the
   draft and approval, and returns the team to empty planning. `Stop` increments
   supervisor generation, withdraws draft/approval, and prevents new admissions.
   A stopped team requires an explicit user supervisor replacement before
   planning resumes; replacement may retain the provider and logical supervisor
   ID while issuing a fresh generation.

Titles, scope, deliverables, and acceptance-check text remain **declared plan
metadata**. A scope string does not authorize a filesystem path. A check string
is not a command and cannot enter a shell; an execution broker must separately
resolve authorized checks from the versioned approved check catalog. Recorded
user approval is an observed authority change, not validation that any proposed
work passed its acceptance checks.

## Admission integration

- `validate_supervisor_binding(&SupervisorRunBindings)` checks team/project/
  conversation, supervisor ID/generation/provider, and the exact phase.
  Planning requires an empty/draft team and current objective/draft revisions.
  Review requires the current user-approved plan revision.
- `validate_worker_binding(project_id, conversation_id, &RunBindings)` requires
  current approved status, matching team/supervisor generation, approved-plan
  revision, assignment ID/generation, and worker provider. Worker identity is
  stored in the assignment; callers must derive the recipient from that record
  because `RunBindings` currently does not carry a worker actor ID.
- Each helper returns the current team `ProjectionGuard`. The admission commit
  must use that guard atomically with current execution, account, runtime
  qualification, policy, resources, approval and spending checks. A guard alone
  is not an admission decision.
- A historical `PlanReceipt` may contain a formerly approved snapshot. It is
  immutable bookkeeping, never a reusable permit. Duplicate calls return the
  original receipt without rewriting current state; current-supervisor actor
  checks still apply. Admission rereads current projections through the helpers.

Stopping or replacing a plan **does not kill a process** or reconcile workspaces.
The execution service/runner must enforce stop-all and fence future dispatch,
while retaining already observed effects. Supervisor crash recovery is a
separate execution lifecycle: independent previously admitted worker runs may
finish within their existing authority. This registry's helpers check *new*
admissions; they must not be substituted for that runtime recovery policy.

## Storage, redaction, and provenance

Each team uses `plans.team.v1.<uuid>` and atomic durable projection, event,
outbox, and command receipt commits. Historical receipts retain exact approved
content. Events contain IDs, revisions, hashes, assignment generations, actor/core
provenance, and explicit `simulation: false` / `executionEligible: false`; they do
not copy objective or assignment text. Current snapshots are validated against
stored draft hashes on read. Secret screening precedes hashing, so the user
reviews and approves the same screened content that is persisted. Screening is
limited to the storage service's known patterns and is not a guarantee that all
sensitive project text is detected.

Metadata is bounded: objective 16 KiB, title 512 bytes, each scope/deliverable/
check list 1–16 entries of at most 2 KiB, two workers, 256 historical assignment
IDs, and a 1 MiB projection. New teams are required once assignment history reaches
its bound. Generations and revisions must remain positive and within SQL storage
limits.

## Verification scope

`crates/orchestrator/tests/plans.rs` covers exact user approval, initial empty
planning, stable assignments and generation invalidation, removed/reintroduced
IDs, dependency cycles and aliases, supervisor self-approval/policy-like text,
current actor fences, stop/replacement, objective revision changes, admission
projection guards, persisted redaction, exact historical receipts, restart
fences, separate-connection duplicate races, simultaneous proposal/approval,
and a real concurrent core-restart race.

These are durable service tests. They do not qualify desktop user approval UX,
provider execution, native supervisor recovery, process stop-all, spending,
artifact validity, integration, or the full product acceptance gates.
