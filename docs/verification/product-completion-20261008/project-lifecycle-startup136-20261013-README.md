# Selected lifecycle on the original startup worker

Base: `7a675ffbada4f936dc53d43d6a5a1e86390e9eac`, including reviewed lower/upper lifecycle and the corrected `service::CoordinatorService` import. The central reader switch is separate.

The actual unpublished startup worker inspects the selected project's lifecycle after Provider/Admission metadata initialization and before runtime, recovery and inbox publication. The retained upper owner holds the exact original `BackupStop` through a private cancellation enum; the encapsulated true-only token is unchanged. No raw atomic reset API exists. Each step has the original 120-second deadline and Core/source checks; startup/UI locks are not held during pages. The selected catalogue identities/revisions are rechecked before publishing the bounded observation. This selection is target metadata, not a protected-current project or execution grant.

Missing/corrupt proof is explicitly unavailable and does not repair legacy data or authorize scoped access. A stopped original returns an error before runtime publication; final Startup completion also rejects a successful initializer result if its same Stop is set. The new optional startup observation records only bounded metadata. A valid deleting/deleted observation does not reopen the project.

Source fixtures cover actual encrypted cold inspection with no writes/selection change, Stop before the first page and after an actual page, genuine tracked worker success-after-Stop refusing runtime publication, unavailable legacy source and no selection. Existing owner tests add exact shared BackupStop cancellation. Storage and Connections reviewed production/tests; rustfmt and standard patch checks pass. No Cargo/native run was performed here.

Unjoined routes remain explicit: later project selection needs a retained target inspection before any existing selection fence; early ordinary Send requires its own retained preparation barrier. Startup warming alone does not establish those routes or global lifecycle closure. Other pending historical projects restored by startup may remain unavailable until separately inspected.

Native filters: `startup::project_lifecycle::tests::` (4 tests), `project_lifecycle::current::tests::startup_stop_retains_exact_sticky_token_before_and_during_original_pages` (1 new test).
