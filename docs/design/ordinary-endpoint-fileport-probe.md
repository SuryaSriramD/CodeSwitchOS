# Disposable endpoint fileport evidence

This macOS test-only source candidate probes one kernel mechanism. It does not
qualify V3 endpoint confinement, register a helper purpose, create a production
activation issuer, or change V1/V2 controls or their failed evidence.

The actual disposable child is the current test executable, selected by one
fixed child test. Fixed SDK `posix_spawn` uses `POSIX_SPAWN_CLOEXEC_DEFAULT`,
`/dev/null` standard streams, cleared environment and a private bootstrap Mach
right. The helper alone creates a wildcard IPv4 listener with both reuse options
false. It transfers a fileport in one bounded fixed message. The receiver checks
the kernel audit trailer against its still-unreaped original child before
inspecting the exact socket identity through `proc_pidfileportinfo`.

The parent then kills and reaps that exact child and checks that the same held
fileport still refers to the original socket. Wildcard, loopback and an actual
assigned nonloopback IPv4 address must all refuse competing binds, with and
without reuse options. After dropping the fileport, each corresponding bind
must succeed. Missing assigned interface, timeout, malformed observation or
unexpected native outcome is a test failure, never successful containment.
No DNS, provider request, credential read or network configuration change occurs.

A separate negative-design test converts the fileport with `fileport_makefd` and
checks the original bound endpoint. This demonstrates why an ordinary provider-
held send right is not an inert, non-droppable lifetime token. A malformed
version test refuses the message and destroys its received right. Kernel,
socket and process identifiers remain private to C; Rust receives only fixed
stage result codes.

This source has three parent probes plus one inert child dispatcher. Selector:
`ordinary_runtime_owner::endpoint_fileport_probe::tests`. Source-only peer review
found no blocker in this disposable scope. Native compilation and execution are
pending central validation. The C functions are linked by the existing provider
build edge; the only Rust callers are `cfg(all(test, target_os = "macos"))`.
Registration is supplied separately in
`/private/tmp/ordinary-fileport-probe-registration.patch`.

Outstanding production boundaries include parent-only and simultaneous
parent/helper death while the provider remains capable, descendants, any
transfer/adoption of usable descriptors, and complete route/configuration/account
qualification. This helper-death probe supplies no answer to those boundaries.
Neither Stop metadata nor a failed/finished phase establishes physical custody
or settlement.
