# Unsigned release candidate handoff

OPS-05 source increment. The authored fixtures have not run in the specialist
checkout. This closes the missing **archive producer** between the existing
bundle/source attestation and the native schema-2 update reader. It does not
complete release acceptance or OPS-01 installation.

`scripts/release-candidate.mjs` is an explicit release-workspace operation. It
has no subprocess, credential, signing, upload, download, backup, extraction,
application-launch or replacement API. Its imported compatibility reader only
reads passive Mach-O sections. No desktop IPC or startup hook invokes it.

## Inputs and output

The operator supplies a canonical `CodeSwitchOS.app`, a schema-2 evidence file
from the existing release-evidence workflow, the corresponding source checkout,
a fresh output-directory path, and a small release descriptor. The descriptor
contains the original request UUID, generation, issue/expiry milliseconds,
`local_beta` or `stable` channel, increasing release sequence, minimum macOS tuple,
64-character lowercase rollout salt, rollout basis points, and exact public
GitHub asset API locator. It accepts no access token, query, signature or key.

The asset locator is an operator-provided **declaration**, not a network check.
An actual public asset must later be verified to have the same bytes before a
publisher signs the handoff. Generation/sequence freshness, time and rollout
admission are enforced by the native signed-manifest reader, not inferred here.
JavaScript metadata integers are deliberately limited to exact safe integers,
a strict subset of the native unsigned-integer range.

The application and helper must each contain their actual supported thin arm64
Mach-O compatibility section and nonzero build UUID. Both versions and runner
protocol sets must match. Tauri's preserved resource path is
`Contents/Resources/resources/release-compatibility.json`; this exact path must match those
two passive observations. A missing/stale resource is refused; it is not repaired
inside the attested bundle. Schema read/write values and version come from the
application section. Ordinary activation remains explicitly unsupported by the
currently accepted capability stamp. This producer cannot override that flag.

The output is exclusively reserved with mode 0700. Before archive creation, an
exclusive, read-back and fsynced `candidate-intent.json` records the original UUID,
descriptor, passive capabilities and original evidence digests. The directory
then contains:

- `CodeSwitchOS.app.tar.gz`: exact bounded plain USTAR in one gzip member.
- `release-evidence.json`: byte-exact input evidence, including its limitations.
- `manifest-payload.json`: unsigned native schema-2 payload.
- `manifest-signing-input.bin`: the exact v2 domain plus compact ordered payload.
- `candidate.json`: final completion observation with all five file digests.

The final record is written only after archive and input rechecks. Every file is
exclusive and fsynced, followed by directory sync and original directory identity
checks. Errors preserve the reservation and partial files. A second creation at
the same destination always refuses, including after a lost successful reply.
The original UUID is not a global application exclusion lease; a workspace
candidate cannot create one. Read-only `inspect` checks the completed file hashes
or reports an incomplete/unknown reservation. It cannot resume, adopt, sign or
install either state. Local JSON and checksums remain unauthenticated history.

## Archive contract and bounds

The producer calls the existing archive preflight, then independently records
and rechecks the complete sorted tree. It uses its fixed ASCII path policy and
the native extractor's current bounds: at most 10,000 entries, 2 GiB file content,
1 GiB per file, 2 MiB aggregate path bytes, depth 32, and 256-byte USTAR paths with
representable prefix/name fields. It refuses links, case aliases, special files,
privileged modes, long-name extensions and alternate application roots.

Files are opened no-follow, with exact inode/mode/size/change stamps checked
before and after bounded 64 KiB reads. Every file's content, mode and size must
match the original artifact evidence; unlisted/missing files refuse. The whole
tree and held root are checked again after streaming. Regular files are not
adopted from a matching path after an interrupted run. The producer does not
claim the descriptor-relative authority of the native installer/extractor.

Headers preserve supported permission bits but normalize uid/gid/time/owner
names, omit link/PAX/GNU metadata, and end in exactly two zero blocks. Gzip has
no filename/comment/time and a normalized OS byte. Compression uses level 9;
byte determinism is asserted for the recorded Node/zlib versions, not every
possible compressor version. The complete compressed file is hashed again
before final completion observation. Native extraction/signature checks still
run independently when an actual update is admitted.

## Evidence and canonical bytes

Existing snapshot/check shape validation is reused. Recorded source inputs and
referenced evidence are compared twice using bounded reads. Limits are 32 MiB
input JSON, 10,000 source inputs with 8 GiB aggregate recorded source bytes,
1 GiB per source file, 1,024 check records, 4,096 evidence references and 64 MiB
aggregate evidence bytes. This bounds bytes read, not total JSON heap or elapsed
time. The recorded input list is not a fresh Git enumeration; checkout/toolchain
freshness and outcome execution are not rerun. Historical signature records,
even `passed`, cannot become publisher or installed-app verification.

The schema-2 canonical handoff has exactly the native field order and domain
`CodeSwitchOS\0publisher-release-manifest\0v2\0`. Shared fixture
`docs/fixtures/release-candidate-signing-v2.json` is checked by both the Node
producer fixture and the native `candidate_handoff_tests` serializer fixture.
There is no SignedReleaseManifest envelope or accepted trust anchor in output.

## Use and central qualification

Run only against an explicitly selected release-workspace bundle, after actual
source/artifact attestation. Never point this workflow at a user's installed or
retained rollback bundle.

```sh
node scripts/release-candidate.mjs create --app /release/CodeSwitchOS.app --evidence /release/evidence.json --source-root /release/source --output /release/candidate-001 --release /release/descriptor.json
node scripts/release-candidate.mjs inspect --output /release/candidate-001
node --test scripts/release-candidate.test.mjs
```

All eight Node fixtures use disposable synthetic Mach-O/app trees. They do not
claim real code signing or installed acceptance. The native wire fixture selector
is `release_update::candidate_handoff_tests::`; central registration and execution
belong to the lead. No real release bundle, backup or installed application was
read or packaged during this source increment.

## Concrete public-release and desktop-update gates

Production release keys and exact native bundle publisher/team identities are
still unprovisioned. Developer ID signing, notarization/stapling, actual GitHub
asset ownership/digest, trusted publisher generation and clean-machine installed
acceptance remain external release gates. Candidate JSON explicitly retains them.

Desktop has no public `ReleaseUpdateService` entry point. The next concrete
broker needs native measured installed release sequence/channel/build and durable
rollout identity; a renderer-provided `NativeInstallation` is not a producer.
It must retain the original download/preparation/preservation owners, exact
all-writer exclusion and original Store/typed locks/backup capability. The current
external install journal supports only bounded preparation records, and the
global install exclusion has no completed replacement settlement transition.
Exact approval, replacement ownership handoff, interruption reconciliation,
launch-health proof and rollback remain separate implementation gates. Neither
this handoff nor a serialized inert receipt supplies any of those capabilities.
