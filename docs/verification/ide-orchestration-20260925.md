# IDE and development orchestration verification — 25 September 2026

> **Superseded separate-app prototype.** The user clarified that IDE features belong inside the existing CodeSwitchOS React/Tauri app. The commands and results below describe the earlier Code-OSS experiment, not current product delivery. See the [central tracker](../../PRODUCT_TRACKER.md) for the corrected scope.

## Scope and result

This increment adds a Code-OSS workbench integration, a headless native service, simple IDE conversation controls, Git history/worktree inspection, and durable development tasks with shared context. The existing React/Tauri app remains available. The [central tracker](../../PRODUCT_TRACKER.md) owns delivery status; the [development guide](../ide-development.md) describes builds and process boundaries.

The source and a standalone packaged workbench passed actual extension-host checks for editing, saving, search, Source Control, terminal creation and conversation-panel activation. A disposable local VSIX passed installation, listing and removal. Component tests passed as recorded below. Subsequent visual inspection found remaining upstream chat controls and a cramped sidebar conversation; their UI corrections and a fresh package are in progress. These results do not establish a complete IDE release, live provider acceptance or product-driven parallel development.

## Tested configuration

| Item | Configuration |
| --- | --- |
| Platform | Apple Silicon macOS; packaged product minimum set to macOS 14 to match the native bridge |
| Code-OSS | Tag `1.139.0`, commit `2242ebbb54efeeb0129e08e919e7e8d43033cd83` |
| Workbench Node | `24.18.0`, matching upstream `.nvmrc`; cached official archive verified against its published SHA-256 list |
| Extension | `codeswitchos.codeswitchos-workbench`, built from `apps/ide-extension` |
| Native transport | `codeswitch-ide-service --stdio`, versioned JSON-lines requests and correlated responses |
| Extension catalogs | No Open VSX or Microsoft Marketplace integration in the standalone product |
| Provider calls in this verification | Zero live model turns |

The source checkout, Node runtime and build outputs reside in the local CodeSwitchOS cache. No global Node installation, normal VS Code profile or pre-existing desktop installation was replaced during these checks.

## Component evidence

| Area | Result and scope |
| --- | --- |
| Build/preparation scripts | **26 cases passed**: twelve pinned Code-OSS patch cases, two launcher/product cases and twelve native-runner packaging cases. Includes repeatability, refusal of unexpected upstream edits, provider-independent startup, gallery exclusion, local extension removal, argument boundaries and interrupted helper preparation. |
| IDE extension | **27 cases passed**, plus TypeScript compilation. Covers fragmented/out-of-order bridge replies, malformed responses, bounded requests, uncertain-send persistence without replay, draft retention on proven rejection, stale/cross-project replies, failed folder switches, trusted local workspace checks, dirty buffers, Git graph/worktree parsing and orchestration message validation. Git fixtures include a packed repository and a linked worktree. Additional layout regressions cover one composer, Chat/Code/Split/Compact transitions, restored drafts/task forms, asynchronous send scope, pending-send/Stop sharing and disposed listeners. |
| Native service and facade | **10 cases passed**. Covers bounded protocol handling, storage-free health, project binding and native service behavior. The compiled extension client also reached the actual native executable's `health` endpoint without opening storage or starting a provider. |
| Core direct-chat regressions | **12 cases passed**, including three new execution-snapshot race cases described below. |
| Native direct-chat regressions | **15 cases passed** with parallel test execution and owned synthetic provider children. |
| Existing execution/supervisor integration | **21 cases passed** against the changed execution boundary. |
| Development orchestration | **13 focused cases passed** for durable scoped task graphs, dependency validation/readiness, bounded scheduling, shared-context reads, stop/restart fences and original-owner reporting after project navigation. |
| Rust lint/build | Native service build and affected strict Clippy checks passed, including the bridge across all targets and the orchestrator library. An expanded orchestrator all-targets lint check encountered existing unused helpers in `tests/admission/worker_context_reads.rs`; no full-workspace lint pass is claimed. |
| Source workbench compilation | `compile-client` passed with zero errors after the initial provider/bootstrap and local-VSIX corrections. The later agent-host patch and final standalone build are recorded separately below. |

These are scoped batches, with overlap between current and earlier direct-chat regressions. Counts are not added into a full-product total. Native test cases use disposable stores and synthetic providers; they are not evidence of a live signed-in model completing a task.

### Execution-snapshot race correction

A native parallel regression exposed a read crossing a writer's admission or completion commit: the execution projection and its separately loaded authenticated companion records could represent different moments. This caused a false authentication failure.

