# Selected history: native import, context and portable save

This desktop journey uses the existing project-history service. It imports only a file the user explicitly chooses. It does not discover provider history, resume a conversation, select context automatically, or start a provider/model/process.

## User journey

1. Open **Projects → Selected history**. Refresh saved history for the current project.
2. Choose plain UTF-8 text or a CodeSwitchOS portable multi-document file. Choosing a file does not read it; **Preview selected file** reads bounded bytes and asks the native core to screen and prepare them without persistence.
3. Select individual preview documents, then **Import selected documents**. The import has its own immutable command ID and expected project/history revisions. Saving a document does not include it in context.
4. Refresh, page through saved records, read bounded sections or search imported text. Each record shows its exact text hash, original local import container and separately labelled unverified historical origin. The newly selected portable container is recorded independently on reimport, including a deduplicated import receipt.
5. Select exact section hashes, then **Save context selection**. Clearing the draft followed by Save removes saved pins. There is no product lifetime mutation cap that prevents later deselection.
6. In Projects or Context, explicitly **Read saved context selection**, optionally exclude sections for this preview, and **Compile imported context preview**. The actual existing compiler returns the approved supervisor/plan binding, exact package bytes/hash and inclusion/omission manifest. No approved plan means no compiled package; selected text stays readable. This preview covers plan plus selected imported text, not a full inbox/delivery package.
7. Select one or more saved documents and **Save portable history**. The native core builds screened export bytes under the original project scope. A real macOS NSSavePanel chooses a new destination. The saved file can later be selected as a portable import, with individual documents chosen again.

## Native ownership and bounds

`project_history.rs` retains at most four opaque core previews and at most 4 MiB of total decoded source text. Each original preview has at most 1 MiB of source text, 64 documents and 4 MiB of input container bytes. A single native history lane serializes preview, synchronous mutation and receipt reads. Renderer source content is never used as a native path. The core performs authentication, screening, receipt recovery and exact revision checks.

An import binds its original preview to its command. Failed or uncertain attempts remain pinned. Exact saved receipt recovery releases that cache entry; an authenticated absent receipt can make it evictable only after the original synchronous attempt has returned. Cache pressure evicts only unused or proven-absent entries. Eviction cannot reconstruct a preview: a missing owner can acknowledge an already saved exact receipt but cannot create an import. There is no release endpoint or automatic retry. There is no asynchronous retained core commit in this adapter.

The React owner retains one original pending mutation across navigation, including its original project name/ID, exact request and expected container. Reconciliation uses that origin even while a different project is selected. An absent receipt enables explicit exact retry only if the original selected project/revision still matches, or retirement of that local retry summary. New mutations cannot overwrite an unresolved command. A fresh read is required before a new mutation. React keeps one list, section, search and compiled-preview page; context selection is at most 16 pins and export selection at most 64 records. Errors keep the last validated page. Project/revision/API remount keys plus serial fences reject late replies.

UTF-8 decoding is fatal and preserves a leading BOM (`ignoreBOM: true`), CRLF and multibyte bytes. Text is rendered by React as text, never HTML. Portable exports retain exact core bytes and are never reserialized by the renderer.

## Compiler preview hash contract

A compiled preview preserves the existing context compiler's hash: SHA-256 of
UTF-8 JSON encoding `[providerInput, omissions, maxBytes]`. Omission objects use
Rust's field order (`eventId`, `sequence`, `reason`); their array order and the
exact provider-input string are preserved. This binds exclusion decisions and
the byte budget as well as text. It is not the SHA-256 of provider-input bytes
alone. The renderer validates the exact scope, binding, sections, coverage,
omission reasons and limits before verifying this hash. A no-approved-plan
response has no package and retains the raw SHA-256 of its empty text.

The initial assembled/native walkthrough exposed a consumer mismatch: the UI
required a raw text hash, and its hand-written compiled fixture repeated that
assumption. The follow-up corrects the consumer without changing compiler
semantics; Rust-produced service responses are retained as frontend regression
fixtures for included and omitted evidence. The original assembled report remains
unchanged and does not claim this correction or a completed packaged journey.

## Native save behavior

