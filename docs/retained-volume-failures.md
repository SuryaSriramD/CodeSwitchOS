# Retained volume failure outcomes

`WorkspaceVolume::create_retained_with_options` and `attach_retained_with_options` add Rust-only ownership-preserving results for a future [experiment workspace adapter](qualification-experiment-workspace.md). Success returns the existing `WorkspaceVolume` or `MountedVolume` type. Failure returns an opaque `RetainedVolumeFailure`.

## What a failure retains

Creation retains each resource as soon as it is acquired: the original parent directory, the exclusively created container descriptor, the lease file, its acquired exclusive lock, and the complete volume/manifest state when available. Exclusive child creation and opening are anchored to the held parent directory. A failure opening or initializing the child still retains the parent; a failure acquiring the lock retains the opened lease file without claiming that the exclusive lock was acquired.

Attachment retains the complete consumed original `WorkspaceVolume` and lease on every failure, including invalid options or failed preflight. There is no reopen, reconcile or adoption step that substitutes a later handle for the original.

The failure exposes only `error()`, `publication_error()`, `stage()`, `retention()` and `attempted_status()`. It cannot be cloned or deserialized and has no method returning a live volume, mount, descriptor, retry, detach or execution capability. Attempted status is the retained in-memory manifest, which may differ from disk after a failed write; it is not an authenticated durable acknowledgment.

## Failure boundaries

Retention metadata separately reports local mutation attempts and native create/attach attempts. Each flag is set before the fallible call, since a syscall or helper error may follow partial effects. False describes this call's attempt only; it does not establish that a previously mounted volume is detached or that descendants are quiescent.

Create failures before a complete volume exists preserve the earliest held resources. Errors after the native create/attach boundary attempt to publish `ReconciliationRequired` while retaining the original operation ID. If that publication also fails, both the primary error and publication error remain available. A caught panic at an operation boundary similarly returns an opaque retained failure; no failed operation is automatically repeated.

Dropping a retained failure closes descriptors and releases the advisory lease. It does not delete an image/container, detach a device, stop OS-service work, settle the higher-level journal, replenish capacity or prove quiescence. The experiment journal must continue to fence uncertain effects independently of an unlocked file lease.

## Compatibility and remaining integration

The existing `create`, `create_with_options`, `attach` and `attach_with_options` signatures remain unchanged. Their compatibility wrappers discard the retained owner and return the prior error-only result, including the original precedence of an uncertainty-publication error over the triggering error. Existing manifest and public status serialization stay unchanged. New ownership-sensitive callers must choose the retained variants explicitly.

A future experiment backend must retain this failure object with the original effect owner, propagate the shared `VolumeCancellation` in operation options, authenticate the dedicated experiment key and physical scope, and keep its immutable pending journal commit across acknowledgment failures. This API provides no native qualification, cleanup permission, original-owner reconstruction, detach transition or capacity release.

## Verification scope

Focused tests inject internal filesystem/effect boundaries into temporary private directories. Their synthetic image is an ordinary inert file; synthetic post-command observations test ownership control flow only. They do not invoke `hdiutil`, `diskutil`, APFS, Keychain, providers or model calls and cannot establish native encryption/mount correctness.

The fixtures cover preflight rejection, every pre-helper retention boundary, existing-container refusal, post-create and post-attach failures, lock exclusion, failed uncertainty publication, panic containment, original parent replacement, cancellation, compatibility error precedence and Drop without cleanup. Component verification passed 13 new tests and two existing filesystem identity regressions (15 passed, zero failed or ignored), strict workspace-crate all-feature/all-target Clippy, and formatting. An initial shared-target invocation selected a stale binary and ran zero matching tests; it was invalidated, and the named 13-test suite passed after recompilation from this source. These are component results; real native lifecycle validation remains separate.
