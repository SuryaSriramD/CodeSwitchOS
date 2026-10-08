# Offline encrypted database and blob recovery

The storage crate provides a callable offline backup and restore workflow for the encrypted application database and its physical encrypted blobs. It requires the existing application encryption key. This is an intermediate component of coordinated backup, with **no managed workspace contents, key recovery, or execution capability**.

A package preserves saved SQL history, commands, projections, outbox, search and inventory, plus every valid physical blob object, including unindexed objects. It does not infer that every historical or planned BlobRef has bytes. Missing references remain missing; restore does not recreate their contents or make their operations eligible.

## Public workflow

```rust,ignore
use codeswitch_storage::{
    BackupOptions, OfflineBackupSource, inspect_backup, restore_backup_to_new,
};

let mut source = OfflineBackupSource::open_existing(
    application_directory, &existing_application_key, BackupOptions::default(),
)?;
let saved = source.write_package(original_request_id, new_package_directory)?;
drop(source);
let checked = inspect_backup(new_package_directory, &existing_application_key, BackupOptions::default())?;
let recovered = restore_backup_to_new(
    new_package_directory, new_recovery_directory, &existing_application_key,
    original_restore_request_id, BackupOptions::default(),
)?;
```

These functions return data descriptors. They return no Store, CoreSession, mount, native runner, consent, Apply owner or other execution authority. Opening a recovered Store later may migrate its supported older schema; ordinary application startup must still begin a fresh execution lifecycle, retaining unknown/unreleased writers and fencing old authority. The workflow does not install the recovered directory into the desktop or replace existing data.

`BackupOptions` owns a sticky `BackupStop`, an original timeout (default 300 seconds, maximum 24 hours), and operation limits. Source opening starts the budget before key/schema verification and retains it through all writes. Restore retains one budget across all source authentication, copying and final publication. Separate read-only inspection receives its own read budget. Neither an error nor a retry renews a retained writer's deadline.

## Exclusion and source consistency

`OfflineBackupSource` acquires a fresh exclusive `flock` on the actual `application.lock` used by the desktop. It retains verified directory, database, blob-root and lock descriptors, and closes SQLite before dropping the lock. A runtime or background owner's cloned file description keeps the lock held. This excludes cooperating application owners; it proves nothing about orphaned processes, mounted volumes or OS services.

Only fixed application-owned paths are used: `projects.db`, its SQLite coordination sidecars, `blobs`, and `application.lock`. The existing root and destination parent must be private directories owned by the current user. Canonical paths must be losslessly representable UTF-8 and within 4096 bytes. Directory/regular-file type, UID, device/inode, no-follow leaf access and single-link regular files are checked. Source and destination replacement, changes in physical blob membership/content, or another connection's SQL commit cause refusal. Private mode/ownership changes also invalidate a retained directory.

The database is copied with SQLite's backup API, including committed WAL content. The source receives no schema migration, application write, key change or persistent journal configuration. SQLite can create or coordinate ephemeral WAL/SHM files even through a read-only connection. Their mere creation or disappearance is not presented as source corruption; the contract preserves committed logical state, not byte equality of every coordination sidecar. Preexisting sidecar symlinks, hardlinks and special files are rejected. This is advisory exclusion and repeated drift detection, not isolation against an arbitrary external process racing every filesystem operation.

All canonical physical blobs are authenticated with the existing blob key/AAD/hash/size rules and copied as exact ciphertext. No plaintext content is written to package or restore staging. A compact bounded physical-file catalog is retained; metadata pages are emitted/read in groups of at most 128 objects. Unknown temporary names, malformed files, symlinks, hardlinks and special entries refuse completion instead of disappearing from claimed physical coverage. Unindexed valid objects are included. No provider credential store or arbitrary path is copied.

## Authenticated format and bounds

A package has exactly `attempt.enc`, `projects.db`, `pages/NNNNNNNN.enc`, `blobs/HASH.blob`, and `manifest.enc`. Metadata uses new per-kind HKDF/AES-256-GCM domains, fresh nonces, strict typed decoding, exact request identities and explicit false scope flags. The manifest binds the SQL snapshot hash/length/schema, original attempt bytes, physical blob counts/lengths, and a chain of encrypted page hashes. Pages bind their index, original request, previous encrypted-page hash, actual BlobRefs and ciphertext hashes. Cross-page order, membership uniqueness, exact page fullness/counts and all physical names are checked.