`ExecutionAuthority::snapshot` now compares the complete projection before and after companion authentication and retries a changed observation up to four times. Comparison includes presence, value, revision and core metadata. A stable authentication failure remains an error; persistent churn returns `StaleRevision`. Deterministic regressions cover admission/completion crossing, bounded retry under repeated changes, and a forged companion under a stable projection. The fix adds no nested store lock and grants no new writer authority.

### Native process and artifact checks

- The bridge `health` response exposed the expected project/chat/orchestration capabilities through the compiled TypeScript client.
- A health-only process handled SIGTERM and exited in approximately 0.045 seconds without stderr, storage access or provider launch.
- The verified debug bridge had SHA-256 `a5675ed0c93a725aef5b6e8f27ce56af32d26e33c410c94d25f5551b7e36eaef` and size 43,386,408 bytes. The native executable inside the final standalone bundle matched that SHA-256.

## Actual source-host checks

The harness used an owned temporary Git project and a separate workbench profile. It invoked workbench APIs inside the running Code-OSS extension host; these were not browser mockups or unit-test substitutes.

All six recorded areas passed:

1. Extension activation.
2. Workbench command registration.
3. TypeScript language detection, editing, dirty state and saving.
4. Search and Source Control panel commands.
5. An integrated terminal process.
6. Focusing the CodeSwitchOS conversation view.

Evidence: `/tmp/codeswitch-ide-smoke-9x18r4/smoke-result.json`, with the explicit zero-model-turn and acceptance limits in `detail.json`; host log at `/tmp/cs-ide-XNZE3T/host.log`. This source check preceded the final local-VSIX and cloud-agent-host guards. A subsequent packaged-host result is recorded below.

The current smoke harness explicitly configures a nonexistent native bridge path so future host runs cannot open the real encrypted store or launch a provider. Only the generated test fixture bypasses its interactive workspace-trust dialog; the normal launcher retains trust checks.

## Local VSIX lifecycle

A locally generated, inert theme extension, `codeswitchos-fixtures.local-theme-fixture@0.0.1`, was tested in `/tmp/cs-vsix-wqi0gfqa`. Its dedicated profile and extensions directory were separate from the user's installed extensions.

The final source-host CLI sequence passed all five steps with exit code zero: remove the previous fixture, install its local VSIX, list it with its version, uninstall it, and confirm the final list is empty. No online extension catalog was used. This demonstrates local package management for that fixture; it does not establish compatibility for arbitrary language servers, debuggers, native extensions or licensed proprietary packages. Extension disable/enable and a broader compatibility matrix remain separate acceptance work.

Evidence: `/tmp/codeswitchos-vsix-final-20260925.json`. The prior failed removal is retained in `/tmp/codeswitchos-vsix-verification-20260925.json`.

## Problems found and corrections

| Observation | Correction / remaining check |
| --- | --- |
| The pinned checkout encountered a globally configured Git LFS filter without a `git-lfs` executable. | Preparation disables that filter for its own pinned clone. The user's repository and global configuration are unchanged. |
| A long temporary profile exceeded the macOS Unix-socket path limit. | Host fixtures now use short `/tmp/cs-ide-*` profiles. The corrected source-host run passed. |
| Upstream onboarding/accounts assumed a bundled default cloud chat provider. | Pinned transformations preserve dependency injection while supplying provider-free account/onboarding behavior. The source-host run passed. |
| Local VSIX removal dereferenced an absent default provider. | Guarded extension-pack removal and deprecation handling; the full local lifecycle subsequently passed. |
| Packaging attempted a Copilot SDK shim despite the provider being excluded. | Provider-specific SDK/shim compilation is skipped when the product has no default chat provider. Final packaging passed, with no Copilot extension folder in the bundle. |
| The upstream cloud agent-host contribution registered eagerly in an unconfigured product. | A tenth pinned patch retains lazy dependency registration without eagerly starting that host. The related script regression and packaged-host check passed. |
| A failed folder switch could retain the previous native project binding. | The extension detaches the old scope before opening the new folder and discards late scoped replies; regression passed. |
| A known pre-admission rejection could leave an unsent draft fenced as uncertain. | Native `not_accepted` is emitted only when the matching receipt is proven absent; the extension retains the draft and clears that known-rejected receipt. Other failures remain uncertain. |
| Initial standalone metadata still advertised an older macOS minimum and an upstream issue destination. | Final artifact inspection confirmed macOS 14 and the absence of the upstream report-issue URL. |
| Visual inspection still showed upstream Chat/Copilot controls, and the sidebar conversation was cramped. | Further provider-UI hiding and central conversation/split-layout changes are in progress. They require a fresh package and visual check. |

