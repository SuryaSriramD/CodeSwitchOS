# Implementation status

## Authoritative summary · 5 October 2026

The [central product tracker](../PRODUCT_TRACKER.md) owns current scope, package status and release gates. This summary supersedes the historical fixed-team, separate-IDE and “not implemented” statements below; historical test counts remain evidence for their original source/build only.

CodeSwitchOS is one React/Tauri app with integrated editor, file/search tools, terminal, language/debug services, native Git graph/worktrees, compatible local extensions and ordinary provider conversations. Its native scheduler coordinates independent conversations and optional additional agents. No permanent supervisor or mandatory plan/team review is required. Ordinary conversations share project awareness even when helper spawning is off. Each writable agent retains its own working copy and original task identity; result integration is reviewed.

| Area | Current implementation and scoped evidence |
| --- | --- |
| Provider/context coordination | Retained Codex/Claude adapters, inline permissions/questions, Stop/resume, independent run registry, automatic supported-boundary updates and exact delivery receipts. Actual Codex edit/check/reopen and simultaneous isolated conversations passed; Claude login is installed-qualified; its complete coding journey remains open after a protocol-correlation failure in the 4 October candidate. [Evidence](verification/provider-runtime-20260926.md). |
| Embedded workbench | File operations/watch/conflict handling, encrypted acknowledged editor recovery, project/copy-bound services, JS/TS plus initial Rust language support, Tasks/Output and Node/TypeScript debugging. [Evidence](verification/editor-language-20260926.md). |
| Git and extensions | Everyday Git, graph/diffs, protected worktree lifecycle and reviewed peer integration; defined local VSIX themes/snippets/grammars and isolated browser-language contributions. [Git](verification/parallel-git-20260926.md) · [compatibility limits](extensions.md). |
| Continuity and data | Reviewed cross-provider checkpoints, approved instruction Skills, paired learning evaluation/promotion/rollback, managed-copy backup, native recovery-key dialogs, authenticated store activation and conservative inactive-store Trash. [Learning](learning-evaluation.md) · [recovery](verification/data-recovery-20260926.md). |

**Remaining qualification:** the 4 October candidate passed Codex editing/checks and follow-up, but Stop retained uncertain command ownership. Claude’s first coding attempt failed protocol correlation. Current source repairs require a fresh exact candidate; the user confirmed the Mac is unlocked and available. The 5 October full frontend suite passed 2,127 tests with one intentional skip; packaging and packaged services passed their scoped checks. Native recovery/adaptor updates and assembled candidate acceptance remain in progress. Editor/copy/crash/recovery/plugin journeys, accessibility/performance, verified handoff and distribution remain open; Connections/GitHub and automatic learning follow the core beta. [Current evidence](verification/product-completion-20261005/checks.json), [installed observations](verification/product-completion-20261004/codex-installed-baseline.json). Existing-key replacement remains prohibited.

## Historical component and build records

The following records preserve their dated scope. Wording such as “latest,” “current,” “remaining,” old 2/17 gates and supervisor/two-worker release scenarios is historical; it does not override the summary above or the tracker. The separate Code-OSS prototype was removed and its evidence is not evidence for the integrated app.

## Historical component — integrated workbench (25 September 2026)

The current React/Tauri app now embeds Monaco and xterm with project-scoped file/search/PTY commands, Chat/Code/Split layouts, Graph/Worktrees inspection and a durable task/context board. Editor saves coordinate with managed writers and detect disk changes. Native close and application Quit preserve unsaved drafts until an explicit decision. Selected shared notes can be inserted into chat drafts without sending automatically.

The separate Code-OSS application sources, native bridge and build/signing/smoke tooling have been removed. Its installed copy and cache were moved to Trash. Existing data and the original application identity are retained. Compatible extensions, deeper language/debug tooling, full worktree lifecycle and automatic parallel dispatch remain unfinished. [Integrated development guide](ide-development.md), [current tracker](../PRODUCT_TRACKER.md).


Updated 25 September 2026 alongside [implementation plan v1.1](../IMPLEMENTATION_PLAN.md). The [central product tracker](../PRODUCT_TRACKER.md) is the authoritative scope, decision and delivery record; the component history below retains its original verification boundaries.

## Latest correction — integrate into the existing application

The user clarified that IDE features must live inside the existing CodeSwitchOS React/Tauri application. The separate Code-OSS app was an assistant misinterpretation and is superseded. Its workbench/VSIX/signing checks below remain prototype evidence only. Current app chat, native Git, encrypted storage, the new durable development graph and execution consistency fix are reusable. Explorer/editor/terminal/plugin hosting must be integrated into `apps/desktop`; the new graph also needs thin Tauri commands and React UI. [Corrected design](ide-product-direction.md).

The copied prototype `~/Applications/CodeSwitchOS IDE.app` failed signature verification before the stop request; it was not delivered as a working installation and did not replace the existing app. The user has now resumed implementation. The separate prototype sources and build commands have been removed; editor/terminal and task/context integration is proceeding inside the existing app.

## Superseded prototype — external IDE workbench and reusable development orchestration

The accepted target is a complete local coding IDE with a Code-OSS workbench, simple provider conversations, Git graph/worktrees, compatible local extensions and optional coordinated agents. Open VSX is excluded. A pinned Code-OSS integration now contains the CodeSwitchOS conversation and Agents/context views, a private native bridge to the existing encrypted store, a read-only Git history graph and an existing-worktree picker. The React/Tauri app remains available during this transition. [Build and process boundaries](ide-development.md).

[Targeted verification](verification/ide-orchestration-20260925.md) passed 26 build/preparation script cases, 27 extension cases, 10 native-service/facade cases, 13 development-orchestration cases, 12 core direct-chat regressions, 15 native conversation regressions and 21 existing execution/supervisor integration cases, plus affected compilation and strict lint checks. These scoped batches overlap earlier work and are not a full-suite total. A real source workbench host passed editing/saving, search, Source Control, terminal and conversation activation checks. A disposable local theme VSIX passed installation, listing and removal. The snapshot race found during native parallel tests was corrected without relaxing authentication or writer ownership.

The development graph persists flexible tasks, dependencies, original working-copy identity and shared context with bounded cursors. It does not yet dispatch parallel model workers. Claude direct chat, full worktree lifecycle, comprehensive editor/terminal/extension writer coordination and a shared multi-window native broker remain unfinished. Standalone Apple Silicon packaging and the six-area packaged-host check passed with the tested bridge bundled and online extension galleries excluded; no model turns were sent. After the Mac was unlocked, visual inspection found remaining upstream chat controls and a cramped sidebar conversation. Those UI corrections and a fresh package are in progress. Existing encrypted-data reopen and live two-turn provider acceptance remain separate checks. This increment is not a complete product or release qualification.

## Previous component — direct Codex conversation

The primary conversation now sends a prompt directly to Codex through the installed official CLI and its existing ChatGPT sign-in. New chat, saved project conversations, follow-ups, progress, Stop, and reported token usage share one screen. Plan review and team registration are no longer prerequisites. Prior teams and the prepared sample demo remain available in Settings. [Implementation contract](direct-chat.md).

This path edits the selected project using the CLI's workspace-write sandbox, persists its transcript in the existing encrypted local store, and reserves the actual project/Git scopes against other CodeSwitchOS writers. Exact request receipts avoid replay after lost responses. Claude direct chat and multi-agent delegation remain separate work. [Targeted verification](verification/direct-chat-20260925.md) passed 59 frontend cases, 15 native conversation cases, 15 demo regressions, 9 core conversation cases and 15 Source Control regressions, plus strict affected Rust checks and TypeScript. Browser layout checks, signed packaging, installation, and the native chat welcome/sign-in inspection passed. A UI automation timeout after the folder picker currently blocks the live two-turn check; live acceptance is not claimed. The historical results below describe their own components.

## Previous component — prepared Codex coding demo

The desktop now includes a separate [Codex demo](codex-demo.md): one fixed task in a fresh public sample project through the installed official CLI and its existing ChatGPT login. It retains reported progress, usage, and the inspected diff, while preserving the current conversation draft. Credentials remain with Codex. Browser preview cannot start a run.

[Targeted verification](verification/codex-demo-20260925.md) covers the demo screen, native process ownership, protected fixture files, and navigation. Signed packaging and installation passed. One real run completed through the installed app: Codex implemented the filter and reported all six checks passing; native inspection retained the diff and verified the protected sample files. The app displayed actual reported usage. This prepared-task demonstration does not enable arbitrary production coding conversations or change the existing worker qualification gates.

## Current product correction

