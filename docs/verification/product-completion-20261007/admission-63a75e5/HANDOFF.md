# EXEC admission / active connection fence evidence

Source checkout: /Users/suryasriramduvvuri/.codex/worktrees/completion-admission/CodeSwitchOS
Branch: codex/completion-admission
Feature source commit: d49b0aa (local only; no push)

The restored scripts/runner-packaging.mjs and scripts/runner-packaging.test.mjs come from root tooling commit d2bee9a and must not be included in the feature commit.

## Passing focused checks

- Native conversation admission contract: 40 passed, conversation-attempt4.log.
- Native saved connection policy: 7 passed, connections-attempt1.log.
- Provider ordinary route validation: 4 passed, provider-route-attempt1.log.
- Desktop ordinary/helper/evaluation connection fence fixtures: 6 passed, desktop-connections-attempt2.log.
- DirectConversation UI: 51 passed, terminal tool output (no retained tee log).
- Desktop TypeScript noEmit: exit 0, terminal tool output (no retained tee log).
- Rustfmt scoped check and git diff --check: exit 0, terminal tool output.

## Failed attempts retained

- First original conversation compile attempt: project_activity::KEY privacy error, tool-output history only. Corrected to pub(crate).
- conversation-attempt2.log: compile generic inference failure in new panic-only test callbacks. Corrected explicit unit type.
- conversation-attempt3.log: 37 passed, 3 failed. Internal authorization receipt prefix collided with existing credential screen. Renamed prefix to conversation-profile-consent, retaining the screen.
- desktop-connections-attempt1.log: 6 failed due stale synthetic observation timestamp. Corrected fixture to current RFC3339 time using existing chrono crate as desktop dev dependency.
- desktop-chat-regression-attempt1.log: 160 passed, 1 failed, 10 ignored. Existing unchanged codex_final_drain_retains_more_than_one_poll_quota_before_normalization failed reading the synthetic tail-written marker (NotFound). It calls the low-level transport with no new connection fence. No test timing or transport grace was changed.
- desktop-large-drain-followup1.log: unchanged exact isolated rerun passed 1/1. Does not erase the wider-suite failure.

## Strict Clippy

clippy-attempt1.log passed, exit 0 in 2m14s, one build job, selected orchestrator/providers/desktop lib and test targets, -D warnings. Native slot released to root and connections_release.

## Scope and remaining gates

Active: saved app disconnect/replacement invalidates new and queued ordinary/helper/evaluation submissions and subsequent bounded transport input, while retaining original receipts, Stop cleanup, and uncertain owners. Never-enrolled existing chats remain usable but cannot evade an explicitly saved disconnect.

Native contract only: finite missing-row enrollment, exact additional-template consent, usage acknowledgment, admission and sealed consumed-permit transmission. Full qualified production path is not switched on. No user project grant, account mutation, live provider launch or live inference was performed.

The accepting ordinary startup producer is an engineering/qualification gate. Approved continuity scope uses coordinator-owned tools and independently confined command roots with native executable tools disabled. Need fixed native startup/descendant policy, genuine positive activation/restricted controls for environments/hooks/plugins/MCP/credential helpers, same-process bounded credential/config collection, sealed evidence assembly, and retained native setup/consent ownership through current transport replies. Existing native-tool paths are not made continuable by this increment.
