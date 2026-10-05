# Ordinary history export: source checkpoint and validation limits

Status: **implementation checkpoint; not compiled or executed**. No export test,
filesystem fixture, native chooser run, or assembled desktop qualification is
claimed. `rustfmt` and `git diff --check` completed. The shared native/frontend
slot remains reserved by the lead; source is frozen pending review and handoff.

Implementation commits, in order:

- `49d01c3`: fixed-watermark storage pager and durable export coordinator.
- `2d92c26`: bounded candidate scan (including empty matching pages) and truthful
  exact-retry interruption after a core restart.
- `23e0932`: Rust serde golden fixture and durable settled-cancel request identity.
- `1b3db1d`: asynchronous native broker, chooser and initial JSONL directory writer.
  Source review rejected the directory writer's `mkdirat`/`openat` identity gap;
  a replacement directory could be adopted between those calls.
- `bbc4a9f`: registry-to-Store lock ordering across prepare/reserve and
  snapshot/observation, with deterministic interleaving fixtures.
- `5c7a5cf`: lead-owned exact `tar = 0.4.46` dependency and locked resolution.
- Current source replaces directory creation with an exclusive regular tar file;
  source review and execution results remain pending.

## Coverage and portable format

The selected domain is canonical ordinary-chat events, including recovered
journal snapshots already committed to that canonical domain. It traverses all
project candidates at or below one immutable global event sequence; conversation
list, turn list and renderer page limits do not bound this traversal. Each chunk
examines at most eight project candidates plus one lookahead, using the existing
project/sequence index. Nonmatching kinds advance durable progress without
loading their payload. Each matching event is reauthenticated against its
original command, immutable event, and exclusive project inventory attribution.

The preview format is `codeswitchos.ordinary-history.v1`. A new export uses the
request UUID as its operation UUID. Control revision and progress revision are
independent. Only a typed completed Ready seal can select Save. It binds project,
lifecycle generation, watermark, totals, evidence digest, coverage and omissions.
Context/listing APIs expose current project lifecycle metadata without execution
authority. Listing is bounded live UUID-range discovery, **not** a frozen snapshot.
An operation retains its original generation even when listing returns a newer
project generation. A missing inspected request returns null.

The saved uncompressed `.tar` file contains bounded `events-*.jsonl` normalized
members, `objects-*.jsonl` event maps, retained redacted `raw-*.json` members,
one bounded `index-*.jsonl` descriptor member per chunk, and a final small
`manifest.json` member. Only the two tar end blocks follow the manifest. Its
format is `codeswitchos.ordinary-history.tar.v1`; it records the exact preview
seal, counts, the SHA-256 of concatenated index member bytes in ascending chunk
order, and the byte count/hash of the archive prefix before the manifest header.
Each index records member names, payload sizes and hashes. Raw members may repeat
a blob referenced by multiple events; totals distinguish references from output
file counts. Missing/omitted raw evidence and historical source omissions stay
explicit. No raw protocol bytes are reconstructed.

`manifestSha256` and `manifestBytes` describe the JSON manifest member payload.
`writtenBytes` describes the complete regular file, including all member headers,
payloads, 512-byte alignment padding and the two final zero blocks. During a
failure it counts actual bytes written, including an incomplete header or member;
no destructor appends completion bytes. `partCount` counts completed normalized
and event-map members; `retainedBlobFiles` counts completed raw members. Index
members, headers and end blocks contribute bytes but not those domain counts.

There is no aggregate history/export byte cap or aggregate in-memory object list.
Per-event and per-chunk bounds follow the existing canonical append contract;
filesystem writes and verification reads use 64 KiB steps. The small final
manifest is limited to 64 KiB. The golden DTO source and matching Rust assertion
are in `crates/orchestrator/src/chat_export/fixtures/wire-v1.json` and `tests.rs`.
The assertion has **not run**, so its wire agreement remains queued validation.
The golden Saved example is explicitly synthetic DTO data: its `.tar` name,
2,048-byte manifest payload and 10,240-byte archive total illustrate separate
counters, not an actual generated archive or filesystem receipt. Only the
separate native writer fixtures parse real members and check exact accounting.

## Output ownership and interruption

