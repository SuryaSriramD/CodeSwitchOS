# Parallel agents with shared work context

Version 0.2 · 15 September 2026 · Supervisor-led feature architecture

## Product scope correction · 18 September 2026

This document describes **optional collaboration** within an agentic coding tool. Developers can code directly through a connected official Claude Code or Codex runtime without creating a supervisor or worker team. Relevant project context supports those direct sessions as well as delegated work.

The supervisor/two-worker topology and pair-specific beta statements below record an earlier illustrative design. Fixed counts are neither product limits nor release gates. Collaboration should use a task-appropriate bounded number of agents, after the direct coding journey is implemented and qualified for both providers. Generalizing the current fixed-team implementation and proving live native execution remain work. The [conversation UX](docs/conversation-ux.md) and [implementation plan](IMPLEMENTATION_PLAN.md) carry the corrected product scope; the context delivery and authority contracts below remain useful for optional collaboration.

## 1. Selected product direction

The user selected **several agents building simultaneously in separate workspaces**, with a superior agent directing the workers and collecting their work context. The initial design uses one model-backed supervisor per TeamSession, accountable to the user. Each worker should have useful, current context about the others' tasks, decisions, blockers, and results.

This extends [System architecture v0.3](SYSTEM_ARCHITECTURE.md). The private beta includes two top-level builders and one supervisor, supporting Claude + Codex, Claude + Claude, and Codex + Codex after pair-specific qualification. Follow native local runtime and sandbox behavior; macOS VMs are not a baseline dependency. See [SUPERVISOR_ARCHITECTURE.md](SUPERVISOR_ARCHITECTURE.md) for the hierarchy and [IMPLEMENTATION_PLAN.md](IMPLEMENTATION_PLAN.md) for delivery order. Unrestricted agent self-spawning remains outside scope.

The operating rule becomes **multiple builders per project, one managed writer per physical workspace, and one integrator for the shared result**.

## 2. User experience

A developer starts a team session with a shared objective and chooses a supervisor provider. The supervisor proposes two bounded assignments, dependencies, acceptance checks, and worker providers. The user confirms that plan before builder execution. The supervisor directs work within those approved assignments and presents combined results for user review; it cannot expand scope or spending authority through its own messages.

Example: build sign-in functionality.

| Participant | Assignment | Shared context it needs |
| --- | --- | --- |
| Agent A, Claude Code | Implement authentication endpoints | Frontend field/error requirements, agreed API contract, dependency changes |
| Agent B, Codex | Implement sign-in screens | Current API contract version, backend readiness, error cases, published test fixtures |

Both can work at once after agreeing on an initial interface. B can build against the contract while A implements it. The UI distinguishes a mock or proposed contract from a validated implementation.

The team view shows the supervisor's current plan, decisions, context freshness, and child assignments. Each worker shows its task, provider, workspace, intended scope, last observed action, blockers, published artifacts, and last activity time. Native subagents appear under their parent worker when observable; partial capture is labeled. The view also shows which critical updates each participant has received. A process heartbeat indicates liveness, not productive progress.

The user can pause one participant or the entire session, change assignments, inspect the shared context, request integration, and review the combined diff. Stopping all work also stops queued launches and an active integration attempt.

## 3. Architecture

```mermaid
flowchart TB
    User[Developer and shared objective] --> Supervisor[Supervisor agent]
    Supervisor <-->|Scoped commands and evidence| Coordinator[Rust team coordinator]
    Coordinator <--> Board[(Shared task and activity store)]
    Board --> Router[Context router and participant inboxes]
    Router --> A[Agent A]
    Router --> B[Agent B]
    Coordinator --> A
    Coordinator --> B
    A --> WA[(Workspace A)]
    B --> WB[(Workspace B)]
    A -->|Progress and published artifacts| Board
    B -->|Progress and published artifacts| Board
    Board -->|Bounded context and evidence| Supervisor
    A --> SA[Native subagents when supported]
    B --> SB[Native subagents when supported]
    Board --> Integrator[Integration queue and runner]
    Integrator --> WI[(Integration workspace)]
    WI --> Review[Combined tests and reviewable diff]
```

