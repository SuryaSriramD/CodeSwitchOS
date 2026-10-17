# CodeSwitchOS system architecture

Version 1.0 · 26 September 2026 · Independent agents with shared project context

## Authoritative architecture

CodeSwitchOS is one React/Tauri app with an embedded editor/workbench. Its native Rust scheduler coordinates independent Claude Code and Codex runs. Every ordinary managed conversation shares the project activity registry and durable brief, even when its Parallel agents switch is off. That switch only permits proposing additional agents. No permanent model supervisor or reserved supervisor process slot exists.

```mermaid
flowchart LR
    UI[Conversation and IDE workbench] --> Native[Native admission and fair scheduler]
    Native --> A[Independent Codex conversation]
    Native --> B[Independent Claude conversation]
    Native --> C[Optional additional agents]
    A <--> Context[Encrypted project activity and delivery receipts]
    B <--> Context
    C <--> Context
    A --> Original[Bound original working copy]
    B --> Copies[Independent frozen-baseline copies]
    C --> Copies
    Copies --> Review[Native integration and configured checks]
    Original --> Review
    Review --> Apply[Reviewed apply with destination checks]
```

Runs retain original project/conversation/task/provider/copy identities. Parentage records origin only; explicit dependencies gate readiness. The default concurrency limit is three provider processes across the app, configurable one–four. Human editor/terminal sessions share ownership with version checks; concurrent writable agents receive independent repositories from an immutable saved-files baseline.

Context publication, pending input, transport delivery, and provider acknowledgment are distinct. Relevant updates are sent at supported provider boundaries. The 512-entry recent projection has durable checkpoints and an encrypted evidence archive. A long command may still have updates waiting; the UI reports that state honestly.

