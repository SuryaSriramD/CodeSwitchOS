# Projection, resources and logical search census

The retained native source census now continues through projection/resource relations and logical event-search relations. These stages follow the existing command and event stages on the original native operation. They use schema 9's existing authenticated command, companion projection and receipt machinery; no new table or migration number is introduced. The new optional stage/page fields are omitted from old serialized records.

Projection/resource collection traverses three unfiltered physical ranges: projections, inventory records and resource references. Each relation authenticates its original command, protected receipt and private footprint, validates exact current record bytes and inventory attribution, and compares both directions of the original resource set (at most 516 references). Shared attribution stays shared. Replacing a current projection legitimately replaces only its current resource references; historical command and event references remain independently checked. An event record ID must be a canonical positive integer before a SQLite lookup, preventing aliases such as `01` from referring to event `1`.

The current census-run projection and continuity head move when the census writes its next page. Only these two exact locators receive explicit `ownControlPending` facts, after authenticating the current original, private footprint, current continuity head and empty own-resource set. Captured inventory rows for these exact locators remain represented even if their normal replacement moves the row outside the initial physical range. No reserved prefix grants this treatment. Storage-generated anchor, protected receipt, footprint and snapshot records are matched to their exact native identities and authenticated with their unchanged empty-event/application-inventory recipe; no fictitious recursive receipt is expected. Baseline controls additionally prove exact membership in the anchor’s immutable 64-way tree. Every visited baseline branch checks its bounded immediate children, so missing expected child records refuse rather than vanish from the physical scan. Transplanted pages with valid local inventory still fail anchor membership. Legacy anchor status remains `LegacyUnproven`; locked pre-upgrade membership does not create native execution provenance. Other unresolved private membership remains explicit `privateControlPending` facts, never completed coverage.

Logical search collection traverses both all events and all logical FTS rows. It requires exact equality of project, kind and saved payload bytes, then authenticates the original event, its schema and ordinal, public ownership, protected receipt and private footprint. Missing counterparts stay blockers; changed claimed proof refuses the step. This does not establish FTS posting-index recall, ranking correctness, source blob reachability or missing historical transcript contents.

Each step retains the existing five-second/32 MiB budget, charges repeated proof reads, and publishes its page as an authenticated companion of the original run update. Lost replies recover that exact original receipt before inspecting changed sources. Physical signed row IDs only bound work on the retained connection. They are not portable cursors or absence evidence.

## Validation and remaining work

Store-backed regressions cover shared resources, legitimate projection replacement, missing and changed rows, forged references, canonical event identity, moving own heads, historical identity recovery, search equality, signed orphan rows, bounds and real lost-acknowledgment transitions. A desktop regression carries one actual native driver through both stages without releasing its original owner. These tests are authored here; their exact candidate run is recorded separately by integration.

Cold inspection still reports `Revalidating`; these stages do not activate the archive or remove a lifetime cap. Remaining closure work is the protected/Q/private/baseline union, typed source/body and physical blob adapters, cross-stream closure plus the exact own-control suffix, bounded cold revalidation/resumption and a real all-writer/provider freeze. Optimized and installed 10,000-event setup/write/read/cold-recovery measurements remain acceptance requirements.

## Per-original native archive adapters

The retained command-surface driver now adds an optional typed adapter fact to
its existing immutable page. It rereads the selected physical original and
its original P/Q/private footprint under the same captured cut and byte/time
budget. It records a narrow exclusion only when the actual write set has no
archive/journal/outbox namespace and the original event set has no archive
publication event. This does not classify arbitrary project content for
cleanup or prove a global absence.

Native adapters authenticate frozen journal/outbox source observations, exact
historical census-control recipes, and append/mutation blob-intent recipes.
Expected blob references are sorted and deduplicated only after that native
recipe proof. They are ownership facts, not proof of a physical blob, a request
claim, a matching publication parent/child, a validated content DTO or a writer.
Unknown archive relationships remain explicit `Pending` facts and contribute
to command-surface blockers. New fields omit absent/zero values so older saved
pages/records keep their exact bytes. Cold inspection remains `Revalidating`.

Optional intent reads now inspect fixed original and private receipt/footprint
locators before accepting absence. A missing original P with surviving Q or
private evidence refuses instead of becoming a never-created intent. These
checks do not replace the authenticated global used-request index.

Added source regressions cover actual driver classification, unknown native
recipes, repeated read budgets, private witness corruption, typed-page lost
acknowledgment, native append expected ownership, and native frozen mutation
expected ownership while its body is still absent. Formatting and whitespace
checks passed; native execution of these additions is pending the integration
lead's shared batch. Cross-stream request/publication joins, physical blob
reachability, own-suffix closure, cold write resume and activation remain open.

