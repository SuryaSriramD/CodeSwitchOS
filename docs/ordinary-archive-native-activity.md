# Historical archive activity participation

The historical origin driver held the original Store, Core, blobs and paired application locks, but it did not appear in the app-instance NativeActivity ledger. A collector could therefore miss the live driver even though the frozen database stamp correctly rejected unrelated writes. This slice joins that actual desktop driver to the existing ledger; it creates no additional registry or durable migration state.

The driver first reads the authenticated archive mode. Only an existing Frozen epoch and manifest can select this operation. It then admits one ArchiveBackfill ticket keyed by the selected project before cloning its backend or opening the full source census. The resource entry retains the exact service/Core/blob Arcs, sealed application lock lease, project, epoch and manifest digest. The completed census must match that original descriptor. A failed census leaves explicit recovery-required activity and original resources rather than a successful empty pass.

Each step uses the same ticket and the same retained native driver/census/stamp. The ticket checks exact resource allocation and frozen scope, and invalidates prior activity observations before entering the native step. No activity lock is held across Store or DTO callback work. Closing collection rejects new passes but does not erase already admitted work. A held pass remains visible during its exact original retry; unrelated Store changes still interrupt it through the original stamp. This bookkeeping adds no Store writes and does not reparse a journal behind each step.

There is no positive retirement path. CompleteHistoricalCoverage is historical accounting only. Losing the driver, including after a committed reply is lost, keeps LostRecoveryRequired plus its exact resource allocation in the existing ledger. A second pass for that project cannot remint a ticket in the same app instance, even with a changed epoch. Protected receipts remain independently readable. A different app instance must authenticate a new complete census of the original frozen sources and durable witnesses; that is not reconstruction of the old live ticket or execution authority.

## Remaining activation prerequisites

- This driver participates in the setup-owned ledger supplied by its native caller. No startup/IPC invocation, freeze initializer, activation call or format4 emission is introduced.
- Collection still reports all existing MissingCoverage categories. No empty-list or historical-complete flag is a quiescence token.
- Legacy producer freeze/drain, foreground and detached publication/admission coverage, unresolved native owners, missing historical bodies/omissions and all other mandatory producer families remain independent gates.
- The existing full frozen census remains bounded and is not a large-history/10k qualification. A resumed pass recaptures it once; per-step work reuses its exact sealed snapshot.

The source-only fixtures use actual temporary Store/Core/paired locks and the genuine frozen auxiliary publication path. They cover closed collection, missing native census evidence, immutable scope/resource substitution, per-step observation invalidation, unrelated-write interruption, committed lost reply, preserved protected receipts, and same-app remint refusal. Tests deliberately keep native writer obligations unresolved and assert no archive activation. No native jobs, real user stores, backups, migrations or provider effects were run in this specialist checkout.

Central registration is limited to the new child module, ArchiveBackfill family, required-resource begin check and typed resource scope. Schema9 and reserved format4 are unchanged.
