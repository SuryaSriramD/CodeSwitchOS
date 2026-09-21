# Saved application reviews in the desktop backend

The native broker connects explicit user preparation to the real saved-review service. It creates durable review data and provides authenticated discovery, inspection, metadata pages and read-only classification. It does not apply a candidate, approve checks, record consent or establish native execution qualification. The renderer supplies an exact candidate/request identity; it cannot supply a destination path, file bytes, manifest or filesystem observations.

## Original preparation and recovery

One native thread retains the original application-lock file descriptor and service/session/blob handles. Inside that thread, it owns authenticated review inputs, then borrows them for the original prepared review. The callback drives actual `review_inputs`, `prepare_review_user` and `advance` calls. Rust lexical lifetimes retain these values together; no self-referential or unsafe owner container is used.

The exact request, original cancellation token and absolute 300-second deadline are registered before the worker is scheduled. Queueing is part of that budget. Core receives the same token and only the remaining duration. The candidate inspection reservation remains held through preparation, persistence pauses and callback exit. Inputs and sampler are dropped, then the reservation is released, before terminal status becomes visible.

A persistence error pauses that original callback. Explicit Retry uses the same request, input/sampler, token and deadline; it never rearms a budget or resamples. Stop signals the original token independently of Store, Runtime and full reader locks, and wakes a paused callback. A successful repeated Stop reply confirms sticky Stop metadata even if the deadline or shutdown signalled the token first. An unavailable Stop reply remains uncertain: callers can retry the same original identity.

A committed Ready receipt remains historical evidence after Stop. An incomplete saved receipt is history only after the original callback ends. Receipt lookup and restart discovery never reconstruct an owner or authorize Retry. Other failures preserve previously verified receipt facts. The broker does not infer completion from a lost reply or imply that Stop undoes durable records.

The broker retains at most 64 small local operation summaries and evicts only terminal entries. Status is local state; authenticated lookup uses the original full request. Durable history discovery survives process restart and does not depend on renderer memory.

## Reads, pages and classification

Explicit inspect/open/classify requests include a fresh `readId` and the exact saved-review request; classification also binds the saved manifest digest. Each read registers its original token before its first await and has one absolute 30-second budget. The actual blocking worker owns its read/inspection reservations even if the waiting IPC future is dropped. Those reservations are released before terminal read status is published.

Repeated exact read identities return retained status/results and never re-observe while retained. Changed request/kind/digest for the same retained ID rejects. Status and Stop touch small control state independently of the full cached data. Local read status is bounded to 64 summaries; an evicted or restarted read has no recoverable native observation. A new observation then requires explicit user action with a new ID.

The cache holds one authenticated Ready reader and one actual frozen classification vector. Reopen exposes current input eligibility separately from historical receipt validity. Metadata/classification pages authenticate the retained record/current core and contain at most 128 rows. They do not return file or extended-attribute bytes. Filesystem device/inode values are canonical decimal strings, preserving the full `u64` range across JavaScript IPC. Manifest digests remain core proofs and must not be recomputed from display mappings.

Both page envelopes use an 8 MiB counted serialization limit. A conservative bound for 128 valid rows is `128 * (6 * 4096 path bytes + 8192 other metadata bytes)` (4 MiB), plus less than 64 KiB of envelope. This admits worst-case JSON escaping without narrowing the core path bounds. Small responses use 64 KiB; unsafe JSON integer counters reject instead of silently rounding.

Classification preserves actual core outcomes (`before`, `staged`, `after`, `displaced`, `diverged`, `unknown`) and the original frozen read ID. Counts and metadata pages derive from that same vector. Completion time labels a finished sample, not an atomic observation against editors. Without an authenticated created-path journal, created paths remain Unknown. Every classification reports `canResume=false` and `provesEffectExecution=false`.

## History discovery

The broker calls the bounded core history API with up to 16 entries per page. It retains at most eight opaque project/core-bound cursors behind random token IDs; renderer tokens cannot reconstruct cursors or authority. Discovery scans immutable command projection keys so missing or unverifiable review heads remain explicit issue rows. It performs no checkout/blob completeness observation. Pages are non-atomic and have a fixed lexical upper key; records behind a cursor require a new scan. Application shutdown cancels the original in-progress history read.

## Commands and limitations

The native commands are `prepare_application_review`, `get_application_review_status`, `retry_application_review`, `stop_application_review`, `get_application_review_lookup`, `inspect_application_review`, `open_application_review`, `classify_application_review`, `get_application_review_read_status`, `stop_application_review_read`, `get_application_review_page`, `get_application_review_classification_page` and `list_application_reviews`.

The shared/frontend consumer is a separately verified component. Native tests use actual encrypted Store/BlobStore and public project/capture/plan/workspace/artifact/candidate APIs with explicit synthetic storage backends; they do not qualify APFS, Keychain, providers or the packaged GUI. Actual native-wire fixtures are exported only from a test through an explicit environment variable. Full approved-check sequencing, descendant quiescence, application consent, durable effect execution and recovery remain separate requirements.
