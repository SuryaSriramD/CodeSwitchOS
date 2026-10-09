# Project baseline capture custody

The desktop `capture_project_baseline` caller admits one original native activity before obtaining the startup runtime. Its bounded command key fixes a native UUID in the setup-owned ledger; losing registration, a reply, or a worker cannot make that key absent. An unresolved capture also prevents a different command from bypassing the original obligation.

The actual worker retains the same service, Core, BlobStore, paired application-lock leases, capture state and capture gate. Its actual thread handle is stored before the start channel is released. The ledger retains the task, but task/runtime and task/ledger backlinks are weak. Neither the worker nor a pending publication retains the whole DesktopRuntime through a ledger cycle.

The first call runs the existing native capture implementation. An explicit retry addresses the same retained thread and can only use its original PublishedCapture or recover that request's completed metadata acknowledgment. It never re-traverses the source after a failed first attempt, even when pending state or all durable observations are missing. Lost and uncertain results remain held. Existing native capture lifecycle checks and expected chunk manifests remain the effect authority.

Collection prevents new admission and an unreleased worker start. Already admitted mutation remains visible and changes the ledger generation. It does not promise to cancel an in-progress capture. Read-only collection can join the original thread only outside task/ledger locks; missing, poisoned or in-flight join custody refuses observation. Reply cancellation drops the executor waker outside the task lock and does not drop or replace the original worker.

This slice retains at most sixteen capture originals for a desktop session, with each request limited to 64 KiB of serialized input. A successful capture permits the next user capture, but its prior activity remains recovery-required and still counts toward the retained limit. The bound is a conservative session limit, not measured long-session acceptance or a proof of total heap usage. Unknown work is never evicted to admit another capture.

No completion, idle state, durable phase or thread return grants physical settlement, complete all-writer coverage, backup readiness, archive activation or installation authority. Startup-restored metadata does not recreate this process-local worker. Other actual producer gaps and restart recovery remain independent obligations.

Thirteen source fixtures cover original reply loss, before/after-commit acknowledgment loss and unwind, vanished in-memory publication, all-absent failure, admission/collection races, request and resource replacement, spawn/panic loss, retained capacity, weak ownership, actual TLS teardown, concurrent reply custody, and canceled-waker/missing-handle behavior. They are authored but unrun in this handoff; central native validation is required.
