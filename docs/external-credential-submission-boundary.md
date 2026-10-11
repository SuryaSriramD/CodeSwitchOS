# Credential submission boundary correction

Source review found a race in the first reconstructed setup: Core and desktop source checks completed before the Keychain call, allowing source replacement between validation and submission. This increment closes that interval.

The desktop holds the actual runtime and native activity guards while validating exact service/Core/blob Arcs, both original application lock leases, original task membership and closed admission state. Those guards remain held through the fixed credential-add call. The orchestrator holds the actual Store dispatch guard while authenticating current Core and the exact pending original intent, spending its native-add phase, entering the existing add-only native vault boundary, and checking its result. The vault continues to use AuthenticationUIFail; the AppKit token-entry modal occurs before and outside these guards.

The negative Stop registry is independent of runtime, Store, activity, setup and worker-handle locks. Stop remains available while this call is blocked. Stop does not claim to abort an OS call already admitted or prove that no item was created; unknown outcomes keep original custody and never retry. Worker return and callback status still do not establish join or descendant settlement.

Two additional source regression groups exercise actual Core replacement waiting on the held Store gate and actual desktop runtime/activity locks spanning the effect, with independent negative Stop. They use existing original intent and native setup owners, but intentionally do not call the user's Keychain. Native execution results belong to the central candidate run.
