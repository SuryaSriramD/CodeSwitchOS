# CodeSwitchOS — product decisions and delivery tracker

Updated: 1 October 2026

**This is the central record of scope, decisions, implementation progress, open questions and verification.** Update this file when work starts, scope changes or evidence arrives. The [implementation plan](IMPLEMENTATION_PLAN.md) describes the design; dated records retain detailed test evidence. Source specifications are preserved. This tracker records decisions and outcomes, not private credentials or raw model reasoning.

## Approved core beta, connectivity and learning delivery — 29 September 2026

Implementation of the approved six-milestone plan is active. Deliver the core beta before connectivity, then learning. Keep implementation, automated verification, installed acceptance and public distribution separate. The installed September 28 UI is complete; Claude subscription sign-in and model discovery passed September 27. Older signed-out/locked-Mac entries below remain dated evidence. The backup was independently inspected and exact-candidate cold recovery passed. Installed Codex editing, checks, follow-up, one-time permission, diff review and local commit passed, but Stop left an orphan command. The Mac locked again before reopen acceptance; an unlock request is pending. Full Claude coding, verified handoff and final release acceptance are still open.

| ID | Deliverable | Current state | Exit evidence |
| --- | --- | --- | --- |
| CORE-BASELINE | Preserve current source on `codex/core-beta`; reconcile status; reproducible source/commit/dependency/artifact evidence | Checkpoint `53c85dd` preserved; integration through `690d00b` and cold-recovery fix `1fdef02` committed locally. Schema-2 provenance and schema-4 compatibility fence integrated; replacement candidate built, signed, staged and attested; two unresolved orchestrator failures keep native qualification open | [Current integration/candidate evidence](docs/verification/core-beta-20260930.md); [baseline and retained failures](docs/verification/core-beta-20260929.md) |
| CORE-PROVIDERS | Both providers: folder → edit/check → follow-up/permission → Stop → diff/commit → reopen/resume | Candidate pins Claude 2.1.283 and records actual Bash output. Both accounts/model catalogues passed fresh no-inference checks; installed Codex edit/check/follow-up/permission/diff/stage/commit passed; Stop failed with an orphan command. Source repair `03c0677` passed nine focused cases, the assembled desktop suite (461 passed, ten ignored), strict Clippy and formatting. Fresh build approval is pending after two automatic-review timeouts; fresh-candidate Stop/reopen and full Claude acceptance remain open | [Provider qualification scope](docs/verification/provider-qualification-20260929.md); same-candidate installed journeys still required |
| CORE-HANDOFF | Native evidence checkpoint, read-only destination verification and guarded writer activation | Checkpoint/lifecycle/receipt recovery integrated; 15 affected native regressions passed. Activation remains unavailable pending containment, spending admission and verifier authorization | [Verifier boundary and blockers](docs/security/handoff-verifier-approval-20260929.md); no live handoff or continuation benchmark pass claimed |
| CORE-FAILOVER | Project opt-in, confirmed usage-limit fallback in either direction, one alternate attempt | Saved policy and UI implemented; enabling is refused in this build; automatic dispatch remains unfinished | Depends on CORE-HANDOFF and an eligible account/spending binding; no replay or changed billing mode |
| CORE-QUALIFY | Editor/Git/services/extensions/agents/recovery/accessibility/performance/upgrade and distribution | Frontend 2,004 passed/one skipped, strict Clippy passed, and real Prettier/YAML passed nine source-browser phases per engine. Cold-recovery desktop suite passed 452/10 ignored; replacement signed candidate staged. Two orchestrator failures remain under investigation; backup creation and separate inspection passed; exact-candidate cold recovery passed; both complete installed provider journeys remain open; first mixed-history attempt rejected exFAT lock permissions before seeding; APFS retry hit the unchanged 45-minute setup limit at 9,918 events / 3.79 GB; no timing metrics | [Current results and remaining acceptance](docs/verification/core-beta-20260930.md), [performance workload](docs/verification/mixed-project-performance-20260929.md); source-Vite evidence is not production-dist or signed-app acceptance |
| CONNECT-GITHUB | Shared connections, asynchronous MCP tools, scoped Keychain token and approved issue-to-draft-PR workflow | Planned; after core beta | Both providers, revocation, cancellation and unknown-write reconciliation |
| RECALL-LEARNING | Searchable ordinary-chat evidence and restricted automatic proposals | Planned; after connectivity | Idempotent indexing, isolated retrieval, capped reviews, explicit evaluation/promotion/rollback |

Confirmed defaults: automatic failover is off until project opt-in; GitHub remote writes require review of the concrete branch/commit/PR; learning is off until project opt-in and limited to three reviews per rolling 24 hours, with one background reviewer across the app. Unknown charge exposure blocks unattended inference. No public push, merge, automatic learning promotion, additional connector, remote execution or broad extension compatibility is implied.

One integration lead owns shared contracts, migrations, packaging and installed UI. At most three specialists work in separate writable checkouts. Record external prerequisites when actually observed; account availability, disposable recovery account, GitHub test repository and distribution credentials do not substitute for acceptance evidence.

Additional open requirements found during implementation:

- The native source runner's process-group cleanup and EOF do not prove all descendants have stopped. A real escaped-descendant fixture verifies this limitation. No current `ContainedEffects` producer exists; unknown source effects remain ineligible for handoff.
- Verifier inference needs native spending admission before any runtime/account startup. The proposed authenticated containment profile was rejected by automatic approval review; [explicit boundary approval](docs/security/handoff-verifier-approval-20260929.md) remains pending.
- The global direct-chat journal and its new snapshot references lack complete project-deletion inventory attribution. Backup includes the encrypted blobs, but deletion/retention coverage is not complete.
- Activity writes retain full historical registries in each command receipt. The unchanged 10,000-event debug benchmark hit its 45-minute setup limit at 9,918 events and 3.79 GB of database files; measurement never began. A compact receipt change was rejected by automatic approval review and remains unapplied pending [explicit durable-format approval](docs/security/activity-receipt-approval-20260929.md).
- Final release/recovery acceptance still needs the designated disposable macOS account. GitHub publication qualification needs the designated test repository and native token setup after core gates. Developer ID/notarization credentials remain a separate public-distribution prerequisite.

