# Codex Stop: installed failure and scoped cleanup

The development-signed `1fdef02` candidate failed installed Stop acceptance. A disposable command survived after the conversation displayed **Stopped**. The native adapter had interrupted the turn, then closed the app-server after 750 ms and treated complete provider pipes as settlement. The command had its own process group and became an orphan.

The repeat probe started at 19:10:35.964 UTC on 30 September. Stop was requested at 19:11:04.159; the exact child remained alive at 19:11:20.321 with parent PID 1. Only that verified fixture process was manually terminated. [Observed before](core-beta-20260930/installed-codex-stop-repeat-before.json), [observed after and cleanup](core-beta-20260930/installed-codex-stop-repeat-after.json).

## Pinned runtime contract

The installed Codex 0.153.4 schema was generated into a disposable directory using its app-server schema command, without account access or inference. Its contract includes `thread/backgroundTerminals/list` and `thread/backgroundTerminals/terminate`. Handles are opaque provider identifiers scoped to the native thread; they are not operating-system PIDs.

The pinned upstream documentation states that turn interruption preserves background terminals. The implementation of bulk `clean` removes entries before starting termination, so an empty list after bulk cleanup is insufficient evidence. Per-handle termination provides a stronger reply, but the local backend still does not await its operating-system waiter and can emit a synthetic negative exit code. [Pinned API documentation](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/app-server/README.md#L1228-L1271), [process manager](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/core/src/unified_exec/process_manager.rs#L1586-L1649), [local termination](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/utils/pty/src/process.rs#L205-L252).

## Repair

- Record command identities from native start/completion events for the exact active conversation and turn.
- Distinguish local Stop, interrupt acknowledgement, matching terminal notification and cleanup completion.
- Keep the app-server alive during a bounded five-second cleanup. Enumerate bounded pages, terminate only handles attributed to this turn, then obtain a fresh empty listing. Every cleanup RPC has a unique identity.
- Require actual nonnegative exit evidence for executed commands. Missing, synthetic, mismatched, malformed, rejected or lost evidence retains uncertain ownership. Cleanup acknowledgement alone cannot release the writer.
- Reconcile a normal completion that races an interrupt rejection. A terminal notification or cleanup response arriving before the interrupt acknowledgement does not prematurely end observation.
- If the provider finishes with a command still active, request cleanup and preserve the uncertain outcome rather than orphaning the command and reporting success.

The repair preserves the existing settlement scope. It does not prove all descendants are contained, create a `ContainedEffects` receipt, enable verified handoff or enable automatic failover.

## Verification and remaining acceptance

The deterministic fixture starts a real finite child in a separate process session with detached streams. Its positive cleanup path terminates and reaps the retained child before reporting the actual exit result. Negative cases cover absent command evidence, missing terminal notification, rejected cleanup and synthetic exit codes; they retain the writer and prevent replay after broker reopening. Pure helper tests cover pagination, foreign/duplicate handles, stale replies and sticky uncertainty.

Nine focused cases passed. The final assembled desktop library suite passed 461 tests with ten explicitly ignored; formatting and strict desktop Clippy passed. Existing App/startup frontend tests passed 28 cases and TypeScript passed. A prior broader direct-chat run recorded 82 passes, one timeout in a new negative fixture and ten ignored tests. Host sleep overlapped that suite, but the missing per-test timestamps prevent attributing its timeout to suspension. The original failure remains recorded. [Final native execution](core-beta-20260930/native-stop-qualified-execution.json), [focused results](core-beta-20260930/native-codex-stop-final.log), [original broader failure](core-beta-20260930/native-direct-chat-stop-repaired.log), [host-sleep observation](core-beta-20260930/host-sleep-observation.json).

The original signed candidate does not contain this source repair. A fresh signed candidate and repeated installed Stop probe are required. Independent child absence and accurate uncertain-state presentation must be observed; provider-reported success alone is insufficient.

The reviewed source repair is checkpointed locally as `03c0677`. The fresh build was not started: automatic permission review timed out twice, including the permitted retry. It returned no unsafe-action finding; explicit approval is pending before another attempt. The existing signed candidate and all 32 attested evidence references were reverified unchanged. [Build status](core-beta-20260930/stop-candidate-build-blocker.json).
