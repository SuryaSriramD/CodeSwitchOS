# CodeSwitchOS comparison with OpenClaw and Hermes Agent

27 September 2026 · Architecture, features, specification coverage and adoption recommendations

**Recommendation:** retain CodeSwitchOS’s React/Tauri application and Rust authority layer. Use OpenClaw as a reference for capability contracts, runtime extensibility and durable result delivery; use Hermes as a reference for automatic learning proposals and bounded recall. The immediate priority is completing CodeSwitchOS’s existing continuity and learning requirements, alongside live-provider and installed-application qualification.

CodeSwitchOS’s useful distinction is its coding workflow: official provider runtimes, shared project evidence, isolated writable copies, and checked, reviewed integration inside an IDE. Both upstream projects now overlap with parts of this workflow. Neither should be described as merely a chatbot, and feature availability alone does not establish comparative reliability or security.

## Evidence and interpretation

This review compares three different kinds of evidence:

- **Specified:** [PRD v1.3](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/CodeSwitchOS_PRD_v1.3.docx) and [TRD v1.3](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/CodeSwitchOS_TRD_v1.3.docx), both dated 14 September 2026. Their contents were extracted locally without modifying the documents.
- **Current product:** the 26–27 September [product tracker](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/PRODUCT_TRACKER.md:33), [authoritative architecture](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/SYSTEM_ARCHITECTURE.md:5), selected implementation files and dated verification records. Current accepted decisions supersede historical supervisor and separate-IDE designs.
- **Upstream:** current repository source and documentation at OpenClaw commit [`87248d78d6e8077218f79c4c2023552138a5c79a`](https://github.com/openclaw/openclaw/commit/87248d78d6e8077218f79c4c2023552138a5c79a) and Hermes commit [`5a0225dfff8c2a3daad2360618a5fe20adb118eb`](https://github.com/NousResearch/hermes-agent/commit/5a0225dfff8c2a3daad2360618a5fe20adb118eb). These are inspected repository snapshots, not claims about every released installation.

CodeSwitchOS was inspected in a working tree containing substantial existing modifications and untracked implementation. Its base commit was `709628a25564e4e8d077236951de9e227c02d12e`; that commit alone does not reproduce the reviewed product. This was a targeted source/documentation review. No application, upstream repository or test suite was executed for this comparison. Existing test results are attributed to their dated records and do not establish a fresh release pass.

## 1. Product and architecture comparison

| Dimension | OpenClaw | Hermes Agent | CodeSwitchOS today |
| --- | --- | --- | --- |
| Main product | Persistent personal agents reachable through multiple clients, messaging channels and devices. Includes coding and project workflows. | General-purpose agent with learning, tools, messaging, automation and several interfaces. Includes coding coordination. | Local coding workbench with Claude Code/Codex continuity, Git, editor services and optional cooperating agents. |
| Main architectural owner | Long-lived Gateway owns connections and routes typed requests/events to runtime and plugins. | Python `AIAgent` and its conversation loop serve CLI, gateway, ACP, batch and API paths. | Native Rust services own admission, working copies, permissions, persistence and recovery; official provider processes execute model work. |
| Model/runtime boundary | Own built-in runtime and LLM layer, plus plugin harnesses, including Codex integration. | Own inference/tool harness with shared provider resolution and configurable backends. | Supported official Claude Code and Codex runtimes, with provider-owned authentication. Two providers remain deliberate scope. |
| Desktop experience | Web/native clients connect to the Gateway; channels and device nodes are first-class. | Electron/React desktop, chat-first projects, files, artifacts, profiles and Skills, plus terminal/web interfaces. | React/Tauri workbench with editor, terminal, language/debug services, Git graph/diffs and local VSIX profiles. |
| Agent organization | Persistent agent identities and sessions, routed by bindings; child delegation, optional worktrees and external harnesses. | Fresh-context delegates plus a separate durable Kanban system with persistent tasks and worker claims. | Independent conversations share a project registry; optional helpers use explicit dependencies and native scheduling. No permanent supervisor. |
| Resource policy | Child concurrency and admission limits are scoped to spawning sessions; external harnesses have their own behavior. | Delegation and persistent workers have separate controls. | Default three provider processes across the app, configurable one–four; uncertain owners retain resources. |
| Durable state | Per-agent SQLite sessions, workspace/config state, memory storage and task/delivery state. Gateway events themselves are not replayed. | Session storage/search, profile memory, skill records, SQLite task coordination and automation state. | SQLCipher-backed local history and projections, encrypted blobs and managed-copy backups; durable project evidence and delivery receipts. |

Primary architecture sources: [OpenClaw Gateway](https://github.com/openclaw/openclaw/blob/87248d78d6e8077218f79c4c2023552138a5c79a/docs/concepts/architecture.md#L10-L148), [owned runtime and harnesses](https://github.com/openclaw/openclaw/blob/87248d78d6e8077218f79c4c2023552138a5c79a/docs/agent-runtime-architecture.md#L6-L58), [multi-agent state](https://github.com/openclaw/openclaw/blob/87248d78d6e8077218f79c4c2023552138a5c79a/docs/concepts/multi-agent.md#L15-L45), [Hermes architecture](https://github.com/NousResearch/hermes-agent/blob/5a0225dfff8c2a3daad2360618a5fe20adb118eb/website/docs/developer-guide/architecture.md#L190-L246), [Hermes desktop](https://github.com/NousResearch/hermes-agent/blob/5a0225dfff8c2a3daad2360618a5fe20adb118eb/website/docs/user-guide/desktop.md#L9-L37), [desktop stack](https://github.com/NousResearch/hermes-agent/blob/5a0225dfff8c2a3daad2360618a5fe20adb118eb/apps/desktop/package.json#L1-L43), [CodeSwitchOS architecture](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/SYSTEM_ARCHITECTURE.md:7) and [storage configuration](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/crates/storage/src/lib.rs:218).

The architectural consequence is substantial: adopting either entire upstream runtime would introduce another owner of model execution, tool policy and session state. The lower-risk integration approach is to implement selected patterns behind CodeSwitchOS’s existing native interfaces.

## 2. Feature comparison and practical implications

| Capability | OpenClaw | Hermes | Implication for CodeSwitchOS |
| --- | --- | --- | --- |
| Persistent memory and retrieval | Tiered memory, provenance, hybrid keyword/vector retrieval, project ranking and gated consolidation. | Bounded memory, direct session search, lineage-aware recall and background review. | Existing project FTS and compiled context are foundations. Improve relevant evidence retrieval and explain omissions; do not assume broad semantic retrieval is already delivered. |
| Automatic learning | Automatic memory consolidation and reviewed Skill Workshop proposals are distinct mechanisms. | Post-turn memory/skill review is implemented; LLM skill consolidation is separately opt-in. | The missing producer is automatic reflection into staged proposals. Evaluation and explicit promotion already exist. |
| Skills | Multiple discovery roots, precedence, readiness filtering and reviewed agent proposals. | Creation/curation, protected skill ownership, hub quarantine, optional write approval and mutation history. | Current exact instruction/reference delivery is useful but narrower than the PRD’s complete executable skill and dependency lifecycle. |
| Tool and plugin system | Broad plugin ownership of tools, channels, providers, hooks, routes and services; metadata and loading are separated. | Central tool registry, toolsets, availability checks and documented MCP/plugin surfaces. | Build on the existing capability contract. Skills, external connectors and editor extensions need separate readiness and authority. |
| Parallel coding | Child sessions can use managed worktrees; source/session limits differ from app-wide budgeting. | Optional worktree isolation; default delegation can share the workspace. Durable Kanban also exists. | Preserve mandatory independent writable copies and explicit checked integration. This is a meaningful design distinction. |
| Result delivery | Execution completion and delivery have separate states, retained failures and fenced claims. | Asynchronous delegates and durable task claims/completions. | Extend the existing published/pending/delivered/acknowledged model with visible failure and recovery behavior where missing. |
| Scheduled work | Gateway automation and durable tasks support unattended work and delivery. | Cron jobs and channel delivery support unattended agent tasks. | The current scheduler admits running tasks; it is not a user-facing future-job scheduler. Scheduled coding work would be a separate product decision. |
| Repository-aware provider handoff | Harness/model switching is not evidence of the exact CodeSwitchOS handoff contract. | Provider flexibility and context continuity are not evidence of the exact CodeSwitchOS handoff contract. | Finish deterministic checkpoint capture, target verification and policy-preserving activation. Neither repository removes this responsibility. |
| Messaging, voice, remote environments | Broad channel/device automation. | Broad messaging and local/remote/container execution options. | Mostly adjacent product scope, not missing MVP requirements. |

Evidence for these distinctions follows in the focused comparisons below. Repository features are not claimed to have been runtime-tested here.

### Memory and learning

OpenClaw’s current retrieval implementation merges lexical and vector evidence and applies recency, importance and project ranking. Its consolidation gate checks origin and interactive provenance. Project ranking is a relevance mechanism, however, not CodeSwitchOS’s required project-access boundary. Borrow its retrieval and provenance ideas while retaining strict scope filters. [Hybrid scoring](https://github.com/openclaw/openclaw/blob/87248d78d6e8077218f79c4c2023552138a5c79a/extensions/memory-core/src/memory/hybrid.ts#L158-L224), [promotion gate](https://github.com/openclaw/openclaw/blob/87248d78d6e8077218f79c4c2023552138a5c79a/extensions/memory-core/src/dreaming-consolidation-candidates.ts#L4-L25), [scope semantics](https://github.com/openclaw/openclaw/blob/87248d78d6e8077218f79c4c2023552138a5c79a/docs/concepts/memory-architecture.md#L272-L313).

Hermes has a concrete extraction mechanism: after completed response delivery, its turn finalizer can launch asynchronous memory/skill review with restricted tools. Memory has explicit budgets; session search returns original stored messages with bounded navigation. Its current search implementation should not be described as requiring LLM-generated summaries just because an older README description says so. [Review trigger](https://github.com/NousResearch/hermes-agent/blob/5a0225dfff8c2a3daad2360618a5fe20adb118eb/agent/turn_finalizer.py#L734-L763), [review tool limits](https://github.com/NousResearch/hermes-agent/blob/5a0225dfff8c2a3daad2360618a5fe20adb118eb/agent/background_review.py#L1083-L1123), [memory budgets](https://github.com/NousResearch/hermes-agent/blob/5a0225dfff8c2a3daad2360618a5fe20adb118eb/hermes_cli/config_defaults.py#L1289-L1302), [session search](https://github.com/NousResearch/hermes-agent/blob/5a0225dfff8c2a3daad2360618a5fe20adb118eb/tools/session_search_tool.py#L1-L43).

Both projects have governance mechanisms. Hermes supports staged write approval, protects user/pinned/external skills from autonomous background curation, and records skill mutations. Memory and skill write approvals default off, while unattended memory replacement/removal is still staged; its mutation ledger is best-effort rather than an execution gate. LLM skill consolidation is off by default. OpenClaw includes review of agent-drafted Skill Workshop proposals. Therefore, the useful distinction is the exact approval/evaluation semantics, not whether either upstream project has approvals at all. [Hermes defaults and ledger](https://github.com/NousResearch/hermes-agent/blob/5a0225dfff8c2a3daad2360618a5fe20adb118eb/hermes_cli/config_defaults.py#L1447-L1498), [memory mutation guard](https://github.com/NousResearch/hermes-agent/blob/5a0225dfff8c2a3daad2360618a5fe20adb118eb/tools/memory_tool.py#L166-L201), [skill ownership guard](https://github.com/NousResearch/hermes-agent/blob/5a0225dfff8c2a3daad2360618a5fe20adb118eb/tools/skill_manager_guards.py#L164-L230), [OpenClaw Skills](https://github.com/openclaw/openclaw/blob/87248d78d6e8077218f79c4c2023552138a5c79a/docs/tools/skills.md#L11-L72).

CodeSwitchOS already provides paired baseline/candidate evaluation in separate frozen copies, actual checks, exact-candidate promotion and rollback. A real Codex fixture exercised that mechanism; it does not prove general quality improvement. Automatic proposal generation remains absent. Also, both original specifications already explicitly credit Hermes for the learning-loop design—this is principally unfinished implementation of an existing requirement. [Evaluation contract](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/docs/learning-evaluation.md:16), [explicit limitation](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/docs/learning-evaluation.md:33), [live comparison evidence](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/docs/verification/parallel-integration-learning-20260926.md:42).

### Delegation, isolation and integration

OpenClaw supports more than session delegation: its spawn API includes project selection and managed worktrees. Hermes likewise has a durable Kanban board with SQLite claims, not only transient child agents. These are genuine overlaps with CodeSwitchOS’s task coordination. [OpenClaw spawn API](https://github.com/openclaw/openclaw/blob/87248d78d6e8077218f79c4c2023552138a5c79a/docs/tools/subagents/tool-reference.md#L154-L218), [Hermes Kanban implementation](https://github.com/NousResearch/hermes-agent/blob/5a0225dfff8c2a3daad2360618a5fe20adb118eb/hermes_cli/kanban_db.py#L1-L9), [Kanban behavior](https://github.com/NousResearch/hermes-agent/blob/5a0225dfff8c2a3daad2360618a5fe20adb118eb/website/docs/user-guide/features/kanban.md#L11-L83).

The relevant differences are defaults and guarantees. Hermes worktree isolation defaults off and its child setup can fall back to a shared workspace when isolation cannot be prepared. OpenClaw’s documented managed-worktree option requires a visible persistent session. CodeSwitchOS instead creates independent writable repositories from an immutable saved-file baseline and retains a reviewed integration path with configured checks and destination-drift validation. Preserve that design. File separation is still distinct from process containment. [Hermes child setup](https://github.com/NousResearch/hermes-agent/blob/5a0225dfff8c2a3daad2360618a5fe20adb118eb/tools/delegate_tool_child_run.py#L385-L404), [default](https://github.com/NousResearch/hermes-agent/blob/5a0225dfff8c2a3daad2360618a5fe20adb118eb/tools/delegate_tool_config.py#L115-L119), [CodeSwitchOS copy creation](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/crates/workspace/src/agent_copy.rs:19), [integration service](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/crates/orchestrator/src/peer_integration.rs:54).

OpenClaw’s separate delivery lifecycle is a useful failure-case reference: a task can finish while its result remains undelivered, and its inspected SQLite claim implementation preserves uncertain send outcomes. CodeSwitchOS already separates context publication, delivery and acknowledgment. Extend those existing records instead of adding another scheduler or treating a missing reply as permission to repeat work. [Delivery contract](https://github.com/openclaw/openclaw/blob/87248d78d6e8077218f79c4c2023552138a5c79a/docs/automation/tasks.md#L159-L208), [claim implementation](https://github.com/openclaw/openclaw/blob/87248d78d6e8077218f79c4c2023552138a5c79a/src/infra/delivery-queue-sqlite-claim.kernel.ts#L123-L275), [current context model](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/crates/orchestrator/src/project_activity.rs:99).

### Extensibility and trust boundaries

OpenClaw separates plugin discovery/configuration from runtime loading, with broad plugin-owned capabilities. Its native plugins run inside the Gateway process without sandboxing. Hermes has a centralized tool registry with schemas, handlers and availability checks. The useful pattern is declarative capability discovery and explicit ownership; an in-process plugin architecture should not become CodeSwitchOS’s native trust boundary. [OpenClaw plugin architecture](https://github.com/openclaw/openclaw/blob/87248d78d6e8077218f79c4c2023552138a5c79a/docs/plugins/architecture.md#L105-L175), [plugin trust](https://github.com/openclaw/openclaw/blob/87248d78d6e8077218f79c4c2023552138a5c79a/docs/plugins/architecture.md#L792-L800), [Hermes tool registry](https://github.com/NousResearch/hermes-agent/blob/5a0225dfff8c2a3daad2360618a5fe20adb118eb/tools/registry.py#L1-L6).

OpenClaw documents a trusted-operator Gateway model with broad host-execution defaults. CodeSwitchOS has different intended permission and ownership constraints. Neither a tool allowlist nor a working directory alone provides process isolation; OpenClaw’s separation of tool policy, execution approval and sandbox location is a useful way to make those distinctions understandable. This comparison is not a security certification of either implementation. [Gateway trust model](https://github.com/openclaw/openclaw/blob/87248d78d6e8077218f79c4c2023552138a5c79a/docs/gateway/security/trust-model.md#L11-L70), [policy and sandbox distinctions](https://github.com/openclaw/openclaw/blob/87248d78d6e8077218f79c4c2023552138a5c79a/docs/gateway/sandbox-vs-tool-policy-vs-elevated.md#L8-L76).

In CodeSwitchOS, selecting an approved Skill currently delivers instruction/reference content; it does not activate scripts, MCP servers or additional permissions. The Claude app-owned MCP bridge and Codex dynamic tools expose a narrow project coordination surface. These are not a broad external connector catalog. Editor VSIX compatibility is another separate subsystem with named, bounded profiles. [Skill adapter](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/apps/desktop/src-tauri/src/direct_chat_skills.rs:1), [Codex runtime controls](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/apps/desktop/src-tauri/src/direct_chat_provider.rs:318), [Claude bridge](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/apps/desktop/src-tauri/src/direct_chat_claude.rs:271), [extension limits](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/docs/extensions.md:15).

## 3. PRD and TRD coverage

The table distinguishes current implementation from completion of the original requirement. A tracker entry marked “Implemented” is not automatically full specification or installed-application acceptance.

| Requirement | Intended contract | Evidence from the current product | Assessment and next step |
| --- | --- | --- | --- |
| PR-020–025; TRD §4–5 | Supported execution, failure classification, safe switching, automatic policy-based failover and exact resume. | Native Codex resume has live evidence; Claude adapter has fixtures/handshake evidence. Direct execution records failure for the chosen provider without an automatic alternate-provider branch. | **Partial.** Qualify Claude and implement policy-based failover after verified handoff works. |
| PR-030–032; TRD §5 | Structured checkpoint with objective, constraints, repository/diff, commands/tests and receiving-agent verification before writes. | Current continuation creates a reviewed, digest-bound reference from recent turns, with working-copy identity. | **Material gap.** Capture fresh deterministic evidence and require an explicit verification result before target writer activation. |
| PR-026; current D16 | Prevent concurrent managed writers to the same physical working copy. | Native writer admission, separate frozen-baseline repositories, explicit integration and drift rejection exist. | **Implemented mechanisms; scoped qualification.** Preserve this boundary across agents, editor, terminal, Git and extensions. |
| PR-010–014, PR-033–035; TRD §3, §5 | Searchable provenance-rich history, budgeted retrieval, preview and exclusions. | Encrypted event store and project-scoped FTS/BM25 exist; project activity has durable context receipts. | **Foundations implemented.** Establish end-to-end ordinary-chat search coverage and retrieval quality; full semantic/filter parity was not demonstrated by this review. |
| PR-040–049; TRD closed learning loop | Observe, reflect, validate, stage, evaluate, promote and rollback. | Explicit proposals and paired evaluation/promotion/rollback exist; automatic proposal generation does not. | **Partial.** Add restricted, budgeted background reflection into the existing staged pipeline. |
| PR-050–059; TRD skill lifecycle | Full packages, dependencies, compatibility, native invocation, revocation and safe skill handoff. | Registry/quarantine/version controls and approved instruction delivery exist; executable script/MCP activation is not provided by selection. | **Partial.** Qualify specific bundle classes and targets; preserve unknown/native-only labels. |
| PR-060–063; TRD capability descriptors | Versioned available/setup-required/native-only/unsupported/unverified states, pinned to exact runtime and enforcement coverage. | Native provider settings/models and narrow tool surfaces exist. | **Partial coverage, not a general catalog certification.** Consolidate capability evidence and expose reasons for unavailable features. |
| PR-064–076; TRD connection/billing bindings | Official authentication, unchanged credential custody, no silent paid fallback, truthful account/usage reporting. | Official runtime adapters and no automatic API fallback; live Codex evidence is stronger than Claude evidence. | **Preserve design; finish both-provider acceptance.** Upstream provider breadth is not a reason to change this contract. |
| PRD nonfunctional requirements; TRD §8 | Crash durability, containment, performance, accessibility and signed/notarized release acceptance. | Significant component/native evidence exists; latest tracker retains installed, recovery, accessibility/performance and release gates. | **Open qualification.** Do not equate source completeness or large test counts with a release pass. |

Local evidence: [direct dispatch and failure outcomes](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/apps/desktop/src-tauri/src/direct_chat.rs:1096), [continuation builder](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/apps/desktop/src-tauri/src/direct_chat_continuation.rs:44), [FTS retrieval](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/crates/storage/src/lib.rs:886), [learning limitation](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/docs/learning-evaluation.md:33), [provider verification](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/docs/verification/provider-runtime-20260926.md:1) and [remaining gates](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/PRODUCT_TRACKER.md:37).

### The highest-priority continuity gap

The active continuation path takes the last six turns, bounded user/assistant/activity excerpts, a working-copy reference and a digest. It validates that the reviewed conversation has not changed and saves a new conversation without starting the destination provider. Those are useful controls. [Checkpoint construction](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/apps/desktop/src-tauri/src/direct_chat_continuation.rs:58), [review and creation](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/apps/desktop/src-tauri/src/direct_chat_continuation.rs:165).

However, that builder does not capture a fresh complete Git/diff/check snapshot. Its instruction to inspect current files is not an enforced read-only verification phase. The next ordinary send goes through normal writer admission and launches the chosen provider. Consequently, “reviewed cross-provider continuation” is supported more narrowly than “verified repository-aware handoff” in PR-030–032 and TRD §5. [Normal dispatch](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/apps/desktop/src-tauri/src/direct_chat.rs:1047), [Codex writable policy](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/apps/desktop/src-tauri/src/direct_chat_provider.rs:569).

The dated native integration record also states that creating a Claude continuation from Codex history did not start Claude and was not live Claude continuation acceptance. This remains a central proof obligation for the product’s original thesis. [Recorded boundary](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/docs/verification/parallel-integration-learning-20260926.md:23).

## 4. Specification changes needed

The next specification revision should record accepted product decisions before adding upstream-inspired scope.

| Original specification or older document | Current accepted direction | Proposed correction |
| --- | --- | --- |
| PRD excludes a full IDE from MVP. | Integrated editor/workbench, language/debug services and Git are now accepted. | Rewrite product scope and release acceptance around the existing React/Tauri app; retain the named extension limits. |
| PRD principle says one provider writer per project; TRD repeats project-level lease language. | Independent writable copies can run concurrently. | State one managed writer per physical working copy, with separate shared-Git and human/editor/terminal ownership rules. |
| Historical supervisor documents define a supervisor and fixed builders. | Independent agents share context through the native registry and scheduler. | Make optional delegation and explicit dependencies authoritative; mark legacy supervisor paths as historical. |
| Learning and capability contracts already include most proposed improvements. | Some supporting mechanisms exist, while production paths remain partial. | Add a requirement-to-code-to-acceptance matrix; avoid creating duplicate requirements for existing PR-040 or PR-060 obligations. |
| TRD proposes TypeScript provider/context packages and evaluates SQLCipher. | Rust provider/orchestrator crates and mandatory SQLCipher are implemented. | Update the component map and storage ADR to actual ownership and deployed mechanisms. |

Decision evidence: [D01–D20](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/PRODUCT_TRACKER.md:80), [workspace crate layout](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/Cargo.toml:2), [mandatory encryption](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/crates/storage/src/lib.rs:81).

There is also documentation drift: [direct-chat.md](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/docs/direct-chat.md:16) still describes Codex-only, ephemeral, non-resuming execution, while the newer broker and evidence support native resume and concurrent peers. The [learning evaluation footer](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/docs/learning-evaluation.md:43) predates the later live Codex comparison. Updating these descriptions would reduce incorrect implementation and product decisions. The original PRD/TRD and existing product documentation were not edited as part of this comparison.

## 5. Recommended adoption sequence

These are proposed priorities, not newly approved product scope or delivery dates.

| Priority | Work | Reference to borrow | Concrete acceptance |
| --- | --- | --- | --- |
| P0 | Align the specifications and current status descriptions. | Current CodeSwitchOS decisions. | Every release-critical requirement names its active implementation and qualification evidence; historical topology is clearly separate. |
| P0 | Complete deterministic handoff, then automatic failover policy. | CodeSwitchOS’s own TRD; use upstream lifecycle failures as test cases. | Target preflight, source settlement, fresh repository/check evidence, preserved denials/spend policy, read-only target verification and guarded writer activation; disagreement and unknown effects pause safely. |
| P0 | Finish both-provider and installed release qualification. | Existing product test plan. | Actual Claude edit/check/Stop/resume and cross-provider continuation; installed extension, recovery, accessibility/performance and upgrade evidence for the release artifact. |
| P1 | Add automatic reflection that produces staged proposals. | Hermes post-turn review triggers and restricted tool set. | Completed-task/correction triggers deduplicate by input hash; budget and authorized provider are recorded; no repository/network/policy writes; disabled learning causes zero inference calls; explicit promotion remains. |
| P1 | Improve bounded recall and retrieval inspection. | Hermes direct history reads; OpenClaw hybrid ranking and origin gates. | Scoped original evidence is retrievable with inclusion/omission reasons; evaluate usefulness, wrong-project leakage and token cost before enabling optional semantic retrieval. |
| P1 | Unify capability/readiness diagnostics. | OpenClaw manifests/harness ownership; Hermes tool registry. | Pin runtime/version, owner, setup, event/permission coverage and verification date; unknown stays unknown; stale capabilities block affected new work. |
| P1 | Complete declared skill classes and delivery recovery. | Both projects’ skill ownership and task-delivery mechanisms. | Exact bundle/runtime/dependency qualification, queued revocation, inherited denials, visible undelivered results and recovery without repeating unknown effects. |
| P2 | Consider scheduled coding jobs only after the above. | OpenClaw tasks and Hermes cron. | Explicit project opt-in, authorized spend, a verified isolated copy, deadlines/Stop, crash recovery and reviewed output integration. |

No new permanent supervisor is needed for reflection. The native scheduler can admit a bounded reviewer through the existing official provider adapter while foreground coding remains the primary workload. The reviewer returns declarative candidates; Rust retains promotion and execution authority.

```mermaid
flowchart LR
    UI[Existing IDE and conversations] --> Native[Native admission and scheduler]
    Native --> Providers[Official Claude Code and Codex runtimes]
    Providers --> Evidence[Encrypted project evidence]
    Evidence --> Recall[Bounded scoped retrieval]
    Recall --> Providers
    Evidence --> Review[Proposed restricted background review]
    Review --> Staged[Existing staged proposals]
    Staged --> Eval[Existing isolated paired evaluation]
    Eval --> Approval[Explicit promotion or rollback]
    Approval --> Recall
    Providers --> Copies[Bound working copies]
    Copies --> Checks[Existing checks and reviewed integration]
```

This diagram is the recommended extension of the current architecture. It does not claim that automatic review is implemented.

## 6. Boundaries to retain

- Preserve official provider-owned authentication and explicit billing/spend bindings. Adding a broad model resolver would be a separate product decision.
- Preserve mandatory writable-copy isolation. A failed isolation setup should not silently become shared writable execution.
- Preserve durable evidence, exact approval bindings and uncertain-effect recovery. A transport acknowledgment, short-lived deduplication cache or best-effort ledger is not a substitute.
- Keep learned instructions subordinate to native policy. Automatic extraction can be useful without automatic activation.
- Keep Skills, external tools/connectors and editor extensions separate. A discovered package or declared tool name is not an executable permission grant.
- Keep Open VSX, Deep Research, mobile/messaging expansion, multi-user service and additional provider support outside the current scope unless explicitly reconsidered.

The strongest near-term product proposition is a dependable coding environment that can continue work across supported providers, preserve project evidence, coordinate isolated changes and reuse reviewed lessons. OpenClaw and Hermes provide useful implementation references for that proposition; copying their entire personal-assistant surface would dilute it.

## Source snapshot checksums

SHA-256 values recorded while preparing this comparison:

| Local source | SHA-256 |
| --- | --- |
| PRD v1.3 | `537742ad55f083dc4bfa6a8d13799a15a5ba38ad6ba1340a90b8a88c414a8c59` |
| TRD v1.3 | `3771d3887dd44639444a79946be79dd5e023eafd4cfce21c52ea2269f845f111` |
| Product tracker | `2b6643aeeca16fa1af920d37ee7391f4ac887757d8417ef0ae2e805f3a0fdf44` |
| System architecture | `bab39cec33dc1b727d4e15996a01e154956023290507ae0f3e90090d235fa792` |
| Active continuation source | `0376588022114a0485024b5fcc7fdb3a965aa55ec6c586e5cb03fba1102a047c` |

