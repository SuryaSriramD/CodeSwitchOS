# Native release planning and cohort enrollment

The source now includes the storage enrollment and current-base borrow described
below, alongside guarded original installed-owner revalidation and inert manifest
planning. It has no desktop enrollment caller or update activation path. Store
schema remains 9. The new storage slice has 14 authored metadata-only fixtures;
none were run in this checkout. Earlier guarded verifier/planner fixtures remain
subject to central native qualification. No installed application operation ran
here.

## Existing evidence and its limits

`execution.continuity.anchor.v1` authenticates whether the original schema-9
bootstrap began from schema zero. That `FreshStore` value survives encrypted
backup and restore. It cannot attest that this launch created the database.
The centrally owned current-open `FreshStoreCreation` addition instead requires
both exclusive database-leaf creation and this same Store's original successful
schema-zero bootstrap. Checking a missing enrollment projection cannot replace
that witness. This source depends on that reviewed storage addition.

Native startup retains the actual base lock and, for an authenticated restored
selection, the selected lock. `UpgradeBackupSource` already checks those exact
descriptors, authenticated selection, original Store instance and database
identity. Its backup authority must not be repurposed as enrollment authority.
`CurrentReleaseBase` reuses those checks with its own narrow purpose.

The assignment is explicitly **per application profile/encryption key**, not a
globally unique installation identifier. A versioned, domain-separated keyed
cohort identifier can remain stable when a database is deleted and recreated
under the same key. It must not expose the key, randomly reroll on missing rows,
or imply that the application has never been installed before.

## Storage API

The new files are `release_cohort.rs`, its metadata-only fixtures, and the
`backup_live_source` child `backup_release_base.rs`. Central module/export and
internal visibility changes are supplied separately for integration. No generic
trait, Boolean, path or serialized stand-in constructs a current cohort.

1. A private `FreshStoreCreation` witness is made only by storage's actual
   exclusive creation of the original database leaf and successful schema-zero
   bootstrap transaction. It is bound to that Store/open, its held database and
   parent identities, and the authenticated original anchor. It has no clone,
   serialization or reopen constructor. Ordinary existing opens, upgrades and
   restored databases cannot receive it. This proves current-open creation
   only, not global installation freshness.
2. A narrowly scoped storage-owned enrollment attempt retains the original
   native request identity before its first durable write. It verifies the
   exact Store/dispatch and original base custody, authenticates selection and
   refuses any selected restored store. Fresh enrollment additionally consumes
   the creation witness. No attempt can regenerate its original request after
   an uncertain write or infer success/non-admission from missing rows.
3. Enrollment uses one fixed protected primary/original command identity. Its
   immutable record binds format, original native request, authenticated
   first-open anchor and stable per-key cohort identifier. Both exact original
   and current head/inventory must authenticate together. Retained command-only
   or inventory-only anchors, one-sided loss, disagreement or missing bodies
   require recovery. Ordinary schema-9 commit/P/Q machinery performs the
   atomic write; original receipts are never rewritten.
4. A retained original enrollment read returns historical evidence only. A
   separate non-Clone `CurrentReleaseCohort` borrow requires exact current
   Store/guard plus original typed lock custody and a reauthenticated base
   selection. It refuses restored selections even if they contain a valid old
   cohort record. Every use rechecks physical Store/selection identity and
   original enrollment evidence. It grants no inference, backup, download or
   install authority.

`Store::release_base_with_dispatch` borrows the actual Store and original typed
base lease. A stable bounded 4096-entry root listing refuses any `restored-stores`,
`activation.enc`, `active-store.enc` or `.active-store-*` survivor, even if the
active selection pointer was deleted. Present selection envelopes authenticate
before refusal. The retained no-follow `projects.db` identity must equal the
original DispatchGate database, and the lock/root/selection recheck occurs on
every use. This is deliberately conservative: an empty restored-stores directory
also requires recovery rather than enabling updates.

`prepare_release_cohort_enrollment` consumes creation and base owners and fixes
an internal UUID before writing. `ReleaseCohortEnrollment::persist` spends its
single attempt before all checks and the first commit. Errors and lost replies
allow only `inspect_original`, which performs no commit and returns historical
metadata. A separate `current_release_cohort` call needs the live base borrow;
an inspection value is not an input. The immutable record and exact protected Q,
events and private write footprint authenticate in one read transaction. The
read-only internal duplicate authenticator is reused without a duplicate commit
or a global history scan. An unrelated later original does not replace this
enrollment's receipt.

The cohort UUID uses the first 128 bits of HMAC-SHA256 under the retained Store
key with the fixed domain `CodeSwitchOS/release-cohort/per-profile-encryption-key/v1`
and a trailing NUL, encoded with the UUID variant and custom version 8 bits. New
request UUIDs do not change that assignment. The record contains only format,
request/cohort IDs, explicit per-key semantics and original anchor digest.

Missing enrollment on an ordinary reopened or legacy Store stays unavailable.
This limited slice must not quietly enroll those stores, reopen a missed first
creation opportunity or label history as current authority. A later explicit
legacy enrollment policy needs separate design. Coherently restoring an older
base database is not detectable from its internal history alone; stable per-key
assignment prevents reroll, and actual replacement still requires independent
current native owners, exclusion, verified backup and approval.

## Release-side join

The intended join takes a live `VerifiedInstalledRelease` borrow and a real
`CurrentReleaseCohort` borrow. It must compare their actual Store identity and
use one caller-held dispatch guard. The installed owner verifies original Core,
Stop/deadline, loaded image, held source tree, app/helper identity, compatibility
resource and completed native signature recipe before and after the planning
read. Neither `InstalledReleaseObservation` nor a caller-built
`NativeInstallation` enters this new join.

The join derives release sequence, version, channel, platform and macOS version
only from the actual verified owner, and cohort only from the storage borrow.
Those values are used internally for the existing signed manifest checks and
deterministic rollout calculation. Only the inert `UpdatePlan` is returned; no
escaped service or installation capability is created. The planner rechecks
signature, current manifest, expiry, downgrade/platform/schema compatibility and
rollout eligibility while the same guard remains held.

The new `verified_with_dispatch`, `revalidate_with_dispatch` and
`observation_with_dispatch` methods reuse the exact original guard through
`GuardedEffectGate`/`WithDispatch`, avoiding recursive acquisition. Existing
borrowed/owned verifier APIs retain their behavior. The internal
`plan_with_dispatch` accepts only a Store-validated guard and remains inert.

## Source fixture scope

Cover genuine exclusive creation versus ordinary reopen and schema upgrade;
authenticated restored selection with copied `FreshStore`/cohort history;
wrong Store, guard or original lock custody; absent/mismatched/retained-only
enrollment surfaces; before-commit and lost-after-commit replies; one-shot
creation consumption; deterministic per-key assignment across separate freshly
created databases; and changed selection/physical database during a retained
borrow. No test should use a fabricated positive freshness flag or an old
serialized receipt as a replacement capability. Actual user-store backup,
restore, signing, download and installation remain outside this source work.
The creation/upgrade distinction belongs to the centrally owned creation suite;
the 14 new cohort fixtures cover the live join, same-key stability, reopen and
lost owner, before/after-commit faults, foreign Store/guard/lock, authenticated and
orphan restore markers, database replacement, retained-only originals, missing Q
or footprint, altered event/content and stable reads after later unrelated writes.
The typed installed-owner/cohort planner join remains the next integration step
after storage contract review; no desktop caller is enabled by this checkpoint.