The supervisor is a Claude Code or Codex model session with a restricted coordination role. It plans, gives instructions, reads work evidence, resolves task-level questions, and requests validation or integration. It has no direct repository-write, shell, credential, policy-edit, or approval capability.

The Rust team coordinator schedules authorized operations, maintains task dependencies, routes updates, and controls integration. It validates every supervisor command against the approved plan, current revision, workspace ownership, permissions, and spending policy. This separates model judgment from execution authority. Supervisor instructions retain their origin and never masquerade as a new user permission grant.

Reuse the existing event store, context compiler, workspace authority, permission/spend brokers, provider adapters, and supervised runners. Add:

| Module | Responsibility |
| --- | --- |
| Supervisor agent | Proposed plan, approved task direction, context synthesis, blocker triage, validation requests and user-facing progress |
| Team coordinator | Participant roster, bounded assignments, dependency readiness, lifecycle and recovery |
| Shared activity projection | Current task state, observed actions, declared intent, blockers, decisions and artifact versions |
| Context router | Recipient filtering, redaction, summaries, durable inboxes and delivery evidence |
| Workspace provisioner | Consistent starting snapshots and independent workspace resources |
| Artifact registry | Immutable patches/contracts/results with producer and validation provenance |
| Integration coordinator | Serial combination, conflict handling, combined checks and main-workspace adoption |

Application services are local modules; supervisor and worker model sessions run through the provider adapters. Workers communicate through typed coordinator operations rather than directly changing each other's runtime or workspace.

### Native delegation

Keep provider-native subagent behavior behind the adapters. Top-level workers report to the CodeSwitchOS supervisor; a native subagent reports through its owning worker. The supervisor can address a descendant through that parent using a durable instruction ID, preserving one instruction chain. Each descendant keeps its own conversation context and contributes observable results to the shared activity store.

Native delegation is enabled only when the adapter can enforce its tool, concurrency, budget, and cancellation limits. Begin with bounded read-only subagents. A child that writes in the parent's workspace needs exclusive writer ownership while the parent is quiescent; an instruction to avoid conflicting edits is insufficient. If that transfer cannot be enforced, use a separately scheduled top-level assignment. Never assume native subagent creation also creates an independent worktree.

