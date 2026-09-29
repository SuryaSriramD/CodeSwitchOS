# CodeSwitchOS project context

Imported on 15 September 2026 from the complete PRD and TRD, including their tables and comments. The source DOCX documents remain unchanged. Later user decisions supersede conflicting original requirements; current implementation and acceptance live in [PRODUCT_TRACKER.md](PRODUCT_TRACKER.md).

## Current project context · 26 September 2026

Build and retain one React/Tauri CodeSwitchOS application with an embedded editor/workbench and familiar coding conversations. The integrated source now includes file/search/editor/terminal tools, project language services and debugging, Git graph/worktrees, a defined compatible local VSIX host, official provider adapters and encrypted recovery. Open VSX remains excluded; there is no separate Code-OSS IDE to migrate into.

Independent conversations and optional additional agents share project evidence through native scheduling, durable briefs and delivery receipts. A permanent supervisor, fixed worker count and production-team setup are not required. Parallel agents controls extra task proposals; ordinary conversations still share awareness when it is off. Concurrency defaults to three provider processes across the app, configurable one–four. Writable peers use separate frozen-baseline repositories. Parentage records origin, explicit dependencies gate readiness, and integration requires reviewed evidence.

Implementation is distinct from installed acceptance: actual Codex broker journeys and an intermediate signed-app coding journey passed; Claude live coding requires official sign-in. Final assembled-app, editor/plugin/recovery and release checks remain tracked. Read [provider evidence](docs/verification/provider-runtime-20260926.md), [editor evidence](docs/verification/editor-language-20260926.md), [recovery evidence](docs/verification/data-recovery-20260926.md) and the [current architecture](SYSTEM_ARCHITECTURE.md).

## Imported requirements and decision history

The sections below preserve the original specification baseline and dated clarifications. Their proposed delivery order, fixed-supervisor examples and statements about unavailable implementation are historical, not a current feature inventory. Use the dated summary above, active implementation plan and tracker when they differ.

## Sources and state at import

- [Product Requirements v1.3](CodeSwitchOS_PRD_v1.3.docx), dated 14 September 2026.
- [Technical Requirements v1.3](CodeSwitchOS_TRD_v1.3.docx), dated 14 September 2026.
- Both documents describe v1.3 as the account connection and cost model update. They retain verified handoffs, the Skills Hub, and shared learning, and exclude Deep Research.
- At import, this directory contained the two specifications and their macOS metadata sidecars. There was no application code, build configuration, test suite, or Git repository.
- Provider behavior, prices, protocols, and integration conditions below describe the supplied specifications. Their external references were not independently revalidated during context import.

## Product intent

**Authoritative correction, 26 September 2026:** independent conversations and optional additional agents share project context through native scheduling, brief delivery and receipts. No permanent supervisor is required. Parallel agents controls additional task proposals only; it does not turn shared awareness off. Preserve original identities, frozen working-copy baselines, explicit dependencies and reviewed integration. The active [implementation plan](IMPLEMENTATION_PLAN.md) and [tracker](PRODUCT_TRACKER.md) govern this architecture.

**Latest correction, 25 September 2026:** integrate IDE features into the existing CodeSwitchOS app. Keep the React/Tauri shell, current application identity, conversations and data store. The separate Code-OSS application was an assistant misinterpretation; it is not the approved product direction. The requested feature scope remains editor, search, terminal, Source Control, graph/worktrees, compatible plugins and flexible multi-agent orchestration. Open VSX remains excluded. [PRODUCT_TRACKER.md](PRODUCT_TRACKER.md) records this correction, reusable work and the remaining in-app integrations; [integration design](docs/ide-product-direction.md) explains the boundaries.

CodeSwitchOS is a local-first agentic coding tool for developers using Claude Code and Codex through their existing subscriptions and supported official runtimes. A developer opens a project, chooses a provider, and codes through a conversation: the agent reads and edits code, runs permitted commands, explains results, and responds to follow-up requests. The product preserves project context when the developer resumes work or continues with another provider.

