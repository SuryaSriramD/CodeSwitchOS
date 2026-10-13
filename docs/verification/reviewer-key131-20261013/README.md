# Native131 reviewer encrypted count fixture repair

Five real reviewer worker regressions fail in their `Fixture::count` setup, before their worker/custody assertions: the helper opened the encrypted native `state.db` without applying a SQLCipher key. The exact source fixture `native_activity_resources_tests::Fixture::new` creates that selected database with `[71; 32]`; `runtime.application_directory` is the same selected directory.

The helper now opens that exact path read-only and applies the actual 32-byte key (`0x47` repeated) before the unchanged command-count query. There is no database replacement, decrypted copy, default authority, initialization shortcut, production change, relaxed assertion or changed deadline.

The original Native131 failure excerpts are retained in `native131-failure-excerpts.txt`. Learning specialist independently reviewed the source/key/path correspondence. Rustfmt parsing and root-based `git apply --check` passed. No Cargo/native tests were run by this specialist; Native131 remains failed evidence and the next exact candidate must run the unchanged native oracles.

Focused selector: `native_activity::learning_reviewer::tests::`.

Patch SHA-256: `c666f82b19d008930fdf0ea717fc7faf526ede1a1f23e25945cfb39c3111a277`
