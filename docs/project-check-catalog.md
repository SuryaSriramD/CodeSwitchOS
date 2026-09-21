# Project-approved check definitions

This slice implements the definition and approval portion of plan D/6E. It does not execute a check, validate a worker's result, resolve an executable, inspect a filesystem, grant a shell/tool permission or qualify a runtime. Every view and command receipt reports `executionAvailable: false`.

## Immutable definitions and current approval

Each registered project has a catalog of at most 32 check IDs. Each check has at most 64 immutable definition versions. A version pins its project/check identity, definition revision and SHA-256 content hash. The definition contains a title, purpose, kind, literal program and argument array, relative working directory, timeout, intended worker or integration target, required environment variable **names**, and the initial denied-network constraint. These are intended inputs for a future check runner; no environment values, actual executable identity, effective configuration, tree identity or execution capability is inferred.

A new proposal increments the definition revision and authorization generation, withdraws any current approval, and becomes Draft. Only the trusted User broker can approve the exact latest definition revision and hash. Disable withdraws an existing approval; another explicit User approval can authorize the same unrevoked version. Revoke permanently blocks approval of that version. A new proposal is required after revocation. Historical definitions and revoked-version facts remain available.

Authorization generation changes on every fresh proposal, approval, disable or revocation. A future runner must pin the exact definition and generation, authenticate the current catalog again, bind the actual command/configuration/workspace tree and obtain independent execution admission. Approval of metadata cannot stand in for those checks.

## Persistence and stale replies

Catalog heads, immutable definition projections, events and command receipts use the existing encrypted Store. Proposal writes commit the new definition and head atomically. The current head must equal its exact original command receipt and event. A bounded one-event read after that source sequence rejects an intact older authenticated head when a later catalog action exists; reverting a head cannot revive approval after Disable or Revoke. Every requested definition is checked against its immutable proposal receipt, event and content hash.

Mutation requests bind current core, registered selected project, exact selection revision and catalog revision. The native broker constructs User identity; requests cannot supply an actor. Those project/core checks precede duplicate lookup. Reusing a command ID with a different request fails. An exact duplicate returns its original historical receipt and does not repeat the action or restore current approval.

`get_project_check_receipt` can read an original command outcome from its registered originating project after navigation, without selecting that project. It still requires the current core. A historical receipt is shown separately from the current catalog. An absent receipt read is not a cancellation: a renderer may explicitly retire its retained retry after the original call is no longer in flight, but must preserve the unresolved request identity and use fresh current selection/catalog guards for any new mutation.

## Bounded read and desktop APIs

The four native commands are `get_project_check_catalog`, `change_project_check_catalog`, `get_project_check_receipt` and `get_project_check_history`. Each accepts a typed `request`. Desktop state is held only while cloning the trusted service and current session; Store work runs in a background task. Errors use fixed safe messages.

Catalog reads return at most 32 current definitions. Definition history returns at most 16 versions, newest first. `beforeRevision` is exclusive and must not exceed the current latest revision plus one. A pinned initial cursor excludes subsequently proposed versions. Every requested version must authenticate; missing versions produce an error rather than an omission. Revocation and current-version flags reflect the authenticated head at that read, so a caller should refresh its catalog before offering current actions after detected drift.

Definition limits are 8,192 serialized UTF-8 bytes, 120 title bytes, 2,000 purpose bytes, 512 program or working-directory bytes, at most 64 arguments of at most 1,024 bytes, and at most 32 distinct environment names of at most 64 bytes. Timeouts are 1,000–3,600,000 milliseconds. Title and program must be nonempty with no surrounding whitespace. Purpose and individual arguments may be empty. Strings reject control characters and values changed by the existing secret-screening rules. Argument spaces remain literal. Working directories use `.` or safe relative components without empty, dot or parent components. Environment names match `[A-Z_][A-Z0-9_]*`. Capacity limits fail explicitly; this slice has no deletion, compaction or cap replenishment.

## Remaining work and evidence

Core component tests cover exact approval, proposal withdrawal, disable/reapproval, irreversible version revocation, actor/project/core/revision rejection, lost acknowledgments, changed duplicate requests, off-selected historical receipts, head rollback, bounded history, literal inert arguments, limits, corrupt definitions and competing Store handles. Focused verification passed 14 new catalog tests, 10 existing project tests and 19 plan integration tests (43 passed, 0 failed, 0 ignored). The desktop compile and strict orchestrator/desktop all-target, all-feature Clippy checks also passed. These are component results; assembled application verification remains the integration owner’s separate check.

Executing checks, native runner qualification, spending/resource admission, cancellation/recovery of actual check processes, exact candidate/configuration/tree results, supervisor validation requests and automatic correction/dependency invalidation remain separate work. No command in this catalog invokes a provider, model, native disk helper or shell.