September 30 integration: commits `d1c6356`, `6183c47`, `690d00b` and `1fdef02` checkpoint handoff receipt recovery, schema-4 compatibility, lint repairs and the installed cold-recovery startup fix. Final frontend 2,004 passed/one skipped; desktop native 452 passed/10 ignored; other native crates 777 passed/five ignored; orchestrator integration 377 passed/one ignored; nine final doctests passed. TypeScript, strict Clippy, formatting, packaging, IDE services and browser extension fixtures passed with their documented scopes. The original orchestrator unit run remains failed: 1,280 passed, two failed, one ignored. Both failures passed isolated and three additional quiet exact reruns each, but no source fix or clean assembled pass is established. The exact replacement candidate is built, development-signed, staged and attested; previous bundle preserved and verified. The old app's explicit recovery entry successfully created a schema-3 pre-upgrade backup with publication-time authentication. Independent package inspection and exact-candidate cold-recovery revalidation passed. The old normal workspace reopened intact and was quit; the candidate isolated Codex profile has opened its disposable folder. Both complete installed provider journeys remain open. No normal store was migrated. [Current evidence and exact artifact](docs/verification/core-beta-20260930.md).

## Rounded workspace frame — 28 September 2026

Match the supplied Codex reference with rounded outer corners on both sides and a 6px right/bottom inset. The rightmost visible pane owns the right corners; internal pane seams stay straight. Narrow drawers and their backdrops respect the same frame. Keep resize handles outside content clipping and preserve all mounted workspace owners.

| Work ID | Owner | Dependency | Implementation | Installed acceptance / evidence |
| --- | --- | --- | --- | --- |
| UI-WORKSPACE-CORNERS | Integration lead; browser verification specialist | Existing Codex shell and atomic appearance correction | Delivered in the shared shell CSS; light/dark, open/closed sidebar, docked tools and narrow drawers | 28 WebKit cases passed. Final development-signed `24f11cfe80d0` installed with c26 rollback preserved; native reopening restored Dark/project/sidebar/provider settings and confirmed right corners and aligned footer. Native Dark README rendering accepted with user confirmation; Light-editor transition not rechecked. [Evidence](docs/verification/workspace-corners-20260928.md). |

## Composer footer and appearance — 27 September 2026

The latest reference places model/effort and Send together at the lower right of the rounded composer, with project/working-copy context in an attached strip below. Implement this structure in both no-project and selected-project chats. Add Light, Dark and System appearance with persisted selection, live system updates, native window styling, and coordinated default editor/terminal colors. Preserve active owners, drafts, buffers and provider settings; explicit extension themes remain available.

| Work ID | Owner | Dependency | Implementation | Installed acceptance / evidence |
| --- | --- | --- | --- | --- |
| UI-COMPOSER-APPEARANCE | Composer specialist; theme/editor specialist; browser verification specialist; integration lead | Existing Codex shell, model picker and editor services | Delivered: attached footer, compact right toolbar, Light/Dark/System palette, atomic theme changes and packaged editor-asset repair | 95 focused tests; 84 browser cases, four continuity journeys and 22 palette changes passed. Native c26 verified atomic switching/footer/Ultra; final `24f11cfe80d0` passed TypeScript/build, 10-asset checker, signature and unchanged-CSP WebKit retrieval, then installed/reopened with Dark/settings retained. Native Dark editor accepted via AX/canvas inspection and direct user text-visibility confirmation; no file edits/provider prompts. Native Light-editor transition and broader qualification remain separate. [Evidence](docs/verification/composer-appearance-20260927.md). |

## Claude sign-in flow — 27 September 2026

The signed-out composer offered Refresh and a CLI instruction but no way to initiate authentication. Add an explicit official subscription sign-in flow with retained progress, browser reopening, manual-code fallback, cancellation/retry and automatic connection/model refresh. The installed Claude Code 2.1.278 runtime is connected through its official subscription authentication. Credentials remain with the official runtime; no API-key or Console billing fallback is introduced.

| Work ID | Owner | Dependency | Implementation | Installed acceptance / evidence |
| --- | --- | --- | --- | --- |
| AUTH-CLAUDE-LOGIN | Native authentication specialist; conversation UI specialist; verification specialist; integration lead | Official Claude Code runtime and existing provider status/model contracts | Implemented retained native login, composer sign-in, cancellation/code fallback and immediate cache invalidation | 78 frontend tests, 14 native regressions, TypeScript and both browser-engine suites passed. Signed update installed; live login reached connected, official subscription status verified, model catalogue loaded and quit/reopen passed. [Evidence](docs/verification/claude-login-20260927.md). |

## Codex-style model picker — 27 September 2026

**8:49 PM motion reference:** the recording supersedes the static track treatment. Regular supported efforts use green labels, a partial green fill and fixed tick marks. Ultra introduces a right-to-left teal/purple wash, drifting particles and a brief thumb sparkle. The white thumb and fill glide together; the open trigger reads **Select effort**. Keep the application's light theme, native effort identifiers, keyboard controls and reduced-motion fallback.

| Work ID | Owner | Dependency | Implementation | Installed acceptance / evidence |
| --- | --- | --- | --- | --- |
| UI-EFFORT-MOTION | Integration lead; conversation tests; browser verification | UI-EFFORT-SLIDER and the supplied recording | Implemented normal/Ultra motion states, synchronized fill/thumb, compact opening transition and static reduced-motion presentation | 63 targeted tests, TypeScript, 24 Chromium/WebKit screen cases and eight slider/motion journeys passed. Final signed update installed; native High/Ultra visuals, keyboard, reset, Escape and reopening passed with Astra/Ultra restored. [Motion evidence](docs/verification/effort-motion-ui-20260927.md). |

**6:42 PM reference correction:** the requested effort control is a compact slider card: centered effort, model link beneath, lightning icon and reset, with a mint-to-purple track and white thumb. The model catalogue is a second view. Preserve the application's light appearance.

| Work ID | Owner | Dependency | Implementation | Installed acceptance / evidence |
| --- | --- | --- | --- | --- |
| UI-EFFORT-SLIDER | Integration lead; conversation test specialist; UI validation specialist | Runtime model capabilities and retained settings | Implemented discrete supported-effort slider, provider-default reset and model subview; no provider execution changes | 60 targeted tests, TypeScript and Chromium/WebKit (20 visual scenarios + four interaction journeys) passed. Final signed update installed. Native reset, pointer-to-keyboard slider use, Escape, model subview and restored Astra/Ultra preference verified. [Evidence](docs/verification/effort-slider-ui-20260927.md). |

| ID | Owner | Dependencies | Implementation | Installed acceptance / evidence |
| --- | --- | --- | --- | --- |
| UI-MODEL-PICKER | Conversation specialist + integration lead; UI verification specialist | Existing discovered provider catalogue, retained settings and launch validation | Implemented: one model/effort trigger, discovered model descriptions, provider tabs and supported efforts in a viewport-clamped popup | 56 targeted tests, TypeScript, eight browser scenarios and two interaction journeys passed. Signed update installed; real Codex catalogue, model/effort selection, Escape and preserved Astra/Ultra preference verified. First launch was slow (~90s), retained as startup-performance follow-up. [Evidence](docs/verification/model-picker-ui-20260927.md). |