**Latest user clarification, 18 September 2026:** a supervisor and two workers was an example of coordination, not the required product structure. A direct coding session must work without creating that team. Delegation is optional and uses a task-appropriate, bounded number of agents. A lead or supervisor may coordinate delegated work, but neither a separate supervisor process nor two worker slots is mandatory. This clarification supersedes fixed-team assumptions in earlier designs and task ordering; it does not mean the existing implementation already supports flexible sessions.

The durable unit is the project: objectives, tasks, decisions, repository state, commands, test results, skills, memories, and checkpoints. Provider chats supply evidence. The product's differentiation is live orchestration and verified continuity with visible provenance.

The initial audience is individual developers, including AI-native founders, on macOS with local Git repositories. The TRD targets macOS 14+ on Apple Silicon; Intel validation is best effort. Team leads, collaboration, other operating systems, remote agents, and additional providers are later concerns.

Sources: PRD §§1–4; TRD §1.

## Product surfaces and MVP scope

**User clarification, 18 September 2026:** the primary surface is a coding conversation with a persistent prompt box, following the familiar Claude/Codex interaction pattern. The selected layout uses projects/conversations on the left and optional agent/context inspection on the right. Show actual sessions and delegated tasks; do not prepopulate a supervisor and two workers. Progress and relevant decisions feed shared project context. Operational dashboards are secondary. [Conversation-first direction](docs/conversation-ux.md) records the current product behavior and delivery criteria.

The main surfaces are projects, a unified conversation/event timeline, work state (task, branch, diff, tests, context health), provider/routing controls, Connected Agents, search and memory, the Skills Hub, the Learning Center, a capability catalog, and settings.

The stated MVP includes:

- Official subscription connections for Claude Code and Codex, with no API key required and one active account connection per provider.
- New sessions, supported local-history import, normalized events, and retained raw provider evidence.
- Exact same-provider resume, manual provider switching, and automatic Claude-to-Codex usage-limit failover under user policy.
- Verified cross-provider checkpoints, repository snapshots, a single workspace writer, and explicit approval handling.
- Project memory, task state, terminal, Git diff, search, SQLite persistence, and documented export.
- Complete local skill package import, native invocation, compatibility/readiness labels, pinned versions, and skill-aware handoff.
- Shared learning through staged proposals, evidence, user approval, version history, and rollback.
- Runtime-specific capability discovery and honest labels for unsupported or native-only behavior.

Requirement map: workspace PR-001–005; history PR-010–014; execution PR-020–026; context PR-030–035; learning PR-040–049; skills PR-050–059; capabilities PR-060–063; accounts and billing PR-064–076. Integrated developer tools and non-functional requirements are listed separately in PRD §5.

### Explicit boundaries

The original MVP excludes cloud sync, multi-user teams, general Claude.ai/ChatGPT web-history ingestion, mobile/browser-extension clients, more than two providers, unbounded autonomous agent swarms, Windows/Linux packaging, consumer credential brokerage, universal skill conversion, and a public skill marketplace. Bounded delegation and shared context support one developer's coding workflow. Two providers is a provider scope, not a two-agent limit. Unrestricted autonomous execution remains a non-goal. The original full-IDE exclusion is superseded by the 25 September clarification; compatible editor extensions are separate from a public skill marketplace.

Deep Research tooling, API, plugin, dedicated backend, orchestration, and billing are excluded from the product, not scheduled for a later phase. Ordinary permitted provider browsing remains distinct.

Sources: PRD §§5–7 and §9; TRD §§1 and 9.

## Non-negotiable behavior

1. **Repository evidence is authoritative.** Generated summaries cannot override observed files, Git state, command outcomes, or tests.
2. **Only one writer per physical workspace.** Use a generation-fenced lease, enforced runtime/process boundaries, and reconciliation. A lease or UI approval alone cannot constrain arbitrary native processes. The original specifications use a project-wide writer baseline; the user's subsequent parallel-build direction permits separate workspaces within that project, as recorded below.
3. **Switches preserve authority.** Filesystem, command, and network ceilings and prior denials survive provider and skill changes.
4. **Continuity must be labeled accurately.** “Resume” means a supported exact native resume. Cross-provider work is “Continue with checkpoint”; hidden reasoning and internal model state are not transferred.
5. **Context is bounded and inspectable.** Include evidence and provenance, redact secrets, and disclose omissions and uncertainty.
6. **No silent billing changes.** Runtime surface, authentication mode, billing source, and spend policy are separate bindings, verified before execution.
7. **Local-first still includes cloud inference.** History/indexes stay local by default; selected context goes to the authorized provider. Telemetry is opt-in.
8. **A missing completion event is not proof that an action did not happen.** Reconcile unknown external effects before retry or handoff; never automatically repeat a known completed effect.

