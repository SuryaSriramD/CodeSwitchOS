# Worker tool scope native131 fixture repair

All fifteen failures in this suite stop at the same first context lookup (old worker_tool_scope_tests.rs:213): its bare Store fixture initialized Admission but omitted genuine Provider metadata activation/current proof. The production refusal is correct.

This test-only constructor now calls the existing genuine connections::current::tests::fixture_service on the private 0700 root before project writes, retaining its actual creation/cohort/first Core/Provider initializer and application lock. It restores PRODUCTION_TRUST and initializes empty Admission once. Providers remain disconnected; no policy, account, qualification or runtime issuer is added. The recorded database path changes to actual projects.db, used by every existing corruption/reopen test with the unchanged [19;32] key. Service drops before the lock, which drops before its temporary directory.

No request/context/save operation auto-warms proof. Every existing assertion, deadline, synthetic failure, original receipt and cold/reopen negative remains unchanged. No production files changed.

Validation: rustfmt and read-only source apply check. Connections specialist independently source-reviewed the fixture conversion: clear. No Cargo/native run; central selector worker_tool_scope::tests::.
