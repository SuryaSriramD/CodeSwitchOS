# Integrated IDE verification — 25 September 2026

## Scope

This increment integrates tools in the existing `apps/desktop` React/Tauri application. It does not create a new IDE application or a second encrypted-store owner.

Delivered surfaces: Explorer/search; Monaco file tabs and save/conflict handling; Chat/Code/Split layouts; xterm/native PTY; native Git graph and working-copy inspection; durable task/dependency/context panels; selected-note insertion into a chat draft; unsaved editor close/Quit protection.

The original direct Codex conversation and everyday native Source Control remain. Creating tasks records coordination metadata; it does not launch workers. Full worktree lifecycle, external language/debug adapters, plugin compatibility and automatic parallel dispatch remain in the [tracker](../../PRODUCT_TRACKER.md).

## Automated checks

| Check | Evidence |
| --- | --- |
| Integrated frontend regression batch | 107 tests across 13 files passed: projects/conversations, Source Control, embedded IDE, layout, task/context and quit protection. |
| Legacy tool navigation | 21 tests passed after updating two fixtures to navigate through Settings → Workspace tools. Removed sidebar entries are no longer assumed. |
| Final terminal navigation regression | All 16 IDE frontend tests passed after preserving terminals and late-start replies under their original project. These overlap the batch above. |
| Native file/search/PTY/Git services | 9 tests passed, plus a Unicode search regression. Disposable repositories and real PTY processes; no provider calls. |
| Native development wrappers | 2 tests passed: selected-project binding and renderer authority/provenance rejection. |
| Native quit protection | 2 tests passed: current draft confirmation and rejection of stale renderer/out-of-order state. |
| Existing native conversation | 15 tests passed using fixture provider children. |
| Existing core conversation authority | 12 tests passed. |
| Desktop Rust Clippy | `--lib -- -D warnings` passed. |
| Packaging preparation | 12 cases passed after removing the separate bridge target. |
| TypeScript and production frontend | Passed; all five Monaco workers are bundled locally. Monaco/TypeScript assets produce size warnings. |
| Diff hygiene and prototype removal | `git diff --check` passed; obsolete paths and Cargo/pnpm/build references absent. |

Frontend runs on this machine used `NODE_OPTIONS=--no-experimental-webstorage` to keep Node 25's native storage global from overriding jsdom storage. These are scoped checks (128 distinct frontend cases), not a claimed full-repository or release qualification.

## Browser checks

- The actual app preview exposes a single Activity Bar and Code/Chat/Split controls; switching layouts retains the chat draft.
- A temporary component fixture loaded real Monaco and its local workers with no observed console errors. Keyboard edits produced dirty indicators; save cleared them; Chat/Split retained both buffers.
- The 900×640 viewport kept both panes within bounds, with the split arranged vertically.
- The fixture used explicit in-memory test data. It did not read user files, launch providers, or stand in for native filesystem/Keychain acceptance. Its HTML/source were deleted after verification.

## Native application

The existing CodeSwitchOS.app builds for Apple Silicon using its existing local signing identity. Strict deep signature checks passed on the built bundle, staged installation and installed copy. Installation target: `~/Applications/CodeSwitchOS.app`; the previous app copy is retained in Trash for rollback.

The computer-use service reported the Mac locked, so the new installed desktop window/Keychain journey has not been inspected. No new real model turn was sent. Automated PTY/Git tests use disposable fixtures.

## Cleanup

Removed the separate extension package, JSON-lines service, headless native facade, Code-OSS bootstrap/patch/build/signing/smoke tools, manifest entries, and obsolete convenience wrappers. The standalone `CodeSwitchOS IDE.app` and its Code-OSS cache were moved to Trash. The existing app identity, provider login, encrypted history, reusable native chat/Git and durable task/context core were preserved.

## Limits

- Existing regular UTF-8 files up to 1 MiB; no symlink traversal or Git internals. Refresh occurs periodically and on focus; this is not a kernel file watcher.
- Atomic editor saves use the managed writer-admission gate and disk-version checks. External tools cannot be forced to honor app leases.
- Each PTY holds project write ownership until confirmed Stop/exit. Navigation retains the original terminal; stop it before editor saves, agents or Git writes. Crashes/uncertain exits retain the existing recovery fence. A shell working directory is not a sandbox, and deliberately detached external processes are outside managed ownership.
- Unsaved buffers survive in-app navigation; they are not durable crash-recovery records.
- The graph is a bounded textual Git graph; worktree creation/removal and interactive historical file inspection remain unfinished.
- Task/context data is durable. Automatic dispatch and automatic context delivery are not enabled; selected notes reach chat only through the explicit draft-insertion action.
