# Staged learning proposals

The core can retain explicit User-submitted project-memory additions and complete skill-create/patch proposals as immutable, unevaluated candidates. A candidate is identified by its project, proposal series, version and content digest. Saving it does not evaluate it, approve it, enable a skill, update active memory or start inference.

This is the first local persistence boundary of milestone 10. The PRD's restricted reflection, genuine provider authorship, isolated evaluation, exact User approval, active retrieval, rejection/expiry and rollback workflows remain required. A future evaluator and approval record must bind the saved candidate's exact digest and complete bytes; they cannot replace its original content.

## API and source provenance

`CoordinatorService::learning()` exposes `prepare_user`, `stage_user`, `receipt`, `inspect`, `list` and `history`. The initial author is derived from this trusted Rust User boundary and its original core instance/generation. No caller can claim to be a supervisor/provider author. There is no desktop IPC in this component.

Preparation validates the original selected project, proposed metadata, exact previous candidate and bounded source evidence. It returns an opaque, non-deserializable `PreparedLearningProposal`. The caller retains that original object and exact `StageLearningRequest` across an uncertain commit. The original request ID identifies ACK recovery; a different command, preview, payload, scope or candidate digest cannot replace it. After restart or project navigation, an exact saved receipt can still be recovered for the original registered project, but historical records cannot restore a preparation or admit a fresh stage.

Evidence supports exact imported-history sections and exact imported Skills versions. History references authenticate the original import receipt, section event, section hash and raw blob. They remain **imported read-only evidence**: an imported provider label is not authenticated provider authorship, and an imported test claim is not a Passed result. Skill evidence and patch baselines authenticate the original complete bundle and import receipt. Staging rechecks the retained source head and original source before committing. An intervening unrelated import also requires a fresh preparation.

## Candidate identity and Skills

The candidate's canonical metadata includes the complete proposed content, rationale, declared confidence/risk, source identities, authorship, exact previous candidate, optional original skill baseline, and proposed complete bundle reference. Its digest uses a versioned domain separator. Exact candidate metadata and optional bundle bytes are encrypted content-addressed blobs. A version is immutable; a revision creates a new candidate with an exact link to the previous version.

Skill proposals reuse the existing Skills decoder and its complete-bundle identity. They preserve instruction, script, reference, asset and provider metadata bytes and permission modes. Procedure metadata records proposed applicability, preconditions, inputs, outputs, steps, verification, failure handling and rollback guidance; none is executed or accepted as test evidence. Staged bundles are stored separately from the Skills registry, so existing scope approval cannot enable a staged proposal.

The full existing Skills bounds remain: 24 MiB portable/canonical data, 1,024 files, 8 MiB per file and 16 MiB decoded aggregate. Proposal metadata has a separate 256 KiB serialization limit; memory text is at most 16 KiB, title 256 bytes, rationale/applicability 4 KiB, and each required procedure list has 1–32 strings of at most 2 KiB. Evidence has 1–16 distinct references. History source limits are reused from its existing codec. Bounds are checked before serialization, allocation of encoded output and blob publication. Raw text and complete Skills payloads use the existing known-pattern credential screen. This is not complete secret or prompt-injection detection; all proposed content remains untrusted data.

## Durable writes and historical reads

The per-proposal head, immutable per-version companion, command, event and project ownership mappings commit atomically. Every record explicitly retains candidate and original evidence/baseline BlobRefs, including exact sizes. Old versions retain their own references; supersession never drops history or invokes cleanup. A failed commit can leave unreachable encrypted blobs and conveys no deletion authority. There is no finite mutation-count lifetime cap; each read has a bounded page and revisions use the existing safe integer domain.

Source metadata checks use short existing Store gates. Blob reads, hashing and puts occur outside that gate. The writer rechecks original source/current project/core bindings before the atomic commit. No public service method is called recursively while holding a gate.

`list` discovers at most 16 proposal heads per page from immutable command keys, with a cursor bound to the original core/project and fixed high key. Malformed or unauthenticated entries stay visible as issues. It is a non-atomic historical scan, not execution eligibility. `history` returns at most 16 immutable versions in reverse order and fails explicitly on an unavailable version rather than silently skipping it.

`inspect` reports candidate metadata bytes, proposed bundle bytes and each original evidence source independently. Intact candidate bytes remain intact even when an original evidence blob or receipt becomes unavailable. A missing or corrupted candidate metadata blob is not reconstructed from a receipt; evidence details then remain unavailable as well. A receipt proves saved history only. No availability result evaluates truth, compatibility, authority or readiness.

## Learning disabled and remaining gates

There is no provider adapter, inference callback, scheduler, process launch, evaluation or promotion constructor in this service. Background reflection remains disabled/unavailable; all implemented operations are local data operations. The tests check that staging leaves execution state, active Skills scope choices and imported context selections unchanged. This does not qualify a future live provider or prove a restricted reviewer exists.

The next connected producer must authenticate actual reviewer output under the restricted read-only capability profile and per-attempt inference/charge admission. Isolated evaluation must bind exact candidate/baseline/fixture/target runtime identities. Only then can a separate exact User approval move a reversible active pointer and permit later bounded context consumption. Cross-agent agreement alone must never satisfy these gates.

## Verification state

105 distinct local fixture tests passed: 35 learning-proposal cases, 40 existing Skills cases and 30 imported-history cases. Strict orchestrator Clippy (all targets/features) and whole-copy formatting passed. The component report preserves the initial compile failure, duplicate-history fixture setup failure, private enum-size lint failure and the exact source phase for every result. The final internal Box representation was compiled by strict checks; unchanged functional results are carried explicitly. No provider, GUI, credential, native runtime, user checkout or external service was used. Restricted evaluation and exact approval remain unimplemented.