Sources: PRD §§4–6; TRD §§2, 4–6.

## Authentication and cost model

| Mode | Specified runtime and authentication boundary |
| --- | --- |
| Claude subscription | Unmodified official Claude Code binary; provider-owned login and documented status checks; no reading its credential cache. |
| Codex subscription | Codex App Server managed ChatGPT browser/device-code login and reported account state. A verified SDK may wrap the same runtime. |
| Claude API/cloud | Optional explicitly configured mode. A separate Agent SDK connector is limited to permitted API/cloud authentication. |
| Codex API | Optional explicitly selected API-key mode through a supported interface. The SDK itself is not a billing mode. |

Persist non-secret connection state and immutable session/run provenance: `runtime_surface`, `reported_auth_mode`, `billing_source`, and `spend_policy_snapshot`. Consumer credentials remain provider-owned; optional API secrets use Keychain or an approved provider store, with opaque references only.

Connection, status, disconnect, and account replacement start zero model turns. Connection imports zero histories until the user previews and selects a supported source. App disconnect and provider-wide logout are separate operations. Existing session provenance survives account replacement.

Subscription authentication does not guarantee zero marginal cost. The documents distinguish included allowance, provider credits, flexible pricing, API/cloud billing, and unknown billing. Quotas remain independent; a switch cannot reset, transfer, pool, or bypass them. The MVP adds no per-token or provider-connection surcharge.

Never silently switch credentials or fall back to API/cloud use. Background learning and automatic work require an authorized spend policy. Quota and price information remain unknown unless provider-reported. The user subsequently selected: disclose unknown charge exposure and require fresh acknowledgment for a directed turn; block unattended inference. This includes supervisor turns and native-subagent work.

Sources: PRD PR-064–076 and §9; TRD §§2, 4, 6, 8.

## Technical architecture

| Layer | Specified direction | Decision caveat |
| --- | --- | --- |
| Desktop/UI | Current implementation: Tauri 2, React, TypeScript | Retain the existing app and embed IDE components. Separate Code-OSS migration is superseded by the user correction. Original ADR-007 remains Proposed in the source TRD. |
| Orchestration | Direct coding sessions plus optional model-backed delegation, Rust core and provider adapters; Node optional for later SDK-only needs | A coding agent can work directly for the user. A lead coordinates delegated tasks when present; Rust enforces policy, durability and execution authority for every session. |
| Execution | Official local runtimes, native sandbox/permission controls, separate builder workspaces | VM-first plan superseded; qualify native controls and add stronger isolation only if needed. |
| Persistence | SQLCipher/SQLite WAL, foreign keys, transactional events/projections, FTS5 and encrypted sensitive blobs | Encryption, Keychain and tested backup recovery are beta requirements; implementation remains unproven. |
| Terminal | xterm.js and PTY bridge | PTY capture can be partial; managed writes require proven containment. |
| Retrieval | ripgrep, tree-sitter, optional local embeddings | Embedding model and semantic-search delivery scope remain open. |
| Credentials | Provider-owned consumer stores; Keychain for enabled API modes | Secrets never enter app events, database, logs, context, skills, or exports. |

The orchestrator coordinates adapters, a permission broker, workspace observer, storage, context engine, skill registry/runner, and learning service. Adapters expose installed-version capabilities and actual event/enforcement coverage; they must not invent semantic parity.

### Domain and persistence

Core entities: Project, Conversation, ProviderSession, Event, RawEvent, Task, Decision, Checkpoint, WorkspaceSnapshot, PermissionPolicy, ProviderConnection, LearningCandidate, MemoryItem, Skill, LearningOutcome, SkillCompatibility, SkillRun, SkillDependency, and SkillEvaluation.

