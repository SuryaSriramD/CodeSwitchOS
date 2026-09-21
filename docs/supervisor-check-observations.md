# Supervisor check-command observations

The existing background inbox owner discovers authenticated integration-check outcomes and routes them to the exact supervisor for explicit review. These are **Observed command outcomes**. Exit zero does not validate a candidate, complete the required check set, prove descendant quiescence, release a writer or authorize Apply.

## Original source and recipient

Discovery reads at most one immutable `integration.check.batch.v1.` command projection key per poll. Keys locate records; the full check ledger authenticates preparation, candidate, approved definitions, launch claim, immutable result and resource companion. The adapter selects the first `Observed` revision that introduced result zero. `Finished` does not produce a second observation. Pending batches have no outcome to route; missing or inconsistent history is a visible issue.

The typed summary has Core authorship, `integrationCheck` detail scope, Observed evidence and `instruction=false`. It retains exact candidate and check pins, required-check count, command action/dispatch/runner/launch identity, outcome, output references, completeness and sampled tree/current-input flags. It labels synthetic runtime provenance explicitly. Validation, reconciliation, descendant-quiescence and execution flags remain false. No output blob, executable arguments or environment values are read into this summary.

Fresh routing authenticates the current plan and requires the candidate's exact team revision, approved revision/hash and assignment generations. A compact immutable plan-command reference binds the historical supervisor identity and conversation. Later reads reauthenticate that original plan event and snapshot, never infer the old recipient from today's plan. Only the supervisor receives this route. Replacement or Stop prevents a fresh route into a different generation; an already committed exact route remains recoverable as historical data.

Check Observed commands have exactly two events: progress and reservation. This adapter has a strict, check-specific source branch. Generic single-event plan/native/dependency validation is unchanged. Context retrieval rederives the normalized bounded summary; it does not present the full raw journal as retrieved detail.

## Independent bounded discovery

The check-key lane keeps an original-core in-memory cursor, fixed high key and pass counter, independently from the existing four-team page. One malformed/unavailable batch advances only its discovery position and is revisited on a later pass. Enumeration uncertainty preserves the original cursor. New keys behind the cursor and pending results are revisited next pass. Restart restarts discovery; immutable route and trigger membership receipts prevent duplicate queue positions or reviews.

The ordinary team page subsequently coalesces newly queued check evidence. It does not gain another team quota or scan a team twice. Native status emits a complete `checkDiscovery` object with `pass`, `scannedKeys` (0 or 1), `completedPass`, `hasMore`, `disposition` and `issue`; this is independent of team sweep counts/completeness. Historical status wire may omit the object and is labeled unavailable coverage, never idle or completed check coverage.

## Triggers and compatibility

Reasons are `checkCommandExitZeroObserved`, `checkCommandFailedObserved`, `checkCommandInterruptedObserved` and `checkCommandUnknownObserved`. Only the reauthenticated typed source can produce them. A pending claim, check request, generic tool result or worker prose cannot.

New scan heads carry the omitted-by-default `checkCoverage: "commandObservationV1"` marker. Historical native-only and dependency-only heads, events, receipt identities and coverage strings keep their original bytes. Exact old acknowledgment lookup precedes upgrades. New reasons require the new marker. Existing dependency backfill alternation, shared scan/evidence bounds, sorted evidence and membership uniqueness are preserved; old check results create new inbox positions through discovery instead of reclassifying old inbox entries.

The workflow is outcome persistence → bounded background discovery → authenticated supervisor route → ordinary coalescing → explicit review selection → independently gated prepare/confirm. No step here launches inference or grants approval.

## Remaining boundaries

Production check runtime qualification remains unavailable. Evidence tests use actual fixed temporary child commands with explicitly synthetic runtime/mount fixtures and encrypted stores. They do not qualify a native runtime. Only the first selected command currently executes; complete sequencing and genuine descendant reconciliation remain separate requirements. Worker artifact-check execution and typed worker questions still lack the required result/request producers. Neither message punctuation nor “blocked” or “checks passed” prose supplies those facts.

## Verification

The scoped component passed 133 distinct Rust/native cases (13 new), 157 frontend cases (27 new), strict all-target/all-feature Clippy for the orchestrator and desktop, whole-copy formatting, and desktop TypeScript. These results are separate source phases: 73 Rust/native passes were carried from the original checkpoint and 60 passed after two test-only corrections; 156 frontend cases passed first, then the one opt-in historical-wire case passed after its missing environment input was pinned. No passing group was repeated.

Original failure receipts remain available: an outdated coverage-text assertion, an invalid second worker reservation in a fixture, and the frontend driver's failure on the explicitly skipped historical-wire case. The corrected fixture uses one worker's two immutable observations, a bounded old scan, and an upgraded scan; it preserves exact old receipt/event bytes. Production/runtime assertions were unchanged. The earlier selected-check timing failure in the prerequisite component remains separately unresolved despite this run's passing case.

The actual four-outcome Rust envelope is 258,453 bytes with SHA-256 `79a469caae012760cf2417d8e8a6f61b6db33e45576675fbfdc55a51d958410a`. It was copied byte-for-byte only after the Rust/native phase ended. That phase retained 919 identical source inputs per attempt (with the one disclosed test-file correction between attempts); the frontend phase added only this fixture for 920 frozen inputs. The unchanged historical native-owner wire is separately pinned as an external input.

The [component report](verification/supervisor-check-observations-component-20260917.json) preserves exact names, original logs/handles, full source manifests, both test-only corrections, the missing-input continuation, and this documentation-only update. No assembled bundle, GUI, provider, model, Keychain or APFS qualification was run for this component.
