# Original-owner release artifact staging

OPS-01 source checkpoint, **not yet compiled or tested**. This increment adds a
native bounded byte sink behind the signed release planner. It does not open a
network connection, extract an archive, execute a bundle, replace an installed
application, or activate a rollback. Production release trust remains empty.
The signed manifest, artifact format, native installation and schema contracts
remain those in [signed release planning](signed-release-planning.md).

## Original intent and effect boundary

`prepare_artifact_stage` authenticates the current manifest and original UUID,
checks native eligibility and the held private staging directory, then returns
a non-clonable, non-deserializable live owner. Preparation has no file effect.
`reserve` commits the original intent before `openat` or any artifact bytes.
The intent binds a fresh native owner nonce, original manifest receipt, exact
artifact digest/size/platform/schema, directory identity and rollback references.
Repeating preparation cannot adopt an existing request or recreate its owner.

The application-owned inventory stream is
`application.release-artifact-staging.v1`, with immutable command identities
`release-staging:<UUID>:intent` and `release-staging:<UUID>:terminal`. Its current
authenticated head retains a bounded independent index of all spent staging
UUIDs. Original inspection requires that entry and the exact original command
receipts. Missing old bodies, missing/rolled-back heads and inventory corruption
remain errors rather than unused request IDs. There is no eviction: **64 total
attempts require authenticated archival before another attempt is admitted**.
This limit must not be lifted before equivalent replay evidence is archived.

Only one unresolved request is allowed. A saved `Claimed` or `RecoveryRequired`
record fences fresh staging. A retained live owner may recover its own lost
reservation acknowledgement, but restart, another owner or matching artifact
bytes cannot reconstruct that authority. There is no resume/adopt constructor.

## Exclusive file mechanics and bounded writes

The caller supplies an already selected directory descriptor. It must match its
canonical absolute path, current native user and exact mode 0700. The fixed
`release-<UUID>.staged` leaf uses the original directory FD with
`O_CREAT|O_EXCL|O_NOFOLLOW|O_CLOEXEC|O_NONBLOCK`, mode 0600. Creation is consumed
before the syscall, even when its outcome is uncertain. No file is overwritten,
adopted, unlinked or cleaned up automatically. These checks follow the existing
native export/backup descriptor patterns; no HTTP/download client is introduced.

Chunks must be nonempty and at most 64 KiB, start at the original acknowledged
offset and remain within the signed artifact size (manifest maximum 8 GiB).
The Store dispatch guard covers current original-owner and signed-manifest
authentication through the bounded file effect; each actual partial write
rechecks manifest freshness and eligibility. File/parent identity, mode, link
count, current size and offset are checked. A duplicate of the exact last chunk
returns only its historical acknowledgement and performs no write.

The owner has a 300-second cooperative deadline and a separate sticky native
Stop handle. Checks surround writes and bounded hash reads; they do not promise
to interrupt a kernel filesystem call such as `fsync`. Partial writes, Stop,
identity changes, panics and ambiguous file outcomes freeze `RecoveryRequired`.
Drop closes the descriptors and leaves original evidence and partial bytes.

`finish` requires the exact signed byte count, synchronizes the held file,
hashes it through the original descriptor in 64 KiB reads, verifies unchanged
identity/size/timestamps and synchronizes the parent. `Verified` records the
matching size/digest; `Rejected` records a completed size with a different
digest. Neither status creates install authority. A synchronization failure
with matching bytes still remains `RecoveryRequired`.

## Lost replies, inspection and rollback references

The original terminal result is frozen in memory before persistence. A failed
or lost acknowledgement retains that exact result for an exact original-command
read. Recovery performs no second write, hash or synchronization and cannot
overwrite a newer staging head. Original Stop and terminal observation remain
available after a manifest change. Finishing original physical staging may
also report its historical outcome after such a change; every future install
or publication boundary must independently revalidate current trust, manifest,
policy, native installation and original upgrade binding.

`inspect_artifact_stage_details` returns authenticated saved intent/result,
original directory and staged path, and rollback references. It does not open a
file or reconstruct an owner. A backup reference can originate only from the
sealed result of storage's actual package authentication. Saved display data
cannot be deserialized into the native staging input. Bundle path/evidence
digest are references only: no bundle bytes or preservation are verified here.
Backup request/database digest/schema remain inspection observations requiring
original upgrade binding and reauthentication. Both bundle-preservation and
upgrade-binding flags stay false. A backup locator, actual capture bound to the
upgrade, retained-binary verification and rollback compatibility are future
installer integration work.

## Qualification and remaining gates

Twelve synthetic tests are authored, **not executed at this checkpoint**:
lost intent/terminal acknowledgements, delayed old ACK after a newer head,
restart with matching bytes, chunk bounds and digest rejection, partial disk
failure, lost synchronization, symlink/hardlink/replaced-parent refusal,
manifest change with original Stop, missing earlier command bodies, independent
Stop, missing/rolled-back head, capacity without eviction, and retained native
rollback references. Source formatting and whitespace checks are the only
executed checks. Central selectors (21 tests including nine planner tests):

```sh
CARGO_BUILD_JOBS=1 node scripts/native.mjs cargo test -p codeswitch-orchestrator --lib release_update:: --offline -- --test-threads=1
CARGO_BUILD_JOBS=1 node scripts/native.mjs cargo clippy -p codeswitch-orchestrator --all-targets --all-features --offline -- -D warnings
```

No actual release download/install or user application/store mutation was
performed. Pinned publisher provisioning, measured installed identity, transport
ownership/cancellation, download endpoint policy, safe extraction, backup/bundle
preservation, replace/launch/rollback recovery, trusted freshness and installed
acceptance remain open. This increment does not close OPS-01 or OPS-04.
