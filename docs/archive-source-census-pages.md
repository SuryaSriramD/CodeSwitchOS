# Authenticated source-page census lane

This is the first staged lane consumed by the existing native historical backfill driver. It does not replace the remaining global census or close archive activation, native all-writer coverage, complete historical backfill, bootstrap scaling, or lifetime-cap removal.

The source mode of `OriginBackfillDriver` uses the existing ArchiveBackfill admission and exact original Resources. A one-shot slot is installed in Resources before native opening; the ledger retains the actual operation independently of a lost adapter. The empty slot is locked before native opening, and the returned original is stored before fallible ledger postchecks; poison cannot drop a successfully opened run out of custody. One application-wide source slot prevents another project from bypassing the retained cache. Slot -> ledger is the only nested order; no ledger lock crosses Store work. Service/Core/blob and paired application leases stay retained. No serialized cursor creates this owner, and no completion retires it.

The storage run fixes its run UUID and initial publication UUID before writing. Its first step durably publishes an intent under `ordinary.archive.v1.census-run.<epoch>.<run>`. The immutable boundary binds the exact protected freeze, completed identity checkpoint, optional body checkpoint and request-root identity, plus source count/chain. Each fixed selected primary and the original command carrying the current request-root event require exact original P/Q, schema, full private footprint and any changed execution snapshot. Historical primary proofs do not require their original to remain the current head. Retained outbox inputs also reauthenticate their existing inventoried original; their saved source observation never replaces a missing original inventory binding. No baseline fallback or global continuity qualification is inferred.

One original source is loaded in 512 KiB slices under the original connection stamp. Its complete observed hash must match before parsing. One bounded locator index is reused across pages. Each page holds at most 64 closed facts and 256 KiB, with source receipt, ordinal range and previous page digest. Facts contain commitments rather than source titles, bodies, paths or native capabilities. They are not blob ownership/cleanup evidence. The actual source is rehashed in slices before its completed cursor advances. Page and progress publish atomically under the fixed original recipe, recorded source guards and current dispatch.

Each step retains a single pending recipe before SQL. An attempted step first authenticates its exact original receipt, even if private source bytes are gone. Missing/corrupt/ambiguous originals never result in apply, fresh IDs or source reconstruction. Only the known successful own transaction advances the connection's total-change stamp; unrelated writes interrupt. Rollback, unwind and unconfirmed outcomes remain recovery obligations.

The manual per-step inspected-read limit remains 32 MiB and five seconds. It precharges selected metadata and source slices before allocation and repeated accesses pay again. Nested root, activation, body, freeze and identity readers receive separate same-snapshot preflights; orphan visible heads are charged before refusal. The three bounded 4096-byte root metadata values are conservatively reserved per root call, while its exact original/inventory rows are measured separately; write/PQ/private-footprint preflight remains the existing commit-engine limit. The read-only evidence scope's 1 MiB SQLite row limit is not installed across these control writes or legacy rows. Deadline checks withhold late results; they do not preempt Rust parsing. The original 16 MiB source ceiling and existing bounded source index remain; a source shape whose parse/index or page selection exceeds the aggregate/time bound refuses conservatively. This source-only increment is not a measured performance or all-input completion result.

Cold inspection authenticates original intent and latest original/page and only returns `Revalidating`. It exposes no write-resume handle. A separate `reopen_archive_source_census` native owner now supports source and immutable original-chain stages: every exact original is read in revision order, its complete P/Q/private footprint and page companion are authenticated, and every saved source page is regenerated from reloaded source bytes. Source completion markers require a fresh sliced source hash. Recovery steps write nothing and reject any same-connection or external change after reopening. Only matching the exact retained head allows the next normal census-control step; no saved page is applied again. Visited original-chain pages are re-read through their historical Q cut and compared with their exact saved facts, before any new census publication is admitted. Runs that entered mutable command surfaces or later global ranges remain explicitly unavailable until those cuts and the moving own-control suffix have complete revalidation. Completing source facts returns `SourceFactsCollected`, never `CompleteHistoricalCoverage`. Full range verification, immutable inventory/Q/private streams, orphan joins, publication/domain relations and native consumers remain necessary. Saved last-page metadata alone is not proof that prior pages survived.

