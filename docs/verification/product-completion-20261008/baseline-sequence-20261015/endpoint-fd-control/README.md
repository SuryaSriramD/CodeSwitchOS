# Pure-FD differential: frozen source for lead execution

Step 1 / BASE-03 diagnosis only. Derived from the current standalone fileport fixture and its outer original-process owner. This package adds no production owner, provider route, authority or test exclusion. The original repository fixture and tests are unchanged. This specialist has **not compiled or executed** these sources, called Cargo, made socket probes, changed host networking or fetched dependencies.

## Controlled difference

`fd-control-fixture.c` never calls a fileport API, does not include Mach/fileport headers, and does not inspect through a port. The original child still creates the wildcard IPv4 TCP listener with both reuse options disabled, sends exactly one descriptor over the same bounded private SCM_RIGHTS transport, and retains its connection until reaped. The parent retains that actual received descriptor throughout the occupied matrix. `proc_pidfdinfo(getpid(), original_fd, PROC_PIDFDSOCKETINFO, ...)` replaces only the observation primitive; it requires the exact same structure size, AF_INET/SOCK_STREAM/IPPROTO_TCP, LISTEN state, nonzero socket/PCB/generation identity, expected port, wildcard address and absent reuse options. Socket/PCB/generation equality is checked across original helper kill/reap.

The original occupied and released matrices remain byte-identical: wildcard, loopback, assigned IPv4, each with competitor reuse disabled and enabled. Occupied controls require exactly bind failure with EADDRINUSE; released controls require bind success. The original fail-fast behavior is preserved. A first failure means later occupied/released checks were not executed; it is never evidence that all six passed. The exact original descriptor is closed once, with close failure retained, before released checks. No fresh descriptor substitutes for it.

The outer owner in `fd-control-probe.c` preserves the original spawn flags/empty environment, unreaped-child observation, nine-second outer bound, three-second cleanup bound, process-group cleanup, ECHILD behavior and combined primary/cleanup diagnostics. The internal three-second IPC, helper and kill/reap bounds are unchanged. The temporary directory prefix and child argument are distinct from the existing fixture. The only modes accepted are 0 (pure-FD reservation comparison) and 2 (the original malformed-transfer negative control). Mode 1 is deliberately unavailable: this diagnostic does not make the original fileport capability claim or replace that original test.

`fd-control-launcher.c` chooses the exact fixture path at compile time, accepts no caller-selected executable/PID at runtime, runs modes 0 and 2 once each, prints their fixed stage numbers and exits nonzero if either fails. No retry occurs. `source-differential.patch` is a review aid against the original source, not a patch to apply to root.

## Build and run, for the lead only

Review `manifest.json`, the source differential and independent review first. Execute after the central frozen native batch completes, from the repository root. Use a new run directory if this command was ever attempted; do not reuse/overwrite prior evidence. These commands use the already installed Xcode/SDK. They do not download or configure anything. Each source digest must match the frozen manifest before compiling.

The following shell block is provided as instructions, **not executed by the author**. The internal native bounds remain authoritative; there is no heartbeat, retry or timeout extension.

