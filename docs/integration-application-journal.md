# Retained application journal

This Rust component connects the existing `RetainedCandidateApplication` callbacks to encrypted Store transactions and the shared application writer reservation. Its private effect caller is exercised only by authenticated temporary-checkout fixtures. There is **no production Apply constructor**: complete required-check evidence, genuine descendant reconciliation and exact user consent still lack an admission producer. A saved review, a `Ready` receipt, matching content, or a check's exit code cannot supply that authority.

## Original owner and saved data

A new private input wrapper calls the actual saved-review service and owns its authenticated baseline and candidate. Preparation borrows that wrapper and continuously retains the resulting original `PreparedApplicationReview`, including its live filesystem sample. It does not accept an existing prepared/saved object or reconstruct an owner from history. Every `Existing` branch is data-only.

The one original cancellation token and absolute preparation budget begin before immutable candidate decode. The current ceiling remains 300 seconds across preparation, publication, reservation and fixture effects. No retry creates another timer, sample or effect token. This is a prerequisite limit, not a claim that every maximum-shape application completes within it. A future admitted Apply policy must choose its budget before preparation.

The existing review publisher screens logical metadata before chunking; records every direct expected reference and project inventory before putting blobs; persists the complete encoded manifest and caller-accessible xattrs; and reuses authenticated capture chunks for before-content. This adapter binds the exact Ready receipt, original operation, manifest digest and root identity before reserving the writer. A fresh reservation reauthenticates all source blobs and planned streams under the original budget. Exact already-committed acknowledgment precedes these physical-presence, Stop and current-input checks.

Current candidate bounds remain 32 MiB per file, 256 MiB per tree, 50,000 entries per side, 100,000 union changes, 16 MiB of paths and 64 MiB aggregate xattrs. The existing paged codec and its bounds are unchanged. There is no new snapshot, storage or chunk limit.

## Atomic claims and actual observations

The compact head `application.journal.v1.<run>` has revision `1 + claims + observations`; it contains no growing step array. An immutable origin binds the original request, Ready source, manifest/operation and physical scope. Each claim and observation has its own deterministic sequence key and original command/event, bounded to 64 KiB including JSON expansion. A single 4,096-byte path, fixed file fingerprints/identities, xattr summaries and bounded failure labels fit that limit; raw xattr images are never copied into step records. The inherited maximum is 13,000,000 steps and 64 retained runs. These are current prerequisite bounds, not lifetime product acceptance claims.

Each new claim reauthenticates the original core, current exact candidate/plan/dependency inputs, prior journal head and reservation. The current execution-key guard is omitted only after explicitly comparing its exact revision with the shared update's same-gate CAS; all other guards remain. Head, immutable step, shared writer update, events and ownership inventory commit together.

- **StageFile:** persist and authenticate the claim under the Store dispatch gate, then release that gate before the primitive's bounded create/write/hash/sync. Stop remains independently atomic. Revocation can race already admitted staging; the next namespace operation needs fresh admission.
- **Namespace effect:** after a fresh claim/current-state check, retain the same dispatch gate across the primitive's bounded namespace checks and one syscall. Release it before post-effect observation. This does not claim atomicity against unrelated editors.
- **Actual observation:** persist only the original primitive's returned entry/syscall/callback/verification facts. A callback failure after token entry becomes uncertain history. Entered tokens cannot be replayed.

The original immutable companion remains retained across uncommitted claim, reservation and Stop failures. An exact historical ACK is checked before current authority. Only an **uncommitted observation** may rebuild its resource companion after a definitive absent ACK: under the same gate it reauthenticates the unchanged original journal/claim and original core, keeps byte-identical actual observation/head/step identities, and carries current Stop/unknown state forward. A read error does not permit this. This observation-only CAS refresh never resamples, replays a token, restores input eligibility or releases a writer. Core replacement refuses an uncommitted old-core observation; a previously committed exact ACK remains historical.

A separate immutable outcome records an actually observed primitive completion, Stop or reconciliation requirement without changing the counter formula. `primitiveComplete` means only that this original primitive finished its bounded sequence. It is not check success, consent, descendant quiescence or a production application approval. Missing outcome stays explicit. No outcome or equality of counters releases or evicts the writer.

## Stop and uncertainty

Original Stop latches cancellation before Store work. Private `fence_one` uses the existing global Stop journal domain and first-fence evidence while leaving unrelated runs alone; `fence_all` retains its prior behavior. An uncommitted Stop retains its UUID and full companion across retry. Lost committed Stop ACK recovers without creating another command. A stale original CAS may remain unresolved; it cannot clear the token or release the writer.

This bookkeeping is separate from future desktop Apply owner registration and complete Stop-all delivery. Restart marks shared application resources unknown and retains their writer exclusion. No process exit or data-only reader supplies reconciliation.

## Read-only production methods

`IntegrationCandidates` exposes:

- `application_run_history`: authenticates original source, latest head and shared reservation and returns counters/outcome with `canResume=false` and `productionAuthorized=false`.
- `application_run_steps`: at most 128 exact sequence slots per page. Missing/tampered older claim or observation records produce explicit issues; an untrustworthy current head fails. Pagination is data-only and does not restore a token. Each page has a 30-second ceiling; bounded SQL authentication holds the dispatch gate during the page.
- `inspect_application_run`: authenticates the run's exact Ready review and reports verified or missing retained blobs, without repairs, puts or owner restoration. The nested review inspection receives only the original remaining read budget and token.
- `classify_application_run`: authenticates immutable review data and streams the exact original claim/observation chain before comparing the original checkout under one bounded read budget. A new file beneath original parents can be `staged` or `after` when its current identity and complete metadata match the actual recorded staging/add observations. Matching candidate bytes on a replacement inode are `diverged`. Unacknowledged effects remain `unknown`; missing or corrupt evidence that the saved head claims exists rejects the read. Paths beneath newly created parents remain `unknown` because mkdir plus an opened directory does not prove creation identity. `canResume=false` and `provesEffectExecution=false` remain unchanged.

The reader retains a single journal head, validates the complete sequence and rolling digest with bounded per-step memory, and rechecks that same origin and head after filesystem sampling. Concurrent application progress rejects the mixed observation. It does not publish new journal records, replay effects, remove retained files or release the writer. The manifest-only saved-review reader keeps its earlier conservative behavior.

Current eligibility is required for fresh effects; historical source authentication is independent of current plan selection. Classification is a new observation, not proof of past effect execution or permission to restore files.

## Inventory and compatibility

Journal origin/head/step/outcome projections, their commands and per-run journal events belong to the authenticated originating project and retain every actual direct review BlobRef. The original checkout is an excluded opaque `OriginalRepository` resource. Retained/displaced names are not deletion-owned paths.

The shared execution projection and global reservation, fence, authority and companion-seal events are application-owned. `fence_one` uses that application-owned Stop domain. Inventoried companions include the complete inventory in a separately versioned seal and commit it atomically. When inventory is absent, the exact previous seal tuple and bytes remain unchanged; legacy ACK behavior is preserved. This component adds no erasure or inferred legacy ownership.

## Verification scope

New encrypted fixtures exercise genuine capture/artifact/candidate provenance, original sample publication and real add/exchange/displace/parent effects in temporary repositories. They cover source-blob loss before fresh reservation, pre-commit and lost ACKs, same-core Stop versus restart observations, gate ordering, plan/destination drift, data-only recovery, immutable-step corruption and project/global inventory. Existing saved-review and reservation regressions cover their unchanged contracts. Metadata shape checks are not large filesystem effect runs. Exact results and source phases are recorded in the component handoff after verification; source authoring alone is not a passing-test claim.
