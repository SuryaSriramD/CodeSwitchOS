# Effort slider reference correction — 27 September 2026

## Scope

Apply the user's 6:42 PM screenshot to the existing composer: compact effort card, centered purple effort label, clickable model below, lightning icon, reset action, gradient track and white thumb. Preserve the app's light appearance. Model selection opens a secondary catalogue and returns to the effort card. No voice or attachment features are implied.

The native range control uses integer steps mapped to runtime-supported effort identifiers. An advertised default maps to its real position. If no default is advertised, an explicit Provider default position preserves unknown state. Models without supported levels do not get an invented slider. Unsupported saved effort remains unavailable until reset or model selection. Reset stores null effort while retaining the model. Existing running/uncertain locks and exact retained requests remain authoritative.

## Verification

- **60 targeted tests passed on the final source:** ModelPicker 15, DirectConversation 32, AppDirectChat/AppWorkbench 13. [Final combined test log](effort-slider-ui-20260927/final-tests.log).
- **TypeScript passed.** [Log](effort-slider-ui-20260927/typecheck.log).
- **Chromium and WebKit passed:** each has ten visual scenarios and two interaction journeys, zero page/console errors. Five states (default effort, explicit Ultra, model catalogue, discovery failure and Claude profile) at 1400 × 900 and 900 × 640. The real app uses isolated synthetic native IPC for these checks. [Chromium report](effort-slider-ui-20260927/chromium/report.json), [WebKit report](effort-slider-ui-20260927/webkit/report.json).
- Browser journeys verify pointer selection retains keyboard focus, Reset followed by Escape closes the card and restores trigger focus, Home/End/arrows and pointer endpoints, model-subview navigation, exact retained settings in synthetic sends, reset to null effort without changing model, Claude-specific limits, provider lock, Stop/running controls and popup geometry in narrow Split.
- Screenshot review confirms the reference-style compact card, gradient track and white thumb without clipping at the minimum window. [WebKit Ultra preview](effort-slider-ui-20260927/webkit/model-effort-900.png).

## Native focus refinement

The first installed check found macOS pointer activation could leave focus on the document after Reset disabled itself, or after clicking the range. The final source explicitly focuses the range after a click and listens for Escape while the popover is open. A dedicated regression and both browser journeys cover this case.

## Installed acceptance

Installed final signed build at `/Users/suryasriramduvvuri/Applications/CodeSwitchOS.app`; strict signature verification passed. Previous bundle is preserved in the versioned release directory.

Observed in the actual Tauri app:

- CodeAgentTool project and explicit GPT-6-Astra / Ultra preference restored on reopening.
- Compact light effort card with gradient and white thumb rendered in Split view.
- Reset changed Ultra to the runtime default Low, retained Astra, and disabled itself.
- Escape immediately after Reset closed the card; the focused slider remained usable after reopening.
- Clicking the slider followed by End selected Ultra, verifying the native focus correction.
- The model link opened the real Codex catalogue; Back returned to the effort card without changing settings.
- Left the card open with the original Astra / Ultra choice. No prompt was sent and no project file changed.

Source digest: `3875b5fd1427aad5cfe7c05732772ae2adb5c43ea5c81aa1a6781244315f135d`.
Versioned release: `/Users/suryasriramduvvuri/Library/Caches/CodeSwitchOS/releases/0.1.0-effort-slider-20260927-3875b5fd1427/CodeSwitchOS.app`.
[Installed artifact and check scopes](effort-slider-ui-20260927/installed-artifact.json).

No new live provider coding run or VoiceOver speech claim is made for this visual change. These launches displayed the startup state and completed normally; the earlier slow-startup observation remains a separate performance follow-up.