The save endpoint accepts only `HistoryExportRequest` (exact record hashes and selected project/revision); it accepts no renderer output content or destination. After authenticated export, Store/runtime locks and the foreground history lane are released before the main-thread NSSavePanel. One separate save lane retains original export bytes and provenance while the dialog is open, across project switching/navigation. Cancel creates no file and returns zero written bytes with the original scope/hash.

Saving creates a new file exclusively through a held parent directory descriptor with `O_EXCL | O_NOFOLLOW`, mode 0600. Existing files, symlinks and directory aliases are rejected; the dialog/UI explain that existing files are not overwritten. The actual chosen basename is returned. Original-FD bounded read-back verifies the exact content hash, length and before/after metadata; final visible file/parent identities are also checked. Filesystem operations occur on a background task. Read-back is an observation, not protection against later external edits.

Write/sync/identity failure leaves any created file in place and reports partial bytes or uncertain completion accurately. It never deletes partial output, retries automatically, or labels a partial file saved. A lost reply likewise requires inspecting the chosen destination before explicitly saving to another new name. No portable save is claimed in browser preview; all ten history API methods reject there.

## Implementation boundaries and verification

New desktop files: `project_history.rs`, its cache/lane tests, `project_history_save.rs` and save tests. NSSavePanel uses the existing locked objc2/AppKit/Foundation versions; libc provides the exclusive anchored file creation. No runtime dependency version changes are required. The native prepared-preview/core/storage/shared history sources are borrowed from the separately verified service component, not reimplemented here.

Synthetic checks cover preview pin/eviction/recovery bounds, exact null-owner acknowledgment, single-flight behavior, renamed save targets, no overwrite/symlink following, partial write counts and same-length read-back drift. Frontend checks cover explicit file reads, BOM/CRLF/Unicode, import versus context selection, lost replies/remount/project switching, error preservation, strict response scope/shape/hash validation, real compiler manifests and browser rejection. These tests do not display a real save dialog; packaged UI acceptance is recorded separately when performed. No provider, Keychain, APFS, or native experiment launch is needed for these checks.

### Component checks (2026-09-17)

16 new desktop history/save tests and 5 affected recovery tests passed. 84 unique focused frontend tests passed (32 new; 52 existing Projects/ContextPreview/API/demo regressions). Strict all-target/all-feature Clippy for desktop/orchestrator/storage, whole-copy rustfmt, TypeScript and Vite build passed. The build emitted its existing-size-class 500 kB chunk advisory; no bundling failure occurred. The first desktop compile needed the correct optional NSSavePanel title argument; the first UI run needed two exact-CRLF assertion normalizers. Original failed logs remain in the component handoff. Native save-panel interaction and a packaged roundtrip remain for the parent integration walkthrough.

### Compiler-hash correction checks (2026-09-17)

The original validator rejected three actual Rust service responses (included,
user-excluded and size-budget cases) and accepted the no-plan response. The
original failure log is retained. The fixed consumer passed 66 focused tests in
six files, including 14 new real-wire/renderer assertions, followed by TypeScript.
The tests reject substituted raw hashes, altered text, omission sequence/reason/
order and budget changes; property insertion order alone does not change the
Rust struct encoding. No compiler code or production deadline changed.

`apps/desktop/src/fixtures/history-context-wire.json` contains the exact 112,959
bytes emitted by the actual history service and compiler: SHA-256
`4719123fc711bcd2ed19022aa7281eabcd46621c5e315a40cd79c3e60bc14c72`.
Its four cases include BOM, CRLF and Unicode text, explicit exclusion and five
size-budget omissions. An audit-only test reused the existing Rust history
fixture; its source, base hash, generation command and passing log are retained
in `/tmp/codeswitchos-history-context-wire-generator-{inputs,result}-20260917.json`
and `/tmp/codeswitchos-history-context-wire-generator-20260917.rs`. That temporary
Rust test is excluded from the implementation patch. The frontend fixtures are
not manually rehashed substitutes for producer output.

This focused correction still requires a rebuilt packaged walkthrough. It does
not alter the original 1353-Rust/638-frontend assembled report, complete native
Save/reopen/reimport, or advance any native qualification gate.
