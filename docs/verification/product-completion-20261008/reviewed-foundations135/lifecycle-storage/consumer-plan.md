# Dependent consumer plan — not implemented by this artifact

This storage-only patch does not change `project_lifecycle_snapshot` or any application effect boundary. The existing public-locator fail-open remains in those application readers until the following dependent joins are reviewed and installed. No format marker, producer or deletion executor is added.

## Actual retained preparation

The upper `CoordinatorService` lifecycle inspection owner is owned by Learning. Its constructor must authenticate the actual Core and requested nonnil project without first calling `active_project_fence`; it retains the lower owner. Each bounded advance rechecks original Core/source/negative control, and completion reads the exact lower owner, not the latest arbitrary cached projection. A project-existence/selection check is independent of proof that lifecycle writes are absent.

The next application slice must carry that upper owner through existing retained workers before constructing other owners which require lifecycle readiness:

- `native_activity_learning_memory.rs::Task::perform`: preserve exact original Change/Original recovery first. For fresh inspection/change, run lifecycle inspection before `prepare_learning_context_inspection` and `prepare_learning_memory_inspection`. Those factories currently call `active_project_fence` before returning an owner (`learning_context_current.rs` and `learning_memory.rs`), so warming after either call is too late.
- `native_activity_learning_evaluation_prepare.rs`: recover the authenticated same-ID historical result first; run lifecycle inspection in the actual retained task before fresh learning memory/context inspection and controlled evaluation preparation. Stop and the original 120-second bound apply to this work as well. No synchronous scan in IPC prepare/status.
- Direct Chat: `direct_chat.rs::perform` already owns the turn, Stop, writer, run, service and Core and has a bounded learning inspection loop, but writer/run preparation may already require lifecycle. Therefore inserting only before its existing `prepare_learning_context_inspection` is insufficient for a global cutover. The original retained preflight/Send startup owner must inspect before first writer/run preparation; the worker then uses the cheap exact read on every source check. `direct_chat_archive_preparation.rs` is intentionally synchronous metadata preparation and must not gain a census. Its caller needs a retained preparation stage before calling it.
- Materialization: each concrete retained materializer preparation must inspect before capturing `ProjectMaterializationGate::from_original`. `project_lifecycle_materialization.rs::enter_dispatch` only reads the completed proof under its already-held gate on each bounded filesystem mutation, with exact original Core/generation/revision equality. It must not rewarm after a failed mutation check.
- Outbox recovery: the retained recovery owner must inspect each selected project before effectful `chat_evidence_outbox` delivery/recovery. Preserve original receipt-first handling. `Deleting` remains a refusal, `Deleted` retains its exact omission publication semantics; proof unavailability must never become Deleted or Active0.

This is an ordering plan, not a claim that all existing preparation stages already expose suitable async/retained owners. The application slice must supply missing custody before switching its consumer.

## Explicit held-Store readers

Keep a helper taking the caller's `DispatchGuard` (for example `project_lifecycle_snapshot_with_dispatch` and `active_project_fence_with_dispatch`), backed by `read_native_project_lifecycle_with_dispatch`. Many current callers already hold a guard; adding a second acquisition to the existing central convenience function would deadlock/refuse. Adapt each held-gate call explicitly.

Known boundaries include `provider_submission::prepare_provider_submission` and its every-write recheck, `conversation_admission`, ordinary Send startup/origin/observation, `ProjectMaterializationGate::enter_dispatch`, and `chat_evidence_outbox` staging/delivery/recovery. Read-only unfenced metadata needs its own explicitly labeled observation path if kept; its result cannot authorize an effect.

Fixed storage writers already holding an Immediate transaction can use `require_native_project_lifecycle_in` on that exact connection. Do not call the public reader recursively under the Store mutex. This internal check neither scans nor initializes. A public read followed by a later transaction is not itself a transaction source fence; the saved lifecycle revision must still be guarded and the same-connection current proof checked where the fixed consumer requires it.

## Recovery and validation

Keep exact original acknowledgments before new positive readiness requirements wherever existing contracts allow them. Saved results and historical owners do not supply a current cache or a new effect owner. Native selected writes may advance an existing positive binding through exact authenticated suffix verification; any selected/bootstrap write drops absence. A retained original owner refuses a changed selected binding even when the global cache tracked it.

Before declaring the application hole closed, exercise actual cold preparation→complete proof→fresh operation, raw/external drift between preparation and effect→zero effect, late Stop, source replacement, Deleting/Deleted, same-ID lost reply/history, and original materializer/outbox receipts. Keep public head rollback/deleted locators with protected Q/private survivors as the adversarial source. Older binaries remain outside the new guarantee; deletion/rollback compatibility needs a separately reserved authenticated format cutoff and real backup/release qualification.
