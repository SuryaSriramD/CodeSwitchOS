# Candidate and saved-review native custody

This source slice joins candidate creation and saved review preparation to the
existing setup-owned NativeActivity. It grants no application, check, provider,
backup, migration or installation authority, and global coverage remains false.

The exact immutable request and independent Stop token are registered before
runtime extraction or native Inputs. The same resource-bearing original retains
its service, Core, blob store, paired leases, actual worker handle and fixed
cancellation timers. The handle is installed before the start latch is released
under the collection gate. A lost reply or missing broker summary never admits
another attempt for that request. Retried persistence stays on the original
worker with the original borrowed preparation.

All four review deadline layers use the fixed ReviewDeadline worker. A native
outer timer scope records actual handles before those timers can run. Inner Drop
only disconnects the wake channel. Worker and timer joins occur at outer task
observation with no ledger, runtime or Store lock held. Unscoped existing read
paths retain their previous behavior and do not gain a tracked-owner claim.

Candidate publication and review sampling/publication are synchronous functions;
the review never calls the workspace sampler's application advance method. A
private marker can be produced only by the fixed callback after successful
publication and return of its borrowed native stack. That marker alone cannot
discard resources. The actual worker must have joined, every recorded timer must
have ended and joined, current exact native resources must still match, and the
original successful receipt must be reread and match. Unknown, panic, partial,
missing or damaged outcomes retain their resource owners. No process-descendant
settlement is inferred from these synchronous operations.

After those checks only heavy resource Arcs are shed. Exact occupied request and
activity identity stay in the existing ledger. Eight heavy originals are allowed;
there is no new per-family terminal lifetime cap. The existing global 4096-entry
identity bound remains an interim limitation. Safe durable tombstone pruning and
complete restart absence proof are not supplied by this slice, especially since
older candidate readers do not independently discover every Q-only survivor.

The scoped call graph is desktop fixed create/review -> native retained candidate
compute/publication or review Inputs/sampler/publication. Candidate decode opens
authenticated blob streams and performs in-memory snapshot merges; it does not
materialize a copy. Review sampling calls only prepare_candidate_application and
reads manifest/before-xattr data, never RetainedCandidateApplication::advance.
The sampler reads descriptor-relative roots/files/xattrs and fgetattrlist volume
capabilities. Its initial and final application_git_binding calls parse bounded
Git metadata with candidate_destination::Control; that fourth nested deadline
now uses the same retained timer scope. The metadata parser launches no Git
process. Snapshot materialization deadline workers and actual application effect
methods are not reachable from these two fixed callbacks. This source call-graph
audit is not a generic callback or process-descendant completion proof.

Other candidate read/cache workers, actual application/check processes, learning
checks and the remaining producer families still require their own custody
joins. Source-only fixtures do not qualify all-writer readiness.
