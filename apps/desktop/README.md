# Desktop workspace

React/TypeScript UI for CodeSwitchOS, hosted by Tauri. Run commands from the repository root:

```sh
pnpm install
pnpm dev             # Browser preview at http://127.0.0.1:1420
pnpm desktop dev     # Native desktop application
pnpm check           # Packaging, typecheck, UI/services tests and frontend build
```

The root native wrapper supplies the Rust toolchain, places build caches on a compatible local filesystem and stages the private Apple Silicon runner before desktop compilation. The bundle contains the runner beside the desktop executable. Local builds use the configured development signing identity or ad-hoc signing; neither establishes Developer ID distribution readiness. See [runner packaging](../../docs/runner-packaging.md) for the supported build path and distribution limits.

## Current behavior

The normal app flow is **open project → message → edit/check → review changes → commit → reopen**. Direct conversations use the official Codex or Claude runtime and existing provider-owned authentication. Claude login works; optional independent agents and reviewed result integration are implemented. Plan review and fixed-team setup are not prerequisites. See [provider behavior](../../docs/direct-chat.md) and [Source Control](../../docs/source-control.md).

The existing React/Tauri application contains Monaco editing, Explorer/search, terminals, language/debug services, Git graph/worktrees and a defined local extension cohort. The separate Code-OSS prototype was removed. General VS Code compatibility and an extension marketplace are outside the supported release scope.

Implementation and installed acceptance are separate. The latest recorded installed Codex journey retained uncertain ownership after Stop; the first Claude coding attempt exposed a protocol-correlation failure. Source repairs are under qualification. Complete both-provider journeys, workbench/extension/recovery acceptance and public release checks remain open. Verified handoff activation, automatic failover, external Connections/GitHub and automatic learning are unavailable. The [current product tracker](../../PRODUCT_TRACKER.md) records exact source, evidence and remaining gates.

## Legacy team workflow reference

The following records describe the older simulation/production-team surfaces and their scoped limits, rather than the default direct-chat flow.

- Use **Projects** in the native app to register an existing directory or switch among saved projects. Each keeps its own plans and evidence. Interrupted selection checks its exact saved outcome before retry; navigation does not change running work's authority.
- Use **Project diff** to inspect staged and working-tree text changes in supported local Git layouts. These reads do not modify or approve repository contents.
- Open a simulation project, choose one supervisor and a worker pair, review and confirm or discard a draft.
- Advance synthetic execution, inspect declared/observed/validated evidence, follow peer receipts, stop the team, and exercise supervisor recovery.
- Search and filter evidence; inspect provider readiness and unavailable capabilities.
- Preview current-team simulation evidence with the native context compiler, a byte budget, optional exclusions, and locked required dependencies. The browser deliberately cannot substitute a compiled package.
- Inspect a native account explicitly, preview its reported subscription identity/version, and save or replace its encrypted app binding. Disconnect affects the app binding only; official provider login state is untouched.
- Open **Plan review** in the native app to select a production supervisor, author one or two worker assignments, inspect the persisted draft and approve its exact revision/hash. Saved team/conversation/worker identities survive restart. Interrupted registration resumes only through its explicit recovery action.
- Inspect bounded supervisor decision history and pending worker proposals beside the approved production plan. The view does not issue instructions or advance delivery.
- Capture selected project files as an encrypted baseline. A restart restores the exact pending request; retry authenticates its recorded archive without silently capturing newer source files.
- Open **Recovery** to inspect the background worker-history pass, interrupted requests, recovered deliveries and unresolved records. Retry resumes the core-owned operation. Recovery does not resend provider input or resume execution.
- Explicitly inspect a fresh managed Codex workspace with the fixed zero-model probe, stop its retained owner and read saved observations. A failed preparation can retry its original request only after a fresh proof that no intent was saved. Probe completion still requires workspace reconciliation and grants no model execution eligibility.
- Inspect current job-owned workspace intents and cancel an original unstarted operation through the recovery controls. Cancellation, receipt reconciliation and explicit local retry retirement have distinct outcomes; none establishes writer release or native process quiescence.

The legacy simulated team execution is explicitly labeled **Simulation**; this does not describe the separate native direct-chat path. Native account connection metadata and production plan approvals are real local state and are labeled separately. The browser adapter is memory-only, uses clearly labeled sample accounts, never reads project files, never calls a provider, and resets on reload. Native command errors remain errors; the UI never switches to a browser or plaintext fallback. Native readiness checks, saved connections and approved plans are distinct from execution eligibility.

## Legacy team boundaries

The shared contract is `packages/shared/src/index.ts`. `src/api.ts` invokes Tauri commands with the current snapshot revision and a unique command ID for every mutation. Returned snapshots are accepted monotonically so a slow refresh cannot overwrite newer committed state.

Native initialization runs on a background thread so a macOS Keychain prompt does not block the window. The UI polls `get_startup_status` one request at a time and reads the workspace only after encrypted storage is ready. While opening, it displays unlock guidance and keeps navigation responsive. After a completed failure, **Retry startup** invokes `retry_startup`; polling never retries automatically. Concurrent retries share one attempt, and a ready service/core is never replaced. The exclusive application lock still precedes Keychain access and remains held by the runtime; an existing database never receives a replacement key. Ordinary refresh only reads existing state; neither path falls back to unencrypted storage.

After core fencing, a separate history recovery owner interrupts old tool requests and verifies historical delivery receipts in bounded steps. Its progress lock is independent of the foreground runtime mutex. The owner retains a duplicate of the application lock and exact pending commands through failed acknowledgments; renderer navigation does not own its lifetime. The browser cannot substitute recovery results. See [startup recovery](../../docs/startup-recovery-design.md).

Production plan commands have their own selection and plan revisions. The trusted Rust broker supplies the User actor and checks the current registered project, persisted selection and core session. Renderer inputs cannot supply an actor or assignment/worker IDs. The registry checks the exact draft revision and hash on approval. An uncertain response can retry the same command identity; stale state requires another review. Saving revised assignments withdraws any old approval. The current slice retains one selected production team per registered project; model-generated planning, supervisor replacement/recovery and native execution remain separate work.

Connections use a separate registry revision. Initial registry loading does not inspect an account. The explicit inspection preview binds confirmation to the exact account fingerprint and runtime version, which the core rechecks before saving. A changed account or stale registry rejects confirmation and clears the preview. API/cloud credentials, unidentified accounts, and unknown authentication modes cannot be connected as subscriptions. Billing remains unknown and inference remains unavailable.

The browser fixture demonstrates a fixed scenario, not model-generated planning or real Git operations. Native execution, terminal, integration/adoption, skill invocation, and learning remain unavailable until implemented and qualified.

Context preview is read-only: it does not deliver, export, or execute a package. Results must match the exact project/team revision, recipient and generations, exclusions, and byte budget. Changing inputs invalidates visible or pending output. Legacy evidence without provenance and evidence belonging to earlier teams do not enter a current-team package; required dependency evidence cannot be unchecked or dropped from the returned manifest.

Tests cover user approval before simulated dispatch, provider selection, dependency receipt versus materialization, stop/recovery, search, native startup failure without fallback, stale revisions, and IPC command identities. macOS AppleDouble `._*` files are excluded from test discovery.
