# Actual process-free SCM read path

Ready for parent source review; source-only, all fixtures UNRUN. Apply registration.patch to existing files, copy manifest new_files only. Base is exact integration89 ce8a86ed0d51d2513b105f0c3207924a2d2c4b1f. No dependency, lockfile, schema or persistent namespace changes. Do not copy the whole edited tree over another composition.

Actual status/diff, registered copy/generation resolution and restarted-status lookup now use existing pinned vendored git2. Legacy mutation CLI and stored requests remain intact; its exact current-token guard recognizes both unchanged old CLI tokens and freshly verified native tokens. Unsupported repository forms explicitly refuse; there is no CLI fallback in the native read graph.

Same-thread GitLaunchObservation spans actual source/copy reads through final current Core/catalog/lifecycle publication. A private-constructor non-Send ProcessFreeScmRead reaches only the fixed desktop response-slot path. It is negative evidence for the audited graph, not process settlement or admission authority. Resource shedding is NOT part of this package; separately layered revised shedding must require this actual proof.

Primary-source/API review: release reviewed pinned native library APIs and six workspace fixture groups; data reviewed actual native caller/copy/generation/proof boundary and four joined groups. Both are source-only. Parent review and native qualification remain pending.

Authored selectors:
- codeswitch-workspace: source_control::native_read::tests:: (6 groups).
- codeswitch-orchestrator: source_control::tests::native_read_tests:: (4 groups).
- Existing desktop native_activity::scm_read::tests:: remains a required joined regression scope.
- Existing full source_control scopes in workspace/orchestrator cover old CLI token/mutation behavior.

Formatting and copied-base patch dry-run pass. No builds/tests/jobs/root/Git mutations performed. Internal libgit2 config/status/index/list allocation and traversal cannot be interrupted by the surrounding checks; this is NOT a hard 10-second or total-heap proof. See the new SCM process-free read document for exact unsupported forms, original-byte/token semantics and limits.
