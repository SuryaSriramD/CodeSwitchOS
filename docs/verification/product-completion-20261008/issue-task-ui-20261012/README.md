# Local issue task frontend verification — 2026-10-12

The exact source hashes in source-files.json passed the complete desktop TypeScript check and 15 focused tests across github-issue-task.test.tsx and external-broker-api.test.ts. The first test run passed 15 tests; its separate typecheck found an overly broad mock helper type. The final helper correction and stricter native baseline-commit validation passed both checks. Failure output is retained separately.

The UI retains a native task ID before submission, spends submission before awaiting its response, uses status-only bounded observation, and preserves independent Stop during lost replies, source replacement and remount. Recovered metadata alone cannot submit. Native source qualification is still required; this local workflow does not start a provider or publish to GitHub.

Commands used the existing local dependency graph: desktop tsc --project apps/desktop/tsconfig.json --noEmit; vitest run --root apps/desktop --maxWorkers=1 --no-file-parallelism src/github-issue-task.test.tsx src/external-broker-api.test.ts. No dependency changes were made.

Native compile, native regression execution, installed macOS/Keychain journeys, genuine beta/transport qualification, provider execution and GitHub publication are NOT RUN by this specialist. Core/native source checkpoints 1699c082 and 0520eebc are separate from these frontend results.

Peer-review correction: retained discovery now has a separate read lane during pending preparation/submission; a requested Stop reaches exact originals discovered before the delayed preparation reply. Original status promises are retained and deduplicated. Automatic observation schedules at most 40 reads during ten seconds; any already outstanding status read remains retained until it returns, and no follow-up is scheduled after the deadline. Two new regressions pass (12 issue-task tests total), as does the full desktop typecheck. Native qualification remains unchanged.

Retained controls correction: removing the live capability or changing transport keeps attempted original issue tasks visible with their frozen status/Stop ports, including at the parent broker component. New positive operations remain disabled. The exact follow-up source hashes are in retained-controls-source-files.json. Full desktop typecheck and 19 focused tests across issue task and broker controls passed; logs are retained separately. Native tests were not run.
