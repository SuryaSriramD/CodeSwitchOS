# Provider final-drain repair evidence

Source checkout: /Users/suryasriramduvvuri/.codex/worktrees/completion-admission/CodeSwitchOS
Repair commit: 01043169142c756470390d73e9bfd2e98fcd17cc (local only; no push)
Base feature commit: d49b0aa9c66680f812d2839883d856054777d4f4
Source snapshot: source-attempt1.json. All recorded source hashes unchanged through tests.

## Diagnosis and change

Termination grace formerly read into the bounded stream queue without delivering its sink. A closing writer could backpressure until group SIGKILL; physical pipe EOF was then incorrectly sufficient for settlement despite an abnormal process exit. Pump the queue during the unchanged termination grace, check its deadline between chunks, preserve remaining queued bytes for the unchanged final drain, and fence callbacks after the first sink error. Arbitrary synchronous callbacks remain responsible for bounded work; this code cannot preempt one callback.

Codex now requires actual exit0 or expectedSIGTERM plus all independent turn, command and protocol evidence for settlement. SIGKILL, other signals/nonzero exits, missing exit observation and incomplete delivery retain original owner uncertainty and include the original failure plus actual status. Already observed provider completion and native command facts remain retained. Processgroup/EOF still do not establish escaped-descendant quiescence.

Nonstream wait/stop capture, cleanup and reaping remain unchanged except deadline is checked before the first grace poll; zero grace proceeds directly to finish/reap.

## Checks

All native commands used CARGO_BUILD_JOBS=1 and --test-threads=1. No provider/auth/model request ran; live tests remain ignored.

- providers-runner-attempt1.log: 14 passed. Includes512KiB tail beyond256KiB queue under original100ms grace, first sink failure with no subsequent callback, and deadline-preserved queue.
- desktop-drain-attempt1.log: 9 passed. Original160KiB marker/order assertions unchanged; forcedSIGKILL and exit7 retain completed facts with unsettled owner; expectedSIGTERM remains eligible with independent evidence.
- runner-transports-attempt1.log: duplex6 passed; watchdog14 passed,1 fixture entry ignored.
- scoped-clippy-attempt1.log: providers/runner/desktop --lib --tests -- -D warnings passed.
- desktop-chat-regression-attempt1.log: full direct_chat filter164 passed,0 failed,10 live tests ignored.
- Scoped rustfmt --check and git diff --check passed (terminal tool evidence; no tee log).

No failed native attempt occurred in this repair slice. The sandboxed preflight ps read was denied; escalated read confirmed no native job before beginning. Original pre-fix broad failure remains in /private/tmp/completion-admission-checks-20261007/desktop-chat-regression-attempt1.log (160 pass,1 fail,10 ignored, missing tail-written marker); the historical isolated pass does not erase it. This new full regression uses the repaired source and original timings.

## Commit scope

Only providers/runner.rs, new runner_stream_tests.rs, direct_chat_provider.rs, direct_chat_codex_drain_tests.rs and direct_chat_tests.rs. Local restored runner-packaging.mjs and runner-packaging.test.mjs belong to root tooling commit d2bee9a and are excluded. Parent's separate appended preparation service-test module should be preserved when integrating.

Next metadata startup slice is separate and remains unqualified; no production admission/profile grant has been activated.
