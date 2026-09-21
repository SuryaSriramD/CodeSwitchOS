# Original-owner restricted canary

This Rust-only increment drives one fixed Codex AppServer `initialize` / `initialized` / `command/exec` sequence after the **same original owner's** successful positive control. It does not run a model turn, qualify a provider, reconcile a volume, release resources, or expose a renderer start command. Development tests use synthetic children, never an installed provider, Keychain or APFS.

## Entry and ownership

`NativeExperimentWorkspaceOwner::request_restricted_canary` takes only a fresh command UUID plus expected intent and positive-control revision/digests. It requires the retained workspace, staged configuration, immutable execution intent and private completed positive-control state. The private positive state must retain its actual terminal and accepted canary line; authenticated history alone cannot supply that state. A second owner, a changed request ID or a restarted core cannot reconstruct it.

The request commits a claim without spawning. `advance_restricted_canary` then performs one fixed native effect or a bounded poll/final receipt. The caller must retain and service this owner within the runner heartbeat bound. `restricted_canary_record`, `restricted_canary_persistence_pending` and `ExperimentWorkspaceService::restricted_canary_snapshot` expose data only. There is no account/job/worker admission reuse.

The restricted client is the first field dropped, before the positive-control client and original mount, fixture and actual application-lock handles. Drop requests the original sticky Stop. Handles and partial physical effects remain held across failures and pending acknowledgments; there is no cleanup, detach, adoption or retry constructor.

## Separate two-revision journal

The per-experiment `qualification.experiment.restricted-canary.v1` companion is:

1. `SequenceClaimed`: authentic intent and positive-control receipt references, exact saved V5 restricted launch hash/authority, fresh measured-file comparison, implementation source digests, all three exact frame hashes/lengths, deterministic chunk ranges/hashes and ordered EOF.
2. `Observed`, `StoppedBeforeLaunch`, or `ReconciliationRequired`: one immutable final observation.

The first transaction writes the unique index and claim together. Bounded command/event inventories reject missing, rolled-back or unexpected later evidence. There are **no Store writes while the protocol is live**. A crash after the claim leaves unobserved outcomes unknown, including input that may have been sent. The record never remints native permission.

Exact already-committed acknowledgments are recovered before fresh checks. An uncommitted initial claim must recheck the original deadline, Stop, current core/receipt heads and retained physical seals without regenerating frames or nonces. An immutable final success awaiting its first commit cannot become authoritative after Stop/core/source loss; it remains pending while saved history still reports the claim. An already-committed final receipt remains historical and readable after newer preparation/configuration reconciliation records.

Older workspace/configuration journals keep their original meaning and revision limits. They describe preparation scope. The earlier intent's `StoppedBeforeLaunch` mutation remains fenced by the positive-control claim; it cannot erase either process stage.

## Fixed input and actual receipts

The saved intent supplies all bytes. Each frame is split as raw bytes into chunks of at most 16 KiB, at most four chunks per frame and twelve total. UTF-8 boundaries do not alter those bytes. Every transport call is privately latched before calling `RunnerClient`; an ambiguous call is never resent.

After actual `Started`, every chunk waits for its exact `InputWritten` control sequence and byte count. The initialize reply must validate before sending `initialized`; its actual receipts precede the command. A response that races the final write receipt may be buffered within the parser bound, but cannot authorize another input until the actual write receipts arrive. Unsolicited output, unexpected IDs/methods and malformed/extra lines fail closed. After the exact command response, one EOF call must produce actual `InputClosed` before success. Late matching write/EOF receipts during cancellation remain observations and cannot enable more input.

The stage has one retained 30-second budget on the original sticky Stop token. No claim retry resets it. Current core/source checks precede spawn, writes, EOF and live polling/heartbeats. Physical and measured-file seals are rechecked before spawn, including after hashing and at the repository FD handoff. Authority loss permits only bounded cancel/drain; it cannot publish a new successful observation. Blocking OS/filesystem calls cannot be interrupted mid-call.

## Evidence and limits

Successful evidence requires the actual runner binding, anchored repository identity, Started PID, full event sequence, all input receipts, actual EOF and native AppServer terminal/helper EOF/exit. Full stdout/stderr byte counts and received-byte hashes must match `StreamObservation`. The strict parser and positive/restricted matrix must accept the exact outer transcript and decoded reported canary line.

The 64 KiB aggregate terminal mirror remains independent of the 256 KiB full-duplex aggregate bound and 128 KiB parser transcript / 64 KiB line bounds. The owner compares the exact first mirror bytes across streams in event order and retains the actual native `capture_complete` and `discarded_bytes`. Parser `output_truncated` describes incomplete **supplied full-stream coverage**; it never silently replaces the native mirror's truncation facts. Rejected raw bytes stay private. History keeps capped received counts/hashes and fixed failure classifications; accepted schema-bound transcript bytes and decoded-line hash are retained. The complete final serialized record is capped at 1 MiB, including bounded scratch metadata.

`command/exec` reports the nested canary's stdout, stderr and exit code. It does not provide an independently observed nested pipe, signal, EOF or truncation fact. The record explicitly labels this nested result as reported-only. The collector's `provenance_unverified` stays true; no qualification gate or execution token is produced.

Strict prelaunch configuration verification is unchanged. Post-runtime observation instead verifies the original fixed anchors/config bytes and bounded generated metadata inside the private home/provider-home/runtime-tmp roots. The pristine fixture, mount and application-lock bindings remain checked. Generated file contents, descendant quiescence, actual-byte-write denial, effective environment and AppServer startup containment remain unproved. Intended command permission profiles do not contain the outer AppServer startup.

## Verification status

The 26 focused synthetic tests passed, including genuine runner Duplex receipts, lost acknowledgments, stale core/Stop, physical drift, malformed output, missing outer EOF, early-response ordering, one-shot ambiguous writes and terminal-mirror separation. A real synthetic child emits two valid large lines so the 64 KiB native mirror truncates while full streamed parser coverage succeeds.

Affected regressions also passed: 94 original workspace/native/configuration/intent/positive-control tests, 13 V1/V2 recipe tests, 18 collector tests, 14 AppServer parser tests and 37 runner client/duplex/V4/V5 tests: **202 unique passing tests**. Strict all-target/all-feature orchestrator Clippy and whole-copy formatting passed; the separately included owner source also passed targeted formatting. The frozen handoff records exact logs and hashes.

Initial failures are retained in the verification logs: test serialization omitted reference borrows; the scratch fixture expected two nodes while system Python generated extra bytecode caches (the observer correctly reported them); and Clippy requested `enumerate` in one test loop. Only test code changed to fix these. Python `-B` makes the synthetic scratch fixture deterministic. No production bounds or deadlines were relaxed.
