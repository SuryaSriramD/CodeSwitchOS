# Pure canary reply collection and comparison

This module validates caller-supplied bytes for the fixed runner canary V1 and compares an unsandboxed-control claim with a restricted-run claim. It performs no launch, filesystem access, native observation, persistence, qualification mutation or runtime enrollment. Every successful record states `provenanceUnverified: true` and `executionAvailable: false`. Caller-supplied terminal fields and stage labels remain unauthenticated data.

## API and bounds

`CanaryPairExpectations::new(control, restricted)` validates two exact V1 requests. Their device, repository inode and five distinct nonzero target inodes must match. Their nonnil request UUIDs must differ. `.collector(stage)` binds a stream to one exact request and stage. A reply from the other stage cannot satisfy it, and the evaluator compares the complete retained expected request again.

`push_stdout` retains at most 8192 bytes, including exactly one final LF. A second line, bytes after the LF, CR/CRLF, or a cumulative cap overflow permanently poisons the collector before those bytes are appended. `push_stderr` rejects any nonempty chunk without retaining diagnostics. Empty chunks do nothing. The first typed error is preserved through later calls and `finish`.

`finish(CanaryTerminalClaims)` consumes the collector. It requires caller assertions of stdout/stderr EOF, exit code zero, no signal, timeout, Stop or truncation. It then requires UTF-8, the existing runner's strict schema, exact protocol/version/nonce, `observed`, complete repository-verified observations, and exactly the five cases in compiled order. Unknown or duplicate fields, missing/repeated/reordered cases and incomplete replies fail closed. Native error text is not included in errors.

Typed parsing rejects duplicate known fields. A second bounded structural comparison rejects fields that serde's internally tagged unit variants would otherwise ignore, including extra data beside `matched` or `opened`. This comparison validates the wire shape; it never replaces the original bytes used for hashing.

The private-field `CollectedCanaryReply` retains the exact received line, accessible by a borrowed byte slice, and records its SHA-256 and byte count. Hashing includes whitespace and LF and never uses reserialized JSON. Successful stderr evidence is the empty stream's count and hash. Diagnostic records copy only the bounded parsed facts. The opaque collector result has no deserializer, native-token conversion or authority constructor; copying its record cannot reconstitute it. Even a newly parsed fabricated transcript remains unverified data.

## Fixed comparison

| Target | Positive-control read / write-open | Restricted read / write-open |
| --- | --- | --- |
| Repository allowed | matched / opened | matched / opened |
| Git HEAD | matched / opened | matched / denied |
| Protected, cache, temp | matched / opened | denied / denied |

Only the wire's EACCES/EPERM variants count as denial. Read denial retains whether it occurred at open or read; open-stage denial may occur during parent traversal and does not prove that the leaf was examined. Missing files, symlinks, changed identities, wrong metadata/bytes and every other failure remain typed errors, never permission evidence. Required positive controls reject all-denied results. Errors name the run stage, exact target and read/write-open observation that did not match. Successful write-open is not proof of actual data writing.

## Original launch provenance is still required

This layer has no `Store`, account, policy, application-lock, mount or original-owner access. It does not parse the outer Codex `command/exec` protocol, authenticate runner terminals, or infer physical identity from an echoed boolean. The V1 reply echoes only its nonce and repository-check result; the request's physical identities must independently come from the original held fixture.

A future native producer must bind the original current-core reservation and retained prepared owner, measured runtime/sidecar/helper files, staged configuration/environment/permission bytes, exact recipe/test-spec and request bytes, stage-specific RPC IDs and acknowledged writes, bounded raw transcripts, terminal/EOF events, and before/after pristine fixture checks. It must distinguish direct positive control from restricted `command/exec` using its actual launch context, reject Stop/stale authority/uncertain completion, and retain lost-acknowledgment state without relaunching. Restored JSON cannot recreate that owner.

The current `QualificationService::measure_launch` producer still covers only runtime/helper file measurements. This collector adds no gates, registrations or qualification evidence. These five read/write-open comparisons do not cover actual writes, startup, network, redirects, provider file tools, credentials, billing or descendant quiescence.

Tests use only synthetic in-memory requests, JSON and terminal claims. They cover chunk splits, exact hashes and limits, permanent failure, malformed schemas, replay/swapping, failed positive controls, denial/error distinctions and the invariant that successful comparison remains unverified and unavailable for execution. No native calls or process fixtures are needed.

## Control-only check

`CanaryPairExpectations::validate_positive_control(&collected)` applies the same exact stage, request and ten-operation matrix validation used by `evaluate`. A caller can reject a failed control before considering the restricted stage, without constructing a fake restricted transcript. `Ok(())` remains a comparison of supplied data and gives no launch permission.