## Skills Hub visual repair — 27 September 2026

| ID | Owner | Dependencies | Implementation | Installed acceptance / evidence |
| --- | --- | --- | --- | --- |
| UI-SKILLS-LIGHT | Integration lead; UI verification specialist | Existing Skills import/approval and learning owners | Implemented: removed inherited dark panels; light import/review/learning cards, readable text, responsive fields and concise disclosures | 79 existing tests, typecheck and six browser scenarios passed; signed build and relocated signature passed. Installed and verified: startup retained the existing project; Skills Hub screenshot and accessibility tree show the approved light design. App left on the corrected screen; previous bundle preserved. [Evidence](docs/verification/skills-ui-20260927.md) |

## Current UI refinement — Apple-inspired Codex layout (27 September 2026)

The user's latest screenshot replaces the earlier visual baseline. [Design decisions and sources](docs/apple-ui-design.md) preserve the reasoning in one place. A slim application rail now navigates app destinations; Code/Changes/Agents/Context remain scoped to the workspace toolbar. The former duplicated VS Code Activity Bar is not restored.

| ID | Owner | Dependencies | Implementation | Acceptance / evidence |
| --- | --- | --- | --- | --- |
| UI-APPLE-SHELL | Integration lead + shell specialist | Existing project receipts and retained owners | Implemented: 46px app rail, 44px shared toolbar, native overlay title bar, refined sidebar and editor panes | 15 app/menu tests and 14 navigation/splitter tests passed; installed toolbar, project selection, editor/Chat/Code, draft retention and reopen passed |
| UI-APPLE-CHAT | Conversation specialist | Existing composer/provider contracts | Implemented: 15px system type, readable code blocks, pale-green messages, project/copy chips and refined composer | 47 conversation/Markdown tests passed; wide/minimum browser review passed; installed unsent draft preserved through panel changes |
| UI-APPLE-ACCESS | Verification specialist + integration lead | Assembled shell | Implemented: keyboard rail/menu access, focus return, direct resizing, reduced motion/transparency/contrast treatments | 31 packaging checks passed; 18 browser screens, 2 interaction journeys and 4 accessibility profiles passed; signed app installed |

The signed update is installed at `/Users/suryasriramduvvuri/Applications/CodeSwitchOS.app` and the previous bundle is preserved for rollback. [Artifact, screenshots and observed installed acceptance](docs/verification/apple-codex-ui-20260927.md). Source: `72e4eea8df66`; CDHash: `030754f80afbc1fbb7bd341bfee3690ee62dd750`. Full VoiceOver and the broader live provider/Git/recovery/release gates remain separate. Prior UI evidence below records the earlier candidate and remains historical.

## Earlier UI redesign — Codex-style CodeSwitchOS (27 September 2026)

The approved visual baseline is the user's Codex screenshots. The existing React/Tauri app retains CodeSwitchOS branding, encrypted storage, official provider authentication and independent-agent context. This supersedes the permanent Activity Bar and stacked headers. Earlier milestone evidence below remains scoped to its recorded source/build.

| ID | Owner | Dependencies | Implementation | Installed acceptance / evidence |
| --- | --- | --- | --- | --- |
| UI-SHELL | Shell/navigation specialist + integration lead | Existing project selection receipts; lightweight chat catalogue | Implemented: one project sidebar, independent project groups/title search, one header, right tool panes, layout migration | 18 browser scenarios passed at wide/minimum size; Code-only title follow-up passed. Installed interaction blocked by locked Mac |
| UI-COMPOSER | Conversation specialist | Existing retained-run owner; model contracts | Implemented: Markdown/code copy, project/copy strip, provider/model/effort controls, compact options and actual token breakdown | 51 initial scoped tests; 92 final component/editor/Markdown tests passed, including late file-link cancellation and scroll restoration. Installed interaction pending |
| UI-MODELS | Provider capability specialist | Official runtimes; encrypted journal | Implemented: cached native capability catalogue, validated requested/frozen launch settings, observed effective settings, helper inheritance | 42 native regressions passed; official model discovery and real Codex selected-model edit/check/reopen/default-reset passed. Helper inheritance passed. Claude sign-in/model discovery later passed September 27 and fresh account metadata passed September 30; its complete installed coding journey remains open |
| UI-NAVIGATION | Shell/navigation specialist + integration lead | Native paginated summary command; project-opening safeguards | Implemented: encrypted-journal summaries and exact title lookup without provider starts; cross-project chat activation after verified project switch | Native pagination/search/cache/exact-lookup and assembled navigation/draft tests passed; installed interaction pending |
| UI-QUALIFICATION | Integration lead | All three packages | Implemented: app wiring, one shell theme, retained owners, obsolete rail/theme removal; signed development candidate built and strictly verified | 1,927 frontend tests passed (1 skipped), 31 packaging tests passed; final title/navigation 12 passed. [Evidence](docs/verification/codex-ui-20260927.md). Candidate ready; normal installed copy unchanged. Installed UI/VoiceOver blocked by locked Mac |

**Preserved scope:** editor, Explorer/search, terminal, Problems/Output/debugging, Git staging/commits/branches/graph/worktrees/diffs, Agents/Context, local VSIX controls, continuity and recovery. No separate IDE, permanent supervisor, Open VSX, voice, attachments or notifications are added by this redesign. Model changes affect the next turn only; pending/running/uncertain requests remain frozen. Provider-default migration does not infer model usage or subscription balances.

## Active completion work — local MVP first

The user approved the completion plan on 26 September: finish the existing app, then expand real browser extensions to Prettier 12.4.0 and Red Hat YAML 1.24.0, complete continuity/recovery and qualify distribution. A maintained Monaco VS Code API 37.1.0 service host is an internal editor integration. No separate IDE application or Open VSX is introduced.

