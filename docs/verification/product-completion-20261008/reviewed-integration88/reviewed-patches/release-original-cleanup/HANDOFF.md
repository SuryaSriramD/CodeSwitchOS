# Release original negative cleanup — source handoff

Patch SHA-256: `817328d8ebe8a89e9d6040b891c1d2d1f767b8b6109acd30d37559a00169a495`.

Apply `registration.patch` to the two existing files and copy the three new files listed in `manifest.json` from `edited/`. Base and edited hashes are retained there. Do not copy the complete shared preview over later integrated changes.

The only production change is the existing original cancellation helper: clone the retained verifier Arc under try_lock, release its slot mutex, try_lock the same verifier, invoke original Stop and one existing cleanup observation. The atomic Stop precedes this path. Missing/busy/poisoned ownership never mints a verifier, thread or positive result; poison permits existing negative control only. No status read gains effects. The existing worker cancellation/failure and explicit Stop/Drop routes reuse this helper. All native owners remain retained, regardless of the cleanup observation.

Current NativeRunner cleanup uses WNOWAIT, so it does not reap the original leader and needs no terminal success cache. Repeated cleanup re-observes that exact owner. Later ECHILD stays an error. Bounded nonblocking pipe reads do not prove escaped descendants settled. No replacement, launch-health, rollback, all-writer or installation gate is enabled.

## Central selectors

- `cargo test --locked -p codeswitch-orchestrator release_update::installed_identity::commands::cleanup_tests::` — five new macOS test groups.
- `cargo test --locked -p codeswitch-desktop release_update_broker::cleanup_tests::` — three new groups.
- Existing `release_update::installed_identity` and `release_update_broker::` remain relevant regression scopes.

All eight fixtures are UNRUN. Only source formatting and copied-base patch dry-run were performed. Native fixtures use disposable local Python children; they do not launch codesign, inspect an installed app, download, sign, install, access a user store or create backup packages. The inherited-pipe case explicitly observes uncertainty, releases its fixture-only escaped child through a bounded marker, and never treats EOF as production descendant settlement.

Data scoped source review is clear. Precision: the new cleanup poll is nonwaiting, but existing helper cancellation can use its bounded 200 ms control-write window; this does not promise zero-latency Stop. This handoff does not claim a successful signed installed verifier fixture or production qualification.
