# Next consumed census lane: exact original continuity range

Proposal for root review; source-only, no code or jobs yet. It layers after source-census patch ba5a610b and reuses the same actual retained driver/Store owner. The global inventory/orphan/own-control relation closure remains incomplete.

## Actual gap and chosen finite source

`execution_receipts_observation::capture` reconstructs every protected Q transition, original P, event set and private footprint into lifetime sets and vectors. Its 4096-transition bound is still a full-pass bound. `commands_projection_revision` already supports indexed exact Q revision seeks. The next lane will consume this real authenticated transition stream, not introduce a raw rowid/count/high-watermark authority or a second native owner.

After the original source lane reaches SourceFactsCollected, the next actual step captures the exact existing anchor and terminal Q under the same checked connection/stamp. Before reading any range page, it publishes a new fixed original stage intent on the same census-run primary. This intent records anchor kind/digest/baseline, exact terminal Q command/sequence/digest/after-state/event boundary, and the prior source-page commitment. The native publication UUID and full recipe are retained before SQL. The cut is immutable original evidence; a saved cut is never a native resume capability.

## Page operation

The existing driver continues stepping this same owner. Each page reads at most 64 contiguous Q revisions (output <=256 KiB), selected with the existing indexed projection/revision seek. An exact revision must have exactly one original; gaps, duplicate revision records and malformed results refuse. Every access is precharged under the existing five-second/32 MiB per-step budget; the indivisible original/commit limits remain unchanged. Byte-limit failure never becomes a successful truncated item.

For each selected Q, authenticate its original inventory/MAC, exact anchor, sequence and previous digest; authenticate the bound original P, full SQL event schema, protected private footprint and any changed execution snapshot. Validate before/after continuity and nondecreasing event boundary. Persist only compact exact commitments and counts, with a role discriminator and previous page digest. Private source bodies, paths and project-owned names are not copied into application-owned pages. No original inventory ownership is invented for a legacy P: a Q-protected body commitment and public inventory ownership are distinct later relations.

The final range cursor must match the captured terminal Q command, sequence, digest, state and event boundary exactly. The stage reports OriginalChainCollected only. An empty chain retains the exact anchor baseline and is not FreshComplete. A LegacyUnproven anchor remains LegacyUnproven even if every later Q verifies.

## Writes, schema9 and incomplete relations

Use only already reserved census-run, census-page and archive-census command names. No events, tables, indices or schema version. Optional range-intent/cursor and page fields are omitted from prior source-only records so old serialized bytes remain unchanged. Older strict census readers reject the additional fields; the old full accounting path continues to block unknown census controls. A distinct typed page role prevents a source-fact page being interpreted as an original-chain page.

The input cut includes all source-census originals that preceded it. Later range-control writes are outside that selected historical cut but remain real protected obligations. This lane does not exempt them or any namespace from global coverage. The same original stamp advances only after the fixed known successful own write; unrelated writes interrupt. Receipt recovery stays ahead of private source reads, preserves the same publication identity and never remints after an uncertain attempt.

Command/inventory/commit/head/event/outbox/Q/private-only orphan union scans, baseline membership, original-to-relation membership and complete own-control suffix accounting remain required. A valid sequence chain alone never proves that an extra orphan does not exist elsewhere. No existing bounded global census, backfill completion predicate, activation gate or cap is removed.

Cold inspection authenticates exact intent/current page as before and reports Revalidating. No write-resume method is added: completed ranges and own-write membership must first be rechecked against all retained surfaces in a later lane. Serialized SQL row limits and saved receipt counts are never used as proof of unchanged membership.

## Exact source scope

New private storage children: `execution_receipts_census_range.rs` for charged original chain facts/boundary and `ordinary_archive_census_originals.rs` plus joined tests. Narrow separate copies of census run/pages/proof integrate the phase, one pending recipe and current original recovery; native/desktop continue through the existing source-census mode, with explicit actual driver tests. No release/provider/Skills changes. Any necessary contract expansion beyond the three reserved names returns to root first.

## Authored regression plan (not executions)

- Multiple real protected originals/page boundaries use one original driver and retain exact ordered P/Q/footprint commitments; source-only old bytes stay identical when optional fields are absent.
- New stage intent precedes first page; exact committed/lost-ACK recovery does not reread missing private sources or start another publication.
- Missing/changed Q, P, event schema, footprint/private snapshot, duplicate/gapped revision and terminal/cursor mismatch refuse without advancing the original cursor.
- Later range-control Qs remain outside the selected cut and explicitly unclosed; unrelated same/other-connection writes interrupt even behind the current cursor.
- Actual repeated original/proof reads share the budget and small-budget refusals precede decoding; existing limits/deadlines are unchanged.
- Cold status stays Revalidating and a legacy anchor never upgrades; existing census still blocks every new control record.
- Actual native/desktop step continuation proves no second slot/ticket/owner is minted and current Core/resource/collection checks still guard admission and each step.
