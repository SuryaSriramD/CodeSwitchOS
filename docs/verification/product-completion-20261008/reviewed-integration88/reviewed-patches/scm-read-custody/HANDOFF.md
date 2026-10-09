# SCM status/diff actual read threads

Source only; no native/frontend jobs, Git changes or root edits. Thirteen task and four native fixtures authored, UNRUN. Bases are exact composition26 over frozen root3a83ca1 plus reviewed SCM mutation/IDE/candidate integrations. Parent permits these existing bases after those integrations; never overlay the entire edited tree on another root.

IMPORTANT: this package replaces the withheld old58751 source hashes. Central registration patch is structurally unchanged; use the NEW manifest/new files and this publication contract, not the pre-rendezvous backup.

Five new and five central paths are listed with exact hashes in manifest.json. No Cargo/schema/namespace change. Actual status/diff IPC retains actual std thread before start; no second same-original scheduling attempt. Final current runtime and Store access checks happen on the worker, which publishes the one-use response under both guards. This is the authorized exact IPC read's linearization. Slot/activity acquisitions inside Store are strictly nonblocking to avoid the real IDE activity→Store inversion. On refusal all native guards drop before a negative-only finalizer completes the reply, including poisoned/lost ledger custody; original uncertainty remains. It then releases all guards before waking; Poll does no SQL/runtime work. A subsequent IPC cannot reuse this result as a cached authorization.

Data rereviewed final nonblocking publication, negative completion and both opposing-lock/poison fixtures; scoped clear, superseding the incomplete cross-family audit. Release rereviewed the corrected nonblocking publication/error path and both new cross-family/poison fixtures; scoped clear, superseding prior incomplete isolated lock audit. Earlier handle/waker/join source review remains separate. Native qualification remains unrun until parent central batch.

Selectors:
- native_activity::scm_read::tests:: (13)
- source_control::tests::content_read_tests:: (4)
- existing source_control::tests:: and desktop source_control owner/recovery regressions

The new fixtures deliberately distinguish revocation BEFORE final publication (refused), from revocation AFTER a response was authorized and published (original response remains one-use, later IPC refused). Poll is exercised while real Store/runtime locks are held, and real Wake checks every guard is free. Existing actual-handle/lost-Reply/closed-collection/no-retry/TLS-join assertions remain.

See docs/scm-read-task-custody.md for lock order and limits. Resources/service/session/blob/paired leases remain retained after payload/handle shedding. Eight outstanding stacks/payloads and existing4096 original entries remain intermediate bounds. No original eviction, descendant settlement or all-writer readiness. The synchronous mutation-task inspection and detached duplicate/recovery workers remain explicit next conversion work.

Current final correction specifically adds actual activity→Store/slot→Store contention and poisoned-activity negative completion controls. No root source, Git, compiler or runtime tests were touched.

Responsiveness limit: retain still calls observe(true) on prior finished read handles synchronously before admission; a platform TLS teardown may therefore delay that path. This slice removes Store/runtime work from Reply::poll, not every possible IPC-side join. Broader asynchronous join ownership remains open.

Final fixture-only coordination: a cfg(test) atomic is set AFTER original publication/error finalization and actual Wake. Helpers wait without taking the reply slot, then still check actual handle is_finished and OS join under the same ten-second deadline. It is not a join/settlement proof; it prevents fixture polling from stealing the production try_lock. Release narrow rereview clear; native production correction is unchanged.
