# Remaining primary/index authentication after candidate B

This is a conditional source audit for Step 1 / BASE-03. Candidate B is integrated and native143 is running. No implementation, root-source edit, Cargo run or timing measurement was performed. Do not implement this proposal unless native143 still demonstrates insufficient performance under the original predicate.

## Confirmed repeated work

The revision-one paths in `execution_receipts_experiment_intent.rs:138,229`, `execution_receipts_experiment_positive.rs:185,246` and `execution_receipts_experiment_restricted.rs:148,254` authenticate the primary, then call the original-companion helper for the fixed index. Both enter `authenticate_write` with the same connection, command and aggregate charge callback. Only the selected write and expected value change.

Each second call repeats these operations:

- `original_charged`: bounded public original and event-row reads, event parsing, size accounting and original serialization. The outer fixed reader also reads the original separately; that additional overlap is outside this proposed change.
- Anchor preflight and `anchor`: `fixed` authenticates both the exact original and current anchor projection through inventory, compares them, authenticates the anchor, validates membership metadata and hashes its contents.
- Q preflight, authenticated exact inventory lookup, ownership/no-event checks, receipt authentication/reference validation, original fingerprint/content binding and another hash of the original.
- Footprint preflight and `footprint::read`: `fixed` authenticates both original and current private footprint, then validates the entire bounded, ordered write set, exactly one primary, every write's shape and revision progression, and its execution-content relation. `validate_original` parses/hashes the public original again.
- Optional private execution-content authentication, or the explicit absence probes across commands, projections and inventory. Valid experiment receipts have unchanged execution before/after state, so their normal path is the absence probes. Do not claim that private content decoding is a measured cost for these valid records.
- Final interruption check. The selected-write comparison itself is necessary twice: primary and index are distinct obligations.

These are structurally repeated operations, not measured SQL, crypto or elapsed-time counts. Candidate A's counters count direct Q lookup sites only. Candidate B removed the duplicated intent dependency inside a restricted read; it did not remove the primary/index repetition within that one remaining intent read.

For present originals, the current direct complete-helper call counts, including nested dependencies, are:

| Reader | Current B count | Count after an intent-one-only combined helper |
| --- | ---: | ---: |
| Intent 1 | 2 | 1 |
| Intent 2 | 1 | 1 |
| Positive 1 | 4 | 3 |
| Positive 2 | 3 | 2 |
| Restricted 1 | 5 | 4 |
| Restricted 2 | 4 | 3 |

Every positive original authenticates intent one. Every restricted original authenticates positive two plus that same intent one through B's closed dependency reader. Thus the intent-one case is the smallest useful next target. Positive-one and restricted-one index duplication can remain unchanged while measuring it; no broad proof cache is required.

## Minimal closed API

If further correction is necessary, first add one private, intent-one-specific combined authentication entry point. It accepts the existing transaction's internal connection, key, experiment UUID, exact primary projection and the original aggregate charge callback. It derives the canonical intent primary, command revision one and index key internally; it does not accept arbitrary write keys, an optional companion, caller evidence or a retained proof. Its only result is the authenticated historical Q needed by the existing fixed recipe checks.

Inside that single invocation, authenticate the original, anchor, Q, complete footprint and content/absence once. Validate the primary exactly as today. Derive the required index projection from the exact primary's request command UUID, attempt UUID and binding digest, then require its protected footprint write to be non-primary, revision one and equal in value digest. Preserve all current field validation in the fixed intent reader; moving index derivation earlier must not remove those checks. Return the receipt only after both selected-write checks, all whole-footprint/content checks and the final `charge(0)` succeed.

A private proof structure may simplify this function internally, but it must not escape the original-companion module or invocation, accept input from another read, or acquire Clone/Serde/storage behavior. This avoids a transaction-lifetime proof API. The actual existing callers remain inside their Deferred transactions; the internal connection is borrowed from that transaction and no statement outside it supplies proof. Existing general primary/companion wrappers remain available and retain their full independent authentication for other consumers. Do not rewrite all readers or widen this into arbitrary selected-write batches.

In the intent-one fixed reader, replace only its primary helper plus later companion helper with that one closed operation. Preserve its expected index in the guarded recipe and all later inventory checks. Intent two, positive's own primary/index and restricted's own primary/index remain unchanged for the first measurement. Source/first-error ordering may change when the companion is checked earlier; document it and require every formerly rejected case to remain rejected.

## Boundaries that must remain intact

- A complete authenticated footprint is not equivalent to checking only two entries. Retain its reference authentication, original/current private-head equality, ownership, bounded count, ordering/uniqueness, primary count, all write shapes and execution-content constraints, including unrelated footprint entries.
- The helper's historical selected-index comparison is not the later public-index inventory proof. Preserve `inventory::census_relations::authenticate` for declared command/event/index records and their exact resource relations, the expected inventory object and original guarded fingerprint. Legacy history behavior remains distinct; do not add an inventory fallback or infer absent content is unused authority.
- Keep charges for every retained read/decode and aggregate limits unchanged. Only charges attributable solely to an eliminated read can disappear. Bound any retained internal footprint and derived index; do not retain a larger projection merely to save reads. The final charge after both selected checks is mandatory even when index validation performs no new I/O.
- The outer source stamp, scope restoration and original Stop/deadline checks remain unchanged. No proof survives the lower read or a transport boundary. Historical Q and footprint values do not establish currentness, source absence, a free request identity, or execution authority.

## Evidence required before integration

Use exact helper counters to demonstrate intent-one's primary/index chain runs once per invocation and repeats on the next invocation, including standalone positive and restricted consumers. Preserve existing original/Q/anchor/footprint/content/index corruption assertions. Add focused cases for a coherent wrong or omitted index recipe, a changed public index inventory record, a damaged unrelated footprint entry, and corruption between successful calls. Retain zero-write assertions.

Reject at the final combined helper charge and under a budget that fits each portion separately but not their retained aggregate. Exercise unchanged same/external-connection source-change, Stop and deadline cases. Measure the original no-outer-EOF case and positive prerequisite without changing timeouts or scheduling heartbeats. Runtime benefit is unknown; native143 may make this proposal unnecessary.

No implementation is included. Parent owns the acceptance decision and Progress.md entry.