The format supports up to 1,000,000 physical blobs, 1 TiB database and 64 TiB aggregate blob ciphertext. Default operation limits allow 1,000,000 blobs, 256 GiB database and 64 TiB ciphertext; callers can set smaller limits or increase the DB limit to the format maximum. Existing Store/BlobStore acceptance is unchanged; these backup operations fail explicitly at a limit and never truncate. Encrypted metadata is capped at 64 KiB of plaintext per page or small record (65,572 bytes including framing). The larger small-record envelope preserves two valid 4,096-byte paths even when JSON escaping expands them. Each blob retains its existing 64 MiB plaintext bound. The database is streamed in bounded chunks rather than encoded as a blob or one large manifest.

SQLite page-copy, keyed/schema/integrity work share the original cancellation/deadline. A scoped interrupt watcher is joined on normal return, error and panic. File hashing/copying checks every 1 MiB chunk and between records. A kernel IO call or one bounded AES-GCM operation is not synchronously preemptible; checks bracket that work. Final file evidence and complete nested keysets are rechecked, including after expensive SQL/blob authentication. These are bounded observations, not permanent immutability claims after the API returns.

## Attempts, interruption and publication

Before copying source data, the writer exclusively creates a deterministic hidden attempt directory in the destination parent, scoped to the original request and destination. Its authenticated anchor binds original source/destination paths and source identity. The fsynced anchor survives both failure and successful publication. It is not silently removed or reused. The payload remains beneath the anchor until a no-clobber rename publishes it at the new destination.

An existing incomplete attempt refuses fresh capture with `IncompleteAttempt`; reopening it never reconstructs a writer or captures newer data under that identity. No uncertain staging is automatically cleaned up. `inspect_backup_attempt` authenticates retained attempt data and, when present, complete published data. A successful same-owner exact write acknowledgment is historical and precedes Stop checks; a changed request cannot reuse it. After an uncertain return, independent inspection recovers a completed package without recapturing the source.

Restore validates the whole package before creating its attempt and again before publication. It copies the closed encrypted SQL snapshot and exact encrypted blobs into a new private payload; its own application lock file is fresh. It retains the original authenticated pages, original backup attempt and `recovery.enc` alongside its restore attempt. Consequently a lost restore acknowledgment is inspectable even after the source package is unavailable. This is authenticated **data-only completion**, never a restore of a live owner.

Files and directories are fsynced; authenticated completion metadata is written last, followed by an exclusive directory rename and parent fsync. Existing destinations are never replaced. Publication may succeed while the return is lost or Stop arrives: callers must inspect the original attempt rather than launch a new capture. Later mutation/startup of the recovery directory can invalidate its exact initial-data inspection, as expected.

## Full coordinated backup remains incomplete

Managed workspace images, complete image/orphan enumeration, cold-image quiescence ownership, per-volume key recovery and destination physical-identity rebind are separate missing components. `MountedVolume` drop does not detach; a saved `Detached` value or an available lifecycle lock cannot prove all native descendants stopped. Copying a live image and rewriting stored device/inode identities would fabricate authority. This workflow deliberately supplies no such proof and does not complete the full coordinated-backup acceptance gate.

No Keychain, mount, provider, GUI or protected-policy qualification follows from synthetic encrypted-store tests. The [desktop workflow](offline-backup-desktop.md) now acquires only the existing key under the actual application lock and connects explicit cold-start controls. Restored-store activation remains pending.

## Verification

The final code has 174 distinct passing Rust cases: all 172 storage library cases in a complete final-context run and two orchestrator restore cases. Earlier passing/failing phases and the separate inventory diagnostic retry are retained. Strict storage/orchestrator Clippy (all targets and features) and workspace formatting passed on the final code. The [component report](verification/offline-backup-component-20260918.json) preserves exact names, source hashes, original process reports and raw logs.

The first run exposed nonprivate fixture parents and an unsupported invalid-UTF-8 filesystem name. After correcting fixture setup, the next run exposed SQLCipher's text-valued page-size result; the production parser now validates its canonical numeric value and size domain before enforcing the original database cap. The final 38 backend cases passed. On this APFS host, invalid-UTF-8 name creation returned EILSEQ: direct rejection with a genuine private directory descriptor passed, while source/destination/restore operations using such names remain untested because the filesystem cannot create them.

