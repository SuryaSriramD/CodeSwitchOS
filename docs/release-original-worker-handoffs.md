# Original release worker handoffs

This source-only increment repairs the existing installed-verification and
candidate-download outer workers. It adds no updater phase, durable namespace,
schema, installation control or positive settlement. No native test, tool, app
verification, network transfer, bundle copy, backup or installation was run.

The actual setup-owned Original now validates its original Held ticket, exact
Resources Arc and exact retained slot under the existing NativeActivity gate.
While that gate is still held, the slot spends its one scheduling attempt,
retains the actual JoinHandle, and releases a start latch. Verification gains the
same latch already used by download. A collection between initial registration
and this handoff refuses the start; no UUID, thread or resource reconstruction is
allowed. Already admitted/running work remains retained and unresolved. This does
not claim collection can stop every later effect of an already-running producer.

Identity and download status now take a finished original handle and mark it
joining, release thread and outer broker mutexes, join the actual thread, then
validate the same one-shot join state before publishing the observation. An
in-flight, missing, poisoned or lost join remains unavailable/recovery-required.
Thread-local teardown may reenter status without waiting on a held broker/thread
mutex. Actual thread completion never establishes descendant settlement, artifact
verification, safe resource shedding or permission to install. Negative Stop
still signals independently and never performs this join.

Seven authored tests use disposable native resources and actual outer threads.
They cover collection after registration, both handle-before-latch boundaries,
actual identity/download TLS teardown with reentrant status, and lost/in-flight
joins. Production trust remains unprovisioned; the actual positive worker test
requires that refusal before any installed-image effect. None is a successful
signed release/download or process-tree qualification.

The implemented desktop flow remains original identity verification -> inert
current-base/cohort plan -> one retained artifact transfer -> same-worker bundle
preparation, with exact status/Stop/recovery. Previous-bundle preservation has a
native producer but no actual desktop caller, and its separate original retention
directory/installed-source join still needs design. Installation remains blocked
by complete all-writer exclusion, exact live compatible backup, original previous
bundle ownership, final replacement acknowledgment/atomic primitive, launch-health
and rollback custody, plus production publisher provisioning and signed artifact
qualification. Historical receipts and these joined outer workers supply none of
those missing grants.
