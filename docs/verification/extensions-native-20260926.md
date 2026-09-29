# Local extensions: native package and recovery UI verification

Date: 2026-09-26. Environment: macOS/Apple Silicon, local development checkout.

## Result and qualification boundary

The native extension service accepts the exact released Prettier and YAML browser packages below and returns verified package descriptors and binary assets. **This establishes native package compatibility, not installed browser-host compatibility.** Activation, actual formatter/language-server behavior, nested-worker shutdown and the packaged Tauri authority boundary still require assembled-app checks.

The existing React/Tauri application and embedded editor are retained. No Marketplace or Open VSX acquisition flow was added to the application.

## Unmodified upstream fixtures

| Package | Archive SHA-256 | Archive bytes | Browser entry |
| --- | --- | ---: | --- |
| `esbenp.prettier-vscode` 12.4.0 | `fb730ea4306d09cdc0a3aaa9e9baae28058cc97a4fbfce8b056b377a0639a9fe` | 3,643,663 | `dist/web-extension.cjs` |
| `redhat.vscode-yaml` 1.24.0 | `0668758312a7fa6beda259ca5a6849d90c5d519df6415edbe246c135e06d7168` | 1,052,814 | `dist/extension-web.js` |

Downloaded from the publishers' released assets:

- [Prettier 12.4.0 VSIX](https://github.com/prettier/prettier-vscode/releases/download/v12.4.0/prettier-vscode-12.4.0.vsix)
- [YAML 1.24.0 VSIX](https://github.com/redhat-developer/vscode-yaml/releases/download/1.24.0/vscode-yaml-1.24.0-298.vsix)

Archives, copied original MIT licenses and provenance are retained under `extension-fixtures/upstream/`. The Prettier browser entry is 4,920,462 bytes. YAML declares an extensionless `./dist/extension-web` entry; inspection resolves the existing `.js` member. Its real nested-worker asset is `dist/languageserver-web.js`. Browser source and worker bytes were not rewritten.

The owned `codeswitchos.demo-language` 0.1.0 fixture also uses a complete archive pin: `44b99c0e4de72867f14ce0af9ae2ee043b04b2ae197435219aefa15b0d5b81f7`. Existing declarative themes, JSON grammars and snippets retain their structural compatibility profile. Dracula Official 2.24.3 remains covered by the native tests.

## Native contract and retained guarantees

`get_extension_runtime` returns the existing `id`, `version`, `hash`, `manifest` and declarative `assets`, plus:

- `profile`: `declarative-v1`, `codeswitch-demo-v1`, `prettier-web-12.4.0`, or `yaml-web-1.24.0`.
- `activationGeneration`: one persisted UUID per enable operation.
- `browserEntry`: canonical package-relative entry or `null`.
- `files`: descriptors containing `path`, `size`, `sha256` and `mimeType`.

The previous `browserSource` payload was removed. `read_extension_asset` accepts `{ id, hash, activationGeneration, path }` and returns a raw Tauri IPC byte response. It does not accept project roots or arbitrary filesystem paths.

Native reads require the currently enabled package, selected hash and exact activation generation. Each read rehashes and inspects the installed immutable archive before returning bytes from that verified snapshot. Disable, reinstall, retained-version selection and uninstall revoke prior generations; re-enabling the same package issues a different generation. Legacy enabled catalogues acquire a generation once without disabling their themes.

The executable member allowance is 8 MiB only for exact pinned archives and `.js`, `.cjs`, `.mjs` or `.wasm` members. Ordinary members retain the 4 MiB limit. Archive size, expanded size, entry count and compression-ratio limits remain 16 MiB, 64 MiB, 4,096 and 200:1. Traversal, duplicate/case-colliding entries, archive symlinks and special files remain rejected. Installation remains disabled by default.

## Native test evidence

Command:

```sh
pnpm rust test -p codeswitch-desktop --lib extensions::tests
```

Result: **8 passed, 0 failed**; native desktop test target compiled. The tests exercised:

- Unchanged released browser entries and YAML's real server-worker asset; descriptor digests and bytes match the inspected archives.
- Prettier's entry larger than 4 MiB; repacking the same package loses its larger-member allowance.
- Complete-archive pinning, unsupported browser/Node/dependency profiles and existing archive path/ratio protections.
- Disabled installation, enable, version selection, rollback and uninstall.
- Old-generation rejection after disable/re-enable, wrong extension/hash/path requests and missing assets.
- Stable migration of legacy enabled catalogues.
- Exact binary bytes and rejection of installed archive tampering during reads and enable.

An initial desktop compile was blocked by a simultaneous storage change's macOS file-mode integer mismatch. Its owner corrected that mismatch before this successful run. No extension test was skipped because of that initial compile failure.

## Frontend lifecycle review and installed gates

Read-only review identified and reported these issues to the integration owner:

- Separate extension-registration and working-copy-binding lifecycle queues could race stop/start and leave superseded packages inactive.
- The custom editor filesystem had no change events, so schema edits could leave language-server caches stale.
- A native read started before a buffer opened could return older disk content after the user edited that buffer.
- Formatting needed a current writability check after the provider's asynchronous result.

The integration owner added a shared lifecycle queue, scoped native/buffer change events, a post-read buffer check, and a final formatter writability check. Follow-up review also found discarded-buffer invalidation and duplicate-watch disposal defects; both are now fixed. The initial iframe bootstrap's script SHA-256 matched its configured CSP hash. The bootstrap subsequently gained acknowledged worker-tree shutdown and its CSP is generated with `scripts/prepare-editor-host.mjs`; the assembled artifact must verify that generated pair. Hash agreement alone does not prove runtime isolation.

Focused filesystem regression command:

```sh
NODE_OPTIONS=--no-experimental-webstorage pnpm --filter @codeswitchos/desktop exec vitest run src/features/ide/editor-filesystem.test.ts --maxWorkers=1
```

Final focused result: **9 passed in 20.48 seconds**. These exercise late reads after same-project working-copy switching (including switching away and back to the original copy), buffer edits during pending disk reads, scoped native and buffer notifications, ignored old watcher responses, discarded-buffer invalidation, duplicate-watch disposal, cached schema invalidation after a native rescan with only a directory watch, refused extension writes, misbound native replies, and UTF-8 size limits. These tests keep the production URI and event implementation while substituting the global workbench registration layer. Installed extension activation remains a separate gate.

The rescan finding is resolved by current-binding read-path tracking and covered by the directory-watch regression. Acknowledged shutdown must also prevent queued messages from creating another nested worker; the shutdown-bootstrap owner is implementing and testing that separately. Both behaviors still require follow-up verification in the assembled host.

### Assembled API review follow-up

Inspection of the pinned 37.1.0 registration implementation found two lifecycle defects. `registerExtension` starts contribution processing on a microtask, so asynchronous native reads now finish before registration; all verified virtual files are then registered synchronously before yielding. Each `registerFileUrl` disposable is retained and released with its extension, including partial registration and failure paths. A superseded activation is rejected after `whenReady` as well as after asset reads.

Parent shutdown controls now compare the trusted iframe's protocol, host and exact path with the app URL. Receipt checks use `window.origin`, exact frame identity and request nonce. For an opaque `null` origin, only the outbound target is normalized to `*`; incoming checks remain strict. The generated iframe's matching behavior is owned and verified separately. Actual WKWebView origin behavior remains an installed-app gate.

Rename intents now retain the original model URI, workspace, binding generation, service generation and model version. Navigation clears them, and submitting after buffer, ownership or generation changes is rejected. This also covers switching away and back before React rerenders.

```sh
NODE_OPTIONS=--no-experimental-webstorage pnpm --filter @codeswitchos/desktop exec vitest run src/features/extensions/runtime.test.ts src/features/extensions/formatting.test.ts src/features/extensions/worker-boundary.test.ts src/features/ide/MonacoEditor.test.tsx --maxWorkers=1
```

Result: **26 passed across 4 files in 17.01 seconds**. Tests exercise registration ordering, virtual-file cleanup, partial failures, superseded activation, formatter fencing, origin validation, rejected shutdown receipts, timeout behavior, and actual rename form/navigation behavior with a mocked editor service. These are component tests, not evidence of installed provider or extension compatibility. The integration owner also identified the need for explicit `blob:` in the main renderer's `connect-src`, because registered declarative assets use `fetch(blobUrl)`.

### YAML current-workspace schema adapter

The unchanged YAML 1.24.0 browser entry routes custom URI schemes through its public schema-contributor API. Its released implementation confirms that `extensions.getExtension('redhat.vscode-yaml').activate()` returns an object with `registerContributor(scheme, requestSchema, requestSchemaContent, optionalLabel)`. CodeSwitchOS supplies a small first-party `yaml-schema-adapter.cjs`, registered as `codeswitchos.yaml-workspace-schemas` with YAML as an extension dependency. It does not patch the released extension or server.

The adapter's schema selector returns no additional associations; its content callback serves the existing absolute `codeswitchos://project` associations through `workspace.fs`. It requires exactly one current workspace folder, verifies the decoded path prefix, rejects traversal, network and ambiguous URIs, and permits JSON-schema fragments only as in-file references. Reads are bounded to 1 MiB and strict UTF-8. Workspace event generation, current folder URI and activation lifetime are checked again after asynchronous reads, including switching away and back.

```sh
NODE_OPTIONS=--no-experimental-webstorage pnpm --filter @codeswitchos/desktop exec vitest run src/features/extensions/yaml-schema-adapter.test.ts --maxWorkers=1
```

Result: **19 passed in 0.739 seconds**, executing the actual CJS source in a VM with the public VS Code API supplied by the test. Cases cover local schema/sibling references, eleven rejected URI forms, stale reads after copy changes and deactivation, size and UTF-8 failures, multiple roots and duplicate registration. The browser-verification owner also observed the unchanged YAML worker using this adapter for an absolute schema and sibling `$ref`, then clearing the diagnostic after a schema update. That headless browser result is distinct from the still-required installed WKWebView qualification.

Before marking the extensions qualified, verify in the signed installed app:

1. The real browser host and YAML nested worker load under the packaged asset origins/CSP.
2. Extension frames/workers have no direct native command authority; project reads remain bound to the selected working copy.
3. Prettier formats TypeScript, JSON and YAML with configured settings and rejects invalid input without losing a draft.
4. YAML supplies actual schema diagnostics, completion and hover; local schema changes update results. Automatic schema downloads and telemetry stay disabled.
5. A late format cannot overwrite newer content, another copy or a newly read-only editor.
6. Disable, rollback, uninstall and copy switching stop the full host/worker tree and remove stale contributions.
7. Existing themes/snippets/grammars and native JS/TS/Rust language providers remain usable.

## Recovery UI evidence

The new restored-artifact browser is wired through the original native inspection request. Native chooses and authenticates the generation. Renderer requests contain only `sessionId`, `requestId`, root kind, relative path and optional directory cursor. Displayed original paths are never submitted as filesystem authority.

The UI summarizes v3 coverage for `workspaces`, `peer-integrations` and `learning-evaluations`, exposes associated results and all unassociated files, pages directories and provides read-only previews. Symbolic links are not followed. Text previews are capped at 32 KiB and checked against their UTF-8 byte count. Session/request/generation/path mismatches, malformed inspection records and duplicate directory pages are rejected. Pending reads keep mutation controls busy, including when navigation makes their eventual result stale.

Command:

```sh
NODE_OPTIONS=--no-experimental-webstorage pnpm --filter @codeswitchos/desktop exec vitest run \
  src/OfflineRecovery.test.tsx src/RestoredArtifacts.test.tsx src/OfflineBackup.test.tsx --maxWorkers=2
```

Result: **24 passed across 3 files**. This covers the existing offline backup flow plus restored-file browsing, pagination, stale previews, malformed status, preview limits and backward-compatible coverage display. TypeScript subsequently identified two test-only callback return types; explicit `Promise<OfflineRecoveryStatus>` annotations resolved those declarations. The assembled type check remains the integration owner's gate.

Native directory/file command wiring, secure dialogs, actual restore activation/reopening and inspection after original source paths disappear require their separate native/installed acceptance. These frontend tests do not claim those journeys passed.
