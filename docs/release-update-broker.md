# Native installed-release verification broker

The desktop setup creates one native verification UUID and one broker. Its start,
status and Stop commands accept no path, publisher, release metadata, rollout
identity or serialized owner. The first start registers the fixed ReleaseIdentity
activity family before extracting the actual service, Core, BlobStore and paired
application-lock leases. Family-wide occupiedness includes lost scopes: creating
another broker or UUID in the same setup ledger cannot bypass an earlier attempt.

Before starting the worker, the exact activity Resources retain a sealed slot
with those original native sources. The slot owns the actual thread handle and
an owned installed verifier; the verifier keeps the same Arc<CoordinatorService>
and Store, with the borrowed API still available. The verifier never moves out
of its mutex during work. Neither the slot nor its resources refer back to the
ticket, ledger or broker, so retaining uncertain child/process ownership does
not introduce a permanent reference cycle. Dropping the controller records lost
activity and cancels its original token; the ledger keeps the slot and leases.

Only one thread may start. Repeated start calls read that original state. Missing
enqueue results, poisoned state, panic or a missing handle never remint work.
Status polls a retained asynchronous observer before displaying the result. The
observer performs the actual OS thread join outside status, broker, Store and
activity locks; native thread cleanup cannot block a status call. Its original
handle remains retained before scheduling, and its actual join outcome survives
metadata contention. Both native join completion and observer completion are
required; a terminal label or `is_finished` is insufficient. Join is not
process-descendant settlement.
Stop sets an independent atomic token before trying any owner lock. It may enter
poisoned state only to cancel the original native checks, never to regain positive
verification or remove the activity record. Its acknowledgment is requested-only
and does not wait for runtime extraction, status locks or the original worker join.
Pending checks retain their existing
deadline and Core guards. Source admission failure also remains a spent broker
attempt for this setup; no inferred-absence retry is offered.

Production publisher trust is still absent. The default worker therefore reports
that prerequisite without opening the installed app or launching a verification
tool. A future successful observation remains explicitly historical and awaiting
stable rollout provisioning. It does not construct NativeInstallation, accept a
manifest, download, back up, replace or launch a bundle. Exact original rollout
enrollment and restore quarantine, a complete all-writer barrier, install approval,
compatible previous binary/verified backup and launch health remain independent
requirements. This family has no positive activity retirement yet.

Source fixtures cover native UUID/Stop correlation, the actual unprovisioned
worker and join, duplicate starts, closed collection before runtime access,
dropped-controller retention/new-UUID refusal, missing-handle status spoofing,
actual worker panic/poison, pre-start cancellation, foreign native resources and
same-value/different-Core-Arc substitution. Native tests and installed operations
have not run in this checkout; parent integration owns qualification.

## Verification panel

The native Settings panel offers verification, status refresh and cancellation
only. Mount and remount issue a read; only an explicit click begins verification.
The panel keeps the setup-owned UUID and spends its local start before invoking
native code. A lost reply or an absent-looking later status cannot enable another
start. Cancellation uses that original UUID even while start is pending, and its
requested-only response supersedes a late start reply.
If a later explicit refresh reports that the same check is still verifying or
requires recovery, the panel permits another manual cancellation on the same
UUID. Reads never repeat cancellation automatically or restore the start action.
Unknown wire stages, foreign UUIDs or positive execution/install flags fail closed. A failed status
read cannot leave a stale start button enabled. Native paths, raw errors, digests
and ownership details are excluded from the displayed model.

The Settings placement is a separate central patch, gated on native transport and
an available workspace snapshot. No startup side effect, install control or
browser/demo verification fallback is introduced. The two isolated mock suites
passed 28 cases, and targeted TypeScript checking passed on 2026-10-09. These
checks do not qualify native installed verification or update eligibility.
