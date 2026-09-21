# Encrypted storage increment

`codeswitch-storage` implements application-owned JSON projections, immutable events, committed replay cursors, a notification outbox, project-scoped FTS5, encrypted database snapshots, authenticated blobs, and a macOS Keychain helper. It is a foundation for implementation-plan milestone 2, not proof of provider-runtime or beta qualification.

## Encryption and custody

- SQLCipher is built into the application through `rusqlite`'s `bundled-sqlcipher-vendored-openssl` feature. Startup verifies `cipher_version`, supplies an exact 32-byte random key before any schema read, forces version-4 settings, and performs a real schema read to validate the key. Plaintext SQLite files and wrong keys fail; no plaintext fallback or implicit plaintext migration exists.
- The connection uses WAL, `synchronous=FULL`, foreign keys, in-memory temporary storage, and SQLCipher memory wiping. Database files have user-only permissions on Unix. SQLCipher encrypts database and WAL pages. An unlocked application still handles plaintext in memory; this is encryption at rest, not a sandbox for provider processes.
- `app_key(service, account, create_if_missing)` uses Security.framework directly. Pass `false` when an application database already exists. Missing, malformed, inaccessible, or locked Keychain state fails instead of replacing the key. The caller must hold the app-wide single-instance lock before first initialization. This helper never reads provider credentials or uses a shell command to retrieve secrets.
- The caller must exclude provider credentials from every application record. Explicit `redact_text`/`redact_value` helpers screen common token formats and sensitive JSON fields. Commit rejects recognized unredacted content. Pattern detection is incomplete: unidentified secrets, encodings, binary content, and unusual credential formats require upstream handling. Encryption does not make credentials admissible.

## Transaction contract

`Store::commit(key, expected_revision, command_id, projection, events)` starts an immediate transaction and atomically records the next projection revision, events, search rows, notification outbox entries, and original command response. An absent projection is revision zero. Acknowledgment follows a successful database commit. All SQLite access through a `Store` shares a mutex; SQLite provides transaction exclusion across connections. Normal commits additionally acquire the database dispatch gate described below, so a short external submission can remain serialized with authority changes after its SQLite claim transaction commits.

Command IDs are globally unique. Repeating identical arguments returns the original commit result. Different arguments under the same ID fail. Call `load_command_projection` before calculating random IDs or timestamps for a retry, then compare the caller's original-input digest embedded in that response. A later projection update does not overwrite a previous command's response.

Replay uses committed global event sequence numbers and requires a project ID. Gaps caused by other projects are expected. Search treats the query as literal terms and requires the same project scope. The outbox supplies stable delivery IDs and explicit acknowledgment; delivery is at least once. It represents event notifications, not proof that an external command was dispatched or completed. Domain action intents and recipient-specific work queues belong in caller-owned projections/events until dedicated schemas are introduced.

## Backup and blobs

`backup_to` uses the SQLite online backup API between encrypted connections with matching SQLCipher settings/key, verifies the result, synchronizes the file, and publishes it without overwriting an existing destination. `restore_from` validates a backup and restores to a new path. These APIs never overwrite the live database, copy a live WAL file blindly, export a key, or include a provider-native credential store. A restored database requires its original app key. Key migration/recovery UX is not implemented in this increment.

`BlobStore` stores plaintext-SHA256-addressed objects encrypted with AES-256-GCM, a random nonce, and an HKDF-derived domain-separated key. AAD binds format, content hash, and declared size. Reads authenticate and verify the plaintext content hash. Writes publish atomically with no overwrite; repeat puts verify the existing object. Hash filenames reveal equality and can reveal the identity of guessable content; object contents remain encrypted. Blob size is limited to 64 MiB.

Database backup does not automatically include blob files or workspaces. A full application backup must freeze its application manifest, back up the database, copy the referenced immutable encrypted blobs, and verify all referenced hashes. The encrypted APFS workspace-volume lifecycle, complete backup catalog, retention/deletion, and secure key recovery remain later implementation tasks.

## Validation

The crate tests encrypted database/WAL bytes, wrong keys, plaintext rejection, durable replay/outbox acknowledgment, idempotency, stale revisions, competing writers, rollback after a mid-transaction fault, scoped search, encrypted backup/restore, known-secret rejection/redaction, blob tampering/wrong keys, and future-schema rejection. Live Keychain UI/lock/recovery tests are intentionally not run by unit tests.

Earlier storage increment on the Apple Silicon development host: all 12 storage tests passed with `--features fault-injection`; `cargo clippy -p codeswitch-storage --all-targets --all-features -- -D warnings` passed. The external project volume caused vendored OpenSSL build cleanup to fail on filesystem metadata; rebuilding with `CARGO_TARGET_DIR=/tmp/codeswitchos-target` succeeded. Keep build artifacts on a normal local filesystem when developing from such a volume. macOS `/var` and `/tmp` aliases are resolved at the parent directory while SQLite still rejects a symlink at the database leaf.