| ID | Owner | Dependencies | Implementation | Installed acceptance / next evidence |
| --- | --- | --- | --- | --- |
| MVP-START | Startup/editor specialist + integration lead | Native startup readiness | Implemented; regressions passed | Signed Wave 1: acknowledged draft reopened; external-change save refused, explicit reload and merged save passed. [Evidence](docs/verification/mvp-completion-20260926.md) |
| MVP-GIT | Git/workspaces specialist | Existing native copy identities | Implemented; native/frontend regressions passed | Same dirty repository: first history 365 ms, warm 248–264 ms; installed graph/Git lifecycle still pending |
| MVP-PROVIDERS | Providers specialist + integration lead | Current official runtimes | Runtime/temp-directory and interruption fixes passed | Actual Codex two turns, checks, compiler, Stop and same-session reopen passed through native broker; latest installed UI journey waiting for Mac unlock. Claude sign-in is resolved; complete same-candidate installed coding acceptance remains open |
| MVP-WORKBENCH | Editor specialist + integration lead | MVP-START/GIT | Needs validation | File/Trash/draft/copy switching, keyboard/focus and minimum-size UI |
| COMPLETE-AGENTS | Parallel-context specialist + integration lead | Installed MVP | Implemented; live native helpers/integration passed | Real dependent Codex helpers acknowledged shared results; sandboxed checks, drift rejection, reviewed apply/reopen and duplicate-apply protection passed. Installed UI and bounded self-development remain pending |
| COMPLETE-LANGUAGE | Language specialist | Stable editor/copy bindings | Service processes verified: 5/5 actual subprocess fixtures passed | Installed JS/TS/Rust navigation, tasks and Node/TS debugging still pending |
| EXT-REAL | Extension specialist + integration lead | Embedded service/model migration | Integrated maintained service/model stack; native assets 8/8, worker boundary 17/17 and schema adapter 19/19 passed | Headless Chromium and WebKit observed real Prettier formatting, YAML worker/local-schema/sibling-ref diagnostics, schema refresh and stop/restart. [Browser evidence](docs/verification/editor-browser-20260926.md); signed-app origin/IPC/lifecycle qualification pending |
| COMPLETE-CONTINUITY | Continuity specialist | Provider/agent qualification; Claude sign-in | Native Codex resume, live Skill delivery/revocation and paired learning passed | Actual controlled Codex comparison, stale-promotion rejection, explicit promotion and rollback passed; no general quality claim. Claude sign-in is resolved; its continuity journeys remain unverified |
| BACKUP-V3 | Data/recovery specialist | Existing authenticated archives | Implemented: backup 76/76, native inspection 7/7, recovery UI 24/24 passed | Read-only restored-artifact browser integrated; secure installed journey requires disposable account |
| COMPLETE-RECOVERY | Data/recovery specialist + integration lead | BACKUP-V3; disposable macOS account | Needs validation | Secure dialogs, restore/activation/reopen, wrong-password/cancel and inactive-generation Trash |
| COMPLETE-RELEASE | Integration lead | Assembled feature gates; distribution credentials | Versioned development candidate built; relocated strict signature and 31 packaging checks passed | Candidate ready for installation after unlock; [artifact/evidence](docs/verification/mvp-completion-20260926.md). Accessibility/performance/upgrade and installed extension gates remain; public notarization requires credentials |

At most three specialists run alongside the lead. Native build/test packaging and installed UI driving have one owner at a time. Source implementation, automated evidence and installed acceptance remain distinct. Existing earlier package evidence below remains valid only at its recorded scope.

## Active implementation — shared project awareness (26 September 2026)

The approved architecture uses **independent agents, shared project context and a native scheduler**. A permanent supervisor is not required. Shared awareness spans independently started conversations even when their Parallel agents toggle is off. Earlier lead/supervisor wording below is historical and does not define current execution.

| Package | Current owner | Dependencies | Status | Installed evidence |
| --- | --- | --- | --- | --- |
| Foundation/shared contracts | Integration lead | Existing encrypted store and native admission | Implemented: copy/run bindings, Codex historical migration, human editor/terminal sharing, isolated verification profiles, restored-store copy fencing | Final signed app installed with strict relocated-bundle verification; normal catalogue preserved. [Artifact](docs/verification/parallel-agents-assembled-20260926.md) |
| A — Providers | desktop_orchestration + projects_selection (Claude) | Foundation | Retained Codex/Claude coding adapters, streaming, inline permissions/questions, Stop, real usage and session resume implemented | Installed Codex two turns + Stop passed; native official Codex reopen and simultaneous peers passed. Claude protocol fixtures pass. Sign-in was unavailable in this September 26 run and was resolved September 27; full installed coding acceptance remains open. [Evidence](docs/verification/provider-runtime-20260926.md) |
| B — Editor/files | desktop_orchestration + projects_selection | Foundation | File/folder/Trash/watch operations, external-change protection, encrypted acknowledged checkpoints and per-copy drafts/services implemented | Native copy/file16 and UI owner24 tests passed; installed editor/crash journey pending. [Evidence](docs/verification/editor-language-20260926.md) |
| C — Git/workspaces | project_removal | Foundation | Interactive history/diffs, protected lifecycle, dirty immutable baselines, independent copies and configured integration checks implemented | Native Git/integration tests pass; installed diff and staging passed in intermediate build. [Evidence](docs/verification/parallel-git-20260926.md) |
| D — Parallel context | Integration lead + desktop_orchestration | A/C, delivery contracts | Registry, scoped briefs/tools, automatic supported-boundary delivery, >512 checkpoints, exact receipts, fair scheduler and native helper dispatch implemented | Real official Codex simultaneous conversations with spawning OFF acknowledged shared decisions and edited isolated copies; registry7 regressions pass |
| E — Language/run tools | projects_selection + integration lead (Rust) | B/editor service foundation | Project JS/TS navigation/rename/diagnostics, Tasks/Output, Node/TS debugging and initial local-crate Rust LSP implemented | Real TS/task/DAP fixtures4 and Rust cross-file/unsaved-buffer fixture1 pass; installed journey pending |
| F — Compatible plugins | Extension specialist + integration lead | Embedded services/browser worker host | Local VSIX lifecycle retained; maintained 37.1.0 service host replaces the demonstration host; no Open VSX | New native immutable-assets and worker-boundary tests pass. Historical demo-host browser probes do not qualify this replacement. Current real-package and signed-app journeys are tracked above. [Compatibility](docs/extensions.md) |
| G — Continuity/Skills | desktop_orchestration + project_removal + integration lead | A/D, approved bundle records | Native resume, reviewed cross-provider checkpoint, exact approved instruction Skills and paired learning evaluation/promotion/rollback implemented | Native broker33 tests; actual controlled subprocess comparison + sandbox checks + promote/rollback passed; live installed UI still pending. [Evaluation](docs/learning-evaluation.md) |
| H — Data/release | projects_selection + integration lead packaging | Assembled app, recovery contracts | Authenticated managed-copy backup, passphrase-wrapped key recovery, cold recovery launch, restored-store activation and inactive-generation inspection/Trash implemented | Full storage205, backup68, key recovery2, native recovery3/backup15/launch4, recovery UI30 and cold-start19 tests passed; final signed artifact installed; native dialogs/restored-store reopen still need installed-app checks. [Evidence](docs/verification/data-recovery-20260926.md) |


