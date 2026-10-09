# Exact historical auxiliary consumers

The archive adapters read one authenticated SourceSettlement, full opaque
ParallelProposal key, known Handoff UUID or project policy. They decode the
actual desktop DTO and preserve its original canonical bytes. A missing record,
body, original key or scope is recovery-required; it never falls back to an empty
legacy map or creates another request. Accepted, settled and verifier fields are
historical observations, not native owners.

The actual parallel-proposal tool handler now checks the authenticated archive
mode first. Activated history may return an exact matching original proposal
receipt, including when its original turn body is missing; changed arguments or
missing proposal content refuse without admitting children. Legacy mode keeps
its existing route. A frozen migration refuses this operation.

The handoff reference adapter uses the existing authorized complete-history
fold (at most 4096 turns, 16 MiB source, 5 seconds) and includes every original turn,
request, event and selected Skill field. It returns an owned context only on
complete contiguous success, oldest first, within 64 KiB including JSON escaping
and headers. It never truncates or infers writer settlement from terminal
content. An exact known checkpoint may display its historical original receipt
with an explicit reconciliation blocker. Source/target alias discovery, global
handoff command occupiedness, verifier launch and activation remain unconverted.
These helpers are not a new positive handoff or format4 issuer.

# Evaluation negative controls

The first evaluation Stop IPC action consults a bounded process-local registry
using exact project, evaluation UUID and review digest. Actual validated native
evaluation registration retains its full conversation/run/request identity and
the original stop Arc before claiming the evaluation or reserving a writer.
Reviewed checks retain their actual flag before their first check owner/effect.
A hit requests only cancellation and skips startup, current Core, history and
body reads. It is not completion or release. The legacy fallback remains for a
miss; an absent registry after restart does not reconstruct a signal.

Cancellation is sticky across both arms and checks, including a concurrent later
arm registration. Existing controls cannot be replaced or reset. The registry
retains up to 64 original evaluations per process and refuses capacity before a
new original claim; it does not evict uncertain originals. Shutdown also refuses
later registration. Positive archived evaluation production remains unsupported.
A historical grant can select an already retained control, but cannot supply one.

# Qualification

This source checkpoint adds 6 joined auxiliary reads, 7 complete-fold controls,
3 retained archive-selector cases, 4 registry controls and 6 joined outer-IPC
ordering/custody cases (26 total). Test native registration is explicitly stubbed
where it supplies a process-local flag; no provider is launched. Source review
and formatting do not imply runtime qualification. The parent integration owns
all native tests. No production store migration, backup, format4 activation or
positive evaluation/helper/handoff effect is performed by this checkpoint.
