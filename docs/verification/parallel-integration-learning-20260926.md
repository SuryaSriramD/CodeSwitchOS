# Parallel integration and learning qualification — 26 September 2026

## Scope

These are **direct native runtime harness** results using the official installed Codex 0.153.4 runtime, its existing ChatGPT sign-in, disposable Git repositories and isolated encrypted stores. They do not qualify the signed application's UI. The installed UI verification lane remained paused by the locked Mac. The normal project catalogue was not opened or changed.

The model observed in all five successful live turns was `gpt-6-astra`. No Claude turn, API billing fallback, network-dependent project check, or normal user-project mutation was performed.

## Final results

| Journey | Result | Evidence |
| --- | --- | --- |
| Real proposing conversation → two helpers → explicit dependency → check/review/apply | 1 passed, 120.06 s | `/tmp/codeswitch-dg-live-helpers-final.log` |
| Actual paired baseline/candidate learning → checks → reviewed promotion → rollback | 1 passed, 59.45 s | `/tmp/codeswitch-dg-live-learning-final.log` |
| Native check sandbox, private temp, tool identity and uncertain discovery | 4 passed, 13.50 s | `/tmp/codeswitch-dg-native-checks-qualified.log` |
| Existing native paired-evaluation admission/frozen-context/no-replay regression | 1 passed, 39.76 s | `/tmp/codeswitch-dg-native-evaluation-final.log` |
| Final desktop test link | Passed, 9.84 s | `/tmp/codeswitch-dg-qualified-build.log` |

The final link emitted one existing unused-function warning for `offline_recovery::show_native`.

### Helper integration

- An ordinary conversation with Parallel agents enabled invoked the native proposal tool. No supervisor/team setup was involved.
- Alpha and beta ran in distinct independent repositories from the same frozen baseline. Beta's explicit dependency waited for alpha's actual completion; native event order and beta's acknowledged context cursor verified this.
- Both agents edited their own requested file and executed a real assertion. Neither copy inherited the other agent's output.
- An approved per-turn Skill was acknowledged. Revoking it removed it from the selector and rejected a later selected invocation before opening a provider session.
- Integration required actual approved checks. Review exposed the expected diffs. A later destination edit invalidated the old review; a conflicting destination file produced a conflict without overwriting it.
- A fresh checked review survived broker reopen. Reviewed apply preserved preexisting staged and untracked content, the later unrelated edit, HEAD and exact index bytes. Repeating apply did not overwrite a newer user edit.
- A reviewed Claude continuation was created from actual Codex history with the original working-copy binding. Creating it did not start a provider. This is **not** live Claude continuation acceptance.

Native provider sessions:

- Proposing conversation: `01a0dea6-ff06-7240-868f-e529428bd7bd`
- Helpers: `01a0dea7-8207-76e3-9707-ef3101ac555b`, `01a0dea7-42a5-76f3-8f42-0bddef11a18c`

The official session journals contain a completed successful `DynamicToolCall` to `propose_parallel_tasks` for the proposing conversation and completed successful `read_project_activity` calls for both helpers. These are tool-result records, not assistant claims.

### Paired learning

- Baseline and candidate used separate frozen copies, the same objective, and matching observed provider runtime/model identities.
- Both wrote actual output and ran commands. Native sandboxed checks verified both results; the original project files and index stayed unchanged.
- Promotion did not happen automatically. A stale digest was rejected; the exact reviewed candidate could be promoted and then rolled back.
- The official `read_project_activity` tool-result payloads reported `evaluationSnapshot` for both arms. The candidate instruction appeared only in the candidate arm. A project decision published after preparation appeared in neither arm.
- This qualifies the comparison and approval mechanism for this fixture. It does not establish a general quality improvement from the candidate.

Sessions: baseline `01a0dea9-4a3e-77f0-ba48-2a32baaf6464`; candidate `01a0dea9-4c41-7650-b954-8acad15823a3`.

## Findings and corrections

1. The first helper run completed real helper work but the new test incorrectly required the latest context manifest to be acknowledged. A later update was honestly marked **Delivered** when the turn ended before acknowledgment. The test now retains that distinction and still requires beta to acknowledge alpha's completion. Original failure: `/tmp/codeswitch-dg-live-helpers.log` (41.92 s).
2. The first learning run completed both provider turns but its `/usr/bin/python3` check failed because the native sandbox could not read the selected Xcode toolchain. On this machine, Xcode's shims also replaced private `TMPDIR` with the system user temp directory. Original failure: `/tmp/codeswitch-dg-live-learning.log` (32.67 s).
3. `peer_integration_checks.rs` now resolves approved Apple `/usr/bin` developer shims through native `xcode-select`/`xcrun` discovery before sandbox entry. It preserves arguments, supplies the selected SDK and private temporary directory, and grants read access to the selected toolchain plus required ancestor metadata. It does not grant access to the whole system temporary directory.
4. Native check evidence records the configured shim and resolved executable identities, SHA-256 hashes and selected developer/SDK identities. Selection and executable identities are revalidated before spawn. The final no-model regression changes an executable during preflight and proves it never starts. Uncertain discovery subprocesses preserve unsettled ownership.
5. The identity regression initially used an uncanonicalized temporary root and was rejected before its intended branch. Only the fixture was corrected to use the native canonical-root contract. The failed preparation run is retained at `/tmp/codeswitch-dg-native-checks-final.log`; the final four-test pass is separate.

The successful live runs preceded only the final defensive uncertain-discovery propagation and test-root correction; the final native regressions and paired native evaluation covered that assembled source. No additional model turns were spent on those failure-path/test-only changes. Complex explicit `xcrun` invocations retain their existing sandbox behavior; this change does not add a general wrapper or broader temporary-directory permissions.

## Claude gate and remaining installed acceptance

The final official `claude auth status --json` check was filtered to these non-secret fields:

```json
{"loggedIn":false,"authMethod":"none","apiProvider":"firstParty"}
```

Live Claude coding, follow-up/resume, inline approvals, Stop and actual cross-provider continuation remain gated on completed Claude sign-in. No further auth polling was performed. Signed-app UI acceptance for these journeys remains separate from this native evidence.

## Frozen source and reproduction

SHA-256 at native source freeze:

```text
6e8d538f6a9d0c4c4a60d4e5f677d336e73f32cb5a21ed5490f22a2704c6baf9  apps/desktop/src-tauri/src/peer_integration_checks.rs
b2dfd5b0ee69fa861f60f169cd29fef7b2f95738c2c9d8eee2ba4866c51b6bd7  apps/desktop/src-tauri/src/direct_chat_qualification_tests.rs
2454ac9efeec2778abd6f9b7bf776b8f6d236937fd01de339d6fe7e6172e3060  apps/desktop/src-tauri/src/direct_chat_tests.rs
```

Test binary: `/Users/suryasriramduvvuri/Library/Caches/CodeSwitchOS/cargo-target/debug/deps/codeswitch_desktop-758172a1df29ada7`.

The two live tests are opt-in only (`CODESWITCH_VERIFY_LIVE_CODEX=1`, `--ignored --exact --nocapture`):

- `direct_chat::tests::qualification::installed_helpers_integrate_reviewed_results_preserving_user_edits`
- `direct_chat::tests::qualification::installed_paired_learning_has_actual_checks_reviewed_promotion_and_rollback`

Native regression filter: `peer_integration::checks::tests --test-threads=1`.
