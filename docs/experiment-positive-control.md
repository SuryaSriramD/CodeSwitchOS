# Original-owner positive control

This Rust-only component executes the measured sidecar's fixed canary against the original synthetic fixture. It does not launch Codex, send model or account requests, enroll a runtime, advance a qualification gate, produce a writer, reconcile a workspace or release the one-shot reservation. The fixed canary observes reads and write-open-only access; it never tests actual byte writes.

## Explicit request and APIs

`NativeExperimentWorkspaceOwner::request_positive_control(&ExperimentPositiveControlRequest)` receives only a fresh command UUID and the expected original intent revision/digest. It requires the retained original native owner, acknowledged prepared/configured/intent sources and current core. It commits a claim, without spawning. The next explicit `advance_positive_control()` makes at most one spawn attempt or performs one bounded poll/final receipt step. Callers must keep the original owner and service it within the existing heartbeat timeout; there is no background inference loop or renderer endpoint.

`positive_control_record()` and `positive_control_persistence_pending()` distinguish acknowledged state from immutable pending data. `ExperimentWorkspaceService::positive_control_snapshot(session, experiment_id)` reads authentic history without returning a live owner. A serialized request, claim, transcript or new command ID cannot recreate launch eligibility. The explicit request authorizes this fixed effect only through the original trusted Rust owner; it does not prove a User actor or human approval.

## Journal and source history

A separate fixed per-experiment command/event namespace has at most two revisions: `LaunchClaimed`, then `Observed`, `StoppedBeforeLaunch`, or `ReconciliationRequired`. The first receipt atomically commits a unique binding index. A claim conservatively says native effects may have started even before the actual call, so restart has an honest unknown state. There is no automatic retry, adoption or resend after restart.

The claim binds immutable original reservation/preparation/configuration/intent receipts, exact saved positive V5 launch bytes/hash and authority digest, a fresh measurement time, and the observer source hash. Full input data remains in the original immutable intent. Reads inventory bounded exact receipt IDs and per-experiment events, authenticate original command results, index and source hashes, and reject missing heads, rollback, orphans, later/unknown receipts and relabelled records.

The old execution-intent mutation is fenced as soon as any control-claim evidence exists: its `StoppedBeforeLaunch` phase cannot truthfully describe a later process attempt. Existing workspace/configuration Stop records retain their preparation/staging meaning and may append reconciliation. Positive-control history remains readable through those newer heads because it authenticates original immutable receipts. Fresh launch and successful first publication still require the exact current original prepared/staged heads. Existing record bytes and revision limits are unchanged.

## Spawn and transport

The original 30-second control budget spans claim preparation, pending claim acknowledgment, prelaunch checks, observation and post-run checks. It uses the same sticky Stop token and never resets after a storage error. Full original mount/application-lock/configuration/fixture checks and fresh runtime/helper measurements run outside the Store gate; configuration and fixture seals are checked again after hashing. The repository descriptor comes only from the retained canary anchor. A handoff error fences the attempt permanently. Cheap measured-file identity and exact current authority checks run immediately before spawn.

The durable claim must be acknowledged before a private `spawn_attempted` latch is set and `RunnerClient::launch_anchored` is invoked. The gate spans this final authority check and existing runner setup, preventing a same-core dispatch race. File reads, process spawn and OS calls cannot be interrupted mid-call; runner private-channel setup has its existing bounded deadline. A launch error or panic may have effects and never permits another spawn.

The exact existing V5 positive launch uses Duplex output. The canary request is solely its fixed encoded argv. There are **zero stdin operations**: no `write_input`, no `close_input`, and no `InputWritten` or fabricated `InputClosed`. A successful observation requires `input_bytes == 0` and `input_closed == false`. Closing stdin would add an unnecessary race with the fast, non-reading canary.

Each live poll lasts at most 20 ms and services heartbeats only under current bounded core/source/claim checks. Stop, core loss, authority failure, deadline, transport error or rejected output fences further normal polling. Only bounded cancel/drain is then allowed. A cancel call requests Stop and proves neither exit nor quiescence. Native client and all original mount/configuration/anchor/application-lock resources remain retained across errors and pending persistence. Drop requests sticky Stop and drops the runner before those resources, using the existing bounded cleanup attempt; it does not certify stopped descendants or release physical effects.

## Evidence and incomplete coverage

`Observed` requires actual `RunnerClient::Terminal`, which itself requires a valid correlated terminal, helper EOF and helper exit zero. The owner additionally requires exact V5 correlation, Started PID, anchored directory identity, successful process exit, complete stream, exact collected stdout/stderr totals and sequence, exact terminal capture mirror, zero discard/truncation, no input, the bounded fixed-schema LF line, all ten positive-control observations, and unchanged original post-run seals. A line alone or a claimed EOF is insufficient.

The exact accepted stdout line (at most 8 KiB, including LF) and its hash are retained. The collector's `provenanceUnverified` flag remains unchanged; the companion supplies separate original native claim/channel provenance. Rejected stdout stays bounded in private memory; persisted evidence contains only received-byte hashes/counts, fixed failure categories and explicit completeness/discard fields. Raw stderr and diagnostic text are not copied into history. A received hash never claims to cover bytes lost when the channel closed or exceeded its bounds.

There are no database writes for individual output chunks. Pending persistence happens before spawn or after terminal/failed bounded drain, so storage retry cannot silently pause a live channel behind an output commit. Exact saved acknowledgments recover historical bytes first. Fresh pending claims recheck Stop and original physical/source seals. Pending final records remain immutable; if Stop/core/source changes prevent first publication, they remain retained and history continues to show the earlier uncertain claim. Original-core loss cannot publish new successful observations, even if valid bytes arrived afterward.

Successful native positive-control evidence remains insufficient for sandbox enforcement, restricted-profile behavior, executed-image identity, provider startup containment, effective environment, credential/network behavior, descendant quiescence, workspace reconciliation or qualification. No restricted stage is launched automatically.

## Verification status

Verified 162 unique tests, serialized: 94 experiment owner/configuration/intent/control tests (including 22 new control cases), 13 V1/V2 recipe tests, 18 collector tests, and 37 runner client/duplex/V4/V5 compatibility tests. The final 22 control tests were rerun after dependency placement was corrected. Strict orchestrator Clippy passed for all targets/features, and whole-copy formatting passed. Cargo.lock is unchanged.

The initial compile exposed two incorrect test fixture field references and an immutable-borrow lifetime across the failure fence; these were corrected before runtime tests. Production Clippy then found that existing locked base64 was listed only under dev-dependencies. Promoting that same dependency to normal dependencies fixed production decoding without a version or lock change. All failure logs are retained; no runtime assertion failed.

Native process tests use the existing runner and fixed synthetic fixtures with injected key/volume boundaries. No installed provider, real APFS or Keychain operation is used. Coverage includes full terminal/EOF versus line-only data, no input, original authority unchanged, malformed/extra/valid-but-wrong matrix/stderr/overlimit responses, helper failure, Stop/core loss, handoff/measurement-window substitution, no replay, exact pending receipts, restart and history corruption.