### Storage process-kill harness

The standalone `crash_harness` example launches a new child writer for each trial and kills it with actual SIGKILL. A seeded schedule shuffles seven boundaries: transaction opened; event inserted before its search/outbox records; all events staged; projection staged; command response staged before commit; commit returned before ACK; and ACK emitted. It chooses a target revision between 2 and 12. At each boundary the child waits for a parent continuation, allowing reproducible kills while transactions are open and on both sides of commit acknowledgment.

The child emits an explicit ACK containing its event ID, sequence, revision, and command ID only after `Store::commit` returns. The parent records received ACK messages in a separate journal and calls `sync_all` before allowing the child to continue. After SIGKILL it rereads that journal, opens the encrypted database, and checks every acknowledged event survived. It also checks projection revision/content, the complete event stream, outbox identities, original command responses, scoped search, SQLite integrity, SQLCipher integrity, and foreign keys. Durable commits whose ACK was never received are allowed and counted separately. Every trial checks the actual process exit signal was SIGKILL; orderly process shutdown does not count.

Initial development run: **25/25 passed**, seed `20260915`; all seven boundaries exercised at least three times. All **146 received ACKs** survived; **150 events** were recovered, including four intentionally committed events killed before acknowledgment. Summary and per-trial databases/ACK journals were preserved at `/private/tmp/codeswitchos-storage-crash-25/summary.json` on this development host. The harness uses a fixed public fixture key and synthetic data only; it never accesses the app database, app Keychain item, or provider credentials.

To reproduce or run 1,000 storage trials (the output directory must not already exist):

```sh
CARGO_TARGET_DIR=/tmp/codeswitchos-target cargo run -p codeswitch-storage \
  --features fault-injection --example crash_harness -- \
  --trials 1000 --seed 20260915 --output /tmp/codeswitchos-storage-crash-1000
```

The subsequent **1,000/1,000 trial run passed**, seed `20260915`. All **6,003 received acknowledgments** survived; **6,146 events** were recovered, including 143 commits intentionally killed before acknowledgment. Each of the seven boundaries was exercised 142 or 143 times. The complete summary is retained at [verification/storage-crash-1000.json](verification/storage-crash-1000.json); per-trial databases and ACK journals are in `/private/tmp/codeswitchos-storage-crash-1000` on the development host.

The `fault-injection` feature is off by default; only the harness API exposes commit observers. This verifies controlled storage transaction/ACK boundaries, not arbitrary instructions inside SQLite, machine power loss, filesystem failures, coordinator dispatch recovery, Tauri IPC acknowledgment, provider processes, or encrypted workspace-volume behavior. Full native/core crash qualification remains a separate beta gate.

