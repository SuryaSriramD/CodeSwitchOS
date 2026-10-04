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
- `1b3db1d`: asynchronous native broker, chooser and exclusive JSONL bundle writer.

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

The saved directory contains bounded `events-*.jsonl` normalized parts,
`objects-*.jsonl` event/file maps, retained redacted `raw-*.json` objects, a streamed
`parts.jsonl` hash/size index and a final small `manifest.json`. The latter records
format `codeswitchos.ordinary-history.bundle.v1`, the exact preview seal and index
hash. Raw files may repeat a blob referenced by multiple events; totals distinguish
references from output file counts. Missing/omitted raw evidence and historical
source omissions stay explicit. No raw protocol bytes are reconstructed.

There is no aggregate history/export byte cap or aggregate in-memory object list.
Per-event and per-chunk bounds follow the existing canonical append contract;
filesystem writes and verification reads use 64 KiB steps. The small final
manifest is limited to 64 KiB. The golden DTO source and matching Rust assertion
are in `crates/orchestrator/src/chat_export/fixtures/wire-v1.json` and `tests.rs`.
The assertion has **not run**, so its wire agreement remains queued validation.

## Output ownership and interruption

The coordinator durably records the exact Save request before opening a chooser.
Only its newly issued native worker may write. Restored records and exact public
request retries never issue another worker, chooser or output. The broker bounds
active workers to four and reports a missing original worker as Interrupted.
Ready previews remain historical selections; saving one requires a new explicit
request and current project lifecycle validation.

The native chooser accepts a new local bundle name. The writer holds original
parent/directory/file descriptors, creates a private directory/files exclusively,
and refuses preexisting destinations and symlinks. It revalidates current native
owner/core/project lifecycle around bounded effects, verifies file hashes and
identities, and syncs parts before advancing progress. It streams final file
verification from the disk index. The final manifest is created once, after a
durable seal intent, under the Store dispatch/lifecycle fence. It cannot be
reissued after an unknown final reply. A filesystem-complete manifest alone does
not establish that the final durable Saved receipt was acknowledged.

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
existing file/directory/symlink refusal, precise partial bytes after a fence stops
writing, streaming more than 24 MiB, manifest-last output, retained redaction and
altered original-part detection. None has executed for this export checkpoint.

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
