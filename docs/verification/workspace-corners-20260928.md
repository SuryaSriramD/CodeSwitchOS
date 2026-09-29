# Rounded workspace frame — 28 September 2026

## Change

The workspace previously rounded only its upper-left edge and ran flush to the right/bottom window edges. The shared shell now uses a 14px outer radius and 6px right/bottom inset. Chat, Code/Split and docked tool panels keep straight interior seams and round whichever pane is on the outside. Responsive drawers and backdrops follow the same frame. Resize handles retain their full hit area; no owner/state or native service changes were made.

The final installed bundle includes the atomic appearance-switch correction and the packaged editor-theme asset repair. The requested UI scope is delivered; exact native acceptance and its limits are recorded below.

## Verification

Focused WebKit fixture verification: 28 screen cases, Light/Dark at 1400 × 900 and 900 × 640, zero page errors. Chat/sidebar variants, Settings, Git, Split, menus/picker, sidebar/tool keyboard resizing and hit targets passed. Browser evidence uses synthetic native responses and is separate from installed verification.

The `c26aaabf1ff1` bundle passed strict development-signature verification and was installed at `/Users/suryasriramduvvuri/Applications/CodeSwitchOS.app`, with the previous bundle retained for rollback. Native chat and Settings checks confirmed the outer right corners and inset. System-Dark → Light → Dark updated labels, backgrounds, borders and shadows together. The aligned composer footer and dark Ultra popup also passed; Escape preserved the selected Codex/GPT-6-Astra/Ultra settings. No provider prompt was submitted.

The read-only editor check found a separate defect: the default editor stayed white despite **Follow appearance**, and Extensions reported failure loading `dark_modern.json`. The Mac locked before that candidate’s final quit/reopen. This was an intermediate checkpoint; the corrected follow-up below passed reopening with Dark retained. [Exact native results](workspace-corners-20260928/native-checks-c26.json).

## Historical corner bundle — c26

- Historical source SHA-256: `c26aaabf1ff11201b4e4b21f37bbd6e34afa059c0045c75588c1f8a291dad7ce`.
- Signed release artifact: `/Users/suryasriramduvvuri/Library/Caches/CodeSwitchOS/releases/0.1.0-rounded-workspace-20260928-c26aaabf1ff1/CodeSwitchOS.app`.
- This candidate was installed at `/Users/suryasriramduvvuri/Applications/CodeSwitchOS.app` and has since been replaced by the final follow-up below. Its earlier staging and rollback evidence is preserved.
- [Browser screenshots and report](workspace-corners-20260928/VERIFICATION.md), [build-input comparison](workspace-corners-20260928/build-inputs-validation.json), and [signed artifact](workspace-corners-20260928/signed-artifact.json).
- The only source change during packaging was the browser test's geometry assertion to account for the verified right inset. Application build inputs remained unchanged. The comparison records both complete source hashes.

## Final installed editor asset follow-up — 24f

The corner bundle superseded the earlier appearance candidate. Native inspection identified the editor issue: Vite embedded small theme include resources as data URLs, which the packaged Content Security Policy blocks. A narrow no-inline rule for editor resources and a build-output checker are implemented. Follow-up source SHA-256: `24f11cfe80d0b11a598defacd1d34745a7767673e106914588cba1e10aaf97f5`; compared with the corner bundle, changes are limited to desktop `package.json`, `vite.config.ts`, and the checker.

The follow-up passed TypeScript, the complete production/native build, the 10-theme-asset build checker, development signing and strict signature verification. It was installed after a normal quit, preserving the previous c26 bundle for rollback. A production WebKit probe using the unchanged Tauri Content Security Policy reproduced the old data-URL failure, then successfully fetched both Modern theme include chains from the corrected build: all six files returned 200 with zero CSP violations. This proves packaged asset retrieval; the native rendering result is recorded separately below.

- Signed follow-up release: `/Users/suryasriramduvvuri/Library/Caches/CodeSwitchOS/releases/0.1.0-rounded-workspace-20260928-24f11cfe80d0/CodeSwitchOS.app`.
- Installed app: `/Users/suryasriramduvvuri/Applications/CodeSwitchOS.app`. The previous c26 bundle is preserved as `previous-installed.app` in the matching `24f11cfe80d0` release directory. `CodeSwitchOS.corners-staged.app` was the installation staging path.
- [Checks](workspace-corners-20260928/editor-assets-r2/checks.json), [signed artifact](workspace-corners-20260928/editor-assets-r2/signed-artifact.json), [before-fix probe](workspace-corners-20260928/editor-assets-r2/before.json), [fixed probe](workspace-corners-20260928/editor-assets-r2/after.json), and [probe source](workspace-corners-20260928/editor-assets-r2/probe.cjs).

Final native startup restored Dark, CodeAgentTool, sidebar width 272, and Codex/GPT-6-Astra/Ultra. CUA confirmed the rounded right corners and aligned composer footer after reopening. The default editor opened README.md read-only: accessibility inspection exposed the saved contents, the capture showed a dark canvas, and the user directly confirmed “Text is visible on dark background” when background capture missed the text. README.md was closed unchanged, Chat restored, and Dark left selected. No provider prompt or project-file edit occurred. [Final installed checks](workspace-corners-20260928/editor-assets-r2/installed-checks.json) and [installed artifact attestation](workspace-corners-20260928/editor-assets-r2/installed-artifact.json) record the unchanged source and passing strict signature.

The requested corner/composer/appearance UI delivery is complete. Native Dark editor rendering is accepted through the combined inspection and user confirmation; the native Light-editor transition was not rechecked. Broader provider, full editor, accessibility, recovery and public-release qualification remain separate.
