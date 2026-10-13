# Consumption invalidation fixture: original current proof

Exact source baseline: `cfbb0bdcb620c56dbf5819e82ed45a13e32fe126`. This is a fixture-only repair independent of the new artifact-consumption ownership/history feature.

Native134 ran the worker scope: 93 passed, one failed. `initialization_reply_invalidation_prevents_next_write_without_poll_lease` completed its original error, single initialize write, no provider turn and retained setup Intent assertions. Its genuine independent Store dependency invalidation then made the original Store's private Admission current proof unavailable, so the final zero-attempt metadata snapshot returned the cutover error.

The one changed case explicitly asserts that stale current refusal after all original interruption checks, then completes bounded native Admission inspection on the same Store under one held dispatch guard (at most 4096 native advance calls). Only the final existing zero-attempt/lease assertions follow. No new attempt, retry, provider action, production reader change, clock/deadline change, or automatic refresh of generic snapshots is added. Other interruption cases are unchanged.

Storage peer source review is clear. Rustfmt and exact-base `git apply --check --whitespace=error` pass. No native tests or Cargo run by this agent; the original failed log remains intact. Central regression selector: `worker_artifact::tests::artifact_consumption::initialization_reply_invalidation_prevents_next_write_without_poll_lease` (one declared test); rerun the adjacent initialization interruption tests as appropriate.
