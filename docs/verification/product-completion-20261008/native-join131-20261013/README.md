# Native 131 correction

Retain actual SCM/workspace OS join results across postjoin metadata contention. Exact native results are stored before panic payload destruction, then published only under the same resource/ledger owner. The real TLS tests retain original three-second bounds, retry only same-original observation, and report cleanup release on the main thread with RAII fallback. No retirement or writer authority is added.

Source evidence: frozen native131 full desktop log. Previous failures and desktop SIGTRAP remain preserved. This artifact contains a root-based patch; it does not claim native acceptance.

Validation: rustfmt passed; independent source review by the Git specialist passed. Cargo/native tests were not run in this checkout.
