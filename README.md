# CodeSwitchOS

**Start here:** [Product decisions and delivery tracker](PRODUCT_TRACKER.md) · [Implementation plan](IMPLEMENTATION_PLAN.md)

A local-first coding application that combines an integrated editor/workbench with Claude Code and Codex conversations, native Git tools, and shared project context.

## Current summary · 5 October 2026

CodeSwitchOS remains **one React/Tauri application**. Monaco, Explorer/search, terminal, Problems/Output, language services, debugging, Git graph/worktrees and a defined local VSIX compatibility set run inside that app. The separate Code-OSS prototype was removed. Open VSX and general VS Code extension compatibility are excluded from this release.

**Normal flow:** open folder → edit or chat → inspect changes/checks → commit → continue. Planning and additional agents are optional. Independent conversations share project activity through the native scheduler and durable context; no permanent model supervisor or fixed two-worker team is required. Turning Parallel agents off prevents additional task proposals, while ordinary conversations retain shared awareness. Concurrent writable agents use independent repositories from a frozen saved-files baseline, with explicit dependencies and reviewed integration.

Implemented features and their verification are recorded in the [central tracker](PRODUCT_TRACKER.md):

- [Editor, language services and debugging](docs/verification/editor-language-20260926.md), [Git and independent working copies](docs/verification/parallel-git-20260926.md), and [compatible extensions](docs/extensions.md).
- [Provider sessions and shared context](docs/verification/provider-runtime-20260926.md), [reviewed learning evaluation](docs/learning-evaluation.md), and [encrypted backup/recovery](docs/verification/data-recovery-20260926.md).

Real Codex broker tests passed edit/check, native-session reopen, Stop and simultaneous independent conversations with shared decisions. An [intermediate signed app](docs/verification/installed-wave1-20260926.md) passed two Codex turns and native diff/staging checks. Claude login was installed-qualified, and both official accounts/model catalogues were reverified on September 30. The October 5 live Claude check now requires OAuth renewal; it failed before editing. Official Codex browser/device-code onboarding is implemented in current source, with synthetic native/UI verification; installed sign-in acceptance remains open. The separate `f77d748` candidate passed installed Codex edit/check and follow-up on 4 October; its live Stop returned an uncertain command result and retained the writer, so the full workflow gate remains open. [Current acceptance evidence](docs/verification/product-completion-20261004/codex-installed-baseline.json). Fresh complete provider journeys on one candidate remain open. Verified handoff activation and automatic failover are unavailable; Connections/GitHub and automatic learning remain later milestones. Final assembled-app, recovery-dialog, editor/plugin, accessibility/performance and release qualification remain separate gates; component tests do not establish those results.

## Historical component records

The dated records below retain their original scope and limitations. References to “current” builds, unavailable execution, fixed teams and old qualification totals describe their original dates, not the current architecture or delivery status. The summary above and [PRODUCT_TRACKER.md](PRODUCT_TRACKER.md) supersede them.

Exact completion of the original worker turn now immediately stops further replies and requests shutdown of its persistent App Server. The original completion is saved before its Stop notice; interrupted commits recover without replaying the turn. Effects remain Unknown and workspace ownership remains reserved pending reconciliation. [Verification](docs/verification/worker-completion-component-20260918.json) reproduced the bug on baseline code and passed **147 affected Rust tests**, including ten new regressions, strict affected Rust checks and formatting. Fixtures use the actual packaged runner with a synthetic provider child. This fix is included in the current debug bundle; native qualification remains **2/17**, and the first real worker journey remains unverified.

The [offline backup desktop workflow](docs/offline-backup-desktop.md) offers explicit startup choices, new encrypted database/blob backups, package inspection, restore into a new directory and original-attempt recovery. [Component verification](docs/verification/offline-backup-desktop-component-20260918.json) passed storage/native and frontend checks, strict Rust checks, formatting and TypeScript. This increment is included in the current debug bundle. Managed workspace images, key recovery, restored-store activation and real graphical/Keychain acceptance remain pending.

