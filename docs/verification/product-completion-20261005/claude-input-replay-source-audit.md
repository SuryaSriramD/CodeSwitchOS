# Claude exact-input replay and first-error review

Source base: `4835321db4c64ee296a649987074abdb96612897`. This is a source review and focused repair, not installed acceptance.

## Installed evidence and remaining uncertainty

The lead's first Claude attempt against candidate `4835321` stopped with “Claude did not acknowledge the exact user input. Its delivery cannot be replayed safely.” The writer remained fenced. The lead exported the original attempt to `/private/tmp/codeswitch-export-ui-20261005/claude-4835321-attempt1.codeswitch-history.tar` and reported five lifecycle events: user message, accepted native input, running, completed input write with acknowledgment unestablished, and interrupted. No raw protocol observation, native session ID or effective model was retained. Thus the replay-content defect below is **not established as this installed failure's cause**. No original input was retried or replayed during this investigation.

## Pinned local official runtime evidence

Read-only inspection of the official installed executable `/Users/suryasriramduvvuri/.local/share/claude/versions/2.1.283` found:

- Version: Claude Code **2.1.283**, 225,036,032 bytes.
- SHA-256: `d8cb1e5c79684cc12a8bfc813e3a2073406921b6245744b3009be3ab5651d21e`.
- The replay selection/emitter around byte offsets **198931289–198931852** (`qh` / `jh` / `Vh`) returns the retained user `message`, original UUID, current session ID, null parent tool ID and `isReplay: true`.
- The first-turn replay source is the messages returned from `processUserInput` (`RXe`), selected at **198955394**; it is not a byte-for-byte copy of the inbound JSON envelope. `ke` at **186669530** retains its supplied content as either string or content blocks. Original input identity must still be compared after the narrowly supported representation conversion.
- The duplicate-input replay path around **199189421** retains the original input UUID, current session and root parent. It is evidence of receipt, not authority to repeat a tool or inference.
- A tentative unsupported `sdk_status` hypothesis was checked and rejected for the inspected print path: `cg` at **198855137** emits `system/status`, which this adapter already accepts. No progress allowlist expansion is justified by this review.

Only the executable was read; it was not launched. No credentials, provider account/configuration files or unrelated conversation history were inspected.

## Concrete source defects and narrow repair

`apps/desktop/src-tauri/src/direct_chat_claude.rs` previously accepted an input replay only when `message.content` directly equaled the prompt string. In contrast, the existing `crates/providers/src/session/claude.rs` contract already accepts a string or exactly one text block with identical text. The desktop adapter now uses the same bounded representation rule, while explicitly requiring the original fully written input frame, exact input UUID and session ID, user role, `isReplay: true`, and absent/null tool parent. It does not trim, join blocks, stringify values, or accept additional/mixed content. Exact duplicate receipts emit one delivery acknowledgment; conflicting content remains an error. Raw user evidence is still delivered to the durable observation callback before normalized acknowledgment.

The adapter also previously overwrote an earlier execution/protocol error when acknowledgment was absent, and could overwrite it again for an incomplete final JSON frame. Those fallback errors now fill only an empty error slot. This exposes the first known failure without treating an uncertain delivery as retryable or releasing its writer.

## Validation scope

Added source regressions cover exact string and one-block forms, original full-write gating, wrong/missing identity fields, root/tool ownership, changed/mixed/additional blocks, exact duplicate receipts, raw-before-normalized delivery, missing acknowledgment, and preserving an earlier protocol error even when the decoder also retains a partial frame. The three desktop synthetic Claude fixtures (adapter transport, provider acceptance and profile selection) now include the official replay metadata instead of echoing the bare inbound frame.

Peer source review, native test execution and a new installed journey are recorded separately by the integration lead. This document does not claim those checks passed. The failed installed attempt and its uncertain original request remain retained.

## Follow-up: unsupported progress and queued-command lifecycle

The lead's fresh candidate `8ba72de` retained the previously masked first failure: `Claude returned unsupported progress`. This identifies the desktop adapter's default parsed-JSON branch; it does not identify the exact failed frame. The original failed request remains fenced and was not replayed for this investigation.

The same pinned official executable contains an explicit `command_lifecycle` schema at byte **177581786**: exactly `type`, `command_uuid`, `state`, `uuid` and `session_id`. The state enum is `queued`, `started`, `completed`, `cancelled`, `discarded`, `refused`. `command_uuid` identifies the inbound message or provider-owned command; `uuid` is the distinct event identity. The local-IO forwarder `uP` at **199025917** emits these fields and is installed through `cP` at **199050823**. Intake at **198783444** emits `queued`; batch start at **198772511** emits `started`. These frames can precede the normal user replay and system initialization. The selected local print/stream-JSON transport therefore has a concrete unhandled upstream variant, although the observed installed frame remains unknown until a repaired journey retains it.

The schema caveats at **177583786** are material: `completed` is about the consuming turn ending, not result delivery; it can describe deferred work; it can arrive before or after the result; some control/internal commands have no corresponding `started` event. None of these states establishes an input echo, actual shell exit, settled effects, permission, writer release, safe retry or provider session creation.

The narrowly scoped correction validates this five-field shape, required command/event UUIDs, exact expected session and the six pinned states, then sends the original validated JSON only through the existing redacted canonical `ProtocolObservation` path. Foreign command UUIDs are retained as metadata and receive no correlation or authority. There is no new normalized status, input acknowledgment, session, command receipt or completion derived from lifecycle frames. All other unsupported frame kinds still fail closed. Their diagnostic includes only nonempty ASCII type/subtype identifiers of at most 64 bytes matching `[A-Za-z0-9_.-]`, or fixed missing/non-string/invalid labels. Valid identifiers also pass the existing known-credential-pattern screen, with recognized values replaced by a fixed redacted label; bodies, sessions and request IDs are excluded. This bounded screen is not a claim of general secret detection.

Focused source regressions cover early own queued/started/completed and foreign refused metadata, real replay/result still required, terminal lifecycle with absent real evidence remaining unsettled, invalid identity/state/extended shapes, and bounded diagnostic redaction. Native test results and installed acceptance are separate lead-owned evidence; source compatibility is not proof of the failed installed frame or product qualification.


Focused validation of source commit `3bc3b44ea3ccd3cbc85f1a18e14ddf6158623a75` completed on 2026-10-05: the exact Claude adapter library module ran **16 passed, 0 failed, 1 ignored**, with 528 unrelated tests filtered out (12.79 seconds fixture execution). The ignored case requires a signed-in live provider and was not run; the additional binary target selected no tests. The command, original output and SHA-256 identities are retained in `claude-command-lifecycle-focused-3bc3b44.json` and its referenced log. Peer source review found no blocker before this run. This focused result does not qualify the installed app or establish the original unsupported frame's identity.
