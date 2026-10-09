# V2 coordinator policy parser repair candidate

Source-only correction, 2026-10-09; not an OS qualification receipt.

Central attempt55 retained its original failure at
`docs/verification/product-completion-20261008/integrated-native-attempt55/runner-egress-v2-process.log`.
The unrestricted actual owned-interface matrix passed; the restricted helper did
not execute because sandbox-exec rejected the literal IPv4 host in its network
address syntax (`host must be * or localhost in network address`). This was not
a demonstrated network denial.

The separate V2 candidate now encodes `localhost:<original port>` with `remote
tcp4`. Its actual IPv6 `::1` and IPv4 UDP positive listeners also use that same
port. A changed-port request is refused by the V2 decoder. These controls must
prove family and transport denial, rather than incidentally prove a different
port is denied. Existing assigned IPv4 same-port, alternate-port, UNIX, file,
configuration, fork, direct foreign exec and both self-exec epoch assertions and
deadlines remain intact. Listener setup failure is a failure, never a skip.

Only a new genuine control run can establish whether this encoding is supported
and enforces the intended routes on this host. The `localhost` expression is not
independent proof of a single IPv4 address or all possible loopback aliases; any
uncontrolled reachable alias remains a qualification gap. No production profile
or accepting activation follows from parsing this source. The historical V1
policy, tests and their unavailable-127.0.0.2 evidence remain unchanged.