Default provider concurrency is three across the app, configurable one–four. Parent task relationships describe origin; only explicit dependencies gate execution. Native task proposals grant no permissions. Concurrent writable agents use independent repositories created from a verified immutable baseline. Published, pending, delivered and acknowledged context are distinct; checkpoints cover delayed readers beyond the 512-event projection. Original processes retain uncertain ownership after Stop/restart. All verification repositories use isolated profiles and stay outside the user catalogue.

## Product in one sentence

The existing CodeSwitchOS application with an integrated editor/workbench, simple Claude Code and Codex conversations, Git graph/worktrees, compatible plugins and optional coordinated agents sharing project context.

**Latest correction:** retain the React/Tauri application. The separate Code-OSS app was an assistant misinterpretation and is superseded. Prototype results are recorded below; they do not count as editor/terminal/extension features delivered inside CodeSwitchOS. Implementation resumed on the user’s explicit request to integrate these features and remove unwanted code. The separate-app sources and build commands have now been removed.

**Normal flow:** open folder → edit or chat → inspect changes/checks → commit → continue. Planning and delegation are optional. No mandatory production-team setup.

## Scope and decision register

| ID | Decision | State / rationale |
| --- | --- | --- |
| D01 | Integrate IDE capabilities: Explorer, editable tabs, search, terminal, Problems/Output, language tooling and debugging. | Accepted. Supersedes the original “full IDE replacement” exclusion. |
| D02 | Retain simple conversation, file editing and split layouts with saved drafts/tabs. | Accepted. Match familiar coding workflows; avoid duplicated navigation. |
| D03 | Support native folder picking and actual project/working-copy names. | Accepted. No routine path-entry forms, fake projects or mandatory workspace setup. |
| D04 | Everyday Git: status, diffs, staging, commits, branches, fetch/pull/push. | Accepted; implementation exists. Commit staged content, preserve hooks/signing, use ordinary push and fast-forward pull. |
| D05 | Add history graph and full worktree lifecycle. | Accepted. Show branch/working-copy ownership; protect dirty and active work. |
| D06 | Integrate IDE features inside the existing CodeSwitchOS React/Tauri app. | User correction. Supersedes the assistant-selected separate Code-OSS shell, installer and migration. Preserve the current app identity and data owner. |
| D07 | Exclude Open VSX integration. | Explicit user decision, 25 September. No Open VSX search, install or update endpoints. |
| D08 | Keep compatible plugins/local VSIX in scope. | Requires a proven extension host/API integration inside CodeSwitchOS. Embedding Monaco alone does not supply VS Code extension compatibility. Prototype VSIX tests are not in-app acceptance. |
| D09 | Use supported official Claude Code/Codex runtimes and provider-owned sign-in. | Accepted. Never copy consumer tokens into app settings or silently change billing mode. Both provider journeys require their own evidence. |
| D10 | Display real provider/model/usage information. | Accepted. Tokens and limits are unknown when not reported; no invented subscription balances. |
| D11 | A supervisor plus two workers was an example. | Accepted correction. Zero-helper chat must work; optional delegation uses a bounded, task-appropriate roster. |
| D12 | Independent agents share project context through the native registry and scheduler. | Authoritative correction. No permanent supervisor. Shared awareness spans conversations even when parallel spawning is off; delivery and provider acknowledgment are recorded separately. |
| D13 | Evaluate using CodeSwitchOS to develop CodeSwitchOS. | Accepted. Begin with durable task coordination; qualify actual parallel execution before using it as a production development runner. Codex subagents currently doing implementation are distinct from the product runtime. |
| D14 | Native execution first; no mandatory macOS VM. | Accepted prior correction. Worktrees separate files and do not provide process isolation. |
| D15 | Preserve encrypted local history, recovery and provider-owned credentials. | Accepted. Keychain/storage mechanics should not be the routine coding UI. Stable signing and reliable startup remain release work. |
| D16 | Keep one managed writer per physical working copy and account for shared Git metadata. | Accepted. Editors, terminals and extensions also write; leases alone cannot constrain external processes. Unsaved buffers must not be overwritten silently. |
| D17 | Cross-provider continuation uses verified project evidence/checkpoints. | Accepted. Native resume only when supported; no transfer of hidden model state or quotas. |
| D18 | Keep Skills, connectors/tools and editor extensions distinct. | Accepted. Existing skills import is not evidence of VS Code extension compatibility. |
| D19 | Track uncertain effects and Stop/restart explicitly. | Accepted. Lost replies are not proof of no effect; no automatic resend, duplicate commit or blind push retry. |
| D20 | Start with macOS/Apple Silicon and local projects. | Existing scope retained. Cloud sync, multi-user service, mobile, Windows/Linux distribution and Deep Research have not been added by this IDE clarification. |

Official foundation and extension sources are recorded in [IDE product direction](docs/ide-product-direction.md). Original scope/history: [project context](PROJECT_CONTEXT.md), [PRD](CodeSwitchOS_PRD_v1.3.docx), [TRD](CodeSwitchOS_TRD_v1.3.docx).

## Status definitions

- **Implemented:** code exists; verification scope is listed. Does not imply installed acceptance.
- **In progress:** assigned work has started, with an explicit next check.
- **Partly implemented:** a stated subset exists; the remaining acceptance is named.
- **Planned:** required and not implemented yet.
- **Needs validation:** implementation exists but a specified acceptance check is outstanding.
- **Excluded:** deliberately outside current scope.

## Delivery board

Acceptance below refers to the existing CodeSwitchOS application. IDE/Git/plugin cards have been corrected for that destination; prior Code-OSS results remain scoped prototype evidence.