Two unchanged inventory cases initially returned InvalidInput and later passed both an isolated diagnostic retry and the complete final storage suite with failure-only diagnostics enabled. No diagnostic branch fired on either passing run, so the original cause remains unresolved; neither runtime limits nor assertions were changed. Two existing child-process test entrypoints remain intentionally ignored in the full suite and are exercised by their parent lock tests. These results establish the synthetic data workflow only, with the full coordinated-backup limitations above unchanged.

### Borrowed live-store upgrade source (source-only checkpoint)

Native startup may acquire an opaque `RetainedApplicationLock` and retain it for
the Store's lifetime. There is no constructor from an arbitrary File; existing
native jobs retain `RetainedApplicationLockLease` values sharing the original
private custody. Neither owner nor lease exposes a File, raw descriptor, Deref,
unlock operation, or constructor from a legacy File. The typed startup
`open_with_upgrade_backup_observed` method uses a storage-internal adapter that
never reasserts flock; the older raw-File startup function remains a separate
legacy boundary and cannot create typed custody. The upgrade source borrows
the actual base and optional selected-generation owners, the exact Store and its
original DispatchGuard, and a callback borrowing the real native producer-quiescence
owner. Original acquisition provides custody; an independent lock probe only detects
free-lock or identity drift and never reasserts or reacquires the original lock.
The probe cannot distinguish a privately injected unlock followed by another
owner taking the same inode: uninterrupted custody depends on the sealed API
invariant, not a claimed kernel ownership query. Filesystem paths are
locators validated against retained descriptors and authenticated selection data.

`Store::prepare_upgrade_backup` fixes a native request UUID, retained destination,
original deadline/cancellation, selected-root/database identities and source database
version. Native install/backup intent bookkeeping must already be durable. It creates
no package. `UpgradeBackupSource::create_verified` uses the existing exclusive
attempt/package writer and independently opens/authenticates the exact result before
returning a non-Clone, nonserializable `VerifiedUpgradeBackup` borrowing that same
source. No constructor adopts an old package by path, content, summary or saved UUID.
Same-owner lost-reply recovery can verify its original completed package; interrupted
or restarted attempts remain historical and cannot become new live source owners.

Every capability revalidation checks original locks, authenticated active selection,
Store/dispatch/database identity, source database version, native quiescence, exact
package authentication, the full source blob catalog and authenticated blob content,
and retained managed-root observations. Any later Store write, including the updater's
own result bookkeeping, invalidates the snapshot. No generic version rebinding or
post-snapshot write exception exists. A later installer must consume this capability
before its separately designed completion/launch transition. Guarded release validation
must reuse the original dispatch guard, avoiding recursive lock acquisition.

Read-only compatibility accessors report verified schema, journal format, indexed-record
format, activated-archive authentication, and frozen legacy migration state. Format 2
can already contain a durable Journal/Outbox freeze; binary parser support for format 2
alone cannot authorize resuming legacy writes. These observations never replace the
retained capability or establish that an installed binary supports ordinary activation.

Sixteen authored tests plus two compile-fail descriptor-encapsulation examples cover exact source capture, lock exclusion/unlock drift and the probe limitation, typed-lease final-drop
custody, typed startup migration/cancellation, foreign
Store/lock refusal, writes before/after snapshot, cancellation/quiescence revocation,
same-owner retry/no adoption, package/blob/managed-root tampering, namespace substitution,
selected-generation custody and migration compatibility. Formatting/diff checks only;
native qualification and the actual desktop startup/backup/installer caller remain
separate. No schema or recovery-package format changes are introduced by this seam.

External installer journals may validate a private retained directory through
`UpgradeBackupSource::validate_external_journal_root` before reservation and
through the corresponding verified-capability method afterward. Both require the
original Store/guard and reject any ancestor/descendant overlap with the base or
selected source and exact backup destination. The journal service must retain and
revalidate its own descriptor; this read-only check does not reserve a directory.
`package_binding_digest` revalidates the live package and hashes its original UUID,
authenticated metadata pin, path and root/pages/blobs identities under a versioned
domain. It is a serialized observation only; the retained capability still carries
authority. Three additional authored tests cover containment/alias/foreign-guard
refusal and external-only writes versus source writes. No native checks ran here.
