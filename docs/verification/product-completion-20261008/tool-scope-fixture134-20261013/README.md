# Tool-scope native134 fixture prerequisite

Native134 integration-admission completed 82 passed and 20 failed. All twenty failures stop at tool_approvals.rs:1697 in the shared save_scope helper before their intended effect or refusal oracle. The helper opens a new Store, which correctly has no current Provider/Admission proof.

This one-file test-only repair completes the genuine bounded Provider and Admission inspections on that exact new service and retained Core, only after its existing original scope early return and before fresh scope context creation. It honors completion on the last of at most 1,000 Admission advances. Historical receipt recovery, change_scope, deliberate drift/revocation and all existing assertions/deadlines are unchanged. No automatic warm is added to production reads or negative paths.

Root approved the narrow scope; Git specialist source review is clear. Rustfmt and patch apply-check pass. No Cargo/native rerun was performed, and the twenty original failures remain evidence, not converted pass results.
