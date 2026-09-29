# Provider runtime verification — 26 September 2026

## Installed Codex: passed native broker journey

- Installed official Codex CLI: **0.153.4**.
- Authentication: existing ChatGPT sign-in, checked with the official account API; no credentials copied and no API billing fallback.
- Actual model/effort observed in the native session: **gpt-6-astra / ultra** (the account's existing runtime configuration).
- Transport: `codex app-server --stdio`, JSON-RPC initialization, native thread start/resume, turn start/interrupt, inline request replies, and experimental dynamic tools from the installed version's generated schema.
- Execution policy observed: workspace-write, on-request approval, network disabled. The verification excluded temporary write roots; Python passed but emitted macOS/Xcode cache-permission diagnostics. The final adapter restores the standard workspace-write temporary-directory allowances; this correction has not yet had a separate packaged build-tool acceptance run.
- Test environment: one disposable Git repository and an isolated encrypted temporary application store. The normal CodeSwitchOS project catalogue was not touched. The official CLI retained its own native session history.

Controlled command (run only after explicit task authorization):

```sh
CODESWITCH_VERIFY_LIVE_CODEX=1 /tmp/codeswitchos-target/debug/deps/codeswitch_desktop-b5eb2c4f22e79521 direct_chat::tests::installed_codex_edits_checks_resumes_after_reopen_and_stops --ignored --exact --nocapture
```

Result: **1 passed**, elapsed **82.13 seconds**. Log: `/tmp/codeswitch-provider-live.log`.

1. Codex created `calculator.py` and `test_calculator.py`, implemented addition, and ran `python3 -m unittest -v`.
2. The broker reopened its encrypted journal. A follow-up resumed the **same native session**, implemented subtraction, retained the original test, and ran the tests again.
3. Independent verification ran `/usr/bin/python3 -m unittest -v`: **2 tests passed**.
4. A third native turn requested `/bin/sleep 20`; Stop interrupted the owned turn and settled its process ownership.
5. The official native session log confirms a completed `read_project_activity` dynamic tool call in **both** coding turns. The tool's scope came from the retained native project owner. It accepted no renderer/project selector.

Native session identity: `01a0d9ea-3bc1-7e83-b982-fc356a711c7e`.
Native evidence: `~/.codex/sessions/2026/09/26/rollout-2026-09-26T00-23-21-01a0d9ea-3bc1-7e83-b982-fc356a711c7e.jsonl`.

## Automated fixtures

At the first installed runtime run:

- **16 native broker tests passed**, covering exact send/reply receipts, provider/account/root binding, original-session resume, inline questions/permissions, stop, restart without replay, malformed-output ownership retention, simultaneous independent conversations, frozen peer baselines, and scoped context tools.
- **21 conversation UI tests passed**, including draft/provider switching, delayed save-dialog scope changes, exact answer retry, and actual working-copy routing.
- TypeScript typecheck passed.

Subsequent native fixtures increased the direct-chat suite to **33 passing tests** (four opt-in live tests remain ignored by default); conversation/Skills UI coverage increased to **47 passing tests**. These include real broker child admission/dependencies, exact duplicate proposal receipts, parent/helper cancellation isolation, exact steering acknowledgments and turn-ending rejection behavior, reviewed cross-provider checkpoint creation, exact Skill instructions/delivery receipts, and Skill revocation while queued. They do not imply unverified account-backed Claude execution.

## Remaining acceptance gates

- **Installed signed-app UI:** the initial assembled signed app was separately exercised through two coding turns, native diff inspection, independent tests and Stop in an isolated verification profile. Final assembled-artifact acceptance remains tracked by the release task; the logs here identify the precise native broker journeys.
- **Claude Code 2.1.278:** the official binary duplex adapter now supports file tools, Bash with inline permission requests, questions, interruption, native resume, and project tools through the SDK MCP control channel. Six native transport fixtures pass. Read-only probes against the actual installed binary confirmed initialize and SDK MCP routing without a model call. The actual CLI reports logged out, so the live coding journey correctly refused to start; no API fallback was used. See `claude-protocol-20260926.md`. Full Claude edit/check/follow-up/Stop/reopen acceptance remains blocked on sign-in.
- **Cross-provider continuation and conversation Skills:** reviewed, bounded checkpoints create a new provider conversation without automatically running it or transferring native session identity. Exact approved instruction/text-reference Skills now have per-turn invocation and input-delivery receipts; queued revocation is checked before native launch. Both paths have native/UI fixture coverage. Paired learning evaluation now uses native core-issued grants through the same provider broker. Its deterministic provider fixture proves frozen baseline/candidate separation, model/runtime capture, exact retry inspection, rejection of unknown claimed arms, and disabled helper/session/Skill inheritance. The native acceptance additionally captured actual fixture-provider artifacts for both arms, ran the approved subprocess check in fresh output copies, explicitly promoted the evaluated candidate and rolled it back, while verifying the original HEAD, index and README remained unchanged. That full test passed (1/1), log `/tmp/codeswitch-learning-evaluation-native.log`; the core evaluation suite passed 3/3. These deterministic checks qualify the comparison lifecycle, not a learned quality improvement from real account-backed models.

## Installed parallel awareness: passed

Two real Codex conversations ran concurrently in one disposable project, both with **Parallel agents OFF**. The first retained the original working copy; the second used an isolated copy of the frozen pre-run baseline.

- The original contained only `alpha.txt` (`ALPHA`); the isolated copy contained only `beta.txt` (`BETA`). Neither peer silently edited the other's working copy.
- Both observed native command execution/check activity.
- After both initial turn inputs were acknowledged, the test published `PEER-AWARE-926` as a shared decision.
- Automatic `turn/steer` input used the exact expected native turn ID. Both native turn responses acknowledged the actual manifest, and both final model responses reported the shared marker.
- Original acknowledged through registry sequence 17; peer through 21. These are native transport receipts, not inferred from saved journal text.

Result: **1 passed**, **44.18 seconds**. Log: `/tmp/codeswitch-provider-live-parallel.log`.

Native sessions: `01a0da04-02c5-7b50-9d78-46b645eab5b0` (original), `01a0da04-02d9-7d32-91bf-22074e9adbbe` (isolated copy).

The broader two-conversation journey also qualifies the installed `turn/steer` transport; the separate opt-in single-conversation steering test was not run redundantly.

## Working-copy editor integration

The integrated editor, file operations, watcher, terminal and language/tool service admission now resolve immutable native working-copy bindings. The original checkout, linked worktrees and managed agent copies use independent draft/session keys. Switching copies retains dirty buffers; Save All before a conversation saves every retained project buffer through its own binding. Monaco/service keys include the copy and root generation.

- Native IDE suite: **16 passed**, including actual linked-worktree and managed-copy file reads/saves, agent-writer exclusion, stale root-generation rejection, and simultaneous original/managed terminal sessions. Log: `/tmp/codeswitch-native-copy-tests.log`.
- Focused editor/workbench/services UI suite: **27 passed**. Log: `/tmp/codeswitch-copy-regression.log`.
- Latest workspace-owner suite: **24 passed**, adding hidden original/peer buffer Save All routing and preservation of drafts created before the initial native binding arrives. Log: `/tmp/codeswitch-copy-owner-final.log`.
- Assembled TypeScript typecheck passed: `/tmp/codeswitch-copy-final-typecheck.log`.
- Actual native language-service copy test: **1 passed**, **6.80 seconds**. The original checkout reports a real TypeScript type error, the managed copy with corrected bytes does not, and cross-binding service access is rejected. Log: `/tmp/codeswitch-native-copy-language.log`.

- Conversation copy routing: **27 UI tests passed** across `DirectConversation` and `AppDirectChat`, including explicitly chosen copy admission, saved-copy follow-ups after editor navigation, original-copy omission for native independent-chat admission, and cancellation when copy selection changes during Save All. The assembled TypeScript check also passed after these changes.

## Final assembled frontend regression

- **136 test files passed; 1,770 tests passed and 1 intentionally skipped**. The clean full run exited successfully in 120.63 seconds, with two workers and Node experimental web storage disabled. Log: `/tmp/codeswitch-assembled-ui-clean.log`.
- The separate Node language/debug suite passed **5/5**. It exercises actual Rust module/rename handling of unsaved buffers, TypeScript alias/references, a named subprocess task, real js-debug breakpoint/stack/variables, and source-map debugging. Log: `/tmp/codeswitch-ide-node-regression.log`.
- The assembled TypeScript check passed: `/tmp/codeswitch-assembled-typecheck.log`.
- Retained team-preview tests enter the optional Saved team history route; ordinary conversation tests use the direct composer. The Node service tests run through `test:ide-services`, not Vitest. Async preview and focus assertions wait for the corresponding result/effect; no production behavior was reverted to satisfy old tests.