Claude's interactive agent-team feature is not the cross-provider control layer: current documentation says non-interactive `-p`/Agent SDK sessions do not spawn teammates. Use supported structured worker sessions and native subagents where proven. Codex's subagent controls likewise do not replace app-owned cross-provider state. [Claude agent teams](https://code.claude.com/docs/en/agent-teams#enable-agent-teams), [Codex subagents](https://learn.chatgpt.com/docs/agent-configuration/subagents)

## 4. What agents share

Each participant receives a compact team snapshot plus relevant changes since its last context package:

- Shared objective, current constraints, and its own assignment.
- A short roster of other assignments, status, intended scope, and freshness.
- Relevant decisions, interface versions, blockers, and dependency changes.
- Published artifact references: producer, base revision, content hash, validation state, and availability.
- Explicit unresolved questions or requests addressed to it.

Detailed histories and artifacts are retrieved on demand within the team scope. Avoid broadcasting every token, tool output, or complete transcript to every worker. Ordinary status can be coalesced; critical dependency changes must remain visible and retained.

The supervisor receives a bounded snapshot of all its assignments, the last observed event watermark, pending questions, and referenced results. Work evidence is stored durably before any model summarizes it. Model synthesis runs at planning, blocker, dependency-change, and completion boundaries, subject to spending admission; ordinary progress collection does not require another model call. Workers receive the subset relevant to their assignment. The supervisor's context window is never the sole project memory.

Distinguish three types of evidence:

| Type | Example | Meaning |
| --- | --- | --- |
| Declared intent | A says it is implementing token refresh | A statement about planned/current work, not proof of completion |
| Observed action | A's runner reports a test command and exit status | Evidence tied to an actual execution and workspace revision |
| Validated result | Checks passed for artifact hash H against base B | Evidence for that exact artifact/configuration, not future revisions |

Share observable work context and explicit explanations. Hidden reasoning and internal provider state are not transferred.

## 5. Live awareness and delivery semantics

The activity board updates from committed events. A running agent becomes aware of an update only when the runtime receives it through a supported input boundary or the agent retrieves it.

```text
Published → Routed/queued → Included or provider-accepted → Acknowledged
```

Keep these separate. A UI notification does not mean the model received it; an acknowledgment records the participant's stated receipt, not proof of comprehension. Track recipient-specific delivery IDs and exact artifact/contract versions.

**Initial design:** Insert a bounded peer-context snapshot at the start of each model turn, preserving the existing immutable ExecutionRun binding. Offer a scoped context-refresh tool where the provider supports it; record its result as evidence received during that run. Use bounded work segments so long-running tasks have meaningful refresh opportunities.

Codex documents in-flight `turn/steer` with an expected turn ID. Claude documents structured stream input. These are different contracts; neither establishes universal instantaneous delivery. In-flight update delivery stays version-tested and must have an append-only delivery record rather than rewriting the run's original manifest. [Codex App Server](https://learn.chatgpt.com/docs/app-server), [Claude CLI reference](https://code.claude.com/docs/en/cli-reference)

For a critical invalidation, block new dependent work and request cancellation/reconciliation of affected active work. If a runtime cannot stop safely, quarantine its output from integration. Do not depend on a peer message alone to enforce a stop.

A dependency change can make a participant's view stale immediately. Display that state until its pinned inputs are refreshed and any necessary revalidation completes. No fixed guarantee of instant mutual knowledge is claimed.

## 6. Workspace isolation

**Recommended first implementation:** Provision separate app-managed Git repositories with independent metadata and writable object storage. Avoid shared alternates or hard-linked writable state. All start from the same recorded baseline. If selected uncommitted work is included, capture and validate an explicit snapshot of those files first; never silently omit dirty state.

Run official providers locally under tested native permission and sandbox controls, retaining the host's macOS build toolchain where authorized. Prove required boundaries before managed writes. Stronger execution isolation remains a fallback if native controls fail qualification; it is not required by the supervisor or shared-context design.

Linked Git worktrees have separate working directories but share refs and configuration. The existing architecture conservatively serializes writers sharing Git metadata. Independent repositories enable parallel writes while preserving that rule; linked worktrees can follow after a proven shared-Git coordination design. [Git worktree documentation](https://git-scm.com/docs/git-worktree#_refs)

Each worker gets access to its own workspace and approved dependencies. Sibling workspaces, the integration workspace, app metadata, and the user's original checkout are outside its write authority. It reads another worker's published artifacts through the broker, not by following an arbitrary peer-provided path.

Separate directories do not isolate processes, network access, credentials, shared caches, databases, or development-server ports. Reserve actual mutable resources, isolate test data and writable caches where needed, and retain tested runtime/OS containment. Keep the existing permission ceilings and scoped denials.

Provider account concurrency must be tested separately. Multiple worker sessions may use the same connected account only where supported; their usage shares that account's allowance. A roster entry does not create a new quota or entitlement.

## 7. Dependencies and published results

Tasks form an explicit dependency graph. Reject cycles or surface them as blocked work requiring a changed plan. Assigning a task uses an atomic task revision so two participants cannot silently become its owner.

Artifacts progress through **proposed → produced → validated → integrated**, with explicit superseded/rejected states. Readiness is determined by the consuming task's contract: some work can begin against an agreed schema, while integration tests require the corresponding implementation.

An artifact manifest contains:

```text
artifact_id, version, producer_assignment, producer_run
kind, base_revision, content_hash, approved_content_reference
contract_versions, dependency_artifact_versions
validation_evidence, state, supersedes
```

An agent finishing its turn does not make a dependency ready. Verify the required files, patches, or checks against the manifest. Sharing a message about code does not copy that code into another workspace.

When B consumes A's result, the coordinator materializes the exact authorized artifact version in B's workspace at a safe boundary, under its workspace lease. Record the resulting tree and dependency binding. This operation can involve conflicts; it is not an invisible synchronization step.

A new optional version creates an update-available event without silently replacing a pinned dependency. If a required contract changes, a selected dependency changes, or an input is withdrawn/invalidated, mark affected consumers stale and invalidate the associated compatibility/test evidence. Preserve old versions and invalidation reasons for audit and recovery; revalidate against the selected valid inputs.

## 8. Integration

Workers publish their changes; one integration attempt combines a selected set in a separate integration workspace.

1. Freeze a manifest of exact artifact versions and a target baseline.
2. Reserve the integration workspace and required shared resources.
3. Combine changes in dependency order. Record conflicts rather than claiming that disjoint files imply semantic compatibility.
4. Run combined build, contract, and relevant end-to-end checks against the exact resulting tree.
5. Present the combined diff, evidence, unresolved issues, and artifact provenance.
6. After the user approves that exact combined diff, apply the candidate delta as uncommitted changes under an exclusive workspace lease. Check an atomic integration-eligibility revision covering required artifacts, critical invalidations, exact test evidence, approval, and current policy; recheck the destination revision/dirty state before dispatch. Changed eligibility or destination state requires reconciliation/revalidation. Record adoption intent and outcome; reconcile a crash between them rather than assuming that a database transaction makes filesystem writes atomic. The supervisor can request integration but cannot supply the user's adoption approval.

Workers may continue on later tasks while a frozen candidate is being integrated. Ordinary newer results are queued for another attempt, not silently added to the tested candidate. Withdrawal or critical invalidation of a required input revokes current candidate eligibility and blocks adoption, even after tests passed. Serialize these eligibility changes with adoption admission; an invalidation during adoption closes admission and triggers cancellation/reconciliation where possible, with any completed effect handled explicitly. Applying the same completed integration twice is prevented by its durable ID and destination record.

Repository integration is not permission to deploy, publish, or run destructive migrations. External actions retain their own authorization and uncertain-effect recovery rules.

## 9. State and interfaces

Add these entities to the existing event-driven model:

| Entity | Key information |
| --- | --- |
| TeamSession | Project, shared objective, supervisor binding/generation, approved plan revision, roster, policy, status, team event sequence |
| SupervisorDecision | Evidence watermark, plan revision, targeted instruction, status, causal links and idempotency ID |
| NativeDelegation | Native child identity, owning assignment, immediate parent, inherited scope and observation coverage |
| AgentAssignment | Stable participant/task identity, selected conversation, provider, workspace, generation, status |
| WorkspaceInstance | Baseline snapshot, physical resources, owner assignment, current tree |
| TaskDependency | Producer/consumer tasks, required artifact/contract version, readiness |
| PeerUpdateDelivery | Source event, recipient, delivery ID, included run, receipt/ack evidence |
| ArtifactVersion | Immutable output and validation manifest |
| IntegrationAttempt | Pinned inputs, base/candidate tree, checks, eligibility revision, destination state, outcome |

Conversation sequences remain unchanged. A team event sequence orders committed coordination events and carries source/causal references; it does not imply that every participant has received every event or that concurrent work happened in that order.

Write coordination changes and their recipient outbox entries in one transaction. Deliver with stable IDs and recipient-specific acknowledgments; duplicate or reordered transport must not duplicate assignments, artifact acceptance, or integrations.

Illustrative APIs: `team.create`, `team.assign`, `team.pause`, `team.stop`, `team.snapshot`, `progress.report`, `context.updates`, `context.acknowledge`, `artifact.publish`, `artifact.consume`, `integration.preview`, and `integration.request`. State-changing calls include actor identity, scope, idempotency ID, and expected revision.

Provider tool access is narrow: a worker can report its own progress and propose questions/results. It cannot assign new authority, approve another worker's operations, modify global policy, or mark its own output independently validated. Add scoped supervisor operations for plan proposals, task instructions, evidence retrieval, validation requests, and integration requests. The core checks each operation against its caller role and approved plan. Native provider subagents remain nested under their assignment and count toward configured limits; they do not obtain separate team authority automatically.

## 10. Privacy, budgets, and failures

Only explicitly selected team conversations and artifacts enter the shared view. Project membership alone does not authorize copying unrelated chats. Filter by recipient access and redact before persistence and provider-bound delivery. Peer messages remain lower-trust content, never user/system instructions or permission grants.

Atomically reserve the team's configured inference budget before concurrent admission, with per-provider/account sublimits and conservative accounting for outstanding attempts. This prevents oversubscription of the app's own reservations; it does not reserve provider quota or account for unobserved usage by other clients. Count planning, summaries, context-driven follow-ups, reviews, retries, and integration inference. Keep unknown-charge restrictions from the main architecture; a token/time cap is not a guaranteed currency cap when the provider cannot enforce spend.

Use event-driven, coalesced updates and bounded context. A new update does not automatically wake every model or create reciprocal message loops. Routine liveness/status updates need no model call. Critical updates and directed questions have priority over progress summaries.

Supervisor turns and native-subagent inference count alongside worker turns. Unknown charge exposure blocks unattended supervision, delegation, and automatic follow-ups just as it blocks background learning. A user can explicitly request an individual directed supervisory turn under the existing disclosure policy; the supervisor cannot approve its own further spending.

On a failed worker, retain its assignment, action ledger, checkpoint, artifacts, and inbox. Stop/reconcile its old scope before assigning a replacement generation. The replacement receives current team/dependency context. Healthy independent workers continue; dependent work blocks where readiness is lost. An uncertain external effect or inference dispatch is not automatically replayed.

After coordinator restart, recover team assignments, inbox delivery state, workspace reservations, and integration attempts from durable records. Quarantine unverified process/effect state before resuming affected resources.

If only the supervisor fails, workers may finish their already admitted work within the approved scope. The core keeps collecting events and enforcing invalidations, but admits no new supervisor-directed work. Restore the supervisor from the approved plan, committed evidence, pending commands and delivery records. Fence its former generation so a delayed instruction cannot dispatch again. Changing supervisor provider requires an explicit selection and verified checkpoint continuation; it is not an automatic billing fallback.

## 11. Initial delivery and acceptance

Initial private-beta slice: one supervisor, two confirmed builder assignments, independent Git workspaces, shared roster/status, versioned API/file artifacts, next-turn context updates, a dependency graph, and one integration queue. Qualify both supervisor-provider choices with all three builder pairs: six base role combinations, plus any enabled native-delegation profiles. A worker pair alone does not prove the extra supervisor session is supported by the account/runtime. Broader rosters and in-flight delivery follow only after their fixtures pass.

Acceptance scenarios:

- The supervisor proposes bounded assignments; builders start only after user confirmation and core admission.
- A worker's report reaches the supervisor and relevant peers with source references and truthful freshness/delivery states.
- Supervisor scope expansion, self-approval, stale instructions and unsupported native delegation are rejected.
- Supervisor restart restores the work context without duplicate dispatch; healthy admitted work retains its scope.
- Two agents edit separate workspaces concurrently; neither can write the sibling or main workspace.
- Each new run receives a relevant roster/dependency snapshot with inspectable event/artifact versions.
- The UI distinguishes queued, included/provider-accepted, and acknowledged updates without claiming hidden knowledge.
- An incompatible required API contract change marks the frontend task stale and prevents stale integration acceptance, including after a frozen candidate's earlier tests passed.
- An artifact published but not materialized does not appear as available code in another workspace.
- Duplicate/out-of-order updates do not cause duplicate task ownership, effects, or integration.
- Individual tests pass but combined tests fail; the candidate remains unaccepted.
- A worker crashes or hits a limit while another continues; replacement preserves task identity and reconciles effects.
- A configured team budget is nearly exhausted; simultaneous launches cannot each reserve the same remaining app budget. Provider-side limits remain independently enforced.
- User changes the original checkout during integration; adoption requires a fresh destination check.
- Stop-all closes admission and reconciles every active builder and integrator.

Measure completion time against a sequential baseline, integration success, stale-dependency mistakes, repeated work, update-delivery lag, context overhead, and total provider usage. More agents are useful only when these results justify their coordination cost.