| ID | Work / acceptance | Status | Owner / dependency / evidence |
| --- | --- | --- | --- |
| IDE-01 | Extend the current React/Tauri workbench with integrated IDE panels. | Implemented | Existing React/Tauri Activity Bar now includes Explorer and Search; integrated Code/Chat/Split surfaces share the same app/runtime. Component and browser verification below. |
| IDE-02 | Project-bound native IDE services through existing Tauri IPC and data owner. | Implemented | Native working-copy-bound file/watch/editor/terminal/language/debug services use the existing encrypted store and admission owner. Final installed qualification remains. |
| IDE-03 | Simple chat inside CodeSwitchOS: send, follow-up, history, Stop and project identity. | Implemented | Existing React direct conversation + Tauri commands retained; installed live acceptance tracked separately in CHAT-02. |
| IDE-04 | In-app Explorer, Monaco editor tabs, save/reload, repository search and language services. | Implemented | File/folder create/rename/Trash, conflict-safe saves, project JS/TS navigation/rename/diagnostics and initial local-crate Rust LSP. Scope and actual tests: [editor evidence](docs/verification/editor-language-20260926.md). |
| IDE-05 | In-app terminal, Problems, Output and task/debug integration. | Implemented | Real PTY, project Problems, Output, package/process tasks and bundled Microsoft js-debug for Node/TypeScript. Actual task and source-map breakpoint fixtures passed. |
| IDE-06 | Chat/Code/Split layouts inside CodeSwitchOS, with saved drafts/buffers and accessible resizing. | Needs validation | Per-copy drafts/layout and encrypted acknowledged recovery are implemented and tested. Final installed crash/close/reopen and responsive checks remain. |
| IDE-07 | Build, sign and update the existing CodeSwitchOS app with integrated IDE features. | Needs validation | Existing CodeSwitchOS.app built, signed and installed with retained local identity; strict signature verification passed. Native startup, encrypted-state reopening and project navigation verified after restart in the latest cleanup build. Full editor/terminal/provider acceptance and release-update qualification remain. [Latest installed checks](docs/verification/projects-cleanup-20260925.md). |
| IDE-08 | Project/working-copy switching with one native runtime and retained original task ownership. | Needs validation | Native copy generation follows editor/watch/service/terminal/SCM selection; separate drafts and outputs survive switching. Native and UI copy regressions pass; installed journey remains. |
| CHAT-01 | Native direct Codex conversation and persisted follow-ups without team setup. | Implemented | [Implementation](docs/direct-chat.md), [checks](docs/verification/direct-chat-20260925.md). |
| CHAT-02 | Installed two-turn code-edit/check/reopen acceptance in the existing app. | Needs validation | Signed intermediate app completed two Codex code/test turns and Stop; independent tests passed. Native broker reopened the same official session; final assembled GUI reopen remains. [Installed evidence](docs/verification/installed-wave1-20260926.md). |
| CHAT-03 | Supported Claude Code direct conversation, Stop and authentication journey. | Needs validation | Official Claude duplex adapter and protocol controls implemented; six native fixtures and installed initialization handshake passed. Official Claude subscription sign-in/model discovery passed September 27 and fresh account metadata passed September 30. Complete installed edit/check/follow-up/permission/Stop/resume remains open. |
| CHAT-04 | Inline tool permissions/user questions and broader version capability negotiation. | Implemented | Both retained adapters expose inline permissions/questions with exact request identity; absent token/model data stays unknown. Account-backed Claude qualification remains CHAT-03. |
| CHAT-05 | Native session resume and cross-provider checkpoint continuation. | Partial | Native resume and reviewed checkpoint capture/lifecycle/receipt recovery are implemented. Verified destination activation remains unavailable; source settlement, containment, spending and verifier authorization gates are tracked in CORE-HANDOFF. |
| GIT-01 | Everyday native Source Control and two diff modes. | Implemented | [Behavior/evidence](docs/source-control.md); existing React/Tauri surface. |
| GIT-02 | In-app Git history graph with commits, parents, refs and changed-file inspection. | Implemented | Interactive commit/parent graph selection and historical changed-file diffs integrated in native Source Control; Git fixtures and UI tests pass. |
| GIT-03 | In-app worktree list and exact project/working-copy selection. | Needs validation | Native original/linked/agent-copy identities drive editor, terminal, services and SCM. Dirty drafts remain separate. Installed full-copy switching remains. |
| GIT-04 | Create/remove worktrees and associated branches; dirty/active checks; reconcile interrupted creation. | Implemented | App-created linked worktrees and branches have clean/owner/identity guards; interrupted operations retain receipts and do not replay blindly. Component fixtures pass. |
| GIT-05 | Integrated agent/editor/terminal/extension mutation coordination. | Implemented | Human editor/manual terminals share copy-bound ownership; agents/Git retain exclusive mutation admission. Unknown processes remain fenced. Extension worker receives bounded document messages and no native write bridge. |
| EXT-01 | Compatible plugin/extension hosting and local package management inside CodeSwitchOS. | Needs validation | Maintained service/browser-worker host integrated; current released-package and signed-app activation qualification remain. Historical miniature-host probes are superseded. No arbitrary VS Code API compatibility claim. |
| EXT-02 | Compatibility matrix for language/debug/theme/tool extensions and documented limitations. | Implemented | [Named compatibility matrix](docs/extensions.md) records exact Prettier/YAML/Dracula releases, hashes, target behaviors and actual qualification status. Unsupported executable packages reject before activation; bundled js-debug is qualified separately. |
| EXT-03 | Open VSX catalog/search/install/update. | Excluded | D07. |
| ORCH-01 | Durable run graph with origin, dependencies, provider, project and working-copy identity. | Implemented | Native project registry retains every direct/helper run, original conversation/copy/provider, origin and explicit dependencies. Parentage grants no supervisory authority. |
| ORCH-02 | Shared context updates with provenance, monotonic sequence and bounded recipient reads. | Implemented | Compact shared briefs, exact manifests and encrypted checkpoint/evidence archive. Published, pending, delivered and provider-acknowledged states are distinct. |
| ORCH-03 | Dependency-aware ready selection, bounded concurrency and stop/recovery bookkeeping. | Implemented | Actual native dispatcher defaults to 3 provider processes across projects, configurable1–4; deterministic fair admission, explicit dependency checks and uncertain-owner fences. |
| ORCH-04 | Existing-app Agents view showing durable development tasks, dependencies and shared context. | Implemented | Agents displays actual runs, observed files, progress and delivery state; Context displays provenance. Manual task notes are secondary. Conversation navigation retains original task identity. |
| ORCH-05 | Real runtime dispatcher for parallel isolated workers, provider admission and retained process ownership. | Implemented | Real Codex independently started conversations executed simultaneously in isolated repositories and acknowledged shared project decisions with helper spawning disabled. |
| ORCH-06 | Independent-agent task proposals, automatic relevant updates and result integration. | Implemented | Native helper proposals, automatic relevant peer delivery and reviewed result integration with configured sandbox checks. No permanent supervisor or mandatory team setup. |
| ORCH-07 | CodeSwitchOS self-development acceptance on disposable checkout, then a bounded real change. | Needs validation | Disposable official Codex parallel edit/context proof passed; complete installed integration/review/Stop/restart journey and a bounded self-development change remain. |
| DATA-01 | Preserve current encrypted history, project selection and ownership while adding IDE panels. | Needs validation | Encrypted run/context/editor history, original task identity and conservative recovery retained. Native and component tests pass; final installed crash/restore checks remain. |
| DATA-02 | Skills, context retrieval, supported history imports and approved learning. | Implemented | Reviewed cross-provider checkpoints, exact approved instruction Skills and evaluated learning with explicit promote/rollback now connect to ordinary future provider turns. Unsupported Skill runtime payloads reject. |
| REL-01 | Complete release qualification: sandbox/permissions, recovery, backup, performance, accessibility and signing. | Needs validation | Final development app built, signed, relocated, strictly verified and installed. Recovery dialogs, full accessibility/performance and public release/notarization qualification remain. Component tests do not imply a release pass. |

