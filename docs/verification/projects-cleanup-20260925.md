# Projects selection and cleanup — 25 September 2026

## Request and findings

Remove verification projects from the installed app and correct project selection.

The installed app showed `Projects could not be loaded` in the sidebar while the Projects screen loaded the catalog. Both mounted surfaces request the catalog, but the native project handler rejected overlapping requests with one global busy flag. Project selection also reordered the selected row, cleared rows during refresh, and used a sidebar callback that did not bring the conversation into view from Code layout.

## Changes

- Queue native project requests on a worker thread rather than rejecting overlapping reads.
- Keep verified project rows stable during refresh, visibly mark the current project, and ignore late selection responses after another project takes over.
- Use the same chat/drawer navigation after opening from the sidebar, folder dialog or project picker. Retain per-project drafts and editor buffers.
- Provide **Remove from Projects** for a non-selected project. It removes the navigation entry, preserves its files/history/identity, and restores that identity when its folder is opened again. Active managed writers and unfinished Git operations must finish first. Existing authenticated catalog records remain compatible.
- Removal uses the existing guarded command/receipt path, including interrupted-command reconciliation. Retained visible plus removed registrations remain within the storage inventory limit of 64.

## Cleanup inventory

| Saved entry | Folder disposition |
| --- | --- |
| CodeSwitchOS diff verification | Its generated temporary folder was already absent. |
| codeswitch-direct-chat-1tycc7fw | README identified it as a disposable public verification sample. Moved the entire folder to Trash. |
| CodeSwitchOS smoke test | Registered root is `/private/tmp`, a shared macOS temporary directory. Remove the saved entry only. |
| CodeAgentTool | User project; preserve selected project, files and history. |

## Verification

- Frontend: 49 tests passed across Projects, ProjectNavigation, AppProjects, AppDirectChat and AppProjectConversations. Covers removal/current-project protection, saved-receipt recovery, delayed selection, folder-opening races and per-project draft retention.
- Native: 20 orchestrator project/authentication tests and one concurrent-request test passed. Includes retained history/identity, missing folders, stale commands, current-project protection, exact retries and externally located agent working-copy ownership.
- TypeScript and whitespace checks passed.
- Signed debug build completed; strict deep signature checks passed on the built bundle, staged copy and installed `~/Applications/CodeSwitchOS.app`. Previous app copy is retained in Trash.
- Installed native app: sidebar and Projects screen loaded together without the previous busy error. Selected CodeAgentTool and the smoke-test project in both directions; project order stayed fixed. Switching from Code layout brought the selected project's Chat into view and restored its own unsent verification draft. Cleared that draft without sending it.
- Removed all three verification entries using the native **Remove from Projects** actions. Both sidebar and management list updated to contain only CodeAgentTool.
- Restarted the app and verified CodeAgentTool remained selected, all test entries stayed absent, the composer was empty, and encrypted local state opened successfully.

Logs: `/tmp/codeswitch-projects-ui-20260925.log`, `/tmp/codeswitch-project-removal-native.log`, `/tmp/codeswitch-project-request-queue-native.log`, `/tmp/codeswitch-projects-desktop-build-20260925.log`. Exact folder move and installation rollback locations are recorded in `/tmp/codeswitch-project-cleanup-20260925.json` and `/tmp/codeswitch-projects-installed-20260925.json`.

No provider message or model turn is needed for this verification.
