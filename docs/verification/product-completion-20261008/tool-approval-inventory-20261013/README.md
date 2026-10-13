# Native tool approval ownership and original provenance

Prepared against root `d32d142e13c89af9b81c370fa968b667c8dca41b`. Apply `changes.patch` to the integration checkout after its active native batch has completed; the artifact commit itself changes no production source. `source-files.json` records exact before/after hashes.

## Implemented

- The three existing tool-approval publishers use inventoried commits. The multi-project policy primary and command are application-owned, while the qualification event belongs to its exact project. Each request/decision/response/recovery primary, command, and event belongs to its authenticated attempt project. These inline records claim no physical blobs or unrelated resources.
- Fixed storage readers authenticate original policy/request recipes through the original command, protected continuity receipt, and private write footprint. The observed current row must equal its exact original before a fresh transition can derive project ownership. Forged project bytes cannot seed a new inventory entry.
- Legacy/new distinction uses the original recipe fingerprint, not inventory presence alone. Policy recipes reconstruct the event-selected ceiling and its original three workspace guards (or the original empty guard list); request recipes have no guards. A new inventoried fingerprint cannot match the old unowned recipe after inventory removal. A genuine legacy original remains historical evidence and is never retroactively inventoried.
- Original command recovery runs before a fresh inventoried publication. Request recovery remains a negative operation and never reconstructs a live callback or submission claim.

## Validation

- Storage source review: closed readers, original recipe/fingerprint, ownership, bounds, corruption and historical guard fixtures reviewed by the storage specialist.
- Upper service and integration fixture source review: reviewed clear by the learning/native specialist; original-first recovery, exact app/project scope and forged-head refusal preserved.
- Rustfmt check: passed on all five source files.
- Read-only `git apply --check --whitespace=error`: passed against the integration checkout during preparation.
- Native compilation, strict Clippy and tests: not run by this specialist. Root owns the serial native workspace checks.

Suggested native selectors: storage `tool_approval::tests` (four actual encrypted original tests); orchestrator integration `tool_approvals` (existing tool policy/approval journeys plus exact original ownership, legacy serialization/no-retrofit and forged-project zero-write coverage). Existing live-provider/installed qualification gates are unchanged.

## Scope

The fixed readers establish historical provenance, not protected latestness or namespace absence. Complete public head/locator removal or rollback with protected successors remaining is an existing separate scope; this patch does not claim to solve it. They do not reconstruct runtime qualification, create a callback, grant a tool decision, retry an uncertain response, or authorize cleanup. Existing native admission, policy, Core, workspace and live callback checks remain required. This patch makes no external calls and changes no dependency, schema or qualification issuer.