## Multi-agent implementation process

1. Assign each coding agent a concrete work item and disjoint file ownership. Record dependencies before edits.
2. Agents publish API/schema decisions early and report actual files, tests, blockers and remaining limits.
3. The lead integrates changes and checks cross-component behavior. Compilation of separate components does not prove the whole flow.
4. Work remains attached to its original project/working copy. Separate writable agents need independent workspaces; shared Git changes are coordinated.
5. The tracker changes to Implemented only with code and scoped evidence. Installed or live acceptance gets its own check.
6. Use the product's own task graph for development bookkeeping once verified. Enable product-driven model execution only after ORCH-05–07 evidence; until then, implementation agents run through the current Codex session.

## Remaining installed acceptance

- Final signed-app editor/crash recovery, copy switching and external-change conflicts.
- Installed language/debug and compatible-extension activation journeys.
- Installed peer integration and self-development; native isolated-copy and real parallel-context tests already pass.
- Complete Claude edit/check/follow-up/permission/Stop/reopen using its working official sign-in, on the same candidate as Codex.
- Secure recovery dialogs, restored-store reopen, full accessibility/performance and public release qualification.

Earlier installed startup/reopen and refreshed Git graph checks are recorded in [assembled verification](docs/verification/parallel-agents-assembled-20260926.md) and [graph checks](docs/verification/git-graph-20260926.md). The current completion run subsequently reached a locked Mac; remaining installed acceptance awaits unlock. The September 30 metadata check confirmed both official accounts signed in; authentication is no longer the Claude blocker.

The initial graph full-scan and draft-recovery readiness fixes are now implemented and tested. Current evidence and remaining gates are in [MVP completion](docs/verification/mvp-completion-20260926.md).

## Superseded separate-app prototype

The assistant chose Code-OSS to reuse its workbench and extension host, but the user wanted IDE integration inside the existing app. This was a direction error, not user approval for another application.

- `apps/ide-extension`, `crates/ide-service`, the headless facade and `scripts/ide*`/Code-OSS bootstrap/signing tools were removed, including their manifest entries and dependencies. Historical records remain.
- Latest prototype checks: 27 extension cases, 26 preparation/packaging cases, seven packaged-host areas and local VSIX install/list/remove. These do not establish equivalent React/Tauri features.
- The cached package passed local signing. Its copy at `~/Applications/CodeSwitchOS IDE.app` failed signature verification before work was stopped. It and the Code-OSS source/package cache were moved to Trash during cleanup. The original CodeSwitchOS app and encrypted data were preserved.
- Reuse the Rust development task/context graph, existing native chat/Git/storage services and execution-snapshot race fix. Expose the graph through the current desktop runtime instead of starting the headless facade inside Tauri.
- Original test detail: [prototype verification](docs/verification/ide-orchestration-20260925.md). No implementation, cleanup, builds or app launch were resumed for this plan correction.

## Dated change log

| Date | Change | Evidence / effect |
| --- | --- | --- |
| 15 Sep 2026 | Imported PRD/TRD; designed native-first execution, supervisor/context and encrypted storage. | [Project context](PROJECT_CONTEXT.md), [system architecture](SYSTEM_ARCHITECTURE.md). |
| 18 Sep 2026 | Clarified simple coding conversation and optional flexible agents; fixed worker pair superseded. | [Conversation direction](docs/conversation-ux.md). |
| 22 Sep 2026 | Added Activity Bar/everyday Git direction; corrected duplicate UI and folder-opening flow. | Existing source-control and UI verification records under `docs/verification`. |
| 25 Sep 2026 | Implemented direct Codex chat; removed normal plan/team setup. | [Direct chat verification](docs/verification/direct-chat-20260925.md); live acceptance still pending. |
| 25 Sep 2026 | Expanded target to full IDE with editor, graph/worktrees and compatible extensions. | [IDE direction](docs/ide-product-direction.md). |
| 25 Sep 2026 | User approved full IDE development, explicitly excluded Open VSX, requested multi-agent development and centralized tracking. | D01–20 and this board are the current scope. |
| 25 Sep 2026 | Started parallel native bridge, IDE chat and durable orchestration work; began pinned Code-OSS preparation. | Implementation agents listed above; no claim of product-driven parallel model execution. |
| 25 Sep 2026 | Implemented durable task/context graph and retained-owner reports across project navigation. | 13 orchestration tests and scoped strict Clippy passed. |
| 25 Sep 2026 | Added IDE conversation/Agents views, graph/worktree inspection and native protocol integration. | 22 extension tests passed; compiled extension client reached real native bridge health with zero model calls. |
| 25 Sep 2026 | Detected and corrected failed-project-switch handling and explicit pre-admission send rejection. | Regression tests preserve scope and avoid stranding known rejected drafts. |
| 25 Sep 2026 | Built pinned Code-OSS sources; began standalone packaging and host checks. | Startup exposed provider-specific upstream assumptions; corrections and installed UI acceptance remain in progress. |
| 25 Sep 2026 | Proved editor edit/save, language detection, search/SCM panel commands, terminal process and conversation view activation in the real Code-OSS host. | Disposable project; zero provider turns. This is workbench API evidence, not visual or live-chat acceptance. |
| 25 Sep 2026 | Verified local VSIX install/list/remove and corrected upstream missing-provider assumptions. | Isolated profile, owned theme fixture; no online catalog. |
| 25 Sep 2026 | Fixed a snapshot race between writer completion and companion execution records. | Three deterministic regressions preserve stable authentication failures while retrying bounded projection changes. |
| 25 Sep 2026 | Added reproducible provider-independent bootstrap/package patches and aligned macOS minimum with the native service. | Exact upstream pin, guarded transforms, no default cloud-provider bootstrap, no inherited Microsoft issue-report destination. |
| 25 Sep 2026 | Found upstream account-policy initialization re-enabling unavailable chat after startup. | Preserve hidden state without a configured provider; policy-transition and patch-migration regressions passed. |
| 25 Sep 2026 | Added explicit-certificate local IDE signing and tested complete nested bundle/native-service verification. | Stable Apple Development identity; does not imply notarization or successful Keychain access. |
| 25 Sep 2026 | Attempted live native-bridge acceptance with a disposable public math project. | Keychain access did not complete before the project-open deadline; no provider call or model turn occurred. |
| 25 Sep 2026 | User corrected the destination: integrate IDE capabilities into the existing CodeSwitchOS application. | Separate Code-OSS app direction superseded; tracker acceptance corrected to React/Tauri, reusable backend retained, prototype evidence distinguished from product completion. |