Schema9 compatibility: the reserved run/page names and `archive-census:<run>:<publication>` commands use existing inventoried projections/commands, same commit P/Q/private footprint and existing writer fences. No table/index/event/schema version is added. This lane does not exclude its controls from the old full census: current and older schema9 readers classify unknown archive records as blockers (or refuse their existing bound), so pages cannot silently disappear from coverage. Future own-control exclusion requires complete authenticated original membership and both-direction orphan checks. Other newly reserved namespaces, including external connection/action records, get no prefix exemption.

Validation status: source authored and rustfmt parsed only. No build, tests, real-store operation or activation was run. Scoped source reviews are clear: execution reviewed storage originals, recipes and charge ordering; release reviewed native/desktop custody; root independently reviewed the limited source-fact contract. This remains uncompiled and unrun. Shared registration changes must receive rustfmt normalization in the composed temporary tree, particularly the multiline storage re-export and native Resources declaration. Twelve storage and five actual desktop driver fixture groups cover intent order, multiple pages/index reuse, old-census blockers, lost intent/page ACK, missing P/Q/footprint/schema, original rollback identity, source/stamp drift, actual repeated root/slice and orphan-head read charging, pre-open slot poison/failed postcheck custody, cold revalidation, admission closure, Core revocation and lost native custody.

## Source-stage cold continuation increment (2026-10-12)

The coordinator and actual desktop `OriginBackfillDriver` now consume the same retained recovery run. The existing app-wide source slot is spent before opening, captures the recovered owner before fallible postchecks, and retains it after loss of the caller. Reusing a run locator in the old ledger cannot bypass its original ownership fence. A replacement native ledger supplies current Service/Core/blob/application-lease custody and performs scope checks before and after each bounded step. No startup activation or renderer authority path is added.

New regressions cover cold intent, partial and completed source pages; exact lost-ACK publication recovery; missing earlier originals, private footprints and page companions; changed source bytes; both kinds of connection drift; wrong project/epoch/run; refusal of later unsupported ranges; and actual desktop custody through cold continuation. The change is source-reviewed/rustfmt-parsed only until the central integration batch runs. Selectors: `ordinary_archive::migration::census::tests::recovery_tests::` and `direct_chat::archive_codec::domain_backfill_driver::source_tests::actual_cold_driver_revalidates_original_pages_before_continuing_and_retains_its_native_fence`. Schema remains 9. This does not qualify full cold archive activation, global closure, physical orphan cleanup, installed scaling, or lifetime-cap removal.

## Immutable original-chain cold continuation

Cold recovery additionally revalidates the original-chain stage intent and every previously visited Q/P/private-footprint fact against the native captured historical cut. Stage links, before/after cursors, page digests, original source digest, receipt sequence and all facts must match exactly. The stage intent itself contains no visited range facts; the next actual range read authenticates its historical terminal and anchor. Recovery continues to perform zero writes until it reaches the exact retained head. A completed immutable range permits continuation into a newly captured command-surface stage, not automatic acceptance of any old mutable cut.

Two further storage regression groups cover cold original-chain intent/partial/complete pages and a missing previously visited private witness. The actual desktop driver regression repeats a saved original-chain page before advancing the same native run and retaining the resource fence. Central compilation/tests are still required; no specialist Cargo jobs were run. The existing unsupported-range regression now selects command surfaces, the first unsupported stage. No deadline, original equality or refusal assertion was removed.

### Census v2 native restart checkpoint

Fresh census run records use local format 2; database schema remains 9 and the
same run/page family is retained. Optional `resume` fields are absent from v1
recipes, preserving their original serialized fingerprints. A native current
Core startup can be inserted only as one exact protected Q successor of the
retained census head. The coordinator supplies its actual Core instance and
generation; storage rechecks the current execution snapshot, original beginCore
digest, exact startup event and private P/Q witnesses. Every v2 saved census
transition must be an immediate Q successor, with that one startup accounted
for only by its checkpoint. Unrelated intervening protected writes refuse.

