# Repeatable source qualification

Run `pnpm qualify --output docs/verification/<fresh-attempt>` after creating its parent directory. Existing attempt directories are refused. The default sequence covers packaging, TypeScript, frontend tests, IDE services, browser extensions, frontend build, Rust formatting, strict Clippy and the complete serial native workspace. It performs no sign-in, installation, inference, signing or publication itself; live-provider tests remain explicitly ignored by their suites.

Use `--suites packaging,typecheck` for a named subset. Other suite names are `frontend`, `ide-services`, `editor-browser`, `build`, `format`, `clippy`, `native`, `baseline-canary` and `baseline-integration`. Selecting a subset qualifies only that recorded scope. Native compilation uses one build job and its normal checkout-specific cache; native tests retain all failures with one test thread. No test predicate or deadline is altered.

Each attempt exclusively creates a source snapshot, plan, per-command start receipt, raw log, completed result and final checks file. The recorder retains exit code/signal, interruption, wall-clock timestamps, monotonic duration, basic host load/memory observations and log hashes. It rechecks source, dependency, Git and toolchain identity after every command. A changed identity prevents further commands and fails the attempt. A signal prevents later commands; a child that returns zero after interruption is still failed. A recorder crash leaves start receipts and logs without inventing completed outcomes. Child termination does not certify descendant settlement.

The final `checks.json` uses the existing release-evidence check contract and can be supplied to `release:evidence attest`. A passed source run does not establish installed-app, authenticated-provider, recovery, notarization or public-distribution acceptance. Those scopes require their own exact-artifact evidence.

Scoped orchestrator tests now prepare and explicitly bind the watchdog binary through `CODESWITCH_RUNNER_TEST_HELPER`, even when desktop packaging is excluded. An explicitly supplied helper remains the caller's selection. The preparation preserves target/profile/toolchain options and does not stage a desktop binary for an orchestrator-only command. It fixes missing test setup, not an ownership or timing assertion.

Keep raw developer test logs separate from user-facing support bundles: these logs can contain fixture paths and are not a redacted support export.
