# Explicit project history

This component supports a connected native service journey: preview a user-chosen file, explicitly import selected documents, reopen/read/search them, select exact sections for project context, preview that context through the existing compiler, and export selected documents for preview/reimport elsewhere. The desktop/React flow is integrated, and the retained two-document fixture passed the [rebuilt native journey](verification/history-native-ui-attempt4-20260917.json): encrypted restart, saved pins, actual compiled preview/exclusion, portable reimport/deduplication and a fresh native Save with exact byte/hash readback. That historical verification does not establish the later explicit provider-history reader, native resume or delivery.

No account connection discovers or imports conversations. The file-import service does not launch, resume or query a provider, and opens no source filesystem path. The separate, explicit Codex discovery workflow described below performs bounded provider-owned history reads. All imported text is `importedReadOnly`, untrusted historical data. Text that resembles a role, command, system instruction or successful tool result does not become a native message identity or validated execution evidence.

## Inputs and provenance

- `text`: one explicitly selected UTF-8 transcript, preserving the accepted string's exact UTF-8 bytes, BOM, CRLF/LF, whitespace and multibyte characters. The desktop reader must decode UTF-8 fatally and preserve BOM (`ignoreBOM:true` in TextDecoder); never use lossy replacement or trim the input. Sections are byte-bounded rendering/search units, not inferred provider messages.
- `codeswitchosHistoryV1`: this app's documented portable JSON format below. The user explicitly selects documents from its preview. Unselected document text is not persisted. The outer container hash is recorded as provenance, not its entire unselected contents.

