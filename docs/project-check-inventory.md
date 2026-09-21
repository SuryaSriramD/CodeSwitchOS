# Project ownership for approved check definitions

New project-check catalog mutations atomically attribute the current catalog,
immutable command, original `projectCheckCatalogChanged` event and any newly
proposed immutable definition to the authenticated project. Proposing a new
version, approving it, disabling it, reapproving it and revoking it use the same
existing held-dispatch inventory commit. The definition's program, arguments,
working directory and environment names remain inert strings; they create no
repository, blob, managed-resource or provider-store references.

## Source and receipt boundaries

The User-only, current core and selected-project guards remain unchanged. An
exact existing receipt returns before the new ownership source check. New writes
also authenticate the selected project against its original Coordinator response
or project-navigation receipt, using the shared private project helper. This
read and the final SQL commit run under the original dispatch gate; its project
revision must equal the request's revision. No new public authority API is added.

The existing check catalog reader verifies its exact original command and event
and rejects an older intact head when later check events exist. Existing
proposal, immutable definition and approval source checks remain in place. The
inventory commit receives the same serialized catalog, definitions, event and
command identity as before. No check is executed, and no approval, workspace,
process, qualification or deletion capability is added.

Exact legacy receipt retries retain the old fingerprint and remain unmapped.
Changed requests with reused command IDs remain rejected. A new mutation can
follow an authentic legacy catalog; only its newly written records are mapped.
A legacy definition, event or command is never backfilled from its key or JSON.
Project selection and unrelated historical receipts retain their existing read
behavior. Raced exact retries remain serialized by the existing dispatch gate.

## Verification

Thirteen encrypted temporary-Store tests passed. They cover independently reconstructed original proposal bytes; all mutation
kinds and retained history; separate projects; zero resource references despite
path-looking strings; legacy retry and new-only attribution; the existing real
post-commit error hook followed by Store close/reopen; a conflicting immutable
companion that rejects the transaction without a new catalog/event/command;
stale core/project/catalog and non-User refusal; a shaped current project lacking
its original source; corrupted and rolled-back catalogs; changed definitions;
concurrent duplicate proposals; wrong-project original event rejection; and fresh
check ownership from an authentic older Coordinator project without project backfill.
Corruption uses ordinary Store fixture writes and the existing read-only rollback
hook, not raw SQLite editing. Repository fixtures are temporary empty directories;
no provider program, real user project, native volume or credential is accessed.

Verification passed 80 unique named Rust tests: all 27 catalog tests (13 new
and 14 existing), 12 project-navigation tests, 14 artifact-check-request tests
and 27 storage-inventory tests. The new 13 also ran separately, for 93 test
executions. Strict orchestrator all-target/all-feature Clippy and whole-copy
formatting passed on the first attempt. All 415 frozen compile/test/config/include
inputs remained unchanged throughout the run.

The project's helper is an exact borrowed dependency from the separately
reviewed capture inventory component. Its four direct source-authentication
rollback regressions are carried as separate capture-component evidence, not
counted among this component's 80 tests. Those fixtures substitute old projection
reads while retaining later real immutable receipts; they do not test physical
SQL corruption. The corrected helper rejects later primary or navigation history
and missing catalog heads before new ownership is attributed. Exact historical
receipt retries keep their prior behavior. The helper is excluded from this
four-file patch and must be integrated before these calls compile on main.

Actual project deletion remains unavailable until all ownership domains,
physical resources and live work have been accounted for. These mappings are
inventory evidence, not erasure approval.
