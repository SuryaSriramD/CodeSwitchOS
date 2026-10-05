# Codex Stop source audit — 5 October 2026

## Release finding

**The installed Codex native-tool Stop journey remains blocked.** Candidate `f77d748` removed the observed foreground fixture process, but its command event reported `-1`; the original writer correctly stayed uncertain. Neither process disappearance, cleanup acknowledgement, an empty terminal list, EOF, nor reopening proves command/effect settlement. The wording correction in `20b4b31` is not a settlement repair. See [installed observations](../product-completion-20261004/codex-installed-baseline.json), its [exact artifact](../product-completion-20261004/baseline-artifact.json), and the [earlier failure/repair record](../codex-stop-20261001.md).

This audit read root `934a07d` and the installed `codex-cli 0.153.4`. It generated that executable's experimental JSON schema offline, without account inspection or inference. No live provider, build or test was run by the reviewing specialist. The pinned release source is official commit `3d2ee51ca2d5db578f328aa75e20aa22c0197c9a`; matching its version does not establish a reproducible binary/source identity.

## Exact upstream cause

1. [`UnifiedExecProcess::terminate_confirmed`](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/core/src/unified_exec/process.rs) calls the Local backend's synchronous `terminate()`, then immediately publishes `signal_exit(self.exit_code())` and cancels output. The local call does not await the OS waiter.
2. [`ProcessHandle::terminate`](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/utils/pty/src/process.rs) requests termination, aborts I/O tasks and detaches the waiter handle so it can still reap. Real wait-status conversion maps an observed signal to `128 + signal`; it does not justify guessing `143` in a caller.
3. [`spawn_exit_watcher`](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/core/src/unified_exec/async_watcher.rs) wakes on cancellation, drains the output notification and emits a **single** `ExecCommandEnd` using `exit_code().unwrap_or(-1)`. The real waiter can update internal state later, but this watcher has finished; there is no corrective completion publisher in this path.
4. [`terminate_process`](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/core/src/unified_exec/process_manager.rs) can remove the entry after this acknowledgement. Listing excludes exited state. An empty list therefore cannot recover the actual waiter result.

The generated `ThreadBackgroundTerminalsTerminateResponse` contains only `terminated: boolean`. `process/exited` is a different contract: it belongs to **client-owned `process/spawn`**, addressed by the client's connection-scoped `processHandle`. It is not a recovery notification for internally owned thread command items or their `processId`. [Official API contract](https://learn.chatgpt.com/docs/app-server).

History reads can recover a stored event after a lost reply, but they cannot manufacture a result absent from the runtime's single terminal event. Current `Commands::finish` deliberately keeps negative/missing exit evidence uncertain. Coordinator `finish_direct_chat_writer` rejects converting an unknown reservation to settled or reconstructing its authority after restart. These fences remain unchanged.

## Separate local defect and selected repair

At the audited baseline, `direct_chat_provider.rs` finalized its decoder before `NativeRunner::stop_with_stream`, then discarded every final chunk while returning success to the runner. Polling reads at most 128 KiB per pipe; shutdown can release additional genuine frames, a split suffix or malformed evidence. A physically complete pipe is not complete protocol delivery.

The isolated `codex/provider-final-drain` source change routes polling and bounded final drain through one reducer, retaining original raw observations before normalized effects. Decoder EOF validation follows physical drain. Requests after terminal completion or transport close cannot dispatch project tools, helpers, new turns, permission replies or questions. Stop's cleanup window also rejects newly arriving action requests; the dispatch guard checks the original Stop atomic even when it changes during reduction of one buffered chunk. Known final evidence must match its original thread/turn. Final protocol, ownership or retention errors keep the writer uncertain. After the first rejected final frame, physical cleanup continues; later buffered frames can be omitted, and the outcome explicitly reports incomplete final evidence.

This repair can retain real trailing evidence. **It does not solve the upstream synthetic `-1` case or enable handoff/failover.** No admission or execution-profile boundary is broadened.

## Required verification

Source regressions use a real disposable protocol process, not inference: a shutdown handler emits over 128 KiB of trailing evidence; another splits one JSON frame across shutdown. Negative cases cover missing/wrong original identities, malformed final JSON, errors after apparent completion (including in the same ordinary read chunk), contradictory terminal outcomes in both directions, synthetic `-1`, numeric server-request IDs matching reserved bootstrap response IDs, raw-retention failure and queued helper requests after Stop. They assert no tool dispatch, raw-before-normalized ordering, original request deduplication and writer fencing. Existing actual-child wait/reap Stop tests remain unchanged. Compilation and execution belong to the lead's serial validation slot; this note alone claims no pass.

Qualify the final-drain repair on the exact new artifact, and continue independent Claude/workbench gates. The full two-provider core-beta gate stays incomplete until a qualified official runtime or the approved coordinator-owned command boundary supplies real settlement evidence. An upstream repair would need to await the original child waiter before terminal publication and retain failure/uncertainty on timeout or lost wait evidence. No current CodeSwitchOS adapter-only change can safely convert this recorded `-1` to a known exit.


## Fixture emission follow-up

The lead's first assembled direct-chat run retained a closing-tool fixture failure (107 passed, one failed, ten ignored). A bounded ten-run diagnostic repeat reproduced three failures: the fixture had emitted no closing-request bytes (`tail_written=None`, only the terminal method observed), and no tool had run. The original failure and repeat remain evidence; this was not a passing guard test. See [assembled attempt](direct-chat-final-drain-attempt1.log) and [diagnostic repeat](codex-closing-tool-diagnostic-repeat.log).

The two small closing-tool modes now prepare their payload before terminal publication. The test callback for the exact original terminal frame releases a fixture-owned barrier and waits under the existing fixture deadline for its full-write marker. The ordinary poll snapshot has already been taken, so these new pipe bytes must pass through final drain. Production shutdown grace and existing assertions are unchanged; the `Some(1..=3)` spelling change only addresses strict Clippy.

Other tail fixtures precompute their payloads but retain a signal-delivery timing dependency within the unchanged 100-ms grace. Their tests require the intended exact evidence/error; the broker negative matrix also checks full tail emission, so an unrelated interruption cannot qualify a case. The 160-KiB tail deliberately has no callback full-write wait, which could deadlock its pipe. Fresh focused and assembled execution is still required after this source repair; no result is inferred from review.