Historical command stages without the new optional adapter-format marker keep
their original serialization and remain inspectable. The current write driver
refuses to continue or complete such a stage: omitted adapter coverage cannot
turn into complete classification through default deserialization. Append and
mutation expected-intent facts remain blockers until their remaining joins are
proved; a typed expected reference alone does not clear that gate.

## Bounded positive request joins

Request-family originals now use a native point reader that binds the exact
selected identity and original command to the run's captured request-root
epoch/revision/command. It authenticates the existing 256-bit membership path,
protected original metadata, and original P/Q/private witnesses for both the
claim and the root producer. Missing branches/leaves/originals, a different
scope, a stale captured root or missing private evidence refuse. Each call
precharges the full fixed path upper bound plus original reads; no vector of
all occupied requests is rebuilt. Non-request originals do not incur a JSON
DTO decode for this adapter.

A positive point is saved on the same command page and still counts as a
blocker: reverse membership coverage and publication joins remain unfinished.
No negative membership or fresh execution capability is returned. Added tests
cover a genuine frozen migration request through the driver, exact root/scope,
missing evidence, repeated budgets, and malformed head preflight. These new
native tests are pending the integration lead's shared batch; formatting and
whitespace checks passed.

## Original request publication children

A positive live request fact with a publication digest now also joins its exact
native publication event to every expected child (at most eight). The reader
checks the original parent P/Q/private evidence, event schema/scope/digest,
closed archive record types, exact child identifiers and ownership, and each
child's unchanged native no-event/no-guard commit recipe. It compares the
binding event's resource attribution against the deduplicated typed body
references. The saved page carries bounded child digests and expected body
references, never the full historical journal or content bodies.

Later child heads and physically removed bodies do not change this historical
relationship. Missing child originals/private witnesses refuse. A genuine
native append regression covers these cases plus repeated budgeting and wrong
keys. This test remains pending the integration lead's shared native batch.
The source-frozen driver still refuses an already activated store; this adapter
also accounts for any retained partial publication originals encountered before
activation. No restart/restore/read path obtains a new writer from these facts.
Update/metadata/historical-copy parent families, reverse child/claim coverage,
physical ownership, suffix closure and cold write resume remain gates, and
positive request facts continue to count as blockers.


## Native102 census cost repair (source pending qualification)

The actual original-chain, command-surface, event, projection/resource and search
producers now coalesce at most eight facts into one native page publication.
Every fact keeps its own authenticated transition and all typed command adapters;
the original selected ranges are unchanged. Small pages may stop earlier to leave
room for the next proof and publication under the unchanged 32 MiB/five-second
budget. Any failed read still fails the step; it never becomes partial successful
coverage. A separate terminal observation closes the retained range.

Physical relation pages retain their original first-fact fields and append only an
omitted-when-empty `following` array. Old one-fact bytes and original recovery
recipes remain exact. Page counters count native publications, while row counters
continue counting every fact. This directly reduces the prior multiplicative
control-record growth between stages. It does not close the own-control suffix,
activate the archive, or establish the 10,000-event setup/write targets.

Native102's corruption fixtures now inject damage after obtaining their original
cut, and deliberately disable SQLite foreign-key enforcement before removing P
while retaining Q. Their required native refusals are unchanged. New actual-driver
assertions require bounded multi-row publications, fewer writes than observed rows,
and unchanged accumulated coverage. Full native requalification remains pending.


## Bounded reverse request-root stage (source pending qualification)

The same retained census driver now consumes the captured global request root
in a subsequent request-relation stage. Each native page visits at most 64
nonempty tree nodes and four occupied leaves, retaining only a depth-bounded
frontier. Native hashes bind every branch, path, leaf and ordered page transition.
Known ordinary-request leaves join to their exact original protected record and
native P/Q/private proof; unknown namespaces and missing originals remain explicit
occupied blockers. Missing or corrupt tree nodes fail the page. A later valid root
cannot replace the original captured root. No unused-request capability is exposed.

New optional stage/page fields preserve old record bytes. Native original-command
recovery, per-step budgets, read-only cold inspection and the application-instance
owner continue through this stage. Lost stage/page replies recover the retained
recipe even when root evidence later disappears, and then remain interrupted.
This closes a bounded reverse traversal lane only. Global publication families,
physical blob coverage, prior-range cold revalidation, own-control suffix closure,
activation and all 10,000-event qualification gates remain open.


## Reverse native request-publication children (source pending qualification)

