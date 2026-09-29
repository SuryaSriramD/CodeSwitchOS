# Native project opening — 22 September 2026

## User-facing changes

- Replaced the project name/path form with the macOS folder chooser. Existing folders supply their project name automatically; registered folders resolve to their saved project.
- The Projects sidebar + and Command-O open the chooser directly. Native no-project screens offer Open folder.
- The composer opens a compact, searchable saved-project dialog. Escape, close and cancel preserve the conversation draft; selecting the current project returns to it without creating another conversation.
- Full Projects management retains history/imports and exact-request recovery. Folder selection is read-only; registration remains a separate scoped command with a retained receipt.

## Verification

- 84 distinct frontend cases passed across focused runs: Projects 20; AppProjects 11; ProjectNavigation 12; AppWorkbench 5; ConversationWorkspace 13; App 23. One existing App worker-tool-scope timing case failed in a batch and passed when rerun alone; it is counted once.
- Eight native folder chooser tests passed, covering canonical Unicode paths, automatic labels, cancellation, no registration from choosing, stale project/core scope, invalid paths and retained chooser/application ownership.
- TypeScript and desktop library Clippy with warnings denied passed. Production frontend build passed with the existing main-chunk size warning.
- No provider inference or execution experiment was performed.

Build log: `/tmp/codeswitchos-project-opening-build.log`. Final project navigation integration log: `/tmp/codeswitchos-project-opening-owned-final.log`.

## Installed desktop verification

- Built and signed the debug bundle using the existing local signing identity. Installed and verified it at `/Users/suryasriramduvvuri/Applications/CodeSwitchOS.app`, retaining the stable path and signature identity. The prior bundle is backed up at `/Users/suryasriramduvvuri/Library/Application Support/CodeSwitchOS/AppBackups/20260922-164718-CodeSwitchOS.app`.
- Verified that the sidebar + opens the native Open Project directory dialog. Command-O also opened it, and Escape returned to the same selected project with controls enabled.
- The user opened `CodeAgentTool`; native inspection confirmed its folder name and path in the sidebar, welcome and composer. No manual naming screen appeared.
- Visually verified the compact saved-project dialog, initial search focus, current-project marker and Escape dismissal. Left the app on the user's selected CodeAgentTool project.
- UI automation briefly timed out after the first dialog closed. A process sample showed an idle main loop and no picker worker deadlock; the user confirmed normal responsiveness. Reconnecting restored inspection, and subsequent Command-O/cancel verification succeeded without source changes.

The app opened encrypted storage without a Keychain prompt during this verification. This change does not qualify live provider execution.