The user clarified that a supervisor and two workers was an example. The product is an agentic coding tool using Claude Code and Codex subscriptions, with direct coding conversations and optional bounded delegation. The next implementation target is a real coding session without mandatory fixed-team setup, followed by both provider journeys, continuity and flexible shared-context coordination. The [revised delivery priorities](../IMPLEMENTATION_PLAN.md#current-product-direction-and-delivery-priority) supersede the fixed-team ordering in historical entries below.

Direct Codex chat now implements the first part of this correction in a separate session model. Legacy team validators still contain supervisor/two-worker assumptions. Generalized delegation and the existing worker qualification gates remain unfinished; direct-chat work does not change those historical gates.

Local signing follow-up: the [Keychain prompt investigation](verification/local-keychain-signing-20260918.md) prepared a certificate-signed copy at `~/Applications/CodeSwitchOS.app` and a per-machine signing override for future builds. Signature verification passed, and the user reported a second launch without a prompt. The observed running process was still the original `/tmp` copy, so that result is not evidence of the new signature's behavior. The subsequent workspace UI build uses that same certificate for the generated bundle and the installed Applications copy; strict signature verification passed. Native GUI/Keychain acceptance was not repeated.

The current assembled debug bundle includes the September 22 project/conversation interface and [Activity Bar/Source Control](verification/source-control-20260922.md), the verified broad-search improvement and earlier components. TypeScript/Vite, ARM debug packaging, strict signature verification and installation at `~/Applications/CodeSwitchOS.app` passed. The same Apple Development identity is retained. The preceding [backend build record](verification/backend-performance-main-build-20260918.json) retains its **1,123 unchanged inputs** and **28 package inspections**; those counts describe that earlier build. Native evidence remains two of seventeen worker gates and two of sixteen read-only supervisor gates. The first real worker, supervisor, two-worker and complete review-and-apply journeys remain unverified.

The latest complete Rust workspace snapshot remains the earlier **1,623 Rust / 774 frontend** result; a subsequent full frontend run passed 810 tests. Component counts overlap and are not added together. The first real worker, supervisor and two-worker journey remains unverified.

## Newest integrated component — Activity Bar and Source Control

[Native Source Control](source-control.md) adds a persistent Activity Bar, collapsible tool sidebar and right-hand diff review while preserving the central conversation draft. Everyday Git supports status, whole-file stage/unstage, staged commits, branch creation/switching, fetch, clean fast-forward-only pull and ordinary push. Requests bind project revision and actual working copy; durable reservations coordinate with agent/check/integration owners and prevent replay after lost replies.

[Verification](verification/source-control-20260922.md): **79 frontend cases**, **11 real-repository engine cases**, **16 core/managed-copy cases**, **one native owner case** and **21 existing execution regressions** passed. These are targeted checks, not a full-suite result. TypeScript/Vite, desktop compilation, affected Rust lint checks, signed ARM debug packaging and stable-path installation passed. Browser visual checks covered 1440 × 900 and the 900 × 640 minimum with a labeled synthetic fixture. Native GUI inspection was blocked by the Mac being locked. Started operations with unknown outcomes remain reserved; general manual reconciliation/release and history compaction remain follow-ups. Live provider qualification is unchanged.

The subsequent screenshot-driven navigation cleanup removed the legacy menu and repeated header/composer shortcuts. Settings contains Usage, Skills Hub and Workspace tools. **53 affected frontend cases** and a final **18-case overlapping rerun** passed. The signed app was rebuilt, installed and reopened; the actual native Projects and Settings panels were visually verified. This supersedes the locked-Mac UI-inspection limitation for the shell; native Git mutations and provider qualification were not exercised during that check.

## Integrated component — project and conversation interface

The September 22 screenshot-guided pass adds a light project-first sidebar with nested conversations, project identity above the composer, contextual welcome, closed-by-default agent inspector, and a read-only Usage view. Missing token/session/model usage remains explicitly unavailable. Normal native startup requests the encrypted workspace automatically once; backup/recovery and signing diagnostics are advanced actions. New chats do not display a previous conversation's team as their own.

[Verification](verification/project-chat-interface-20260922.md): **99/99 frontend tests across 11 files in a single final run**, TypeScript/Vite, and browser checks at the native minimum size passed. The earlier packaging attempt was blocked; the subsequent Source Control build succeeded and includes this interface in the installed September 22 bundle. No Xcode agreement was accepted by the agent. Live coding and provider execution qualification are unchanged.

## Integrated component — workspace UI

[Projects, Changes and workspace tools](workspace-ui.md) now share one conversation-first shell and a neutral visual system. Projects has folder rows and an inline add form; Changes has a file sidebar, staged/working filters and a highlighted patch viewer. Workspace tools is a searchable directory. Connections separates provider accounts from runtime diagnostics, while Context/Workspace emphasizes objectives and observed status. Navigation preserves unsent drafts and destination focus. Empty worker placeholders no longer imply a mandatory two-worker team.

[Verification](verification/workspace-ui-20260919.md) records **308 distinct targeted frontend cases across overlapping runs**, the corrected labels/accessibility/focus regressions, and the worker-startup failures that prevented one complete final batch. The last App/navigation rerun passed **24/24**; Skills and Recovery also passed. Final TypeScript/Vite, ARM debug packaging, strict signature verification, and installation at `~/Applications/CodeSwitchOS.app` passed. Browser inspection included populated synthetic Projects/Changes at the native minimum window size. The disposable fixture was removed. No live coding, native execution qualification or native GUI acceptance was claimed.

## Integrated component — conversation-first UI

The user's selected layout is now the default: project/conversation sidebar, central conversation and persistent composer, and a collapsible agent/context panel. Earlier operational screens remain available under Workspace tools. Native input carries an unsent new-task draft into the existing explicit plan/conversation save flow; the browser exposes the existing labeled plan/approval/activity simulation. Drafts survive inspection navigation, and conversation changes retain project scope and late-response protection.

[Verification](verification/conversation-ui-20260918.md) covers **119 distinct frontend cases across overlapping runs**, TypeScript/Vite, browser inspection, ARM debug packaging and strict signature verification. The [product direction](conversation-ux.md) also updates the implementation plan and project context. Live conversational follow-up, streaming supervisor replies, inline native questions/approvals and continuous peer-context delivery remain unfinished. No native GUI/Keychain or live-provider acceptance was performed; execution qualification is unchanged.

## Integrated component — backend search performance

[Backend search performance](backend-performance.md) is verified on a 10,000-event encrypted simulation history. Deferring full payload retrieval until after ranking reduced broad-search p95 from **375.205 ms to 15.567 ms** without changing filters, ranking, ties or limits. All six backend metrics met their comparison targets with five warmups and 100 samples each. **22 affected Rust tests**, strict checks and formatting passed. The original failed run and complete raw samples are retained in the [component evidence](verification/backend-performance-component-20260918.json). The fix is included in the rebuilt debug app. Desktop and live-provider performance gates remain open.

## Integrated component — supervisor qualification applicability

Read-only supervisors now omit only the native-build capability requirement. All sixteen execution-boundary checks remain required, workers retain all seventeen, and declaring tools disabled supplies no evidence. Historical records and digests are unchanged. [Verification](verification/supervisor-gates-component-20260918.json) passed **45 affected Rust tests**, including six new cases, strict affected Rust checks and formatting. This correction is included in the current debug bundle. No new native evidence was produced; live worker and supervisor execution remain unavailable.

## Integrated component — worker completion

Exact completion of the original worker turn now immediately stops further replies and requests shutdown of its persistent App Server. The original completion is saved before its Stop notice; interrupted commits recover without replaying the turn. Effects remain Unknown and workspace ownership remains reserved pending reconciliation. [Verification](verification/worker-completion-component-20260918.json) reproduced the bug on baseline code and passed **147 affected Rust tests**, including ten new regressions, strict affected Rust checks and formatting. Fixtures use the actual packaged runner with a synthetic provider child. This fix is included in the current debug bundle; native qualification remains **2/17**, and the first real worker journey remains unverified.

## Integrated component — offline backup desktop

Cold startup now offers explicit workspace opening or offline database/blob backup and recovery. The native operation retains actual storage ownership through lost replies and Stop; original requests and separately observed active work remain recoverable. Restore publishes into a new directory without activating it.

[Component verification](verification/offline-backup-desktop-component-20260918.json) includes **220 distinct Rust cases**, **102 frontend cases followed by final recovery regressions**, strict affected Rust checks, formatting and TypeScript. Overlapping frontend reruns are not added. The 13-case frontend fixture contains actual native test output. The tests use temporary encrypted data and synthetic chooser/key callbacks. This increment is packaged; real GUI/Keychain acceptance, workspace images, key recovery and restored-store activation remain unfinished. Native qualification stays **2/17**.

## Integrated component — selected-directory Skills import

[Directory import](skill-directory-import.md) captures an explicitly selected local folder, retains its exact regular-file bytes, and requires review of file classes, entrypoints, dependencies and permissions before the existing preview/import flow. Source edits after capture cannot replace the retained bundle. Saved export/reimport preserves complete identity.

[Verification](verification/skill-directory-import-component-20260918.json) passed **80 distinct Rust cases and 67 frontend cases**, strict affected Rust checks, formatting and TypeScript. The actual native import/export fixture supplies the frontend wire data. Initial metadata rejection, APFS fixture limits and recursive stack overflow are preserved with their corrections. This increment is included in the current debug bundle. No GUI or live provider journey ran; native qualification remains **2/17** and the full beta remains unfinished.

## Integrated component — explicit provider-history discovery

[Provider-history discovery](provider-history-discovery.md) now connects an explicit Codex source search and selection to a retained native preview and the existing encrypted import, read, search, context selection and export workflow. The source handles bind the current project and runtime observation. Imported material stays untrusted, with explicit text-projection omissions and non-atomic coverage. Account connection does not discover or import history.

[Component verification](verification/provider-history-discovery-component-20260918.json) passed **85 distinct Rust cases and 85 frontend cases**, strict affected Rust checks, formatting and TypeScript. The frontend consumes exact actual native fixture responses. The initial test-fixture compilation failure and subsequent schema-review correction are preserved; affected provider/native cases passed after correction. Real provider compatibility, startup behavior and GUI acceptance remain unverified. Native qualification remains **2/17**; the full beta remains unfinished. This increment is included in the current debug bundle.

## Integrated component — journal-aware application recovery

Journal-aware application recovery is integrated after **211 distinct Rust cases and 55 frontend cases**, strict affected Rust checks, formatting and TypeScript. New files beneath original parents can be recognized as staged or matching the saved after state using their original recorded identities and metadata. Replacement files, missing acknowledgments and concurrent journal progress remain explicit. Created-parent chains remain Unknown; inspection grants no Apply, replay, repair or writer-release authority. The actual core wire exporter exercised eleven fixture scenarios. Native qualification remains **2/17**; production Apply and the full beta remain unfinished.

[Behavior](integration-application-journal.md) · [Verification](verification/application-recovery-component-20260918.json). This increment is included in the current debug bundle.

## Integrated component — explicit worker tool permissions

[Worker scope](worker-tool-scope.md) saves User command/file limits for an authenticated original worker job, with replacement, revocation, bounded history and exact lost-response recovery. The [desktop controls](worker-tool-scope-desktop.md) start with no permissions selected and preserve pending requests through navigation. Every positive tool response intersects the independently qualified ceiling and reauthenticates the original User decision and current scope. Navigation does not revoke a running worker; returning to its conversation permits fresh scope changes.

[Verification](verification/worker-tool-scope-component-20260918.json) passed **105 distinct Rust cases and 93 frontend cases**, strict orchestrator/desktop checks across all targets/features, workspace formatting and TypeScript. The frontend uses original Rust-produced response bytes. Initial compiler errors, two native test-fixture corrections and three frontend fork-worker startup failures are preserved; the 52 unstarted frontend cases passed with thread workers on unchanged source. No provider or packaged GUI journey ran. This increment is included in the current debug bundle; native qualification remains **2/17** and the full beta objective remains open.

## Integrated component — original worker context refresh

[Original worker context reads](worker-context-reads.md) now carry fresh scoped peer activity and exact evidence details through the original admitted Codex turn. A recent page exposes capture bounds and ingestion lag; an owner-issued cursor retains its earlier head. Exact full-write receipts must become durable before their handles become usable. User exclusions, current authority and required artifact pins remain enforced. Read, answer and approval priority advances on actual acquisition of the shared send slot.

[Verification](verification/worker-context-reads-component-20260918.json) covers **120 distinct Rust cases**, strict provider/orchestrator/desktop checks across all targets/features, and workspace formatting. The connected fixture sends later peer observations to the same synthetic child, reads their exact detail, traverses an older cursor and observes a newer head while preserving one StartTurn and unchanged startup delivery. Other cases cover original-owner boundaries, Stop, before/lost-acknowledgment persistence, deadlines and existing answer/approval/transport behavior. All 503 native inputs remained unchanged within each native phase.

The record preserves two test-only compiler/setup corrections, the source-review fairness correction, the expected-test inventory's omission of eight existing passing transport cases, and a formatting-only test-module ordering correction. Root audited the actual named results and 1,030 original main inputs before integrating 21 exact paths. No functional case is counted twice.

The helper, private pipe and encrypted storage are actual local components; the child, mount and runtime qualification are synthetic. No official provider or GUI journey ran. The current debug bundle includes this component and the native team workspace below. Native qualification remains **2/17**, and the complete beta objective remains open.

## Integrated component — native team workspace

The [native workspace](native-team-workspace.md) now displays the selected saved conversation's actual team metadata, matched worker/supervisor observations, worker questions and dependency input records. Context navigation binds the exact selected recipient and preserves imported-history inspection. Declared assignments, sampled observations and validation remain distinct. Independent read lanes keep healthy refresh available while another endpoint is unresolved; stale and unknown results remain explicit.

[Verification](verification/native-team-workspace-component-20260918.json) covers **69 distinct frontend cases and TypeScript**. All 69 initial behavioral cases passed. TypeScript rejected two incomplete test fixtures; their required neutral fields were supplied without production changes, then the 32 affected cases and TypeScript passed. The other 37 cases remain unchanged. Each phase retained 1,029 input hashes. Root authenticated all 1,022 original main inputs and integrated 12 exact source paths. Existing original Rust wire fixtures are unchanged.

The current debug bundle includes this component. It changes no Rust/shared IPC contract; no GUI journey or live provider run occurred. Native qualification remains **2/17**, and the first real worker/supervisor/two-worker journey is still unverified. Original-worker live context reads are integrated separately above.

## Integrated component — original worker answers

[Explicit User answers](worker-input-answers.md) now pass through the original opted-in Codex request, retained transport and encrypted answer ledger. The [desktop controls](worker-input-answers-desktop.md) preserve exact answers across navigation and lost replies, keep independent Stop/status recovery available, and distinguish saved intent, written bytes and native resolution. Unexpected process exit now invalidates outstanding requests durably; interrupted invalidation retains its original recovery obligation.

[Verification](verification/worker-input-answers-component-20260918.json) covers **162 distinct Rust cases and 83 frontend cases**, strict providers/orchestrator/desktop checks, workspace formatting and TypeScript. The final managed-owner, existing-regression, registry and transport run passed 79 cases; 72 unchanged provider cases and 11 unchanged ledger/routing cases are retained from earlier phases. Eighty unchanged frontend cases plus three final Rust-wire compatibility cases supply the frontend total. The fixture is byte-identical to actual encrypted-service output from a synthetic managed worker. Repeated cases are not added together.

The record preserves compiler/lint corrections, the timeout-test correction, two omitted parameterized case names, missing isolated-sidecar staging, and the verification inventory's rejection of four generated Tauri schemas after strict compilation passed. All original inputs were independently unchanged. Root checked the 998 original main-file hashes and integrated 45 exact source paths. Only documentation results changed afterward.

This component is included in the current debug bundle. Native qualification remains **2/17**; no live provider or packaged GUI journey ran. The profile requires fresh qualified admission. Historical receipts restore no execution owner, and written replies establish neither completed work nor descendant quiescence. The full beta and first live-provider journey remain unfinished.

## Integrated component — saved project conversations

[Saved conversations](project-conversations-desktop.md) let the User create, select and rename separate teams and plans within a project. Restart preserves the selected conversation. Original request recovery remains historical, while fresh reads establish the current selection. Candidate, required-check and supervisor readers now accept authenticated conversation-backed selection; legacy single-plan history remains compatible.

[Verification](verification/project-conversations-component-20260918.json) passed **115 distinct Rust/native and 64 frontend tests**, strict orchestrator/desktop all-target/all-feature checks, workspace formatting and TypeScript. Actual encrypted native output supplies the byte-identical frontend wire fixture. The report retains two initial test compiler errors, the real cross-project command collision and its internal namespace fix, and direct-storage test lookup corrections. Sixty-one unchanged passes on corrected production source plus 54 later passes supply the Rust total. Inputs remained unchanged within each attempt: 996 for Rust and 997 for frontend.

This source component is included in the current debug bundle. No live provider or packaged GUI journey ran, native qualification remains **2/17**, and the complete conversation/terminal milestone remains open.

## Integrated component — integration-check record and output ownership

[Fresh check ownership](integration-check-inventory.md) authenticates the original candidate, workspace preparation and approved check history. It records the expected encrypted output reference before publication and commits ownership with the resulting records. The original project retains its batch records through navigation, Stop and permission changes; shared execution records remain application-owned. Exact historical acknowledgments do not rewrite older ownership.

[Verification](verification/integration-check-inventory-component-20260918.json) passed **76 distinct Rust tests**: 16 new ownership cases, 26 check-owner regressions, 24 required-selection cases and 10 supervisor-inbox cases. Strict orchestrator checks across all targets/features and whole-workspace formatting passed. All checks passed on the first attempt with 979 unchanged inputs. Root verified 42 evidence references, raw named results and original main-file bases before integrating five paths and the report. Only documentation verification prose changed after checking.

The fixture runtime and mount evidence remain synthetic. This adds no complete-check validation, descendant reconciliation, writer release, final Apply or complete deletion. Earlier check-execution instability remains unexplained. The current debug bundle includes this component.

## Integrated component — offline database and blob recovery

The [storage backup API](coordinated-backup.md) captures committed SQLCipher state through SQLite's backup mechanism and authenticates every valid physical encrypted blob, including unindexed objects. It holds the actual application lock, retains original interrupted attempts and publishes without replacing an existing destination. Restore preserves saved history, search, captures, command receipts and uncertain execution records in a new data directory; ordinary startup still creates a fresh execution generation.

[Verification](verification/offline-backup-component-20260918.json) passed the complete final storage suite (**172 tests, two intentionally ignored child entrypoints**) and **two application-level recovery tests**, plus strict storage/orchestrator checks across all targets/features and workspace formatting. All 975 inputs stayed unchanged during each final-code check. Root verified 104 evidence references, raw named results and original main-file bases before integrating nine paths and the report. Only documentation results changed after checking.

The report retains the fixture-permission and SQLCipher page-size failures and their corrections. Two existing inventory errors did not recur in diagnostic or full-suite reruns; their original cause remains unknown. APFS rejected invalid UTF-8 filenames, so those filesystem-operation subcases were unavailable; direct path-validator rejection passed. Full managed-workspace backup, key recovery and native qualification remain pending; desktop controls are now integrated above. The current debug bundle includes this component.

## Integrated component — candidate publication ownership

[Candidate publication ownership](integration-candidate-inventory.md) records the expected encrypted frozen merge before writing its bytes. Stage and final records authenticate the original project and candidate inputs; their ownership mappings commit atomically with the original records. Historical inspection distinguishes intact, missing and unverifiable evidence without restoring execution authority. Exact legacy acknowledgments preserve their original behavior.

[Verification](verification/integration-candidate-inventory-component-20260918.json) passed **56 distinct Rust cases**, strict orchestrator all-target/all-feature checks and formatting. The first run supplied 17 unchanged passes; after two corrections confined to one test's expected ownership/error results, the corrected case and 38 remaining regressions passed. Both failures remain in the report; production behavior did not change during verification. Each phase retained 941 unchanged inputs. Root authenticated 81 evidence references, the exact tested Rust bytes and original main bases before integrating five paths and the report. Only documentation results changed after checking.

The fixtures use encrypted temporary stores and synthetic workspace backends. No native provider qualification, completed check batch, Apply authority, physical inventory or deletion is established. This component is included in the assembled build below.

## Integrated component — learning desktop

[Learning controls in the Skills Hub](learning-desktop.md) let the User prepare and stage memory/skill proposals, inspect their retained evidence and recover original save requests. Navigation and late replies preserve current work. A recovered saved receipt can settle persistence without inventing native worker completion. Every proposal remains **Staged · Unevaluated**.

[Verification](verification/learning-desktop-component-20260918.json) passed **35 native and 86 frontend cases** on their first attempts, strict desktop checks, formatting and TypeScript. The native phase retained 487 unchanged inputs; the frontend phase retained 953. Its compatibility tests consume the exact original Rust-produced bytes. Root verified raw named results, 109 evidence references and all original main bases, then integrated 23 exact paths and the report. Only documentation results changed after checking. A [focused accessibility follow-up](verification/learning-accessibility-component-20260918.json) also passed 50 frontend cases and TypeScript with 964 unchanged inputs. Proposal rows have distinct visible identities and action names; explicit successful dismissals restore keyboard focus. The original Vitest worker-start error is retained, followed by the two unstarted cases and TypeScript on unchanged source. The rebuilt app includes these controls; packaged UI verification remains pending; restricted model review, evaluation, approval, activation and rollback remain unfinished.

## Integrated component — worker questions

[Typed worker questions](worker-input-requests.md) preserve the original provider request and bounded question content as durable observations. The approved supervisor receives a review trigger and scoped context; peer visibility remains limited. Sensitive or oversized content reports its availability explicitly. The original stopped worker retains uncertain execution ownership. Original-request answering is integrated in the separate opt-in component above; the live-provider answered-request journey remains unverified.

[Verification](verification/worker-input-requests-component-20260918.json) passed **140 distinct Rust and 44 frontend cases**, strict providers/orchestrator checks across all targets/features, formatting and TypeScript. All 945 inputs remained unchanged within each attempt. The report retains a test-helper visibility error and two test-only lint corrections; functional cases ran once each. Root verified the raw results, 205 evidence artifacts and original main bases, then integrated the 20 reviewed paths. Only the documentation result section changed after checking. Live provider qualification is unchanged; the assembled build below includes this component.

## Integrated components — native record ownership and staged learning

[Native worker record ownership](native-dispatch-inventory.md) atomically attributes fresh observations, their original commands and events to the project authenticated by the original admission. Later navigation and plan changes cannot relabel that history. Exact legacy acknowledgments stay ahead of new ownership checks and do not backfill old rows. The original retained worker still owns uncertain transport; stored history does not recreate it.

[Verification](verification/native-dispatch-inventory-component-20260918.json) passed **39 distinct cases**, strict orchestrator all-target/all-feature Clippy and formatting on the first attempt. Sixteen new encrypted-service cases cover ownership and compatibility; 21 existing managed-pipe cases and two retention cases cover affected dispatch, recovery and approvals. All 924 inputs remained unchanged. Root verified the exact raw names and 46 evidence artifacts, then integrated the three tested Rust files and a documentation-only result update. These fixtures do not qualify a live provider or enable deletion.

[Staged learning core](learning-proposals.md) lets a trusted User caller prepare and save immutable memory or complete skill proposals with pinned original history/skill evidence. Saved versions, historical inspection, uncertain-reply recovery and project ownership are available. Staging keeps proposals outside active memory and Skills.

[Verification](verification/learning-proposals-component-20260918.json) records **105 distinct functional passes**: 35 learning, 40 Skills and 30 imported-history cases. Strict orchestrator checks and formatting passed after a private enum representation correction. The original compile failure, one fixture-setup failure and enum-size lint are retained with exact source phases. Functional results are from the unchanged logic before boxing; the final boxed representation was strict-compiled. Root verified raw names, 142 evidence artifacts and all 11 final paths. The tested lib module hook copied directly because its base matched main; an earlier handoff composition warning was corrected by current source inspection.

Learning desktop controls are integrated above. Restricted model review, isolated evaluation, exact approval, active-version promotion and rollback remain pending. The [integrated main compilation](verification/native-learning-main-checks-20260918.json) passed strict orchestrator all-target/all-feature Clippy and formatting with 937 unchanged inputs; it ran no functional suite or packaged app. The assembled build below includes both components; full functional suites and packaged UI verification remain pending. Component counts overlap earlier suites and are not summed.

## Integrated component — check authentication reuse

[Selection authentication](integration-check-auth-reuse.md) now reuses original receipt and candidate evidence within one held storage gate. Fresh project, plan, dependency and catalog checks remain; later polls reauthenticate, and historical batch validation stays independent. Legacy check owners retain their existing path.

[Verification](verification/integration-check-auth-reuse-component-20260918.json) passed **50 distinct Rust cases**, strict orchestrator checks and formatting. Both the baseline and optimized comparison retained 902 input hashes and used the exact same separately retained helper. Root independently checked the raw named results, 58 referenced artifacts and final source hashes. The shared file was composed without conflicts, preserving the exact existing supervisor-observation accessor. [Combined main checks](verification/check-auth-observations-main-20260918.json) passed five affected Rust cases, strict orchestrator all-target/all-feature Clippy and whole-workspace formatting. All 923 inputs stayed unchanged. The cases cover changed authorization, disabled catalog entries and four actual fixed command outcomes reaching supervisor review; the outcome fixture still observes only the first of two selected checks and retains its unreconciled writer. Root verified exact raw test names, log hashes, source closure and the original retained helper. These cases overlap the component suites and are not added to their counts. The assembled build below includes this component.

Observed poll checks improved from approximately 1.15–1.18 seconds to 1.063, 0.979 and 0.985 seconds. One interval between polls still exceeded the unchanged one-second policy. These are single-run fixture observations; the earlier interrupted check remains unexplained. This component adds no complete-check validation, writer release, Apply or native qualification.

Staged learning core, native dispatch ownership, typed worker questions and learning desktop controls are integrated above. Candidate publication ownership is integrated above; the assembled build includes all these components.

## Integrated component — supervisor check-command observations

The [background check collector](supervisor-check-observations.md) authenticates original integration-command results and routes bounded evidence to the approved supervisor. Exit zero, failure, interruption and unknown outcomes have distinct observed review reasons. Discovery has its own bounded cursor; legacy scan receipts and coverage remain readable. The inbox and context preview display a short summary with expandable original metadata.

[Verification](verification/supervisor-check-observations-component-20260917.json) passed **133 distinct Rust/native cases** (73 retained original passes plus 60 continuation cases) and **157 frontend cases** (156 initial passes plus one previously skipped compatibility case), strict orchestrator/desktop checks, formatting and TypeScript. Two test-only corrections and the missing historical-fixture environment input are preserved with their original results. Source inputs remained unchanged within each phase: 919 for Rust, then 920 after adding the byte-identical actual Rust wire fixture. Root verified 163 evidence artifacts, all 28 final paths and their main bases before integration; only two documentation result sections changed after checking.

These are authenticated command observations from local fixtures with explicitly synthetic runtime evidence. Only the first selected check currently executes; complete-check validation, descendant reconciliation, writer release and final Apply remain unfinished. Worker input observations are integrated above; answering/resuming and worker artifact-check producers remain separate work. The component is included in the assembled build below; full application suites have not been rerun; native qualification remains **2/17**.

## Earlier integrated components — required checks and sync status

[Required-check selection](integration-check-selection.md) saves the User's complete ordered list of approved checks for an exact integration candidate. Immutable receipts preserve original choices through retries, restart and later replacement. The existing check owner binds the complete selected list and rechecks it at reservation, claim, launch and polling; a newer selection invalidates fresh use of the old one. Saved history grants no execution authority.

[Verification](verification/integration-check-selection-component-20260917.json) records **119 distinct passing Rust tests**: 19 unchanged initial selection cases, one diagnostic rerun and 99 existing regressions. Strict orchestrator checks and formatting passed. All 898 inputs remained unchanged within each attempt. Root verified 91 evidence artifacts, raw results and main-file bases before integrating seven exact tested Rust files and one documentation file.

The initial full-list process test returned `Interrupted` instead of `ExitZero`. A test-only diagnostic rerun passed, but the original cause remains unknown; no production or deadline fix is claimed. Existing execution still runs only the first check and retains its unreconciled writer. Complete-check execution, descendant reconciliation, exact final consent and Apply remain unfinished. The desktop selection controls are integrated below; authenticated integration-command observations now reach supervisor review through the component above.

The [desktop selection controls](integration-check-selection-desktop.md) open for an explicitly chosen saved candidate. They load the approved catalog, preserve the selected order and original save identity, recover uncertain replies, and expose a separate current-eligibility inspection. Independent status requests retain pending work through navigation; late replies cannot replace newer state. Saved choices remain data, without Run or Apply authority.

[Desktop verification](verification/integration-check-selection-desktop-component-20260917.json) passed **38 distinct native and 68 frontend cases**, strict desktop Clippy, formatting and TypeScript. The report preserves an enum-size lint failure and two test-fixture type errors with their narrow corrections. Actual Rust output supplies the frontend compatibility fixture. Root verified 185 evidence references and integrated 21 exact paths; only the documentation result paragraph changed after checking. The current assembled bundle includes the component; live provider qualification is unchanged.

The [sync-status correction](verification/inbox-backfill-status-component-20260917.json) accepts backfill progress that advances its revision without moving the forward cursor. It keeps historical counts and remaining-work status visible while rejecting malformed status. All **13 frontend tests and TypeScript** passed with 896 unchanged inputs. Two new cases use explicitly labeled source-derived backfill data; the separate compatibility case consumes the earlier actual Rust status fixture. Both components are included in the debug bundle below.

## Integrated components — journal history and dependency triggers

The [journal history screen](application-run-desktop.md) opens from an explicitly selected authenticated saved review. It exposes run history, recorded steps, retained-data inspection and checkout comparison, including missing or uncertain evidence. Independent recovery preserves the original history, Stop, status and page requests through lost replies and navigation. The Rust controller retains read permits and the application lock until the actual background worker finishes.

[Verification](verification/application-run-desktop-component-20260917.json) passed **51 native and 98 frontend cases**, strict desktop Clippy, formatting and TypeScript. The 467 native and 890 frontend input hashes remained stable per run. Original lint and test-loader failures, narrow corrections, 39 unchanged native passes and 95 unchanged frontend passes are preserved. Root verified 76 artifact references and integrated 20 exact paths; only a documentation-result paragraph changed after testing. Actual encrypted core data and its byte-identical Rust display mapping support compatibility checks. History grants no Apply authority or restored execution owner.

[Dependency review triggers](supervisor-triggers.md) now classify all five authenticated required-input changes. The existing background pump rescans older skipped entries within fixed budgets, alternating with new arrivals so neither is starved. Original command receipts and native-trigger coverage remain readable without duplicate membership. The existing explicit review selector consumes the resulting evidence.

[Verification](verification/dependency-review-triggers-component-20260917.json) passed **89 Rust and 77 frontend cases**, including 15 new Rust and 14 new frontend cases, plus strict checks, formatting and TypeScript. All checks passed their first execution; 885 Rust inputs and the later 886-input frontend phase stayed unchanged. Root verified 56 artifact references and integrated 13 exact paths with two documentation-only result updates. The frontend consumes actual encrypted-service output. Triggers do not materialize dependencies, validate outputs, restore eligibility or start inference.

Required-check selection and its desktop caller are now integrated above. The combined build below includes journal history and dependency triggers. Complete-check execution, descendant reconciliation and exact final Apply consent remain unfinished.

## Integrated component — supervisor context reads

The [retained Codex supervisor session](supervisor-dynamic-reads.md) now routes typed team snapshots and evidence reads through its original scoped read owner. Durable preparation precedes each exact transport reply; concurrent requests retain their original order, with independent write receipts and completion facts. Stop, revocation, core replacement and deadlines remain checked while waiting. Evidence handles remain limited to the original sealed scope. Read traffic does not establish model acceptance, output, completion or decision authority.

[Verification](verification/supervisor-dynamic-reads-component-20260917.json) passed **152 distinct selected Rust tests**, including **36 new cases**, strict providers/orchestrator all-target/all-feature Clippy and whole-workspace formatting. All 878 input hashes remained unchanged during each final-source run. The report retains the test-feature compile failure, duplicate-key parser correction and two verification-driver corrections. Root verified all 78 evidence artifacts, exact tested code and unchanged main dependencies before integrating 23 paths and the report; the only post-test change was documentation.

These are synthetic protocol, encrypted-service and process-fixture checks. Live provider qualification, Claude supervisor tools and durable execution-owner recovery remain outstanding. Journal desktop history and required-dependency review triggers are integrated above. All three components are included in the assembled bundle below.

## Earlier assembled debug build

The [current bundle report](verification/worker-answers-conversations-main-build-20260918.json) records successful strict workspace/all-target/all-feature Rust checks, formatting, TypeScript/Vite and native desktop packaging with **1,021 unchanged build inputs**. Seven ARM/signature checks, the macOS 14.0 minimum and application identity passed. All five relocated bundle files match the exact original build. The development bundle is `/tmp/codeswitchos-target/debug/bundle/macos/CodeSwitchOS.app`.

Both host packages and the explicit Apple Silicon helper target were cleaned before compilation. The app now includes original worker answers, saved conversations, integration-check ownership and offline encrypted database/blob recovery, together with all earlier integrated components. The [previous build report](verification/learning-questions-candidate-main-build-20260918.json) remains historical evidence.

This is an ad-hoc development build. Package inspection launched no GUI, provider or runner helper; full functional suites were not rerun. The component test records remain separate and overlapping counts are not added. Vite's chunk-size warning remains in the raw log. Native qualification is still **2/17**; the first live-provider journey, complete checks, final Apply, approved learning, full recovery, performance, packaged accessibility and signed/notarized distribution remain unfinished.

## Remaining work at a glance

The complete private beta still has six broad workstreams. Their sizes differ, so this is not a completion percentage:

1. Qualify real provider execution, account/configuration boundaries, cancellation and recovery; native qualification remains 2/17.
2. Prove the supervisor and two simultaneous workers, actual shared-context delivery, mid-work dependency refresh and all six provider combinations.
3. Complete required-check execution, exact-result approval and journaled application to the original working tree.
4. Finish supported native resume, both provider-switch directions and opt-in failover.
5. Finish native Skills execution, approved learning and remaining conversation, terminal and workspace features.
6. Complete coordinated backup/restore, deletion, full crash testing, accessibility, performance and signed/notarized distribution.

The first full live-provider journey remains unverified. A build or component test result does not complete these product gates. Full check execution depends on an enforced process-lifecycle boundary that can establish all descendants have stopped; the current child/process-group runner cannot produce that evidence. Test-only runtime factories and caller-supplied reconciliation identifiers cannot establish production eligibility.

## Integrated component — retained application journal

The [journal adapter](integration-application-journal.md) records original effect claims and actual filesystem observations in encrypted storage, atomically with shared writer reservations and ownership inventory. It continuously retains the original saved-review preparation and filesystem sample. Lost acknowledgments reuse their exact transaction; Stop and uncertain effects retain the writer fence. Historical reads expose authenticated run metadata, bounded step pages, missing retained data and conservative checkout classification without recreating an execution owner.

[Verification](verification/application-journal-component-20260917.json) passed **102 distinct tests**, including 25 new journal cases and seven new inventory/fence cases. Genuine encrypted-service fixtures perform add, exchange, displacement and parent creation in temporary repositories. The report preserves the original compile failure and three functional failures, their targeted corrections, 22 unchanged earlier passes and 80 final-source passes. Strict orchestrator all-target/all-feature Clippy and formatting passed. Root independently verified raw results, all source boundaries and 108 referenced files before integrating the exact eight paths and component report.

Production Apply remains unavailable: genuine complete-check and descendant-reconciliation evidence and exact final user consent still lack an admission producer. Matching counters or bytes cannot release a writer or authorize recovery. The desktop history consumer and supervisor context-tool routing are integrated above. The separate debug build above includes the journal; no new full suite, GUI journey or native qualification is claimed.

The [test-only Rust wire producer](verification/application-journal-wire-component-20260917.json) subsequently passed its one explicitly enabled test and exported 11 actual core-read cases from four encrypted temporary-checkout scenarios. These cover empty history, pending observations, Stop, missing data, restart, completed effects and uncertainty. Its 871 inputs stayed unchanged. The two test-only source paths are retained for regeneration; production code and the earlier 102-test evidence are unchanged. The desktop consumer is using these exact serialized bytes for compatibility checks.

## Integrated component — supervisor desktop workflow

The [supervisor controls](supervisor-dispatch-ui.md) are integrated into the production plan screen. Planning and review requests are explicit; review requires selecting exact authenticated trigger evidence. Eligible retained turns show their input preview, digests, expiry and charge exposure for separate confirmation. Original requests survive navigation and component remounting. Independent recovery handles missing preparation, confirmation, Stop, status and page replies, while late responses cannot replace newer state or clear a retained Stop intent.

[Component verification](verification/supervisor-dispatch-ui-component-20260917.json) passed **49 Rust tests and 78 frontend tests**, strict affected checks, formatting and TypeScript, with no failed attempt or runtime-source correction after testing. The native phase retained 451 unchanged inputs; the frontend phase retained 857. Root verified raw named results, all source hashes and 65 evidence references before integrating the remaining 17 files and report. These Rust results are the same selection-reader run described below and are not counted twice.

The three Rust response fixtures distinguish actual eligibility-blocked broker output, synthetic confirmation registry state, and an actual encrypted selection read with synthetic runtime evidence. Successful native supervisor execution, dynamic tools, durable request recovery, genuine reconciliation and all six provider combinations remain unverified or unfinished. Ordinary production requests remain eligibility-blocked. The separate current debug build above includes this workflow; live qualification remains unchanged.

## Integrated component — supervisor review selection

The read-only core and native endpoint now discover review triggers for the exact selected team. They authenticate the original project, selection and current team receipts, derive the current supervisor recipient, and bind each page cursor to the current core and trigger/decision revisions. Missing or changed original evidence rejects the read. A different supervisor UUID remains an unsupported selection transition; generation changes for the same identity require fresh recipient and cursor bindings.

[Verification](verification/supervisor-review-selection-native-component-20260917.json) passed **49 distinct Rust tests**: 17 new core cases, three new native cases and 29 existing plan regressions. Strict orchestrator/desktop all-target/all-feature Clippy and formatting passed on the first attempt. The actual background-worker test retains a read permit and cloned application lock after its awaiting handle is dropped. Root verified all named results and log hashes, then integrated seven exact tested Rust files. All 451 native inputs matched main at integration, so it required no source composition or repeated test run.

The real encrypted-service test emitted a response for frontend compatibility checks, with its runtime evidence explicitly labeled synthetic. The renderer is integrated in the workflow above. This component makes no provider call, restores no execution owner, and adds no native qualification or rebuilt desktop bundle.

## Integrated component — explicit supervisor requests

The [supervisor backend](supervisor-native-dispatch.md) connects explicit planning/review requests to separate supervisor admission, an original retained runner/transport, exact-input confirmation and bounded result proposals. The desktop broker exposes preparation, status, confirmation and independent Stop. Lost replies retain original identities and owners. Typed Codex message-start handling preserves correlation and rejects unknown methods that imitate the diagnostic name. Setup errors retain the actual spawned process when one exists.

[Component verification](verification/supervisor-native-dispatch-component-20260917.json) records **183 distinct passing tests**, including **50 new cases**. The final frozen run passed 164 cases; 19 unchanged earlier passes are retained separately. Strict checks and formatting passed. Earlier fixture, request-ID, protocol-transcript and stale dependency-cache failures remain in the report with their corrections. Root verified raw results, 118 referenced artifacts and all merged bytes, composing the two shared files while preserving all 124 existing desktop commands and adding five supervisor commands.

Production registration still cannot satisfy supervisor qualification, so normal requests are blocked before run registration or spawn. The first native supervisor path supports Codex sealed context; its visible caller and typed context-read routing are integrated above. Claude supervision, live tool qualification and genuine reconciliation remain required. The two frontend wire artifacts have distinct provenance: actual blocked-broker output and synthetic registry confirmation state. These tests do not establish live provider execution.

## Newest combined main verification

The [combined main report](verification/supervisor-application-main-checks-20260917.json) passed **113 affected Rust tests**, strict workspace/all-target/all-feature Clippy and formatting with all **841 inputs unchanged**. It checks the shared execution changes, supervisor request/owner/broker, existing saved-review controller and worker/supervisor execution regressions together. Root inspected every named result and raw log before preserving the report. This run overlaps component tests; its count is not added to them. No full frontend/Rust suite, rebuilt bundle, GUI or provider journey ran.

## Integrated component — application writer reservations

The [application resource domain](application-execution-reservations.md) now participates in the same physical writer exclusion as workers, checks and workspace lifecycle operations. Reservations and each compact progress head authenticate their original immutable journal receipts. Stop, restart and uncertain observations preserve the writer fence; matching claim/observation counts never release it. Exact acknowledgment recovery compares the original transaction before consulting changed current state.

[Component verification](verification/application-execution-reservation-component-20260917.json) passed **76 distinct Rust tests**, including **32 new cases**, strict orchestrator all-target/all-feature Clippy and formatting. Temporary encrypted stores exercise both reservation orderings, competing connections, discarded replies, changed source guards, tampering and all 64 retained reservations. All 815 inputs remained unchanged. Root independently checked every named result, raw log, 34 referenced artifacts and the current main boundaries before merging five source/documentation paths and the report.

The journal adapter is now integrated above; complete checks, exact final consent, the production Apply owner and its Stop/shutdown wiring remain unfinished. This component performs no application effects and does not establish writer release, native qualification or a new desktop build. The supervisor backend and visible controls are integrated above; the journal adapter is integrated above with separate verification.

## Integrated component — saved-review desktop workflow

The [review UI](integration-application-review-ui.md) now connects explicit clean-candidate selection, native preparation, original-request Stop/recovery, authenticated history, incomplete-data inspection, metadata pages and frozen checkout classification. It retains requests across navigation and remounting. Independent recovery lanes handle preparation/read responses that never arrive and repeat only the exact cached page when a page response is lost. Native revisions and action epochs prevent late original or recovery replies from changing newer work.

[Frontend verification](verification/application-review-ui-component-20260917.json) records **113 distinct passing cases** and successful TypeScript checking. Its 208 passing assertions include 95 repeats across affected reruns; those repeats are not added to the distinct count. The final controller/wire-renderer run passed 42 cases with all 811 inputs unchanged. The first type-check error, its type-only fix, later runtime corrections and exact raw Rust response provenance remain recorded. Root independently verified the raw results, evidence hashes, complete copy inputs and current main boundaries before merging 16 code/fixture paths and the immutable report.

The actual Rust fixture is delivered through mocked frontend transport in these tests. No packaged GUI journey, new full suite or rebuilt application is claimed. The shared application writer reservation is integrated in the newer component above. Live supervisor execution, complete checks and final Apply approval remain in progress or outstanding; the journal adapter is integrated above.

## Integrated component — native saved-review controls

The [native controller](integration-application-review-desktop.md) retains the original review preparation owner and cancellation token through preparation, uncertain persistence and exact Retry. Independent Stop/status commands remain available while work runs. Historical lookup and bounded reads expose authenticated receipts, incomplete-data inspection, metadata pages and frozen checkout classifications; saved history never reconstructs an execution owner.

[Component verification](verification/application-review-desktop-component-20260917.json) passed **39 unique targeted Rust tests**: 16 new review-controller cases and 23 existing candidate regressions. Strict desktop all-target/all-feature Clippy and formatting passed. The only post-test correction introduces an equivalent test-only type alias; its original lint failure is retained and the final source was reconstructed against the functionally tested hash. Root verified 810 input hashes, unchanged main dependencies, six exact source/documentation paths and the immutable report before integration. A real encrypted-service test emitted Rust response bytes for frontend compatibility checks.

The frontend is integrated in the newer component above, including lost-response recovery and exact timestamp handling. These are component results; the current debug build includes them, while GUI verification and native qualification remain separate. The application journal is integrated above; complete checks, exact final consent and production Apply remain outstanding.

## Integrated component — review history after restart

The [history backend](integration-application-review-history.md) discovers original saved-review requests after restart. It authenticates each complete phase chain and its candidate/source evidence, and reports missing, replaced or malformed records instead of silently omitting them. Pages contain at most 16 committed keys; opaque cursors bind the project, current core and fixed lexical high key. Results are historical evidence, with physical blob availability and current-input eligibility checked separately.

[Component verification](verification/application-review-history-component-20260917.json) passed **50 targeted Rust tests**: four storage pagination tests and 46 saved-review codec/service/history tests, including **11 new cases**. Strict storage/orchestrator all-target/all-feature Clippy passed. Formatting passed after alphabetizing two module declarations; the final formatter-only change was reconstructed against the tested source hash. A prior compile error in the new navigation fixture was corrected without changing production behavior. All 801 inputs stayed unchanged within each verification attempt; six source/documentation files and the report were merged after checking the complete main baseline.

Desktop review controls are integrated in the newer components above. Live supervisor execution, complete checks, final approval and production Apply remain in progress or outstanding; the application journal is integrated above. This component is included in the current debug bundle and does not advance native qualification.

## Newest combined check

The [combined main check](verification/review-trigger-main-checks-20260917.json) passed strict workspace/all-target/all-feature compilation and Clippy, plus formatting, with all **797 recorded inputs unchanged**. It includes saved application reviews and the supervisor trigger pump together. Root verified the original terminal result, logs and every current input hash before recording the result. Functional test evidence remains in the two component reports; the full suites and desktop bundle were not rerun.

## Integrated component — saved application reviews

The [saved-review backend](verification/application-review-component-20260917.json) is integrated after **62 distinct passing Rust tests**, strict orchestrator Clippy and formatting. It saves authenticated candidate provenance, original-content references, encrypted metadata and extended attributes before marking a review ready. Historical reopening, incomplete-data inspection and checkout classification preserve evidence without restoring an execution owner. Original checkout contents, Git index and HEAD remain unchanged by review preparation.

The tests comprise 16 codec cases, 22 encrypted-service cases and 24 candidate regressions. Original failures exposed a duplicated database guard and an obsolete project-navigation fixture; both were corrected. Final codec changes address lint spelling only. All 799 inputs remained unchanged within each verification step, and root independently checked all 62 passing names, original failures, 89 evidence artifacts, final sources and current main boundaries before merging six files and the report.

This backend does not execute application effects or establish complete checks, final user consent, desktop review controls or native qualification. Recovery for newly created paths remains explicitly unknown without actual per-step observations. It is included in the current debug bundle; the full application suites were not rerun.

## Integrated component — supervisor review triggers

The [supervisor trigger pump](verification/supervisor-trigger-pump-component-20260917.json) passed **73 distinct Rust tests and 11 frontend tests**, strict orchestrator/desktop Clippy, formatting and TypeScript. Bounded scans after inbox ingestion record authenticated worker blockers and completion observations for the current supervisor. Desktop status distinguishes historical trigger totals from ingestion and classification backlog. Tests cover restart, lost replies, competing pollers, changed recipients and idle scans without new writes; the frontend consumes actual Rust-serialized status.

All 790 inputs remained unchanged during both attempts. The first frontend launcher stopped before tests when pnpm attempted dependency repair; direct existing-tool execution subsequently passed without reinstalling dependencies or repeating successful Rust checks. Root independently verified raw results, source boundaries, all main baselines and the final documentation-only change before merging eight files and the component report.

This component and observation ownership are included in the current debug bundle. The explicit supervisor request path and dependency trigger producer are integrated above. Live execution, worker question answering/resume and worker artifact-check producers remain outstanding; typed input observations and integration-command observation triggers are integrated above. Saved application reviews are integrated in the component above. These results do not establish a live supervisor or a new native qualification gate.

## Integrated component — observation ownership

[Workspace-observation ownership](verification/workspace-observation-inventory-component-20260917.json) passed **125 distinct tests**, including 14 new cases, strict orchestrator all-target/all-feature Clippy and whole-copy formatting. Intent, expected-evidence and final publication records now retain original-project attribution; the exact expected BlobRef is durable before blob IO. Interrupted publication remains inspectable without reconstructing a live owner.

All 787 inputs stayed unchanged within each verification attempt. The first 25 passing observation cases were retained; two corrected fixtures and the remaining 98 cases passed afterward. The original fixture failures, test-only compile error and lint failures remain recorded. Final Rust differs from functional-test bytes only by an unnecessary-borrow removal and two equivalent assertion spellings; strict checks passed on those bytes. Raw logs, 70 evidence artifacts, final sources and all unchanged main source dependencies were independently checked before merging five files and the report.

This component is included in the current debug bundle. Its original component check did not rerun full application suites or rebuild the bundle. It adds no provider, GUI, native qualification, complete deletion coverage or erasure authority. Durable saved application reviews are now integrated with separate component evidence above.

## Earlier assembled verification and debug build

The [artifact/application integration report](verification/artifact-application-integration-20260917.json) records 54 application and 21 artifact-inventory tests passing together on main. Strict workspace/all-target/all-feature Clippy, formatting, TypeScript/Vite and the debug macOS build passed. Eleven ARM, ad-hoc signature and relocated-bundle/helper checks passed. All 575 recursive source/config/fixture/asset inputs, including literal Rust compile-time resources, stayed unchanged. Raw named results, evidence hashes, current source inputs and both original/relocated bundle hashes were independently verified.

This is a scoped run and a fresh debug build. The full Rust suite, 810-test frontend suite and earlier passing component groups were not rerun; their exact earlier evidence remains separately labeled. No GUI or provider was launched, and no production signing, Keychain/APFS, containment or native execution gate advances. Workspace-observation ownership is now integrated separately and is not part of this build.

## Latest integrated components

[Worker-artifact ownership](verification/worker-artifact-inventory-component-20260917.json) passed 96 unique tests, including 21 new cases, strict orchestrator checks and formatting. New publication stages atomically attribute their records and exact observation/archive references to the authenticated original project. The global pending index remains application-owned. Raw logs, final source hashes and main baselines were independently checked before merging all six files. Original test-oracle and missing-helper failures remain in the evidence with their passing corrections.

[Filesystem application](verification/candidate-application-component-20260917.json) passed 54 exact application tests, strict workspace checks and formatting on its final implementation. Earlier destination, merge and snapshot regressions passed 55 tests on their unchanged source and remain separately labeled. Actual temporary filesystem tests cover retained originals, effect claims, exact observation retries, metadata changes, cancellation and races. Final implementation/test bytes match the tested checkpoint; the only later change corrects and updates documentation.

This is a filesystem primitive with a caller-provided journal interface. The durable application-effect journal, complete combined-check evidence, exact final user approval and desktop Apply remain unimplemented. Recovery that depends on newly created objects needs authenticated per-step journal observations. Metadata coverage is limited to caller-accessible attributes. Neither component advances native qualification. The combined app has passed the scoped verification above; the newer workspace-observation component is verified separately.

An implemented primitive or fixture does not prove its provider, operating-system, packaged-application or beta release gate.

## Latest verification — capture and check ownership together

The [assembled ownership report](verification/ownership-capture-checks-integration-20260917.json) records **112 distinct affected Rust tests**, strict workspace/all-target/all-feature Clippy and formatting, all passing. It covers the new capture and check adapters together, shared storage inventory, project navigation and the corrected original-project proof. All **571 source/config/fixture/asset inputs**, including literal Rust compile-time resources, remained unchanged. Raw named results and source hashes were independently checked after the original process completed normally.

This was a scoped Rust run. The frontend, full Rust suite and desktop bundle were not rebuilt or rerun; the unchanged maximum-metadata case retains its separate component evidence. It predates and excludes the newly integrated artifact and application components described above. Overlapping component and assembled counts are not added together, and no native qualification gate is advanced.

## Earlier desktop build — retained sessions, destination review and plan ownership

The [assembled report](verification/retained-destination-plan-integration-20260917.json) records **395 distinct affected Rust tests**, **nine compile-fail documentation tests**, and **810 frontend tests across 62 files**, all passing. Strict workspace/all-target/all-feature Clippy, formatting, TypeScript/Vite and a fresh debug macOS build passed. All **568 source/config/fixture/asset inputs**, including literal Rust compile-time resources, remained unchanged. All **11 ARM, ad-hoc signature and relocated-bundle/helper checks** passed. The new bundle was not launched for a GUI or provider journey.

The original verification wrapper expected 50 candidate tests but Cargo selected 107, including nested workspace/check cases; all 107 passed. The wrapper stopped at its count assertion. After checking the actual names and unchanged sources, the continuation ran only the remaining groups. No completed group was repeated. The full Rust workspace suite was not rerun, and these overlapping scoped counts are not added to the older 1,623 total. Twelve packaging and fifteen synthetic signing tests retain unchanged original evidence and were not rerun.

## Latest complete snapshot — candidate review, local checks and ownership inventory

The [assembled report](verification/post-components-integration-20260917.json) records **1,623 Rust tests** passed (zero failed, seven ignored, 42 result blocks), **774 frontend tests across 60 files**, strict workspace/all-target/all-feature Clippy, formatting, TypeScript/Vite and the debug macOS build. All **554 source/config/fixture/asset hashes** matched before and after the run, including the recursive literal Rust compile-time include closure. The original process completed normally; no successful group was restarted.

All **11 bundle checks** passed: ARM app/helper identity, ad-hoc signatures, complete-bundle verification, relocation and the relocated helper's fixed unsupported-argument exit. Twelve packaging and fifteen synthetic signing tests are carried forward after unchanged-input/log verification; they were not rerun. This adds no provider, production-signing/notarization or live multi-agent qualification.

The exact relocated bundle's [first native attempt](verification/skills-native-ui-attempt1-20260917.json) stopped at encrypted startup. A SecurityAgent process was present at that observation, but Computer Use explicitly could not access that protected app. No prompt was bypassed and the original app process was left live. The earlier running app was quit normally after read-only confirmation of the synthetic project, approved plan, two history records and two saved section pins. No Skills mutation or successful new packaged journey is claimed yet.

A [later read-only preflight](verification/skills-native-ui-followup-preflight-20260917.json) confirmed the original app process remained live, but Computer Use reported the Mac locked and returned no app content. Whether encrypted startup has since completed is unknown. No app restart, protected-app access or Skills action was attempted.

## Earlier complete snapshot — dependency controls, Skills and runner correction

The [assembled report](verification/dependency-skills-integration-20260917.json) records **1,517 Rust tests** passed (zero failed, seven ignored, 42 result blocks), **728 frontend tests across 55 files**, strict workspace/all-target/all-feature Clippy, formatting, TypeScript/Vite and the debug macOS build. All **520 source/config/fixture/asset hashes** matched before and after that run; later components are recorded separately below. The earlier reproduced runner canary now passes in the complete suite.

Fresh ARM ad-hoc signatures and relocated-bundle/helper checks passed. Twelve packaging and fifteen synthetic signing tests are carried forward only after exact unchanged-input/log verification; they were not rerun. One immutable historical fixture embedded by Rust was outside the initial inventory: its separately recorded during/after hashes match earlier retained evidence. This limitation is explicit in the report.

The bundle has not passed the packaged Skills or dependency UI journey. At that snapshot, native UI preflight reported the Mac locked; it launched no app and attempted no UI mutation. A later read-only preflight is recorded under active implementation below. Earlier imported-history UI observations remain bound to their older bundle. These automated checks add no provider, Keychain/APFS, production signing/notarization or live multi-agent qualification.

## Earlier complete snapshot — candidates, corrected context and native history

The [assembled report](verification/candidate-context-integration-20260917.json) records **1378 Rust tests** passed (0 failed, 7 ignored, 42 result blocks), **652 frontend tests across 46 files**, strict workspace/all-target/all-feature Clippy, formatting, TypeScript/Vite and the debug macOS build. All **446 source/config/fixture hashes** and their inventory remained unchanged. ARM app/helper ad-hoc signatures and relocated-bundle/helper checks passed. Twelve packaging and fifteen synthetic signing tests were retained only after exact unchanged-input/log comparison; they were not rerun.

The initial frontend run retained a Vitest worker-start timeout for `AppProjects.test.tsx` after 646 passing tests. The unchanged focused six-test retry and subsequent complete 652-test suite passed. No production deadline or assertion was weakened, and the first failure remains in the report.

The separate [rebuilt native history journey](verification/history-native-ui-attempt4-20260917.json) verified the retained two-document fixture:

- Encrypted restart restored the exact approved project, saved sections and pins with zero inference calls.
- The actual compiled preview succeeded; a temporary user exclusion changed the preview and omissions without changing saved selection.
- Portable preview showed both documents initially unselected. Explicit reimport preserved two saved records through deduplication, original provenance and both pins.
- A fresh custom-name Save acknowledged success. Filesystem readback verified mode 0600, exact BOM/CRLF and Unicode text, hashes and complete original document objects.
- All 18 original project files and both source inputs stayed unchanged. Native compilation was checked through displayed results/hashes and inclusion/exclusion; full compiled-text extraction is covered by actual Rust wire fixtures and frontend tests.

This verifies the explicit imported-history fixture, not automatic provider-history discovery, native resume, provider delivery, live multi-agent execution or a new native qualification gate. Earlier attempts and complete reports remain unchanged.

## Component history — now included in the latest complete snapshot

- **Original integration-repository owner:** the exact authenticated clean candidate prepares a separate repository through the original managed volume, retained descriptors and current lifecycle exclusion. Early lifecycle uncertainty and partial effects keep the original owner and fence; saved history cannot reconstruct authority. **87 unique scoped tests** passed (31 new, 0 failed, 1 existing native test ignored), plus strict orchestrator Clippy and formatting. Native resource creation, dependency consumption, admitted checks and review/application are not established by these tests. [Component evidence](verification/integration-workspace-component-20260917.json), [contract](integration-workspace.md).
- **Complete Skills registry:** **33 tests**, strict orchestrator Clippy and formatting passed. Full instruction/script/reference/asset/provider-metadata bundles retain exact bytes, modes, sidecar semantics and version hashes in quarantine. Exact dependency inspection distinguishes declared, inspected and unverified native requirements. Explicit scoped desired approval, disable and rollback, authenticated original-command recovery and export are implemented in Rust; effective enablement and execution remain false. Desktop controls are now connected in the separate component below; native compatibility/invocation and skill-aware handoff remain outstanding. [Component evidence](verification/skills-hub-component-20260917.json), [contract](skills-registry.md).
- **Official App Server V3:** **42 scoped tests**, strict checks and its example build passed. The single native run initialized successfully with no unexpected notification, then rejected `config/read` under the frozen guard because it contained an explicit empty system configuration layer. No requirements, command, account or model RPC followed. The actual signal 9, EOF and reap observations do not prove descendant quiescence or provider containment. [Retained negative result](verification/outer-codex-app-server-v3-component-20260917.json).

- **Product Codex initializer:** the fixed singleton `remoteControl/status/changed` notification opt-out is now merged after **100 scoped tests** (90 providers and 10 synthetic native-worker tests, six new), strict affected Clippy and formatting. Production parser, qualification recipes and profile digests are unchanged; no native/account/model call was made. This ordinary product correction is separate from the V3 research run. [Component evidence](verification/codex-initialize-compatibility-component-20260917.json).

- **Official App Server V4:** **62 example tests**, strict checks and its build passed. A narrow source-defined adapter validates the explicit empty system layer without changing access policy, configuration, command frames or deadlines. The sole native run passed its direct helper control and then failed with no retained restricted-stage observation. Restricted launch/input/command/terminal states are unknown; elapsed time only suggests possible deadline expiry during measurement. Post-attempt data equality proves neither cleanup nor descendant quiescence. [Component evidence](verification/outer-codex-app-server-v4-component-20260917.json).

- **Desktop Skills Hub:** connected complete-bundle preview/import, paged registry, dependency inspection, exact desired approval/disable/rollback, original-command receipt recovery and native portable Save. **30 native-adapter tests** (14 new, 16 existing history regressions), **80 focused frontend tests** (38 new, 42 affected), strict desktop Clippy, formatting and TypeScript passed. Actual Rust service output verifies all six file classes, Unicode/modes, receipt bindings and inspection hashes. A chooser-navigation race and allocation-before-bound issue were corrected. Initial compile/test/type errors and a patch-framing repair of the generated fixture remain recorded; all merged files match the tested sources. The later complete application checks passed; the packaged Skills journey remains pending. [Component evidence](verification/skills-desktop-component-20260917.json).

These components postdated the earlier 1378/652 snapshot and are now included in the 1517/728 complete application snapshot above. The earlier [combined compilation/lint check](verification/owner-skills-initialize-main-checks-20260917.json) and component reports remain historical evidence. Component counts overlap earlier tests and are not added to assembled totals; example harnesses remain separate. Native qualification is still **2/17**, and all live execution and remaining beta obligations remain open.

**Official App Server V5:** the diagnostic harness is now integrated after **82 scoped tests**, strict example Clippy, formatting and a release build. Its one native attempt completed in 4.554 seconds: initialization, configuration, requirements and the pre-command check passed, then the fixed command returned a provider-reported spawn error (EPERM). All five frames and 75 progress records were retained. The original outer process was observed terminated by signal 9, with both output EOFs and reap. An exact-PID kernel-log query separately observed denied `/dev/null` read access just before the failure; that is a concrete lead, not proof of the sole cause. No provider/model turn or qualification gate passed. The runtime follow-up agent was stopped by a security filter, so its proposed policy change remains pending. [Component evidence](verification/outer-codex-app-server-v5-component-20260917.json).

**Runner correction:** the subsequent combined application run stopped after 109 desktop tests and 620 orchestrator tests passed, with one orchestrator failure and one ignored test. An unchanged retry reproduced truncated final-result delivery. The corrected runner keeps the live-output limit at 200 ms and permits one second for final delivery after the cleanup attempt returns; other execution limits are unchanged. All **77 runner tests**, the original failing canary, strict affected Clippy and formatting passed. The regression test failed before the fix and passed afterward. These checks do not replace the complete application suite or demonstrate descendant quiescence. [Failure and correction evidence](verification/terminal-delivery-component-20260917.json).

**Exact dependency consumption is integrated:** **150 unique core/workspace and affected regression tests** passed, including 33 consumption cases and four materializer cases. Strict affected checks passed after documented mechanical lint/format changes; the ordinary three-second initialization limit remains unchanged. [Core evidence](verification/artifact-consumption-component-20260917.json). The desktop flow is merged after **28 native tests / 97 frontend tests across eight files**, strict desktop checks and TypeScript. Actual Rust wire fixtures verify exact older-version selection, Prepared state, ended-owner history, withdrawal and LF/TAB/Unicode titles. [Desktop evidence](verification/dependency-inputs-desktop-component-20260917.json). These counts overlap existing tests and do not replace an assembled application pass. Later mid-work refresh, native qualification and the packaged dependency journey remain pending.

## Component included in the 1623/774 snapshot — project ownership inventory

The [ownership-inventory component](verification/project-deletion-inventory-component-20260917.json) is merged after **154 unique tests**, including all 31 new cases, strict storage/orchestrator Clippy and formatting. The first verification attempt passed with all 681 inputs unchanged. Its connection-bound paged scanner handles 11,001 events, shared references and exact original projection bindings; real catalog/history adapters preserve legacy acknowledgment identities. This is a prerequisite for deletion: erasure, complete domain coverage, live-resource settlement and deletion confirmation remain unimplemented. The complete application suite and bundle now include this component. [Contract](project-deletion-storage.md).

## Component included in the 1623/774 snapshot — exact candidate inspection

The [candidate-inspection component](verification/integration-candidate-inspection-component-20260917.json) is merged after **92 unique focused Rust tests**: ten new inspection cases, 24 candidate, 31 workspace-preparation, four archive and 23 merge regressions. Strict workspace/orchestrator Clippy passed. All 376 recorded inputs stayed unchanged during those runs. An initial formatting failure was corrected by applying Rust 2021 formatting to four files; final formatting passed. The report preserves both source checkpoints and distinguishes the mechanical correction from the code used for behavioral tests.

Inspection authenticates the exact saved baseline and worker versions, reconstructs the frozen result and exposes complete paged changes with exact file sides, conflicts, modes and explicit binary/size labels. Four actual Rust wire fixtures support the separate desktop implementation. This is read-only history inspection; combined checks, user approval and working-tree application remain outstanding. The complete suite and debug bundle now include this component; its packaged workflow remains unverified. [Contract](integration-candidate-inspection.md).

## Component included in the 1623/774 snapshot — required-dependency updates

The [dependency-routing component](verification/dependency-inbox-component-20260917.json) is merged after **109 unique Rust tests and 76 frontend tests**, including 14 new core and eight new frontend cases. Strict orchestrator Clippy, formatting and TypeScript passed. All **528 distinct recorded inputs** stayed unchanged; a verification-driver module-name mismatch was corrected without product changes or repeating successful groups. The [integration receipt](verification/dependency-inbox-integration-20260917.json) also records a documentation-only correction of an earlier count that included duplicate path aliases.

Original dependency events now reach the current approved supervisor and exact affected consumer. Separate authenticated cursors preserve ordering and deduplicate route/cursor retries across a real store reopen. Retrieval preserves the original event digest and recipient scope. Queued updates do not prove provider acceptance or model understanding, and do not alter an already-used workspace. Physical mid-work refresh and the actual parallel-worker journey remain outstanding. This component now passes the complete assembled suite; its packaged journey remains unverified.

## Component included in the 1623/774 snapshot — original-owner local checks

The [local-check component](verification/integration-check-execution-component-20260917.json) is merged after **129 unique Rust tests** (30 new) and four deliberately repeated timing-boundary cases. Strict affected all-target/all-feature Clippy and formatting passed. All 368 inputs stayed unchanged during each run. The report retains earlier functional and lint failures; final source differs from the tested functional version only by a narrow private lint allowance, an equivalent test-only type alias and later verification prose.

The original prepared integration owner now freezes approved commands, reserves a non-model writer and runs the first command through the private runner. Exact output, timeout, cancellation and uncertain effects are persisted. Production qualification remains closed. Later commands are deliberately unattempted until genuine descendant-quiescence and workspace-reconciliation evidence exists; no complete-check success, writer release or application is claimed. [Contract](integration-checks.md).

## Component included in the 1623/774 snapshot — candidate desktop inspection

The [candidate desktop component](verification/integration-candidates-desktop-component-20260917.json) is merged after **14 native tests and 69 frontend tests across eight suites** (38 new frontend cases), strict desktop Clippy, formatting and TypeScript. All 718 inputs stayed unchanged during each run. The initial native compile failure and the test-only desktop-state initializer correction remain recorded. Final verification prose is separately hashed; production code matches the checked source.

Project diff now connects explicit artifact-version selection, exact original-command recovery, retained-owner Stop, paged candidate changes and exact baseline/worker/merged file sides. Actual encrypted core output fixtures exercise the wire contract; broker ownership tests are synthetic. Complete application checks now pass. The packaged candidate journey, final approval and journaled application remain pending. [Contract](integration-candidates-desktop.md).

## Component included in the 1623/774 snapshot — Skills ownership mapping

The [Skills inventory component](verification/skills-inventory-component-20260917.json) is merged after **67 unique tests**: 40 Skills cases (seven new) and 27 storage-inventory regressions. Strict orchestrator all-target/all-feature Clippy and formatting passed; all 700 inputs stayed unchanged during each run. The initial 37/40 result is retained. Three test fixtures used event UUIDs instead of the inventory's SQL sequence keys; the test-only correction preserves exact ownership and legacy assertions and includes the real event in the reopen comparison. Production code is unchanged from the reviewed first checkpoint.

New imports and desired scope changes atomically associate the complete registry, original command/event and every retained bundle blob with the originating project. Disable/rollback preserves historical references; shared bundles retain all project owners. Legacy receipts remain unmapped and unchanged. This supports future deletion; erasure, complete domain coverage and physical-resource settlement remain outstanding. [Contract](skills-inventory.md).

## New component after the complete snapshot — retained dependency sessions

The [retained-session component](verification/retained-dependency-session-component-20260917.json) is integrated after **134 unique Rust tests** (16 new), **nine compile-fail documentation examples** (two new), strict orchestrator/desktop all-target/all-feature Clippy and formatting. All 392 recorded inputs stayed unchanged during each attempt. The initial compile errors, a test-only lint failure and a verification-driver default error remain preserved. The final affected test passed again after replacing an inert borrow's explicit drop with a lexical scope; production assertions and visibility were preserved. Final verification prose is separately hashed.

An explicitly queued dependency worker now hands its original returned-Ready native owner, workspace resources, pending acknowledgments and bounded observations back to the original session. Attempt cancellation stays separate from User Stop; the session retains its original lock and workspace until Stop or shutdown. Legacy ordinary callbacks retain their one-shot behavior. This does not provide physical refresh, writer release, descendant-quiescence proof or a fresh execution turn; pre-Ready native setup failures retain the prior cleanup behavior. The complete application snapshot above predates this component. [Contract](retained-dependency-session.md).

## New component after the complete snapshot — destination preview core

The [destination-preview component](verification/integration-destination-component-20260917.json) is integrated after **121 unique Rust tests**: 25 new workspace cases, 16 new encrypted-service cases and 80 existing regressions. Strict workspace/orchestrator all-target/all-feature Clippy and formatting passed on the first attempt. All 348 recorded input hashes stayed unchanged during every check. All nine Rust files are exactly the tested version; only documentation verification wording changed afterward.

The service authenticates the saved clean candidate and original capture before reading the original checkout. It reports affected path contents/modes, collisions, capture drift and bounded current HEAD/index metadata, preserving unrelated local changes. Two passes detect observed drift; the result remains explicitly non-atomic. Cached digest-bound pages do not reread files or imply freshness, approval or application. Five actual Rust wire envelopes support the separately verified desktop consumer. Final checks, exact consent and journaled application remain outstanding. [Contract](integration-destination.md).

## New component after the complete snapshot — destination desktop controls

The [destination desktop component](verification/integration-destination-desktop-component-20260917.json) is integrated after **23 native tests and 105 frontend tests across ten suites**, strict desktop all-target/all-feature Clippy, formatting and TypeScript. All 758 inputs stayed unchanged during each run. The first frontend run passed 103 cases and failed two existing broad selectors; narrowing those selectors preserved their assertions and passed the complete focused suite. Production code and the native test inputs stayed unchanged. Five exact Rust service responses cover the ordinary, unchanged, dirty, stopped-plan and paged cases.

Explicit observation, frozen digest-bound paging, cancellation and original request retention are connected. Dropping an awaiting UI task keeps the actual observer's reservation until its worker exits; Stop and shutdown still reach the original token. The view distinguishes a saved observation from current eligibility and provides no check execution, final approval or application. The packaged journey remains unverified.

## New component after the complete snapshot — plan ownership mapping

The [plan inventory component](verification/plan-inventory-component-20260917.json) is integrated after **60 unique Rust tests** (ten new), strict orchestrator all-target/all-feature Clippy and formatting. All 404 inputs stayed unchanged per attempt. The initial run passed nine of ten new tests; the remaining fixture incorrectly expected a stale ownership row after an ordinary unindexed companion write, which correctly clears that row to unmapped. The corrected assertion also verifies that altered source metadata cannot authorize a fresh plan change. Production code is unchanged from the reviewed first version.

Every new plan mutation atomically maps its projection, original command and event to its project. Fresh changes authenticate the complete original plan receipt while holding the existing dispatch guard through commit. Exact legacy/racing retries preserve their old receipts without backfill. No path-looking text becomes a resource, and no project erasure is enabled. [Contract](plan-inventory.md).

## New components after the assembled build — capture and check ownership

The [capture ownership component](verification/capture-inventory-component-20260917.json) is integrated after **86 unique Rust tests**, including 26 new cases, strict storage/orchestrator checks and formatting. Exact archive chunks, domain records and immutable receipts gain atomic project attribution; the cross-project pending index stays application-owned. All readers and writers support the complete 515-chunk bound plus the excluded original-root reference. The maximum-bound fixture exercises real encrypted metadata commits, without allocating a 4 GiB archive. [Contract](capture-inventory.md).

Fresh ownership now rejects older authentic project heads when later immutable primary or navigation receipts exist, including a missing catalog head. Three regressions first failed against the old helper; all four final rollback cases passed with later original commands/events retained. These are scoped read-view substitutions, not physical database rollback tests. Original failures and subsequent formatting-only corrections remain in the component evidence.

The [project-check ownership component](verification/project-check-inventory-component-20260917.json) is integrated after **80 unique Rust tests**, including 13 new cases, strict checks and formatting. All 415 frozen inputs remained unchanged during verification. New check catalogs, definitions, commands and events gain project ownership through the same authenticated helper; command strings create no resource references. Exact legacy retries remain unchanged and unmapped in both components. [Contract](project-check-inventory.md).

**Active implementation:** artifact ownership and the filesystem application primitive are integrated and passed the [75-test assembled verification and fresh debug build](verification/artifact-application-integration-20260917.json). Workspace-observation ownership is integrated with separate component evidence, and the bounded saved application review backend is integrated with separate component evidence. The packaged Skills journey remains unverified: the latest read-only preflight found the Mac locked and the original app still running. Production check qualification and the first real worker, supervisor and two-worker journeys remain unproven.

## Earlier component follow-ups — sources now in the complete snapshot

- **Authenticated candidate:** current approved project/team/assignment bindings and the exact common baseline/two published artifacts produce a durable clean merge or complete conflict record. Historical reopen authenticates original encrypted input/receipt evidence and reproduces the frozen result. The service has no renderer endpoint, native owner, execution or review/application authority; required dependencies fail explicitly until consumption receipts exist. Eight files were integrated after **113 scoped tests** (25 new), strict Clippy and formatting. [Contract](integration-candidates.md), [component evidence](verification/integration-candidate-component-20260917.json).
- **Compiled-preview correction:** the renderer now matches the compiler's hash of `[providerInput, omissions, maxBytes]`, preserving omission order and Rust field order. Only no-plan empty text uses its raw byte hash. Actual Rust service fixtures reproduce three compiled-response failures in the original validator; the fixed consumer passes **66 focused tests in six files**, including 14 new wire/renderer assertions, plus TypeScript. Compiler semantics are unchanged. [Evidence](verification/history-context-hash-component-20260917.json).
- **Historical native history finding:** the resumed packaged walkthrough verified exact BOM/CRLF preview/import, saved refresh/search/read and independently selected context pins, then exposed the hash contract defect above. At that checkpoint, rebuilt compilation and Save/reopen/reimport were pending. [Native attempt 2](verification/history-native-ui-attempt2-20260917.json) is retained unchanged; the rebuilt follow-up is recorded in the latest section above.
- **Official App Server V1:** 24 synthetic tests, strict checks and its example build passed. Its one native attempt passed the direct helper control, then failed restricted startup reading the absent `/etc/codex/requirements.toml`. Only initialize was written; no initialize response, command/account/model RPC or matrix acceptance followed. Signal failure and later read-only fixture inspection do not establish descendant cleanup. [Retained result](verification/outer-codex-app-server-v1-component-20260917.json).
- **Official App Server V2:** 27 scoped tests, strict checks and the example build passed. Its only policy change allowed literal `/etc` metadata access. The single native run passed the direct helper control and reached an initialize response, then failed the frozen user-agent/notification contract. Only initialize was written; no later command/account/model RPC followed. One cancellation, signal 9, full EOF and reap were observed, without independent descendant-quiescence proof. [Retained negative result](verification/outer-codex-app-server-v2-component-20260917.json).

These component sources are included in the latest snapshot. Candidate and frontend regressions were exercised by the assembled suites; Cargo workspace tests compile the example targets but do not execute their unit-test harnesses. The V1/V2 example counts (24/27) remain separate component evidence and were not included or rerun. Overlapping counts are not added to assembled totals. Native qualification remains **2/17**; live worker/supervisor, dependency consumption, combined checks, exact reviewed application and the complete beta scope remain required.

## Previous complete snapshot — selected history and merged repositories

- **Connected selected history:** explicit text/portable file preview and selected-document import, encrypted raw bytes, authenticated list/read/search/reopen, separate exact section pins and actual compiler preview. Native Save retains the core-built export while the dialog is pending, creates a new file exclusively, verifies exact bytes through the held descriptor, and reports the chosen filename. Imports do not call a provider or automatically select context. [Desktop contract](selected-history-desktop.md), [core contract](project-history.md).
- **Persistence and recovery:** original pending mutation identities survive navigation and reconcile against their originating project. Indexed receipt discovery removes a lifetime cap on selection changes. Schema 1 stores migrate transactionally to schema 2; encrypted schema 1 backups restore into a new migrated destination with the source unchanged.
- **Merged repository:** a clean immutable merge materializes exact bytes and executable flags into a separate Git repository. The original parent and partial effects stay retained through failure, cancellation and uncertainty; exact merge provenance remains distinct from a captured source. Artifact eligibility, native writer admission, combined checks and reviewed application remain required. [Contract](merged-candidate-materialization.md).

**Assembled verification:** **1353 Rust tests** passed (0 failed, 7 ignored, **42 result blocks**) and **638 frontend tests across 45 files** passed. Strict workspace/all-target/all-feature Clippy, formatting, TypeScript/Vite and the debug macOS build passed. At that snapshot, all **424 source/config/fixture hashes** matched before, after and current files. Fresh ARM app/helper ad-hoc signatures and relocated-bundle/helper checks passed. Twelve packaging and fifteen synthetic signing tests are carried forward after exact unchanged-input and retained-log verification; they were not rerun. See the [immutable assembled report](verification/history-materialization-integration-20260917.json).

The report authenticates the 28-file desktop/UI handoff and merge receipt, plus the earlier core/materializer [component records](verification/history-materialization-components-20260917.json). Overlapping component counts are not added to the assembled total. Original compile/test failures and their corrections remain in the component logs.

**Historical packaged observations:** the [first partial report](verification/history-native-ui-attempt1-20260917.json) retained a chooser/automation timeout, with completion unknown and all original files unchanged. The [resumed attempt](verification/history-native-ui-attempt2-20260917.json) then verified import/search/pins and exposed the compiled-preview hash mismatch. The separate correction and rebuilt successful restart/compile/exclusion/reimport/Save are covered by the latest report above. These earlier reports and their original limitations remain immutable.

Native qualification remains **2/17**. No live provider/model qualification is claimed; the first live worker, supervisor and two-worker journeys remain required.

## Earlier component increment — snapshot merge and outer-sandbox experiment

- **Snapshot merging:** complete immutable file trees, independent byte/mode composition, bounded cancellation-aware processing and explicit conflicts. No automatic conflict resolution, physical candidate, approval or application is implied. [Contract](snapshot-merge.md).
- **Actual standalone experiment:** the direct fixed-helper control passed all ten synthetic read/write-open checks. The restricted process aborted in dyld before output. An exact-PID Sandbox diagnostic recorded `file-read-data /`; a missing loader permission is the working hypothesis. The negative result remains retained. [Experiment](outer-sandbox-canary-v1.md).
- **Combined main-worktree checks:** 189 workspace tests and 17 canary tests passed, with strict workspace/all-target/all-feature Clippy and formatting. The new merge's 23 cases are included in the 189 total. Two existing workspace opt-in cases remain ignored. [Evidence](verification/merge-outer-canary-components-20260917.json).

These are scoped component checks. The full application suite, frontend suite and desktop bundle were not rerun for this increment. The immutable report below preserves the earlier complete application snapshot; the newer assembled report above includes these components. Native qualification stays at **2/17**; the failed standalone experiment establishes no containment or provider gate.

**V2 follow-on passed:** adding only literal-root directory read access allowed the same measured helper to start. Its complete restricted matrix passed: repository read/write-open allowed, `.git/HEAD` readable but write-open denied, and protected/cache/temp reads and write-opens denied. Both stages exited 0 with complete streams, reaped leaders, pristine fixture and unchanged measurements. V2 sources are now integrated; 19 synthetic tests, strict example Clippy, formatting and the example build passed in the isolated copy. [Evidence](verification/outer-canary-v2-component-20260917.json).

This local unsupported mechanism has not yet been tested with official provider startup, actual byte writes, network operations or descendant cleanup. Native qualification remains **2/17**. The first failed experiment and earlier component report are immutable. At this earlier checkpoint, the selected-history core, desktop flow and exact candidate materialization remained outstanding. The newer assembled increment above includes the core, physical materializer and connected desktop flow; the imported-history fixture is now packaged-verified separately above; reviewed integration remains open.

## Previous complete application snapshot — explicit native experiment controls

| Component | Implemented behavior | Still required |
| --- | --- | --- |
| Original experiment owner | Separate positive/restricted requests, original claims and bounded streams, runtime metadata observation | Actual signed native experiment and qualification |
| Desktop controls | Six strict IPC commands, one retained owner, independent Stop, live/history reads, original request retention | Actual prerequisite-backed native stages and qualified execution |
| Signing support | Startup diagnostic access and separate development-signed copy workflow | Matching macOS profile, actual signing and Keychain acceptance |
| Recovery | Exact retained acknowledgments and uncertainty after owner loss | Independent descendant quiescence and resource retirement |

**Assembled verification:** **1267 Rust tests** passed (0 failed, 7 ignored, 42 result blocks), and **606 frontend tests across 41 files** passed. Strict workspace Clippy, formatting, TypeScript/Vite and the debug macOS bundle passed. All **392 source/config/fixture hashes** and the complete inventory remained unchanged. ARM ad-hoc signatures and relocated-bundle/helper checks passed. Twelve packaging and fifteen synthetic signing tests are retained after exact unchanged input comparison. See the [experiment controls report](verification/experiment-controls-integration-20260916.json).

The original assembled failure is preserved: an oversized malformed-frame fixture returned a startup timeout. Its unchanged focused rerun passed. Removing the fixture's external `dd` dependency preserves the oversized-frame assertion and all production deadlines; it does not prove the original delay's cause. The subsequent focused suite and fresh assembled run are recorded separately.

These checks use synthetic protocol/platform fixtures. No actual matching-profile signing, native Keychain/APFS qualification experiment or provider/model call occurred. The [exact rebuilt native GUI check](verification/experiment-controls-native-ui-20260916.json) passed startup diagnostic visibility, encrypted reopen, signing-unavailable preparation, independent Stop/navigation retention and restart with no saved reservation. The approved plan hash and all 18 fixture files stayed unchanged. Native qualification remains **two of seventeen gates**; the one-worker, supervisor and two-worker journeys and complete beta are still required.

The [startup boundary assessment](native-startup-boundary.md) and [pinned external-sandbox findings](codex-external-sandbox-feasibility.md) are source/platform research, not execution evidence. The exact-snapshot merge component and standalone outer-canary harness are now integrated and checked separately above; they remain outside this immutable assembled snapshot.

## Previous assembled increment — validation preparation and positive control

| Component | Implemented behavior | Still required |
| --- | --- | --- |
| Independent artifact repository | Exact snapshot bytes, independent Git objects/index, retained partial resources and bounded disk accounting | Dependency consumption and integration behavior |
| Validation preparation | Exact artifact/check provenance, current approval and plan, original separate volume, global lifecycle exclusion and durable settlement | Native command admission, actual check execution and results |
| Positive-control runner | One durable fixed launch claim, original held fixture/configuration, actual runner stream and terminal evidence | Separately requested restricted provider stage and actual native qualification |
| Recovery | Original retained pre-effect/final acknowledgments; uncertain mutations and launches stay fenced | Independent quiescence, reconciliation and safe resource reuse |

**Assembled verification:** **1186 Rust tests** passed (0 failed, 7 ignored, **42 result blocks**). Strict workspace/all-target/all-feature Clippy, formatting, TypeScript/Vite and the debug macOS bundle passed. All **371 source/config/fixture hashes** and the complete inventory remained unchanged. ARM app/helper ad-hoc signatures and relocated-bundle/helper checks passed. The unchanged **569 frontend tests** and **12 packaging tests** were carried after exact source/configuration comparison. See the [validation and control report](verification/validation-control-integration-20260916.json).

Scoped component results were 141 workspace tests (21 new), 100 validation-owner tests (21 new) and 162 positive-control tests (22 new). These overlapping groups are not additive. Retained logs include the corrected canonical lifecycle UUID, Darwin allocation-unit accounting and dependency/test-style failures. Production deadlines and behavior assertions were not relaxed.

[Native project controls](verification/project-controls-native-ui-completed-20260916.json) passed on the exact previous 1122-test bundle after desktop access resumed. The app displayed staged, unstaged and untracked patches, retained separate simulation/production plans, and restored both approved hashes after restart. All 18 fixture file hashes and inventory were unchanged. The [rebuilt-bundle follow-up](verification/validation-control-native-ui-20260916.json) separately passed encrypted startup and restoration of the exact approved fixture plan, with all repository hashes still unchanged.

No real provider/model call or native qualification experiment occurred. Synthetic components do not qualify APFS/Keychain acceptance, actual runtime containment, subscription routing, descendant cleanup or live workers. Native qualification remains **two of seventeen gates**. The restricted App Server stage, postlaunch configuration observation and startup diagnostic access are merged separately below. All six role combinations and the complete beta backlog remain required.

**Historical snapshot boundary:** startup diagnostics, runtime observation, restricted canary, desktop controller, IPC, renderer controls and development signing following this 1186-test snapshot are covered by the newer assembled report above. Its original checks and native UI evidence remain unchanged.

Contracts: [materializer](retained-snapshot-materialization.md), [validation preparation](artifact-validation-workspace.md), [positive control](experiment-positive-control.md).

## Previous assembled increment — artifact checks and execution intents

| Component | Implemented behavior | Still required |
| --- | --- | --- |
| Artifact check request | Exact settled artifact and active User-approved check binding; immutable bounded requests; current prerequisite inspection | Separate validation repository, native command admission and actual exact-input check results |
| Experiment execution intent | Original staged owner, fixed V5 launch descriptions and App Server frames, fresh measurements, held fixture and immutable receipts | Explicit live execution owner, one-shot launch/input claims and authenticated native streams |
| Intent recovery | Exact acknowledgment recovery; fresh pending commit rechecks Stop/deadline/source/held resources; history grants no owner | Native execution recovery and independent quiescence/reconciliation |

**Assembled verification:** **1122 Rust tests** passed (0 failed, 7 ignored, **42 result blocks**). Strict workspace/all-target/all-feature Clippy, formatting, TypeScript/Vite and the debug macOS bundle passed. All **365 source/config/fixture hashes** and the complete inventory remained unchanged. ARM app/helper signatures and relocated-bundle/helper checks passed. The unchanged **569 frontend tests** and **12 packaging tests** were carried after exact source/configuration comparison. See the [execution and check intent report](verification/execution-check-intents-integration-20260916.json).

The execution-intent component passed 129 unique scoped tests, including 21 new; artifact-check requests passed 45, including 14 new. Component logs retain an initial isolated-copy compile error from missing borrowed schema fixtures and a corrected zero-match test filter. No behavioral test or production deadline was weakened.

Both components preserve requested data and report missing prerequisites. No provider/model call, native Keychain/APFS experiment, enrollment or qualification operation occurred. Native qualification remains **two of seventeen gates**. Current-bundle GUI checks await the existing Mac-unlock request.

**Historical snapshot boundary:** retained repository materialization, validation preparation and the positive-control runner are covered by the newer report above. The original 1122-test report and its earlier GUI-blocked observation remain unchanged; the later native GUI report records restored desktop access and completed checks.

Contracts: [artifact check requests](artifact-check-requests.md), [execution intents](experiment-execution-intent.md).

## Previous assembled increment — artifacts and experiment foundations

| Component | Implemented behavior | Still required |
| --- | --- | --- |
| Artifact publication | Authenticated source/fence, exact retained-byte retries, encrypted immutable archive, bounded history and pending claims | Validation execution, dependency consumption, integration and independent writer/quiescence reconciliation |
| Configuration staging | Original-owner fixed TOML, separate home/provider-home/runtime scratch, companion journal and retained failure resources | Actual signed Keychain/APFS acceptance, effective provider configuration and native experiment launch |
| Held canary anchor | Original descriptor duplicates, six fixed identities, fresh pristine checks before lending repository cwd | Current core/reservation/mount authority and authenticated launch/stream provenance |
| Runner V5 | Distinct experiment/attempt/stage correlation; NIL model IDs; strict model-transport rejection; V3/V4 preserved | Original-owner run journal and exact launch binding |
| Response parser | Strict bounded initialize/command replies, positive-control precheck, raw/decoded hashes and explicit caller claims | Authoritative collection, qualification producers and enrollment |

**Assembled verification:** **1087 Rust tests** passed (0 failed, 7 ignored, **42 result blocks**). Strict workspace/all-target/all-feature Clippy, formatting, TypeScript/Vite and the debug macOS bundle passed. All **360 source/config/fixture hashes** and the complete inventory remained unchanged. ARM app/helper signatures and relocated-bundle/helper checks passed. The unchanged **569 frontend tests** and **12 packaging tests** were carried after exact source/configuration comparison. See the [artifact and staging report](verification/artifact-staging-integration-20260916.json).

Component logs preserve initial compilation, stale-build and canonical request-digest failures with their corrections. Production deadlines and acceptance assertions remain unchanged. These are synthetic/local component and packaging checks: no provider-runtime, account or model call, native Keychain/APFS experiment, enrollment or qualification operation occurred. Native qualification remains **two of seventeen gates**. Current-bundle GUI checks await the existing Mac-unlock request.

Next work connects the original owner, explicit execution intent, staged configuration, held fixture, durable launch/input claims and authenticated streams. Artifact validation and consumption remain separate work. All six supervisor/worker combinations and the full beta backlog remain required.

**Historical snapshot boundary:** artifact-bound approved-check requests and original-owner execution intents are covered by the newer assembled report above. The 1087-test report remains unchanged.

## Previous assembled increment — exact output capture and fixed canary collection

| Component | Implemented behavior | Still required |
| --- | --- | --- |
| Worker-output capture | Exact retained bytes/modes, ignored and untracked files, deletions, bounded archive encoding and cancellation; full fresh observation comparison | Artifact publication, authenticated provenance, independent quiescence/fence release and materialization |
| Fixed runner canary | Five compiled targets; bounded read and write-open observations; strict identities/modes/links; held no-follow path traversal | Original-owner native launch, positive/restricted controls and separate coverage for actual writes/network/startup/descendants |
| V2 recipe | Concrete fixed sidecar semantics, measured-helper binding, separate runtime scratch and exact source provenance; V1 preserved | Physical configuration staging, effective configuration and executed-image observations |
| Result collector | One bounded strict JSON line, exact case order/nonces/terminal claims, positive controls and narrow comparison; original-byte hashes | Authenticated stream/launch provenance; parsed data remains unverified and nonexecuting |

**Assembled verification:** **1001 Rust tests** passed (0 failed, 7 ignored, 41 result blocks). Strict workspace/all-target/all-feature Clippy, formatting, TypeScript/Vite and the debug macOS bundle passed. All **341 source/config/fixture hashes** and the complete inventory remained unchanged. ARM app/helper signatures and relocated-bundle/helper checks passed. The previous **569 frontend tests** and **12 packaging-script tests** were not rerun; exact source/configuration inventories and hashes match. See the [output and canary report](verification/output-canary-integration-20260916.json).

Reviews fixed canonical Git HEAD handling, cancellable baseline hashing, intermediate-directory symlinks and runtime-temp/fixture separation. A focused test caught Serde accepting extra fields on a unit variant despite its strict annotation; the collector now verifies the complete typed JSON shape while preserving original bytes. Component manifests retain the initial failed attempts and final passing evidence. Production deadlines remain unchanged.

No provider-runtime, account or model call, Keychain/APFS experiment, enrollment or native qualification operation occurred in these increments. Canary children use synthetic local files. Write-open is not an actual-byte-write test. Neither matching source reads nor parsed canary JSON proves origin, quiescence, containment or execution authority. Native qualification remains two of seventeen gates, and current-bundle native GUI verification still awaits the existing Mac-unlock request.

**Historical snapshot boundary:** artifact publication and original-owner configuration staging were outside this earlier snapshot; they are included in the current increment above. All six supervisor/worker combinations and complete beta qualification remain required.

Contracts: [capture](worker-output-capture.md), [canary](qualification-runner-canary.md), [V2 recipe](codex-sidecar-qualification-recipe.md), [collector](qualification-canary-collector.md).

## Previous assembled increment — project checks, runtime recipe and signing inspection

| Component | Implemented behavior | Still required |
| --- | --- | --- |
| Check catalog and review | Immutable literal definitions; exact User approval, disable/revoke; rollback rejection; original receipt recovery; structured editor and bounded history | Sealed worker-output artifacts, validation requests, separately admitted check execution and authenticated results |
| Fixed runtime recipe | Typed unresolved slots; canonical descriptor hashes; pinned schema/provenance binding; measured-file comparison without inferred runtime version | Concrete fixed canary, physical configuration staging, instantiated launch and actual boundary observations |
| Signing inspection | Explicit no-argument background read of the app's own metadata; independent of database unlock; fixed reasons and retained last result; no automatic query | Correct signed build and actual data-protection Keychain acceptance |

**Assembled verification:** **944 Rust tests** passed (0 failed, 7 ignored, 39 result blocks), and **569 frontend tests across 38 files** passed. Strict workspace/all-target/all-feature Clippy, formatting, TypeScript/Vite and the debug macOS bundle passed. All **330 source/config/fixture hashes** and the complete file inventory remained unchanged. ARM app/helper signatures and relocated-bundle/helper checks passed. See the [project checks and runtime-recipe report](verification/project-checks-recipe-integration-20260916.json). Twelve packaging-script test results are carried forward after exact source/configuration comparison.

Independent review fixed stale catalog replies after observed revocation, history that could forget a revocation, and a missing schema/provenance link in candidate identity. Component logs preserve the corrected native-UUID UI fixture, Core Foundation array conversion and stale shared Cargo metadata attempts. Final assembled checks use one Rust test thread and one frontend worker; production deadlines are unchanged.

The catalog records definitions and approval only. It does not execute a program or validate a worker's result. Signing tests inject metadata or construct Core Foundation values; no real SecTask, Keychain, APFS, provider/account/model call or profile enrollment occurred in this increment. The fixed recipe proves no staged configuration or startup containment. Native qualification remains two of seventeen gates, and the current bundle's GUI walkthrough still awaits the existing Mac-unlock request.

Output capture, fixed canary, V2 recipe and collection following this snapshot are covered by the newer report above. The 944-test report remains unchanged.

Contracts: [check catalog](project-check-catalog.md), [check review UI](project-approved-checks-ui.md), [fixed recipe and preflight](codex-qualification-recipe.md), [signing inspection](signing-setup-inspection.md).

## Previous assembled increment — native experiment preparation and workspace history

| Component | Implemented behavior | Still required |
| --- | --- | --- |
| Native experiment owner | Durable effect admission; original application-lock/root retention; one-time key handoff; retained create/attach outcomes; fixed synthetic Git fixture; shared Stop and preparation deadline | Actual signed Keychain/APFS acceptance, configuration staging, native producers and independent reconciliation |
| Workspace-history API | Current-core read; exact reservation and bounded journal receipt authentication; rollback/orphan rejection; path-free committed observations | Current physical state and live control remain properties of the original native owner |
| Workspace-history panel | Explicit refresh; validated phase/source progression; stale reply rejection; retained saved observations across navigation | Current-bundle native UI journey |

**Assembled verification:** **911 Rust tests** passed (0 failed, 7 ignored, 39 result blocks), and **449 frontend tests across 32 files** passed. Strict workspace/all-target/all-feature Clippy, formatting, TypeScript/Vite and the debug macOS bundle passed. All **305 source/config/fixture hashes** and the complete file inventory remained unchanged. ARM app/helper signatures and relocated-bundle/helper checks passed. See the [native experiment and workspace-history report](verification/native-experiment-workspace-integration-20260916.json). The prior **12 packaging-script tests** are carried forward after exact source/configuration comparison.

Reviews fixed original-marker descriptor validation, pending key-enrollment abandonment and a missing shared deadline signal. Tests retain original owners and uncertain outcomes through cancellation, late completion and storage failures. Root/fixture cancellation checks occur between effects; retained-volume checks occur at entry and helper boundaries, so local metadata steps can finish before the next check. Cancellation cannot interrupt an in-progress filesystem syscall or Keychain add.

Platform boundaries in the new tests are injected. No real Keychain/APFS experiment, provider/model call, enrollment or additional qualification gate is claimed. The ad-hoc bundle does not establish the required Keychain access group. Native UI verification remains pending the existing Mac-unlock request. The adapter is Rust-only and adds no renderer Start endpoint.

The check catalog/review UI and recipe/signing work following this snapshot are covered by the newer assembled report above. The 911-test report remains unchanged.

Contracts: [native owner](qualification-native-workspace-backend.md), [journal](qualification-experiment-workspace.md), [history API](experiment-workspace-history.md), [history UI](qualification-experiment-workspace-history.md).

## Previous assembled increment — native preparation prerequisites

| Component | Implemented behavior | Still required |
| --- | --- | --- |
| Retained volume failures | Create/attach failures retain acquired descriptors and the original volume lease; partial outcomes cannot become live owners or retries | Binding to the native experiment adapter; actual APFS acceptance and independent reconciliation |
| Fixture controls | Shared Stop checks through fixed-file creation and verification; exclusive fixed child under a retained parent; partial effects remain in place | Authentication against the adapter's original encrypted mount |
| Experiment key enrollment | One asynchronous add-only call; fixed app-private namespace; noninteractive policy; one-time fresh-key handoff; late result and keepalive retention | Actual signed Keychain acceptance and connection to the original experiment owner |

**Assembled verification:** **879 Rust tests** passed (0 failed, 7 ignored, 39 result blocks), strict workspace/all-target/all-feature Clippy and formatting passed, and the debug macOS build passed its required TypeScript/Vite hook. All **292 source/config/fixture hashes** and the complete file inventory remained unchanged. Strict ARM app/helper signatures and relocated-bundle/helper checks passed. See the [native preparation integration report](verification/native-preparation-prerequisites-integration-20260916.json).

The previous **399 frontend tests** and **12 packaging-script tests** are carried forward after exact file-inventory/hash comparison for their unchanged sources and configuration; they were not rerun in this Rust-only increment. Component manifests preserve the discarded zero-match cached test attempt and corrected formatting/Clippy findings. The assembled run rebuilt all six local Rust packages and passed without relaxing production deadlines.

Native boundaries in the new tests are synthetic. No real Keychain/APFS experiment, provider/model call, enrollment or additional qualification gate is claimed. The key module requires an authorized app-private data-protection Keychain group; the local ad-hoc bundle does not establish that access. Native UI verification remains pending the existing Mac-unlock request.

The native adapter and separate workspace-history API/UI following this snapshot are covered by the newer assembled report above. The 879-test report remains unchanged.

Contracts: [retained volume failures](retained-volume-failures.md), [fixture controls](qualification-fixture-materialization.md), [dedicated key enrollment](qualification-experiment-key.md).

## Previous assembled increment — separate qualification experiments

| Component | Implemented behavior | Still required |
| --- | --- | --- |
| Reservation ledger | One app-wide 256 MiB policy slot, distinct experiment identities, exact immutable receipts, fresh private permit only | Physical allocation; independent cleanup and capacity replenishment |
| Status API and UI | Explicit path-free read, authenticated original reservation, strict empty/reserved revisions, preserved IDs on errors | Packaged interaction and separate physical-workspace progress controls |
| Fixed fixture | Descriptor-anchored fixed bytes, independent Git metadata, exact manifest and pristine observations | Binding to an authenticated encrypted experiment mount; cancellable native preparation |
| Workspace journal | Original retained owner, current-core guards through backend callbacks, shared Stop, exact pending-commit retry, complete bounded receipt-chain checks | Native volume/key/fixture adapter, held physical identities and native evidence producers |

**Assembled verification:** **838 Rust tests** passed (0 failed, 7 ignored, 39 result blocks), **399 frontend tests across 30 files** and **12 packaging-script tests** passed. Strict workspace/all-target/all-feature Clippy, formatting, TypeScript, Vite and the debug macOS bundle passed. All **287 source/config/fixture hashes** and the complete file inventory remained unchanged. ARM app/helper signatures, relocated-bundle verification and relocated-helper invalid-launch rejection passed. See the [experiment integration report](verification/qualification-experiments-integration-20260916.json).

The combined tests include direct equality between the reservation manifest and the physical fixture contract. Reviews fixed the callback/core-change race, hidden newer receipts behind an older projection, inconsistent UI ledger revisions and loss of the original owner on operational storage failures. Component compile/test corrections and logs are retained in the report's source manifests. No production deadline was relaxed.

These are synthetic backend/filesystem and mocked IPC checks. The 256 MiB policy reservation does not prove allocated disk space. No native APFS/Keychain experiment, real provider/model call, production enrollment or new qualification gate is claimed. The Mac-unlock request remains pending, so this bundle's native UI journey is unverified. All six supervisor/worker combinations and the complete beta remain required.

The native preparation prerequisites following this snapshot are covered by the newer report above. The 838-test report remains unchanged.

Contracts: [reservations](qualification-experiment-reservations.md), [status API/UI](qualification-experiment-status.md), [fixed fixture](qualification-fixture-materialization.md), [workspace journal](qualification-experiment-workspace.md).

## Previous assembled increment — managed runtime probes and packaged runner

| Component | Implemented behavior | Still required |
| --- | --- | --- |
| Managed probe | Explicit zero-model purpose authorization; candidate metadata from authenticated installation inspection; exact account/job/core/launch binding; one durable intent per job | Actual controlled native observations and the remaining qualification producers; probe facts complete no gate |
| Desktop ownership | Original workspace closure and retained process owner; shared cancellation, Exit stop, immutable persistence retries and bounded authenticated history | Independent descendant quiescence, workspace reconciliation and packaged native journey |
| Probe controls | Explicit saved-status read, original Start/Stop IDs across navigation, monotone saved observations and guarded pre-intent retry | Packaged interaction with a fresh retained workspace; no owner is restored from history |
| Supervisor reads | Fresh-submission private owner for bounded roster and sealed evidence tools, rechecking current authority | Managed supervisor lifecycle and actual provider tool routing |
| Runner packaging | Distinct ARM sidecar, matching-profile preparation, atomic staging and local ad-hoc bundle signing | Developer ID signing, notarization and distribution qualification |

**Assembled verification:** **802 Rust tests** passed (0 failed, 6 ignored, 38 result blocks), **370 frontend tests across 28 files** and **12 packaging-script tests** passed. Strict workspace/all-target/all-feature Clippy, formatting, TypeScript, Vite and the debug macOS bundle passed. TypeScript and Vite ran through Tauri's successful build hook and were not repeated afterward. **274 source/config/fixture hashes** remained unchanged. Strict app/helper ad-hoc signatures, relocated-bundle verification and relocated-helper rejection of an unsupported CLI launch passed. See the [managed-probe integration report](verification/managed-runtime-probe-integration-20260916.json).

Independent review and regression tests cover delayed Stop/status reads, failed pre-intent preparation, preserved command receipts, concurrent retries and late UI responses. Earlier component failures remain recorded: stale shared Cargo metadata, a corrected command-collision fixture expectation and a retention test's repeated UI timers. The final full suites ran serially with unchanged production deadlines. No installed runtime/account/model call or profile enrollment occurred.

The Mac-unlock request is still pending. No current-bundle GUI journey is claimed; project switching/diff/reopen, prepared-workspace probe interaction and native recovery remain unverified. Local ad-hoc signing is not Developer ID signing or notarized distribution.

A successful probe still leaves its workspace fenced, and that same job cannot directly become a worker run. The separate experiment components above follow this assembled snapshot. See [next qualification steps](native-qualification-next-steps.md).

Contracts: [probe owner](runtime-probe.md), [desktop probe broker](managed-runtime-probe-desktop.md), [probe controls](managed-runtime-probe-ui.md), [restricted supervisor reads](supervisor-read-tools.md), [runner packaging](runner-packaging.md).

## Previous increment — projects and supervisor/recovery controls

| Component | Implemented behavior | Still required |
| --- | --- | --- |
| Local projects | Existing-directory registration and bounded saved catalog; atomic selection and per-project history; exact receipt recovery; globally increasing active revisions; scoped search rejects old or late results | Packaged switching/diff/reopen journey; renaming, root relocation, deletion and history import |
| Supervisor review triggers | Bounded structured evidence batches; explicit unresolved subset joins fresh admission atomically; exact retries cannot reconstruct execution permits | Native question/dependency/check producers, automatic supervisor dispatch and actual follow-up delivery |
| Supervisor status | Read-only bounded decision history and pending worker proposals; exact selected roster and separate delivery/decision progress | Packaged positive decision/proposal history and native supervisor tools |
| Workspace intent recovery | Exact job-owned original operations; original-unstarted cancellation with current guards; retained exact retry and authenticated receipt reconciliation; explicit local retirement after scope change | Packaged positive cancellation journey, descendant quiescence, edited/remount activation and complete workspace recovery |

**Assembled verification:** **749 Rust tests** passed (0 failed, 6 ignored), **331 frontend tests across 26 files**, TypeScript, Vite, strict all-target/all-feature Clippy, formatting and the debug macOS build passed. **256 source/config/fixture hashes** remained unchanged. See the [project-controls integration report](verification/project-controls-integration-20260916.json).

The Mac locked after the prior test application was closed. Launch of the rebuilt app could not proceed, and an unlock request is pending. Native project switching, positive diff inspection and reopen are **not verified for this bundle**. The prepared synthetic Git fixture and all 18 repository-file hashes are retained for the UI check. Earlier native observations remain in their original reports.

Component regressions cover preservation of each project's history, rejection of an intact older authenticated archive, one-winner concurrent selections, no-reswitch historical receipt recovery, remounts during pending UI requests, and rejection of stale search responses. No real provider inference or profile enrollment was performed.

**After this report:** the Rust [managed runtime probe owner](runtime-probe.md) is merged after 423 component/regression tests and strict checks. It uses a purpose-specific runner protocol, exact fixed account/configuration frames, immutable persistence retries and retained workspace uncertainty; no real provider was invoked. These facts complete no qualification gate and do not enable execution. The restricted live-supervisor read facade is also merged: fresh submission can retain a private read owner for bounded `team.snapshot` and sealed `evidence.read` operations, with no ownership factory from history or JSON. Its isolated verification includes 335 regressions before a serialization-neutral representation adjustment, then 12 focused tests, a compile-fail doctest and strict checks after that adjustment. Desktop probe ownership and controls are being integrated and tested independently. This added source is outside the assembled report above. Native qualification still provides only two of seventeen required gates. The implementation path remains one qualified worker, a supervisor directing it, two concurrent workers, then reviewed integration. All six supervisor/worker combinations and the rest of the private beta remain required.

**Runner packaging:** the private runner is now staged by the native wrapper and bundled beside the desktop executable under a distinct sidecar name. Twelve script tests, formatting, a debug ARM build, strict app/helper ad-hoc signature checks and relocated-bundle/helper checks passed. The first signature inspection exposed an unsealed linker-only app signature; the checked-in local ad-hoc signing configuration fixes it. See the separate [packaging component report](verification/runner-packaging-component-20260916.json). No GUI, provider or model call was used for this check; notarized distribution remains open.

Contracts: [local projects](local-projects.md), [review triggers](supervisor-triggers.md), [supervisor status](supervisor-instruction-status.md), [desktop workspace intent recovery](desktop-workspace-intent-recovery.md).

## Previous increment — supervisor decisions, readiness and local diff

| Component | Implemented behavior | Still required |
| --- | --- | --- |
| Supervisor decisions | Authenticated successful admitted/claimed/accepted review sources; independent decision prefix; up to two scoped worker proposals; explicit reselection of undecided evidence after failed delivery | Native output broker, durable trigger/admission integration, fresh worker preparation and actual proposal delivery/execution |
| Qualification history | Explicit bounded current-job history, authenticated source receipts, gaps/expiry/revocation and binding changes; exactly one retained UI page | Fifteen native qualification producers, production enrollment and packaged readiness checks |
| Local project diff | Explicit staged/working-tree list and text patches for the selected original checkout; bounded filesystem reads, local ignore rules and stale-content rejection | Packed object decoding and other unsupported Git layouts; packaged UI verification; separate reviewed integration/adoption |

**Historical assembled verification:** **704 Rust tests** passed (0 failed, 6 ignored), **286 frontend tests across 20 files**, TypeScript, Vite, strict all-target/all-feature Clippy, formatting and the debug macOS build passed. **233 source/config/fixture hashes** remained unchanged. See the [supervisor/diff integration report](verification/supervisor-diff-integration-20260916.json).

An initial one-worker frontend run overlapped Rust compilation and passed 285 tests with one existing five-second timeout. The unchanged full suite subsequently passed after native verification. Previous timing failures remain preserved. Desktop access became available. The rebuilt app restored the saved approved hash, showed corrected worker labels and collector status, returned a safe unsupported-diff response for the existing non-Git fixture, and preserved receipt prefixes through another restart. At that snapshot, positive native patch inspection was unverified because project switching was not yet implemented; qualification history required a prepared workspace job.

Supervisor proposals remain `proposedPendingAdmission` and `notQueued`; a decision never implies worker execution. Project diff is read-only and non-atomic: it supports loose objects and packed refs, while packed object databases and redirected/linked/shallow/sparse layouts are explicitly unsupported. It is not an integration approval surface.

**Subsequent work:** the current project-controls report above includes atomic trigger-to-admission binding, desktop decision/proposal history, original-unstarted cancellation controls and project catalog/switching. The managed runtime probe remains a separate increment. No production profile is enrolled and no live model turn has been demonstrated. All six supervisor/worker combinations remain beta requirements.

Contracts: [supervisor decisions](supervisor-instructions.md), [qualification history](native-qualification.md#read-only-desktop-qualification-history) and [project diff](project-diff-inspection.md).

## Previous increment — supervisor context, collection and recovery

| Component | Implemented behavior | Still required |
| --- | --- | --- |
| Supervisor and follow-up context | Planning without approval/writer authority; approved review; authenticated family-specific receipts; immutable later worker inputs with fresh execution identity and reconciled lineage | Production request producers, native supervisor input delivery and later-turn controls |
| Continuous ingestion | Fair four-team/sixteen-event batches; durable per-team checkpoints; independent desktop owner; read-only coverage/backlog status; stop and stale-core fencing | Packaged background and restart checks; durable trigger-to-admission linkage |
| Qualification records | Bounded zero-process file measurement, authenticated current-readiness/revocation records and private desktop registration token | Fifteen other native gate producers, effective launch qualification and real enrollment; read-only desktop history is in progress |
| Workspace recovery | Original unstarted intent cancellation; owned mount consumed by journaled non-forced detach; unreleased writer exclusion and uncertain-effect fences | Independent quiescence, edited/remount activation, Keychain-backed lifecycle and coordinated backup |
| Desktop context details | Worker labels follow saved slots/assignments rather than UUID order; background status uses bounded read-only polling | Packaged inspection of the assembled UI |
| Runner startup | Initial Start write failure stays fatal; only later Stop/heartbeat broken pipes retain result draining | Native lifecycle qualification |

Contracts: [supervisor context](supervisor-team-context.md), [continuous ingestion](team-inbox-ingestion.md), [qualification records](native-qualification.md), and [workspace cancellation/detach](workspace-cancellation-detach.md).

**Historical assembled verification:** **667 Rust tests** passed (0 failed, 6 ignored), **257 frontend tests across 17 files**, TypeScript, Vite, strict all-target/all-feature Clippy, formatting and the debug macOS build passed. **214 source/config/fixture hashes** remained unchanged. The separate opt-in native fixture passed encrypted APFS provisioning, three independent repositories, exact baseline reopen and journaled consuming non-forced detach with an authenticated historical receipt. It used a synthetic in-memory key and did not access Keychain. See the [parallel-context/recovery report](verification/parallel-context-recovery-integration-20260916.json).

The final Rust and frontend suites used serialized test scheduling. The initial parallel frontend run had two timeouts and a following interleaved-input failure; unchanged assertions passed with one worker. This timing limitation and earlier reports are retained. The Mac was locked, so current-bundle worker labels, continuous collection/navigation and restart remain unverified in the packaged UI. The earlier preview report retains its separate native observations.

**After this verified snapshot:** read-only qualification history is now merged. It authenticates bounded original records, shows current gaps/expiry/revocation, rejects stale selection, retains one UI page and performs no measurement or enrollment. Isolated checks passed 7 new backend tests, 13 qualification regressions, 2 desktop tests, 23 focused frontend tests, TypeScript, formatting and strict Clippy. This added source is outside the 667/257 report; the next assembled pass will include it.

**Next:** independent agents are completing durable supervisor decisions/instruction proposals and the read-only project diff inspector. Automatic trigger claims still need atomic fresh admission. No profile is enrolled and no live model turn has been demonstrated. All six supervisor/worker combinations remain beta requirements.

## Previous increment — production preview and scoped retrieval

| Component | Implemented behavior | Still required |
| --- | --- | --- |
| Production preview | Current recipient/plan/parent/generation binding, bounded authenticated history candidates, same compiler rules, byte limits/exclusions, missing execution bindings and explicit freshness/omissions | Initial planning before approval and native supervisor/worker follow-up input contracts |
| Scoped evidence retrieval | Exact routed update/source receipts; author/parent details redacted and UTF-8 bounded; siblings receive normalized activity; post-read core/team rechecks | Expose the same scoped retrieval through qualified supervisor tools |
| Desktop preview | Explicit read-only actions beside current inbox, stale-response fencing, package/source validation, pagination and detail inspection; no browser production fallback | Complete packaged history/recovery and qualified provider journeys remain separate |
| Cancellation recovery | Broken Stop/Heartbeat control pipe fences further input while retaining result validation; Input/CloseInput failure stays fatal; runner errors remain observable after cancellation | Full native lifecycle, descendant quiescence and workspace release qualification |

The [preview design](production-context-preview.md) records the contracts and limits. The new read paths perform no ingestion, storage writes, queueing, selection/delivery movement or inference. Saved prepared inputs retain their independent sealed identity.

**Historical assembled verification:** **613 Rust tests** passed (0 failed, 6 ignored), **249 frontend tests** across 16 files, strict TypeScript, all-target/all-feature Clippy, formatting and the debug macOS build passed; **202 source hashes** match. The final Rust run serialized fixtures without changing production deadlines. Earlier parallel runner timing failures and the cancellation regression are retained in the [production-preview report](verification/production-context-preview-integration-20260916.json).

The rebuilt bundle restored the saved fixture, saved and approved an edited draft, compiled supervisor/worker previews, retrieved an original source, explained an exclusion, and retained the approved hash/inbox after restart. Delivery prefixes stayed zero and no inference ran. An older event missing source identity remained rejected. Fresh-team creation from an empty store and live-provider journeys remained unverified at that snapshot; the inbox worker ordinal is corrected in the current source.

**Next at that baseline:** supervisor planning/review snapshots and later admitted worker turns, then continuous ingestion and durable triggers/instructions. Runtime qualification and workspace recovery remain parallel tracks. No profile is enrolled and no live model turn has been demonstrated. All six supervisor/worker combinations remain beta requirements.

## Previous increment — worker context, delivery receipts and protocol adapter

| Component | Implemented behavior | Still required |
| --- | --- | --- |
| Production worker context | `TeamContextService` authenticates production bindings, ingests bounded evidence, selects relevant inbox entries fairly and seals the exact roster/context package before native input | Supervisor planning/review and later worker turns; authorized retrieval, production preview and continuous background ingestion |
| Partial request recovery | The original live owner can settle an already sealed partial request with the same run/action/writer and package | Unsealed requests and old-core execution remain quarantined; historical evidence cannot recreate a live owner |
| Delivery and restart | Independent per-update Included/ProviderAccepted/Acknowledged facts, authenticated source receipts and contiguous prefixes; live and startup reconciliation preserve late and out-of-order facts | Packaged/provider qualification and native delivery through the remaining phases |
| Inbox UI | Exact recipient/plan/parent/generation validation, same-routing-revision receipt progress, safe sibling activity, restricted-detail filtering and stale-response protection | Production preview/retrieval, continuous hierarchy/freshness views and packaged journeys |
| Codex named permissions | Version-pinned opt-in open/turn profile references, experimental negotiation, mutually exclusive protocol fields, provenance validation and drift fencing | Actual managed-launch qualification, process access before profile RPCs, notification ordering, effective account/billing and production enrollment |

**Historical assembled checks:** 599 Rust tests passed, 0 failed, 6 ignored, across 29 nonempty suites (36 result blocks including seven empty suites); 216 frontend tests across 15 files, strict TypeScript, all-target/all-feature Clippy, formatting and the debug macOS build passed. All 197 recorded source hashes match. The accessible native coordinator was observed, but current-bundle plan/history/restart journeys remain unverified. See the [source-bound report](verification/team-context-integration-20260916.json).

The [glob-denial candidate](verification/codex-temp-boundary-20260916-glob-deny.json) remains separate retained evidence: 25/25 fixed assertions through both Codex CLI and App Server, including the synthetic `/private/tmp` canary, with no account/thread/turn/inference requests. It does not qualify the actual managed provider. The [explicit-runtime alternative](verification/codex-temp-boundary-20260916-explicit-runtime.json) failed before its probe. No production profile is enrolled and no live model turn has been demonstrated.

**Next at that baseline:** F2.2d production preview/scoped retrieval, then supervisor-phase and later-worker input contracts, continuous ingestion and durable triggers/instructions. Runtime qualification and workspace recovery proceed independently. H1/H2 first demonstrate one selected qualified topology; all six supervisor/worker combinations remain beta requirements. [Implementation task cards](../IMPLEMENTATION_PLAN.md#f22-implementation-tasks--connect-shared-context-to-real-inputs).

## Previous increment — saved runtime evidence and agent inboxes

| Component | Implemented behavior | Still required |
| --- | --- | --- |
| Runtime evidence | Exact intent/result records, original receipt authentication, bounded newest-started history, separate historical report type and current-core checks | Exact managed-launch qualification and production enrollment; saved observations never grant these |
| Inspection owner/UI | One active probe, bounded retained completions after persistence failure, exact retry without reprobe, saved-history/current-request separation and stale-response guards | Packaged inspection/history/restart verification; a lost owner leaves explicit unresolved history |
| Agent inboxes | Authenticated production plan/native source routing; one atomic update/recipient queue transaction; independent queue/source sequence; bounded history and separate delivery cursors | F2.2 actual context compilation/delivery, F2.3 supervisor triggers/instructions and native-child/artifact integration |
| Production ingestion/UI | Bounded replay/checkpoint reconciliation and explicit Refresh shared evidence panel on approved production plans; scoped recipient/page validation | Scheduled ingestion and continuous hierarchy/freshness UI; current refresh starts no model turn or delivery |
| Native boundary fixture | Original fixed-command candidate failed system-temp denial (23/25 per path); later glob-denial candidate passes 25/25 per path with retained synthetic evidence | Qualify the actual managed session and remaining surfaces before A1.3/A2 enrollment; neither fixture covers complete provider execution |

Details: [runtime evidence](runtime-inspection.md), [shared-work inboxes](team-inbox.md), [native boundary findings](native-permission-fixture.md). No real model turn, qualified profile, native supervisor or concurrent worker journey is implied.

**Historical checks:** 576 Rust tests across 35 reported suites (0 failed, 6 ignored), 186 frontend tests across 15 files, strict TypeScript, full-workspace Clippy, formatting and the debug macOS build passed. All 192 recorded source hashes stayed unchanged during that run. The packaged UI could not be inspected because the Mac was locked at that time. This report predates the completed shared-worker context integration. [Retained assembled report](verification/inbox-runtime-evidence-integration-20260916.json).

## Previous increment — runtime inspection and worker-history recovery

| Component | Implemented behavior | Still required |
| --- | --- | --- |
| Codex installation inspection | Explicit bounded executable measurement, version, two non-refreshing account reads around an allowlisted configuration read, screened output and typed desktop view; no model turn or enrollment | A1.1 saved inspection history; separately, A1.2/A1.3 authenticated evidence for the actual managed launch configuration, effective credentials, containment and lifecycle |
| Native observation | Installed codex-cli 0.153.4 probe succeeded; reported subscription authentication, unknown sandbox/approval fields and present MCP/hook configuration at `/` | This installation observation cannot qualify a worker or populate the empty production launch registry |
| Saved worker history | Bounded authenticated original request/setup/review/consent/outcome receipt reads; exact project/frame/input/native-session/runner correlation; separate acknowledgment, input and unknown-effects facts | Packaged restart and failure journey; edited workspace activation and native resume remain separate |
| Startup audit | A third bounded scan follows approval interruption and native-context recovery; records audit progress and fixed-code issues; semantic corruption advances as invalid evidence while operational failures remain retryable | Packaged recovery verification and full-application crash qualification |
| History UI | Read-only 16-key cursor pages, provenance and uncertainty labels; independent live polling/controls; old facts cannot recreate actionability | Current native UI verification; the browser has no native-history or runtime-inspection substitute |

Details: [runtime inspection](runtime-inspection.md), [worker history](worker-history-recovery.md) and [startup recovery](startup-recovery-design.md). Production enrollment, native workspace recovery, real worker/supervisor execution, simultaneous workers, integration/adoption, Skills Hub, learning and full release qualification remain open.

**Historical checks:** 558 Rust tests across 35 suites (0 failed, 6 ignored), 165 frontend tests across 14 files, strict TypeScript, full-workspace/all-target/all-feature Clippy, formatting and the debug macOS build passed. The installed zero-inference Codex probe succeeded. That packaged UI inspection was blocked by the locked Mac. See the preserved [source-bound integration report](verification/runtime-inspection-worker-history-integration-20260916.json).

## Previous increment — approved worker requests and exact confirmation

| Component | Implemented behavior | Still required |
| --- | --- | --- |
| Trusted request producer | Exact approved assignment/capture/held-workspace and enrolled launch binding; durable generated run/action/context identities before reservation; current plan/profile/account guards; interrupted intent blocks recreation | Qualified production configuration enrollment; required-dependency artifact consumption; follow-up and resume paths |
| Retained confirmation owner | Immutable plan/context/session/frame preview; bounded live owner; exact durable User acknowledgment; idempotent confirmation and independent shared Stop; separate native tool decisions | Packaged review/confirmation/tool journeys, restored review history and startup reconciliation of new journals |
| Desktop handoff | One trusted closure runs producer → native setup → confirmation → approval owner inside the mounted scope; dropped/unstarted callbacks become reconciliation; typed preparation/status/confirm/Stop commands | The configuration registry is empty by default; independently qualified enrollment must populate it before real execution |
| Worker turns UI | Separate preparation and confirmation; explicit unknown-charge acknowledgment; exact pending requests across navigation; independent Stop; stale polls and delayed replies cannot restore preparation or regress terminal status | Packaged verification with the actual selected runtime/account and native workspace |

**Historical checks:** 548 Rust tests across 35 suites (0 failed, 6 ignored), including 26 desktop tests and 91 admission tests; 141 frontend tests across 12 files; strict TypeScript, full-workspace/all-target/all-feature Clippy, formatting and the debug macOS build passed. See the [source-bound verification report](verification/worker-request-confirmation-integration-20260916.json). Final native inspection was blocked by the locked Mac, so that packaged UI and complete provider journey remained unverified.

The complete product remains open: Claude writable execution/native resume, restricted supervisor, real simultaneous workers, artifact integration/adoption, Skills Hub, learning and all native recovery/release gates still require implementation or qualification. See [native setup and confirmation](native-worker-setup.md).

## Previous increment — native setup and edited-workspace inspection

| Component | Implemented behavior | Still required |
| --- | --- | --- |
| Trusted native worker setup | Fresh directed Codex setup uses an existing qualified launch/profile and held workspace; exact guarded initialization, durable no-relaunch intent and authenticated setup receipts; seven actual-helper tests use synthetic native children | Production runtime/account/billing/containment qualification and enrollment; desktop worker-request producer and exact preview/confirmation UI; complete queue-to-provider journey |
| Exact confirmation and Stop | One live frame remains on its owner for a separately recorded exact User acknowledgment; public `drive` preserves the same Stop flag through admission and tool decisions | Packaged confirmation/retry/stop and native-provider qualification. No saved setup record can reconstruct a frame or restart a helper |
| Edited inspection after owner loss | Sealed inspection handle retains live volume/directory identity; durable observation accepts it without recreating execution authority or resetting legitimate edits; fifteen observation tests include four new recovery cases | Changed/remounted scope activation, independent quiescence, fence release, controlled detach and desktop recovery controls |
| Native workspace labels | Source now identifies app-owned file preparation accurately; frontend checks and the native build pass | The corrected label awaits packaged inspection. Navigation during Keychain wait was verified in the previous bundle; the final rebuilt application could not be inspected because the Mac was locked |

**Historical checks:** 534 Rust tests across 35 suites (0 failed, 6 ignored), 114 frontend tests, strict TypeScript, full-workspace/all-target/all-feature Clippy, formatting and the debug macOS build passed. That baseline is recorded in the [native setup and inspection report](verification/native-setup-inspection-integration-20260916.json). See [native setup](native-worker-setup.md) and [workspace preparation](desktop-workspace-preparation.md) for the implemented scope and remaining dependencies.

## Previous increment — workspace ownership and recovery evidence

| Component | Implemented behavior | Still required |
| --- | --- | --- |
| Assignment preparation journal | Exact approved assignment/capture binding, one pinned baseline per team/plan, stable resource/child/outer operation IDs, guarded stages and immutable receipt checks; ten core fixtures use real encrypted storage and synthetic mounts | Explicit recovery for interrupted jobs, broader before/after-stage crash injection, history retirement/pagination beyond the bounded 64-job registry and configurable capacity |
| Scoped desktop owner | Background fresh preparation retains the application lock and real mounted repository borrow; metadata-only registry/restore, trusted bounded task queue, general cancellation, truthful errors and responsive status | Production admitted native-turn endpoint through this owner and packaged Keychain/APFS qualification. Fresh setup does not implement edited reopen or detach |
| Managed workspaces UI | Approved assignment/capture selection, explicit 4 GiB sparse-image preparation, retained exact retries, per-job Stop, independent blocked calls and stale-poll protection | Packaged interactions and complete recovery controls. Saved metadata cannot resume execution |
| General turn cancellation | `ApprovalRegistry::drive_with_cancellation` stops without a tool prompt and preserves bounded late receipt handling; ten owner unit and three helper/history fixtures | Real-provider boundary/descendant qualification; completion of the production owner-to-admission/turn handoff |
| Original mutation provenance | Immutable boot/core/command/known-target facts, exact outer operation correlation and legacy quarantine; native wrappers preserve original provenance across observation retries | Qualified helper/image evidence, independent quiescence and guarded release. Boot changes never release fences |
| Durable edited observations | Read intent precedes IO; authenticated capture/allocation/held identity/core/revision binding; bounded encrypted immutable details, exact commit retry and historical evidence; eleven integration fixtures | Edited execution activation, remount proof, controlled detach and prior-uncertainty reconciliation |

**Historical checks:** 521 Rust tests across 35 suites (0 failed, 6 ignored), 114 frontend tests, strict TypeScript, full-workspace Clippy and formatting passed. See the [assembled verification report](verification/workspace-owner-integration-20260916.json) for that baseline's totals, commands, source hashes and build evidence. Its fixtures use synthetic native children, key/mount backends and profile qualifications where stated. No live provider turn, complete native preparation journey, supervisor or parallel-worker demonstration is inferred.

Details: [desktop preparation](desktop-workspace-preparation.md), [workspace recovery](workspace-recovery-plan.md) and [tool controls](desktop-tool-approvals.md).

## Previous increment — tool decisions and tree inspection

| Component | Implemented and tested behavior | Still required |
| --- | --- | --- |
| Tool policy | 16 approval-service tests cover legacy exact effects plus qualified workspace/tool capabilities, exact User decisions, current profile/policy/workspace checks and unchanged receipt compatibility. 26 provider-session tests include rejection of permission-amending Accept once forms | Production native qualification and the trusted prior-user-scope enrollment workflow. Policy metadata does not manufacture containment evidence. |
| Scoped approval owner | Six unit and two actual-helper/history tests cover single ownership, responsive status, exact retries, duplicate/conflicting commands, panic/terminal uncertainty, all three choices and bounded historical pages | Connect the owner to the desktop mounted executor and retain application/storage/volume ownership through that scope. Eligibility-observer cost is unmeasured on native profiles. |
| Desktop Tool requests | Typed Tauri commands, redacted review, separate Approve once/Deny/Stop, navigation-safe retries and read-only history. Live polling remains independent of blocked initial/older history. Stale history cannot restore a live owner; unknown requests with no matching owner become reconciliation state | Packaged approval/restart journey and actual eligible provider execution. The view does not launch or enroll a provider profile. |
| Edited-tree observer | Ten new cases pass within 29 workspace library tests. Reports baseline/HEAD/index/worktree fingerprints, staged/unstaged changes, conflicts, deletions and untracked files through a held root descriptor; no reset or writes | Commit observations with volume/allocation/core/generation bindings, independent quiescence, guarded detach/remount/release and fresh edited-workspace activation. Unsupported Git/filesystem states remain explicit. |
| Retained capture/recovery foundations | Durable encrypted capture journals, background startup recovery/Recovery view, short-gate native preflight, writer/lifecycle exclusion and operation locks remain in the assembled regression | Packaged plan/capture/recovery, desktop volume ownership, coordinated backup/key recovery and native qualification. Historical recovery does not restore execution authority. |

**Historical verification:** **473 Rust tests** across 34 suites (0 failed, 6 ignored), **102 frontend tests**, strict TypeScript, full-workspace/all-target Clippy and formatting passed. The [source-bound report](verification/tool-approval-workspace-integration-20260916.json) records native build evidence and limits. No new packaged or live-provider journey is inferred. Earlier reports remain preserved.

Details: [desktop decisions](desktop-tool-approvals.md), [approval response policy](approval-response-design.md), [edited-workspace recovery](workspace-recovery-plan.md) and [startup recovery](startup-recovery-design.md).

### Previous application baseline

The following observations predate the capture/approval-transport assembled report and all newest component edits. They remain evidence for the recorded source snapshot, not an aggregate verification of the current working tree.

The production plan UI and trusted desktop broker are implemented alongside the existing simulation. They persist real project/conversation/team selection, selected providers, user-authored assignments and exact draft revision/hash approval. Stable worker ordering across edits and reapproval passes deterministic reversed-UUID regressions. All 10 broker tests and all 57 frontend tests pass. The packaged create/edit/approve/reopen journey awaits Keychain unlock.

Managed worker admission now retains a borrowed live repository/volume binding, checks enrollment/mount/repository revisions and pins the exact native command, arguments, environment and runner policy. The private v3 runner inherits the held directory descriptor and uses fchdir for the actual child cwd. This closes path redirection at launch; it does not establish filesystem containment, executable-content identity or effective credential/billing qualification.

The integrated native transport keeps one immutable action per runner, separates polling from guarded input writes, bounds queues and JSONL parsing, and correlates every child-input receipt. The first managed worker bridge connects the durable claim to this transport and journals distinct input-write, provider-acceptance and terminal observations. Five actual-helper/synthetic-native-child fixtures cover delivery, exact launch rejection, revocation, restart and approval blocking. Supported approval requests are stored redacted and stop execution without an approval response or tool effect. Raw delta/stderr fragments are not retained.

Four recovery regressions pass within the 38-test admission suite. Pending observations/context updates survive failed commits in the same live handle, uncertain acknowledgments retry exact durable receipts without duplicate events, and faults without a terminal retain Unknown effects and the writer. Public records expose acknowledged committed facts only. At that baseline, pending batches were memory-only and fresh-core journal/context reconciliation was still required. Native supervisor dispatch, scoped approval responses/outbox, packaged workspace provisioning and edited recovery, hierarchy-wide budgets and actual profile qualification were open. The current component changes above supersede those specific core-service gaps; D2.2 remains partial.

Native testing found synchronous Keychain access blocking the desktop main thread. Startup now runs on one background worker with a separate status lock, sequential frontend polling and explicit retry after failure. Repeated retries cannot replace a ready runtime or create a second initializer. The existing application lock and no-replacement-key rule are preserved. The rebuilt native app displays unlock guidance and responds to navigation while its real Keychain request waits; a process sample confirms the request runs on `codeswitch-storage-startup`. This proves the waiting UI, not the complete encrypted plan journey or the p95 performance gate.

The new managed bridge fixtures use real SQLCipher/plan/context/admission services, the actual private helper and synthetic native children. Their mount backend and provider qualification are explicitly synthetic. Earlier real APFS and packaged encrypted-reopen evidence is preserved below; it does not qualify this complete new journey. No live model turn, real supervisor/worker journey or parallel builder journey has been demonstrated.

**Previous assembled checks:** 334 backend tests plus 3 desktop startup tests, 57 frontend tests, strict TypeScript, full-workspace Clippy, formatting and the debug build. These totals are historical. That packaged plan journey stopped at a real Keychain wait; the computer-use tool prohibited SecurityAgent access, and the user was asked to handle it. The 278 Rust / 43 frontend report is older evidence. [Preserved verification record](verification/native-dispatch-integration-20260916.json).

## Milestones

| Plan milestone | Current evidence | Remaining work |
| --- | --- | --- |
| 0 Bootstrap | Git/Rust workspace, installed toolchain, shared IPC, packaged shell, fake coordination and native encrypted reopen | Complete requirement traceability; native reopen/startup-retry checks passed |
| 1 Native feasibility | Runtime versions and status observed; structured fixtures; private watchdog/client process tests; real APFS-to-managed-repository roundtrip | Effective account/billing/configuration qualification; tools/hooks/MCP/filesystem/network containment; escaped descendants and watchdog death; six live role combinations; representative Xcode build/test |
| 2 Durable core | SQLCipher events/projections/outbox/receipts, FTS, encrypted blobs, offline database/blob backup and restore, Keychain; atomic admission/dispatch serialization; same-core journal retries and exact-receipt fresh-core context import; core tool decisions/capability policies, desktop controls and lifecycle fences | Packaged recovery verification, hierarchy spending reservations, production scope enrollment, full core/runner faults and coordinated backups/key recovery |
| 3 Provider journeys | Official status transports/connection UI; native state machines and opt-in named-permission adapter; bounded transport/managed worker fixtures; durable tool service and waiting bridge; scoped owner/desktop controls and history | Effective profile qualification, live sessions/resume, native supervisor bridge, packaged admitted-turn verification and capability/prior-scope enrollment, complete cancellation/recovery and Claude writable control |
| 4 Project workspace | Persistent project catalog/switching, scoped evidence search, production plan approval, local diff controls, tool-request history; explicit history import/search/pins/context exclusion and exact portable Save verified in the earlier rebuilt fixture | Finish conversation/terminal workflows, PTY terminal, automatic provider-history discovery, saved preferences, complete deletion and broader Git-layout support; verify affected flows in the latest rebuilt bundle |
| 5 Verified continuity | Independent repositories; phase-aware compiler and typed worker/supervisor startup delivery; actual-pipe worker Included/Accepted records; exact-receipt fresh-core worker context import; fixed-process supervisor receipts | Packaged worker-recovery verification and native supervisor recovery, qualified provider delivery, destination verification, both manual handoffs, opt-in failover, preserved authority/skill pins and continuation benchmark |
| 6 Supervisor vertical slice | Production plan approval, shared-context ingestion, explicit supervisor request backend/UI, authenticated review selection, dependency triggers and Codex scoped context-read routing are integrated with component evidence | Restricted live Codex/Claude supervisor qualification, remaining question/check triggers, actual proposed-instruction delivery, durable execution-owner recovery and packaged one-worker acceptance |
| 7 Parallel workers | Simulation, shared writer reservations, managed workspace/descriptor admission, encrypted capture/job UI and recovery observations; exact first-use A→B artifact consumption and retained-owner desktop controls integrated with component evidence | Packaged capture/dependency/recovery verification; mid-work dependency refresh, quiescence/fence release, edited/remount activation; qualified containment, two actual concurrent workers, native inbox delivery, native-child authority and pause/stop recovery |
| 8 Integration | Exact candidates, workspace preparation, complete required-list selection and desktop controls, first-command check execution, saved-review UI, retained journal, writer reservations and historical run UI are integrated | Complete admitted combined checks, execution-stability investigation, genuine descendant reconciliation, exact final user approval, production journaled Apply and interrupted-application recovery |
| 9 Skills Hub | Complete immutable registry, quarantine/static inspection, desired scope approval/disable/rollback, inert pins and exact export connected to desktop controls; component tests passed | Packaged desktop journey, native materialization/compatibility/invocation, effective enablement and skill-aware handoff |
| 10 Approved learning | Immutable evidence-backed staged proposals, saved-version history, original-request recovery and accessible Skills Hub controls are integrated and included in the current debug build; proposals remain staged and unevaluated | Restricted model review, isolated evaluation, exact user approval, active-version promotion/rollback, packaged UI verification and zero-inference-off proof |
| 11 Beta qualification | Storage, process, frontend and native smoke evidence only | Full security/crash/performance/accessibility suites, migration/recovery, signed/notarized install/update/uninstall and connector distribution review |

## Verification evidence and limits

### Historical assembled report — shared worker context and delivery

- **599 Rust tests passed**, **0 failed**, **6 ignored**; **29 nonempty suites** and seven empty result blocks. The final workspace run includes all features, including runner/recovery fixtures.
- **216 frontend tests** across **15 files**, strict TypeScript, all-target/all-feature Clippy, formatting and the debug macOS build passed. The final source snapshot contains **197 matching hashes**.
- Actual-pipe fixtures check the sealed package received by a synthetic child and resulting inbox/restart facts. Additional checks cover fair selection, sealed partial retries, receipt gaps, acknowledgment before acceptance, forged evidence, sibling visibility and the versioned named-profile adapter.
- No live provider turn, native supervisor, concurrent real-worker journey or profile enrollment is established. Current-bundle packaged plan/history/restart verification remains pending. The earlier 576/186 baseline remains historical below.
- [Commands, source/artifact hashes and verification limits](verification/team-context-integration-20260916.json).

### Historical assembled report — durable runtime evidence and inboxes

- **576 Rust tests**, **0 failed**, **6 ignored**, across **35 suites**; **186 frontend tests** across **15 files**. Strict TypeScript, full-workspace/all-target/all-feature Clippy, formatting and debug macOS packaging passed.
- Focused additions: seven runtime-evidence tests, three desktop broker tests, eight inbox tests, five inbox UI tests and 20 inspection UI tests. These are subsets of the totals, not additional counts. Actual competing-Store contention verifies retained completion persistence without reprobe.
- **192 source hashes** remained unchanged through final verification/build. The bundled app contains web asset `index-CJvn05ng.js`. CUA still reported a locked Mac; no new packaged interaction was verified.
- Native CLI and App Server each passed **23/25** fixed assertions; system-temp read/write denial failed. All synthetic fixture cleanup and executable-identity checks passed. No model, login, account, thread or turn request was sent. This negative result blocks qualification of that candidate.
- [Commands, hashes, native fixture manifest, earlier attempts and limits](verification/inbox-runtime-evidence-integration-20260916.json). The previous 558/165 report is preserved below.

### Historical assembled report — runtime inspection and worker history

- Full Rust regression: **558 passed**, **0 failed**, **6 ignored**, across **35 suites**. Focused producer/history and startup suites passed 9 and 8 tests; these are subsets of the total.
- All **165 frontend tests** across **14 files**, TypeScript, the web build, strict full-workspace Clippy and Rust formatting passed. The debug macOS bundle rebuilt successfully.
- The installed Codex 0.153.4 probe completed its fixed account/config sequence with no model request. Its initial four-second debug measurement deadline was insufficient for the 220,584,000-byte executable; a timed repeat established the cause. A 15-second per-pass limit and explicit timeout classification allowed completion while retaining byte/RPC bounds. The report preserves both failures and the successful observation.
- Review corrected saved-record integrity classification, conflicting native outcome bindings and inconsistent core comparisons. Initial history fixtures also found checkpoint/duplicate guards; the final focused and full regressions pass. The first assembled compile found a desktop test initializer missing the new recovery counter; it was corrected before the final full run.
- All **183** source hashes match the final checks/build. The native UI tool reported a locked Mac; no new packaged interaction, enrollment or inference journey is claimed.
- [Commands, source/artifact hashes, native observation and limits](verification/runtime-inspection-worker-history-integration-20260916.json). The previous worker request/confirmation report remains unchanged.

### Previous assembled report — worker requests and exact confirmation

- Final full Rust regression: **548 passed**, **0 failed**, **6 ignored**, across **35 suites**. New producer and exact-confirmation suites each pass six tests; desktop cleanup adds two tests. These counts are subsets of the total.
- All **141 frontend tests** across **12 files**, strict TypeScript, production web build, full-workspace Clippy and formatting pass. The debug macOS bundle rebuilt successfully.
- The joined fixture exercises actual encrypted storage/capture/plan services, held repository preparation, request production, private runner/native initialization, exact User confirmation and one accepted synthetic turn. Synthetic mount/key/provider qualification remains distinct from actual native qualification.
- Review found two preparation UI races: a late pre-receipt status across navigation could restore availability, and a late queued reply could replace terminal status. API-scoped receipt/epoch retention and monotonic phases now pass deterministic regressions. Initial producer fixture mismatches and the corrected queue-cleanup Clippy warning are preserved in the report.
- All **172** recorded source hashes match the final checks/build. The final native inspection tool reported a locked Mac; no new packaged UI, Keychain or real-provider journey was verified.
- [Commands, source hashes, artifacts and limits](verification/worker-request-confirmation-integration-20260916.json). Production enrollment, restored new-journal history, native recovery and the remaining full-beta milestones stay open.

### Previous assembled report — native setup and edited inspection

- Full Rust regression: **534 passed**, **0 failed**, **6 ignored**, across **35 suites**. Includes 24 desktop tests, 85 admission tests and 15 durable-observation integrations; these are subsets of the total.
- All **114 frontend tests**, strict TypeScript, the Vite production build, full-workspace Clippy and formatting passed. The debug macOS app rebuilt successfully.
- The first full run returned the expected runner `FinishTimeout`, but its wall-clock assertion failed. An isolated run passed. The test now starts its unchanged five-second terminal/cleanup measurement after observed startup; startup has its own assertion. The complete runner-client suite and final full regression passed. Production deadlines are unchanged; the original failure is retained in the report.
- Native inspection before the final build verified responsive navigation during Keychain wait in the previous bundle. The final inspection attempt reported a locked Mac, so the latest packaged label and complete project/preparation journey remain unverified.
- [Commands, source hashes, artifacts and limits](verification/native-setup-inspection-integration-20260916.json). No live provider turn, desktop queue-to-provider journey, native containment or complete recovery gate is inferred.

### Previous assembled report — workspace ownership and recovery evidence

- `cargo test --workspace --all-features`: **521 passed**, **0 failed**, **6 ignored**, across **35 suites**, including 24 desktop tests and 11 durable edited-observation integrations.
- `pnpm check`: **114 tests in ten frontend files**, strict TypeScript and the Vite production build passed. Full-workspace/all-feature/all-target Clippy and formatting passed.
- The debug macOS bundle rebuilt successfully with the current source. Building the bundle does not verify packaged interaction or real-provider behavior.
- Fresh preparation, scoped ownership, original lifecycle provenance and durable edited observations have component evidence. Production turn construction, qualified profile/scope enrollment, independent quiescence, edited/remount activation and detach remain open.
- [Commands, source hashes, artifacts and limits](verification/workspace-owner-integration-20260916.json). Focused counts are subsets of the assembled total.

### Historical assembled report — tool decisions and workspace inspection

- `cargo test --workspace --all-features`: **473 passed**, **0 failed**, **6 ignored**, across **34 suites**. This includes the owner, capability, provider-amendment and edited-tree regressions as well as all previous suites.
- `pnpm check`: **102 tests in nine frontend files**, strict TypeScript and the Vite production build passed. New cases cover exact decision payloads, all three choices, lost replies/navigation, expiry, historical requests, blocked history pagination, stale live authority and late exact/mismatched receipts.
- Full-workspace/all-feature/all-target Clippy with warnings denied passed. The initial formatting check found module ordering in `lib.rs`; rustfmt corrected it before the assembled Rust tests. Final formatting passed. Native build evidence and output hashes are in the report below.
- Actual-helper fixtures use synthetic native children, mount and profile qualifications. Broader capabilities require independent containment evidence and prior user scope; no live provider enrollment is supplied by these tests.
- Edited-tree tests use real Git files and raw held-directory reads. They prove bounded read-only observation and rejection of supported error cases, not an atomic snapshot, quiescence, authority release or complete workspace recovery.
- No new live provider turn, native supervisor, simultaneous-worker or packaged approval journey has been demonstrated. [Commands, source hashes, artifacts and limits](verification/tool-approval-workspace-integration-20260916.json).


### Previous assembled report — startup and capture recovery

- `cargo test --workspace --all-features`: **448 passed**, **0 failed**, **6 ignored**, across **34 suites**. Includes 15 desktop tests, 21 capture-archive tests, four capture-broker tests, eight startup-scheduler tests and nine native-history tests. Targeted counts are part of this total.
- `pnpm check`: **82 tests in eight frontend files**, strict TypeScript and the Vite production build passed. Includes Recovery navigation, sequential polling, stale responses, bounded errors, retry and typed native command boundaries.
- Full-workspace/all-feature/all-target Clippy with warnings denied passed. The first formatting check identified two layout-only changes in `execution.rs`; after rustfmt, the final formatting check and debug macOS app build passed. No behavior changes followed the Rust test/Clippy run. The new bundle includes `index-DNo5g-Ym.js`.
- Capture process-exit fixtures cover intent, archive manifest, first/last chunk, authentication and committed selection. They use real encrypted storage and temporary Git repositories; they do not close the 1,000-point full-application crash gate. Managed native-child/mount/profile fixtures remain synthetic where stated.
- No new packaged UI inspection or live model execution was completed. Prior native inspection stopped at a locked Mac; packaged plan/capture/recovery, actual provider eligibility and complete workspace lifecycle qualification remain open.
- [Commands, per-suite totals, source/artifact hashes and limits](verification/startup-capture-recovery-integration-20260916.json). Earlier reports below remain historical evidence.

### Earlier component evidence — approval and lifecycle foundations

- **Tool service: 10 integration tests.** Exact-effect ceiling enrollment is independent of the User decision; one Approve once transaction records authorization, decision and response intent. Tests cover concurrent decisions, revocation, expiry, uncertain claims, late receipts and restart without reminting authority. The current ceiling is bounded to **64 exact effects**, not a general capability policy.
- **Opt-in approval bridge: 7 actual-helper/synthetic-child tests.** Approve once/Deny/Stop, default-stop compatibility, bounded waiting, native invalidation, missing ceilings, before/after-commit failures and early decision-poll persistence failures preserve exact retained facts without reply retransmission. The earlier 59-test admission run preceded the seventh bridge regression; it is not a final assembled total. Scoped approval/provider/runner Clippy passed. [Approval design and limits](approval-response-design.md).
- **Lifecycle: 40 library + 10 managed-workspace + 13 workspace-storage tests.** Ten new cases cover both directions of reservation exclusion, eight cross-Store races, full-volume allocation scope from a real encrypted archive and synthetic managed handle, mandatory service wrappers, dropped permits, live old-helper/core replacement, legacy uncertainty and safe observer-only retries. The native APFS fixture remains ignored. Log: `/tmp/codeswitchos-workspace-lifecycle-tests-20260916.log`. [Implemented boundary and remaining C1.2 work](workspace-recovery-plan.md#3-implemented-core-allocation-records-and-writer-fences).
- **Storage liveness guard: 6 tests**, plus one internal child entry point ignored by ordinary discovery. Real separate-process contention and SIGKILL establish cooperating-owner exclusion and lock release, not external-helper quiescence. Log: `/tmp/codeswitchos-lifecycle-lock-tests-20260916.log`.
- **Historical context recovery: 9 tests.** Exact receipt/event provenance, bounded multi-core pagination, acceptance-before-write ordering, concurrent retries and missing/corrupted evidence are tested. Unknown effects and writer/admission fences remain intact; no provider inference or replay occurs. [Recovery contract](native-dispatch-design.md).
- **Exact command evidence: 6 storage tests.** Historical projections and their original contiguous event ranges remain associated after later writes, duplicate requests and reopen; missing/malformed receipts fail. **Frontend:** the later `pnpm check` again passed 72 tests, strict TypeScript and the Vite build; its log is `/tmp/codeswitchos-recovery-approval-frontend-20260916.log`.
- Counts above describe overlapping targeted suites and must not be summed into a full-workspace total. These were focused results before the startup/capture integration increment; they are retained as component evidence.

### Historical assembled report — capture and approval transport

This report predates the latest tool-service/managed-waiting, lifecycle-fence and historical-context recovery changes. Its recorded commands and source hashes remain preserved; it does not verify the current assembled tree.

- `cargo test --workspace --all-features`: **376 passed**, **0 failed**, **5 ignored**. This includes the new capture/job/approval transport tests and all existing managed dispatch/recovery regressions.
- `pnpm check`: **72 frontend tests**, strict TypeScript and the Vite production build passed. Tests cover retry restoration, sequential running-status polling/cleanup and explicit prior-project reconciliation without accepting foreign views.
- Full-workspace/all-feature/all-target Clippy with warnings denied, formatting and whitespace checks passed. The debug app rebuilt with asset `index-Dg7H_-bO.js`.
- Desktop job fixtures use real SQLCipher/blobs and temporary Git repositories. They retain the same Store/application-lock owner while IO proceeds without UI/status locks. Storage-failure injection includes failure before commit, lost acknowledgment after commit and a caught post-commit panic. These are same-process fixtures, not the full application crash gate.
- Native transport fixtures use actual helper/child pipes. Replies are correlated with private one-use claims; a busy queue cannot consume a claim, native invalidation blocks unsent bytes, and late receipts cannot revive an action. The managed approval-blocking regression still passes.
- Native inspection could not proceed because the Mac is locked. The newly rebuilt bundle has no current UI journey evidence. The earlier Keychain wait remains unresolved in the recorded native journey.
- [Commands, source hashes and limits](verification/capture-approval-integration-20260916.json). This does not close C1.2, B2.2, D2.2 or any live-provider/beta gate.

### Previous assembled report — native dispatch and startup

- Native transport: **8 actual-pipe tests passed**, covering fresh attachment, guarded chunks, split JSON/UTF-8, bounded backpressure, delayed receipts/early acceptance, malformed EOF, cancellation and second-action rejection.
- Managed worker bridge: **5 actual-helper/synthetic-child scenarios and 4 recovery regressions passed** within the **38-test admission suite**. They cover launch rejection, delivery, revocation, restart without replay, approval blocking/redaction, failed input/terminal/context commits, uncertain-ACK deduplication, actual helper SIGKILL without terminal and exact late facts while Unknown. Reservations remain claimed; no result validates code effects. [Native dispatch design](native-dispatch-design.md).
- Backend all-features run, excluding the desktop crate: **334 passed**, **5 ignored**. Breakdown: orchestrator **188** (including the borrowed-lifetime compile-fail doctest), providers **55**, runner **38**, storage **37**, workspace **16**. The ignored native fixtures/internal child entry points retain their separate historical evidence below.
- Desktop startup: **3 tests passed** with all features. Blocked synthetic initialization leaves status responsive; concurrent retries share one attempt; failures require explicit retry; ready runtime identity remains stable; panic/error details are screened. Thread-spawn failure was inspected but not injected.
- Production plan UI/broker: **10 broker tests passed**. The deterministic reversed-UUID regression covers creation → approval → revision → approval while preserving identities, providers and dependencies. **`pnpm check` passed:** strict TypeScript, **57 frontend tests** and Vite production build. Frontend checks also cover startup navigation, sequential polling, ready-only snapshot reads, retry and unmount cleanup.
- Full-workspace/all-feature/all-target Clippy with warnings denied, formatting and diff checks passed. The debug macOS bundle rebuilt with asset `index-BbaNuZyN.js`.
- Native startup: CUA inspected the rebuilt window and screenshot, then switched from Workspace to Plan review while actual Keychain access waited. Guidance, attempt 1, coordinator unavailable and zero inference remained visible. A native process sample showed Keychain on the named background thread and the main thread in its event loop. The prior blocking launch was diagnosed and fixed; no Keychain access rule was bypassed.
- **Still unverified at that baseline:** packaged plan create/edit/approve/reopen after unlock, live provider profiles/journeys, fresh-core journal reconciliation and complete workspace recovery. [Commands, source hashes and evidence limits](verification/native-dispatch-integration-20260916.json).

### Historical baseline and retained evidence

The results below predate the transport/managed-bridge/plan-UI report above. They remain valid evidence for their stated paths, not current aggregate totals or proof of the new journey.

- **Historical assembled Rust workspace:** 278 tests passed with all features: 140 orchestrator, 53 provider, 33 runner, 36 storage and 16 workspace. Five opt-in native fixtures/internal child entry points are ignored in that command and tracked separately.
- All-feature/all-target Clippy with warnings denied, formatting and diff checks passed. The debug macOS bundle rebuilt successfully after the final submission-deadline check; the focused 20-test admission suite also passed again. Native UI journeys below remain earlier evidence; this backend increment does not establish a new live-provider or packaged-workspace journey. [Verification record](verification/admission-integration-20260916.json).
- **Storage/provider evidence:** 36 storage tests include atomic companion updates and 11 dispatch-gate tests, including actual separate-process contention and SIGKILL after a committed claim. Provider tests comprise 36 existing tests plus 17 session tests. Protocol fixtures perform zero inference. [Storage design](storage-design.md), [session design](provider-session-design.md), [protocol evidence](verification/provider-session-protocol-20260916.json).
- **Plan/admission integration:** 17 assembled plan tests and 20 admission scenarios passed. They cover exact context/profile input, current authority, expiry, reduced limits, duplicates, reconnect usage, worker slots, directory replacement, uncertainty and submission/revocation ordering. Five descriptor/ancestry tests cover physical directory identity. [Plan authority](plan-authority.md), [execution admission](execution-admission.md).
- Historical frontend baseline: strict TypeScript, **43 tests** and production build passed. Schema-v2 previews reject legacy or mismatched phases; context exclusions, required evidence and stale responses remain covered.
- Durable context delivery: **15 worker + 9 supervisor tests** cover exact phase/input binding, immutable queued manifests, incremental/unsupported acknowledgment, duplicate races, restart fencing and recovery. The shared reducer preserves worker record schemas and receipts; supervisor planning/review has no fabricated writer or assignment. Cross-projection guards fence stale commits. [Design](context-delivery-design.md).
- Supervisor execution: **11 new tests**, alongside 10 existing worker tests, prove writer-free phase registration, one unclosed supervisor per team, worker independence, typed scope/proof rejection, database reopen fencing, concurrent duplicate suppression and legacy receipt compatibility. Registration does not establish current plan/policy/spending authority. [Design](execution-authority.md).
- Separate runner/client: **33 tests** cover private v2 framing/scopes, bounded duplex input/output, ordered actual write/EOF receipts, stream/capture consistency, malformed/gapped/replayed frames, blocked/unread pipes, heartbeats and cancellation/drop. A 512 KiB stream survives beyond the terminal capture cap. Actual coordinator SIGKILL stops cooperating fixture work. Escaped-child and watchdog-death containment remain unqualified. [Design](runner-design.md).
- Managed workspace service: 10 ordinary tests cover actual independent repositories, interrupted materialization, occupied/replaced paths, baseline integrity, old receipts and missing keys. The opt-in **actual managed APFS roundtrip also passed**: SQLCipher enrollment with a synthetic random key, encrypted mount, two worker repositories plus integration, database/handle reopen with stable identities and verified non-force detach. No live Keychain or provider calls. [Design](managed-workspace-design.md).
- The synthetic dispatch driver passed worker capture/SIGKILL and supervisor duplex/SIGKILL-after-inclusion. The supervisor sent 1,586 context bytes, observed four output events and input EOF, held zero project writers and retained Included evidence after restart. Normal completion requires explicit stream completeness, exact byte totals and normal process exit. Both fixtures retain Unknown effects without claiming provider acceptance/acknowledgment. **Zero inference; no redispatch.** [Report](verification/dispatch-fixture.json), [scope](dispatch-fixture-design.md).
- Native UI: encrypted revision 11/15-event state reopened; required-context preview preserved queued receipts. A held application lock caused a visible startup error; releasing it and using Retry restored the same state. Saved Codex binding reopened, app-only disconnect advanced the registry to revision 2 and an explicit status recheck still reported authenticated. Final rebuilt-app preview showed schema 2, 5 included/1 omitted, 5,469/32,768 bytes and unchanged revision 11. [Native smoke record](verification/native-smoke-20260916.json).
- Original APFS lifecycle fixture passed encryption, wrong-key handling, stable-path reopen, marker recovery and exact non-forced detach. New managed-service tests extend that evidence to repository provisioning, without claiming live Keychain enrollment or complete application recovery.
- Historical storage crash harness: **1,000/1,000 actual SIGKILL trials passed**, seed `20260916`, through the new dispatch-gated write path. All **6,256 received ACKs** survived; **6,399 events** recovered, including 143 commits before ACK. [Preserved results](verification/storage-crash-admission-1000.json). The [earlier seed-20260915 report](verification/storage-crash-1000.json) remains preserved. Both are storage-only evidence, not the full application crash gate.
- Installed versions observed: Claude Code `2.1.232` and Codex `0.153.4`. Official status checks initiated no inference. No credential-cache files were opened.

Build artifacts use an internal macOS cache through `scripts/native.mjs` because external-volume metadata broke vendored OpenSSL builds. Tauri/Vitest exclude AppleDouble sidecars. No milestone is declared beta-qualified.

## Required beta evidence

- [ ] Zero lost acknowledged events at 1,000 randomized full application crash points.
- [ ] Complete one-writer and permission invariants at the native boundary.
- [ ] At least 80% verified continuation on the curated benchmark.
- [ ] Six supervisor/worker combinations, including three same-account sessions.
- [ ] Every enabled native-child profile qualified separately.
- [ ] Complete login-feature journey with actual artifact transfer and reviewed uncommitted application.
- [ ] Stop-all, supervisor/core/runner failures and unknown-effect recovery.
- [ ] Atomic hierarchy reservations and unknown-charge restrictions across every inference path.
- [ ] Coordinated SQLCipher/blob/Keychain/encrypted-workspace reopen, backup and recovery.
- [ ] Skill compatibility, restricted evaluation, approval and rollback.
- [ ] Project-open/search/context/recovery performance targets measured against representative data.
- [ ] Signed distribution, accessibility and opt-in telemetry checks.

## Next implementation work

1. **F2.2/F2.3 production integration:** preserve verified worker/supervisor/follow-up context, preview/retrieval and continuous ingestion. Complete durable decision/instruction proposals, including fresh-review reselection of undecided evidence after failed turns; then atomically connect trigger claims and production request producers to fresh admission. Verify packaged collection/history/recovery separately.
2. **A1.2/A1.3 → A2:** qualify the implemented named-profile adapter through the actual managed launch, effective account/billing and all enabled tool/lifecycle surfaces. Expand negative controls; preserve earlier failures. Enroll only from retained capability evidence and prior user scope. Preserve the 3A.2c request/confirmation path. Its empty launch registry grants no execution authority by itself.
3. **3A.3b / 3A.4b, parallel recovery track:** use original provenance and durable edited observations to establish independent quiescence, guarded release and remount/edited activation. Original-intent cancellation and owned-mount detach are implemented; the latter passed the synthetic-key native APFS fixture. Interrupted jobs retain explicit reconciliation. Orphan cleanup and coordinated database/blob/workspace backup/key recovery remain beta requirements.
4. **A3/R1 packaged verification → E:** exercise plan/capture/preparation, exact confirmation, tool decisions, history and recovery with a qualified profile. Prove one user-authored approved assignment through actual execution/checks, stop, edited reopen and supported resume. R1's history/audit implementation already exists. E does not require F2 or a native supervisor; no real model turn has been demonstrated.
5. **F2.2–F2.4 / 6A–6F → G:** add per-turn context snapshots/retrieval, durable triggers/instructions and the restricted native supervisor bridge. Recover the supervisor while preserving approved work, then prove it directing one worker using actual delivered evidence.
6. **H1 → H2 and remaining beta scope:** prove one selected qualified topology with two simultaneous workers, exact artifact consumption and reviewed integration. Qualify the remaining combinations alongside product completion; all six and enabled children must pass before beta. Finish continuity/handoffs, developer tools, Skills Hub, approved learning, backups and all release gates.
