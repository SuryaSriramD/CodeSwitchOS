# Required integration-check selection

This component records the complete, ordered list of project-approved Integration
checks explicitly selected by the User for one exact integration candidate. It
connects that record to the existing original-workspace check owner. It does not
complete check execution, final Apply consent or native qualification.

## Core interfaces

- `IntegrationCandidates::select_required_checks_user` takes
  `SelectIntegrationChecks`: original project/team selection, current project and
  team revisions, exact candidate revision and merge digest, expected required-list
  revision, and 1–32 unique approved check pins in User-selected order.
- `current_required_check_selection` reads the authenticated saved head. It does
  not report current eligibility. `required_check_selection_receipt` retrieves the
  exact original command acknowledgment even after a later list supersedes it.
- `inspect_required_check_selection(session, binding)` reopens the current head,
  original command/event and current logical inputs under the Store dispatch gate.
  Missing selection, superseded revision and ineligible current inputs are errors;
  an authenticated historical receipt remains separately readable. Successful
  inspection returns an inert receipt with `executionAvailable: false` and does
  not qualify a runtime or reserve a writer. A later desktop caller must preserve
  these distinct outcomes and must repeat admission through the original owner.
- `IntegrationWorkspaceOwner::begin_selected_checks_user` consumes that exact
  binding and the same full ordered list through the actual retained workspace
  owner and existing qualified-check-runtime contract. It cannot recreate either
  owner from a saved record.

## Current selection and immutable provenance

`integration.required-checks.v1.<project>.<candidate>` is the current primary head.
Each selection command atomically commits that head, its original command, and
one event with project-only ownership inventory. No path, command argument or
metadata string becomes a physical resource or blob reference. The original
candidate and full check definitions retain their own authenticated histories.

The current head must exactly match the latest immutable primary command. A new
User selection increments its revision; every old original command remains exact
history. Reusing an old command with changed bytes is rejected. Exact committed
acknowledgment recovery precedes fresh head/eligibility checks, without backfill
or authority restoration.

Fresh mutation, inspection and selected batch admission authenticate the current
active project, the complete original production selection receipt/event, the
latest team plan, candidate inputs and dependency pins, and current approved
check catalog/definition versions. The same dispatch gate covers authority reads
and commits. The exact required-list head guard is included in reservation and
each pre-dispatch boundary. Observed absence is guarded at revision zero too.
Polling a live process rechecks authority; supersession cancels that original
process while retaining observed results as history.

## Batch compatibility and limitations

New selected batches store an optional `requiredSelection` identity. Its exact
binding participates in a separate immutable digest domain. Legacy batches omit
the field during serialization and retain the exact original digest tuple. They
never inherit a later list. A candidate with an explicit list cannot use the
legacy admission path to ignore it. Historical legacy receipts remain readable.

The current check executor still runs only its first command and then retains a
writer requiring genuine reconciliation. This component keeps the *entire*
selected list in every batch and does not equate one exit-zero result with all
checks passing. No descendant-quiescence, reconciled-workspace, candidate-validated
or execution-available flag is promoted. Completing the required check set,
producing genuine reconciliation evidence, the desktop selection caller and final
reviewed uncommitted Apply consent remain separate required work.

## Verification status

Verification on the frozen component produced 119 distinct passing tests: 20 new
selection cases and 99 affected regressions. Strict orchestrator Clippy (all
targets/features) and whole-copy formatting passed. All 898 input paths and bytes
were unchanged within each attempt. The original 19 passing selection cases were
carried forward after a diagnostic-only change to the remaining test; its one-case
rerun passed, followed by the untouched 99 regressions.

One execution-stability issue remains unresolved. The initial full-list process
test returned `Interrupted` instead of `ExitZero`; its original terminal reason
was not captured. The diagnostic-only rerun reported `ProcessExited`, exit zero,
current inputs, an unchanged tree and no Stop request. No production, heartbeat,
deadline or policy change was made, so this passing rerun is not a stability fix.
The original failed log and both actual diagnostic records are retained in the
component evidence. Across the three attempts, 120 test executions include that
one failure and the 119 passes.

The new fixture cases cover real encrypted candidate/catalog/selection receipts, current
head supersession, full-list equality, same-command concurrent/reopen recovery,
project inventory, guarded absence, original live-owner boundaries, legacy bytes
and incomplete execution. The precommit failure hook rejects before the Store
transaction; committed-ACK loss occurs after an actual Store commit. Scoped
head/proof substitutions preserve real immutable evidence and test authentication
without claiming physical SQL corruption. Four existing project-helper rollback
tests passed in the focused verification. Two optional, exclusively created raw
Rust-serde exports preserve actual supersession and disable/plan-Stop receipts for
the separate desktop consumer. Synthetic mounts and approved fixture programs do
not establish production runtime qualification. The immutable component report is
`docs/verification/integration-check-selection-component-20260917.json`.