## Standalone and graphical acceptance

| Check | Status |
| --- | --- |
| Branded Apple Silicon package after the first ten pinned patches | Passed; packaging command exited zero, log completed at 19:44 local time. Later UI corrections need a fresh package. |
| Bundled extension/native-service identity and product metadata in that package | Passed; branded `CodeSwitchOS IDE`, macOS minimum `14.0`, bridge SHA-256 matches the tested binary, no gallery/default-chat/report-issue configuration or Copilot extension folder |
| Packaged extension-host editing/terminal/conversation check | Passed all six areas against that package's bundled extension; explicitly unavailable native bridge prevented storage/provider access |
| Stable-path installation, signing and notarization for the new IDE | Not established by this increment's source-host checks |
| Visual inspection, minimum window, keyboard/accessibility and layout persistence | Initial access was blocked by the locked Mac. After unlocking, the welcome/panel inspection found the UI issues above; full visual acceptance remains pending. |
| Live signed-in Codex edit, follow-up, Stop and reopen in the IDE | Attempted through the signed bridge; project open timed out while macOS SecurityAgent was active. User approval requested. Zero model turns were submitted; live acceptance remains pending. |

The package path is `~/Library/Caches/CodeSwitchOS/code-oss/VSCode-darwin-arm64/CodeSwitchOS IDE.app`. The successful packaged-host evidence is `/tmp/codeswitch-ide-smoke-P5H5RH/smoke-result.json`, with `detail.json` confirming the bundled extension path, packaged distribution and zero model turns; its profile log is `/tmp/cs-ide-cV830S/host.log`. This result predates the central-conversation and remaining provider-UI corrections. It does not establish signing, installation, visual acceptance or a live provider journey.

## Product boundaries still open

- Workbench settings/extensions are isolated, but the native bridge deliberately reuses the existing encrypted application data and application lock. The current desktop app and another independent bridge cannot own that store concurrently. A multi-window native broker remains unfinished; opening another worktree window does not solve that restriction.
- The IDE conversation uses the existing Codex direct-chat path. Claude direct chat, native provider-session resume, broader runtime negotiation and inline provider questions/permissions remain unfinished.
- The Agents board persists real tasks, dependencies, providers, context and stop requests. Scheduling claims do not launch providers or grant write authority. A parallel runtime dispatcher, automatic peer-context delivery, lead-agent delegation and product-driven self-development acceptance remain unfinished.
- Dirty-buffer admission checks and Stop-on-dirty behavior reduce editor conflicts. They do not atomically coordinate all editor, terminal, Git, extension and external-process writes. Comprehensive writer coordination remains required.
- Git history is a read-only text graph, and worktree support currently selects existing linked working copies. Full graph interaction, worktree creation/removal and coordinated lifecycle recovery remain unfinished.
- Conversation drafts and unsaved task/context forms use local workbench workspace/webview storage; they are separate from encrypted native conversation history.
- Existing worker/supervisor qualification gates, encrypted-history reopen, recovery, distribution signing/notarization and complete live journeys are not satisfied by these component tests. Implementation subagents in the current Codex session are not CodeSwitchOS product workers.

## Local evidence locations

The summarized results above are retained here because temporary logs are machine-local and may be removed. Reproducible test/build entrypoints live in the repository; no credentials or model transcripts are copied into this record.

- `/tmp/codeswitchos-ide-scripts-20260925.log`: final 24 script cases.
- `/tmp/codeswitchos-ide-tests-20260925.log`: 22 extension cases and an earlier overlapping 11-case script run.
- `/tmp/codeswitchos-ide-workbench-final-20260925.log`: source-client compilation before the tenth patch.
- `/tmp/codeswitchos-vsix-final-20260925.json`: successful local package lifecycle.
- `/tmp/codeswitch-ide-smoke-9x18r4/smoke-result.json`: source-host workbench result.
- `/tmp/codeswitchos-ide-package-final-20260925.log`: successful final packaging.
- `/tmp/codeswitchos-ide-packaged-smoke-20260925.log`: successful packaged-host check before the subsequent UI corrections.

Local signing was additionally exercised with the existing Apple Development identity. Complete nested-bundle and native-service strict verification passed; app identifier `com.codeswitchos.ide`, native-service identifier `com.codeswitchos.ide-service`, Team ID `7D2Z6K22QN`. This does not establish notarization or Keychain acceptance. Final post-layout signing is recorded in the completion table once rerun. Live-attempt record: `/tmp/codeswitchos-ide-live-20260925.json`; owned fixture `/tmp/codeswitch-ide-live-4z7trp8p`.
