# Publication approval and original-action UI

The native publication workflow is exposed through strict metadata-only IPC and a persistent renderer owner. The review connects an authenticated saved local preview and selected native check to a matching, independently saved publication grant. Content approval binds the exact preview, Git object manifest, REST manifest and native check reference. Unverified check requirements remain visible and prevent preparation.

A native action UUID is retained before submission. Lost replies trigger inspection of the original; status observation is bounded to 40 reads at 250 ms, with no automatic preparation, approval, activation, publication or reconciliation retry. Stop has an independent path and remains monotonic across late replies. Missing list entries do not erase original uncertainty. Source/project changes invalidate positive selections while preserving recovery metadata. Renderer fields never supply credentials, qualification flags, native runtime owners or raw HTTP requests.

Native joins use retained asynchronous observer tasks following the existing supervisor pattern. Both original and observer handles are stored before release; original OS-thread joins happen outside task/runtime/activity locks. Status/list only poll the retained observer Future and require actual completion before publishing joined metadata. Publication resources remain held; there is no invented workflow settlement. The shared read-only history worker can retire only after both actual joins, exact resource checks and original response custody succeed.

This interface does not qualify a publication runtime, certify native check descendants or establish local-beta acceptance. Those producer and installed-validation gates remain unavailable. No GitHub request or credential access was performed during this implementation.

Initial product-source desktop typecheck passed. The first test-inclusive typecheck identified fixture-only readonly transport assignments and a generic mock type; those fixtures were corrected without changing production validation.

The first focused Vitest command selected workflow, check, local-preview and consent suites. No test was collected: all four fork workers timed out during startup, with 0 ms transform/setup/import/test time (240 seconds total). This is a failed test harness run, not a passing product test. Assertions and worker deadlines were not changed. The original tool output is retained in this task. Native tests remain assigned to central integration.


The corrected full desktop typecheck passed. Reusing the already installed identical internal-volume dependency graph (no package or lockfile change) resolved the fork-start problem. The focused rerun passed all 28 tests across the workflow, check, local-preview and consent suites in 2.60 seconds. The worker count, assertions and deadlines were unchanged. `focused-tests.log` retains the passing output. No native test or installed GitHub qualification is inferred from this frontend result.


## Original saved outcomes

The existing retained local-history reader now supports a fixed original publication workflow and exact record revision. Its existing authenticated journal reader rechecks original protected records, current Core and lifecycle under the same Store guard through response publication. Historical outcome data never populate active workflow owners, approvals, HTTP workers or credentials. The UI accepts a saved workflow ID and record revision and labels results as historical; it cannot resume or repeat a publication.

The expanded focused run passed 34 tests across five suites in 2.61 seconds (`history-focused-tests.log`). Full desktop typecheck also passed after this slice. A native source regression exercises exact revision/project/original refusal and confirms historical reads create no new command; native execution is pending central integration. Separate actual TLS teardown and retirement-contention regressions cover the retained history worker correction, also source-only here.
