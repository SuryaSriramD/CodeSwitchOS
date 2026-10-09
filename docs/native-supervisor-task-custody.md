# Original supervisor task custody

The desktop supervisor producer now transfers its original admitted activity
into a same-ledger task slot before scheduling. The slot retains the exact
request, service/Core/blob resource allocation and paired application leases,
original turn registry, Stop/shutdown allocations, and actual Tauri blocking
JoinHandle. A native one-use channel prevents the callback from entering
preparation until that handle is installed. Closed collection refuses a newly
scheduled or unreleased task; its original obligation is retained.

The actual `PreparedNativeSupervisorTurn` remains on the original
`drive_supervisor_request` stack, including retained transport, pending evidence
and unknown acknowledgments. This change does not copy that process into a
status object or reconstruct it from a receipt. The task wrapper is the genuine
producer boundary, but its fixtures use inert callbacks and do not qualify a
supervisor/provider runtime.

The worker receives a non-copyable Run whose activity/task backlinks are weak.
The desktop display ticket also uses a weak broker pointer. The ledger owns the
task and the task owns its real handle; the callback retains exact resources and
controls without owning the ledger, Task, or broker. This avoids a cycle through
a Tauri task allocation. Loss of a broker/reply cannot discard those on-stack
native resources. Loss of the ledger itself removes all positive observation
ability and cannot recreate a collector.

Observation is bounded by the existing native activity limit. Every supervisor
entry must have its exact retained task membership and Resources pointer before
a task-family observation can succeed. Older metadata-only, ineligible, or lost
outer preparation entries remain explicit unavailable coverage. No missing
entry is treated as an unused request. The collector uses try_lock for task
state and only polls an actual completed JoinHandle once; it never blocks a
runtime on a running task. Task-to-ledger is the only nested lock order.

`Running` describes an attached original task. An actual joined return is
always `JoinedRecoveryRequired`, including successful callback return. Missing
handle, poisoned state, lost original, or resource mismatch cannot become
settlement. Native process exit, writer release, other family coverage and
archive activation remain separate obligations. No coverage flag is cleared,
no activity is retired, and no format/schema changes occur.

Original Stop/shutdown allocations are retained independently of task state
locks. Existing desktop negative controls continue to signal those originals;
these observations never supply a replacement control or infer settlement from
Stop. Pending confirmation/body/read failure behavior is unchanged.

Source-only verification: 11 new genuine blocking-task/disposable Store and
paired-lock fixtures plus the existing desktop supervisor ticket fixture
adapted to weak display custody. Selectors are
`native_activity::supervisor_task::tests` and `supervisor_dispatch::tests`.
Formatting and central patch apply checks are completed; native tests and
workspace compilation are parent-owned and have not run for this slice.

Release peer source review completed without a scoped blocker in original
handle/resources/controls, lost handoffs, weak ownership, and the actual producer
join. This is source review only and does not qualify task/process settlement.
