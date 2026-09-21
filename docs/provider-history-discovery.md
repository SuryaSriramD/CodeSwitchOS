# Explicit provider-history discovery

The Selected history view can explicitly find Codex conversations for the selected project's saved working directory. Connecting an account does not discover history. Discovery, choosing a source, previewing its text and importing selected documents are separate actions. Claude history continues to use an explicitly selected text export.

## Read contract

The fixed Codex App Server reader initializes its connection, lists state-database entries with `useStateDbOnly: true`, and reads only the selected conversation. Legacy history uses `thread/read`; paginated history uses the turn and item read methods. Unsupported responses fail without a fallback to filesystem scanning or session resume. These methods are described in the [official App Server documentation](https://learn.chatgpt.com/docs/app-server). Provider-reported paths are never opened.

State-database coverage can omit provider histories. Matching a reported working directory does not establish ownership by an application project. Titles, native IDs, dates and creator versions are historical metadata. An empty list does not prove that the provider has no other conversations.

The reader has no request variant for model inference, login, account refresh, arbitrary commands, approval, session start, resume, fork or mutation. This constrains requests made by this adapter; it does not prove that an installed provider performs no startup or cache writes. Native provider compatibility and startup behavior need separate live acceptance. Discovery supplies no execution qualification.

## Source ownership and bounds

The native broker retains opaque source and pagination handles bound to the original core generation, selected project revision, query and observed runtime identity. A changed selection, expired handle or changed runtime requires a fresh search. Four pages of up to sixteen source descriptors are retained. Provider cursors remain private, are bounded, and cannot be substituted through IPC. Pagination rejects cycles and bounds each retained cursor history to 64 pages.

Each provider operation has an eight-second budget, a one-MiB frame limit, four-MiB aggregate stream limit and 256-message limit. Projected text is bounded to one MiB. The adapter rejects incomplete or excessive captures instead of silently truncating them. The broker screens displayed metadata; the core screens accepted text and provenance before creating a retained preview. Errors contain no raw provider output.

## What is imported

The preview contains a deterministic projection of user and assistant text. Tool items, reasoning, attachments and other items are omitted with explicit counts; attachment paths and URLs are not followed. The displayed content is historical, untrusted text. It is not a complete native transcript or a resumable session.

The provider-response digest and exact projected-text digest are separate. Matching metadata before and after capture still cannot establish an atomic provider snapshot, so `nonAtomic` remains true. Optional discovery provenance is carried in the existing history origin. Existing text and portable imports retain their prior representation when that field is absent. Portable reimport treats any carried provenance as unverified historical claims.

The trusted Rust capture creates the existing `PreparedHistoryPreview`. Explicit import uses its retained screened bytes; retries and receipt recovery do not reread a provider. The encrypted store, search, read, context selection and export paths are shared with selected-file imports. Importing does not select context, and an exact duplicate retains the original saved conversation's provenance.

Unsaved discovery handles and previews do not survive core restart. Saved history and exact committed receipts do. A preview grants no native execution, resume, approval, resource ownership or provider qualification.

## Verification scope

Component verification uses synthetic App Server processes and real encrypted application storage. It exercises source selection through actual protocol parsing, retained preview, explicit import and reading saved text. UI compatibility checks consume the actual native fixture output. Live provider history, real accounts and packaged graphical journeys remain separate acceptance work.
