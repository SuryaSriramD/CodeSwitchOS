# Inert installation preflight and acknowledgment

This is an additive source checkpoint after bundle preparation `d9fae5d`.
It implements native preview, exact acknowledgment and authenticated inert intent
history. It cannot replace, launch or restore an application. Six new native
fixtures are authored but unrun; no real store backup, app install or signing
operation was performed for this checkpoint.

## Existing primitives and their limits

`open_with_upgrade_backup_observed` already holds the original application lock,
creates and independently authenticates recovery data before startup schema
migration, and retains failed/completed packages. Its returned `UpgradeBackup`
is serializable evidence, not an installation owner or an original release-to-
backup binding. The updater's existing rollback references are also evidence.
Neither API preserves or qualifies a previous app binary.

`OfflineBackupAccess::inspect` returns a sealed `InspectedBackup` with retained
descriptors and an exact package pin. `verify_inspected` reauthenticates that same
package under the access owner's original lock, key, Stop and deadline. This
can prove current package identity/integrity; it does not prove that its source
was the current live application store or that this upgrade captured it. The
offline access lock must not be newly acquired over a running app's existing
lock. An explicit original lock handoff is a future integration requirement.

## Additive native contract

`BundlePreparation::preview_install_intent` borrows the original live Verified
preparation and the native backup access/inspection objects. A pathname, copied
summary or saved receipt cannot construct this owner. It rechecks the original
prepared tree's complete inventory, authenticated terminal receipt, current
eligible manifest and original current core, then reauthenticates the package.

The displayed preview includes the exact preparation/manifest, declared previous
release and target version, compiled reader schema, signed target writer schema,
authenticated backup summary, original rollback references, expiry, blockers and
an original random preview identity. Domain-separated SHA-256 binds these exact
bytes. Preview metadata is limited to 64 KiB and five minutes. The previous
release fields are declared installation observations, not measured binary
compatibility. Equal backup schema never closes either original-binding or
previous-binary gates.

The native caller may request `acknowledge_exact_preview` only after explicit
confirmation of the exact displayed preview. The acknowledgment is sealed,
non-cloneable and non-deserializable; it matches one retained preview/owner.
It acknowledges recording an inert intent. It is not installation approval
transferable to another preview or a future replacement operation. There is no
renderer wiring or automatic installation trigger in this checkpoint.

Before `record`, the same original tree and backup are rechecked. Immediately
before the metadata commit, the original preparation, current manifest, core,
expiry and Stop are rechecked under dispatch exclusion. The original stage UUID
identifies the durable intent and fixed command ID. A bounded 64-entry retained
index preserves spent UUIDs without eviction; the record is limited to 128 KiB.
This uses existing application inventory APIs and introduces no store migration.

`InertIntentRecorded`, replacement `Unavailable`, and launch health `NotAssessed`
are the only receipt states. A frozen result may be recovered after a lost ACK;
known historical results require no new filesystem verification. A missing or
conflicting original cannot be reconstructed from absent rows. If the first
metadata commit did not complete, the same live owner must recheck all inputs
before retrying that exact frozen intent. No extraction, replacement, backup or
launch is replayed. Inspection is historical evidence and grants no capability.

## Producers still required

- A native previous-bundle retention owner must measure the actual installed
  build and app/helper identity, preserve it in an exclusive retained location,
  and establish binary/record compatibility with the authenticated recovery
  schema. Merely copying a path or digest into an observation cannot satisfy it.
- An original upgrade backup producer must retain the application/base/selected-
  generation lock handoff, quiescent source and complete managed-root coverage,
  then bind the exact authenticated package to this original install UUID and
  source snapshot before any app replacement or migration.
- A native replacement owner must consume the live prepared tree and those
  original preservation/backup capabilities, require a new exact reviewable
  approval, recheck physical identities/hashes/current trust at the actual
  replacement boundary, and durably record intent before effects. Interrupted
  replacement needs exact original reconciliation with no path adoption.
- An original launch-health owner must retain the candidate process and bounded
  health protocol. Missing or uncertain health cannot be treated as success.
  Rollback must verify the retained binary and restore the original authenticated
  compatible backup where required; an old binary must never open newer data.

All four producer gates remain unfulfilled. Production publisher keys, Developer
ID trust, actual artifact signature/notarization qualification, installation and
rollback qualification remain separate gates. Disposable fixture backups test
package authentication only and deliberately retain source-binding blockers.

## Validation handoff

New selector: orchestrator `release_update::bundle::install::tests` (six cases),
using the prepared native test wrapper with jobs=1/test-threads=1. Cases cover
exact preview echo, foreign preview acknowledgment, authentic package drift,
tree/core/expiry changes, missing retained intent evidence and lost-ACK historical
recovery. Synthetic Verified preparation injection exercises the contract only;
it is not real signature qualification. Full release suites and strict Clippy
remain central work. No new dependency or migration was added.
