# Native release planning and cohort enrollment

This is the proposed storage contract for the next release producer. It is not
an implemented enrollment issuer, startup hook or update activation path. Store
schema remains 9. The implemented addition in this slice is guarded original
installed-owner revalidation and an inert manifest-planning read under the same
Store dispatch guard. Three source fixtures exercise the guard and planning
boundary; no native qualification or installed application operation ran here.

## Existing evidence and its limits

`execution.continuity.anchor.v1` authenticates whether the original schema-9
bootstrap began from schema zero. That `FreshStore` value survives encrypted
backup and restore. It cannot attest that this launch created the database.
`DispatchGate::open` currently opens with `O_CREAT`, and `migrate` does not return
an original-creation witness. Checking a missing enrollment projection cannot
fill that gap.

Native startup retains the actual base lock and, for an authenticated restored
selection, the selected lock. `UpgradeBackupSource` already checks those exact
descriptors, authenticated selection, original Store instance and database
identity. Its backup authority must not be repurposed as enrollment authority.
The planned issuer should reuse those checks with its own narrow purpose.

The assignment is explicitly **per application profile/encryption key**, not a
globally unique installation identifier. A versioned, domain-separated keyed
cohort identifier can remain stable when a database is deleted and recreated
under the same key. It must not expose the key, randomly reroll on missing rows,
or imply that the application has never been installed before.

## Proposed minimal storage API

Names below are proposals pending the parent's storage assignment and review.
No release-side generic trait, Boolean, path or serialized stand-in will be
accepted while that producer is absent.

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
   require recovery. Ordinary schema-9 commit/P/Q machinery should perform the
   atomic write; original receipts are never rewritten.
4. A retained original enrollment read returns historical evidence only. A
   separate non-Clone `CurrentReleaseCohort` borrow requires exact current
   Store/guard plus original typed lock custody and a reauthenticated base
   selection. It refuses restored selections even if they contain a valid old
   cohort record. Every use rechecks physical Store/selection identity and
   original enrollment evidence. It grants no inference, backup, download or
   install authority.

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

## Required source fixtures for the proposed producer

Cover genuine exclusive creation versus ordinary reopen and schema upgrade;
authenticated restored selection with copied `FreshStore`/cohort history;
wrong Store, guard or original lock custody; absent/mismatched/retained-only
enrollment surfaces; before-commit and lost-after-commit replies; one-shot
creation consumption; deterministic per-key assignment across separate freshly
created databases; and changed selection/physical database during a retained
borrow. No test should use a fabricated positive freshness flag or an old
serialized receipt as a replacement capability. Actual user-store backup,
restore, signing, download and installation remain outside this source work.
