# Supervisor-led agent architecture

Version 0.2 · 16 September 2026 · Target architecture; partial foundations implemented, live supervisor integration pending

## Product scope correction · 18 September 2026

The supervisor is an **optional delegation role**, not the required entry point to CodeSwitchOS. The product is an agentic coding tool whose default journey lets a developer code directly through a connected official Claude Code or Codex runtime. A direct session needs no supervisor or worker-creation step.

The two-worker hierarchy and six role combinations below are illustrative collaboration scenarios from the earlier design. They are not fixed product limits or mandatory release gates. When delegation is useful, use a task-appropriate agent count within explicit resource and permission limits, while retaining the core's authority and context contracts. Both direct provider journeys precede collaboration qualification. The current implementation still needs a generalized session model and live execution verification; this scope correction does not make those capabilities available. See the [conversation UX](docs/conversation-ux.md) and [implementation plan](Progress.md#delivery-phases) for the corrected direction and delivery order.

## 1. Decision and scope

Each TeamSession has **one model-backed supervisor** that plans work, directs builders, and assembles their work context. The user remains above the supervisor. The existing Rust coordinator enforces permissions, spending, workspace ownership, durable state, and recovery.

The supervisor runs as Claude Code or Codex in its own provider session. It receives a restricted broker tool set with no shell, repository-write, unrestricted filesystem, or direct external-service capability. Model hierarchy does not confer security privileges: every tool call is independently authorized by the core.

The private beta supports two top-level builders with all three pairings: Claude+Codex, Claude+Claude, and Codex+Codex. Either supervisor provider must work with every pair: six base role combinations. A matching supervisor plus a same-provider pair means three sessions sharing one provider account. Supervisor inference and native children also count toward concurrency and spending limits.

Use native local provider execution and tested sandbox/permission controls. Separate app-managed repositories with independent Git metadata remain the builder workspace baseline. Linked worktrees require tested coordination of shared Git state. macOS VMs are not mandatory for this design.

This extends [the system architecture](SYSTEM_ARCHITECTURE.md) and [parallel work/context design](MULTI_AGENT_CONTEXT.md). Their event, artifact, integration, authentication, and continuity contracts still apply.

## 2. Hierarchy and authority

```mermaid
flowchart TB
    U[User: objective, plan approval, final diff approval]
    S[Supervisor: Claude Code or Codex session]
    C[Rust coordinator: policy, budgets, scheduling, durability]
    E[(Committed evidence and shared context)]
    A[Builder A: bounded assignment]
    B[Builder B: bounded assignment]
    AC[Optional native children of A]
    BC[Optional native children of B]
    I[Serial validation and integration runner]
    D[Combined diff and exact test evidence]
    U --> S
    U -->|Approvals and stop controls| C
    S <-->|Typed broker tools| C
    C <--> E
    C <-->|Authorized work and observed results| A
    C <-->|Authorized work and observed results| B
    A --> AC
    B --> BC
    AC -->|Results within assignment| A
    BC -->|Results within assignment| B
    C --> I
    I --> D
    D --> S
    D --> U
```

The arrows show task direction and evidence flow. Only the coordinator admits execution or transfers a writer lease. A supervisor instruction, worker message, or native team relationship cannot grant permission, approve spending, or adopt a diff.

## 3. Responsibilities

| Actor | Responsibility | Limit |
| --- | --- | --- |
| User | Set objective; approve initial plan, material scope changes, and final combined diff | May pause, redirect, replace the supervisor, or stop all work. |
| Supervisor model | Decompose tasks, choose bounded assignments, inspect evidence, route questions, detect gaps, request checks | Proposes readiness; cannot certify its own claims or bypass a gate. |
| Rust coordinator | Validate requests, enforce policy/budgets, schedule runs, own task/dependency state, persist events | Deterministic authority; does not invent product decisions. |
| Builders | Execute approved assignments, publish artifacts, report blockers and evidence | Write only within assigned resources under current authority. |
| Native children | Perform bounded delegated work for their parent assignment | Inherit its ceiling, denied scopes, budget accounting, and lifecycle. |
| Validation/integration runner | Materialize pinned artifacts, run authorized combined checks, prepare adoption | Separate execution scope; user approval gates final adoption. |

## 4. Plan and execution loop

1. The user supplies an objective and selects the supervisor/provider roster. Starting planning inference uses an explicitly authorized connection and spend policy.
2. The supervisor reads broker-supplied project facts and proposes a plan: assignments, scopes, dependencies, contracts, acceptance checks, and budget limits. Check execution uses project-approved check IDs; a newly suggested command remains proposal data until separately authorized.
3. The user approves that exact plan version. The core records the approval and creates bounded assignment authorizations.
4. The supervisor dispatches approved assignments through typed tools. The coordinator validates plan revision, dependency readiness, current capabilities, resources, and charge exposure before each admission.
5. Workers publish progress, questions, immutable artifacts, and command/test evidence. The core updates durable projections and recipient queues.
6. At meaningful boundaries, the supervisor receives a bounded delta, inspects referenced evidence, and issues follow-up instructions within the approved assignment envelopes.
7. The supervisor requests validation/integration for exact artifact versions. The core combines them in a separate workspace and records checks against the resulting tree.
8. The supervisor explains the combined result, remaining issues, and evidence. The user approves the exact combined diff; the core rechecks eligibility and destination state before adoption.

