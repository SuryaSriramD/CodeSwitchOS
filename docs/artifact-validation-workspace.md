# Artifact-derived validation preparation

This Rust-only component prepares a separate repository from one exact, authenticated worker artifact and its saved User-approved check request. It does not run the check, allocate a Worker or Integration workspace, create a validation result, adopt dependencies, enroll a runtime, or grant native execution.

## Original-owner API

`CoordinatorService::begin_artifact_validation_workspace` receives the current core session, a `BeginValidationWorkspace` command, an original borrowed `ManagedVolume`, a borrowed encrypted `BlobStore`, operation options, and the application's actual app-lock keepalive `Arc`. The keepalive retains lifetime only; storage does not authenticate arbitrary `Arc` values as permission. This constructor does not provision, unlock, mount, read a key, decode an artifact, or create a directory. It starts the one bounded deadline watchdog.

`ValidationWorkspaceOwner::advance` moves the original owner through these immutable journal records:

1. `Intent`: exact check request, artifact, original receipt, retained destination enrollment/mount, space policy, and owner nonce reserved.
2. `SourceAuthenticated`: the exact encrypted published bytes were decoded and checked before and after against the original artifact receipt.
3. `PreparationEntering`: the original one-shot lifecycle attempt is reserved before any destination mutation.
4. `PreparedEvidence`: the retained materializer produced and verified an independent clean repository; the lifecycle operation has not yet acknowledged settlement.
5. `Prepared`: the original lifecycle settlement is authenticated and the final observation is saved.

A destination ID derives from the immutable check-request ID, and one request has one binding. Different command IDs cannot create another destination for that request. There are at most five progress records per request, bounded by the existing maximum of 64 check requests per project. The bounded reader authenticates all original command/event receipts, original check-request provenance, immutable fields, progress ordering, and the exact settlement event between records four and five. Missing bindings, orphan receipts, extra events and rolled-back heads fail closed.

`prepared()` returns a borrowed evidence view only after rechecking the original decoded bytes, retained materializer, current core/selection/approved plan/assignment/check approval, original mount/enrollment and original lifecycle settlement. Its lifetime cannot exceed the original owner or volume borrow. The data view has no dispatch, shell, FD-extraction, writer or allocation interface.

`artifact_validation_workspace_history` reads authenticated saved facts across Stop, check revocation, or a new core session. History cannot construct a materializer, mount, lifecycle permit or live owner. A fresh constructor with an existing exact command returns history only when advanced.

## Mutation exclusion and current scope

The existing lifecycle service admits an unknown new workspace with the retained volume context. Because there is no fabricated capture allocation or known workspace scope, the existing conservative **global** writer/lifecycle exclusion applies. Every unreleased writer blocks preparation, including an unrelated writer with no admitted action. The lifecycle `Started` receipt precedes the materializer callback. Partial failure or uncertain acknowledgment leaves the global fence unresolved. This component does not add a reconciliation or fence-release operation.

The destination volume must differ from the published artifact's original volume. The source tree is never reread: the owner consumes the exact encrypted immutable archive. Optional newer output does not replace the pinned artifact. For dependent output, the [check-request contract](artifact-check-requests.md) authenticates the original first-use consumption proof and requires its exact selected producer version to remain current. Validation copies B’s pinned published output, which reflects edits made from that consumed initial tree; it does not select a newer A artifact or perform another dependency update. Plan, selection, dependency eligibility, account-independent assignment/check provenance and approval are checked at intent commits, effect entry and final publication. Losing eligibility during writes prevents prepared evidence and retains uncertain effects; the filesystem writes themselves are not an atomic snapshot.

## Bounds, Stop and retained failures

One absolute deadline and one sticky `VolumeCancellation` cover archive decode, hashing/screening, repository creation and verification. A single watchdog cancels that original token at expiry; remaining-time options never renew it. Checks run between bounded work units and cannot forcibly interrupt a blocked filesystem or SQL call. Cancellation and authority loss cannot reset an effect attempt. `prepared()` remains subject to that original deadline and Stop.

The private original enrollment snapshot is retained by the existing verified-key mount constructor. Preparation compares it with current enrollment and mount revisions without calling the key vault. Its space-policy charge cap is the smaller of 2 GiB or enrolled volume bytes minus a 64 MiB reserve. The workspace primitive separately enforces its hard snapshot/path/node limits, conservative block-rounded worktree plus independent Git-object/index/metadata charges, and FD-based available space. These are policy/availability observations, not a physical reservation guarantee or proof of all APFS metadata/COW costs.

The materializer receives the original held parent FD and uses its fixed `validation-{UUID}` child, exclusive anchored writes, no-follow identity checks and an independent Git baseline. No Git subprocess, ambient configuration, hooks, filters, source-tree mutation or source hard links are introduced.

A materializer is retained before its first possible mutation. Errors preserve it, its original parent/root or partial descriptors, the destination tree, decoded input and original mount/app-lock lifetime. Dropping an owner closes its descriptors; it does not delete output, detach a mount, release a lifecycle fence or reconstruct cleanup authority.

## Acknowledgment recovery

Only the original owner can continue these retained SQL cases:

- Before effects, a pending record 1, 2 or 3 can recover its exact acknowledgment and continue the next unconsumed step. Decoded bytes remain retained; record 3 is not staged twice.
- Once lifecycle permit acquisition begins, the effect-attempt latch is permanently consumed. A record-4 acknowledgment failure or any uncertain lifecycle outcome cancels Stop and cannot regain the mutation callback. Its exact already-committed SQL receipt may still be recovered as history.
- A record-5 acknowledgment failure can recover the final exact record after original lifecycle settlement. Before exposing prepared input, the owner rechecks its retained resources, current eligibility and physical output. Stop permits receipt recovery but prevents new prepared-input availability.

There is no automatic source reread, rematerialization, permit recreation, native retry, cleanup or history-based resumption. Persistence that remains uncertain is retained, not interpreted as absence.

## Verification scope

Synthetic tests exercise real SQLCipher receipts, encrypted blobs and filesystem materialization with injected fake volume/key/mount backends. They cover exact clean output, absence of source-tree reads and execution/allocation changes, original resource lifetime, Stop/deadline/current-scope rejection, global writer exclusion, lost acknowledgments, retained uncertain output, history after restart, and receipt/rollback/source failures. No actual Keychain, APFS, provider or model call is part of these tests. Scoped test results are recorded in the component handoff after compilation; they are not part of an older assembled report.
