# Local publication preview join custody

Source-only patch against root candidate `8c4a1ab`; this newer source file is absent from the specialist checkout, so the exact bounded patch is retained beside this note. Patch SHA-256: `d046b2edb5333d66f6e7ab54cca4b0a9d94aa7d278de6ba8f41445f1acc53ff0`. It changes only `apps/desktop/src-tauri/src/native_activity_external_publication.rs` and its existing inline tests.

The actual local capture worker and a Tauri blocking observer are retained before either startup latch is released. Only the observer performs the OS join, outside source, slot and ledger locks. Its one original notification follows that join; capture/status/list observe actual future completion without synchronously waiting for TLS destruction. A failed original or observer join retains unknown custody. Panic payload destruction occurs after recording the outcome and outside all source locks.

The one-use response is consumed only after the exact original task/resource checks and ledger revision change succeed. Activity contention and replaced resources keep the original response and owner. This family still performs only native local Git capture plus an inert authenticated review record; it grants no remote publication, credentials, or inference.

Added actual-worker tests cover TLS teardown with responsive status/list/Stop and fixed two-second responsiveness, plus a genuine failed capture retaining its exact negative result across ledger contention. The existing substituted-resource test now observes the actual retained observer instead of `is_finished`. The contention fixture is a negative original, not a qualification of successful publication.

Connections source review found no blocker. Rustfmt, whitespace and read-only root `git apply --check` passed. No Cargo/native tests ran. Central selector: `native_activity::external_publication::tests`. Runtime qualification and positive remote publication remain separate gates.
