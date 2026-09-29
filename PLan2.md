#  # CodeSwitchOS: Complete the MVP and Remaining Features

## 1. Target and agreed scope

Deliver a **reliable local MVP first**, then finish broader feature qualification and prepare a distributable macOS release.

Continue inside the existing React/Tauri application with its integrated editor, conversations and native services.

Preserve these product decisions:

- Simple flow: **open folder → chat or edit → review changes → commit**.
- Independent agents share project context; no permanent supervisor or mandatory team setup.
- Official Codex and Claude runtimes retain authentication.
- Expand real extension support to **Prettier and Red Hat YAML**.
- Open VSX remains excluded.

Existing implementations should be completed and verified. Replacements are limited to components that cannot support the agreed behavior, principally the current demonstration extension host.

## 2. Implementation milestones

### Milestone 1 — Reliable local coding MVP

Run Providers, Editor and Git work in parallel.

**A — Providers**

- Verify the current installed app completes a Codex edit/test turn, follow-up, Stop and same-session reopening.
- Exercise inline permissions and questions, preserving drafts when requests fail.
- Confirm packaged tools can use their required temporary directories.
- Complete the equivalent Claude journey after official sign-in. Keep its qualification status explicit while unavailable.
- Preserve original project/conversation/copy ownership during navigation and interrupted operations.

**B — Startup, editor and workspace UI**

- Initialize draft recovery only after native startup becomes ready.
- Preserve one recovery owner across readiness changes; retain genuine errors and exact checkpoint retries.
- Verify file/folder operations, Trash, acknowledged draft recovery and external-change conflicts.
- Fix issues found when switching projects, working copies and Chat/Code/Split layouts.
- Standardize loading, empty and error states; preserve keyboard focus, drafts and panel widths.

**C — Git and working copies**

- Read history from HEAD/refs without scanning dirty file contents.
- Display history independently of working-copy discovery; load the catalogue when needed.
- Use metadata-only catalogue reads while retaining full validation before mutations.
- Verify staging, commits, branches, remotes, historical diffs and protected worktree creation/removal.

**Completion gate:** From the installed app, open a real folder, complete two Codex coding turns, inspect/edit files, run checks, stage/commit in a disposable repository, quit and reopen successfully.

Claude qualification proceeds independently and remains required for the completed dual-provider product.

### Milestone 2 — Parallel development and expanded editor capabilities

**D — Independent agents and integration**

- Complete the installed journey with two independent conversations and Parallel agents switched off.
- Verify initial briefs and subsequent relevant updates, including truthful pending/delivered/acknowledged states.
- Exercise helper proposals, explicit dependencies and fair scheduling with the default three-process limit.
- Combine selected completed results in a separate candidate, run checks, review conflicts and apply once.
- Preserve destination edits and uncertain ownership across Stop/restart.
- After disposable acceptance passes, use CodeSwitchOS for one bounded change to its own codebase.

**E — Language, tasks and debugging**

- Verify installed JS/TS cross-file navigation, rename and diagnostics with unsaved buffers.
- Verify Problems, Output, terminal and task ownership across copy switching.
- Complete Node/TypeScript breakpoint, stepping, variables and source-map journeys.
- Qualify the existing local-crate Rust profile and present its limitations clearly.

**F — Real browser extensions**

- Upgrade the embedded editor’s extension services as described below.
- Qualify the actual released Prettier and YAML packages.
- Preserve existing themes, snippets, grammars and local VSIX lifecycle controls.

**Completion gate:** Demonstrate parallel coding, reviewed integration, language/debug tools and both real extensions in the signed application.

### Milestone 3 — Continuity and recoverable data

**G — Continuity, Skills and learning**

- Verify native provider resume and reviewed continuation in both provider directions.
- Ensure cross-provider continuation starts a new provider session with the approved checkpoint.
- Exercise approved Skill invocation, delivery receipts and revocation before queued execution.
- Complete one bounded live learning comparison, explicit promotion and rollback. Record the observed result without claiming general quality improvement.

**H — Backup and recovery**

- Implement complete backup coverage for legacy managed-work folders.
- Verify recovery-key dialogs, backup, restore, activation and reopening.
- Exercise wrong passwords, cancellation, interrupted operations and inactive-generation Trash.
- Keep restored historical execution fenced until its ownership is reconciled.

**Completion gate:** Recover conversations, acknowledged drafts and managed results in an isolated macOS account without changing the original store.

### Milestone 4 — Release qualification

- Resolve remaining usability and performance defects from the preceding milestones.
- Verify keyboard navigation, VoiceOver, resizing and the existing **900 × 640** minimum window.
- Validate installation and upgrade while preserving encrypted history and project selection.
- Produce a versioned artifact with source hashes, dependency versions, test results and signature evidence.
- Complete Developer ID signing, notarization and clean-machine installation when distribution credentials are available.

Public-release qualification does not block delivery of the local MVP.

## 3. Important implementation and interface changes

### Startup and Git

