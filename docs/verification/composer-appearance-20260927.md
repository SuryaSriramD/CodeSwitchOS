# Composer and appearance — 27–28 September 2026

## Request and implementation

Refine the composer bottom and lower-right model controls using the supplied 10:09 PM reference and add dark appearance.

- Compact options on the left; model, supported effort and Send/Stop aligned on the right.
- Attached footer with project on the left and working copy on the right, including the no-project screen.
- Persistent Light, Dark and System setting under the application menu → Settings → Appearance. System responds to OS changes.
- Shared semantic colors across shell, conversations, menus, Git, Skills, connections and workspace tools; native window appearance follows the selection.
- Default editor and terminal themes are wired to follow the app without replacing their live instances; browser continuity checks pass. Explicit extension themes remain selected. The Monaco theme service resolves registered internal IDs and preserves theme settings through workspace configuration updates. Native Dark editor rendering is accepted after the packaged-asset correction described below; the native Light-editor transition was not rechecked.

## Verification

Focused tests: 95 passed (54 conversation/model, 15 appearance/native-window/shell and 26 editor/terminal/extension). TypeScript and the signed build passed.

[Browser evidence](composer-appearance-20260927/BROWSER_VERIFICATION.md): Chromium and WebKit each passed 42 light/dark scene cases and two persistence/draft/editor-continuity journeys at 1400 × 900 and 900 × 640, with zero page errors. These use isolated fixtures and do not establish live-provider acceptance.

The first signed candidate was installed with the previous bundle retained. Native inspection confirmed the attached footer, real model/effort control, System appearance and Dark setting. A subsequent Dark-to-Light check exposed stale colors on animated controls in WKWebView. The palette now commits synchronously with transitions temporarily suppressed, avoiding animation-frame dependencies. [The regression](composer-appearance-20260927/transitions-r2/VERIFICATION.md) failed before the fix and passes in both engines afterward: 22 palette changes, immediate/event/microtask/frame/settled checks, correct contrast/shadows and preserved drafts.

The correction was delivered in the installed `c26aaabf1ff1` corner bundle, with strict signature verification and rollback preserved. Native System-Dark → Light → Dark checks passed with readable labels and coordinated backgrounds, borders and shadows. The footer remained aligned, and the dark Ultra popup opened and dismissed with Escape while retaining Codex/GPT-6-Astra/Ultra. The default editor still stayed white: Extensions showed **Follow appearance** and a `dark_modern.json` load failure. The Mac locked before that candidate’s final quit/reopen check; the final corrected bundle below subsequently passed reopening. No provider prompt or project-file mutation was used. [Intermediate installed results](workspace-corners-20260928/native-checks-c26.json).

## Historical appearance candidate

- Source SHA-256: `38aff004e8abed53c6627fa1d8f4c61f39334149c1b31859b1fbee19d7b0caeb`.
- Signed candidate, superseded by the installed corner bundle: `/Users/suryasriramduvvuri/Library/Caches/CodeSwitchOS/releases/0.1.0-appearance-20260928-38aff004e8ab/CodeSwitchOS.app`.
- Historical installation staging: `/Users/suryasriramduvvuri/Applications/CodeSwitchOS.appearance-staged.app`.
- [Source, bundle and signature evidence](composer-appearance-20260927/signed-artifact-r2.json); [checks](composer-appearance-20260927/checks.json).
- Development signature only; notarization is not claimed.

## Final installed editor and reopen acceptance

The packaged editor failure is caused by small theme include resources embedded as data URLs that the packaged Content Security Policy blocks. A narrow Vite no-inline rule for editor resources and a build-output checker are implemented in source `24f11cfe80d0b11a598defacd1d34745a7767673e106914588cba1e10aaf97f5`. TypeScript, the complete production/native build, the 10-theme-asset checker, development signing and strict signature verification passed. The follow-up is installed at `/Users/suryasriramduvvuri/Applications/CodeSwitchOS.app` after a normal quit, with the previous c26 bundle preserved as `previous-installed.app` in the matching release directory; its release artifact is `0.1.0-rounded-workspace-20260928-24f11cfe80d0/CodeSwitchOS.app` in the app's release cache. [Follow-up packaging record](workspace-corners-20260928.md).

The production WebKit probe reproduced the previous failure and passed with the corrected assets under the identical Tauri Content Security Policy: six Modern theme/include files returned 200 with zero CSP violations. This verifies asset retrieval, not installed editor rendering. [Before](workspace-corners-20260928/editor-assets-r2/before.json), [after](workspace-corners-20260928/editor-assets-r2/after.json), and [checks/signing scope](workspace-corners-20260928/editor-assets-r2/checks.json).

Final native reopening restored Dark, CodeAgentTool, sidebar width 272, and Codex/GPT-6-Astra/Ultra. CUA confirmed the rounded right corners and aligned footer. README.md was opened read-only; accessibility inspection exposed its saved contents and capture showed a dark canvas. The user directly confirmed “Text is visible on dark background” because background capture missed the rendered text. The unchanged README was closed, Chat restored, and Dark left selected. No provider prompt or file edit occurred. [Final installed checks](workspace-corners-20260928/editor-assets-r2/installed-checks.json) and [installed artifact attestation](workspace-corners-20260928/editor-assets-r2/installed-artifact.json) record the unchanged source and passing strict signature.

The requested UI delivery is complete. Native Dark editor rendering is accepted through inspection and user confirmation; the native Light-editor transition was not rechecked. These UI checks do not complete full editor, live-provider, VoiceOver, recovery or public-release qualification.
