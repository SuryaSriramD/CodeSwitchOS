# Embedded editor browser qualification — 2026-09-26

## Scope

These checks exercise the current embedded Monaco/VS Code service stack in an isolated headless browser, with the application's main CSP and generated worker iframe CSP. They do **not** qualify the installed Tauri/Wry application, its custom protocol origin, Keychain, native asset admission, or provider accounts.

The fixture uses the actual unmodified pinned VSIX archives documented in [upstream fixtures](../../extension-fixtures/upstream/README.md). A read-only browser IPC fixture supplies those bytes to the production `registerRuntimePackage` path, including its asset-size and SHA-256 verification. No package source is patched. All project documents are in-memory fixtures outside the native project catalogue.

## Results

**Final portable runs: Chromium and Playwright WebKit both passed all nine functional phases and exited zero.** These are browser-engine checks over HTTP, not installed Wry checks. The final runs use unchanged generated iframe bytes with matching CSP and the latest source, including the parent-realm sender and non-inlined first-party adapter asset.

| Check | Result |
| --- | --- |
| Application/demo shell and service initialization | Passed in Chromium |
| JSON worker activation | Reports `Value expected` for invalid JSON |
| Prettier 12.4.0 browser entry | Formats `const answer={value:1}` into `const answer = { value: 1 };` plus newline |
| YAML 1.24.0 browser entry and nested language-server worker | Activated successfully |
| Absolute local schema URI and sibling `./number.json` reference | Reports `Incorrect type. Expected "integer".` |
| Sibling schema changes from integer to string | Filesystem event triggers reread and clears the diagnostic |
| Copy-scoped reads | Both schema files read only through `codeswitchos://project/browser-smoke/…` |
| Extension worker stop/restart | Shutdown acknowledged; replacement worker starts |
| Unmodified generated iframe/CSP | Entire scenario passed in portable Chromium and WebKit runs |
| Boundary deterministic tests | 17/17 passed, including real transferred MessageChannels and opaque-origin addressing |

Both final runs have no page exceptions or unexpected request failures. WebKit records one intentionally cancelled Vite worker-environment fetch during early host shutdown separately; every subsequent activation and shutdown assertion still passes. Development-only Vite HMR websocket connections report local-network/CSP errors in Chromium. Chromium also warns about the trusted iframe's `allow-scripts allow-same-origin` combination. WebKit reports two iframe stylesheet-CSP warnings at screenshot-capture time, including with `caret: initial`; these diagnostics are retained in the evidence and CSP was not weakened. The generated iframe contains no stylesheet, and the functional checks completed before capture. The extension entry code runs in workers. None of this is represented as installed-app qualification.

## Defects found and corrected

1. The upstream tokenization worker label is `TextMateWorker`. A lowercase comparison sent it the generic editor worker and produced `Missing method $init`.
2. Healthy JSON activation uses 270 RPC frames in one rolling second, exceeding the earlier 256-frame control budget. RPC now has its own 1,024-frame/second limit. Ordinary controls retain 256/second and 512 KiB/frame. RPC retains 8 MiB/frame and 32 MiB/second aggregate across both directions; exceeding any bound stops the host.
3. Adding an absent `jsonValidation` contribution as `undefined` produced a manifest warning. The absent property is now omitted.
4. YAML routes an absolute custom-scheme schema URI through its public schema-contributor API. Its unchanged release did not automatically use the filesystem provider for that URI. A first-party worker adapter now registers `codeswitchos` through YAML's public API and performs bounded copy-scoped reads. Relative-path substitutions were rejected after a trial dropped the working-copy prefix; no URI-scope weakening was made.
5. The WebKit browser initially rejected early shutdown messages because they arrived with the wrong sender identity. Calling the native sender from the parent realm (`Reflect.apply(window.postMessage, target, …)`) fixes the source identity while preserving exact incoming source/origin/nonce checks. The failing sequence was reproduced with unchanged source and passed after the targeted fix.
6. Opaque origins serialize as `null`, which cannot be used as a `postMessage` target origin. Outbound messages use `*` only for that case; incoming messages still require the exact parent source, serialized origin and, for shutdown receipts, nonce. Real Wry origin behavior remains an installed check.

Counter-only instrumentation in a temporary iframe response measured a peak of **495 RPC frames and 400,748 bytes in a rolling second** across the complete package/schema journey. The production limits were unchanged during this measurement. The final portable Chromium rerun uses the unmodified generated iframe, without counter instrumentation.

## Reproduction

Install repository dependencies normally, then use an existing Playwright installation and a matching cached browser. No manifest dependency or browser download is added by this script.

```sh
PLAYWRIGHT_MODULE_PATH=/absolute/path/to/playwright \
PLAYWRIGHT_EXECUTABLE_PATH=/absolute/path/to/chromium-or-headless-shell \
node scripts/editor-browser-smoke.cjs
```

For Playwright WebKit, set `PLAYWRIGHT_BROWSER=webkit` and point `PLAYWRIGHT_EXECUTABLE_PATH` to its cached `pw_run.sh`. If Playwright's default browser revision is installed, omit the executable override. `PYTHON_PATH` optionally selects Python 3 for archive extraction.

The script owns a temporary Vite server, dependency cache and browser profile. It verifies both archive hashes, extracts into its temporary evidence directory, reports each scenario, writes `report.json`/`editor.png`, shuts down its browser/server and exits nonzero if acceptance fails. The installed application and user browser profiles are never opened.

Retained measured evidence: [RPC counters](editor-browser-20260926.json). Final engine evidence: [Chromium](editor-browser-chromium-20260926.json), [WebKit](editor-browser-webkit-20260926.json). [Eleven key source digests](editor-browser-sources-20260926.json) were identical before and after both final runs. The generated iframe body SHA-256 was `8918430aad90db61851b3c5b68e82f1e662d833b2085d7ce242351fdf133eb31`, matching the body served in both runs. Temporary raw development logs were under `/tmp/codeswitch-editor-smoke-20260926/`.

## Remaining installed gate

Run the assembled signed app in WKWebView after the Mac is unlocked: native VSIX activation/disable/re-enable, real custom-protocol asset loading and origin checks, worker-tree shutdown acknowledgment, copy switching and the same formatter/schema journey. Browser fixtures do not replace that gate.
