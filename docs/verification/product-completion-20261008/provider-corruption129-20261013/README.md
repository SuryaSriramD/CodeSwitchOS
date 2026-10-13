# Provider corruption fixture correction

Root-based patch against frozen b10e6fdc. Apply `changes.patch` after the native source freeze ends. It changes only the deliberate corruption setup in `corrupt_or_duplicate_saved_bindings_never_become_never_enrolled_authority`.

Activated Provider state correctly refuses generic native writes. The fixture now directly alters the actual SQLCipher projects.db projection with the same six malformed contents and revision change. No authenticated original, inventory, or private receipt is manufactured. Both new preparation and the old queued binding must refuse; no outbound closure executes, and command count remains unchanged.

Learning independently source-reviewed the exact delta. Rustfmt and read-only git apply --check passed. Native compilation and execution have not run. Preserve the original diagnostic failure separately.

Patch SHA256: cafa5b4b5b853ddc457e711b2c91e5f37a3bddcb75682e1e80711157da8ee5a4.
