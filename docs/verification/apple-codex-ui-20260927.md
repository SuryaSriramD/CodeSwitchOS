# Apple-inspired Codex UI — 27 September 2026

## Scope

Refines the existing React/Tauri CodeSwitchOS application against the user's latest Codex screenshot. [Design record and sources](../apple-ui-design.md). A 46px app rail, one 44px native overlay toolbar, refined project sidebar, 15px chat type, readable code blocks, project/copy chips and rounded composer replace the earlier visual baseline. Existing native provider, storage, Git and editor services remain in place.

## Automated verification

| Check | Observed result |
| --- | --- |
| App, menu and retained conversation behavior | 15 passed |
| Project navigation and editor splitter | 14 passed, including pointer grab offset, cancellation and cleanup |
| Conversation and safe Markdown | 47 passed |
| Native packaging contracts | 31 passed |
| TypeScript | Passed |
| Assembled browser screens | 18 scenarios: empty, project welcome, populated, running, permission, error, Split, Code and Git at 1400×900 and 900×640 |
| Interaction journeys | Two sizes: rail/menu keyboard access, Escape/focus return, sidebar resizing, cross-project draft isolation and the same live Monaco instance/unsaved buffer across layouts |
| Accessibility preferences | Reduced motion has no active animation/transition; reduced transparency removes blur and uses opaque material; sampled increased-contrast text at least 5.45:1; forced-color labels/focus remain visible |

The [combined browser report](apple-codex-ui-20260927/browser-fixtures.json) has zero page errors. [Screenshots and hashes](apple-codex-ui-20260927/screenshots.json) include the inspected states. A narrow Git drawer initially reserved an invisible grid column; the selector was corrected and a full-width workspace assertion added. Four populated/Git screenshot cases and all interaction/media checks were rerun after that correction. Their results supersede the initial report's matching cases.

The screenshot harness runs the assembled React app and real Monaco against synthetic read-only IPC/provider fixtures; it does not establish live provider behavior or change the normal project catalogue. Native installed observations are recorded separately below. One asynchronous Monaco disposal warning was observed during browser teardown, without a page error or failed behavior check.

An initial test invocation exposed Node25's built-in localStorage conflict with jsdom and accidentally selected the broad suite. It was stopped; all scoped results above use `NODE_OPTIONS=--no-experimental-webstorage`. This environment failure is not counted as a product regression. The prior UI's 1,927-test full-suite result is historical, not a fresh full-suite result for this refinement.

## Artifact and installed verification

Installed at `/Users/suryasriramduvvuri/Applications/CodeSwitchOS.app` and left open in Chat with the existing selected project and an empty composer.

- Source SHA-256: `72e4eea8df665446a8a93eb5e26bc5c29022fa89b4ed1deb56af54e5809218ca`.
- Installed bundle inventory SHA-256: `864529d0c05b375ad9efeaa01cdc989dba957d8b3ba4a6d70401743ea7cffefd`.
- CDHash: `030754f80afbc1fbb7bd341bfee3690ee62dd750`.
- Apple Development signature and strict deep validation passed after installation. The build is not notarized.
- Versioned candidate: `/Users/suryasriramduvvuri/Library/Caches/CodeSwitchOS/releases/0.1.0-apple-ui-20260927-72e4eea8df66/CodeSwitchOS.app`.
- Previous installation preserved beside it as `previous-installed.app`.
- [Source, signature and bundle inventory](apple-codex-ui-20260927/artifact.json).

### Observed installed journey

Native accessibility inspection and screenshots confirmed the single overlay toolbar, application rail, project sidebar, composer/model/effort controls and native close/minimize/full-screen controls. The selected existing project and 272px saved sidebar width survived the update. No verification project was added to the normal catalogue.

An unsent verification draft survived sidebar collapse, opening Code, Code-only, returning to Chat and opening Changes. A real existing README opened in the editor without a file mutation. The inspected tab was closed and the temporary unsent draft cleared. The rail application menu exposed Settings, Connections, Usage, Skills and Extensions and dismissed with Escape. Quit/reopen returned to the same project with a clean composer; the app was left in Chat with the project sidebar visible.

Changes opened responsively with its native asynchronous working-copy read visible. This is panel-navigation evidence, not qualification of Git status completion or mutations on that repository. No new provider prompt or paid execution was sent during this UI verification.

## Remaining qualification

This UI refinement does not establish full VoiceOver, new live provider, secure recovery, plugin, debugger or public-distribution acceptance. Those product gates remain separately tracked. The web material treatment is inspired by Apple's design guidance; it is not native Liquid Glass rendering.
