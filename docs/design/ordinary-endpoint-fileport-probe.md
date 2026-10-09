# Disposable endpoint fileport evidence

This macOS test-only source candidate studies fileport custody and capability.
It does not qualify V3 confinement, register a helper purpose, create a production
activation issuer, or change V1/V2 controls or their failed evidence.

## Preserved failure and corrected transport

Native attempt80 selected the actual three probes. All failed fixed stage45:
the required inline message size differed from the expected fixture message.
That observation does not identify the unexpected sender. The prior harness
replaced TASK_BOOTSTRAP_PORT while executing the Rust test binary; a system
bootstrap service endpoint is not a private application message channel. These
failures remain recorded. The replacement never enlarges the receive buffer,
consumes unrelated messages, retries a too-large receive, or changes the inner
three-second deadlines and exact shape/audit checks.

The replacement is one fixed standalone C executable compiled into Cargo
OUT_DIR with the already-locked SDK compiler edge. It is not a shipped resource,
helper purpose or accepting-runtime artifact. Its SDK launcher uses normal
bootstrap, CLOEXEC_DEFAULT, a new original process group, cleared environment
and /dev/null standard streams. The synchronous Rust test owns this launcher
until the exact original is reaped or ownership loss is reported. WNOWAIT keeps
the original leader unreaped before negative group cleanup; ECHILD is sticky
and forbids later numeric-PGID signals. An outer nine-second observation bound
plus bounded three-second cleanup is additional to the unchanged inner bounds.
Unknown exit or cleanup stays a failure.

Only the standalone C process changes its registered-port table. It checks the
fixed task-info result for one thread, snapshots all three slots, and refuses
unless SERVICE_SLOT is empty. Existing slots are preserved. It temporarily
registers its private receive endpoint, forks one direct C child, and restores
the parent's original table. The child obtains its own local Mach names with
mach_ports_lookup, clears only the temporary slot, restores its table, and then
performs the socket fixture. No Rust/app registered table or special port is
modified. Occupied slots, unexpected cardinality, registration/restoration
failure or a threaded fixture refuse. This controlled child never execs again:
the result is explicitly NOT official-runtime post-exec inheritance evidence.

The inheritance contract is grounded in Apple's pinned
[mach_ports_register documentation](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/osfmk/man/mach_ports_register.html)
and [task IPC implementation](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/osfmk/kern/ipc_tt.c).
The latter copies registered rights into a child independently of the bootstrap
right; register replaces the task-wide table. The installed SDK mach_init.h
reserves three runtime slots. Therefore the fixture does not treat these slots
as a concurrent application namespace or infer safe use in the multithreaded
Rust test host. Actual current-OS behavior remains for the central native run.

## Unchanged mechanism assertions

The direct C child alone creates a wildcard IPv4 listener with both reuse
options false. It sends one bounded fixed message with a fileport. Its parent
checks the exact shape, version and kernel audit sender against the original
unreaped child, then reads exact socket identity through proc_pidfileportinfo.
It kills and reaps that child and requires the held fileport to keep the same
socket. Wildcard, loopback and an actual assigned nonloopback IPv4 address must
refuse competing binds, with and without reuse. After dropping the fileport,
each corresponding bind must succeed. Missing assigned interface, malformed
observation, timeout or unexpected native outcome is a failure.

The negative-design case converts the same fileport with fileport_makefd and
checks its original bound endpoint. An ordinary send right is thus being tested
as a usable socket capability, not presumed to be an inert lifetime token. The
malformed-version case destroys the rejected received right. Kernel, socket
and process identifiers stay private to C; Rust receives fixed stage codes.
No DNS, provider request, credential read or host network change occurs.

Exactly three real tests remain under
`ordinary_runtime_owner::endpoint_fileport_probe::tests::`. The old inert child
entry is removed. The launcher is linked by the existing provider build edge;
its only Rust callers remain macOS cfg(test). The standalone executable may be
built during macOS package compilation, but no production path or packaging
registration references it. This candidate is source-only; central compilation
and execution are pending.

Production parent-only/simultaneous death, descendants, transferable usable
capabilities, official runtime exec, and full route/configuration/account
qualification remain unresolved by this fixture. Neither process exit, Stop
metadata nor a passing mechanism probe establishes production containment or
writer settlement.
