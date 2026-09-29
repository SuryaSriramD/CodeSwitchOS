# Project and conversation interface — 22 September 2026

## Changes

Implemented the user's supplied Codex/Claude interface references as a light project-first shell. The sidebar shows actual project names and nests the selected project's conversations beneath its folder. Selecting another project uses the same retained request owner and receipt validation as Projects; inactive projects do not read conversations outside the selected project scope. New chat is separate from existing saved conversations, and the inspector starts closed.

The central welcome and composer show the selected project name. A project chooser appears above the composer. The no-project welcome offers Choose project. Usage navigation opens a read-only Overview/Models panel with recorded conversation counts and an activity calendar. Missing token/session/model totals are shown as unavailable: current desktop contracts have no usage ledger, and input context token estimates are not consumption. Browser simulation is excluded from usage totals.

Native startup now automatically requests workspace opening once from a verified cold choice. Signing diagnostics moved under Advanced startup and recovery in Workspace tools. Explicit offline recovery can be selected for the next launch, including from failed startup; the existing exclusive maintenance owner remains intact. A superseded open acknowledgement triggers a status read, never a second open. Failed/unknown/pending operations are not automatically replayed. Encryption, Keychain entries and permissions were not changed.

## Verification

- Bundled Node v24.19.0, Vitest single worker with `--no-isolate`: **99/99 tests passed across 11 files in one final run**. Files: App, startup-mode, useAutomaticWorkspaceStartup, ProjectNavigation, Projects, ConversationWorkspace, UsageOverview, WorkspaceTools, AppProjects, AppIntegrationCandidates and AppSkillsHub.
- Tests cover automatic opening under StrictMode/remount, delayed and hanging startup replies, explicit recovery, failed startup retry, selection interlocks, stale project/conversation replies, draft preservation through Usage, New chat isolation, return to an existing preview and truthful usage states.
- TypeScript passed. Vite production build passed; existing large main-chunk warning remains nonblocking.
- Browser visual verification covered the empty welcome, selected project/composer, collapsed inspector, usage and workspace tools. A temporary in-memory native-contract fixture verified three project folders, nested conversation titles and the recorded activity calendar at 1280×720 and the native minimum 900×640. These were synthetic records, with no real provider or native operations. Temporary fixture source was removed and its tab closed; viewport override reset.
- `git diff --check` passed. No credential access, provider inference or native execution experiment was performed.

Logs: `/tmp/codeswitchos-reference-ui/verified-tests.log`, `/tmp/codeswitchos-reference-ui/final-build.log`. Earlier focused checks overlap and are not added to the final 99.

## Native packaging blocker

The Xcode toolchain reports its updated license has not been accepted (`xcodebuild -checkFirstLaunchStatus` exits 69). The user was asked to review and accept it in Xcode if they agree. No agreement was accepted on their behalf. This source update has **not been packaged or installed**; the existing Applications bundle remains the September 19 build. Native GUI/Keychain acceptance and live coding qualification remain unchanged.

### Subsequent packaging result

The later [Source Control implementation](source-control-20260922.md) successfully built, signed and installed the September 22 sources at the same Applications path. `xcodebuild -version`, the native compiler and Git worked; exit 69 from `-checkFirstLaunchStatus` alone did not establish a continuing license blocker. The agent did not accept an Xcode agreement. This supersedes the installation status in the historical paragraph above.
