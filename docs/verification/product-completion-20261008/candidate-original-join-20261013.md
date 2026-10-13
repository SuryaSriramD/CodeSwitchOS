# Candidate and saved-review original join custody

Source checkpoint only; no Cargo/native tests were run in this specialist checkout.

Candidate creation and saved-review submission now retain one Tauri blocking observer beside the original native worker handle before releasing the callback. The observer joins that exact native thread outside task, runtime, Store and activity locks, records its outcome, then drains only the closed original cancellation-timer scope. `NativeReviewTimers::join_after_original` retains the existing 64-timer bound and never reconstructs a missing handle or treats a still-owned timer as complete. Existing `join_finished` consumers are unchanged.

Repeated admission, saved-review/candidate IPC, refresh and collection observation only poll the retained observer future. Native join facts remain in the original task if ledger publication is contended; no replacement thread or repeated callback is created. Resource shedding still needs successful actual worker/observer/timer joins, the exact immutable completion receipt, current source/resource checks and the original ledger identity. Errors or missing evidence keep heavy resources and occupied request identity.

The new actual TLS regression checks repeated same-original admission and Stop within two seconds, records native/timer completion while the ledger is held, then publishes the same completion after contention. It asserts one callback and no replacement. Lower timer tests use actual original timers and check open/live scopes plus a missing original handle. Existing genuine candidate/review publication tests retain receipt and original identity checks.

Validation: Connections independently source-reviewed the original/observer retention, timer drain, sticky outcomes and unchanged receipt/source boundary with no blocker. Rustfmt and whitespace checks passed. Central selectors: `native_activity::candidate_task::tests`, `custody_joined_tests`, and `review_timers::tests`. This fixes thread/timer joins on IPC paths; it does not qualify unrelated producer closure, provider inference, application execution, or process-effect settlement.