```bash
set -eu
fd_control_source='/Volumes/HD-B1/HD-Projects/CodeSwitchOS/target/completion143/endpoint-fd-control'
fd_control_run="$fd_control_source/run-1"
test ! -e "$fd_control_run"
mkdir "$fd_control_run"
python3 "$fd_control_source/verify-source.py" > "$fd_control_run/source-check.json"
fd_control_cc="$(xcrun --find clang)"
fd_control_sdk="$(xcrun --show-sdk-path)"
"$fd_control_cc" --version > "$fd_control_run/compiler.txt"
xcrun --show-sdk-version > "$fd_control_run/sdk-version.txt"
printf '%s\n' "$fd_control_cc" "$fd_control_sdk" > "$fd_control_run/tool-paths.txt"
sw_vers > "$fd_control_run/os.txt"
uname -m > "$fd_control_run/architecture.txt"
"$fd_control_cc" -isysroot "$fd_control_sdk" -std=c11 -Wall -Wextra -Werror \
  "$fd_control_source/fd-control-fixture.c" -lproc -lbsm \
  -o "$fd_control_run/fd-control-fixture" > "$fd_control_run/fixture-build.log" 2>&1
"$fd_control_cc" -isysroot "$fd_control_sdk" -std=c11 -Wall -Wextra -Werror \
  "-DCODESWITCH_FD_CONTROL_FIXTURE=\"$fd_control_run/fd-control-fixture\"" \
  "$fd_control_source/fd-control-probe.c" "$fd_control_source/fd-control-launcher.c" \
  -o "$fd_control_run/fd-control-launcher" > "$fd_control_run/launcher-build.log" 2>&1
shasum -a 256 "$fd_control_run/fd-control-fixture" "$fd_control_run/fd-control-launcher" \
  > "$fd_control_run/binaries.sha256"
nm -u "$fd_control_run/fd-control-fixture" "$fd_control_run/fd-control-launcher" \
  > "$fd_control_run/undefined-symbols.txt"
# This search must find no forbidden imports. Exit 2 is an error, never absence.
set +e
rg -n 'fileport|mach_port_' "$fd_control_run/undefined-symbols.txt" > "$fd_control_run/forbidden-imports.txt"
fd_control_import_rc=$?
set -e
test "$fd_control_import_rc" -eq 1
set +e
"$fd_control_run/fd-control-launcher" > "$fd_control_run/probe.log" 2>&1
fd_control_probe_rc=$?
set -e
printf '%s\n' "$fd_control_probe_rc" > "$fd_control_run/probe-exit-code.txt"
python3 "$fd_control_source/verify-source.py" > "$fd_control_run/source-check-after.json"
# Preserve all logs and exit status, including a nonzero diagnostic result.
test "$fd_control_probe_rc" -eq 0
```

A failed compiler/import/source check must stop before execution and remain a failed/not-run result. If a build command fails, preserve its log; do not infer the diagnostic ran. The `set -e` block does not run the fixture after a failed compile. A nonzero launcher result is a measured failed control, never an unavailable pass. Retain the frozen source manifest, exact compiler/SDK/OS identity, binary hashes and outputs together. No fresh full-workspace result follows from these two modes.

## Fixed diagnostic interpretation

The combined form remains `100000 + primary * 1000 + cleanup` when cleanup is nonzero. The current observed original result 232041 therefore preserves primary 132 and cleanup 41. In this control, the following fixed stages have these meanings:

| Stage | Meaning |
| --- | --- |
| 0 | All reached required operations for that mode completed; mode 0 requires every occupied/released bind check. |
| 11 | The assigned nonloopback IPv4 control is unavailable. This fails the diagnostic before custody inference. |
| 19 | Original descriptor socket inspection failed. No reservation conclusion. |
| 20 | Original helper kill/reap failed. No helper-death conclusion. |
| 21 | Inspection after helper death failed or socket/PCB/generation identity changed. |
| 120–137 | Original occupied-bind matrix failure, with original address/reuse/detail encoding. In particular 132 is successful reuse-enabled loopback bind. |
| 25 | A released bind control failed. |
| 27 | The original descriptor's checked close failed. No release claim. |
| cleanup 41 | Original outer leader observed/reaped, but original group signal returned EPERM. Preserve separately from the primary failure. |

Interpretation must remain narrow. If pure-FD mode 0 reaches the same stage 132, fileport conversion is not necessary for that measured bind failure in this matched control. If it passes, conversion/custody differences become a focused hypothesis; a single pass does not identify the cause or qualify the original fileport recipe. If it stops at a different prerequisite or observation, report that exact stage without an exclusivity conclusion. Mode 2 validates only its existing malformed-transfer path. Neither outcome repairs or replaces the two enabled fileport tests, proves endpoint containment, or authorizes a later delivery step.

## Source-only checks already performed

The manifest records hashes of the three new C files, this instruction document, differential and verifier, plus the original fixture/outer owner and the local SDK declarations used for `proc_pidfdinfo`. The verifier checks those hashes, unchanged native helper/control bodies, unchanged relevant deadlines, and absence of port-based APIs from every new C translation unit. These checks are source comparisons, not compilation or native qualification. Independent review and lead execution remain separately recorded.
