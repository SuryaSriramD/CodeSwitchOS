# Local extensions in the embedded editor

CodeSwitchOS imports local VSIX files into an immutable cache. Installation runs no scripts. Versions start disabled; enable, disable, rollback and uninstall are separate actions. No Open VSX or Marketplace connection is included.

## Service integration

The existing editor uses the maintained [Monaco VS Code API](https://github.com/CodinGame/monaco-vscode-api) 37.1.0 family, including exact editor/API aliases, service-backed models and a browser-worker extension host. The old demonstration API shim and its browser probe have been removed. Historical demo-host evidence does not qualify this replacement.

Native files, saves, working-copy ownership and encrypted recovery remain authoritative. The service filesystem exposes bounded reads from the selected copy and current buffers. Direct extension filesystem writes are refused. Formatting applies one undoable edit after checking the document version, working copy, activation generation and current writability; Save uses existing native conflict checks.

Working-copy changes, configuration and package activation share one serialized lifecycle. Other copies' service models are closed after their drafts remain with the native checkpoint owner. File watcher updates and rescan invalidation reach the extension filesystem. A generation fence rejects late reads, including switching away and back to the same copy.

## Named browser profiles

| Package | Version | Archive SHA-256 | Implemented target |
| --- | --- | --- | --- |
| Prettier | 12.4.0 | `fb730ea4306d09cdc0a3aaa9e9baae28058cc97a4fbfce8b056b377a0639a9fe` | Bundled formatter, document/range edits, selected formatter and UI options |
| Red Hat YAML | 1.24.0 | `0668758312a7fa6beda259ca5a6849d90c5d519df6415edbe246c135e06d7168` | Browser language client/server worker, diagnostics, completion, hover and local schema associations |
| Dracula Official | 2.24.3 | `03f3b92496dd7f9983bbeed0864681e049d7a94e459430b299f47b3e2e8e3a75` | Retained declarative theme |

Released browser entries are unchanged. Native asset descriptors bind package ID, archive hash, activation generation, canonical relative path, size, MIME type and member digest. Reads revalidate these bindings and archive bytes. Disabling, switching versions and uninstalling revoke the generation.

Automatic schema downloads, SchemaStore and telemetry are disabled. Schema associations accept copy-relative JSON paths; imported schemas must be placed in the working copy. Local references use bounded native reads. Prettier provides YAML formatting. Project-installed Prettier/plugins/config resolution, Node-only extensions and general VS Code extension compatibility remain outside this profile.

A bundled CodeSwitchOS adapter registers YAML's public `registerContributor` API for the `codeswitchos` scheme. It reads schemas and local `$ref` targets through `workspace.fs` within the current copy, rejects other copies/network paths and stale reads, and is disposed with the same worker host. This leaves the released YAML client/server bytes unchanged. The adapter's 19 tests cover scope, decoding, bounds and lifetime fences.

## Worker boundary and bounds

Only the trusted pinned bootstrap runs in the iframe. Package code runs in dedicated workers. The iframe has a separate local-only CSP permitting the evaluation required by the upstream browser host; the application document does not gain `unsafe-eval`. It has no network/IPC connection permission. Exact package identities are checked before activation. This replaces the old opaque-origin miniature API, so its previous security acceptance is not reused.

The generated bootstrap explicitly acknowledges complete worker shutdown. The host fences late creation and closes retained RPC endpoints on termination. A trusted MessagePort proxy bounds aggregate bidirectional RPC to 8 MiB/frame, 1,024 frames/rolling second and 32 MiB/rolling second; ordinary controls retain 512 KiB/frame and 256 frames/rolling second. The original 256 RPC-frame cap was below observed normal JSON startup (270 frames); real Prettier/YAML plus schema refresh reached 495 frames and 400,748 bytes. Exceeding a limit terminates the host with an error. At most 32 nested workers are retained. Seventeen deterministic tests cover real binary transfers, port preservation, limits and shutdown ordering. Packaged origin/CSP behavior and native IPC denial still require installed-app observation.

Archive bounds remain 16 MiB compressed, 64 MiB expanded, 4,096 members, ratio 200. Ordinary members are at most 4 MiB; qualified executable members may reach 8 MiB. Runtime asset reads are separate from bounded worker control/RPC traffic. Schema and document reads are copy-scoped, limited to 1 MiB per file and 4,096 observed paths per binding.

## Qualification status

Native released-package/asset tests: 8/8 passed. Filesystem, formatting and lifecycle regressions pass at their recorded revisions. The frontend service bundle builds. Headless Chromium with application/iframe CSP observed actual released Prettier formatting, YAML nested-worker startup, absolute local-schema/sibling-reference diagnostics, schema-change refresh and acknowledged worker stop/restart. These browser checks use a read-only fixture transport. **Actual Prettier/YAML behavior in the signed application has not yet been qualified.** The Mac was locked during installed testing; native worker/origin/IPC behavior and the full installed lifecycle remain acceptance gates.

See [native and lifecycle evidence](verification/extensions-native-20260926.md) and the [product tracker](../PRODUCT_TRACKER.md). Recovery UI evidence is recorded separately from extension acceptance.
