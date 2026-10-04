# App-controlled command confinement V1 — review checkpoint

This is a **new, synthetic, zero-provider feasibility harness**. No helper compilation, harness execution, provider inference, credential use, or host-policy change is authorized by this file. The lead reviews these exact source/profile/manifest bytes before compiling the fixed helper and deciding whether to execute one control/restricted pair. Historical outer canaries and rejected authenticated verifier profiles are unchanged.

The current result is **unqualified / execution unavailable**. `sandbox-exec` and custom SBPL are unsupported mechanisms; a successful matrix would provide evidence only for the exact recorded host, helper, wrapper and policy. It would not establish a supported macOS 14 product contract. Every result keeps `executionAvailable=false`, `productionQualification=false`, and `descendantQuiescenceVerified=false`.

## Boundary under review

The native policy is installed by `/usr/bin/sandbox-exec` before the fixed C fixture starts. It defaults to deny, explicitly denies network, allows fork, allows only the exact fixture executable, and permits only Apple loader/library reads plus the historical literal-root-directory prerequisite. No blanket `process*`, `sysctl-read`, signal, Mach lookup, sandbox extension, network, credential or user-home allowance is present. A missing startup dependency is an original failure to retain, not permission to widen the policy or retry without it.

All mutable fixture data, including the control run's targets, lives in a fresh mode-0700 `/private/tmp/csc-v1-*` directory. Only the restricted stage's `worker` subtree is writable/readable, with explicit `.git` read/write denials. The fixture receives fresh HOME/TMP/cache directories, a minimal fixed environment, closed stdin, bounded stdout/stderr and `close_fds=True`. It receives no project path, account, Keychain reference, provider executable, shared git/cache, inherited directory/socket capability or shell command. The only non-fixture filesystem read allowances are the exact helper and system loader/library paths. System loader startup may still access those approved runtime resources.

The coordinator measures the fixed helper against a lead-supplied SHA-256, copies its bytes into the private root, records source/profile/manifest/helper/wrapper digests and host kernel information, and checks helper/policy/wrapper bytes again. This is not source-to-binary or signing/entitlement attestation. The source manifest calls that limitation out; the lead should retain the build command and signing inspection with the evidence.

## Observations

A successful unrestricted synthetic control is required before the single restricted run. The expected manifest contains 17 leader probes and 5 detached-child probes. The fixture tests actual byte writes, outside reads/writes/creation/rename/unlink, `.git` reads/writes, synthetic secret reads, symlink traversal and creation of a hardlink to a synthetic outside file. The positive inside files are read back by the coordinator. Restricted protected bytes and relevant names are checked after the probes.

The coordinator binds loopback-only IPv4/IPv6 TCP, IPv4 UDP and Unix-domain listeners. No internet host, real DNS server, host service or account is contacted. The coordinator independently checks accepted connection counts and the received synthetic UDP bytes: the positive control must produce them and the restricted stage must produce none. A failed connection counts as denial only for `EPERM` or `EACCES`, never connection-refused or timeout. Absence of local IPv6 or another required control capability fails the control; no case is silently skipped.

The coordinator deliberately holds one inheritable synthetic file descriptor above 63. Both child launches must observe `EBADF` for that descriptor, confirming closure for this fixed launch. This does not qualify every descriptor type or races in a multithreaded production launcher.

After normal probes, the fixture forks, the child calls `setsid`, closes all standard descriptors, then acknowledges readiness through an internal pipe. The coordinator sends SIGTERM only to its original child leader and observes/reaps that leader. It writes a nonce-bound release file **only after that terminal event**. The detached child then performs its probes and atomically publishes its nonce-bound receipt inside the writable root. The child has an eight-second alarm and finite release loop. This measures effects of a child alive after leader Stop; it does not observe global descendant quiescence. No descendant PID is signalled by the coordinator.

Capture is capped at 64 KiB per stream. The leader has an eight-second deadline, independent one-second drain budget, then a 250 ms reap attempt. The original leader may be killed; detached-child roots remain quarantined. The fixed child alarm is a fixture safeguard, not an arbitrary process-cleanup guarantee. Evidence, roots and every original failure remain in place; there is no automatic cleanup, retry or fallback.

## Lead review and invocation

First inspect all five source/contract files and the pure contract tests. These commands are review proposals, not instructions to run automatically. Run them only when the lead grants the native/fixture slot. The C helper is separate from the production runner.

From this directory, compile the reviewed fixed helper with literal argv (no shell interpolation in the coordinator):

```text
mkdir -p .build
/usr/bin/clang -std=c11 -Wall -Wextra -Werror -O0 canary.c -o .build/canary
/usr/bin/codesign --verify --strict .build/canary
/usr/bin/codesign -d --entitlements :- .build/canary
/usr/bin/shasum -a 256 .build/canary
python3 -m unittest -v test_contract.py
```

Record the actual compiler/version, compile arguments, source hashes, helper digest, signing output and host measurement in the lead's evidence. No binary is prebuilt or bundled by this source checkpoint. A compile/signature failure must remain a recorded failure.

The one native attempt is then:

```text
python3 run.py --run --expected-helper-sha256 <the reviewed 64-character helper digest>
```

The CLI accepts no arbitrary command, program path, policy path, host target, project root or profile override. It copies the fixed `.build/canary`, fails a mismatched hash before launching, and starts no restricted run if the positive control fails. The printed `evidence/result.json` points to retained raw stdout/stderr, per-stage process observations, descendant receipts and exact source/profile/manifest bytes. Exit 0 means the local matrix was accepted; production execution remains unavailable.

## Remaining boundaries

The expected manifest explicitly leaves Mach lookup/register, AppleEvents, launchd, POSIX shared memory/semaphores, inherited Mach rights, sandbox extensions, other IPC families, non-loopback egress, resolver API/DNS, IPv6 UDP, arbitrary build tools, tool-less provider behavior and provider auth/egress unqualified. A `.git` synthetic denial does not prove all live/shared Git layouts. Root replacement/rename races and immutable capture need separate fixtures and design. Never copy a potentially changing quarantined root as an authoritative snapshot or release an uncertain owner.

A supported separately signed App Sandbox helper would require a distinct deployment/container/entitlement design. EndpointSecurity descendant tracking has its own unavailable entitlement and OS-version constraints. Neither is implemented or implied here. Official runtime inference/auth/egress remains separate from these credential-free command workers; no previously rejected credential or `*:443` grant has been revived.
