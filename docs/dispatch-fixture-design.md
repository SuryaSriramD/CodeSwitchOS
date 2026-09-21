# Coordinator-to-runner integration fixture

The opt-in `dispatch_fixture` example connects the encrypted execution ledger, context compiler/delivery service, independent repository snapshot and private runner client. It is a development harness, excluded unless `fixture-dispatch` is selected. The desktop has no command for it.

## What actually runs

The harness creates a fresh synthetic Git repository, captures and materializes an independent baseline, opens a SQLCipher fixture database, and prepares a synthetic model-attempt record. Its account/provider bindings are fixtures. The only action process is `/bin/sh` executing a fixed built-in `printf`; crash mode also starts `/bin/sleep`. No Claude/Codex session, credentials, history or model inference is involved.

1. Persist the core generation, physical writer reservation and prepared action.
2. Compile and durably queue the exact context package with the matching assignment/account/plan/workspace bindings.
3. Persist the exact fixture command, policy, context hash and runner binding.
4. Commit the action's dispatch intent before sending the private Start frame.
5. Exercise an identical dispatch retry and verify that its receipt is marked duplicate; launch only once.
6. Poll the runner client with exact binding validation and heartbeat service.
7. Compare captured output byte-for-byte with the queued context. Only an exact, complete echo produces Included evidence. It does not establish provider acceptance or acknowledgment.
8. Persist the process observation, mark external effects Unknown and retain the writer reservation. The fixture intentionally supplies no descendant-quiescence or workspace-reconciliation proof.

`recover` requires this harness's own marker, reopens its database and begins a new core generation. It fences the old run and reports unresolved actions. It never redispatches them.

## Verification

Build and run:

```sh
CARGO_TARGET_DIR=/tmp/codeswitchos-target node scripts/native.mjs cargo build -p codeswitch-runner --bin codeswitch-runner
CARGO_TARGET_DIR=/tmp/codeswitchos-target node scripts/native.mjs cargo build -p codeswitch-orchestrator --example dispatch_fixture --features fixture-dispatch
CARGO_TARGET_DIR=/tmp/codeswitchos-target node scripts/native.mjs cargo build -p codeswitch-orchestrator --example supervisor_dispatch_fixture --features fixture-dispatch
python3 scripts/verify-dispatch-fixture.py /tmp/codeswitchos-target/debug/examples/dispatch_fixture /tmp/codeswitchos-target/debug/codeswitch-runner --supervisor-binary /tmp/codeswitchos-target/debug/examples/supervisor_dispatch_fixture --report docs/verification/dispatch-fixture.json
```

The driver tests normal exact-byte echo and a real coordinator SIGKILL after its action's Started observation. It checks that the observed action stops, then reopens the encrypted records and verifies one unreleased run, one Unknown action and no redispatch. [Recorded result](verification/dispatch-fixture.json).

The driver observes the action PID. The separate runner test suite verifies cleanup of cooperating descendants. Neither result proves escaped-descendant containment or survival of watchdog death.

## Supervisor and duplex transport

`supervisor_dispatch_fixture` uses the same opt-in feature and a distinct marker
and public synthetic key. It registers a draft-planning supervisor with objective
revision 1 and draft revision 0. No assignment, approved plan, repository or
physical writer is fabricated. Its stored phase is planning, while the fixture
runtime, objective and report explicitly identify this as synthetic process
evidence with no provider run.

The example commits the exact context and dispatch input, tests duplicate
dispatch receipt suppression, and starts `/bin/cat` under a supervisor runner
scope. It sends the exact compiled UTF-8 context in 512-byte chunks through the
duplex client. Each next chunk waits for a correlated actual input-write
observation. After all bytes, it requests input EOF and waits for the correlated
close observation. Output arrives incrementally and is checked against the
stored input with a bounded accumulator.

Only complete exact echo plus observed input close records `Included`. It makes
no provider-acceptance or acknowledgment claim. A normal terminal observation
still leaves effects `Unknown`, because the fixture does not certify descendant
quiescence or broker-effect reconciliation. The report verifies zero worker runs
and a zero writer-generation counter.

In crash mode a fixed `/bin/sh` runs cat then sleep. The driver waits until the
context was durably included, kills its exact owned coordinator, verifies the
observed action stops, and reopens SQLCipher under a new core generation. The
same supervisor action is `Unknown`, its run needs reconciliation, its historical
Included record survives and no action is redispatched. The passing combined
report includes normal worker capture, worker crash, supervisor duplex, and
supervisor crash-after-inclusion evidence. The verified supervisor input was
1,586 bytes across four output events.

## Scope limits

This harness uses synthetic temporary repositories and a public test database key. Its files contain no user project data; they are not production encrypted workspace storage. Actual APFS mounting and repository materialization are qualified separately through the [managed workspace service](managed-workspace-design.md).

The worker fixture retains explicit terminal-capture mode; the supervisor fixture
tests bounded duplex byte transport. Neither parses actual provider events or
mediates provider approvals. Production dispatcher/admission, native session
adapters, capability enforcement, actual provider recovery and validated resource
release remain implementation work. The full application's 1,000-crash gate
remains open.
