# Admission consumes proven current native state

Source checkpoint on 2026-10-12; depends on storage protected-current namespace proof `8557dc5` and original admission initialization `9ae0341`.

All production admission snapshot reads now require the Store's completed native current proof for `execution.admission.v1`. Authentication of an older positive public head alone cannot supply policies, spending limits or counters. Cold startup retains a Core-bound native inspection inside the original unpublished startup worker, advances one bounded page at a time with Stop between pages, and publishes Ready only after the current positive read succeeds. A missing public head still requires the complete first-initialization census; it never reconstructs a default policy. Fresh initialization also verifies the privately seeded current proof against its exact original receipt before returning success.

Normal native Store commits advance only the actual protected successor. External or unsupported writes invalidate readiness until bounded native reinspection; original receipt reads remain historical and do not create dispatch authority. Compound reviewer queue/reservation cache continuation is a separate reviewed storage patch.

Source regressions cover real cold reopen, preserved finite account limits, actual policy updates staying current, Core/source drift during the retained inspection and actual cold StartupControl initialization without a second bootstrap original. Existing lower storage regressions cover older valid head rollback with missing newer public original but retained protected witnesses. Source formatted and whitespace checked. Native compilation and execution are pending the integration lead's frozen qualification batch; no gate is closed by this checkpoint.
