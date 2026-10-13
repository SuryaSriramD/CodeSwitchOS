# Detach companion fixture timing repair

Native131 completed the actual detach but failed its added inventory assertion at managed_workspace_detach_tests.rs:273. The current-companion reader correctly refuses to label the overwritten intent companion as current after the final publication.

This test-only change authenticates the intent companion at the actual FakeMount::detach_verified boundary after intent persistence and before final publication. It retains both historical primary checks and final companion authentication, and adds explicit refusal of the superseded intent as current. Dirty file content, one original native I/O, lifecycle settlement, cold original history, and no-reexecution assertions are unchanged. No production predicate or deadline changes.

Validation: rustfmt and parent source-tree apply check; git_completion independently source-reviewed clear. No Cargo/native tests run in this scratch. Exact selector: managed_workspace::detach::tests::consuming_detach_journals_before_io_preserves_dirty_files_and_returns_read_only_history.
