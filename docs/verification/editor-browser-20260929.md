# Embedded editor browser qualification — 2026-09-29

The final serialized Chromium and Playwright WebKit runs passed all nine existing functional phases. They exercised the actual pinned Prettier 12.4.0 and Red Hat YAML 1.24.0 browser packages under the application's main CSP and unchanged generated worker-frame CSP. No extension implementation, assertion, or timeout was changed.

This is headless browser evidence over HTTP with read-only fixture IPC. It does not qualify the installed Tauri/Wry application, native VSIX admission/revocation, Keychain, provider accounts, or the full installed enable/disable/uninstall/copy-switching lifecycle.

## Results and retained failures

| Run | Result | Recorded scope |
| --- | --- | --- |
| [Initial Chromium](editor-browser-20260929/initial-chromium/report.json) | Passed | Original harness, all nine phases |
| [Initial WebKit](editor-browser-20260929/initial-webkit/report.json) | Passed | Original harness, all nine phases |
| [Concurrent Chromium](editor-browser-20260929/concurrent-chromium/report.json) | Failed | Startup activation reached the unchanged 20-second deadline; formatting subsequently had no active provider |
| [Concurrent WebKit](editor-browser-20260929/concurrent-webkit/report.json) | Failed | All functional phases passed, but an early `WebKitBlobResource error 1` request correctly failed overall acceptance |
| [Missing dependency](editor-browser-20260929/missing-module/report.json) | Expected failure | Actual module-resolution error and stack retained; no browser started |
| [Final missing dependency](editor-browser-20260929/missing-module-final/report.json) | Expected failure | Explicit `status: failed`, `passed: false`, thrown stack, and unchanged source receipts verified |
| [Final serialized Chromium](editor-browser-20260929/serial-chromium/report.json) | Passed | All nine phases; unchanged source; zero page exceptions/unexpected request failures |
| [Final serialized WebKit](editor-browser-20260929/serial-webkit/report.json) | Passed | All nine phases; unchanged source; zero page exceptions/unexpected request failures |

The concurrent failures overlapped native compilation and frontend testing. The coordinator also reported low internal-disk headroom, then suspended concurrent heavy work and cleared reproducible caches before the final serialized runs. This sequence supports resource contention as a possible contributor; it does not establish the cause of either failure. The failed reports have not been replaced or classified as passes. Reliability under concurrent build pressure remains unqualified.

Each run directory retains its complete report, console log, and available screenshot. Receipt-bearing runs also retain the original before/after source snapshots. Extracted VSIX copies and Vite caches were removed only after the corresponding processes had exited; all evidence remains.

## Exact final inputs

Both final runs used Node **24.19.0**, Playwright Core **1.63.0**, and macOS ARM64. Chromium was **153.0.8010.12**, using the explicit cached `chromium_headless_shell-1243` executable. WebKit reported **26.6**, using the explicit cached `webkit-2359/pw_run.sh` launcher. Full executable/module paths are recorded in each report.

The final source snapshots identify Git commit `4235f19d8d9015b6f2ffb8fb4e37822e302b89f5` plus the modified browser harness. That modification adds evidence recording and exact executable selection; application extension sources are unchanged. Both engines captured source SHA-256 `cfebfe77e4ae616a416813f171b916a94f2dd49616afbea1eda32b6a500ca6bf` and provenance SHA-256 `b414b8cee5b2cacdbf0b71de71d3d432f8ab1ed58643413cafc35566735454b3` before and after execution. This records the actual tested checkout, rather than claiming a later merged or installed candidate was tested.

| Input | SHA-256 |
| --- | --- |
| Prettier 12.4.0 VSIX, 3,643,663 bytes | `fb730ea4306d09cdc0a3aaa9e9baae28058cc97a4fbfce8b056b377a0639a9fe` |
| YAML 1.24.0 VSIX, 1,052,814 bytes | `0668758312a7fa6beda259ca5a6849d90c5d519df6415edbe246c135e06d7168` |
| Generated worker-frame body | `8918430aad90db61851b3c5b68e82f1e662d833b2085d7ce242351fdf133eb31` |

The unchanged assertions require invalid JSON diagnostics, exact Prettier output `const answer = { value: 1 };` plus a newline, YAML activation and integer-type diagnostics through a local schema/sibling reference, clearing those diagnostics after the schema changes to string, and acknowledged extension-worker stop/restart. The fixture continues to reject unexpected request failures and page exceptions.

Known diagnostics remain visible: Chromium's development Vite HMR connection is blocked by local-network/CSP rules, and Chromium warns about the trusted frame's sandbox combination. WebKit emits two stylesheet-CSP diagnostics during screenshot capture. These are retained as console diagnostics under the existing policy; neither CSP nor failure exclusions were relaxed. The initial WebKit BlobResource failure remains an unexpected request failure.

## Harness and reproduction

The harness now records schema-2 source snapshots and requires their contents/provenance to remain unchanged. It records exact Node, Playwright and browser versions, explicitly launches the recorded browser executable, and records archive hashes/byte sizes. Setup, scenario, source-capture and cleanup errors affect the final status; actual thrown errors and failing phase stacks are retained. Missing dependencies produce a failed JSON report rather than terminating before evidence exists.

Install the repository's frozen dependencies, then use an existing matching Playwright installation and cached browser. Run engines serially with sufficient disk headroom and without competing builds:

```sh
PLAYWRIGHT_MODULE_PATH=/absolute/path/to/playwright-core \
PLAYWRIGHT_BROWSER=chromium \
PLAYWRIGHT_EXECUTABLE_PATH=/absolute/path/to/chrome-headless-shell \
/absolute/path/to/node24 scripts/editor-browser-smoke.cjs

PLAYWRIGHT_MODULE_PATH=/absolute/path/to/playwright-core \
PLAYWRIGHT_BROWSER=webkit \
PLAYWRIGHT_EXECUTABLE_PATH=/absolute/path/to/webkit/pw_run.sh \
/absolute/path/to/node24 scripts/editor-browser-smoke.cjs
```

The script prints its temporary evidence directory and exits nonzero for failed scenarios or missing/drifting provenance. Source and identity digests bind the evidence to those inputs; no installed-app acceptance or signature is inferred. No browser packages were downloaded during this qualification. Repository dependencies were installed offline from the locked local package store.