Events have an ID, project/conversation/session references, conversation sequence, type, source and recorded timestamps, payload, provenance, and schema version. Raw events are persisted before or in the same transaction as normalized derivatives. Acknowledgment follows durable commit. Projections can be rebuilt; large blobs use content hashes. Backups use SQLite online backup semantics.

Search stays project-scoped unless the user explicitly broadens it. UI streams use committed replay cursors and tolerate duplicate delivery by event ID. Repository files and provider-native session stores remain authoritative for their own state.

Sources: TRD §§1–4, 7, and ADR-001–008.

## Handoff and recovery

Before automatic failover, preflight the destination runtime, connection, capabilities, and reported allowance. A disconnected, revoked, limited, or incompatible destination must not unnecessarily quiesce the source.

The transition sequence is:

`ACTIVE → QUIESCING → CAPTURING → COMPILING → STARTING_TARGET → VERIFYING → ACTIVATING → ACTIVE`

`CONFLICT` and `FAILED` preserve explicit correction/recovery paths. Start the destination read-only; permitted writes begin only after the verification/activation boundary.

Each checkpoint captures the objective, constraints, completed/pending work, decisions, branch/HEAD/status/diffs/untracked files, command/test results, errors, portable workflow preferences, next action, active skill state, and capability differences. Deterministic facts and generated claims retain distinct provenance/confidence.

The context compiler reserves space for the current request, policy, and checkpoint facts, prioritizes repository/task evidence, then retrieves relevant scoped memories/history. It emits a manifest of included and omitted material.

Journal every transition; make capture idempotent through hashes. After a crash, inspect unfinished transitions and process liveness, stop and verify old process groups, and reconcile repository drift and external effects before transferring the writer lease. Expiry alone is insufficient.

Sources: TRD §§4–5; PRD §§6 and 9.

## Skills and shared learning

Preserve complete immutable skill bundles: instructions, scripts, references, assets, provider metadata, namespace, license, version, and hash. Imports are inert. Validate paths/symlinks, dependencies, executable references, permissions, and runtime support before enabling. Provider originals stay intact; adaptations are separate tested overlays.

Compatibility labels are **portable tested**, **adapted tested**, **native only**, and **unverified or unavailable**. Machine readiness is separate: ready, dependencies missing, authorization required, or blocked by policy. Badges apply only to the recorded provider/runtime/adapter/platform/dependency configuration.

A SkillRun is distinct from a provider session. It pins bundle/overlay versions, inputs, policy, dependencies, artifacts, completed steps, and pending actions. Cross-provider continuation reconstructs the last verified safe boundary and pauses on uncertain effects or unsupported semantics.

Learning changes CodeSwitchOS-owned memory, skills, routing, and context selection; it does not change provider model weights. The loop is observe → reflect → validate → stage → promote → retrieve → measure → refine/rollback.

The background reviewer receives a bounded redacted digest and emits typed proposals only. It cannot write the repository or active memory, run arbitrary commands, use network tools, message providers, or change permissions. Its separately authorized inference request may use a cloud provider.

MVP promotion requires staged evidence, required tests, and explicit approval; broad automatic skill promotion is disabled. Cross-agent agreement alone is insufficient. Facts, preferences, procedures, and outcomes retain scope, provenance, confidence, history, and rollback. Policy changes go through separate settings, never learned text.

Sources: PRD PR-040–063; TRD §§3–6, 8.

## Delivery sequence and planned structure

| Phase | Intended outcome |
| --- | --- |
| 0 Feasibility | Prove authentication detection, capture/resume, capability fixtures, skill discovery/native invocation, and permission containment. |
| 1 Continuity prototype | Manual Claude-to-Codex continuation with checkpoint compiler, Git snapshot, writer lock, and minimal UI. |
| 2 MVP beta | History, approvals, recovery, failover, Skills Hub, capability catalog, and manually approved learning. |
| 3 Power features | Cross-agent review, adaptation/evaluation tooling, optional fact auto-promotion, analytics, worktrees, bidirectional failover. |
| 4 Teams | Encrypted sync, roles, shared memory, policy, and audit export. |

The TRD sequences schemas and replayable storage before the full UI; workspace snapshots and fencing initially use simulated providers. It then adds manual handoff, native resume/import, recovery/routing, memory/search, and release hardening. Skill feasibility and safety proofs begin early and remain required before beta.

