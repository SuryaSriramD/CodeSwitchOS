# Retained output child integration — 2026-10-12

This source increment joins genuine retained native output to the existing archived
child save path. It does not activate archive startup or qualify a provider.

The original Send must retain the same batch, native process, fully written first
input frame, native session/run, exact working-copy root and durable native
transport receipt before a parser can interpret output. The desktop worker calls
the parser after transport receipt publication. The current production worker
still holds user input; stopped, unwritten input produces no provider-turn binding.

The bounded parser keeps complete frame and effect ordinals until the exact child
finishes. Evidence command/source UUIDs derive from the original request, batch
sequence, frame/effect ordinal and complete source bytes. Each child follows the
existing durable outbox descriptor, original archive publication, native bookkeeping,
authenticated reload and cache replacement path. Recovery resumes the retained
child before parsing new input. A durable pending outbox descriptor remains pending;
it is not represented as canonical delivery.

Codex completed-item mapping is shared with the live provider loop. Command exits
and file changes remain provider claims. Session/turn mismatches refuse; requests,
unknown effects and completed command/file claims retain unresolved fences. Partial
framing carry remains in the original parser, and terminal truncated frames refuse.
No raw batch ACK/release or run/writer settlement is added here.

The parser reserves 1 MiB in the existing shared pending budget before installation.
It accounts retained Vec/queue/decoder/string/path storage and slice framing
expansion. A non-Value serde visitor charges source scratch and conservative node
expansion before constructing a JSON tree. Oversized or failed parsing retains the
original raw allocation and interrupts that parser.

Source review by Connections found and closed pre-decoding node amplification and
wrong working-copy root concerns. The pure live reducer extraction was reviewed
for behavior parity. Rustfmt and diff checks passed; no Cargo/native tests were run
in this specialist checkout. Root owns the frozen integrated native run.

Focused selectors for the integrated candidate:

- `direct_chat::provider::codex_item::tests::`
- `direct_chat::archive_codec::output::tests::` (confirm the actual module path in the candidate)
- existing archive effects/runtime/worker test groups
- `ordinary_history::append::send_origin::startup::tests::output_tests::`

Further work: sealed native frame coverage and exact child-delivery settlement must
join a batch ACK before another batch can be consumed; unresolved tools/requests,
Claude consumer parity and genuine runtime/Responses qualification remain gates.
