# Original-chain census continuation — reviewed source-only handoff

Dependency: finalized source census ba5a610b. Shared copies are explicitly layered from that edited source where applicable, with root ce8 copies only for the unchanged receipt module. See base-manifest.json. No root/Git/build/test/native jobs or real stores.

Actual same retained driver consumes SourceFactsCollected -> fixed durable range intent -> one full original per step -> OriginalChainCollected. Exact indexed Q chain/P/event schema/private footprint/snapshot and terminal equality; old optional fields omitted; no global survivor/own-control closure, cold resume, activation or cap removal. Write amplification and indivisible bounds are explicit in docs/archive-original-chain-census.md. Root approved one-original page tradeoff.

Nine storage groups + one actual desktop driver group authored, UNRUN. Source rustfmt parsed. Root production/fixtures, execution detailed storage proof, and release Stage/Recipe/retained-driver reviews clear within their stated scope; no runtime qualification. Existing source-census tests remain unchanged except additive child registration. The new group is registered below that original fixture, avoiding any independent fake migration setup.

Selectors for root only (not executed):
- `ordinary_archive::migration::census::tests::originals_tests::`
- Whole `ordinary_archive::migration::census::tests::` for prior source compatibility.
- `direct_chat::archive_codec::domain_backfill::driver::source_tests::same_original_driver_continues_into_durable_q_range_without_new_activity_owner`
- Existing `execution_receipts`/continuity cohort after compilation as appropriate; no production validator changed.

Patch SHA256: b6953fc5b75b0de6a3babaee385153fc79ae75151f3a83da98191793d2ce7d76
Manifest SHA256: f78416bcf0c671009a6945a6cc64fc982dab989ae415a41d2129e7f7c10b05b8

Separate integration dependency: native90 visibility-only repair b33a4448 exposes the unchanged inventory ownership helper to the census sibling. It is not folded into the reviewed Q-chain patch. No migration/schema/activation or global completeness change.
