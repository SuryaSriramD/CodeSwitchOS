# Specialist native admission and canonical delivery checks

Scope: `/Users/suryasriramduvvuri/.codex/worktrees/release-evidence/CodeSwitchOS`, frozen HEAD `9ac624f5087437a544a3c323b45740b05721f245` plus the retained dirty descriptor `074eb0b7fd05408ae36f5e2b60fa8ed88c68a3b43b301967e0dc247368328798`. Complete Rust input and binary hashes are recorded in `/private/tmp/codeswitch-runtime-specialist-source-20261004.json`. The source files under test were unchanged during compilation/tests. Final assembled clean-source verification is still required.

All Cargo commands used `env -u CARGO_INCREMENTAL MACOSX_DEPLOYMENT_TARGET=14.0 CARGO_BUILD_JOBS=1 CARGO_TARGET_DIR=/Users/suryasriramduvvuri/Library/Caches/CodeSwitchOS/cargo-target node scripts/native.mjs cargo ...`. No real provider, metadata qualification probe, authenticated sandbox or model invocation ran.

| Command arguments | Result | Raw log |
| --- | --- | --- |
| `test -p codeswitch-orchestrator --lib admission::conversation::tests -- --test-threads=1` | 30 passed, 0 failed | `/private/tmp/codeswitch-admission-canonical-20261004-tests.log` |
| `test -p codeswitch-providers --lib connection::ordinary::tests -- --test-threads=1` | 4 passed, 0 failed | `/private/tmp/codeswitch-ordinary-qualification-20261004-tests.log` |
| `test -p codeswitch-desktop --lib --no-run` | Compiled, 9 warnings for archive IPC items not registered in this specialist checkout | `/private/tmp/codeswitch-desktop-canonical-20261004-compile.log` |
| `test -p codeswitch-desktop --lib direct_chat::provider::claude::tests -- --test-threads=1` | 10 passed, 0 failed, 1 signed-in live test ignored | `/private/tmp/codeswitch-claude-replay-20261004-tests.log` |
| `test -p codeswitch-desktop --lib direct_chat::evidence::tests -- --test-threads=1` | 3 passed, 0 failed | `/private/tmp/codeswitch-chat-evidence-20261004-tests.log` |

The first compile failed on an ambiguous fixture `KEY` and missing storage APIs despite those APIs being present in source. The fixture now explicitly names `crate::admission::KEY`. Updating only the storage source mtime (content unchanged) forced its rebuild, after which all missing-API errors disappeared. Preserve `/private/tmp/codeswitch-admission-canonical-20261004.log` as the failed receipt. Initial filename-based test filters matched zero tests; those are compile-only receipts, never counted as test passes (`...-rerun.log` and `/private/tmp/codeswitch-ordinary-qualification-20261004.log`). Correct module-filter runs are in the table.

Exact core test binary: `/Users/suryasriramduvvuri/Library/Caches/CodeSwitchOS/cargo-target/debug/deps/codeswitch_orchestrator-fcd6d72f74cc64a4`, SHA-256 `c97833ae50a8af88771b00e5a48890928eff4d9da878f4836d1239d917162427`. Staged private runner: `apps/desktop/src-tauri/binaries/codeswitch-runner-sidecar-aarch64-apple-darwin`, SHA-256 `9841479f3d49a183a7951497c4a5dc48651854975a8bbb8cd6f4564d1f2e4079`.

The data specialist independently found its canonical core, outbox, query, lifecycle and relevant storage sources byte-identical through original commit `8ea1824`. Its earlier empty-conversation UUID backfill guard (`9e83dc4`, integrated by lead as `24fec71`) is absent in this checkout's current backfill function, so this binary must not qualify that guard. Preserve the lead's guard in assembled source. Canonical-hook integration does not change that backfill file.

Production ordinary runtime qualification remains unavailable. Initial finite enrollment, exact-turn usage approval and the accepting dispatch path must not be deployed as a global setup-required regression before an actual ordinary producer is qualified. Persistent second-provider profile authorization remains awaiting explicit user authoring approval. The synthetic metadata harness is authored only, unexecuted, and grants no eligibility. Source containment, restricted verification, automatic handoff and automatic failover are not enabled by these receipts.