The [native team workspace](docs/native-team-workspace.md) now shows the selected saved conversation's supervisor, worker assignments, observed activity, questions and dependency inputs. Exact recipient navigation opens the existing scoped context inspector. [69 distinct frontend cases and TypeScript passed](docs/verification/native-team-workspace-component-20260918.json). This component is included in the current debug bundle; packaged GUI/provider verification remains pending, and qualification is unchanged.

[Original worker context refresh](docs/worker-context-reads.md) is also integrated with [120 distinct Rust cases, strict affected Rust checks and formatting](docs/verification/worker-context-reads-component-20260918.json). An opted-in original Codex worker reads newer scoped peer evidence and exact detail handles without another turn or changed artifact inputs. The connected fixture uses the packaged runner and a synthetic child; it establishes no real-provider qualification. This component is included in the current debug bundle; its real-provider journey remains unverified.

[Worker tool permissions](docs/worker-tool-scope.md) and [desktop controls](docs/worker-tool-scope-desktop.md) now support explicit save, replace, revoke, history and original-request recovery. Every positive reply remains bound to the original User decision and current saved scope. [Verification](docs/verification/worker-tool-scope-component-20260918.json) passed 105 distinct Rust and 93 frontend cases, strict affected Rust checks, formatting and TypeScript. This increment is included in the current debug bundle; native qualification remains 2/17.

[Journal-aware application recovery](docs/integration-application-journal.md) recognizes staged and added files from authenticated original observations, preserves user replacements and rejects changing journal evidence. [Component checks](docs/verification/application-recovery-component-20260918.json) passed; this increment is included in the current debug bundle. Inspection remains read-only, and complete production Apply remains unfinished.

[Explicit provider-history discovery](docs/provider-history-discovery.md) connects a selected Codex conversation to the existing preview and encrypted import workflow. The source chooser runs only on request; history remains an untrusted text projection with explicit omissions. [Component verification](docs/verification/provider-history-discovery-component-20260918.json) passed; this increment is included in the current debug bundle. Installed-provider and graphical acceptance remain unverified.

[Selected-directory Skills import](docs/skill-directory-import.md) now lets users choose a local skill folder, review its complete captured regular files and declarations, and use the existing encrypted bundle import/export workflow. [Component verification](docs/verification/skill-directory-import-component-20260918.json) passed; this increment is included in the current debug bundle. Native Skills execution and packaged graphical acceptance remain unfinished.

## Development

Run `pnpm progress` for the central delivery board. The commands below develop the existing CodeSwitchOS application. [Workbench development](docs/ide-development.md) describes the integrated editor and native services.

