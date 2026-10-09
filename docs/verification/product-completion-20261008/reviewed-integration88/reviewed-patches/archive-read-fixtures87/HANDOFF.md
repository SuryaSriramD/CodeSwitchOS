# Archive read fixture repairs from candidate 87

Three failures exposed incorrect test setup, without a demonstrated production access defect.

- The evaluation access test changed key `project`, which is absent. It now changes the actual `crate::service::PROJECTION_KEY` through the keyed disposable connection, requires exactly one changed row, and preserves the original access-error assertion.
- The auxiliary test used an 8 MiB body, which cannot fit the existing 8 MiB publication aggregate once mandatory metadata is included. A real 2 MiB body and 42 real 700 KB SQL copies preserve the shared 32 MiB counter crossing on the missing repeated 2 MiB body.
- The evaluation test exhausted its read scope inside the 44-row callback, before reaching the intended repeated-body check. It now uses two actual initial 2 MiB header reads and 39 real 700 KB SQL copies. Before metadata this is 31,494,805 bytes; the next ciphertext takes it above 32 MiB. This leaves approximately 2 MiB for initial charged metadata. This is a counter-test redistribution, not measured performance qualification or proof of the prior refusal's exact byte/time contribution.

Both budget tests retain their original error assertions, genuine body removal and unchanged five-second/32 MiB limits. They assert completed SQL read counts and report bounded count/elapsed/result diagnostics. Separate storage large-body controls remain unchanged. No production files, deadlines or limits change.

Recommended selectors: `codeswitch-orchestrator --lib ordinary_history::evaluation_read::tests::` and `codeswitch-orchestrator --lib ordinary_history::reads::auxiliary_read::tests::`.

Source-only; no tests/builds or real-store effects. Copy new doc; apply registration.patch for the two existing test files.
