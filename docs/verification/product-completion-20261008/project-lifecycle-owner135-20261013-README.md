# Retained project lifecycle inspection owner

Base: `659276952d596a5191c4f250e305ff7412a567ee`.
Dependency: Storage's closed lifecycle lower patch SHA256 `d02cf8bb9e00a72ab1a63286fb037398fa812c1b5af199a2660bc0059b8fb2ab`.
Patch SHA256: `98f4a3c36ab39a985eccaaa3add1b3478fe1952726b3067be4b56464af1a4ec6`.

The CoordinatorService owner retains the exact lower Store/source owner, project and Core identity/revision, one original 120-second deadline and negative Stop control. Prepare/advance/finish have explicit held-dispatch forms; acquiring wrappers never invoke another acquiring wrapper. One bounded lower page is advanced per call. Source/Stop/deadline errors stay interrupted. Only the exact completed owner can finish once, yielding read-only typed lifecycle metadata after pre/post Core and actual lower Store validation.

No central lifecycle reader switch, caller/IPC integration, lifecycle initializer, schema change, effect, deletion permission, project-existence proof or runtime qualification is included. The `warm-entrypoints` document and lexical call inventory identify dependencies required before changing the central reader. Existing supported-store/full-source closure restrictions remain unchanged; older binaries receive no new compatibility guarantee from this owner.

Six real Store/Core source-test groups cover complete absence and one-page counters, held-guard/no-recursion and foreign guard, same-database foreign Store refusal, changed Core, sticky Stop/deadline, and refusal to publish a later lifecycle state through an old completed owner. Every group asserts zero inspection writes. No provider process, fake qualification or test proof constructor is used.

Validation performed: rustfmt `--check` over all three source files; standard `git apply --check` against exact scratch base. Source peer reviews: Storage and Connections cleared the production owner and six fixture groups. No Cargo/native tests were run by this agent. Actual selector for central validation: `project_lifecycle::current::tests::` (six declared tests).

Apply only the patch to source after the lower dependency. The documents and source manifest retain exact before/after hashes. Parent owns shared-file composition and actual native qualification.
