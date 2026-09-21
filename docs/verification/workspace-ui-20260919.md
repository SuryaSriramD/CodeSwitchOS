# Workspace UI verification — 19 September 2026

Scope: the [workspace UI pass](../workspace-ui.md), including Projects, Changes, shared navigation and styles, Connections, native Context/Workspace hierarchy, and conversation/onboarding presentation. Provider execution and qualification are unchanged.

## Frontend checks

- Initial broad run: **295 passed, 3 failed, 1 test-worker startup error** across 18 completed files. Recovery did not start. Failures identified the replaced preview/Skills labels and an inaccessible tool-search name that included its result count.
- Corrections restored the explicit browser no-inference notice, changed the Skills assertion to check the actual saved registry, and gave tool search a stable accessible name.
- A focused run on bundled Node **24.19.0** passed the two WorkspaceTools cases, including provider search, focus restoration, scroll reset, and unsent-draft preservation.
- App, Skills and Recovery: **33 passed, 1 failed** across three files. This found a real regression in the new general page-focus effect: it overrode the exact native Context destination's heading focus. Skills and all ten Recovery cases passed.
- The focus effect now respects focus deliberately set by a destination screen. The final App and WorkspaceTools rerun passed **24/24**, including the original native-context focus regression.
- Combined coverage is **308 distinct targeted frontend cases across overlapping component and correction runs**. This is not a single clean full-suite run on the final snapshot. Larger reruns encountered worker-bootstrap timeouts; one thread-pool attempt was stopped after the same startup problem persisted. These infrastructure failures are not counted as passes.
- The successful correction runs used one reusable worker (`--maxWorkers=1 --no-isolate`) on bundled Node 24, with a temporary Node compilation cache. No dependency files or test assertions were disabled to work around startup. The focused source correction preserved the existing native Context focus assertion.
- Static whitespace checks passed for all 17 changed frontend source/style/test files. The temporary visual fixture was removed from the application directory.

The two final successful command forms were:

```sh
# Bundled Node 24; run from apps/desktop.
node node_modules/vitest/vitest.mjs run src/WorkspaceTools.test.tsx --maxWorkers=1
node node_modules/vitest/vitest.mjs run src/App.test.tsx src/WorkspaceTools.test.tsx --maxWorkers=1 --no-isolate
```

Skills and Recovery were verified in the intervening App/Skills/Recovery run described above. Default project test configuration remains unchanged.

## Visual and interaction checks

Browser inspection covered the conversation, tools directory, Projects, Changes, Connections, Skills, Context, Plan review and Recovery. Checked the normal preview and desktop-width layouts, including the native minimum **900 × 640** viewport for populated Projects/Changes.

A visibly labeled synthetic fixture supplied three projects and staged/working changes, a multiline text patch and a binary-file explanation. Verified inline project creation presentation, selected-file highlighting, file filters, patch coloring and the code viewer at narrow widths. Its API stubs stayed in browser memory and made no native calls. Both temporary fixture files and the temporary browser tab were removed.

Verified provider-search aliases, clear-search focus restoration, destination scroll reset, consistent Changes navigation and the absence of phantom empty worker slots. Browser console inspection returned no warnings or errors. The ordinary preview remains available; viewport overrides were reset.

## Build and installed artifact

`CARGO_TARGET_DIR=/tmp/codeswitchos-target CARGO_BUILD_JOBS=1 pnpm desktop build --debug` passed on the final source, including TypeScript, Vite and the ARM64 native bundle. Vite reported its nonblocking large-chunk warning (main JavaScript: 1,027.10 kB before gzip). No notarization was attempted.

The generated app and installed copy passed `codesign --verify --deep --strict`. Both use identifier `dev.codeswitchos.desktop` and the existing Apple Development certificate, Team ID `7D2Z6K22QN`.

- Installed: `/Users/suryasriramduvvuri/Applications/CodeSwitchOS.app`
- Generated: `/tmp/codeswitchos-target/debug/bundle/macos/CodeSwitchOS.app`
- Previous installed bundle retained temporarily: `/tmp/codeswitchos-ui-review/previous-CodeSwitchOS.app`

The Applications copy was not running during replacement. The already-running `/private/tmp` process was left open; the user must quit it and open the installed copy to see the update. No app-data directories were replaced.

## Limits

These checks do not demonstrate a live Claude Code/Codex coding turn, provider authentication, Keychain acceptance, native execution qualification or a native GUI acceptance journey. The runtime still has the previously documented fixed-team assumptions. This increment improves presentation and navigation without claiming those runtime features are complete.