Routine clarification and reordered steps inside an approved assignment do not require a new plan approval. New scope, permissions, provider/auth mode, spending authority, or a materially changed dependency contract require the appropriate user decision. Final approval is not deployment or publication authorization.

## 5. Worked example: login feature

| Step | Supervisor action | Durable evidence or gate |
| --- | --- | --- |
| Plan | Propose backend endpoints for A and login UI for B; establish request/error contract v1 | User approves plan P1, assignment scopes, and checks. |
| Dispatch | Ask A to implement endpoints and B to build UI against contract v1 | Two independent workspace reservations and execution bindings. |
| Inspect | Read A's published endpoint artifact and B's UI/mock results | A mock remains a proposed contract implementation, not working authentication. |
| Redirect | Notice a response-field mismatch; ask the relevant builder for a bounded correction | Correction points to artifact hashes and failing contract evidence. |
| Refresh | Route the corrected version to its consumer and request materialization | Consumer receives the exact version at a safe boundary; stale checks are invalidated. |
| Validate | Request combined login success/failure checks in the integration workspace | Checks bind to the exact combined tree; individual passes are insufficient. |
| Present | Summarize behavior, diff, tests, and unresolved issues | User approves the final candidate before main-workspace adoption. |

If A changes a required contract after the candidate passed, the coordinator revokes candidate eligibility and blocks adoption. The supervisor cannot override that invalidation by saying the change is harmless.

## 6. Native provider adapter constraints

Use a CodeSwitchOS-owned supervisor session to direct separately managed top-level workers across either provider. Native delegation is an optional execution capability beneath a worker; it is not the cross-provider control plane.

