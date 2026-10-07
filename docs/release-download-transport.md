# Original-owner release download transport

This is a source checkpoint, not a successful release download or installed-app
qualification. New native tests have been authored but not run in this worktree.
The root integrator owns compilation, Rust 1.88 qualification and focused tests.
The previously integrated manifest/staging suites remain separate evidence.

## Native boundary

`ReleaseUpdateService::prepare_release_download` prepares a non-cloneable native
owner with the original request UUID, actual `CoreSession`, measured helper,
authenticated release receipt, private staging-directory FD and rollback
references. Preparation does not launch DNS or HTTP. The owner is driven once
on its own native worker thread; there is no renderer command or automatic
startup/download integration in this checkpoint.

Manifest format 2 adds a signed exact public GitHub asset API URL:
`https://api.github.com/repos/{owner}/{repository}/releases/assets/{id}`. Its
signature covers that locator together with the existing exact artifact digest,
size, platform, channel, schema, generation, expiry and rollout fields. Format 2
uses its own signature domain. Format 1 retains its exact canonical bytes and
remains inspectable/plannable/stageable; it cannot authorize this transport.
This is a manifest-format change, not a storage migration (store schema 7).

Before the first process/network effect, the original staging intent is durably
claimed with the core identity, helper measurement and signed public locator.
Each DNS launch/poll and each current-thread HTTP polling slice reauthenticates
that exact original claim, current head, current core and current eligible
manifest under the dispatch gate. Body writes repeat that check immediately
before writing the held original file. A current restrictive manifest, expiry,
changed rollout/platform eligibility, cancellation or replaced core stops new
polls/writes; none implies that earlier effects did not occur.

## Network and resource bounds

- Only the signed `api.github.com` locator is an initial target. Only exact
  `release-assets.githubusercontent.com` or `objects.githubusercontent.com`
  absolute HTTPS URLs are accepted as redirects. Credentials, explicit ports,
  fragments, normalization, alternate hosts and relative redirects are refused.
- Status 200 requires one exact signed `Content-Length`, no content encoding,
  transfer encoding or range response. Status 302 is the only redirect. At most
  three original requests (two redirects) are allowed; cycles are refused.
- Each hop has a fresh client, one selected public IP, exact TLS server name and
  checked actual response peer. There is no fallback address attempt. Fixed-host
  DNS runs in an original retained watchdog child with a three-second runtime,
  500 ms heartbeat, zero Stop grace, at most 16 addresses and a 4096-byte reply.
  The helper's new purpose uses private protocol version 6 and actual original
  core/stage/manifest/hop correlation; it grants no inference or project writer.
- HTTP is HTTPS/HTTP 1 only, with no proxy, automatic redirect, retry,
  decompression, cookies, client certificate, TLS key-log callback or ambient
  DNS fallback. Each hop uses a fresh non-idle-pooled client and explicit local
  Rustls/ring configuration with compiled trust roots. No process-global crypto
  provider is changed and no platform revocation verifier is invoked.
- The transfer has a 180-second cooperative deadline, 10-second connection/read
  timeouts and 25 ms guarded polling slices. A timeout slice retains the exact
  pending future; it never recreates a GET. DNS cancellation retains its original
  child for cleanup observation. Runtime disposal closes original HTTP tasks.
- Accepted response headers are at most 64 entries and 32 KiB, with an 8192-byte
  Location limit. The locked Hyper HTTP/1 parser has a separate 417,792-byte
  read-buffer maximum before application header validation; 32 KiB is not claimed
  as a parser allocation bound. Body frames are split into original staging
  chunks of at most 64 KiB, bounded by signed size (maximum 8 GiB) and final hash.

The deadlines are cooperative bounds on the original event loop/watchdog, not a
promise to interrupt a kernel filesystem syscall or uninterruptible process
state. HTTP/TLS/OS implementation allocations are not claimed to fit a single
32 KiB budget. There are no actual network or DNS qualification results yet.

## Recovery and credential handling

The first submitted original owner becomes spent before DNS/HTTP. A failed,
panicked or cancelled transfer freezes `RecoveryRequired`; matching file bytes,
an absent reply or a restarted process cannot create another download owner.
The original owner can only finish its retained result or reconcile its exact
frozen terminal commit after a lost acknowledgement. It never repeats DNS,
redirects or GETs. Original terminal receipts retain the signed expected digest
and byte count. Existing lifetime spent-ID retention and full-capacity refusal
remain in effect; unresolved entries are never evicted.

Only the signed public API URL enters durable provenance. Ephemeral CDN query
capabilities stay in private native URL/request state and are never added to
IPC, receipts, error strings or application logs. Transport types carrying them
do not implement `Debug` or serialization. The transport never supplies account
credentials via URLs, environment or headers. All network errors are mapped to
fixed messages; this is not a general authenticated GitHub client.

`Verified` means the original held staging file completed size/hash checks. It
does not authorize extraction, installation, publication or rollback. Original
backup/bundle references remain retained observations; they are not adoption or
restore capabilities. A future installer must independently revalidate current
publisher trust, signed metadata, installation/schema/upgrade binding, artifact
signing, preserved authenticated backup and retained rollback bundle, then
qualify replacement and launch health. Production release trust remains empty
and explicit; no test publisher is accepted in production.

## Qualification handoff

The isolated dependency checkpoint is `92e6d1c`; see the linked
[dependency decision](release-transport-dependencies.md). New authored tests:

- 6 manifest/URL/HTTP/DNS parser/client configuration tests, including a frozen
  format-1 canonical byte digest and explicit format-2 domain separation;
- 5 original-owner fixtures for lost terminal ACK, panic after matching bytes,
  current core/manifest replacement, pre-submission Stop and a retained pending
  future. These use private fault injection and make no HTTP/DNS calls;
- 3 original watchdog fixtures using deterministic local Python in place of DNS:
  terminal settlement and single-use launch, invalid output/exit, and original
  cancellation/cleanup. The native wrapper must provide the rebuilt helper;
- 2 fixed-host/public-IP runner tests plus 1 purpose/version separation test.

Run the existing native wrapper serially with one build job/test thread and a
helper built from this exact runner source. Focused selectors are orchestrator
`release_update::` (expected 35 including the 21 existing tests), runner
`release_dns::` (2), and runner
`protocol::tests::release_download_v6_cannot_be_labeled_as_an_action_or_older_protocol`
(1), followed by assembled strict Clippy. Preserve the first failure and its
source hash. Real HTTPS interoperability, hostname/certificate rejection,
network cancellation and supported-host Rust 1.88 execution remain open until
centrally qualified; the authored tests must not be described as that evidence.
