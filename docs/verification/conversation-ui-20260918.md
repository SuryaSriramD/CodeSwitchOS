# Conversation UI verification — 18 September 2026

## Scope

The default workspace now follows the user's selected layout: project/conversation sidebar, central conversation with a persistent composer, and a collapsible agent/context panel. Earlier operational screens remain available under Workspace tools. The product direction is recorded in [conversation UX](../conversation-ux.md).

Native input prepares a new-task draft for the existing explicit plan/conversation save workflow. Native team observations and conversation selection use the existing scoped read and retained-request owners. The browser demonstrates the existing deterministic simulation with explicit plan confirmation. Neither path invents a live supervisor response.

## Checks

- The 11-file affected frontend suite passed **118 tests**.
- After guarding the saved-conversation limit, the two affected suites passed **39 tests**.
- The build then detected test-only TypeScript errors (literal fixture fields and unsupported Testing Library options). After correction, the two changed suites passed **15 tests**.
- These are overlapping runs, not additive totals. Final coverage includes **119 distinct cases**, including nine conversation UI/sidebar cases.
- The new cases cover explicit preview approval, failed-prompt retention, draft preservation during inspection, other-team evidence exclusion, native draft handoff without execution, conversation form prefilling, the conversation limit, exact sidebar selection, and late replies after project switching.
- Browser inspection exercised project setup, prompt-to-plan, explicit approval, simulated activity, the agent panel, and the conversation layout at normal desktop and 900px widths. Compact-width DOM bounds were also inspected; the desktop app's minimum width is 900px. No browser warnings or errors were observed. Temporary viewport overrides were reset.

Initial selector/fixture failures and build diagnostics are retained alongside successful logs in `/tmp/codeswitchos-chat-ui/`. Existing operational regression tests explicitly open the retained workspace route; new tests exercise the actual default conversation route.

## Packaging

`CARGO_TARGET_DIR=/tmp/codeswitchos-target pnpm desktop build --debug` passed, including TypeScript and the Vite production build. Both packaged executables are ARM64. `codesign --verify --deep --strict --verbose=2` passed for the ad-hoc-signed app and its runner.

Bundle: `/tmp/codeswitchos-target/debug/bundle/macos/CodeSwitchOS.app`.

The build reported the existing large frontend chunk warning and skipped notarization because signing credentials were absent. This is a local debug bundle, not a notarized distribution. No native execution experiment was performed.

Final asset SHA-256:

- `index-BjMZJWH7.js`: `938644f7b0df6862d88d077ba6bb8a69f875ff03fc409dc0f2633bc8872ff49e`
- `index-Diqu-TL-.css`: `511a52bb7925609eeca3696f66835c6e20c6039fc83dc39cb86a3246523e965e`

## Remaining product work

This increment changes frontend behavior and product direction, not native execution qualification. Native GUI/Keychain acceptance and live provider calls were not performed. Streaming supervisor replies, conversational follow-up, inline native questions/approvals, and continuous peer-context delivery remain unfinished. A displayed observation or acknowledged delivery does not establish that an agent understood it. The full-product objective remains open.