- **Codex:** Use the pinned App Server protocol for sessions, turns, events, and supported approval/control surfaces. Expose broker tools through a tested MCP integration; dynamic App Server tools are experimental and require their own compatibility gate. Resolve documented support maturity before release. [Codex App Server](https://learn.chatgpt.com/docs/app-server)
- **Codex children:** Native subagents support parallel threads, follow-ups, and collected results; current docs describe inherited sandbox/permission settings and runtime overrides. Do not assume a custom read-only label overrides a writable parent or that a child gets a separate worktree. Verify effective behavior. [Codex subagents](https://learn.chatgpt.com/docs/agent-configuration/subagents)
- **Claude children:** Native subagents have separate context and configurable tools; worktree isolation is optional. Current named subagents can exchange messages when the relevant tool is available. Preserve native IDs, actual coverage, and parent lineage. [Claude subagents](https://code.claude.com/docs/en/sub-agents)
- **Claude teams:** Agent teams are experimental; current docs exclude teammate spawning in non-interactive `-p` and Agent SDK sessions. Do not assume native team APIs exist in the headless subscription connector. The coordinator still dispatches independent Claude worker sessions. [Claude agent teams](https://code.claude.com/docs/en/agent-teams)
- **Enforcement:** Native sandboxing, permission prompts, hooks, MCP tools, and child processes have different boundaries. Supervisor restrictions and every enabled worker surface require fixtures; the provider's name is not proof of coverage. Claude specifically scopes its OS sandbox to Bash subprocesses. [Claude sandboxing](https://code.claude.com/docs/en/sandboxing)

Pin provider/runtime/adapter versions, effective configuration, tool surface, event coverage, and enforcement evidence per run. If the supervisor's broker-only profile or a child's ceiling cannot be enforced, pause that capability; never silently launch an unrestricted equivalent.

## 7. Native children and the writer baton

Read-only native delegation is the default. Children may explore or review within the parent's approved scope while its writer works, with results labeled against their observed revision. Tests that write caches or artifacts require suitable write authority.

A writable child sharing a workspace requires an **exclusive writer baton**: stop the parent's mutation admission, drain/cancel and reconcile its active tool work, mint a fresh fenced generation bound to the child, and admit only the child as writer. Restore the parent under another fresh generation only after the child's mutators stop and results are reconciled. Revalidate authority at each transfer; stale tool requests and request-bound approvals cannot regain validity. A prompt asking the parent to wait is insufficient.

Enable writable native children only where the adapter can enforce and observe that lifecycle. A provider-created worktree does not automatically acquire a new workspace lease, resource budget, or top-level assignment. Native children cannot escape the parent's allowed scope or count as free/unlimited parallelism.

## 8. Durable context and delivery

Store facts, decisions, task revisions, artifact versions, blocked dependencies, and instruction/delivery records outside model context. The supervisor's context is a compiled view of those records, not the source of truth.

Each supervisor run gets the approved plan, roster, current task/dependency state, relevant evidence, unresolved questions, and changes since its prior committed cursor. Distinguish declared intent, observed action, and validated result; retrieve details by scoped evidence reference. Include observation time, workspace/artifact revision, and event-coverage gaps: partial native traces never imply complete knowledge of a child's work.

Coalesce ordinary progress. Wake the supervisor for completed work, blockers, important questions, critical invalidation, failed validation, or explicit user input. Heartbeats and per-token output do not trigger inference. Debounce duplicate triggers and bound automatic corrective rounds.

Track updates as published → queued → included/provider-accepted → acknowledged, per recipient and version. Acknowledgment means reported receipt, not comprehension. Updates arrive at tested input/tool boundaries; there is no instant shared-awareness guarantee or hidden-reasoning fanout.

Critical invalidation blocks new dependent work immediately and cancels/reconciles affected active scopes independently of model messaging. Late source evidence can invalidate readiness. Keep original run manifests immutable and append any supported in-flight deliveries as separate evidence.

## 9. Minimum state and interfaces

Reuse TeamSession, AgentAssignment, ExecutionRun, TaskDependency, ArtifactVersion, PeerUpdateDelivery, and IntegrationAttempt. Add:

| Record | Required information |
| --- | --- |
| TeamSupervisor | Team ID, provider session, supervisor generation, status, pinned profile, current context cursor |
| ApprovedPlan | Version/hash, assignments and scopes, dependency contracts, acceptance checks, policy/budget references, user approval |
| SupervisorDecision | Source run, evidence references, proposed action, target revision, validation/admission result |
| NativeDelegation | Parent assignment/run and generation, native child ID/generation, scope, effective permissions, usage, writer-baton state |

Broker interfaces: `team.snapshot`, `evidence.read`, `supervisor.proposePlan`, `supervisor.dispatch`, `supervisor.instruct`, `team.pause`, `validation.request`, and `integration.request`. Worker reports and questions use the existing progress/context interfaces. Instructions to a native descendant route through its owning worker with the same durable instruction ID. User-only interfaces approve plans, change policy, approve final adoption, or stop the team.

Mutating calls carry actor identity, supervisor generation, idempotency ID, and an expected state revision. Required bindings depend on the operation: initial plan proposals use the expected team/draft revision; dispatch and instructions require the approved-plan revision and target-assignment generation; validation/integration also pin their exact input/artifact hashes. Validate in the core, commit intent and outbox transactionally, then dispatch. Reject stale generations or plans. Never expose unrestricted SQL, filesystem paths, shell strings, arbitrary external messages, or approval-granting tools to the supervisor.

## 10. Failure, spending, and recovery

- Reserve team/provider budgets atomically before concurrent inference admission; include supervisor planning, updates, native children, summaries, reviews, retries, and integration assistance.
- Every inference obeys immutable auth/billing bindings and the strict charge gate. Unknown charge exposure blocks unattended inference; subscription limits never trigger automatic API fallback. An unobservable native-child spend path is not eligible for autonomous delegation.
- If the supervisor stops or hits a limit, fence its pending commands and preserve its approved plan, decisions, and inbox cursor. Healthy workers may finish already admitted bounded work; the core admits no new supervisor-directed work. Resume or replace through supported continuity with a new supervisor generation after reconciling its prior run, accepted-but-unknown dispatches, and queued commands.
- A worker failure preserves assignment identity, artifacts, inbox, and uncertain effects. Independent workers continue; dependent tasks block. Neither an absent completion event nor a repeated model instruction justifies replaying a possibly completed effect.
- User stop-all closes admission for supervisor, builders, children, validation, and integration. Stop/reconcile active scopes and preserve recoverable state. Storage failure also closes admission.
- Supervisor/worker messages cannot approve tools, lift denials, alter policy, or substitute for user consent. User corrections take precedence over generated claims; consequential conflicts remain visible until resolved.

## 11. Acceptance for the first release

- Qualify all six supervisor/provider-pair combinations, including three same-provider sessions on one account and every enabled native-delegation configuration; all active sessions share correctly accounted limits.
- Initial-plan approval precedes worker dispatch; routine in-scope instructions proceed; material scope changes require a new decision.
- The supervisor collects real artifacts/test evidence, detects the login-contract mismatch, and presents a reviewable combined result.
- Broker-only supervisor restrictions hold under malicious repository text, worker replies, native tools, hooks, and MCP configuration.
- Read-only children cannot write; writable children never overlap their parent's writer; unsupported native isolation stays unavailable.
- Duplicate instructions, stale generations, queued updates, and coordinator restarts do not duplicate assignments, side effects, or adoption.
- A required artifact invalidated after tests blocks final adoption; a changed destination requires revalidation despite prior user approval.
- Supervisor failure, worker limit, disk failure, uncertain effects, and stop-all preserve recoverable state without new unauthorized inference.
- Exact context/delivery versions, proposal-versus-evidence labels, provider provenance, total usage, and remaining uncertainties are inspectable.