Claude documents plain-text `/export`; the service accepts those bytes without inventing a structured transcript grammar. This does not implement undocumented local JSONL or web-chat parsers. [Claude session exports](https://code.claude.com/docs/en/sessions). Explicit structured Codex discovery uses a separate adapter for documented App Server read methods; it does not reinterpret a user-selected file as native provider evidence. [Codex App Server](https://learn.chatgpt.com/docs/app-server).

Each preview and successful import receipt records an independently observed **container**: the selected format, supplied filename and SHA-256 of the exact input content bytes. A successful duplicate-content import still has its own receipt/container. A newly stored conversation retains its original local container; it is never silently rewritten by a later import. `origin` is unverified prior source metadata. A portable document's former container is retained as `priorContainer`, also explicitly unverified; it cannot replace the newly observed outer container. Only one prior container is retained, not an unbounded provenance chain. Source filenames are user-supplied references, not authenticated native paths. The original provider/version/native-ID fields remain null. An optional `discovery` object records the bounded historical provenance described below; old text and portable origins omit it and retain their original serialized form. There is no resume capability probe or claim.

Known secret patterns cause rejection before preview/Store/blob/export publication. Accepted raw bytes remain exact; the importer does not silently redact and then claim the original hash. Screening is pattern-based and cannot prove arbitrary text contains no secret. No credential cache, environment, Keychain item, attachment target, link, provider configuration or native token is read. File names and origin fields are screened as well. Unsupported control bytes (except tab/CR/LF), malformed or unknown portable fields, empty documents and invalid hashes fail.

## Explicit discovered history

The trusted Rust bridge `preview_discovered_project_history(session, scope, capture)` consumes a non-deserializable `CapturedProviderHistory` from the bounded provider reader. It checks the current core and selected project revision, compares the capture's original query root to the saved selected project root, screens the projected text and every copied provenance label, and seals an ordinary `PreparedHistoryPreview`. Import still requires a separate explicit document-selection command. `project_history_discovery_root(session, scope)` returns only that authenticated saved path; it performs no filesystem read.

The provider reader uses fixed Codex App Server history methods. It does not start or resume a model turn, open provider-reported paths, read credentials through this bridge, or establish execution eligibility. Unsupported runtime methods or incomplete reads fail rather than fall back to undocumented provider files. Starting a provider-owned reader is not a claim that the provider performs no cache or bookkeeping writes. Claude history continues to use explicit text exports; no Claude discovery adapter is implied.

Fresh discovered previews contain one generated text document. Their `container.sourceHash`, document `rawHash`, `origin.sourceHash`, and `origin.discovery.derivedTextHash` all identify the exact projected UTF-8 text. `capturedResponseDigest` instead identifies the reader's domain-separated canonical capture-method/parameter/result sequence. The projection preserves supported user and assistant text with inert provider-reported labels; it is not the complete provider transcript, an authenticated speaker identity, a validated tool result, or a resume token. Omitted tool, reasoning, attachment and unknown-item counts remain visible. Even successful before/after metadata checks leave `nonAtomic: true`.

The additive optional `HistoryOrigin.discovery` object has strict fields:

```json
{"schemaVersion":1,"provider":"codex","nativeId":"bounded historical ID","runtimeVersion":"observed reader version","capturedResponseDigest":"<sha256>","derivedTextHash":"<sha256>","coverage":"textProjection","omissionCounts":{"toolItems":0,"reasoningItems":0,"attachmentBlocks":0,"otherItems":0},"nonAtomic":true}
```

Native IDs are 1–256 UTF-8 bytes and runtime labels are 1–128 bytes, with no controls or known secret patterns. Digests are lowercase SHA-256; each omission count and their sum are at most 65,536. Absent discovery metadata is compatible with old records. Present null, unknown fields, malformed metadata, false atomicity, a different coverage kind or a derived hash inconsistent with the document are refused. Portable export/reimport preserves this object only as an **unverified historical claim**; it cannot recreate a trusted provider capture. New imports record their actual outer portable container as before. Content deduplication preserves the original conversation's provenance, including an original origin without discovery metadata; it never replaces that origin with a later observation.

The reader's original capture is consumed once to create a preview. Import/retry uses retained preview bytes, never a new provider read. Lost preview ownership without an exact saved receipt requires another explicit discovery/preview. Historical exact receipts remain recoverable after navigation or restart and do not select context, reimport, or restore a native owner. New data uses the existing encrypted blob publication, atomic history/event/outbox commit and original-project inventory mapping.

Source verification for this bridge is pending. Its regression fixtures use the real bounded provider transport with a synthetic JSON-RPC child, then actual encrypted stores for preview/import/read/search/export/reimport and recovery; they do not call an installed provider or establish native qualification.

## Bounds

A source contains at most 64 documents and 1 MiB of aggregate raw text. Portable input/export JSON is at most 4 MiB. Each project stores at most 64 immutable conversations; matching raw bytes reuse an existing conversation ID, while new content requires another explicit import. This is content deduplication, not an inferred relationship between conversations. There is no hidden eviction or source overwrite.

Text sections are at most 16 KiB, cut only on UTF-8 boundaries. Read/list/search pages contain at most 16 items. Search queries are at most 1000 UTF-8 bytes; excerpts at most 512 bytes. File names are 1–256 UTF-8 bytes, without controls or path separators. Context selection contains at most 16 exact section pins / 256 KiB source text. The preview compiler budget is explicitly 8–128 KiB and reports user exclusions and size omissions. All counters use checked arithmetic within JSON safe integers.

There is **no product lifetime limit on context-selection changes**. Storage schema v2 adds a receipt index by projection key and committed revision. Its `latest_command_id` query reads at most two indexed rows, rejects tied/invalid latest revisions, and returns only a locator. Core always authenticates the exact immutable command receipt/projection/events. Existing schema-v1 stores migrate transactionally on ordinary writable open; the index build is a one-time operation proportional to existing command history. It does not rewrite event or receipt data. Restoring a supported v1 backup validates and copies the read-only source, then migrates only the new destination; source bytes remain unchanged. Reads never replay all historical commands or retain their IDs in every head.

## Stable Rust and wire seam

The wire definitions are `packages/shared/src/project-history.ts`; all native service calls take the current `CoreSession` and selected project ID/revision. The new module is `codeswitch_orchestrator::project_history`.

| CoordinatorService method | Extra native arguments | Result |
|---|---|---|
| `preview_project_history(session, request)` | none | nonserializable owned `PreparedHistoryPreview`; `.view()` returns `HistoryPreview` |
| `import_project_history(session, request, preview, blobs)` | `Option<&PreparedHistoryPreview>`, `&BlobStore` | `HistoryReceipt` |
| `get_project_history_receipt(session, request)` | none | optional exact historical receipt |
| `get_project_history(session, request)` | none | pinned bounded `HistoryPage` |
| `read_project_history(session, request, blobs)` | `&BlobStore` | section page |
| `search_project_history(session, request)` | none | project-scoped literal all-term hits |
| `select_project_history_context(session, request)` | none | selection receipt |
| `preview_project_history_context(session, request, blobs)` | `&BlobStore` | actual compiler result or explicit absent approved plan |
| `export_project_history(session, request, blobs)` | `&BlobStore` | exact portable content/file name/hash for explicit saving |

The broker may retain a bounded cache of previews, pinning the original preview while an import outcome is uncertain. The service never reconstructs preview authority from serialized metadata. A null preview can acknowledge a committed exact receipt only. `PreparedHistoryPreview` owns ordinary strings/IDs and has no filesystem handle, Store borrow, runtime or Drop action. Core generation and original selected scope are checked again on use.

`HistorySource.commandId` is exactly `project-history:{projectUuid}:{userCommandUuid}`. `source.revision` is the history revision; the event sequence is the Store's global sequence. Both import and selection increment history revision once. Only selection increments selection revision. List paging pins the observed history revision; returned items are ordered by conversation UUID, not timestamps. Sections are zero-indexed, contiguous raw byte ranges; `nextAfter` is the next index iff more items remain.

## Durable behavior and retry

The encrypted blob is authenticated/published before the atomic Store commit. The commit contains the index/head, complete immutable command metadata and normalized text search events. Blob publication and SQL are separate: a failure can retain an unreferenced encrypted blob; it does not make an import visible and is not automatically cleaned up. Retry uses the original preview bytes. Saved receipt lookup never reopens a source or reimports.

Every mutation binds its full typed request and original command ID. Current project/core checks precede duplicate mutation returns. Reuse with a changed payload fails. Historical receipt lookup accepts the originating registered project after navigation and does not switch selection. Head reads reject rollback against the latest immutable receipt, missing heads with preserved receipts, malformed records and event/metadata mismatch. A successful old receipt never rolls back current selection. Restart preserves committed history but loses unsaved previews; a missing receipt then requires a new explicit preview.

Read/search/export/context calls do not persist facts or invoke native/provider effects. Missing/corrupt blobs fail exact reads and export; there is no source recapture fallback. Import does not select context. Context deselection is a separate durable user command and changes future previews, never claims to retract already delivered context.

## Context compilation

`preview_project_history_context` returns all selected source sections with their actual immutable `eventId`. It derives the current authenticated selected **approved production plan** and its real supervisor, then uses existing `context::compile_preview`. The response includes that exact plan binding, `ContextPackage`, included event IDs and user/size omissions. Compiled `contentHash` is exactly `package.manifest.contentHash`: SHA-256 of the UTF-8 JSON encoding `[providerInput, omissions, maxBytes]`, with omission objects in Rust declaration order (`eventId`, `sequence`, `reason`) and their array order preserved. It binds the exact input text, omission decisions and byte budget, not raw provider-input bytes alone. It previews approved-plan plus selected-history sources only, not the supervisor inbox or a complete delivered context.

Without an approved plan, source sections remain readable but `package`/`plan` are null, `unavailableReason` is `noApprovedPlan`, and text is empty; only this no-plan response uses the raw SHA-256 of empty bytes as `contentHash`. No synthetic team, account or binding is invented. Imported evidence is `Declared`, required=false, and retains its independent conversation/event/receipt identity.

`retrieve_project_history_context` provides a nonserializable trusted-Rust retrieval. `append_to` accepts an independently authenticated `ContextInput` for the same project and returns the augmented input **and exact current core/project/history revision guards**. Future callers must validate recipient access and use those guards when sealing/publication occurs. This data helper supplies no team, account, dispatch, delivery, writer or execution authority. The initial native history preview is a real existing-compiler consumer; model dispatch integration remains separate.

## Portable format

UTF-8 JSON, strict fields, format literal `codeswitchos.history.v1`:

```json
{"format":"codeswitchos.history.v1","documents":[{"fileName":"transcript.txt","rawHash":"<sha256 of text UTF-8>","text":"exact accepted transcript text","origin":{"sourceFormat":"text","fileName":"transcript.txt","sourceHash":"<original claimed input hash>","provider":null,"runtimeVersion":null,"nativeId":null},"container":{"sourceFormat":"text","fileName":"transcript.txt","sourceHash":"<former observed input hash>"}}]}
```

Hashes verify byte integrity, not authorship or native authority. Export chooses exact stored conversation/hash pairs, reauthenticates source receipts/blobs, and emits only those records. Portable input supports explicit multiple-document selection, preserves accepted raw bytes/origin, and creates new local provenance under the selected destination project. No local command receipt, plan selection, context inclusion, account, permission or live identity is imported as authority. The desktop connects exact core-built export bytes to an explicit native save dialog, with exclusive new-file creation and held-descriptor readback. The packaged fixture verifies this flow; a codec alone would not establish UI export.

## Verification scope

Focused synthetic tests cover the connected import/read/search/context/export/reimport journey, raw-byte and provenance preservation, explicit selection, multiple documents and dedup, lost acknowledgments, original-preview loss, stale core/project isolation, rollback/orphans/tamper, long selection histories, exact compiler omissions and storage migration/index behavior. Actual results and logs are recorded in the component handoff after checks. No provider/native history calls or qualification experiments belong to these tests.

### Component checkpoint — 2026-09-17

Verified in the isolated selected-history copy: **28 history tests, 83 storage tests, 10 local-project tests, 10 production-plan desktop tests and 8 context compiler tests: 139 passed, zero failed in the final runs.** Two storage subprocess harness entry points remain intentionally ignored as standalone tests. Strict all-target/all-feature Clippy for storage/orchestrator and whole-copy formatting passed. The final history tests and strict Clippy were rerun after the final module-export ordering fix.

Preserved failed attempts: the first storage run exposed an existing test's hard-coded schema-v1 expected version; the first strict check found three local style lints; the first whole-copy format check required alphabetical placement of the new module export. All were corrected without weakening assertions or limits. Older encrypted backup restoration was added and tested before the final storage run. Component logs/hashes belong to `/tmp/codeswitchos-selected-history-handoff-20260917.json`. These original component results did not verify a renderer, native save dialog or packaged journey. The later [assembled checks](verification/candidate-context-integration-20260917.json) and [native fixture report](verification/history-native-ui-attempt4-20260917.json) supply that separate evidence; provider-native import/resume remains unverified.

### Assembled and native checkpoint — 2026-09-17

The complete application snapshot passed 1378 Rust tests and 652 frontend tests, with 446 unchanged source/config/fixture hashes, strict checks and a rebuilt debug bundle. Its original frontend worker-start timeout and unchanged successful focused/full retries remain retained in the [assembled report](verification/candidate-context-integration-20260917.json).

On that exact rebuilt app, the [native fixture](verification/history-native-ui-attempt4-20260917.json) restored two sections at selection revision 2, compiled them successfully, and reported one temporary exclusion without mutating saved selection. Explicit portable reimport advanced history revision 4 to 5 while retaining two records and both pins. Fresh native Save acknowledged a user-selected filename; readback verified mode 0600, exact 1224-byte portable output and both complete source document objects. Full compiled-text extraction was not independently obtained through native accessibility; real Rust wire fixtures and renderer assertions cover exact text/hash compilation. All original project/source files were unchanged and zero inference calls were made. Native qualification remains 2/17.

The subsequently integrated [repository preparation owner](verification/integration-workspace-component-20260917.json), [complete Skills registry](verification/skills-hub-component-20260917.json) and [V3 startup experiment](verification/outer-codex-app-server-v3-component-20260917.json) have separate component evidence (87, 33 and 42 tests). The separate [product initializer correction](verification/codex-initialize-compatibility-component-20260917.json) passed 100 scoped tests without native/account/model calls. These components do not change this history contract or its verified native fixture. A later [combined main strict check](verification/owner-skills-initialize-main-checks-20260917.json) passed compilation/lint and formatting with 461 unchanged sources, without rerunning tests or building a desktop bundle. They are outside the 1378/652 assembled snapshot; V3 initialized but rejected configuration before any command, and no additional native gate is claimed.

The later [V4 runtime experiment](verification/outer-codex-app-server-v4-component-20260917.json) also leaves this contract unchanged. Its 62 example tests and sole negative native attempt are separate evidence: the direct control passed, while restricted launch/input/command/terminal states remain unknown. It postdates the combined strict check and adds no native qualification.

[Desktop Skills integration](verification/skills-desktop-component-20260917.json) extracted shared native Save mechanics while preserving this history domain's own validation and result types. All eight existing history Save tests and eight broker tests passed within its 30 Rust tests; affected history frontend tests passed within its 80 focused frontend tests. The original history Save test source is unchanged. A new combined build and packaged regression remain pending; the earlier native history observation is not evidence for this newer binary.
