# Original archive worker join

Root-based source patch for 36d4479d. The pending container retains the exact native thread handle and its runtime observer before releasing the original thread. The observer performs the actual OS join and destroys any panic payload outside pending/source/activity locks. Same-original status only polls the retained observer; no finished-bit shortcut, scope release, or replacement Send is introduced. Failed observer results remain retained.

Validation: rustfmt passed; Connections independently reviewed the exact source hashes in the companion manifest. Native tests were not run because the integration lead owns native131.

Focused selector: `direct_chat::archive_codec::pending::worker::tests` (confirm the module prefix against the central test list); exact test names: `original_stop_before_spawn_keeps_native_join_and_never_advances_send`, `actual_tls_teardown_keeps_original_status_and_stop_responsive_without_second_worker`, `actual_original_join_does_not_wait_for_pending_publication_ledger`. Existing actual unqualified/lost-reply tests are preserved. Original five-second observation and two-second responsiveness bounds are retained.

Patch SHA256: ab326c0c360051c49f9553eaa4de3d276472765ff8c088bbe193ccf7800bba36. No provider/runtime qualification or reviewer activation is implied.

Normalized standard a/ and b/ patch prefixes; `git apply --check` passes against unchanged root36d4479d. Source hashes unchanged.
