# Issue task cold history — 2026-10-12

Complete desktop TypeScript check passed. Final focused frontend run passed 25 tests in three files: github-issue-task.test.tsx, external-history-api.test.ts, ExternalHistory.test.tsx. The initial 18-test run matched two files because the UI filename filter had the wrong capitalization; that output is retained separately. The final run includes the actual UI discovery and exact inspection test.

The existing retained native history worker now supports exact issue-task revisions 1/2 and pages of at most eight authenticated original task records. Indexed public rows locate originals; original protected recipes and lifecycle are rechecked before returning data. Missing rows are not an absence or retry proof. Records never recreate a materializer, provider, or publication owner.

Native regression source extends the actual disposable local Git/materializer fixture with cold exact reads, bounded pages, malformed selectors and missing original private-witness refusal with zero writes. Native compilation and execution are NOT RUN by this specialist and remain central integration gates. Source hashes identify the reviewed/tested candidate separately from installed acceptance.
