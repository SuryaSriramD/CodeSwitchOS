# Disposable endpoint fileport evidence

This macOS test-only fixture studies fileport custody and capability. It creates
no production endpoint owner, helper purpose, runtime qualifier or writer grant.
The positive mechanism remains **failed** on the measured host.

## Preserved failures and corrected private transport

Native attempt80 failed message-shape checks after an earlier fixture replaced
the bootstrap port. Subsequent registered-port and private bootstrap-subset
experiments also failed; the private subset API was unsupported on this host.
Those original results and their fixed diagnostic meanings remain unchanged.

The replacement is a fixed standalone C executable compiled into Cargo OUT_DIR.
Its launcher preserves normal bootstrap, clears the environment, uses
CLOEXEC_DEFAULT and a new original process group, and retains the exact unreaped
leader. It keeps the original nine-second outer deadline and three-second
cleanup deadline. ECHILD forbids another numeric-PGID signal. Unexpected exit or
cleanup remains failure. No unrelated process or system service is adopted.

Only a private 0700 mkdtemp directory under /private/tmp and one AF_UNIX endpoint
are created. The parent retains a no-follow directory descriptor. The spawned
child connects with no inherited IPC descriptor. The parent requires the kernel
LOCAL_PEERTOKEN effective user and PID to match the original unreaped child.
The child sends exactly one 16-byte frame and one SCM_RIGHTS listener descriptor,
then uses SHUT_WR for exact frame EOF while retaining the connected peer until
it is reaped. Closing the channel immediately was observed to destroy the peer
credential observation; its failed private diagnostic runs are retained.

The parent allows no second peer, retry of the send, expanded frame, extra
right or extended deadline. It closes received descriptors on malformed input,
converts the exact received listener to a fileport, and closes that descriptor
before the existing lifetime assertions. Cleanup uses the retained original
directory identity and exact socket entry. This proves no cross-process Mach
fileport transfer or official-runtime post-exec inheritance.

## Mechanism assertions and actual outcome

The child alone creates a wildcard IPv4 listener with both reuse options false.
The parent checks the original socket through proc_pidfileportinfo, kills and
reaps its exact original child, and requires identical socket identity afterward.
Wildcard, loopback and an actual assigned IPv4 competing bind must each refuse,
with and without reuse. After the fileport is dropped, each bind must succeed.
The capability mode additionally requires fileport_makefd to recover the same
endpoint. The malformed mode requires rejection and descriptor cleanup. None of
these assertions or deadlines is relaxed.

The corrected private fixture was compiled with -Wall -Wextra -Werror. Modes 0
and 1 fail the reuse-enabled loopback bind: the competing bind succeeds. A
separate control retaining a normal FD fails the same assertion. Thus these runs
do not establish an exclusive wildcard reservation. The malformed mode passes.
The positive-mode diagnostic is 232041: original failure132 and cleanup41
(original leader observed/reaped, group signal EPERM). This never becomes a pass.
The standalone probe still owns cleanup and no external PID is signalled.
[Exact private sources, hashes and results](../verification/product-completion-20261008/fileport-private-transport-20261012/result.json).

Apple's pinned XNU in_pcbbind implementation sets wildcard matching only when
reuse options are absent; its conflict lookup then uses that selection. That
published implementation is consistent with the measured same-user control,
not a claim that a source revision identifies this shipping kernel.
[Apple bind implementation](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/bsd/netinet/in_pcb.c#L773-L1001).

Fixed diagnostics106–140 describe only the new private transport and exact
competing-bind failures; all earlier meanings are retained. Rust receives no
socket, port or process identity. The three original native probes remain real
asserting tests and require fresh assembled execution after integration.

There is no DNS, provider request, credential read or host network change.
Production parent/simultaneous death, descendants, transferable capabilities,
actual provider/account/runtime qualification and writer settlement remain open.
The stronger-isolation assessment remains conditional and needs its own
provisioned guest and entitlement; this fixture enables none of it.