The coordinator durably records the exact Save request before opening a chooser.
Only its newly issued native worker may write. Restored records and exact public
request retries never issue another worker, chooser or output. The broker bounds
active workers to four and reports a missing original worker as Interrupted.
Ready previews remain historical selections; saving one requires a new explicit
request and current project lifecycle validation.

The native chooser accepts a new local `.tar` filename. The writer opens that
exact basename with `O_CREAT | O_EXCL | O_NOFOLLOW` and mode 0600, atomically
receiving the original file descriptor. It never creates or adopts an output
directory. Existing files/directories/symlinks are refused; path replacement
cannot become the held output descriptor. Native owner/core/project lifecycle
fences surround bounded effects. Every write checks original held/path identity
and length; progress includes only actual bytes written. The full prefix is
independently reread and checked against its native rolling digest before final
preparation. No in-memory list grows with the total export.

The final manifest/end blocks are written once after a durable seal intent under
the Store dispatch/lifecycle fence. The prepared file stamp rejects changes
between prefix verification and the start of final append. Before Saved can be
recorded, the original FD independently rereads and compares the exact final
header, JSON manifest, padding and end blocks (at most 67,072 bytes), checking
file identity and timestamps around that bounded read. It does not reread the
complete archive while holding the final Store fence. Member/index/prefix hashes
make subsequent alteration detectable; this does not claim filesystem bytes can
never be changed by another process during or after final writing. The original final effect is consumed even
when writing fails and is never replayed. A filesystem-complete manifest alone
does not establish that the final durable Saved receipt was acknowledged.

Tar header encoding uses the audited upstream `tar` crate version 0.4.46,
`default-features = false`, licensed MIT OR Apache-2.0. Production calls only
`Header::new_ustar`, bounded path/size/metadata setters, `set_cksum` and `as_bytes`;
no `Builder` or extraction runs, and no archive destructor performs hidden writes.
Tests use upstream `Archive` to independently parse members. Upstream provenance:
[crate manifest](https://docs.rs/crate/tar/0.4.46/source/Cargo.toml) and
[header implementation](https://docs.rs/tar/0.4.46/src/tar/header.rs.html).
The lead retained the inspected upstream extracts in
`.firecrawl/tar-header-20261005.md` and `.firecrawl/tar-manifest-20261005.md` in the
integration checkout. Dependency license texts remain with the upstream crate;
release license collection must include its MIT/Apache-2.0 notices and filetime.

Stop, deletion, stale ownership, write failures and unknown replies preserve
partial output. Inspection/listing do not resume writes. Metadata-only worker
outcomes can settle after a deletion fence without reloading canonical text or
restoring output authority. Separately saved exports/backups remain outside
project erasure. Portable contents carry no credential or dispatch restoration
capability and always declare `executionAvailable: false`.

## Queued checks and remaining scope

Source-ready coordinator fixtures cover complete multi-page traversal, late-event
exclusion, exact preview/save/cancel retries, restart discovery, progress versus
control revisions, abandoned chunks, incomplete/changed previews, deletion before
reads/writes/final sealing, and once-only final effects. Storage fixtures cover
bounded sparse/empty windows and 260-event traversal. Native writer fixtures cover
existing file/directory/symlink refusal, replacement immediately after exclusive
creation and between bounded writes, precise partial bytes and no destructor
output after cancellation, streaming more than 24 MiB, independently parsed tar
members, manifest-last output, header/padding/end-block accounting, retained
redaction, changed-prefix detection, same-length final header/manifest/padding/
terminator mutation rejected before Saved, and rejected final-effect replay. None has executed for this export checkpoint.

Required desktop integration remains lead-owned: module declaration,
`DesktopState.chat_exports: ChatExportBroker` initialized with Default, and the six
command registrations (`get_chat_export_context`, `list_chat_export_operations`,
`preview_chat_export`, `save_chat_export`, `inspect_chat_export`,
`cancel_chat_export`). The frontend/API/validation integration is separate and
also needs tests against the actual Rust serde fixture.

EVID-05 remains partial until other supported project domains have typed export
adapters. This initial slice excludes imported provider-history collections,
memory versions, checkpoints outside canonical chat, native terminal/task
journals, repositories, unbackfilled legacy snapshots, events after the frozen
watermark, credentials and executable grants. No schema migration or generic
storage receipt behavior change is included. End-to-end deletion/export races,
native chooser behavior and clean assembled source qualification remain unverified.