Primary references: [SQLCipher key and integrity API](https://www.zetetic.net/sqlcipher/sqlcipher-api/), [SQLCipher encryption design](https://www.zetetic.net/sqlcipher/design/), [rusqlite build features](https://github.com/rusqlite/rusqlite/blob/master/README.md), [Security.framework password API](https://docs.rs/security-framework/latest/security_framework/passwords/index.html).


## Cross-projection commit guards

`Store::commit_guarded` checks up to 64 distinct dependent projection revisions inside the same IMMEDIATE transaction as its projection, events, outbox and command receipt. A missing projection has revision zero. The context-delivery service uses this to prevent inclusion or queue records from committing after the execution authority changes or restarts. Guard order is canonicalized into the request identity; duplicate keys, self-guards and invalid revisions are rejected. Existing unguarded receipt fingerprints remain compatible.

Guards apply even to duplicate receipts. They establish that stored dependency revisions were current at commit; they do not grant execution permission or make database and external process effects atomic. Tests cover stale dependencies without partial effects, exact duplicates/changed guards and competing cross-projection writes through separate SQLCipher handles.

## Atomic companion projection updates

`Store::commit_with_updates(key, expected_revision, command_id, projection, events, updates, guards)` extends the same transaction implementation used by `commit` and `commit_guarded`. Each `ProjectionUpdate { key, expected_revision, value }` advances its projection to `expected_revision + 1`. A caller can use this to commit a spending reservation together with an execution action's dispatched state, while guarding current plan, account, profile and context revisions. The storage API checks revision consistency; the Rust domain service must validate their contents and authorize the transition.

For a fresh command, primary and companion revisions are checked before the first event or projection write. The primary state, companion states, immutable events, FTS rows, outbox and original primary response all commit or roll back together. A companion revision conflict returns `Error::GuardConflict` with its key, expected and actual revisions. This does not expose arbitrary SQL or create separate command receipts for companions.

Updates and guards are sorted independently for request identity. The combined count is at most 64. Repeated keys, primary-key collisions and update/guard collisions fail. Keys use the existing 256-byte identifier limit; writable revisions must be below SQLite's maximum signed integer. All payloads, events, keys and guards share the existing 8 MiB serialized request limit. Companion values receive the same known-secret screen as primary values and events; callers must explicitly redact before persistence.

An identical retry checks guards against current state and returns the original primary receipt with `duplicate: true`, without rewriting any projection. Companion expected revisions describe the original transaction and are not rechecked on an exact duplicate; subsequent companion changes remain intact. Changed companion values, expected revisions, keys or membership under the same command ID fail. When there are no companions, fingerprints remain byte-for-byte compatible with the existing guarded or unguarded API. A duplicate response records a historical commit and never authorizes redispatch.

The `fault-injection` feature adds `commit_with_updates_and_observer`. It emits the original boundaries, with `ProjectionStaged` after the primary and after each companion in sorted order. Existing `commit_with_observer` sequences remain unchanged. A callback error before commit rolls everything back; an error at `Committed` leaves the complete transaction durable and its original receipt available. This remains harness-only instrumentation.

Companion validation covers independent SQLCipher-handle races for competing writes and identical commands, changed guards and companion inputs, exact old fingerprints, explicit redaction, count/byte/revision limits, stale-revision rejection before staging, a database fault after the first companion, rollback at each projection/receipt staging boundary, reopened durability and post-commit observer errors. These are storage-level transaction checks, not qualification of a provider dispatch, external side effect or the full native crash gate.


## Dispatch versus authority-mutation gate

`Store::dispatch_guard()` acquires an exclusive advisory file lock for the
canonical database identity. Every ordinary commit API, including guarded,
companion-update and fault-injection variants, obtains that same gate before its
SQLite transaction. Store opening/schema initialization and outbox acknowledgment
also acquire it. Reads through an already-open Store do not require the gate.

The production dispatcher uses this sequence:

1. Obtain the gate **before** its final current-account, plan, policy, limits,
   profile, context, execution and expiry checks.
2. Persist the single-use submission claim with
   `commit_guarded_with_dispatch(&guard, ...)` or
   `commit_with_updates_with_dispatch(&guard, ...)`.
3. After that method returns, the claim transaction is committed and no SQLite
   transaction or connection mutex remains held. Retain the advisory guard while
   performing exactly one short transport submission.
4. Drop the guard. Competing authority mutations can now commit. A subsequent
   revocation must stop/reconcile any already-admitted operation under the
   execution service's rules.

The guard has private fields, supports neither Clone nor Deserialize, is bound to
one exact Store instance, and cannot move or be shared across threads. A guard
from another Store handle is rejected even if that handle opens the same database.
The two explicit commit variants validate the guard and preserve ordinary commit
fingerprints, revision checks, redaction and historical duplicate receipts.
Callers must inspect duplicate receipts; retaining a gate does not authorize a
second submission.

Each acquisition opens a fresh no-follow, close-on-exec lock descriptor. This
preserves exclusion between different Store handles and threads in one process,
as well as between cooperating processes. Acquisition polls nonblocking `flock`
against a monotonic five-second deadline and returns `DispatchBusy` if unavailable.
Callbacks must be short and nonreentrant: do not call an ordinary commit, open
another Store, wait for model output, or hold the gate across a session lifetime.
An ordinary recursive acquisition times out rather than silently reacquiring the
lock. Existing-handle reads remain available after a claim commits.

The lock lives in an app-owned `.codeswitch-dispatch` directory adjacent to the
database, with mode 0700 and a mode-0600 regular lock file. Its opaque name hashes
the canonical database path, device and inode. Directory and file ownership,
permissions, no-follow opens and retained physical identities are verified.
Database hard-link aliases, database or lock replacement, changed parent
identity, and symlink substitution fail closed. Lock files remain present after
unlock; never remove or recreate the live gate directory as a cleanup shortcut.
This advisory lock coordinates Store clients, not arbitrary SQL access or a
malicious same-user process. Native process containment must independently deny
access to the app's database and lock directory.

A process crash releases its file lock automatically. A claim committed before
the crash remains in SQLCipher; releasing the lock does not establish whether
bytes were sent, restore a permit, release budgets, or reconcile a workspace.
The durable core must retain and reconcile unknown outcomes. The gate also does
not freeze external account/configuration changes or wall-clock expiry during
I/O; the final live checks and bounded qualified transport remain necessary.

Focused gate tests cover all normal commit variants, same-Store and independent
Store handles, exact-Store guard rejection, no open SQLite transaction during
submission, live reads, independent databases, duplicate fingerprint preservation,
bounded recursive acquisition, outbox exclusion, private path substitution,
separate-process commit exclusion, and actual SIGKILL releasing the lock while a
committed claim survives. These establish storage serialization and crash-release
behavior, not a passing native provider journey or the full application crash gate.

Current gate increment verification on the Apple Silicon host: **36 storage
unit tests passed** with all features, including 11 gate tests; one ignored test
is the internal child-process entrypoint exercised by the process tests.
All-target/all-feature storage Clippy with warnings denied, formatting, and diff
checks passed. The process test explicitly observes lock contention before
allowing its competing commit, and the crash test verifies actual SIGKILL.
