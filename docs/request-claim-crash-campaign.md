# Authenticated request-claim crash campaign

This opt-in unit-test campaign kills the original synthetic writer with SIGKILL at each of the six real transaction observer boundaries and after an explicitly received acknowledgment. The fixed child uses the existing test-only dormant genesis and raw claim entry. It does not add a production entry point or activate an archive.

The parent records the seed and complete boundary schedule, prepares one to four prior originals, and preserves each synthetic database, original input, child stderr, independently fsynced acknowledgment journal and per-trial result. The default is 256 trials; the explicit bounded range is 7–1,024. No trial is retried after an uncertain result. Both the parent campaign and its private child entry are ignored in routine suites, with their reasons visible.

After actual child death and reap, recovery authenticates either the occupied original or the unchanged unused root. A committed original must return only its historical receipt. A rolled-back transaction may create its first claim, then two cold reopens must retain exactly one original event and receipt and return only historical claims. Prior acknowledged originals must remain recoverable. The parent never starts inference.

Run the explicit parent only, using the normal native wrapper and serial test execution:

```sh
CODESWITCH_REQUEST_CLAIM_CRASH_SEED=20261009 CODESWITCH_REQUEST_CLAIM_CRASH_TRIALS=256 node scripts/native.mjs cargo test -p codeswitch-storage --lib request_claims::tests::campaign::seeded_request_claim_crash_campaign --offline --locked -- --ignored --exact --nocapture --test-threads=1
```

The printed temporary evidence directory is newly created and contains only this campaign's fixtures. Preserve failed runs and summarize per-boundary coverage separately from other domains. A command exit and source-bound result must be recorded before claiming any pass. No campaign has been qualified merely by authoring this source.

This contributes only request-index transaction and lost-acknowledgment evidence to QA-02. It does not establish machine-power-loss resilience, production activation, provider inference, content deletion, handoff, remote publication, automatic review or the complete cross-domain 1,000-point release gate.
