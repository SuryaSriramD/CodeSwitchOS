# Learning-review metadata join custody

Source checkpoint only. No Cargo/native tests were run in this checkout.

Settings, queue history and cancellation metadata keep the original native worker handle and a retained Tauri blocking observer before either startup latch is released. Only that observer waits for the actual worker join, outside task, runtime, Store and activity locks. Status, list and acknowledgment poll the retained observer future; they do not join a thread synchronously or treat `is_finished` as completed TLS cleanup.

The native join outcome is recorded before destroying a panic payload. A blocked or failed observer keeps the owner unresolved. Metadata retirement still requires both actual joins, a normal original return, the exact offered publication, and the original resource allocation. Panic or missing custody cannot retire the fence. A successful settings result remains observable after later Stop; that observation describes the original completed metadata write.

Added actual-worker regressions cover TLS teardown while status/list/Stop remain responsive, a blocking and panicking payload destructor, and original result preservation across activity contention and substituted resources. They observe the same original under fixed deadlines and retain unresolved owners. Existing Store-blocked Stop, queued source replacement, replay, poisoned slot and unoffered-publication assertions remain.

Connections peer source review found no blocker. Rustfmt and whitespace checks passed. Central native selector: `native_activity::learning_review::tests`. Reviewer model inference, runtime qualification and settled spending-account ownership are separate gates and unchanged by this metadata-only repair.
