# Original runtime inspection custody

The actual `inspect_codex_runtime` desktop command now enters the setup-owned
NativeActivity ledger using the exact original command UUID before extracting
service, Core, BlobStore or paired application leases. An unavailable extraction,
registration or start remains a retained unknown; a later call cannot remint it.

A new native task owns those exact resources and the existing inspection broker.
Its weak links to the ledger and DesktopRuntime avoid a ledger/runtime/task cycle.
The actual thread handle is retained before releasing its start channel. A lost
IPC reply only removes its one bounded waiter. The native task, resources, handle
and result remain retained. No drop/return/panic/join removes its activity entry.
The original worker invokes the existing fixed provider inspector; no saved report
or command-only status constructs another provider process.

Current calls verify the original runtime container, service/Core/blob Arcs and
both opaque original lock leases. The leases verify their retained root/lock
identities against the current base and selected roots; paths alone are never
owners. Existing native evidence checks the actual current Core before and after
reads. These checks bracket the original probe and final persistence, not every
syscall in the provider inspector. This slice does not qualify process descendants
or turn historical inspection reports into release/inference authority.

The duplicate branch only reads the original saved report or retries persistence
of the existing broker's exact retained InspectionCompletion. It cannot prepare,
probe, enqueue or spawn. A saved Pending without that completion remains Pending;
missing rows remain unavailable. Original persistence after collection advances
the ledger generation and remains a Store write that invalidates a verified
backup snapshot. A completed historical record recovered by a new native scope
can return without starting any worker, and remains historical recovery only.

At most 16 tasks/reports are retained in this family; global unresolved admission
entries remain under the existing 4096 bound. Capacity refusal can retain a lost
registration entry and never means the family is empty. This is a conservative
session limit until genuine original child/process settlement is implemented.
Actual join runs outside task/ledger mutexes, including remaining thread-local
teardown. An in-flight or lost join stays unavailable. The missing-coverage
census list is unchanged. There is no all-writer, activation,
backup, installation or settlement capability from this implementation.

Source fixtures use disposable stores, real application lock leases and retained
threads with synthetic callbacks. They do not launch Codex or any provider and
have not been run in the specialist checkout. Central qualification is required.
