# Explicit project learning evaluation

Learning proposals remain immutable staged records. A developer can inspect a saved proposal and prepare a comparison for one concrete task. Preparation captures one saved-file project snapshot and creates two independent repositories. It does not launch a provider.

## User flow

1. Inspect an exact saved proposal and enter a small evaluation task.
2. Prepare the comparison. Review the candidate version/digest, immutable source baseline, frozen context, provider and approved Integration checks.
3. Explicitly choose **Run paired evaluation**. This uses two provider turns through the existing signed-in Codex or Claude Code broker. The installed account chooses the model; the observed model/runtime are retained. Missing or different identities make the comparison inconclusive.
4. Open an arm’s conversation to answer provider approval or input requests. Links are populated from the native broker’s exact conversation receipt. Review both provider outputs, then run the listed checks on fresh copies of their captured outputs. These commands use the same native sandbox/process owner as peer integration checks.
5. If the comparison is complete and candidate checks pass, explicitly promote the exact candidate. A passing result is evidence for this task and snapshot; the application does not label it a general improvement.
6. Roll back to the previous active selection when required. Selection changes affect future provider input admission, not already-running turns.

Original project files, branch and index are not used as evaluation output destinations. Paired outputs and comparison evidence remain inspectable; no evaluation automatically commits, applies project edits or promotes learning.

## Native authority and reproducibility

An authenticated `EvaluationRunGrant` binds the project, working-copy identity, exact staged candidate, objective, provider, arm, run ID and command ID. The renderer cannot send an evaluation flag or arbitrary extra-context payload to the normal chat endpoint. Each arm is durably claimed before writer admission. Retrying an exact admitted arm inspects the existing broker receipt. A claimed arm without a receipt is retained for recovery and cannot relaunch.

Both arms receive the same frozen bounded project evidence and the same task. Only the candidate arm receives proposed instruction content. Evaluation runs disable native session reuse, inherited skill selection, helpers and live peer steering. Their context tools return the frozen snapshot rather than the live project stream. Normal project awareness still records their run status. The delivery manifest is explicitly an evaluation snapshot with an exact digest, not a claim that live project event IDs were delivered.

Candidate instructions include memory text or the exact instruction assets from a staged skill bundle. The proposed skill's script files are not activated or materialized by promotion. Promoted instruction context augments the previously active context that was part of the comparison. If active learning changes before promotion, the comparison must be prepared again against that selection.

Approved checks bind definition hash and authorization generation. Their actual exit codes and bounded output are retained. Checks run in separate registered copies; changes to tracked reviewed files invalidate their result. Provider results use encrypted immutable snapshots and exact project/run/copy membership. Changing the candidate or check approvals invalidates later admission/promotion.

## Initial limits

- Up to 32 retained evaluations per project; each uses two provider copies plus disposable check copies.
- Candidate and combined active instruction context: 24 KiB; bounded frozen context: 48 KiB; task: 16 KiB.
- Frozen project summary includes up to 12 recent runs and eight retained decisions/blockers, with bounded text. It records the source project sequence and explicitly describes its snapshot scope.
- File/tree bounds follow the peer-integration profile: 8 MiB per file, 48 MiB total and 20,000 files.
- At least one approved Integration check is required. The initial check environment supports private HOME/TMPDIR and a fixed tool PATH, without custom environment values or network access.
- No automatic learning proposal generation, automatic promotion or model weight training.

## Component verification

Core tests exercise frozen paired context, exclusion of later peer updates, original-file preservation, missing-model gating, explicit digest-bound promotion/rollback, candidate replacement and interruption without replay. UI tests exercise separate preparation/run/check/promotion actions, two-run scope review, crossed-project replies and late results after project switching.

The native sandbox check test executes an actual bounded subprocess, verifies writes within its disposable copy, preserves original content and observes network socket denial. The complete native journey uses controlled fake CLI subprocesses with real grants and disposable repositories: paired provider execution, observed model/runtime, frozen context/tool isolation, exact retry without relaunch, captured outputs, actual sandboxed checks on both output artifacts, explicit promotion and rollback. It verifies original HEAD, index and README bytes remain unchanged. This passed in `direct_chat::tests::evaluation_admission_tests::paired_native_grants_deliver_frozen_context_capture_model_and_never_replay`.

Recorded checks: core evaluation 3 passed; evaluation UI 4 passed; existing proposal UI 44 passed. Combined C/F/G UI group 9 passed before the additional conversation-navigation regression; the updated G suite passes all four tests. Frontend typecheck passed. Logs: `/tmp/codeswitch-learning-final-core.log`, `/tmp/codeswitch-learning-final-native.log`, `/tmp/codeswitch-learning-navigation-ui.log`, `/tmp/codeswitch-learning-proposals-regression.log`.

Live-account evaluation and installed-app UI acceptance must be recorded separately before claiming those journeys were verified. No paid model call was made by these tests.