After read-only page revalidation, the original run retains one fresh checkpoint
recipe guarded by the exact current execution revision. It is committed through
the normal original-intent/lost-ack path; it advances no stage cursor and does
not restore an old native owner. The actual desktop path includes a genuine
`begin_execution_lifecycle` regression. Storage cases cover wrong current Core,
an intervening writer before/after startup, missing private startup proof,
checkpoint lost acknowledgment and another cold read, plus v1 recipe retention.
These additions were source-reviewed and formatted; central native execution is
pending. This checkpoint proves the exact native Q interval, not physical
post-cut survivor completeness. Mutable ranges, global closure, physical orphan
inventory and archive activation remain separate unfinished gates.

### V2 command-surface cold continuation

New v2 command-surface cuts seal the exact inventory rows for the current census
run, continuity head and (when present) execution aggregate. These bounded saved
rows preserve original page digests when those exact native controls advance.
Revalidation merges their original coordinates into the physical traversal and
rejects an unrelated locator occupying a saved coordinate. It regenerates each
saved page with its original batch size and repeats every typed adapter read.
Older mutable cuts without this v2 cut data remain explicitly unavailable.

The same cut records a fixed physical lower boundary for commands, inventory
commits/records/references, projections, events, outbox and logical search. Cold
recovery captures one upper boundary under its native connection fence and then
reads one survivor per step. Public inventory and P/Q/private evidence must
resolve every selected survivor to a strictly post-cut original. The enclosing
reader accepts only an exact already-revalidated same-run census original or
its precise checkpointed Core startup. Reserved-looking orphan rows, relocated
old originals, unrelated publications and newly added resource references
refuse. Core outbox/search rows must also match their exact native event.

This consumes the existing native coordinator/desktop recovery path. Tests retain
original stage counters until read-only revalidation and suffix inspection are
complete, then publish the same run's Core checkpoint before the next page.
Native custody remains held. No generic callbacks, schema migration or writer
activation were added. Event/projection/search/request-stage cold revalidation,
complete global ownership, filesystem orphan inventory and archive activation
remain unfinished. Formatting and source checks passed; central native tests
remain pending.

### Retained physical-directory observations

The same coordinator and desktop driver now continue after reverse request
relations into the actual retained blob directory. A native directory descriptor
and an exclusive `fdopendir` iterator bind traversal to the opened directory.
Named and held directory identity are checked around each bounded step. One
canonical child is inspected with no-follow metadata and `openat`; symlinks,
pipes, directories, foreign ownership and hard links cannot become authenticated
content. Ciphertext at most 8 MiB is precharged and authenticated with the actual
application key and filename hash. In-place change during that read refuses.
Unknown names, malformed/authentication-failed envelopes and oversized objects
are explicit protected observations; names appear only as digests.

Each directory entry, each indexed positive owner relation, each unresolved
ownership summary and the terminal observation is a separate original durable
census page. The exact resource row is matched to its original inventory and
P/Q/private proof. Shared ownership is retained. An exhausted public reference
index is **not** a global absence proof: untracked legacy ownership can remain,
and every physical entry therefore stays unresolved for deletion. Completion
reports observations only; it grants no cleanup, activation or writer authority.
Directory identity does not make all previously observed children immutable.
A future cleanup preview must freshly authenticate its exact physical objects
and complete ownership coverage. Physical-stage cold resume remains unavailable.

Optional fields preserve earlier original census recipe bytes. No schema, root
format, new namespace or extra execution path was added. Tests cover real
ciphertext, unreferenced and shared entries, corruption, hard links/symlinks/FIFO,
wrong keys, directory replacement and drift, precharge, exact indexed provenance,
original lost acknowledgments, and actual desktop custody through the new stage.
Selectors: `blobs::inventory::tests::`,
`ordinary_archive::migration::census::tests::file_tests::`, and the existing
`direct_chat::archive_codec::domain_backfill_driver::source_tests::` cohort.
This increment is formatted/source-reviewed only until central native validation;
full ownership closure, cleanup and archive activation remain open.