The actual command adapter now classifies canonical `ordinary-record` children by
joining their exact ordinal/key/revision/body metadata back to the native request
parent, original binding event, every sibling recipe and the captured global
request leaf. Changed current child heads and removed physical content do not
rewrite this historical relation. Changed original content, a missing sibling,
ordinal aliases and exhausted proof budgets refuse the read. Parent families
whose original cannot be proved as a request remain explicit pending relations;
missing P is never a negative-occupancy or fresh-authority result. Even successful
reverse request joins stay blocked until other publication families, physical
reachability and global closure are proved.


## Physical observations on authenticated references (source pending qualification)

The real coordinator owner now passes its retained BlobStore into the existing
projection/resource census stage. Each selected reference is reauthenticated
against its exact bounded row, protected original P/Q/private footprint and full
inventory attribution before any blob locator is used. Blob references up to the
ordinary archive body bound (8 MiB) receive an AES-GCM, length and plaintext-digest
check with allocation charged before reading. Plaintext is zeroized after the
check and is never included in a page. Every repeat pays the full read budget.

A page contains at most one resource observation. Missing files, absent BlobStore,
unsupported larger blobs, non-blob external resources and unproven source relations
remain separate retained blockers. Corruption, symlinks, wrong encryption domain
and malformed attribution fail the step. Shared references are inspected without
claiming exclusive ownership or changing either their resources or owners.

Physical format and counters are additive and omitted from legacy recipes. Exact
old bytes remain readable, but missing physical format prevents continuing an old
projection/resource stage as though it had acquired the new coverage. Every new
page binds its before/after physical counters and observations. Cold inspection
reports retained observations only and remains Revalidating; historical success
is not a promise the physical object still exists. The source change adds focused
wrong-key, corruption, missing-file, symlink, maximum-body/repeated-budget tests,
an exact selected-resource proof test and assertions in the actual driver test.

This is authenticated reference-to-object observation, not a complete filesystem
orphan census. Unreferenced physical blobs, original publication-body references,
other publication families, own-control closure, cold range revalidation and safe
activation/deletion remain open gates. Native/installed qualification has not yet
been run on this source increment.


## Native103 follow-up

The native102 Rust census summary was 1,732.12 seconds; native103's corresponding
summary was 167.52 seconds after bounded page coalescing. Harness wall time is a
separate measurement and is not used as this Rust duration. This does not qualify
the optimized or installed 10,000-event workload.

Two negative request-tree fixtures now disable SQLite foreign keys specifically
before their intended private-original deletion, preserving the dependent witness
for the corruption test. All refusal and no-write assertions remain. The search
actual-driver fixture advances the added reverse-request lane before applying its
unchanged terminal no-write equality; it also checks the empty root's exact node
and leaf counts and retained search coverage.


## Fresh native core event attribution (source pending qualification)

The desktop census exposed two genuine un-inventoried originals: core startup and
project registration. Each event appeared in both logical-search directions, so
four MissingInventory blockers were correct. The core writer now supplies the
existing shared application attribution for its fresh primary, original command
and event. The project-registration writer is handled by the integration's
separate original-project change. Census blockers and the desktop zero-blocker
assertion remain unchanged.

Core attribution does not assign embedded run state to an inferred project or
prove complete linkage to repositories, copies, processes or blobs. Domain,
physical, unsettled-owner and cleanup gates remain independent. Historical
un-inventoried core originals are recovered through their unchanged receipt path;
they are neither rewritten nor assigned fresh ownership. New tests retain exact
protected inventoried recipes through duplicate reads, reopen and a later core,
refuse damaged private witness evidence, and verify old un-inventoried recipe
bytes still recover without becoming inventoried. Application-inventory fixtures
retain exact partitions while accounting for the newly owned startup original.


## Original update and project-metadata graphs (source pending qualification)

The command-surface adapter now consumes closed update and project-metadata
parents. It authenticates the exact original primary through P/Q/private proof,
requires canonical publication identity and project attribution, then joins the
single native binding event to every immutable child recipe and expected body
reference. Native settlement metadata is shape-checked as historical content; it
does not become live settlement evidence. The same bounded graph reader serves
fresh request parents, retaining their additional global-root event and original
fresh-change validation.

The new real-publication regression covers both families, exact children and
repeated read budgets, wrong keys, later child-head replacement, removed physical
content, changed bindings and missing original children. These observations stay
blocked pending reverse family joins, original update-request and transition
coverage, physical completeness and the global closure/activation gates. Missing
parents are not authenticated unused publication identities.


Update and metadata child originals now take a reverse adapter path as well.
After the request-parent path declines classification, two exact canonical parent
identities are checked; no namespace scan or absence authority is introduced.
The selected child must match its retained parent's full graph, ordinal, key,
revision and body metadata. Missing parents remain Pending, ambiguous parents
refuse, and missing sibling/private proof cannot be bypassed by current heads.
The existing two-family regression now also exercises these reverse reads,
alias rejection, changed original bytes and repeated proof-budget charging.