The [implementation plan](Progress.md#delivery-phases) governs active contracts and waves. [Progress.md](Progress.md) records implemented behavior, remaining acceptance and installed-app evidence. Provider authentication stays in official runtimes. Open VSX is excluded.

## Implemented boundaries and qualification · 26 September 2026

- The embedded workbench uses Monaco/xterm and native working-copy-bound file/watch/PTY services. Project language services, Tasks/Output and Node/TypeScript debugging are separate bounded native processes. Compatible local VSIX contributions use a documented, limited host; arbitrary Node extension hosts and Open VSX are absent. [Editor evidence](docs/verification/editor-language-20260926.md) · [extension boundary](docs/extensions.md).
- Context is automatic for ordinary conversations at supported runtime boundaries. Explicit paired learning evaluations instead pin the same frozen context for both arms; they remain visible in project activity but do not consume live peer updates. Reviewed checkpoints and approved instruction Skills add durable continuity without copying hidden provider state. [Evaluation contract](docs/learning-evaluation.md).
- Encrypted backup includes private managed working copies. Activation publishes a new authenticated store generation, retains previous data and rejects historical managed roots outside the selected store. Read-only restored-file mapping grants no execution authority. Original/active stores cannot be trashed; inactive generations require authenticated quiescent ownership and exact directory identity. [Recovery evidence](docs/verification/data-recovery-20260926.md).

Actual Codex broker tests establish simultaneous independent processes, isolated edits and acknowledged shared decisions. The intermediate signed-app coding journey is separately recorded. Claude account-backed coding and final assembled-app/editor/plugin/recovery/release qualification remain open. [Provider evidence](docs/verification/provider-runtime-20260926.md) · [installed evidence](docs/verification/installed-wave1-20260926.md) · [authoritative delivery tracker](Progress.md).

## Historical architecture references

The following dated material preserves design history. Its fixed supervisor/team topology, old execution ordering, feature-status statements and qualification matrices are superseded by the architecture above and the tracker. The original examples are not mandatory product setup or current release gates.

## IDE and orchestration update · 25 September 2026

**Corrected direction:** integrate the IDE workbench into the existing CodeSwitchOS React/Tauri application (`apps/desktop`). Embed editor and terminal components, and connect Explorer/search, Git, language/debug services and optional agents to existing Rust services through Tauri IPC. Preserve one application identity, project state and encrypted data owner. The separate Code-OSS shell was an assistant misinterpretation and is superseded; its prototype results do not establish in-app feature completion. Open VSX stays excluded; compatible plugins require their own in-app host integration. The durable development task/context graph remains reusable, with real worker dispatch still pending. [Implementation plan](Progress.md#delivery-phases) and [central tracker](Progress.md) govern this correction.

## Product scope correction · 18 September 2026

CodeSwitchOS is an **agentic coding tool**. The default journey is a direct coding session through a connected official Claude Code or Codex runtime: open a repository, prompt, approve tools when required, observe real edits, review changes and checks, follow up, and resume supported sessions. Provider subscription access remains subject to the runtime's supported authentication and entitlement rules.

The supervisor and two workers described below were an illustrative collaboration design, not a mandatory hierarchy, product limit, or release gate. Supervised delegation is optional and uses task-appropriate agent counts within explicit resource and permission limits. Qualify the direct coding journey for both providers before making collaborative scenarios a delivery requirement. The existing fixed-team model still needs generalization; this correction does not establish live native execution. Read the historical topology and pair matrices below in that optional-feature scope. The current product direction and delivery order are in [conversation UX](docs/conversation-ux.md) and the [implementation plan](Progress.md#delivery-phases).

## 1. Architecture decision

Build CodeSwitchOS as a **local desktop application with a modular Rust core, a React interface, and supervised provider processes**. The core owns project continuity, durable history, permissions, execution policy, and recovery. Claude Code and Codex supply model execution through separate adapters.

This design implements the [PRD v1.3](CodeSwitchOS_PRD_v1.3.docx) and [TRD v1.3](CodeSwitchOS_TRD_v1.3.docx). The [project context](PROJECT_CONTEXT.md) summarizes their requirements. Decisions labeled **Recommended** below resolve or refine open points for this architecture; they do not amend the original specifications or claim that feasibility has been demonstrated.

Version 0.3 incorporates the user's selected direction: **native Claude Code/Codex workers report to a model-backed supervisor that directs their work and collects current context**. The private beta includes one supervisor and two top-level builders, with Claude + Codex, Claude + Claude, and Codex + Codex pair qualification. The user confirms the initial assignments and final combined diff. The [parallel-agent design](MULTI_AGENT_CONTEXT.md), [supervisor architecture](SUPERVISOR_ARCHITECTURE.md), and [implementation plan](Progress.md#delivery-phases) specify this extension.

Managed execution starts with official local runtimes and tested native sandbox/permission controls. The earlier conversational plan's mandatory macOS VM layer is superseded by native-first feasibility; stronger isolation remains a fallback if required boundaries cannot be enforced. Encryption and conservative unknown-charge admission are confirmed beta requirements, subject to implementation and validation.

### Scope and design drivers

- macOS 14+ on Apple Silicon, individual developers, local Git repositories, and one connected account per provider.
- One continuous project history across multiple conversations and native provider sessions.
- Verified handoffs with no lost acknowledged events and no overlapping managed writers.
- Supervisor-led parallel builder assignments in separate workspaces, with versioned shared context and controlled integration.
- Explicit authentication and spending policy for every model call, including verification and learning.
- Complete skill packages, tested compatibility, staged shared learning, and reversible version promotion.
- Local storage and offline history inspection. Authorized model inference still reaches provider services.

Cloud sync, multi-user teams, additional providers, a public skill marketplace, and other OS packages remain outside the MVP. The new agent-team feature concerns one user's local project. Deep Research integration is excluded from the product.

## 2. System overview

```mermaid
flowchart TB
    User[Developer]
    subgraph Local[User Mac]
        UI[React and TypeScript UI]
        Core["Rust core: coordination and policy"]
        Context[Context, skills and learning]
        Runner[Adapters and supervised runners]
        Supervisor[Supervisor model session]
        Claude[Unmodified Claude Code]
        Codex[Codex App Server]
        Repo[(Local Git workspaces)]
        DB[(SQLite and content blobs)]
    end
    Cloud[Provider services]
    User --> UI
    UI <-->|Validated IPC| Core
    Core <--> Context
    Core <--> DB
    Core <-->|Authorized control and evidence| Runner
    Runner --> Supervisor
    Supervisor <-->|Scoped task commands and context| Core
    Supervisor <--> Cloud
    Runner --> Claude
    Runner --> Codex
    Claude --> Repo
    Codex --> Repo
    Claude <--> Cloud
    Codex <--> Cloud
```

The supervisor is a restricted Claude Code or Codex session; the diagram shows its role separately from builder sessions. It proposes plans, directs approved tasks, synthesizes evidence, and requests validation. The Rust core validates and executes its commands, persists work context, and owns all policy decisions. Context, skill, and storage services are Rust-core modules; provider processes retain provider-owned authentication. The architecture needs no hosted CodeSwitchOS application backend for the MVP; signed update distribution is separate and receives no project content.

## 3. Runtime and component boundaries

### Process model

**Recommended:** Adopt Tauri 2, React, TypeScript, and Rust, resolving the proposed stack in TRD ADR-007. Put orchestration in the Rust core and expensive scans on bounded worker tasks. Tauri already separates its core from WebView processes and routes frontend IPC through the core. [Tauri process model](https://v2.tauri.app/concept/process-model/)

```text
CodeSwitchOS application
├── Rust core process
│   ├── One coordinator per active project
│   ├── Team sessions with one supervisor binding and concurrent worker assignments
│   ├── One global workspace authority
│   ├── One serialized database writer
│   └── Bounded indexing and context workers
├── System WebView processes — React interface
└── codeswitch-runner — one scope per provider or terminal process
    ├── Official provider process
    └── Authorized tool children and approval bridge

Optional later: isolated Node sidecar for SDK-only integrations
```

The runner is a small app-owned Rust helper. It launches the pinned executable, owns private control/event channels, tracks process identity, and admits at most one active execution run in its scope. It stops admission when its coordinator connection is lost. Cancellation proceeds through the documented provider control, a grace interval, and process termination. Process groups assist cleanup but do not prove that detached children or remote jobs have stopped.

Each supervisor has a separate provider session and a narrow coordination-tool surface; it receives evidence through the core and has no direct repository-write or shell capability. Workers can use supported native subagents under their existing assignment. Descendant context/results roll up through the owning worker, while every observed actor is linked to its immediate parent. Native delegation must preserve the same resource, budget, cancellation, and one-writer limits; the adapter must block delegation it cannot mediate. A native child is not automatically an independent workspace.

On app exit, stop or reconcile active work. Closing a window may leave a visibly running application; the MVP does not create an invisible background execution daemon.

### Ownership table

| Component | Owns | Boundary |
| --- | --- | --- |
| UI and command gateway | Timeline, diff, approvals, settings; validated typed commands | No raw shell, database, credential-store, or unrestricted filesystem API in the WebView. |
| Project coordinator | Conversation lifecycle, active assignments/runs, transition journal, routing | Serializes state changes for a project while separate runners execute concurrently; does not perform blocking scans on its event loop. |
| Supervisor model session | Task plan, instructions within approved assignments, context synthesis, blocker triage, validation requests | A bounded provider session; no repository writes, shell, policy changes, spending grants, or user-approval capability. |
| Team coordination and integration | Task dependencies, shared context delivery, workspace provisioning, pinned artifacts and combined results | One writer per worker workspace; serial integration into a separately reserved workspace. |
| Global workspace authority | Physical root reservations, writer generations, overlap detection | Shared across every project/window; project IDs alone are insufficient. |
| Permission and spend brokers | Effective policy, scoped approvals, execution bindings | Deterministic authorization; generated instructions cannot grant authority. |
| Provider adapters | Version probes, protocol translation, normalization, native session mapping | Preserve provider differences and report missing coverage. |
| Runner and workspace observer | Child lifecycle, process identity, Git/file snapshots, command evidence | External edits are observable drift; arbitrary user processes are not controlled by an app lease. |
| Integrated terminal | xterm.js, PTY, explicit command execution, bounded output | Uses the same workspace authority and runner; cannot race an active provider writer. |
| Storage service | Events, projections, action intents, blobs, migrations, backups | Sole database writer. Provider processes cannot access application metadata through their permitted tools. |
| Context engine | Retrieval, redaction, evidence manifest, token allocation | Reads approved project evidence; never promotes generated claims to observed facts. |
| Skill registry and runner logic | Immutable bundles, compatibility, dependencies, logical SkillRun | Imported code is inert; execution requires its own binding and policy. |
| Review, evaluation, promotion | Proposals, isolated checks, approved active versions | Separate capabilities; a reviewer cannot promote its own output. |

Application services are modules within the local application; supervisor and worker model sessions execute through provider adapters. Each boundary exposes a typed interface so it can be tested with simulated providers.

## 4. Provider integration

### Primary adapters

**Recommended:** Implement the MVP's subprocess protocols in Rust. Keep Node optional for a later SDK-only mode. This refines the TRD's illustrative TypeScript package layout while retaining its adapter contracts and optional-sidecar intent.

| Concern | Claude adapter | Codex adapter |
| --- | --- | --- |
| Runtime | Verified, unmodified Claude Code executable | Verified Codex App Server process |
| Transport | Documented CLI structured streams; PTY only for separately labeled manual interaction | Local stdio protocol; no remote WebSocket endpoint in MVP |
| Authentication | Provider-owned login and documented status | Managed ChatGPT login and reported account state |
| Session mapping | Native session identifier and supported resume | Native thread identifier and supported resume |
| Approvals | Documented permission-prompt MCP bridge where supported and tested | Protocol approval requests routed through the app broker |
| Activation | Default to stopping verification and resuming under rebuilt execution settings | Complete verification turn before starting a turn with explicit execution policy |
| Unsupported behavior | Report native-only, unverified, setup-required, or unavailable | Same labels; no assumed feature parity |

The current Codex documentation describes stdio, generated protocol schemas, account methods, approval requests, and turn-level sandbox settings. Its remote-host section also carries experimental/production-support language whose scope needs clarification. Pin a tested local runtime and keep protocol support maturity as a release gate. [Codex App Server](https://learn.chatgpt.com/docs/app-server)

Claude documents structured CLI input/output and `--permission-prompt-tool`; the latter is a permission interaction surface, not proof of complete enforcement. Test its callback coverage, dependency behavior, and startup/resume settings for the chosen binary. Do not assume an SDK-only feature exists in the subscription CLI. [Claude CLI reference](https://code.claude.com/docs/en/cli-reference)

### Adapter contract

Expose the TRD operations through typed Rust interfaces: `probe`, `connect`, `readConnection`, `readQuota`, `listSessions`, `start`, `resume`, `continueFromCheckpoint`, `send`, `approve`, `cancel`, `normalize`, `classifyFailure`, and skill discovery/validation/invocation/state capture.

Every operation returns capability evidence or an explicit unsupported result. An adapter failure must not silently change runtime, model, authentication, billing, permission mode, or skill procedure.

A capability snapshot binds:

```text
provider + runtime path/version/identity + adapter version + OS
reported account mode + effective configuration fingerprint
operation support + event coverage + enforcement coverage
verification fixture set + verification date
```

Pin it per run. Invalidate on runtime replacement, settings changes, account changes, revoked access, dependency changes, or policy updates. Generate protocol types from the tested runtime where supported; do not copy potentially stale enum values from examples.

## 5. Authentication and execution authorization

### Separate control from inference

Connect, inspect status, disconnect, and replace an account through explicit control operations that start zero model turns. History import is another operation with preview and source selection. Preserve provider-owned credential custody; the app stores only non-secret metadata and opaque references for optional API keys.

App disconnect stops its use of the runtime, reconciles active work, removes live connection references, and retains history. Provider-wide logout is a separate confirmed operation because other native clients may share those credentials.

**Binding granularity:** An `ExecutionRun` is one authorized execution attempt, with kind `model_turn`, `terminal_command`, `interactive_terminal`, or `evaluation_command`. A model run is one app-submitted turn attempt, including verification, summary, or review. A native ProviderSession contains multiple model runs; terminal/evaluation command runs may have no provider session and start no inference. All run kinds share policy, resource ownership, action evidence, and recovery identity.

Create a new immutable model run/binding for every turn, authority change, approved-memory/skill rebinding, or replacement of the startup context manifest; never upgrade the verification record in place. Tool results and authorized peer/steering inputs received during a run are append-only observed inputs with their own delivery evidence. They do not rewrite its startup manifest or grant authority. A process may be reused only at a tested safe boundary. Provider-internal model/tool cycles remain under the run's enforced policy and spending ceiling.

The immutable model execution binding records the following. Non-inference runs omit provider/model/billing fields and explicitly record that inference is disabled:

```text
run_id, conversation_id, provider_session_id
runtime_surface, executable_identity, adapter_version
reported_auth_mode, non_secret_account_provenance
billing_source, spend_policy_revision
permission_policy_revision, scoped_denial_revision, capability_snapshot_id
workspace_resource_set, writer_generation or read_only
model_selection, context_manifest_hash, pinned_skill_versions
```

Each model turn records a fresh binding check and its observed state. Account or credential drift invalidates the pending turn. Do not rewrite old session provenance; create a new run/session binding when an explicitly authorized change is necessary.

Launch with an allowlisted environment and explicitly compiled configuration. Evaluate documented credential precedence, including API/bearer variables, helpers, profiles, gateway/cloud flags, and subscription status. A signed-in account alone does not prove the credential selected by the next invocation. Block a mismatch without reading consumer token caches. Inspect inherited hooks, MCP configuration, and tool grants for effective permission changes before dispatch; preserve the official runtime's built-in authentication methods.

### Confirmed beta spending policy

Resolve the specs' unknown-billing ambiguity conservatively. Treat **unknown remaining quota** separately from **unknown charge exposure**.

| Execution state | User-directed turn | Automatic handoff or background inference |
| --- | --- | --- |
| Included allowance; boundary verified and enforced | Allowed within ordinary authorization | Allowed if that workflow is enabled |
| Paid capacity explicitly enabled; enforceable budget | Allowed within binding and budget | Requires an explicit workflow spending grant and available budget |
| Provider-managed charges cannot be bounded or identified reliably | Show the uncertainty and require a fresh interactive acknowledgment | Block in the MVP |
| Quota unavailable, but billing policy remains verified | May attempt under the verified binding | Preflight may proceed; never promise continuation |
| Changed account/auth mode, revoked credentials, or changed executable | Stop and revalidate | Stop; no alternate-credential fallback |

The user selected this beta policy. App token/time caps cannot be presented as a hard currency cap when the provider cannot enforce it. Supervisor planning and follow-ups, native subagents, handoff verification, summaries, reviews, and learning all count as inference and pass through this gate. Confirming an assignment is not an exemption from per-attempt spending admission.

Provider allowances remain independent. A usage-limit event may select the other authorized provider; it never switches the same provider to API billing automatically.

## 6. Workspace authority and containment

### Reserve physical resources

One application-wide authority reserves the complete write set atomically. Resolve filesystem identities and canonical paths, including ancestor/descendant overlap, directory aliases, additional roots, submodules, and Git common directories. In the MVP, serialize managed writers that share Git metadata even when their worktree paths differ.

For the selected parallel-build extension, provision independent app-managed repositories with separate Git metadata. Different assignments in the same logical project can then hold disjoint resource reservations simultaneously. Keep the shared-Git restriction until a separately tested coordination design permits linked worktrees. One worker's handoff or failure freezes its resource set; independent workers need not stop unless a shared resource or dependency is affected.

```text
WorkspaceLease
  resource_set, logical_project_id, run_id
  generation, policy_revision, runtime_identity
  runner_launch_id, process_start_identity, boot_identity
  heartbeat, state, last_verified_snapshot
```

A new generation invalidates stale broker-owned requests. Expiry starts recovery; it does not authorize a successor. Enforce a single coordinator instance through an OS-level application lock and a database instance record. A second window shares that coordinator; a second process cannot create its own writer authority.

### Enforce beyond prompts

Effective authority is the intersection of project policy, explicit session grants, provider settings, runtime enforcement, OS containment, and dependency permissions, reduced by persisted scoped denials. Carry denial lineage in checkpoints and binding fingerprints across provider and skill changes. Lifting a denial requires explicit user authorization for that scope; a fresh provider request cannot erase it. Approval UI, `allowed-tools`, process groups, and worktrees are not substitutes for enforcement.

Claude's sandbox documentation concerns its Bash execution and documents configurable exclusions. Therefore, validating Bash containment does not establish identical containment for every tool, hook, MCP service, or child process. The capability fixture must cover every enabled surface. [Claude sandboxing](https://code.claude.com/docs/en/sandboxing)

Managed writes remain disabled for a runtime/configuration that cannot enforce the required ceiling. A user-opened manual native session is visibly separate; it must stop and have its effects reconciled before a managed handoff.

The single-writer guarantee covers controlled CodeSwitchOS runs. An external editor or independently launched shell can still modify a local workspace. Detect that as drift, invalidate relevant verification, and pause when it affects correctness. Re-resolve paths at use time; test symlink replacement and root identity changes instead of relying on launch-time strings.

### Integrated terminal

The terminal pane uses xterm.js and a runner-owned PTY. An explicit app-launched command passes through the permission broker and resource reservation, recording the command, exit status, duration, and bounded output. Verified read-only diagnostics may run under constrained authority; arbitrary shells are not classified as read-only.

Interactive terminal mode takes the affected writer reservation after the provider has stopped and been reconciled. Record terminal input/output with a partial-capture label; do not invent semantic completion events for every nested command. On exit, reconcile children, workspace drift, and external actions before a provider resumes. Neither terminal commands nor a manual provider PTY bypass the global authority.

## 7. Durable data architecture

### Storage layout

**Recommended:** Use one application database on a supported local filesystem, outside user repositories. This permits atomic account, global-lease, run, and event transactions. SQLite WAL requires local shared-memory coordination and is not suitable for a database on a network filesystem. [SQLite WAL](https://sqlite.org/wal.html)

```text
Application Support/CodeSwitchOS/
├── state.db                      Events and authoritative projections
├── blobs/<content-hash>           Admissible transcripts, output, snapshots
├── skills/<bundle-hash>/          Immutable imported and learned packages
├── backups/<backup-id>/           Consistent DB and referenced blob manifests
└── diagnostics/                  Redacted, bounded operational records
```

Use SQLite WAL, foreign keys, short transactions, and `synchronous=FULL`; evaluate `fullfsync` on supported macOS storage. Acknowledge only after commit. Validate the promised crash model against the packaged database and filesystem; power-loss resistance is a separate test from killing the app. [SQLite durability settings](https://sqlite.org/pragma.html#pragma_synchronous)

**Confirmed beta encryption requirement:** SQLCipher for the database and authenticated encryption for sensitive blobs, using a Keychain-protected application data key. These foundations are implemented; the [implementation status](Progress.md#current-completion-baseline) separates component evidence from the remaining coordinated database/blob/workspace backup, key recovery, packaged journeys and performance gates. Beta cannot silently substitute plaintext. Backup recovery restores app-owned project state without exporting provider credentials; provider authentication is re-established through native flows when necessary.

### Logical model

```mermaid
flowchart TB
    Project[Project] -->|contains| Conversation[Conversation]
    Conversation -->|maps to| Session[Provider session]
    Session -->|model turns| Run[Execution run]
    Conversation -->|terminal and evaluation work| Run
    Conversation -->|ordered history| Event[Event]
    Raw[Raw work evidence] -->|optional source| Event
    Run -->|observes| Action[Action attempt]
    Conversation -->|handoff boundary| Checkpoint[Checkpoint]
    Checkpoint -->|references| Snapshot[Workspace snapshot]
```

This shows the continuity model, not a complete physical schema. User/app events can lack raw provider evidence. Each conversation also has logical SkillRuns pinned to immutable SkillVersions; ActionAttempts may reference a SkillRun. Project-scoped LearningCandidates have evaluations and optional promoted memory/skill versions. Their lifecycle is shown in §10.

Add `ExecutionRun`, `WorkspaceResource`, `Transition`, `ActionAttempt`, `Approval`, `ContextManifest`, `BackgroundJob`, and `ImportRecord` to the TRD entities. They make invocation boundaries, idempotency, global resources, and recovery explicit.

Important keys and indexes:

- Unique `(conversation_id, sequence)` for committed timeline ordering.
- Unique provider event ID where one exists; otherwise `(capture_session_id, ordinal)` for capture identity. Content equality alone does not identify duplicates.
- Indexes on project/time, conversation/sequence, native-session reference, transition/state, action/status, and pending job/state.
- FTS5 text indexes carry mandatory project/scope filters. Search indexes and embeddings are rebuildable projections.
- An approval binds the exact request/input hash, run, policy revision, resource scope, and expiry. Stale replies cannot approve a different action.

### Ingestion and dispatch

```mermaid
sequenceDiagram
    participant UI as Interface
    participant C as Coordinator
    participant DB as Durable store
    participant R as Provider runner
    UI->>C: Submit message with client request ID
    C->>DB: Commit user event and run intent
    DB-->>C: Committed cursor
    C-->>UI: Acknowledge
    C->>C: Check binding, policy and workspace authority
    C->>DB: Commit dispatch intent
    C->>R: Start authorized turn
    R-->>C: Provider event
    C->>C: Separate secrets and validate evidence
    C->>DB: Commit raw evidence, normalized events and projections
    DB-->>C: Committed cursor
    C-->>UI: Publish replayable events
```

The event log supplies UI replay; live notifications are hints. Reconnect by durable cursor and deduplicate by event ID. Use a durable dispatch/job table for work that must survive a restart. Do not replay an uncertain provider start or external action merely because its completion was not committed.

Write and durably finalize a blob before committing its database reference. Delayed garbage collection removes orphan blobs and respects active runs, rollback versions, evaluations, and exports. Apply backpressure to bounded event queues; recording failure closes new mutation admission and stops active work through the tested runner path.

### Raw evidence and secret handling

The specs request both lossless raw evidence and zero persisted credentials. **Recommended resolution:** retain original non-secret work-event structure, but exclude credential control messages and redact secrets before persistence. Record redaction metadata and label sanitized records accurately; do not claim universally byte-for-byte raw preservation. Unknown event schemas remain evidence, but cannot authorize control actions.

Encrypting a credential would still persist it. Secret screening must precede database/blob writes and include user input, imported history, skill bundles, and diagnostics. Reject or sanitize a secret-bearing bundle as an explicit new version; never silently change an immutable source package. Detection has limits and requires adversarial release fixtures.

Backups use SQLite's online backup API with a pinned manifest of required blobs. Restore verifies hashes/schema before activating the recovered database. [SQLite backup API](https://sqlite.org/backup.html)

## 8. Verified handoff and crash recovery

### Handoff protocol

Failure classification precedes routing. Automatic failover is only one possible response:

| Failure class | Default route |
| --- | --- |
| Usage limit | Preflight the other configured provider; never change the current provider's billing mode. |
| Rate limit or overload | Bounded backoff/retry; then offer eligible configured failover. |
| Context limit | Rebuild/compact context or create a checkpoint continuation. |
| Authentication, revocation, or API billing failure | Stop and preserve the binding; provider-owned recovery or explicit user-directed change. |
| Permission denied | Stop the denied action and carry the denial forward; no permission-seeking failover. |
| Network failure | Retry only when request/effect outcome is known safe; reconcile uncertain dispatches. |
| Unknown failure | Stop managed mutations and preserve evidence for recovery. |
| Destination unavailable, unknown quota, or incompatible skill | Apply preflight/spend rules; preserve the checkpoint, expose uncertainty, and pause when required. |
| Unknown skill or external action outcome | Reconcile before retry or provider activation. |

```mermaid
stateDiagram-v2
    [*] --> ACTIVE
    ACTIVE --> PREFLIGHT: Manual switch or eligible failover
    PREFLIGHT --> ACTIVE: Target unavailable
    PREFLIGHT --> QUIESCING: Destination eligible
    QUIESCING --> CAPTURING: Source mutators stopped
    CAPTURING --> COMPILING: Consistent workspace snapshot
    COMPILING --> STARTING_TARGET: Checkpoint committed
    STARTING_TARGET --> VERIFYING: Enforced read-only execution
    VERIFYING --> CONFLICT: Evidence disagrees
    CONFLICT --> COMPILING: Correct and rebuild
    VERIFYING --> ACTIVATING: Deterministic checks pass
    ACTIVATING --> ACTIVE: New writer generation
    QUIESCING --> FAILED: Stop cannot be proved
    CAPTURING --> FAILED: Capture fails
    COMPILING --> FAILED: Compilation fails
    STARTING_TARGET --> FAILED: Target unavailable
    VERIFYING --> FAILED: Verification fails
    ACTIVATING --> FAILED: Binding or workspace changes
    FAILED --> RECOVERING: Reconcile actual state
    RECOVERING --> CAPTURING: Safe to reconstruct
```

`PREFLIGHT` and `RECOVERING` make the TRD's surrounding checks explicit; its primary state names are retained. A failed preflight does not revive a source that already stopped at a usage limit: it leaves that source/checkpoint recoverable and reports the current blocked status.

1. **Preflight:** Probe the destination's runtime, connection, capability, skill readiness, permission coverage, and spend policy without starting inference. Check reported allowance when available.
2. **Quiesce:** Acquire a transition reservation; deny new source work and invalidate pending source approvals. Cancel/drain outstanding work, stop relevant processes, and reconcile side effects. Retain exclusive managed-resource reservation throughout.
3. **Capture:** Record a durable event watermark plus Git HEAD/branch/status, diffs, untracked-file manifest, relevant file hashes, command/test outcomes, active skills, and pending actions. Scan for changes during capture; file notifications alone do not make a consistent snapshot.
4. **Compile:** Build a redacted, bounded checkpoint with immutable evidence references and omissions. Persist it before target dispatch. Any optional model summary receives its own inference authorization.
5. **Verify:** Recheck destination eligibility and start only with enforceable read-only authority. The core compares deterministic workspace facts, policy, and pinned artifacts; the receiving agent's inspection supplies additional evidence. Its own assertion cannot grant write access.
6. **Activate:** Revalidate workspace/binding once more. Create the successor's separate writable execution run; commit its fresh lease generation and activation intent using a compare-and-set transition revision. Release a single first-turn permit to the correctly configured runner; repeated callbacks cannot activate twice.
7. **Continue:** Preserve the conversation and logical SkillRun, record the new provider session, and publish the handoff boundary. Start with the concrete verified next action.

A verification conflict can be corrected or accepted as a new factual baseline through an explicit recorded user decision. That action does not override stopped-process, credential, spending, or containment requirements.

If the runtime cannot upgrade authority safely at a turn boundary, stop its read-only process and launch/resume under the writer binding. Recheck the workspace before the first permitted mutation. “Read-only” diagnostics must themselves be constrained; tests that write caches or artifacts require appropriate execution authority.

### Action ledger

Track every broker-owned action, and every native action for which the adapter has sufficient evidence:

```text
ActionAttempt
  action_id, attempt_id, run_id, optional skill_run_id
  target, input_hash, effect_class
  approval_id, policy_revision, writer_generation
  request_evidence, result_evidence
  status: prepared | dispatched | succeeded | failed | unknown
  supported_idempotency_key, reconciliation_method
```

Persist intent before dispatch when the app controls dispatch. For unobservable provider-native actions, record the coverage gap; do not fabricate a detailed action ledger. A missing result becomes `unknown`, and a partial failure may also have effects that need reconciliation. Known completed effects are skipped. Unknown effects require external evidence or user-directed recovery before retry.

An idempotency key is used only if the underlying operation supports it. The system does not promise exactly-once execution of arbitrary shell commands, provider turns, or external services.

### Recovery rules

| Failure | Required behavior |
| --- | --- |
| UI reconnect/reload | Replay committed events from cursor; retain coordinator state. |
| Core crash | Runner watchdog closes admission and stops its execution scope; next startup blocks affected resources until liveness and effects are reconciled. |
| Runner/provider crash | Preserve committed evidence; mark unresolved dispatches unknown; never infer that work was undone. |
| Detached child or remote job still active | Quarantine the affected transition; no successor writer until the relevant effect risk is resolved. |
| Disk full/database failure | Stop admitting mutations and inference; display recording failure; recover storage before execution. |
| Account, policy, or executable changes | Close affected admission and invalidate pending approvals. If current authority is revoked or narrowed, cancel/stop and reconcile the active scope; re-probe before further execution. |
| Workspace changes after verification | Invalidate snapshot and enter conflict/re-capture before activation. |
| Late source event | Persist with original source/run identity; it cannot restore the old writer generation. Reconcile any newly revealed effect. |

Recovery reads durable transition revisions and actual process/filesystem evidence, not UI state. Process identity includes launch/start/boot information to avoid acting on a reused PID.

## 9. Context, history, and retrieval

### Context construction

The compiler emits two artifacts: the exact provider-bound content and a manifest of evidence, version pins, token estimates, redactions, and omissions. Both are inspectable/exportable.

Include in this order:

1. Explicit current objective, project constraints, permission contract, and continuation instruction.
2. Verified checkpoint/workspace facts, active task, action uncertainties, and skill pins.
3. Approved relevant decisions, memories, and required skill instructions/references.
4. Relevant recent messages and exact search results.
5. Optional semantic results and older summaries.

Use the destination's supported context capacity with reserved output/tool headroom. Start with a configurable 16k-token context-package target as a tuning proposal, bounded further by the destination. Never truncate mandatory constraints or an uncertain-action warning to fit; reduce optional history or stop compilation with an actionable size report.

Freeze the active-memory and skill-version snapshot at turn start. Memory-promotion approvals or learning updates take effect on the next turn unless an explicit refresh creates a new run and manifest. Permission revocation takes effect immediately through admission closure and cancellation. A summary's confidence never outranks deterministic evidence or a user correction.

### History and indexes

**Recommended beta scope:** Copy only previewed, selected, admissible local-session records into app-owned storage. Retain source references and import versions for idempotent re-import; do not index undocumented provider files live. Label each imported session exact-resumable, checkpoint-continuable, read-only, or unavailable after probing.

Ship text search, filters, file/path evidence, memory pins, and checkpoint preview in beta despite their P1 labels: they appear in MVP acceptance. FTS is the initial retrieval foundation. Local semantic embeddings remain an optional later increment; this is an explicit prioritization of the ambiguous search depth, not a claim that PR-012's full semantic scope is already delivered.

Use ripgrep for exact workspace retrieval and incremental tree-sitter indexing for relevant supported languages. Index only approved roots; exclude credential paths and respect configured ignore rules. Bound output and retain references instead of injecting whole repositories.

## 10. Skills and learning architecture

### Skill lifecycle

Import → quarantine → static validation → dependency/permission preview → scoped enablement → pinned native run → verified outcome → optional learning proposal.

Preserve the full authorized bundle and immutable hashes. Keep a CodeSwitchOS sidecar manifest for namespace, origin, licenses, overlays, dependency readiness, permitted scope, and compatibility evidence. A provider-specific overlay is a new version; it never silently strips unsupported behavior.

Compatibility and readiness stay separate. A package may be tested on a runtime but still lack authorization or binaries on this Mac. An upgrade, hash change, revoked dependency, or changed enforcement setting invalidates the applicable badge and blocks new affected runs.

A SkillRun spans provider sessions but pins package, overlay, dependencies, inputs, policy, and output contract. Only observable actions/artifacts define restart boundaries. Native-only or uncertain steps pause. Package rollback updates an active version pointer; restoring repository files or undoing external effects is a separate operation.

### Separate learning responsibilities

```mermaid
flowchart TB
    Evidence[Committed work evidence] --> Digest[Redacted bounded digest]
    Digest --> Reviewer[Read-only reviewer]
    Reviewer --> Candidate[Typed staged proposal]
    Candidate --> Evaluator[Isolated evaluation runner]
    Evaluator --> Review[Evidence and version diff]
    Review --> Approval[User approval of exact candidate]
    Approval --> Gate[Deterministic promotion gate]
    Gate --> Versions[(Approved memory and skill versions)]
    Versions --> Context[Next-turn context]
    Context --> Evidence
```

The reviewer receives no workspace path capability, shell tool, credential interface, network tool, or promotion API. The coordinator authorizes its cloud inference and supplies only the digest. If the selected subscription runtime cannot enforce this restricted tool surface, background review remains unavailable until the capability is proven.

Evaluation is a different job with explicitly authorized tests in disposable, constrained fixture repositories. It has its own workspace reservation, action ledger, and spend policy. A worktree alone is not an isolation boundary.

Promotion checks candidate hash, unchanged baseline version, target scope, fixture results, compatibility configuration, and exact user approval. It commits the active pointer and audit event atomically. Reviewer output cannot change policy, auth mode, spending authority, or unattended-execution settings.

MVP defaults: learning is user-enabled, proposals are staged, and promotion is manual after required tests. Background jobs are deduplicated by evidence digest, coalesced at task boundaries, and lower priority than interactive work. Disabled learning produces zero inference calls. An uncertain inference result is also potentially uncertain spend and is not automatically retried.

Memory items carry scope, confidence, validity/expiry, source evidence, sensitivity, and supersession history. User edits/corrections supersede conflicting claims; failed tests and reversions reduce confidence and trigger review. Stale environment facts expire or require revalidation. Users can inspect, pin, reject, disable, export, or delete learned items; deletion invalidates retrieval projections as well as the active pointer.

## 11. Internal APIs and frontend security

Use generated shared types and versioned IPC envelopes. Every mutating command carries a client request ID and expected state/policy revision when relevant. The core validates arguments, caller window, project access, scope, and current state; UI checks are only presentation.

| API family | Examples | Result |
| --- | --- | --- |
| Projects and conversations | `project.open`, `conversation.start`, `conversation.send` | IDs, accepted event cursor, or typed denial |
| Provider control | `provider.connect`, `provider.status`, `provider.bindExecution`, `provider.disconnect` | Non-secret connection or validated execution binding |
| Continuity | `handoff.request`, `handoff.preview`, `session.resume` | Transition/checkpoint/native-resume outcome |
| Approvals | `approval.resolve` | Persisted decision tied to exact request and revision |
| Terminal | `terminal.execute`, `terminal.openInteractive`, `terminal.stop` | Scoped runner, command evidence, or reconciliation status |
| Retrieval | `search.query`, `context.preview` | Scoped evidence and included/omitted manifest |
| Skills | `skills.import`, `skills.validate`, `skills.enable`, `skills.run`, `skills.rollback` | Static report, pinned run, or active version update |
| Learning | `learning.propose`, `learning.evaluate`, `learning.resolve` | Staged candidate, evaluation, or audited promotion |
| Supervision and teams | `supervisor.proposePlan`, `supervisor.instruct`, `team.snapshot`, `integration.request` | Scoped plan/decision records, durable delivery receipts, or typed denial; user confirmation and adoption approval remain separate UI commands |
| Portability | `export.create`, `project.deleteIndex` | Affected-object manifest and completion status |

UI streams carry event ID, conversation sequence, schema version, payload, and replay cursor. Large output is paginated or loaded by permitted blob reference. The UI never receives credentials or an arbitrary filesystem path-to-content primitive.

Explicitly configure Tauri permissions for application commands and window identities, omit generic shell/filesystem plugins from frontend grants, and keep remote content outside privileged WebViews. Tauri capabilities constrain frontend access; they do not sandbox arbitrary Rust or provider code. [Tauri capabilities](https://v2.tauri.app/security/capabilities/)

Sanitize rendered Markdown/HTML, enforce a restrictive content security policy, and require deliberate user gestures for external links. Treat terminal control sequences and clipboard/link integration as untrusted. Repository text, provider output, imported instructions, and learning candidates remain lower-trust data.

## 12. Deployment, privacy, and operations

### Packaging and local storage

Ship a signed/notarized macOS application and signed app-owned runner. Prefer verified user-installed official provider binaries for the first release; onboarding may guide installation, but must not silently install or replace runtimes. Record path/version/identity and prompt through the product's connection flow on unexpected replacement.

Provider integrations remain gated by the connector-policy review required in the PRD/TRD, including applicable distribution and commercial conditions. This architecture does not establish legal approval to ship a connector.

Package exact app dependency versions and tested provider schemas. Provider updates trigger re-probing and compatibility checks; unknown versions do not inherit prior managed-write support. Stage signed app updates. Before a schema migration, stop writes, take a verified backup, then migrate and check integrity. A binary rollback restores a compatible backup or opens read-only; it must not run old code against an incompatible schema.

Delete/export operations show affected scope. Deleting indexes or app-owned project records never deletes the repository or provider history. Append-only history describes normal operation; explicit privacy deletion may purge content and derived indexes/blobs with a minimal deletion audit. Address retained backups and exports explicitly; do not promise erasure of copies outside app control.

Default retention is local and indefinite until the user changes it. Configured terminal-output pruning preserves command identity, exit status, hashes, and user pins; active checkpoints, investigations, skill runs, and rollback references keep their required evidence.

### Observability and resource budgets

Use structured local logs with project, conversation, run, transition, and action IDs. Capture event lag, queue pressure, database commit latency, adapter errors, snapshot duration, verification conflicts, recovery results, and learning outcomes. Export diagnostics only after preview; omit sensitive payloads by default. Project-content telemetry remains opt-in.

| Measure | Target from TRD unless stated |
| --- | --- |
| Open 10,000-event project | p95 under 2 seconds |
| FTS query | p95 under 300 ms |
| Deterministic snapshot | p95 under 2 seconds for a typical repository |
| Checkpoint assembly | p95 under 5 seconds, excluding model generation |
| Local event-to-render | p95 under 100 ms |
| Startup recovery scan | UI usable within 5 seconds; unsafe resources may remain blocked |
| Event batching | Proposed short batches up to 25 ms; flush critical intents/approvals immediately |
| Background concurrency | Proposed one inference review/evaluation job at a time, deferred behind interactive work |

Virtualize the timeline, paginate by sequence, bound command output and queues, and debounce indexing. Benchmark on representative repositories and devices; these are targets, not measured performance results.

## 13. Repository organization

Recommended implementation layout; these source directories are not created by this design:

```text
apps/desktop/                  React UI and Tauri shell
crates/domain/                 IDs, event schemas, state transitions, policy types
crates/orchestrator/           Project coordination and handoff recovery
crates/workspace/              Resource registry, snapshots, drift, lease fencing
crates/storage/                Database, migrations, blobs, replay, backup
crates/policy/                 Permissions, approvals, spend authorization
crates/provider-core/          Adapter traits and capability contracts
crates/provider-claude/        Native CLI protocol and approval bridge
crates/provider-codex/         App Server client and version compatibility
crates/provider-auth/          Non-secret connection/binding state
crates/runner/                 Child supervision and watchdog
crates/context-engine/         Retrieval, manifests, redaction, budget allocation
crates/skill-registry/         Immutable bundles and compatibility
crates/skill-runner/           Logical skill runs and action reconstruction
crates/learning/               Proposals, evaluations, promotion, outcomes
packages/shared/              Generated frontend types
tests/contracts/              Sanitized provider fixtures
tests/recovery/               Crash points and uncertain effects
tests/security/               Containment, injection, path and credential cases
tests/e2e/                    Temporary-repository end-to-end journeys
docs/adr/                     Approved implementation decisions
```

The Rust-first package placement is a recommended refinement of TRD §9. Preserve module interfaces if a later SDK adapter requires a Node worker; that worker must not acquire its own database, permission, or workspace authority.

## 14. Delivery and validation

| Phase | Build | Exit evidence |
| --- | --- | --- |
| 0 Feasibility | Native runtime probes, provider-owned auth, supervisor-tool restrictions, runner, permission/spend checks, encryption | Supported binary and pair matrix; zero-inference account controls; native resume; supervisor/worker enforcement coverage; encryption/recovery evidence |
| 1 Foundation | Domain schemas, SQLite/replay, global workspace registry, simulated adapters | No lost acknowledged events; overlap/alias fencing; duplicate/stale-message rejection; replayable UI |
| 2 Continuity prototype | Snapshot/context compiler, manual Claude-to-Codex handoff, minimal timeline/diff | Correct next action; deliberate conflict detected; crash at every transition recoverable |
| 3 MVP beta | Local import/search, approvals, recovery/failover, skills, staged learning/export, supervisor plus two builders and reviewed integration | All PRD §9 journeys, TRD safety fixtures, three builder pairs, supervisor recovery/context delivery and exact-result adoption |
| 4 Power features | Broader adaptation, semantic retrieval, cross-agent review, bidirectional automatic failover, user worktree workflows | Evidence of quality improvement without weakened authority |

The [implementation plan](Progress.md#delivery-phases) sequences these increments for development by the user with Codex. The supervisor-led parallel slice is included in private beta: two workers, independent workspaces, shared context, dependency/artifact versions, and serial reviewed integration. Acceptance is detailed in [MULTI_AGENT_CONTEXT.md](MULTI_AGENT_CONTEXT.md) and [SUPERVISOR_ARCHITECTURE.md](SUPERVISOR_ARCHITECTURE.md). Multi-user teams/sync remain later work.

### Required adversarial and recovery tests

- Same folder opened through two project IDs, nested paths, symlinks/aliases, and shared Git metadata.
- Root replacement, path escape, policy narrowing, or revoked dependency after approval.
- App crash while a child writes; detached tool survives cancellation; PID reused.
- Target verifies successfully, then an external edit/account change occurs before activation.
- Tool succeeds externally, but its completion record is lost; duplicate callbacks arrive.
- Disk full between blob creation and event commit; queue overflow; backup/restore during active history writes.
- Secret in authentication response, user input, command output, imported history, or skill content.
- Malicious reviewer output, changed candidate after approval, cross-project memory retrieval, and invalid compatibility badges.
- Disabled learning starts no inference; unknown charge exposure blocks unattended work; usage limits never trigger an API fallback.

Release gates include 100% one-writer/permission-invariant tests, zero lost acknowledged events across 1,000 randomized crash points, no known high-severity secret leaks, all advertised compatibility fixtures, and at least 80% verified continuation on the curated benchmark. These are required outcomes, not current test results.

### Requirement traceability

| Requirement area | Architecture owner | Evidence |
| --- | --- | --- |
| PR-001–014 workspace/history | Project coordinator, storage, import/search | Reopen, replay, provenance, import selection and search journeys |
| PR-020–035 execution/context | Adapters, runner, workspace authority, handoff/context engines | Native resume, failover, conflict detection, context export |
| PR-040–049 learning | Review/evaluation/promotion modules | Restricted reviewer, tested proposal, approval, rollback |
| PR-050–063 skills/capabilities | Registry, skill runner, capability probes | Complete package, native behavior, accurate badges, denial preservation |
| PR-064–076 connections/cost | Auth and spend brokers | Credential non-persistence, binding isolation, no silent paid fallback |
| TRD durability/security | Storage, policy, runner, global workspace registry | Crash, containment, drift, redaction, migration/restore suites |

## 15. Recommended decisions and remaining gates

| Decision | Recommendation | Relation to specifications |
| --- | --- | --- |
| Desktop stack | Tauri 2 + React/TypeScript + Rust | Resolve ADR-007 in favor of the documented direction. |
| Provider implementation | Rust protocol adapters; Node optional later | Refines illustrative TypeScript package layout. |
| Supervisor | One model-backed supervisor per TeamSession, selectable Claude Code or Codex | User-directed hierarchy; Rust core retains policy and execution authority. |
| Execution environment | Official local runtimes with tested native sandboxing; stronger isolation only when needed | Supersedes mandatory-VM conversational plan; native macOS tools remain available within grants. |
| Execution exclusion | Global physical-resource reservations and fenced generations | Strengthens project-level lease semantics for overlapping roots. |
| Parallel execution | Two confirmed builder assignments, all three provider pairs, shared context and one reviewed integration queue | Confirmed private-beta scope; native descendants remain subordinate to their owning assignment. |
| Failover defaults | Per-project opt-in; Claude-to-Codex automatic failover first | Resolves PRD default-policy question conservatively. |
| Manual switching | Design symmetrically; enable each direction only after its adapter fixtures pass | Beta direction remains capability-gated; no unsupported parity claim. |
| Unknown charge exposure | Interactive acknowledgment for a directed turn; block unattended inference | User-confirmed beta policy, including supervision and native delegation. |
| Import storage | Previewed copy into app storage with provenance | Resolves copy-versus-live-index choice for beta. |
| Retrieval | Text/filter search first; optional local semantics later | Explicit scope recommendation for PR-012's ambiguous beta depth. |
| Encryption | SQLCipher plus encrypted sensitive blobs, Keychain, and tested backup recovery required for beta | User-confirmed requirement; implementation remains subject to packaging/performance/recovery validation. |
| Raw evidence | Preserve admissible structure and disclose redactions | Resolves lossless-byte retention versus credential non-persistence conflict. |
| Learning | User-enabled review; tests and exact user approval before promotion | Implements conservative MVP learning policy. |

### Gates that design alone cannot close

1. **Provider control coverage:** Select actual minimum versions only after validating authentication, event, approval, skill, resume, and cancellation fixtures.
2. **Native containment:** Prove effective policy across every enabled tool/hook/MCP/child path. If required containment is unavailable, managed writes for that path remain unavailable.
3. **Charge boundary visibility:** Demonstrate whether each runtime can identify/enforce paid-capacity transitions. Otherwise the conservative unattended-work restriction applies.
4. **Protocol and connector release eligibility:** Resolve documented App Server support ambiguity and satisfy the specifications' provider integration review gates before shipping affected features.
5. **Storage protection:** Validate encryption, Keychain recovery, consistent backup, deletion, and latency on the packaged build.

The first implementation milestone should therefore prove **connect → start → observe → stop → snapshot → verify → continue** in a disposable repository using both supported runtimes, before expanding the product interface.

## 16. Parallel agents with shared context

Use a TeamSession to join explicitly selected conversations and assignments under one objective and one supervisor. The supervisor proposes assignments, collects work context, gives scoped follow-up instructions, and requests validation/integration. The user confirms the initial plan and exact combined result. Each top-level builder gets its own workspace, runner, immutable execution bindings, and scoped approvals. The supervisor receives approved evidence through restricted core tools. Native subagents remain linked to their parent worker and inherit its scope.

Workers publish intent, observed progress, blockers, decisions, and immutable artifacts. The context router gives every worker a compact roster and relevant peer updates. It tracks published, queued, included/provider-accepted, and acknowledged states separately. A busy agent receives updates only through a tested runtime input/tool boundary; the system does not claim instantaneous shared understanding.

Dependency readiness is tied to exact contract/artifact versions and evidence. A changed dependency marks its consumers stale. Peer summaries cannot grant authority or silently copy code into another workspace. A brokered artifact-consumption operation records the exact materialized version and resulting tree.

One integration attempt pins selected worker outputs, combines them in a separate workspace, and runs combined tests. Adoption into the user's checkout revalidates its current revision/dirty state, required-artifact eligibility, critical invalidations, exact test evidence, and applicable approval. Ordinary newer outputs wait for a later attempt; withdrawal or invalidation of a required input blocks the current candidate. Individual worker success is not proof of combined correctness.

The core stores context independently of the supervisor's model window. A supervisor restart first fences the former generation's command admission, then reconstructs the approved plan, evidence watermark, pending instructions and results before admitting a replacement generation. Already admitted independent work can finish within scope while new supervisory dispatch pauses. See [MULTI_AGENT_CONTEXT.md](MULTI_AGENT_CONTEXT.md) and [SUPERVISOR_ARCHITECTURE.md](SUPERVISOR_ARCHITECTURE.md) for delivery, recovery, budget, and acceptance details.
