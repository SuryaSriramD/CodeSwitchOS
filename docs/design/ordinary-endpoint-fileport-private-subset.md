# Disposable fileport fixture: private bootstrap subset

This source revision supersedes the registered-slot transport described in
[the prior fixture assessment](ordinary-endpoint-fileport-probe.md). Original
failed runs remain evidence of their exact candidates. Their stage92 result
means the normal-fork child observed no service-slot right; it does not establish
which runtime initialization removed it. The public kernel inheritance code and
libSystem atfork ordering alone cannot resolve closed libxpc behavior.

The three mechanism probes and their shape, version, kernel audit identity,
fileport/socket identity, helper reap, competitor binds, capability conversion,
and malformed-right destruction assertions remain. Inner waits remain three
seconds; the outer nine-second observation and three-second cleanup are unchanged.
No runtime acceptance, provider inheritance, route confinement, or writer-release
proof is added. This is a separate standalone C fixture, never a production helper.

## Namespace and child execution

The fixture asks the real bootstrap server to create a private subset, supplying
its own requestor port. It retains the resulting namespace send right and requires
`bootstrap_parent(subset)` to return its exact normal namespace before registration.
A random 128-bit lowercase name is registered only against that subset. Normal
namespace lookup must report unknown before and after registration and again
before cleanup; lookup within the subset must resolve to the original receiver.
No service is intentionally registered in the normal namespace.

Apple's [published subset contract](https://github.com/apple-oss-distributions/launchd/blob/launchd-842.92.1/liblaunch/bootstrap.h)
describes visibility restricted to the subset and its descendants and requestor
port death causing namespace destruction. The installed SDK still declares the
subset, parent, register, and lookup APIs. The narrow deprecated-call diagnostic
suppression applies only to the two legacy SDK wrappers in this disposable test.
It does not suppress other compiler warnings or qualify an unsupported platform.

The [published register wrapper](https://github.com/apple-oss-distributions/launchd/blob/launchd-842.92.1/liblaunch/libbootstrap.c)
can redirect on `VPROC_ERR_TRY_PER_USER`. The corresponding
[published server condition](https://github.com/apple-oss-distributions/launchd/blob/launchd-842.92.1/src/core.c)
requires a manager without a parent. This fixture verifies its actual subset's
parent before registering. That source is historical, not the current closed
implementation: isolation therefore relies on the public subset contract, and
any failed isolation observation keeps the probe failed. There is no public SDK
register flag that independently disables the wrapper's internal redirect.

The exact build-owned absolute executable is spawned again with
`--fileport-child`, a single fixed mode, and the generated name. The child receives
the actual subset as `TASK_BOOTSTRAP_PORT` through the public spawn attribute.
It looks up its receiver in that namespace. No numeric Mach right, descriptor,
secret, shell fragment, or arbitrary command crosses the argument vector. The
parent's bootstrap is re-observed unchanged. There is no raw fork or manipulation
of registered runtime slots. `CLOEXEC_DEFAULT`, fresh `/dev/null` standard streams,
and an empty environment prevent parent descriptor/environment inheritance. The
child remains within the original outer fixture's owned process group.

## Exact teardown

Before registration, the fixture arms a dead-name notification for the retained
subset send right, giving the kernel a send-once right to a private notification
receiver. It destroys its original requestor receive right after reaping the
child and requires a bounded `MACH_NOTIFY_DEAD_NAME` message with the exact subset
name, fixed notification shape, dead-name type, and two user references. It drops
those two references explicitly, then the notification receiver and the normal
bootstrap observation reference. Cleanup cannot replace an earlier failure with
success. Namespace setup failure destroys whatever requestor was created; a
failed/unknown teardown remains a failed probe and process exit releases local
rights.

The [kernel port API](https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/mach/mach_port.defs)
defines notification registration and per-reference deallocation. The
[port-right implementation](https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/ipc/ipc_right.c)
accounts for the notification's additional dead-name reference. The fixture
checks this concrete accounting before reporting successful teardown.

Fixed stage diagnostics distinguish namespace creation, parent/isolation checks,
child lookup, notification receipt, and reference cleanup. Historical registered
slot stage meanings remain unchanged. The three real probes each include the new
isolation and teardown checks. Compilation and execution remain pending central
review and an exact-candidate recorded run; this document claims no passing result.

## First central run and diagnostic follow-up

The first central run compiled this private-subset fixture. All three mechanism
cases failed at the historical combined stage16 (encoded116041, including outer
group-signal EPERM and exact original reap); the three existing diagnostic tests
passed. The original log remains in
`docs/verification/product-completion-20261008/compile-repairs-20261011/fileport-probe-1.log`.
That combined result cannot distinguish a refused RPC, invalid output right, or
an output equal to the original namespace. None reaches service registration or
socket assertions, and none qualifies custody.

The follow-up separates those outcomes, using fixed categories for bootstrap
privilege refusal, kernel access refusal, unsupported/unavailable method, invalid
destination, other RPC error, invalid right, and the original namespace returned
instead of a child. Historical stage16 and earlier registered-slot stages retain
their meanings. The follow-up performs the same single subset call and does not
retry, choose another bootstrap server, register globally, change entitlements,
or weaken assertions. Its native run is pending central scheduling.
