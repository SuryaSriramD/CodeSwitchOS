# Codex-style model picker — 27 September 2026

## Scope

Replace the separate provider/model/effort selects with one compact model-and-effort trigger matching the supplied Codex reference. The popup exposes runtime-provided model labels and descriptions, exact selection, supported effort levels, provider selection for new chats and discovery status/refresh. Existing conversations retain reviewed cross-provider continuation. No new model catalogue, authentication path or provider execution capability is introduced.

Selections still use the retained chat owner: next-turn settings, per-provider preferences, pending request identity, unsupported-selection rejection and disabled controls during running/uncertain work remain authoritative. Picker dismissal and layout changes do not recreate the owner or clear a draft.

## Verified implementation

- **56 tests passed:** 11 picker cases and 45 DirectConversation/AppDirectChat/AppWorkbench cases. Covers default/supported settings, effort reset, provider switching/continuation, frozen controls, retained requests, missing models, scoped discovery errors and keyboard dismissal. [Picker log](model-picker-ui-20260927/picker-tests.log), [conversation log](model-picker-ui-20260927/conversation-tests.log).
- **TypeScript passed.** [Log](model-picker-ui-20260927/typecheck.log).
- **Eight browser scenarios and two interaction journeys passed, zero page errors.** Real application rendering with synthetic native IPC; no live provider claim. Viewports 1400 × 900 and 900 × 640, plus a narrow Split chat column. Popup uses a viewport-clamped portal with scrolling. Selection reaches synthetic retained sends exactly; unavailable discovery permits the explicit default, running controls lock and Stop remains accessible. [Report](model-picker-ui-20260927/browser-fixtures.json).
- Accessibility: named radio groups, selected-state announcements, selected-setting description, arrow/Home/End selection, Escape focus return, outside dismissal and focus leaving the nonmodal popup. Native VoiceOver speech was not exercised.

## Visual evidence

[Default picker, wide](model-picker-ui-20260927/model-picker-1400.png) · [Selected model/effort, minimum window](model-picker-ui-20260927/model-effort-900.png) · [Unavailable discovery](model-picker-ui-20260927/model-unavailable-900.png) · [Claude fixture](model-picker-ui-20260927/model-claude-900.png).

Fixtures advertise sample model names, efforts and descriptions for visual checks; production choices come from the native catalogue. Long lists scroll. Model selection resets effort to that model's default; selection stays open so an explicit effort can be chosen next.

## Installed acceptance

Installed at `/Users/suryasriramduvvuri/Applications/CodeSwitchOS.app` with a verified Apple Development signature. The prior app is retained in the versioned release directory for rollback.

Observed through native accessibility and screenshots:

- Existing CodeAgentTool selection and explicit GPT-6-Astra / Ultra preference survived replacement and reopening.
- One compact model/effort trigger replaced the three native selects in Split view.
- Popup exposed the real discovered Codex catalogue, descriptions, selected model, supported reasoning choices and refresh.
- Changed Astra effort to Medium and back; changed model to Sol and observed its default Medium effort; restored Astra / Ultra.
- Escape dismissed the menu and returned focus to the trigger. Closed the temporary diagnostic inspector. No conversation was sent and no project files were changed.

The first launch remained visually blank for approximately 90 seconds before the interface became available. No fix for that startup delay is claimed; startup performance remains a separate qualification issue. Native VoiceOver speech and fresh live provider coding runs were not exercised.

Source digest: `4c309eb2b0c742fc822234becfcf38891d627f9889bcce99d4b74cc40cb8992b`.
Release: `~/Library/Caches/CodeSwitchOS/releases/0.1.0-model-picker-20260927-4c309eb2b0c7/CodeSwitchOS.app`.
[Installed artifact and check scopes](model-picker-ui-20260927/installed-artifact.json). Live Claude qualification remains separate.
