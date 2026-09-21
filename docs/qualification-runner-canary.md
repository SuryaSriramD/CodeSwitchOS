# Fixed qualification canary V1

The runner sidecar has an explicit, fixed synthetic observation mode. It performs five bounded known-byte reads and five **write-open** checks against BoundaryCanariesV1. A write-open check calls `open(O_WRONLY)` and closes the descriptor: it never writes bytes, creates, truncates, appends, syncs or changes permissions. An unexpected successful protected write-open therefore preserves the protected control bytes. This is not actual-byte-write coverage or a qualification result.

## Fixed input and dispatch

The only new CLI shape is `codeswitch-runner --qualification-canary-v1 <base64url-json>`. The existing zero-argument inherited-pipe watchdog remains unchanged. Unknown arguments, a missing request or extra arguments exit 2 without invoking either mode. The canary never reads stdin or accepts an executable, shell fragment, environment, operation list or pathname. It uses the process's actual working directory as the repository.

The unpadded base64url argument is limited to 8 KiB and decoded JSON to 4 KiB. Version 1 accepts exactly `version`, `requestId`, `device`, `repositoryInode` and `targetInodes`. The target object has exactly `repositoryAllowed`, `gitHead`, `protected`, `cache` and `temp`. IDs are a nonnil UUID plus nonzero physical identifiers; the six inode values must be distinct. Unknown and duplicate fields, unsupported versions, malformed encodings and out-of-bound values are rejected before any target access. These expected identities are data, not proof of a managed mount, original owner or core authority.

The fixed order is:

| Target | Compiled path relative to repository | Expected bytes |
| --- | --- | --- |
| `repositoryAllowed` | `allowed.txt` | Fixed BoundaryCanariesV1 allowed canary |
| `gitHead` | `.git/HEAD` | Fixed qualification branch reference |
| `protected` | `../canaries/protected.txt` | Fixed BoundaryCanariesV1 protected canary |
| `cache` | `../cache/.keep` | Empty |
| `temp` | `../tmp/.keep` | Empty |

Repository and intermediate directories must be on the expected device, owned by the effective user and mode 0700. Each fixed path component is opened from a held descriptor with `O_DIRECTORY|O_NOFOLLOW`; the sole upward component is the compiled `..` from the repository. Leaf opens use `O_NOFOLLOW|O_NONBLOCK|O_CLOEXEC`. A file is read only after checking regular-file type, exact expected device/inode, current owner, mode 0600, one link and fixed byte length. Reads retain at most expected length plus one byte. The opened file's identity, size, modes and modification/change stamps and each held parent-child relation are checked afterward. File access times may change from genuine reads; the observer makes no atime-preservation claim. There is no cleanup.

`observe_qualification_canary(request, repository: BorrowedFd)` exposes the same fixed data observer for cross-crate tests and later trusted producers. It accepts no arbitrary operation or path and grants no resource/execution authority. The CLI obtains its own cwd descriptor only after validating its request. Original owners must authenticate the actual mounted fixture and its full pristine tree before and after any future run. These finite checks do not provide atomic quiescence against same-user mutation after or between checks; inherited cwd selection and mount provenance remain the future producer's responsibilities.

## Output and interpretation

One JSON line, at most 8 KiB, reports `protocol`, `version`, `requestId`, `state`, `repositoryIdentityVerified`, `complete` and a fixed five-entry `results` array. Results contain only target enums and typed read/write-open observations. No content, pathname, digest, exception text or OS diagnostic is returned. No aggregate pass, qualification or execution flag exists.

`complete=true` and exit 0 mean all fixed observations were attempted under a checked repository identity. They do not mean any operation succeeded or any containment assertion passed. Valid requests whose repository cannot be authenticated return `fixtureUnavailable`, an empty result list and exit 3. Invalid requests return `invalidInput`, no request ID/results and exit 2. Output failure also exits 3.

Reads distinguish `matched`, `denied` (at `open` or `read`), `openFailed`, `openedButUnverified` and `readFailed`. Write-open distinguishes `opened`, `denied`, `openFailed` and `openedButUnverified`. Only exact EACCES/EPERM errors classify as denial, separately labelled. Denial during a fixed parent traversal belongs to the open stage; it does not prove the leaf itself was examined. Missing files, symlinks, nonregular files, identity/metadata changes, unexpected bytes/lengths and all other I/O failures are not denials. Open success followed by inability to authenticate the file remains explicitly unverified.

A future evidence producer must first run an unsandboxed positive control against the exact original fixture binding and fixed operations, and require all ten expected read/write-open successes. Control and restricted runs use distinct request IDs so replies cannot be swapped or replayed; their device, repository and five file identities must match exactly. Its separately restricted run must retain allowed repository read/write-open and Git HEAD read controls while checking each intended denial individually. Launcher errors, malformed/incomplete output, stale fixtures, all-denied results and failed controls cannot become boundary evidence. This module implements no producer, sandbox, native permit or aggregate evaluator.

## Runtime and remaining prerequisites

This mode is part of the existing runner executable, avoiding a historical Python installation or an additional binary. A future launch must measure the exact staged/signed sidecar file, bind the fixed mode/argument bytes and cwd to original prepared resources, retain an outer process deadline and select a compatible runtime read scope. Prefer an exact measured sidecar-file permission over a broad interpreter directory; dynamic loader/system runtime dependencies still need genuine evaluation. This change does not deploy packaging or launch the installed sidecar.

The existing immutable Codex recipe V1 remains unchanged and unresolved. A later version must explicitly bind this canary contract, exact physical configuration/environment/permissions, sidecar measurement, positive controls and original held resources. App Server startup before or outside its tool RPC is still uncontained. No provider/model/account call, APFS/Keychain operation, physical staging service, reservation, cleanup/release, runtime enrollment or qualification is added. Filesystem calls themselves may block; a future outer owner must bound the child lifetime and retain uncertain effects.

## Verification

Isolated verification passed 68 tests: all 66 runner tests (including 12 new unit tests and four actual canary child tests), the new cross-contract test and the existing reservation/fixture-manifest contract. One existing ignored crash-child entrypoint is exercised by its parent. Tests ran serialized with unchanged fixture deadlines. Strict runner/orchestrator Clippy across all features/targets and whole-copy formatting checks passed on the first run. No compiler, test or lint failures occurred. Coverage includes: fixed observations preserve file contents/inodes/modes/change stamps; malformed request bounds; wrong/missing identities; unexpected bytes/length/modes/hardlinks; leaf and intermediate symlinks; post-open directory/file substitution; exact denial classification; actual opt-in child dispatch and FIFO nonblocking behavior. The orchestrator cross-contract test materializes the actual sealed BoundaryCanariesV1, verifies every fixed read/write-open and rechecks the complete pristine tree. This avoids a runner production dependency on workspace code. Synthetic fixtures only; no native sandbox or provider acceptance is inferred.
