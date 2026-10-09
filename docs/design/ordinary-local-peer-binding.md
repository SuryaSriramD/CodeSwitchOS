# Original runtime local socket binding candidate

Source-only candidate, 2026-10-09. No tests/builds, provider calls, credential
reads or host configuration changes were performed in this specialist checkout.
This is a prerequisite within the existing Responses gateway, not an activation
issuer or qualification grant.

`OrdinaryRuntimeOwner::bind_original_local_peer` accepts its actual retained
allocation identity and an already accepted native TCP stream. It accepts no
caller PID. The original Child remains unreaped, reserving its process identity;
waitid/WNOWAIT checks liveness before/after the observation. An opaque birth
observation is retained at measured owner creation, before metadata or exposure;
missing original birth cannot be reconstructed at later socket acceptance. ECHILD permanently
fences the runner against later numeric signaling, as existing poll does.

A macOS SDK C shim observes that process's actual FD list and exact established
IPv4 127.0.0.1 connection. It verifies both endpoint addresses/ports, protocol,
process birth time, FD, socket/PCB/TCP opaque identifiers and socket generation.
Two complete sorted FD snapshots must agree; the selected socket and birth are
reread before success. No null-buffer allocation hint is misinterpreted as an
exact FD count. The fixed 1024+1 observation refuses overflow, malformed/short
copies, missing/multiple matches and drift. The fixed stack buffers total less
than 32 KiB. Monotonic 100 ms budget checks surround each SDK call and scan step;
a synchronous kernel call cannot be preempted, but an over-budget result cannot
become success.

The opaque non-Clone/non-Serde/non-Debug observation retains a private duplicate
of that actual accepted connection. Each gateway effect rechecks its original
child, birth and exact same FD/socket generation. No replacement connection is
rediscovered after binding. The gateway has only one accept and keeps its spent
attempt after any failure. After the full reply there are no socket effects;
normal client close does not change provider completion or writer settlement.
Current admission and one-way Stop continue to be checked.

The exported value contains no raw descriptor or identifier accessor. Kernel
identifiers, process details and secrets never enter errors, events or receipts.
Non-macOS implementations refuse. A real runtime whose network owner is an
unqualified descendant also refuses; this code cannot promote that descendant.

The SDK types come from the installed `sys/proc_info.h` and `libproc.h`, rather
than Rust copies of private kernel struct layouts. Primary XNU source examined:
[proc_info.c](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/proc_info.c),
Git blob `c061a09289afe73572456395af70de2cd92b69fc`. Its `proc_pidfdlist`
null-buffer result includes spare slots, while the actual copy returns the
number of complete records. This source is API context; the actual host control
fixtures still must pass. The provider build adds only the already locked exact
cc 1.4.6 edge and uses the host SDK; no downloaded/new dependency version.

Five genuine disposable local child/socket fixtures are authored: original
positive correlation; foreign client/allocation refusal; replaced connection
refusal; changed birth/FD plus original exit refusal; and missing original-birth
refusal without later reconstruction. The joined Send test
now requires a foreign local client to fail before DNS or body parsing. No test
uses a positive peer injection seam. No native tests were run here.

Remaining independent gates include loaded-image provenance, credential and
organization binding, independently derived approved HTTP body, full immutable
configuration/tool/descendant/alternate-route enforcement, provider compatibility,
project consent, policy and budgets. A kernel socket match alone does not prove
these. No production ResponsesActivation issuer or archive cutover is added.