- Add explicit runtime readiness to editor recovery initialization and flushing.
- Retain the existing `GitHistoryPage` contract and cursor checks.
- Separate history and working-copy loading/error state.
- Add native metadata-only working-copy enumeration; retain project/copy/root-generation validation and existing mutation admission.

### Extension host

Use the maintained **Monaco VS Code API** service layer and browser-worker extension host inside the existing editor. Pin the API, editor alias and service packages to the **37.1.0** release family. Its documented integration supports worker hosting, package assets and service-backed editor models. [Integration reference](https://github.com/CodinGame/monaco-vscode-api)

- Initialize one service stack before editor creation; migrate models to service-backed references.
- Keep native files, saves, checkpoints and working-copy ownership authoritative.
- Preserve existing JS/TS/Rust providers and avoid duplicate language registrations.
- Replace `browserSource` with an immutable package descriptor and verified, package-relative asset loading.
- Carry package activation generation, working-copy binding and document version through requests and edit results.
- Apply formatting atomically to the current buffer; save through existing native conflict checks.
- Support package worker assets, including YAML’s language-server worker. Terminate all associated workers on disable, rollback or uninstall.
- Allow executable members up to 8 MiB for the qualified profiles; retain archive bounds and ordinary message limits.
- Verify the packaged Tauri worker/origin boundary before enabling the expanded profiles.

Initial compatibility targets:

| Extension | Supported behavior |
|---|---|
| [Prettier 12.4.0](https://github.com/prettier/prettier-vscode/releases/tag/v12.4.0) | Bundled formatter, document/range formatting, formatter selection and settings-driven options |
| [Red Hat YAML 1.24.0](https://github.com/redhat-developer/vscode-yaml/releases/tag/1.24.0) | Diagnostics, completion, hover and local/imported JSON-schema associations |

Use unchanged released browser entries and record their archive hashes. Prettier supplies YAML formatting. Project-installed Prettier plugins/config resolution and Node-only extensions remain outside this browser profile.

Keep automatic schema downloads and telemetry disabled. Resolve local schema references through bounded, copy-scoped reads.

### Backup compatibility

Introduce **backup format v3**, preserving v1/v2 readers.

- Authenticate separate coverage for `workspaces`, `peer-integrations` and `learning-evaluations`.
- Preserve source directories and historical records unchanged.
- Restore into a new sealed generation with authenticated source-to-restored-root mappings.
- Extend backup summaries with included root kinds and expose restored artifacts for read-only inspection.
- Include unassociated historical files; reject incomplete or changing captures.
- Do not recreate execution authority from restored paths.

## 4. Verification and acceptance

Use targeted regressions during implementation, an assembled signed build after each milestone, and a final combined regression pass.

Required scenarios:

- **Startup/editor:** delayed readiness, failed startup, exact checkpoint retry, crash recovery and newer external disk content.
- **Git:** no dirty-content hashing during history discovery; packed/shallow repositories, linked worktrees, renamed/deleted/binary files, conflicts and interrupted operations.
- **Providers:** real edit/check/follow-up/Stop/reopen for each provider; no duplicate execution after uncertain replies.
- **Agents:** independent awareness with spawning off, helpers with spawning on, cross-project isolation, recovery beyond 512 events and rejection of duplicate/reordered receipts.
- **Integration:** overlapping edits, destination drift, preserved user changes and interrupted application.
- **Extensions:** unchanged upstream entries, nested-worker startup, stale formatting rejection, copy isolation, tampered assets and complete deactivation.
- **Recovery:** current-only, legacy-only and mixed backups; old-format restore; interrupted activation; inspection after original paths disappear.

Measure graph loading on the same large dirty repository used previously. Target the first 100 commits within five seconds, record cold/warm timings, and confirm the interface remains responsive.

Routine installed tests use isolated verification profiles. Secure recovery tests use a disposable macOS account because recovery operations are intentionally disabled in verification profiles.

## 5. Ownership, tracking and defaults

Use one integration lead with **at most three specialist agents active**:

| Wave | Specialist packages | Integration lead |
|---|---|---|
| 1 | A — Providers; B — Editor/startup; C — Git | Shared interfaces, app wiring, installed MVP |
| 2 | D — Parallel agents; E — Language/debug; F — Extensions | Editor-service integration and assembled acceptance |
| 3 | G — Continuity/Skills; H — Data/recovery | Release qualification and remaining fixes |

Assign disjoint module ownership. Shared types, manifests and command registration go through the integration lead. Serialize native packaging and installed UI verification.

Update [PRODUCT_TRACKER.md](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/PRODUCT_TRACKER.md) and [IMPLEMENTATION_PLAN.md](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/IMPLEMENTATION_PLAN.md) during implementation. Each item records its owner, dependency, implementation status, installed acceptance, evidence and blocker.

Defaults:

- macOS/Apple Silicon and local repositories.
- Claude sign-in, a disposable recovery-test account and distribution credentials are external prerequisites for their respective gates.
- General Marketplace compatibility, Node-only extensions, broader debugging, full Rust dependency analysis and automatic learning proposals remain later enhancements.
- Completion requires observed installed behavior; component tests alone do not establish it.
