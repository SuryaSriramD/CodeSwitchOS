# IDE integration inside CodeSwitchOS

25 September 2026 · Corrected application boundary · Open VSX excluded

The [central tracker](../PRODUCT_TRACKER.md) records scope, decisions and progress. The [implementation plan](../IMPLEMENTATION_PLAN.md) defines delivery. This document explains the integration boundary.

## Application boundary

Keep the current **CodeSwitchOS React/Tauri application**. Add an IDE workbench within its existing workspace, sharing projects, conversations, Source Control, providers, encrypted history and agent context. Chat, Code and Split are layouts inside the same app.

The separate Code-OSS application was an assistant misinterpretation. Its build/signing/extension-host prototype is superseded. The user requested all the IDE capabilities except Open VSX, not a replacement shell or another installed product.

## Components to integrate

| Surface | Integration inside CodeSwitchOS |
| --- | --- |
| File explorer and tabs | Extend current Activity Bar/sidebar; bind files to the selected project and actual working copy. |
| Code editor | Embed Monaco in React; implement native read/save/watch, dirty-buffer handling and external-change reconciliation. |
| Search and navigation | Native repository search, clickable results and editor selection; add language services through explicit providers/LSP integration. |
| Terminal | Embed xterm.js and connect to a scoped native PTY process with lifecycle/Stop/ownership handling. |
| Source Control, graph and worktrees | Extend the existing native Git service and React panels; retain staged-content commits, hooks/signing and uncertain-operation handling. |
| Chat | Keep current direct conversation and Tauri commands; share editor selection/files as explicit context. |
| Agents and shared context | Reuse the durable Rust development graph; add thin Tauri wrappers and React views, then qualify actual worker dispatch. |
| Problems, Output and debugging | Integrate diagnostics/output and supported debug adapters into the bottom panel. |
| Plugins and local VSIX | Prove a compatible in-app host/API layer. Do not equate editor embedding with extension compatibility. Open VSX remains excluded. |

Monaco is an embeddable code editor derived from VS Code. Its documented API supports editor models and language-feature providers, but ordinary VS Code extensions do not run in Monaco alone. [Monaco documentation and FAQ](https://github.com/microsoft/monaco-editor)

xterm.js provides the terminal frontend; the application must supply the process connection. [xterm.js](https://xtermjs.org/)

VS Code extensions depend on extension-host runtimes and APIs. Compatible plugin hosting is a distinct integration requirement, retained in scope without promising universal compatibility or marketplace access. [Extension-host documentation](https://code.visualstudio.com/api/advanced-topics/extension-host)

## Native ownership

Use existing `DesktopRuntime`/`CoordinatorService` state through Tauri commands/events. Direct chat, native folder selection and Git already have registered commands. Add wrappers for the development graph and the new file/terminal services. Do not instantiate the prototype `NativeService` inside desktop: it independently opens the encrypted store and would compete for application ownership.

Keep one authoritative selected project and explicit original-owner bindings for running work. Preserve unsaved buffers and drafts; do not silently overwrite user edits. Concurrent writable agents need separate managed working copies and coordinated Git metadata. A task record or scheduler claim does not itself launch a model or grant write access.

## Delivery order

1. Existing-app Explorer, editable tabs and file read/save/watch.
2. Chat/Code/Split layouts, repository search and terminal.
3. Git graph/worktree controls and editor/terminal/agent conflict handling.
4. In-app development graph, real bounded dispatch, lead/peer context delivery and self-development acceptance.
5. Language/debug/plugin depth and release verification through the existing CodeSwitchOS app.

The reusable backend work remains valuable. The external Code-OSS UI cannot be treated as already integrated React components. [Superseded prototype record](verification/ide-orchestration-20260925.md).