Planned directories, not yet created:

- `apps/desktop`
- `crates/orchestrator`, `crates/workspace`, `crates/storage`
- `packages/provider-core`, `packages/provider-claude`, `packages/provider-codex`, `packages/provider-auth`
- `packages/context-engine`, `packages/shared`
- `packages/skill-registry`, `packages/skill-runner`, `packages/learning-engine`
- `tests/e2e`, `tests/skills`, `tests/provider-auth`

Sources: PRD §7; TRD §9.

## Success targets and release gates

The north star is verified continuation to the next meaningful milestone without user restatement or reverting incorrect work.

- At least 80% accepted beta handoffs/verified benchmark continuations.
- Median continuation under 45 seconds after a detected limit, excluding authentication.
- Fewer than 10% of handoffs repeat completed work.
- Zero lost acknowledged events in crash tests, including 1,000 randomized crash points in the TRD.
- Initial week-four retention target of 40%; checkpoint-trust target of 70%.
- p95 project open under 2 seconds for 10,000 events; FTS search under 300 ms; checkpoint assembly under 5 seconds excluding model generation.

Release evidence includes one-writer and permission invariants, deliberate checkpoint conflict detection, recovery at every transition, supported provider fixtures, credential-leak scans, accurate skill badges, uncertain-effect handling, shared learning evaluation/rollback, billing isolation, zero inference for account-control operations and disabled background learning, and signed/notarized installation/update checks.

The documents also require a reviewed, versioned connector policy and revalidation of provider integration/distribution conditions before release. These are specified release gates, not legal conclusions established by this context import.

Sources: PRD §§8–9; TRD §8.

## Open decisions and specification tensions

The source documents contained these tensions. Later user decisions resolve several; remaining feasibility questions still require evidence:

1. **Architecture status:** The implementation design uses Tauri/React/Rust. The user selected encrypted storage and tested recovery as beta requirements. Original ADR status has not been edited; required packaging and enforcement proofs remain open.
2. **Beta direction and failover defaults:** The design specifies manual switching in both directions, with per-project opt-in automatic Claude-to-Codex failover first, subject to runtime/spend eligibility. Bidirectional automatic failover remains later work.
3. **Priority versus acceptance:** Search (PR-012), import (PR-014), preview controls (PR-035), evaluation (PR-046), and detailed Learning Center states (PR-047) are P1, while baseline forms appear in MVP scope or acceptance. Define the minimum beta depth without silently dropping acceptance requirements.
4. **Unknown billing behavior:** The user selected a fresh disclosed acknowledgment for an individual directed turn, and blocking unattended inference when charge exposure cannot be established/enforced. Unknown quota is a separate condition. Apply this policy to the entire supervisor/worker hierarchy.
5. **Native execution feasibility:** Minimum supported Codex App Server versions, adapter compatibility windows, Claude subscription event/approval coverage, command ownership, and enforceable filesystem/network/process boundaries need capability probes and fixtures. UI approvals, worktrees, and leases alone are insufficient.
6. **History and context:** The design uses previewed selected-history copies with provenance, text/filter search, memory pins and inspectable context packages. Supported source formats remain capability-tested; semantic embeddings are deferred.
7. **Repository scope:** PR-001 allows an optional Git repository; the initial release and MVP target local Git repositories. Non-Git beta support is not settled.
8. **Later product decisions:** Pricing after validation, multi-account support and future multi-user sync remain later decisions. Encrypted backup recovery is now a beta requirement.

Sources: PRD §§5, 7–8; TRD §§2, 4, 6, 10.

## Working baseline for subsequent tasks

Use the original documents, latest user clarifications and this summary together. Separate required behavior, proposed architecture, open decisions, and demonstrated implementation. The repository was specifications-only at import; current code and remaining work are recorded in [implementation status](docs/IMPLEMENTATION_STATUS.md). Before implementing provider-dependent behavior, validate current official protocols and applicable integration conditions, and record supported versions and evidence.

## Architecture design

[System architecture v0.3](SYSTEM_ARCHITECTURE.md), updated on 15 September 2026, develops the requirements into component boundaries, data and execution models, provider protocols, handoff/recovery flows, skills/learning, deployment, and validation gates. It includes the model-backed supervisor, native-first execution, global workspace authority, and confirmed encryption/spending requirements. Its decision table distinguishes later design decisions from the original specifications; no application implementation is implied.