Prerequisites: Apple Silicon macOS 14+, Xcode command-line tools, Node.js, pnpm, and Rust 1.88 or newer. Install Rust using the [official installer](https://rust-lang.org/tools/install/). Desktop packaging follows [Tauri's setup](https://v2.tauri.app/start/create-project/). The locked dependency graph requires Rust 1.88; a newer stable compiler passing does not establish minimum-version compatibility. Install the separate minimum toolchain with `rustup toolchain install 1.88.0 --profile minimal` and run `pnpm check:rust:msrv` for the workspace/all-target compile gate. The selected compiler and exact source belong in each qualification record.

```sh
source "$HOME/.cargo/env"
pnpm install
pnpm desktop dev
```

The native application stores its encrypted database in its macOS application-data directory. Its database key is held in the user's Keychain. Unlock failure is surfaced as an error; there is no plaintext fallback. Provider credentials are not imported or copied.

For recovery on a fresh installation, quit the app and start directly in cold maintenance before opening a workspace:

```sh
open -n "$HOME/Applications/CodeSwitchOS.app" --args --recovery
```

This selects recovery before Keychain or database initialization. Import authenticates the recovery key against a backup and never replaces a different existing application key. [Recovery behavior and qualification](docs/verification/data-recovery-20260926.md).

For a browser-only preview:

```sh
pnpm dev
```

The browser preview uses memory and resets on reload. It is explicitly labeled and does not substitute for testing desktop persistence. The native app always uses Rust IPC.

## Historical check records and development commands

The build records in this section predate the 26 September summary. Current acceptance is tracked in [PRODUCT_TRACKER.md](PRODUCT_TRACKER.md); the commands remain available for development.

The [historical assembled debug bundle](docs/verification/application-recovery-main-build-20260918.json) includes journal-aware application recovery and all earlier integrated components. TypeScript/Vite and ARM debug packaging passed with 1,061 unchanged source inputs. Package signatures, macOS 14 metadata and exact relocated bytes passed inspection. Separate component verification passed **211 distinct Rust cases and 55 frontend cases**, strict affected Rust checks, formatting and TypeScript. The initial empty desktop test filter and prematurely started build preflight are preserved; the corrected IPC run and settled-source build passed. No GUI, provider journey or full functional suite was run for packaging; the signature remains ad hoc. Native qualification remains **2/17**, and the full beta remains unfinished.

[Explicit worker answers](docs/worker-input-answers.md) and [desktop controls](docs/worker-input-answers-desktop.md) are integrated after [162 distinct Rust cases, 83 frontend cases, strict Rust checks, formatting and TypeScript](docs/verification/worker-input-answers-component-20260918.json). An explicit User answer stays bound to its original live Codex request and exact saved intent; Stop, expiry, lost replies and unexpected worker exit preserve recovery state. The opt-in profile does not enable unqualified execution. This source component is included in the current debug bundle; live-provider qualification remains 2/17.

[Saved project conversations](docs/project-conversations-desktop.md) now support creation, switching and renaming with separate saved teams and plans. [Verification](docs/verification/project-conversations-component-20260918.json) passed 115 distinct Rust/native tests, 64 frontend tests, strict affected Rust checks, formatting and TypeScript. Original requests remain recoverable without restoring an older selection. The report retains the command namespace fix and test corrections. This source component is included in the current debug bundle; live provider execution and the full conversation/terminal milestone remain unfinished.

[Integration-check record and output ownership](docs/integration-check-inventory.md) is integrated after [76 distinct Rust tests, strict checks and formatting](docs/verification/integration-check-inventory-component-20260918.json). Expected encrypted output references are saved before publication; fresh check records retain their original project through Stop and navigation. Shared execution records remain application-owned. This source component is included in the current debug bundle; complete check execution, Apply and deletion remain unfinished.

[Candidate publication ownership](docs/integration-candidate-inventory.md) is integrated after [56 distinct Rust cases, strict checks and formatting](docs/verification/integration-candidate-inventory-component-20260918.json). The exact encrypted publication reference is retained before writing bytes, and fresh records preserve their original project. Historical inspection reports missing or unverifiable evidence. This supports recovery and ownership inventory; complete checks, final Apply and deletion remain unfinished. Included in the current assembled bundle below.

[Learning desktop controls](docs/learning-desktop.md) are integrated after [35 native and 86 frontend tests](docs/verification/learning-desktop-component-20260918.json), strict checks, formatting and TypeScript. The Skills Hub now supports preparing, staging, inspecting and recovering User-authored proposals. Saved proposals remain staged and unevaluated; evaluation, approval, activation and rollback are unfinished. A [focused accessibility follow-up](docs/verification/learning-accessibility-component-20260918.json) passed 50 cases and TypeScript: proposal rows now have distinct identities and successful explicit dismissals restore keyboard focus. The original test-worker startup failure is retained. Included in the current assembled bundle below.

[Worker questions](docs/worker-input-requests.md) now retain the original request and route bounded evidence to the approved supervisor and scoped context. [Verification](docs/verification/worker-input-requests-component-20260918.json) passed 140 distinct Rust tests, 44 frontend tests, strict checks, formatting and TypeScript. Original-request answering is integrated in the opt-in component above; live answered-request execution remains unverified. Included in the current assembled bundle below.

[Native worker record ownership](docs/native-dispatch-inventory.md) is integrated after [39 passing Rust/native cases, strict checks and formatting](docs/verification/native-dispatch-inventory-component-20260918.json). Fresh observations are attributed to their original project; historical acknowledgments retain their original behavior. [Staged learning core](docs/learning-proposals.md) is also integrated with [105 distinct functional passes and strict checks](docs/verification/learning-proposals-component-20260918.json). It saves User-authored proposals and original evidence for later evaluation. Learning desktop controls are integrated above; evaluation, approval and activation remain unfinished. Included in the current assembled bundle below.

The [integrated main code](docs/verification/native-learning-main-checks-20260918.json) passed strict orchestrator all-target/all-feature Clippy and formatting with 937 unchanged inputs. This compilation check did not rerun functional suites or rebuild the desktop bundle.

[Authentication reuse during integration checks](docs/integration-check-auth-reuse.md) is integrated after [50 distinct Rust tests, strict checks and formatting](docs/verification/integration-check-auth-reuse-component-20260918.json). It removes repeated authentication within one held storage gate while retaining fresh eligibility checks and independent historical validation. The shared file preserves supervisor observations. Its [combined main verification](docs/verification/check-auth-observations-main-20260918.json) passed five affected Rust cases, strict orchestrator checks and formatting with 923 unchanged inputs. One measured polling interval still exceeds the unchanged one-second policy, and the earlier interruption remains unexplained. Included in the current assembled bundle below.

[Supervisor check-command observations](docs/supervisor-check-observations.md) are integrated after [133 Rust/native and 157 frontend cases](docs/verification/supervisor-check-observations-component-20260917.json), strict affected checks, formatting and TypeScript. The background collector routes authenticated command outcomes to supervisor review; the UI shows a short outcome with its original evidence. These observations leave the candidate unvalidated. Complete required-check execution, descendant reconciliation and final Apply consent remain unfinished. Included in the current assembled bundle below.

The [required-check selection backend](docs/integration-check-selection.md) is integrated with [119 distinct passing Rust tests, strict checks and formatting](docs/verification/integration-check-selection-component-20260917.json). It preserves the complete User-selected order for an exact candidate and rejects superseded selections at dispatch. One initial process-test interruption remains unexplained after a diagnostic rerun passed. The [desktop controls](docs/integration-check-selection-desktop.md) are now integrated after [38 native and 68 frontend cases, strict checks, formatting and TypeScript](docs/verification/integration-check-selection-desktop-component-20260917.json). Users explicitly choose and order approved checks, recover saved choices and inspect current eligibility. Complete-check execution and final Apply consent remain unfinished.

The [background sync status correction](docs/verification/inbox-backfill-status-component-20260917.json) passed 13 frontend tests and TypeScript. Valid backfill progress now keeps counts and pending-work status visible. Included in the current assembled bundle below.

The [retained application journal](docs/integration-application-journal.md) is integrated after [102 distinct Rust tests](docs/verification/application-journal-component-20260917.json), strict orchestrator checks and formatting. Tests exercise real temporary-checkout effects, lost replies, Stop, restart, drift and encrypted historical reads. The verification retains 22 unchanged earlier passes and 80 final-source passes. Production Apply still requires complete checks, descendant reconciliation and exact final approval.

The [supervisor request backend](docs/supervisor-native-dispatch.md) and [application writer reservations](docs/application-execution-reservations.md) are integrated. Their [combined main check](docs/verification/supervisor-application-main-checks-20260917.json) passed 113 affected Rust tests, strict workspace checks and formatting. The newer [authenticated review-selection endpoint](docs/verification/supervisor-review-selection-native-component-20260917.json) passed 49 Rust tests, strict affected checks and formatting; all 451 native inputs matched main at that integration. The [supervisor desktop workflow](docs/supervisor-dispatch-ui.md) is now integrated after [78 frontend tests and TypeScript](docs/verification/supervisor-dispatch-ui-component-20260917.json).

The [journal history screen](docs/application-run-desktop.md) is integrated after [51 native and 98 frontend tests](docs/verification/application-run-desktop-component-20260917.json). [Dependency-change supervisor triggers](docs/supervisor-triggers.md) passed [89 Rust and 77 frontend tests](docs/verification/dependency-review-triggers-component-20260917.json). Both passed strict checks, formatting and TypeScript. History is read-only; dependency triggers preserve explicit review and do not establish completed checks or execution authority. The assembled workspace/build verification below also passed.

[Supervisor context reads](docs/supervisor-dynamic-reads.md) are integrated after [152 distinct Rust tests, including 36 new cases](docs/verification/supervisor-dynamic-reads-component-20260917.json), strict providers/orchestrator checks and formatting. The retained Codex session answers scoped team/evidence requests through its original owner and transport. Tests cover overlapping requests, exact reply receipts, Stop and revoked authority; live provider qualification remains outstanding.

The [historical assembled debug desktop bundle](docs/verification/learning-questions-candidate-main-build-20260918.json) includes worker questions, staged-learning controls and accessibility fixes, native/candidate ownership, required-check selection and supervisor command observations, alongside the earlier workflows. Strict workspace Rust checks, formatting, TypeScript/Vite, native packaging and seven architecture/signature checks passed with **969 unchanged source inputs**. All 5 relocated bundle files match the original build. This is an ad-hoc development build; functional suites were not rerun, and no new GUI or live-provider journey is claimed. The [previous bundle](docs/verification/context-history-main-build-20260917.json) remains historical evidence. Complete checks, final consent, production Apply and full beta qualification remain unfinished.

```sh
pnpm typecheck
pnpm --filter @codeswitchos/desktop exec vitest run --maxWorkers=1
pnpm build
node --test scripts/runner-packaging.test.mjs
pnpm rust build -p codeswitch-runner --bin codeswitch-runner
pnpm rust test --workspace --all-features -- --test-threads=1
pnpm rust clippy --workspace --all-targets --all-features -- -D warnings
pnpm rust fmt --all --check
```

The recorded assembled checks serialize test scheduling because parallel UI and runner fixtures hit timing failures on this host. Assertions and production deadlines are unchanged.

The assembled native-dispatch fixtures use the prebuilt private runner from the same Cargo target directory and a synthetic native child. Set `CODESWITCH_RUNNER_TEST_HELPER` to an explicit absolute helper path when needed. These tests perform no provider inference or authentication.

Read-only provider discovery:

```sh
pnpm rust run -p codeswitch-providers --example probe
```

Discovery invokes version commands only. It does not authenticate, change accounts, import history, or initiate model turns. An installed runtime is not an eligible execution binding.

Build the local macOS application:

```sh
pnpm desktop build
```

A local build includes the private runner and receives an ad-hoc bundle signature. It is not a Developer ID signed or notarized release. Distribution qualification remains open.

The native development wrapper adds the standard Rust tool location to its child process PATH and places macOS Cargo build artifacts in `~/Library/Caches/CodeSwitchOS/cargo-targets/<checkout-id>`. The ID is derived from the canonical checkout path: independent worktrees have separate caches, while nested commands and path aliases use the same cache. This avoids external-volume metadata failures and stale local-crate reuse between checkouts. `CARGO_TARGET_DIR` overrides the default; use a dedicated directory for candidate qualification. Existing caches are preserved, and no shell profile is modified.

Desktop compilation automatically builds and atomically stages the matching Apple Silicon runner as `codeswitch-runner-sidecar`. Use the wrapper for native checks and builds; direct Cargo desktop compilation requires prior staging. See [runner packaging](docs/runner-packaging.md) for supported flags, signature checks and runtime resolution.

## Layout

- `apps/desktop`: React UI and Tauri command broker.
- `packages/shared`: TypeScript IPC contracts.
- `crates/orchestrator`: state transitions, authority primitives, committed coordination service.
- `crates/storage`: SQLCipher persistence and app-owned encryption.
- `crates/providers`: provider event contracts, admission checks, runtime discovery and process lifecycle primitives.
- `crates/workspace`: independent repository snapshots and encrypted APFS lifecycle primitives.
- `crates/runner`: private action watchdog and bounded parent-side client.

Native services bind file operations, provider runs, context reads and Git operations to their original project and working-copy generation. Context distinguishes observed evidence, model reports, pending delivery and provider acknowledgment. Human editor/manual-terminal ownership is coordinated with agent and Git mutations; uncertain process effects remain fenced. Provider sign-in stays in the official runtimes. See [system architecture](SYSTEM_ARCHITECTURE.md) and [current delivery status](PRODUCT_TRACKER.md).

## Historical implementation baseline · 17–18 September 2026

The [earlier combined check](docs/verification/review-trigger-main-checks-20260917.json) passed strict workspace compilation/lint and formatting with **797 unchanged inputs**, including both components below. Their tests retain separate component evidence; the full suites and desktop bundle were not rerun.

The [saved application-review backend](docs/verification/application-review-component-20260917.json) is integrated after **62 distinct Rust tests**, strict checks and formatting. It persists exact review inputs and encrypted metadata, supports historical reopening and identifies incomplete data. The journal is integrated above; complete checks, final approval and production Apply remain outstanding. Desktop review controls are described below.

[Saved-review history discovery](docs/integration-application-review-history.md) now finds authenticated original requests after restart, with bounded pages and explicit issues for missing or replaced records. Its [50 targeted Rust tests, strict affected checks and formatting](docs/verification/application-review-history-component-20260917.json) passed. The [native saved-review controller](docs/integration-application-review-desktop.md) passed [39 targeted Rust tests and strict checks](docs/verification/application-review-desktop-component-20260917.json). Its [desktop workflow](docs/integration-application-review-ui.md) is now integrated after [113 distinct frontend tests and TypeScript](docs/verification/application-review-ui-component-20260917.json), including recovery from lost request, read and page replies. These components add no application authority or native qualification.

The [supervisor trigger pump](docs/verification/supervisor-trigger-pump-component-20260917.json) is integrated after **73 Rust / 11 frontend tests**, strict affected checks, formatting and TypeScript. Continuous inbox ingestion now records bounded supervisor review triggers, and desktop status separates historical triggers from pending scans. Explicit supervisor planning requests are integrated; qualified native model execution remains outstanding. This component and observation ownership are included in the current debug bundle above; their component evidence remains separate.

The [earlier verification with the latest full frontend run](docs/verification/retained-destination-plan-integration-20260917.json) passed **395 affected Rust tests**, **nine compile-fail documentation tests**, and the **full frontend suite: 810 tests across 62 files**. Strict workspace checks, formatting, TypeScript/Vite, the debug macOS build and eleven ARM, ad-hoc signature and relocated-bundle/helper checks passed with all 568 source/config/fixture/asset inputs unchanged. This was a scoped Rust run. The latest complete [Rust workspace snapshot](docs/verification/post-components-integration-20260917.json), with **1,623 Rust / 774 frontend tests**, predates the four additions verified below; overlapping test totals are not added together.

The later [project ownership inventory](docs/verification/project-deletion-inventory-component-20260917.json) is merged after **154 unique component tests** and strict affected checks. It tracks exact ownership and shared references across paged histories; project erasure remains unimplemented. This component is included in the complete application snapshot above.

[Exact candidate inspection](docs/verification/integration-candidate-inspection-component-20260917.json) is also merged after **92 unique focused Rust tests**, strict affected Clippy and a successful formatting correction. It exposes saved file sides and complete paged changes without reading live repositories. Desktop controls are integrated in the separate component below; complete combined checks, approval and working-tree application remain outstanding. This component is included in the complete snapshot above.

[Required-dependency context routing](docs/verification/dependency-inbox-component-20260917.json) is merged after **109 Rust / 76 frontend tests**, strict affected checks and TypeScript. It routes original updates only to the supervisor and affected consumer, preserving evidence and restart-safe deduplication. Refreshing a workspace to a newly selected dependency remains pending. This component is included in the complete assembled application check.

[Local-check execution](docs/verification/integration-check-execution-component-20260917.json) is merged after **129 unique Rust tests**, strict affected Clippy and formatting. Synthetic fixtures run the first exact approved command and preserve its real result. Production qualification, descendant reconciliation and complete combined-check execution remain unavailable.

[Candidate desktop inspection](docs/verification/integration-candidates-desktop-component-20260917.json) is merged after **14 native / 69 frontend tests**, strict desktop checks and TypeScript. Project diff exposes exact saved candidate changes and file sides. Final approval, application and the packaged journey remain pending. These components are included in the complete assembled application check.

[Skills ownership mapping](docs/verification/skills-inventory-component-20260917.json) is merged after **67 unique Rust tests** and strict checks. It retains all registry/history blob references across import, disable and rollback. Physical deletion and complete project coverage remain outstanding; assembled verification passed.

[Retained dependency sessions](docs/verification/retained-dependency-session-component-20260917.json) are integrated after **134 focused Rust tests, nine compile-fail examples and strict checks**. Original returned-Ready native/workspace owners and pending evidence remain available until Stop; legacy one-shot callbacks are preserved. Physical refresh and writer release remain outstanding. This component postdates the 1,623/774 complete snapshot and is included in subsequent assembled builds.

The [destination-preview core](docs/verification/integration-destination-component-20260917.json) is integrated after **121 Rust tests and strict checks**. It reads affected checkout paths and current Git metadata for an authenticated saved candidate, with frozen paging and explicit drift/collision findings. Its [desktop consumer](docs/verification/integration-destination-desktop-component-20260917.json) is integrated after **23 native / 105 frontend tests**, strict checks and TypeScript. This non-atomic preview grants no application approval. These components postdate the complete snapshot.

[Plan ownership mapping](docs/verification/plan-inventory-component-20260917.json) is integrated after **60 unique Rust tests** and strict checks. New plan records retain exact project ownership and original-source evidence; legacy receipts remain unchanged. Affected combined checks and the fresh build passed for these additions and retained sessions.

[Capture ownership](docs/verification/capture-inventory-component-20260917.json) and [project-check ownership](docs/verification/project-check-inventory-component-20260917.json) are integrated after **86** and **80 unique component tests** respectively, plus strict checks and formatting. They retain complete supported archive references and reject rolled-back project heads before fresh attribution. Their later [combined verification](docs/verification/ownership-capture-checks-integration-20260917.json) passed **112 distinct affected Rust tests**, strict workspace checks and formatting with **571 unchanged inputs**.

[Workspace-observation ownership](docs/verification/workspace-observation-inventory-component-20260917.json) is integrated after **125 distinct tests**, strict orchestrator checks and formatting. Expected blob references are saved before publication, so interrupted observations retain their original project and evidence mapping. This component is included in the current debug bundle above; its test evidence and source boundaries are recorded separately. Saved application reviews are integrated in the component above.

[Worker-artifact ownership](docs/verification/worker-artifact-inventory-component-20260917.json) and the [filesystem application primitive](docs/verification/candidate-application-component-20260917.json) are now integrated after **96** and **54** component tests respectively, with strict checks and formatting. The latter carries 55 earlier regression passes separately. Their [latest assembled verification](docs/verification/artifact-application-integration-20260917.json) passed **75 targeted Rust tests**, strict workspace checks, formatting, TypeScript/Vite, a fresh debug macOS build and **11 packaging checks**, with **575 unchanged inputs**. The 810-test frontend result retains its unchanged earlier evidence and was not rerun. The durable per-step journal is now integrated above; complete checks, descendant reconciliation and exact final user approval are still required before desktop Apply can be connected. Full recovery, ownership coverage and project deletion remain outstanding.

This snapshot includes [authenticated integration candidates](docs/integration-candidates.md) and the [actual-wire compiled-history hash correction](docs/verification/history-context-hash-component-20260917.json). Neither creates execution or review/application authority.

The rebuilt [native history fixture journey](docs/verification/history-native-ui-attempt4-20260917.json) passed restart, saved pins, compiled preview/exclusion, portable reimport with deduplication, and a fresh user-named Save with exact byte/hash readback. BOM/CRLF, Unicode and original provenance were preserved; all 18 project files stayed unchanged and the app made zero inference calls. Automatic provider-history discovery, native resume and delivery remain separate work.

The [integration-repository owner](docs/verification/integration-workspace-component-20260917.json) and [complete Skills registry](docs/verification/skills-hub-component-20260917.json) are now integrated after **87** and **33** scoped tests respectively, plus strict checks. The owner retains original resources and lifecycle exclusion for exact candidate preparation. The registry preserves complete bundles in quarantine, static dependency inspection and desired scoped approval/disable/rollback; effective enablement and execution stay false. [Desktop Skills controls](docs/verification/skills-desktop-component-20260917.json) are now connected after **30 Rust / 80 focused frontend tests**, strict desktop checks and TypeScript. The packaged Skills journey and native invocation remain outstanding. These components are included in the complete snapshot above.

A separate [product Codex initializer correction](docs/verification/codex-initialize-compatibility-component-20260917.json) requests only the fixed status-notification opt-out. Its 100 scoped tests and strict checks passed, without native/account/model calls or changes to the production parser, qualification recipe or profile digest; it is included in the complete snapshot.

A later combined run reproduced a truncated runner final result. The [delivery correction](docs/verification/terminal-delivery-component-20260917.json) passed 77 runner tests, the original failing canary and strict affected checks. The complete application rerun and fresh build passed; the packaged Skills journey is pending in the verified replacement bundle. [First-use dependency consumption](docs/verification/artifact-consumption-component-20260917.json) is integrated after 150 unique component/regression tests. Its [desktop controls](docs/verification/dependency-inputs-desktop-component-20260917.json) are integrated after 28 native and 97 focused frontend tests, strict checks and TypeScript. Mid-work dependency refresh and the packaged native journey remain pending. [V5 runtime diagnostics](docs/verification/outer-codex-app-server-v5-component-20260917.json) are integrated after 82 scoped tests, strict checks and a release build. Its single native attempt reached the fixed command but retained an EPERM spawn failure. The runtime follow-up was stopped by a security filter; the proposed policy change remains pending. No real supervisor/two-worker journey has been demonstrated.

The [combined main strict check](docs/verification/owner-skills-initialize-main-checks-20260917.json) passed compilation/lint and formatting with 461 unchanged source hashes. It did not rerun tests or build a desktop bundle; only the ordinary private runner was rebuilt/staged by the wrapper.

The official Codex [outer App Server V1 experiment](docs/verification/outer-codex-app-server-v1-component-20260917.json) failed restricted startup on an optional requirements-file check, after the direct helper control passed. The separately versioned [V2 follow-on](docs/verification/outer-codex-app-server-v2-component-20260917.json) passed 27 scoped tests but rejected the actual initialize user-agent/notification transcript; only initialize was written. The integrated [V3 correction](docs/verification/outer-codex-app-server-v3-component-20260917.json) passed 42 scoped tests and its example build, then initialized successfully in its single native run before rejecting an explicit empty system layer in `config/read`. No requirements or command/account/model RPC followed in V3. The [V4 layer adapter](docs/verification/outer-codex-app-server-v4-component-20260917.json) passed 62 example tests and strict checks; its sole native run passed the direct control but failed without retained restricted-stage evidence, leaving restricted launch/input/command/terminal states unknown. All negative outcomes remain retained; none establishes provider containment or qualification. Example harness counts are separate component evidence, not assembled workspace totals, and V4 postdates the combined strict check above.
Earlier components add [exact snapshot merging](docs/snapshot-merge.md) and an opt-in [outer-sandbox canary](docs/outer-sandbox-canary-v1.md). Their [combined main-worktree checks](docs/verification/merge-outer-canary-components-20260917.json) passed **206 scoped tests**, strict workspace Clippy and formatting. The first restricted launch aborted in the loader. A separately reviewed [V2](docs/outer-sandbox-canary-v2.md), adding only root-directory read access, passed the fixed read/write-open matrix and [19 component tests](docs/verification/outer-canary-v2-component-20260917.json). This demonstrates local fixed-helper feasibility; complete provider isolation remains unverified.

The previous [complete application report](docs/verification/experiment-controls-integration-20260916.json) records **1267 passing Rust tests**, **606 frontend tests across 41 files**, strict checks and a debug macOS build. It covers explicit experiment controls, runtime observation and signing support, and predates the new components. The [native GUI check](docs/verification/experiment-controls-native-ui-20260916.json) passed encrypted reopen, prerequisite-unavailable preparation, Stop/navigation retention and restart on that exact bundle.

Native qualification remains **2/17**. Actual signed Keychain/APFS acceptance, live supervisor/workers, artifact consumption/integration and the remaining product journeys are still required. See [implementation status](docs/IMPLEMENTATION_STATUS.md).