### 25 September — implementation resumed

- Integrating Monaco, Explorer/search, xterm/PTY and Chat/Code/Split into `apps/desktop`.
- Adding current-runtime development graph/context IPC and panels.
- Removed the separate extension package, JSON-lines service, headless facade and Code-OSS bootstrap/build/signing scripts. Retaining native chat, Git, shared storage and the durable task/context implementation.
- Component, integration and existing-app build verification are in progress.

### 25 September — integrated workbench verification

- Existing app now embeds editor/Explorer/search, Chat/Code/Split, native terminal, Git graph/worktree inspection and durable task/context panels.
- Explicit Add to chat inserts source-labelled saved notes into the composer; no automatic provider send or fictitious worker execution.
- Fixed unsaved Quit handling and terminal ownership across project navigation.
- Targeted frontend/native checks, packaging preparation and strict Rust checks passed; signed existing-app build/install verified. Native GUI inspection remains pending while the Mac is locked.
- [Exact verification and remaining limits](docs/verification/integrated-ide-20260925.md).

### 25 September — project navigation and fixture cleanup

- Fixed overlapping native catalog reads, jumping/disappearing sidebar rows, selected-project highlighting, and delayed folder/project completion. Added a discoverable Manage projects action.
- Added Remove from Projects for non-selected projects, preserving files/history and original identity when reopened, with active-writer protection and saved-receipt recovery.
- Removed all three installed verification project entries. Moved the remaining disposable chat-test folder to Trash; the diff fixture was already gone. Preserved `/private/tmp` and the real CodeAgentTool project.
- 49 frontend tests, 21 native tests, TypeScript and signed build checks passed. Installed app verified for project selection, draft retention, Code-to-Chat switching and cleaned-list persistence after restart. No model turn was sent.
- [Detailed verification](docs/verification/projects-cleanup-20260925.md).

### 26 September — independent agents and assembled implementation

- Delivered the authoritative native shared-project architecture: direct and helper run registry, fair three-process scheduling, independent writable copies, checkpointed peer context and exact input receipts. No permanent supervisor or mandatory team setup.
- Two real independent Codex conversations ran concurrently with Parallel agents OFF, edited separate copies and acknowledged a newly published decision. Installed intermediate-app coding/follow-up/Stop/diff/staging also passed in an isolated catalogue.
- Integrated retained Codex/Claude adapters, editor recovery and copy-bound tools, Git lifecycle/integration checks, JS/TS/Rust language tooling, Node debugging, the named extension compatibility set, approved instruction Skills, continuity, evaluated learning and encrypted recovery/retention.
- Fixed cold recovery before first key/database creation. Fixed restored-copy references so saved paths cannot regain authority over an older application store.
- Built and installed the final signed development app; original and relocated signatures passed without re-signing after copy. Previous app retained in Trash; normal catalogue and project files preserved.
- At this September 26 checkpoint, live acceptance required Claude sign-in and an unlocked desktop. Sign-in was subsequently resolved September 27; full provider and release qualification remain open. [Assembled evidence and exact limits](docs/verification/parallel-agents-assembled-20260926.md).

Final assembled checks: frontend **1,770 passed / 1 skipped** across 136 files; storage **205 passed / 2 ignored**; workspace/Git **315 passed / 2 ignored**; Node language/task/debug **5 passed**; runner packaging **12 passed**. TypeScript and final signed build passed. [Verification record](docs/verification/parallel-agents-assembled-20260926.md).

Final orchestrator coverage: **1,281 passed / 1 ignored across the broad run and corrected helper-environment reruns**. All 129 initial helper-path failures were resolved without source changes; the exact remaining 82 rerun passed. This is combined coverage, not a claim of a new clean full invocation. No automated check remains running. Live installed acceptance and release gates remain open as listed above.

### 26 September — graphical Git history

- Replaced terminal-style ASCII in the existing IDE Graph with continuous colored parent lanes, aligned commit rows, branch/tag badges and selectable metadata. Source Control uses the same renderer and retains historical diffs.
- Added scope-checked native history pagination and responsive graph presentation; keyboard navigation and stale working-copy/page rejection have targeted coverage.
- Wide, 640 px and 300 px browser presentation inspected; 55 frontend tests, 2 native tests and signed build passed. Installed update passed strict signature verification. Main Graph and compact Source Control history were visually checked against the existing CodeAgentTool project, including commit selection/details; no Git writes or provider turns occurred. [Graph verification](docs/verification/git-graph-20260926.md).

- Graph follow-up: large dirty repositories still incur repeated full working-copy inspection before initial history appears. Track HEAD/ref-only history reads and independent/on-demand worktree loading; installed graph correctness passed.

September 30 follow-up: explicit old-app recovery created and authenticated the pre-upgrade schema-3 backup at publication. Separate package inspection and candidate cold-recovery initialization passed after unlock. Installed Codex edit/check/follow-up and one-time permission passed, but Stop failed with an orphaned command despite UI Stopped; complete provider acceptance remains open. Test-only rejection/timing diagnostics were added for the unresolved native failures, with no production authority or deadline changes. The unchanged 10,000-event debug fixture rejected the external exFAT lock mode at zero events; its failed result is preserved and a disposable APFS measurement volume passed ownership/capacity preflight. [Current evidence](docs/verification/core-beta-20260930.md).

1 October Stop repair: the pinned runtime preserves background terminals when a turn is interrupted. The adapter now performs bounded, current-turn command cleanup and retains uncertain ownership when exit evidence is absent or synthetic. It handles delayed acknowledgements and normal completion racing Stop without creating containment authority. Nine focused cases passed; an earlier new-fixture timeout remains recorded. The old signed candidate is unchanged and failed its Stop gate. [Failure, runtime contract and repair](docs/verification/codex-stop-20261001.md).
