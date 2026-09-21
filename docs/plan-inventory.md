# Project ownership for production plans

Every new `PlanRegistry` mutation atomically maps its current plan projection,
immutable command and original `teamPlanChanged` event to the plan's exact
project through the existing storage inventory API. The adapter covers register,
draft proposal/revision, exact approval, objective changes, supervisor replacement
and Stop. Plans contain metadata: text that resembles a repository path, blob or
provider store creates no resource ownership reference.

## Original-source binding

A fresh registration uses the validated project UUID in the trusted Rust User
command and requires no existing plan projection or original plan command. For a
fresh change to an existing team, the mutable projection alone is insufficient.
The adapter locates the latest original plan command, reads its immutable
projection and exact event range, and requires the same complete stored value and
revision. The original event must match the project, team, command, revision,
conversation, supervisor, draft/approval generations and provenance. Missing,
relabeled or rolled-back source metadata cannot become newly attributed history.
This does not turn plan metadata into project-catalog or execution authority.

Fresh source reads, actor/core/broker checks and the final commit use one existing
Store dispatch guard. That guard excludes cooperating writes from other Store
instances as well as this instance; the final inventory commit uses its matching
held-guard API. No nested normal mutation occurs while it is held. Existing
revision and selection guards remain in the atomic SQL commit. A second exact
receipt check after acquiring the guard handles a concurrent winning command.

The inventory is additional storage bookkeeping. The serialized plan, stable
command digest, event payload and receipt remain unchanged. The immutable
inventory fingerprint binds the ownership to exact committed bytes and revision;
no current row is relabeled by guessing from its key or JSON.

## Legacy history and retries

Exact existing receipts retain their original core, actor and broker validation.
They return before the fresh source check and inventory commit, preserving legacy
receipt replay without changing its old request hash or inventing ownership.
Changed-payload duplicate identities remain rejected. A legitimate new mutation
may follow an authenticated legacy receipt; only that new projection/command/
event is mapped. The old commands and events stay visible as unmapped data.

No erasure, confirmation, migration backfill, blob walk, repository operation or
provider-owned store access is added. Project deletion remains unavailable while
other domains, physical resources or live work are unresolved. Historical plan
receipts and immutable references for unrelated projects remain unchanged.

## Verification

Ten new integration tests passed using real encrypted temporary Stores. They cover exact
registration bytes; every mutation kind; supervisor/foreign-actor behavior;
separate teams/projects and resource-looking text; pre-commit stale-guard refusal;
a discarded response followed by actual Store close/reopen; exact legacy retry
and subsequent fresh mapping; relabel/rollback through a foreign companion
write; missing receipt/mismatched original event; and concurrent duplicate
registration. The discarded-response test covers actual persisted data without
claiming an injected storage-return failure. Corruption fixtures use ordinary
Store test writes and do not claim raw SQLite row-mutation coverage.

The final run passed all 29 plan tests (including the ten new cases), 27 storage
inventory tests and four latest-command/migration tests: 60 distinct named Rust
tests. Strict orchestrator all-target/all-feature Clippy and whole-copy formatting
also passed. All 404 frozen compile/test inputs stayed unchanged during each run.
No native/provider operation was performed.

The initial new-test run passed nine cases and failed a fixture expectation: an
ordinary unindexed companion write clears prior projection attribution, so the
result is explicitly unmapped, not stale. The corrected test checks that exact
classification and still requires both relabeled and rolled-back sources to be
rejected without any subsequent inventory change. Production source was unchanged;
the original failed log is retained. This verification paragraph was added after
checks, with its tested and final documentation hashes recorded separately.
