# Original Skills Save activity custody

The setup-owned NativeActivity ledger now admits the actual Skills Save original before native source preparation and durable intent. It holds the existing original slot, exact service/Core/BlobStore allocations and paired application lock lease, and the original output parent/file descriptors. A receipt or history query has no path to create this owner.

The actual chooser runs on one retained worker. Its JoinHandle is stored before a one-use start channel releases the callback. Only then does that worker queue the native main-thread chooser and wait for its destination. The AppHandle is dropped after enqueue so the blocked worker does not retain a managed-ledger backlink. Losing the IPC reply clears its executor waker and leaves the worker/slot intact. Task and Registry ledger links and the running callback's task link are weak.

Collection closes new admission and chooser scheduling. Already admitted work remains visible; it invalidates observation generation before native/file effects, and its locked slot cannot appear empty. Poison, missing task/handle, lost start handoff, and callback panic are recovery obligations. A finished callback is not a joined thread; actual join occurs outside slot/task/activity locks. Even joined tasks remain recovery obligations, with no resource settlement or activation token.

## Explicit resource bound

Every retained task remains charged, including saved/cancelled originals and definite read-only preparation failures. The app-instance family admits at most 8 originals and retains at most 64 MiB of charged original source storage. Each original starts with a conservative 28 MiB source reservation before capture; charge can only shrink to the native owner's measured retained size. Registry replacement cannot bypass the family account. The native save already drops full prepared body on known terminal outcome, but its retained slot, resource Arcs and output descriptors are not shed in this slice. Consequently the ninth completed save in the same app instance also refuses before durable intent. This conservative bound needs a separately proved terminal-resource closure before more live saves can be admitted; it is not a durable journal/history count cap.

The existing history discovery and exact status API remain read-only and independent. Reopening an app can inspect authenticated original receipts but cannot adopt or replay an old chooser/writer. An empty current-process family does not account for historical obligations. The global `ExportHistorySkillsAndDiscovery` missing-coverage marker remains unchanged.

No native chooser or user output was run during source authoring. Thirteen disposable Store/thread/file fixtures were authored; root owns all native qualification.