## Earlier user example: supervisor-led coordination

**Superseded as a fixed product structure by the latest clarification above.** This section preserves the earlier example and useful coordination constraints. Two-worker pairs and all-six-role combinations are reference scenarios, not mandatory setup or direct-coding release gates.

The user wants to adopt native Claude Code/Codex agent management and add a superior agent that directs workers and collects their work context. The design uses **one supervisor per TeamSession**, with the user above it. The supervisor is a selectable Claude Code or Codex session; its hierarchy is a workflow relationship, not permission to override the Rust coordinator's controls.

Earlier scope interpretation and design defaults, retained as reference rather than the current fixed topology:

- Private beta contains the original core workspace, verified handoffs, Skills Hub, approved learning, and two top-level builders. Development proceeds in small reviewable tasks with Codex.
- Support Claude + Codex, Claude + Claude, and Codex + Codex builder pairs. Qualify each with both supervisor-provider choices and any enabled native delegation.
- The supervisor proposes the initial assignments for user confirmation, gives follow-up instructions within the approved scope, collects evidence, and requests validation/integration. The user approves the exact combined diff before application.
- Native subagents remain subordinate to their owning worker. Capture parent/child identity and evidence where supported; do not assume separate workspaces or complete descendant visibility.
- Begin with bounded read-only native delegation. Writable children require enforced exclusive workspace ownership while parent and sibling writers are stopped; otherwise schedule a separate top-level assignment.
- Use official local processes and tested native sandbox/permission controls. Mandatory macOS VMs from the earlier conversational plan are superseded. Stronger isolation is a fallback if native controls cannot qualify; macOS-native build tools remain in scope.
- Each physical workspace retains one managed writer. Independent repositories are the initial file layout; linked worktrees require a tested shared-Git coordination design.
- Persist tasks, observed actions, blockers, decisions, artifacts, supervisor instructions and delivery evidence outside model context windows. Workers receive relevant updates at supported boundaries, with freshness and receipt states.
- Encryption, Keychain integration, tested backup recovery, and strict unknown-charge admission remain beta requirements. Supervisor and native-child inference follow the same policy as workers.

[MULTI_AGENT_CONTEXT.md](MULTI_AGENT_CONTEXT.md) defines coordination and integration. [SUPERVISOR_ARCHITECTURE.md](SUPERVISOR_ARCHITECTURE.md) defines the hierarchy and supervisor loop. [IMPLEMENTATION_PLAN.md](IMPLEMENTATION_PLAN.md) is the current delivery plan and supersedes the earlier VM-first conversational plan.

## Current implementation priority: developer coding workflow

The [integrated IDE delivery order](docs/ide-product-direction.md#delivery-order) now governs the overall work. The following runtime priorities remain relevant within that broader editor, Git and extension scope.

1. Add a first-class direct coding session scoped to project, conversation, provider and current permissions; remove the requirement to reserve a supervisor and worker pair before a user can code.
2. Connect the composer to actual supported provider turns, streamed messages/tool activity, approvals, Stop, follow-ups, changed-file review and reliable reopening. Complete one provider journey, then both Claude Code and Codex subscription-backed journeys.
3. Retain project context and support exact native resume where available; use explicit checkpoints for cross-provider continuation. Provider switching does not transfer private reasoning or reset usage limits.
4. Add optional bounded delegation, actual agent rosters, shared progress/decisions and per-recipient delivery evidence. Preserve each delegated task's ownership and instruction chain.
5. Integrate parallel outputs when delegation produces separate changes. Keep skills, learning and other broader beta requirements behind the usable coding workflow in delivery priority.

The existing fixed-team plan/assignment implementation is a migration source, not the target user experience. Preserve saved histories and execution safeguards while generalizing it. The [direct Codex chat path](docs/direct-chat.md) is now implemented and installed, with automated checks and signed packaging recorded in [verification](docs/verification/direct-chat-20260925.md); the installed two-turn live acceptance check remains pending. Claude direct chat and generalized delegation remain unfinished.
