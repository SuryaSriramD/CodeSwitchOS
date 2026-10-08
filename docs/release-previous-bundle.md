# Original previous-bundle preservation

This source checkpoint adds a native copy and verification producer after
`d16fced`. It has not been compiled or run here. Ten new fixtures are authored;
no installed application was captured, copied, signed, launched or replaced.
Production release and Developer ID trust remain unprovisioned.

`BundlePreparation::prepare_previous_bundle` requires the original live Verified
candidate owner and its actual core. It derives the source from native
`current_exe`, requiring the canonical fixed
`CodeSwitchOS.app/Contents/MacOS/codeswitch-desktop` layout. There is no public
pathname constructor or receipt adoption. Fixture path capture is test-only.
The declared installed version is checked against the original signed app's
Info.plist; this does not establish data-record compatibility or current runtime
health.

The source inventory retains its original app/parent descriptors and the device,
inode, owner, mode, link count, length, modification time, change time and SHA-256
of every file. It accepts only root/user-owned regular files and directories
without group/other write or special permission bits. Links, hard-link aliases,
special files, case aliases, unsupported names and non-arm64 app/helper binaries
are refused. Bounds match the supported archive: 10,000 entries, 2 GiB total,
1 GiB per file, 256 bytes/32 components per relative path, and 2 MiB aggregate
path metadata. Drift is compared by original identity and stamps as well as
content, so restoring matching bytes does not repair an interrupted source.

The caller supplies a native retained private directory descriptor, separate
from both installed and candidate trees. Before any copy or child-process effect,
the producer commits an inventory-authenticated original intent under the stage
UUID. A 64-entry retained spent-ID index has no eviction. Each request has one
intent and one frozen terminal result; unresolved prior work refuses new work.
The original live owner is consumed before effects. Missing owners or receipts
cannot trigger a new copy or reconstructed success.

The source is checked with measured `/usr/bin/codesign` and `/usr/bin/plutil`,
copied through exclusive no-follow descriptors with bounded chunks and fsync,
then checked again in the retained destination. Both app/helper signatures must
satisfy the exact native Developer ID team and identifiers. The app signature
check is deep/strict; fixed Info.plist checks include bundle ID, executable,
package type and declared previous version. Both executable headers must be
thin arm64. Only successful complete bounded native exits count.

Runner protocol v8 is reserved for `ReleasePreservation`, distinct from v7
candidate preparation and v3 inference/action scopes. Its binding includes the
actual original core, stage UUID, manifest digest, source inventory digest and
one of twelve steps. Each check runs through an original retained directory FD
with fixed relative app paths. Mutable ancestors above that FD cannot redirect
the check. The native gate rechecks the original claim, verified candidate
receipt, current release manifest, core, Stop and deadline before filesystem
effects and child polls. Per-child bounds remain 30 seconds, 500 ms heartbeat and
4 KiB output; the live preservation owner has a ten-minute effect deadline.

Full source and destination rechecks surround copying and verification. Failed
or uncertain work retains the partial tree and original child for cleanup and
reports `RecoveryRequired`; no path adoption or automatic rerun occurs. A lost
terminal acknowledgment returns only the exact authenticated frozen receipt.
Historical inspection does not revalidate files and grants no capability.

`PreservedPreviousBundle` is a nonserializable borrow of the live original owner.
Obtaining or revalidating it reauthenticates the original successful receipt and
all retained physical inputs. This proves preserved original bytes/signature/
identity for this stage. Its receipt deliberately keeps
`recordCompatibilityProven=false` and `executionAvailable=false`.

The next integration must consume this live owner together with an original
quiescent application-source/backup capability, establish binary/record/schema
compatibility, obtain exact native replacement approval, and record install
intent before replacement. The backup producer must transfer the existing base
and selected-store lock custody; a newly acquired offline flock or serializable
backup summary cannot substitute. A later replacement owner must track the
expected source rename separately while retaining the original bundle resource;
it cannot reinterpret disappearance as successful replacement. Candidate
launch-health, rollback, notarization and production trust qualification remain
separate gates. No store migration or dependency was added here.

Central validation selectors:

- `release_update::bundle::preservation::tests` — seven contract/source fixtures.
- `release_update::bundle_commands::tests` — five total, including two new v8/
  fixed-configuration fixtures; watchdog wrapper preparation is required.
- `protocol::tests::release_preservation_v8` — one protocol separation fixture.

Synthetic completion injection tests recovery contracts only. It is not real
codesign qualification. Run the full release suite and strict workspace Clippy
centrally, retaining first diagnostics; do not treat this source checkpoint as
installed-app or rollback acceptance.
