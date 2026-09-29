# Embedded editor and development services — 2026-09-26

Implemented within the existing React/Tauri application. Monaco remains the editor; there is no separate IDE shell.

## Observed verification

- `pnpm rust test -p codeswitch-desktop --lib ide_workspace -- --nocapture`: **15 passed**. Includes descriptor-relative create/move/Trash (injected disposable Trash), path/symlink protections, optimistic file version conflicts, real kernel watcher events, overflow rescan, native TypeScript service, working-copy session rejection, human editor/task ownership sharing, agent exclusion until process cleanup, PTY cleanup, and Git packed/worktree reads.
- `pnpm rust test -p codeswitch-orchestrator --lib editor_recovery -- --nocapture`: **2 passed**. Encrypted durable acknowledgments, exact retry, stale-sequence/tombstone rejection, reopened-store drafts, new-renderer fencing; marker text absent from SQLCipher file.
- `NODE_OPTIONS=--no-experimental-webstorage pnpm --filter @codeswitchos/desktop exec vitest run src/features/ide/services.test.ts src/features/ide/workspace.test.ts src/features/ide/recovery.test.ts src/features/ide/IdeWorkbench.test.tsx --maxWorkers=2`: **26 passed**. External edits across inactive tabs, retained dirty text, save-during-human-terminal, partial-rename prevention, late replies across projects, root-generation-specific recovery, lost-checkpoint reply retry, output retention, and uncertain-process ownership.
- `node --test apps/desktop/src-tauri/resources/ide/services.test.cjs`: **4 passed**. Real TypeScript tsconfig aliases, diagnostics against unsaved buffers, cross-file definition/references/rename without disk writes; named package task output/nonzero exit; upstream DAP real breakpoint/stack/variables/continue; TypeScript emitted JavaScript with a breakpoint in the mapped `.ts` source.
- Frontend typecheck passed before the extension agent's parallel additions; latest run reported only that agent's `browser-worker.ts` optional-string error, communicated to its owner. No B/E errors remained.

## Packaged services

`scripts/prepare-ide-services.mjs` runs at build preparation, copying the locked TypeScript compiler/lib declarations/licenses into Tauri resources. It downloads Microsoft js-debug only at build preparation, verifies the official release asset SHA-256, and records resource provenance. Runtime startup performs no npm install or download.

- TypeScript **5.9.3**, Apache-2.0.
- Microsoft js-debug standalone DAP **1.140.0**, MIT.
- Archive: https://github.com/microsoft/vscode-js-debug/releases/download/v1.140.0/js-debug-dap-v1.140.0.tar.gz
- Official release asset digest: `27dab92937ec1ab35821ae955aac867544fe06a1b6307229049f2d789af10968`.
- `resources/ide/services-origin.json` records versions, upstream source, archive digest and first-party service script hashes.
- Native services use installed Node and report a capability error if unavailable. Packaged release resolves its service directory from the Tauri resource directory, not repository node_modules.

The DAP client performs the upstream child-target handshake. It pauses initial execution until requested breakpoints can be reapplied after source maps are available, then continues to the requested breakpoint. Process readers/input and output history are bounded. Mutating task/debug sessions retain native human writer ownership until cleanup; read-only language sessions do not take writer ownership. Project switching retains task ownership/output in its original working copy.

## Boundaries and remaining acceptance

- Installed, signed application UI qualification remains with the release owner; these results are source/native test results, not proof of installed UI journeys.
- Actual NSFileManager system-Trash discovery/move has compiled but the automated mutation test uses its own disposable Trash directory. Trash operations preserve the file using same-volume descriptor-relative moves; Finder “Put Back” metadata is not promised.
- Editor crash recovery preserves only acknowledged checkpoints. Unacknowledged final keystrokes are protected by the close flow but cannot be promised after sudden process death. Recovery never silently writes draft text to project files.
- File operations remain bound to the selected original project scope. Long-lived watcher/service/checkpoint identities carry native working-copy generation. Full editor switching into linked/agent copies is a separate integration requirement.
- JS/TS is the first project language cohort. Read-only compiler host ignores project plugins. Problems cover up to 5,000 configured source files / 1,000 diagnostics; buffers remain limited to 1 MiB each.
- Tasks expose package scripts and VS Code `process` tasks; shell-task substitution, task dependency graphs, and arbitrary extension task providers are not included.
- Debugging launches Node entry files, supports breakpoints, source maps, continue/step/pause, call stacks, variables and evaluation. Browser debugging, arbitrary adapter packages, remote attach and full launch.json resolution are not included.
- External processes that deliberately daemonize outside the retained session are not a sandbox guarantee; ambiguous cleanup retains the native ownership fence.

## Rust and consistent working-copy follow-up

The packaged Rust bridge uses the installed rustup toolchain and a bounded LSP transport. Cargo metadata is read with `--no-deps --frozen` from a private temporary directory using pinned toolchain binaries. The bridge supplies an inline local-crate graph to rust-analyzer; project toolchain overrides, project command configuration, build scripts, proc macros and automatic cargo checks are not activated by opening a file. Explicit Tasks remain the build/check path. This follows the official [inline project format](https://rust-analyzer.github.io/book/non_cargo_based_projects.html) and its documented [configuration security boundaries](https://rust-analyzer.github.io/book/security.html).

- Actual installed rust-analyzer test passed cross-file definition and rename with an unsaved source overlay. Original source, Cargo.lock and build output remained unchanged; a fixture build script and project compiler override were not run.
- Initial Rust analysis covers local workspace crates/modules and the standard library when rust-src is installed. External registry crates, generated build-script configuration and proc macros are outside this first read-only profile.
- Frontend service tests now include same-project/different-copy task output retention, rejected late language responses and Rust-only overlay dispatch. Together with the workbench suite, 13 tests passed.
- Editor model URIs, native file/watch requests, task/debug sessions and terminal owners include the native working-copy generation. Source Control and the editor use the same selected copy; changing it preserves separate unsaved buffers.
