# Original candidate preparation worker

Source-only additive caller, following the reviewed retained candidate-download
worker. No download, extraction, application verification, signing, installation,
launch or user-store action was performed while authoring this slice. The ten
new authored tests are unrun.

An explicit `prepare_release_candidate_bundle` request names the same setup-owned
request UUID already used by the artifact journal. The existing bundle journal
has a separate namespace for that UUID. The native broker requires the original
retained thread and its staged artifact observation, spends one preparation claim
before bounded enqueue, and never re-enqueues a lost/failed claim. This scheduling
observation cannot construct the native artifact or verification authority.

The existing worker borrows `BundlePreparation` from the exact `ReleaseDownload`
on its own stack. It does not move a self-reference across a thread boundary,
start a second worker, reconstruct the archive from a path, or call download again.
The new native convenience consumes its claim before constructor work, requires
its sealed live installed/base/cohort binding, and derives the original Core and
helper from that owner. Only the fixed production bundle publisher is accepted;
it remains unprovisioned. No renderer signer, helper, URL or JSON authority exists.

Each existing extraction/tree-file effect and fixed helper launch/poll uses the
same Store dispatch guard to recheck current Core, cancellation, exact signed
manifest, original installed source identity/critical stamps/passive resources,
loaded image and current original base/cohort. Full installed-tree verification
runs before preparation, after extraction/check completion, and brackets final
candidate-tree verification before first successful terminal publication. The
per-effect check does not claim a full installed-tree hash at every poll. Final
content or stamp drift refuses success and retains the original partial output.

The original download receipt remains a separate historical observation while
preparation borrows its artifact. Status gains an optional preparation observation;
its receipt never grants installation or activity settlement. The existing Stop
sets the same independent cancellation token without waiting for runtime, status,
Store or preparation locks. Once the preparation owner is retained, recover/cleanup
commands address that exact owner. They cannot return to transport or extract again.
A lost reservation ACK can be read back as the same authenticated Claimed receipt,
without another write or extraction. A missing claim remains unavailable. Existing
native low-level reservation behavior is preserved; this new caller never invokes
its preparation run twice.

Constructor refusal, uncertain queue delivery, panics, partial extraction, child
uncertainty and lost terminal ACKs keep recovery visible. A finished callback or
thread is not process-tree settlement; no positive activity retirement was added.
The actual borrowed owner remains retained through the worker command loop. UI
preparation enablement is a separate consumer change; this source slice registers
only the explicit native command and its historical status addition.

Still required: provisioned production publisher/signature qualification; genuine
successful signed download/preparation tests; prepared previous binary and exact
compatible source backup; all-writer quiescence; final immutable native replacement
approval and original replacement journal; launch health and rollback. This slice
supplies none of those grants and does not claim updater completion.
