# Native evidence read budget

Source checkpoint only. No native builds or tests have run in this checkout.

`Store::evidence_read_budget(&original_dispatch_guard)` returns a synchronous `EvidenceReadBudget` borrowing the exact Store and guard. The caller keeps it through all candidate ranking and original-evidence reads, then calls `check()` immediately before returning success. It has no configurable limits, serialization, clone, thread transfer, mutation, execution or settlement authority.

The fixed scope sets a five-second deadline, interrupts SQLite VM work every 1,000 instructions after expiry/exhaustion, and limits SQLite strings/blobs/encoded rows to 1 MiB (or an existing stricter limit). Acquisition of the connection mutex uses the same deadline. SQLite busy timeout temporarily becomes 1 ms so lock contention cannot begin an additional five-second wait. These limits are conservative refusal, not hard real-time scheduling guarantees or support for arbitrarily large histories.

Before allocating SQL text, the patched raw projection/command/event readers, command locators and inventory `bounded_text` charge a shared 32 MiB aggregate on the original thread. Repeated reads count again. This measures materialized SQL text, not total Rust/serde heap. Existing per-domain row counts and exact original proof checks remain mandatory. Any query error must propagate; the guard does not convert failed reads into complete results.

Nested scopes and foreign Store reads on the same thread refuse. The original dispatch guard excludes cooperating mutations; this read budget adds no execution or snapshot proof. Independent readers on the same connection can conservatively fail while temporary limits apply. They cannot retain the temporary settings. This module owns the Store connection's only production progress callback; future code must not install another callback concurrently. Existing backup fault fixtures use separate connections.

Drop removes that callback and restores the prior SQLite length and busy-timeout settings, including unwind through a poisoned mutex. It does not clear Store poison. Ordinary readers outside a budget retain existing behavior. Settings are connection-local and no persisted metadata, schema, source content or application state changes.

Central integration needs `/private/tmp/codeswitch-evidence-read-budget.patch`: registration/export, rusqlite 0.37 `hooks` and `limits` features, and narrowly scoped raw-reader charging. API signatures were checked against the local pinned upstream rusqlite 0.37 source (`hooks/mod.rs` and `limits.rs`); no new package version is selected. Root's query draft already wraps both public queries with the guard and final `check()`.

Nine authored storage tests use `evidence_read_budget::tests`: exact/foreign/nested scope, aggregate exhaustion, actual deterministic SQLite VM interruption, deadline/single-row rejection, expired mutex wait, corrupt later check head, corrupt earlier check event/command, inventory aggregate accounting, and panic restoration. The separate `/private/tmp/codeswitch-native-check-query-budget-tests.patch` adds two original native-check fixture regressions for a corrupt later head and earlier event; these are also unrun. No real backup, installation, user-store mutation or native process was performed for this checkpoint.
