# Original-project ownership of native worker observations

Fresh native worker observation commits now atomically attribute their native
projection, original command and sole observation event to the project that
admitted the original turn. The existing borrowed workspace/turn owns a private
original admission pin. Neither a saved native record nor the pin creates a
runner, permit or execution owner.

## Proof and transaction

The pin is captured only at the existing successful `ManagedWorkerAdmission`
producer boundary and retains the original admission command, revision and exact
`AdmittedAttempt`. Before each fresh observation, the adapter authenticates that
immutable admission response and its exact execution-dispatch/admission events.
It compares the worker subject, project, core, runner, dispatch, writer generation,
wire/input hashes and sealed intent digest. The original launch-spec digest is
retained separately; it is not confused with admission's launch-command digest.

The original admission already checked plan, run, context, workspace and profile
eligibility. Later observation ownership uses that historical proof, independent
of current project navigation, plan Stop and mutable admission snapshots. This
permits persistence of the original observed outcome without granting further
execution eligibility.

For a successor observation, the current native head must equal its latest
immutable command response. Its original event, identity and chained digest are
checked with at most one additional predecessor lookup. Missing, replaced or
inconsistent sources fail closed. Every fresh write uses the existing held Store
dispatch gate, native compare-and-swap revision and current-core execution guard.
The primary, command, event and inventory metadata commit together.

Native records currently embed captured output and do not carry `BlobRef`s. This
adapter emits no resource references. Provider/session identifiers and paths in
untrusted observed content do not become ownership references. Original checkout
and provider stores gain no deletion ownership. Shared execution/admission/context
projections are not retroactively mapped by this component.

## Compatibility and limits

The serialized native record, event payload, observation digest and command ID
remain unchanged. The existing exact ACK branch still precedes new provenance
and inventory work and retains its original current-core/current-head checks.
An old exact acknowledgment never backfills metadata. Only a fresh successor to
authentic old history acquires a new mapping. A replaced core cannot use the old
observer to record or acknowledge a turn under the existing rules.

These mappings are prerequisites for future project deletion and backup coverage.
They prove neither complete inventory nor stopped work, descendant quiescence,
reconciled effects, native qualification or permission to erase resources.

## Verification scope

The 16 new encrypted-store tests use actual project navigation, plan, execution,
context and admission services with explicitly synthetic qualification fixtures.
Observed native events and launch digest are synthetic; no runner, provider,
credential service or GUI is started. Cases cover initial/successor ownership,
navigation and plan Stop, identity mismatch, missing/malformed original source,
mutable-source independence, replaced/restored native heads, legacy exact ACK,
changed duplicates, core replacement and encrypted reopen after lost ACK.

Scoped test-only hooks inject failure immediately before the inventoried call or
loss of its successful acknowledgment. A stale execution guard exercises atomic
refusal by the actual inventoried transaction; malformed inventory separately
exercises validation refusal. The available storage API does not expose an
inventoried held-gate row-staging observer, so these are not claims of a fault
after individual SQL rows were staged. Legacy producer fixtures bypass the new
attribution and its extra authentication while preserving old commit behavior.

All 39 selected tests passed on the frozen source: the 16 new inventory cases,
2 existing retention cases, and 21 existing dispatch, recovery and approval
regressions. Those 21 regressions use the packaged runner and a fixed local Python
child for synthetic managed-pipe observations; they do not qualify a provider.
Strict orchestrator Clippy with all targets/features and workspace formatting
checks passed. All checks passed on their first attempt with the same 924 input
hashes and no source corrections.

The component report retains the exact named results, original reports/logs and
helper provenance. Source reviews remain separate from executed evidence. The
original authored snapshot is preserved; only this verification documentation
changed after the checks.
