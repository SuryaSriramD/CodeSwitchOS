# Retained native learning evaluation preparation

Source-only patch based on root `36d4479d`, with the separately reviewed reviewer-foreground131 version of `native_activity_learning_reviewer.rs`. Apply the archive-worker join and reviewer foreground artifacts first. No Cargo/native execution ran in this checkout; root owns the full qualification run.

The new `LearningEvaluationPrepare` family retains one exact request, original native runtime/Core/Store/BlobStore/application lease, bounded source inspectors, native worker, and actual join observer. Submission, status, listing, and negative Stop use the original task. Up to eight originals remain retained for the app lifetime; no task, copy, writer, or resource is retired or replaced by a status result. Every retained preparation, including a successful joined one, conservatively counts as foreground work for the reviewer until a separate actual retirement protocol exists. This is a reviewer liveness/capacity limitation, not completed reviewer scheduling.

Before fresh local preparation, the worker runs the actual bounded current proposal/evaluation inspection and active-context inspection, checking source identity, Stop and its 120-second preparation deadline between steps. The final service method is fixed; no arbitrary callback or inference grant is added. The original preparation intent, writer/capture and copy flow remains in place, with negative checks at phase boundaries and existing recovery recording. Work already inside a bounded native operation may finish before Stop is observed; this source does not claim cancellation proves zero effects.

The exact authenticated historical learning ledger is read before fresh work. A matching prior request is captured once and returned as `historyOnly: true`, including later phases such as `recoveryRequired`. It does not allocate copies or claim an arm. This is an authenticated retained historical snapshot. Its reader does not establish protected-latestness if an intact older public head survives, and it is **not** an immutable original final-preparation receipt: the stored evaluation currently has no original-final-preparation locator. No missing record establishes unused identity, and fresh work still requires the existing positive current proof. The desktop UI/IPC adapter must never use a history-only result as a fresh preparation or Run grant.

`View` exposes the exact request and request/project IDs, sticky Stop, returned/joined state, recoveryRequired, historyOnly, and result/error. The request objective is at most 16 KiB, the native result at most 1 MiB. A result is withheld until both the real worker join and retained observer completion are observed. Unknown outcomes keep custody. Stop/status do not join synchronously or acquire the Store gate. Result and error are mutually exclusive after a known join.

Parent-owned integration: the four preparation IPC wrappers and the legacy adapter must call this same task; catalog reads must not mark a live `preparing` record interrupted. No new persisted wire or schema version, runtime qualifier, provider execution, promotion, or cleanup permission is added.

Source regressions include an actual successful native task performing its own scans and copy materialization, original replay with unchanged command/directory sets, and separate cold metadata-only recovery. Both originally failing desktop paired/disconnect journeys now use the real native task. Further cases cover stopped/expired zero fresh work, exact matching historical recovery, later-phase history without a second claim/copy, corrupted historical source refusal, same original resubmission, real Store wait with independent status/Stop, real TLS teardown, and resource/control substitution. These tests are not yet executed.

Focused native selectors for the central run:
- `learning_evaluation::tests::stopped_or_expired_preparation_has_no_fresh_writes_or_copies`
- `learning_evaluation::tests::exact_preparation_history_recovers_before_stop_without_new_inspection_or_copy`
- `learning_evaluation::tests::later_phase_preparation_recovery_is_history_only_without_a_second_copy_or_claim`
- `learning_evaluation::tests::preparation_historical_reader_rejects_modified_public_ledger_without_new_writes`
- `native_activity::learning_evaluation_prepare::tests`
- `direct_chat::tests::evaluation_admission_tests::actual_native_preparation_joins_scans_and_copies_then_recovers_exact_original_and_cold_history`
- `direct_chat::tests::evaluation_admission_tests::paired_native_grants_deliver_frozen_context_capture_model_and_never_replay`
- `direct_chat::tests::connection_tests::saved_disconnect_blocks_both_native_evaluation_arms_before_claiming_their_grants`

Validation: rustfmt checks on all ten changed Rust files and standard `git apply --check --whitespace=error` against the exact base passed. Connections source-reviewed native custody and the actual positive desktop fixtures; Storage source-reviewed the lower historical/negative-control boundary. Root independently reviewed production and owns the separate IPC/UI adapters. Source review is not native validation.
