# Archive startup fixture repair after native88

Native88 observed 261 passing archive cases and this one failure before startup completed. The deliberate raw legacy head changed a frozen journal range from absent/revision0 to visible/revision1. `ordinary_history_mode` correctly rejected the unanchored source; it had not invoked the legacy content decoder. The earlier fixture premise was invalid.

This patch preserves production source authentication. It extracts the unchanged legacy startup reader call into a private helper. A test-only thread-local refusal/count hook at that actual read boundary is scoped with Drop cleanup. The positive fixture demonstrates that the hook is armed, then requires valid activated construction and exact cached reuse without any legacy read, mutation, legacy journal population or pending-container replacement. A separate corruption fixture keeps the original production `LegacyArchiveSourceFrozen`/zero-change assertion, inserts exactly one unanchored visible head on the disposable keyed connection, and requires both cached and fresh open refusal, no tools/fallback, no repair, unchanged original cache and exact retained malformed value.

No storage/source/activation policy, runtime timeout or production test bypass changes. Source-only; neither tests nor builds were run. Rustfmt parsed both edited files. Release peer review pending.

Root selectors (do not execute in specialist):
- `cargo test -p codeswitch-desktop --lib direct_chat::archive_codec::store_fixture::service_tests:: -- --test-threads=1`
- Existing full `direct_chat::archive_codec::` cohort.

The prior failed test is renamed `actual_archive_startup_never_reads_or_repairs_unavailable_legacy_journal`; the additional control is `unanchored_legacy_head_refuses_archive_startup_without_repair_or_cache_replacement`.

Patch SHA256: `569f2ea06ff1a63f64a3dfb07d202a1ce719e0c640b365934f93e2dd62fb3e63`.
