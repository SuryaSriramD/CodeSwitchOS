# Native archive service startup and preparation boundary

Normal `prepare_direct_chat_message` now selects the authenticated storage source before choosing a ChatService. Activated storage constructs an archive service from the exact running CoordinatorService/Core/BlobStore/application lease and setup-created NativeActivity. It retains the existing pending container under the broker's original publication identity before further initialization. It never loads, repairs or saves the legacy journal, initializes canonical import, or runs legacy evidence recovery. The existing broker slot is reused only for the same storage source, activation, actual native resource pointers and the original base/selected application lease pair. Both opaque leases verify their retained root/lock identities; a foreign base or selected owner cannot reuse the service. A retained legacy service is not replaced during cutover.

The service records an immutable source binding. Legacy save/candidate save, preparation/submission, provider inspection, effect execution, reply/context/tool input, model discovery, input reconciliation, recovery, Skill delivery and auxiliary mutation boundaries refuse an archive service before effects. Shared archive update/evidence publication remains in its existing native pending path; exact historical recovery is still source-first and does not need this service.

An unavailable initializer retains its original activity admission and container as recovery-only. Losing the ChatService/broker leaves NativeActivity's real pending Arc and resources retained, without a strong back-link. Collection closure prevents new admission; the fixed ready bit describes successful initialization of this container only. It cannot establish global quiescence or activation readiness.

## Explicitly unfinished positive cutover

This build has no genuine producer of the qualified retained profile and guarded launch required for archived dispatch. Normal Prepare therefore returns unavailable **before** minting a PreparedMessage or consuming the preparation/pending capacity. Saved account/profile flags and renderer input cannot substitute. No accepting callback, capability constructor, activation flag or schema is added.

The existing internal input-only preparation helper and consumed-original Send-to-pending/Stop join are preserved. A joined fixture uses them on the actual newly constructed archive service, proving that exact native custody and negative Stop survive unavailable historical recovery while no writer, run, Fresh claim or process stage is advanced. This is an internal owner-path test, not an accepting production preparation route.

Normal Send remains authenticated historical recovery first. A future genuine producer must connect the same retained qualified profile/guarded launch to the existing preparation, original pending Send, finite dispatch, first frame, effect/update loop and positive reply path inventoried in `archive-send-reply-cutover.md`. None of those capabilities may be rebuilt from history. This increment does not complete EVID-01–04, global NativeActivity coverage, containment qualification or ordinary archive activation.

## Source-only verification

Ten authored joined fixtures cover invalid legacy journal isolation, real normal Prepare refusal before mint, legacy effect refusal, collection closure, Core revocation during startup and one-shot identity, lost service/foreign resources, simultaneous service opens, bad mode/stale source, the real original pending Stop path with zero durable stage effects, and foreign base/selected lease refusal on reuse. Tests are unrun by the specialist; root owns native execution.

Primary selector: `direct_chat::archive_codec::store_fixture::service_tests::`.
Relevant existing regressions: `direct_chat::preparation::tests::`, `direct_chat::archive_codec::preparation_tests::`, `direct_chat::archive_codec::controls::tests::`, `direct_chat::archive_codec::pending::activity::tests::`, `direct_chat::archive_codec::store_fixture::submit_recovery_tests::`, and the full `direct_chat::` desktop cohort as appropriate.
