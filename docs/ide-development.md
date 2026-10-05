# Developing the integrated CodeSwitchOS workbench

5 October 2026 · Existing React/Tauri application

The workbench lives in `apps/desktop`. Run the existing app; there is no separate IDE executable, Code-OSS checkout or extension bridge.

## Run

```sh
pnpm install
pnpm desktop dev
```

`pnpm dev` runs a browser-only preview. Local files, terminal processes and persisted agent tasks require Tauri; the preview states that they are unavailable.

```sh
pnpm typecheck
pnpm test
pnpm build
pnpm rust test -p codeswitch-desktop ide_workspace::tests
pnpm rust test -p codeswitch-desktop development::tests
pnpm rust test -p codeswitch-orchestrator development_orchestration
pnpm desktop build --debug
```

The native wrapper uses the existing internal-disk Cargo cache and stages the private runner. The existing local macOS signing override and application identity remain in use.

## Component boundaries

- `src/features/ide`: project-bound Explorer/search, Monaco file models, editor buffers, repository inspection and xterm terminal.
- `src/IntegratedWorkspace.tsx`: Chat, Code and Split layouts; both surfaces remain mounted.
- `src-tauri/src/ide_workspace.rs`: bounded text access/search, Git inspection and PTY lifecycle through the existing desktop runtime.
- `src/features/development` and `src-tauri/src/development.rs`: durable task/dependency/context panels and IPC through the existing coordinator.
- Existing `DirectConversation`, Source Control and provider/storage services keep their responsibilities.

Monaco and language workers are bundled locally. No editor CDN or online extension catalog is required. The terminal is a real native shell, with its original project and process ownership retained.

## Current boundaries

The editor supports existing regular UTF-8 files up to 1 MiB. Save compares the disk version, retains drafts after conflicts, and atomically replaces the file under the app's writer-admission gate. Symlink traversal and Git internals are excluded from file access. External processes cannot be forced to obey the app's leases.

The terminal reserves its working copy against agent and Git mutations. Conflict-checked editor saves can coexist with a known active human terminal; unknown ownership blocks writes. Stop and confirmed native settlement are required before starting an agent or mutating Git. Switching projects retains its original owner so you can return to the terminal; navigation does not cancel commands. Its initial working directory is the project; this is not a shell sandbox.

Unsaved editor buffers survive layout and project navigation; acknowledged draft recovery and external-change conflict controls are implemented. Complete installed crash/quit/reopen acceptance remains open. Saving continues to require exact disk-version and copy ownership checks.

Independent agents, shared project context, dependencies and reviewed integration are implemented alongside Git branches/remotes/worktrees, JS/TS and supported Rust language services, Node/TypeScript debugging, tasks and a defined local VSIX cohort. The new debugger ownership/selected-frame and all-changed-files Source Control fixes have focused test evidence; native and installed lifecycle acceptance remains separately tracked in [PRODUCT_TRACKER.md](../PRODUCT_TRACKER.md). Supported extension behavior is limited to the documented cohort; Monaco itself is not a general VS Code extension host. Open VSX remains excluded.

## Removed prototype

The separate `apps/ide-extension`, `crates/ide-service`, native headless facade and Code-OSS build/signing/smoke tools have been removed. The separate installed prototype and its source cache were moved to the macOS Trash. The existing CodeSwitchOS app and its encrypted data were preserved. [Historical prototype verification](verification/ide-orchestration-20260925.md) records the abandoned approach; its commands are no longer supported.
