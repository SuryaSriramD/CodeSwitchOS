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
