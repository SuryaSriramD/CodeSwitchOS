# Current installed release and cohort planning

`VerifiedInstalledRelease::plan_with_cohort` joins the actual retained installed
verifier with storage's `CurrentReleaseCohort` under one validated Store dispatch
guard. The method accepts neither saved observations nor caller-supplied
installation metadata. It constructs the existing native planning input privately
from measured installed identity and the live current-base cohort.

Both owners revalidate around the planning read. The installed owner preserves
its original Core, Stop/deadline, loaded image, source descriptors, app/helper
identities, passive resources and completed signature checks. The cohort preserves
its actual Store, original lock custody, current base selection and exact immutable
enrollment/P-Q. Equal per-key cohort IDs from different Stores cannot substitute
for these owners. After physical revalidation the method reauthenticates the exact
same current signed manifest and its expiry, then rechecks the native gate.

The output is only an inert `UpdatePlan`. Production release trust remains empty,
and there is no desktop enrollment caller, download or replacement enablement.
Existing low-level metadata planning APIs retain their narrower observation-only
meaning; this join does not promote their serializable inputs into live authority.
The optional authenticated backup observation remains explicitly unbound to a
future original upgrade, as in the existing planner.

Three authored source fixtures exercise real Store enrollment/base/Core joins:
same-key cross-Store refusal, original Stop/deadline/Core refusal despite intact
history, and retained restore-marker refusal. They perform no backup, restore,
installed bundle verification or native process operation. They do not fabricate
a successful installed verifier. Actual loaded-image/signature/installed-app
qualification and central native compilation remain required. No fixture was run
in the specialist checkout.
