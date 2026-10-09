# Same-call guarded original proof reads

The guarded original reader used to load the same original command (P) and protected receipt (Q) through several nested helpers during one read. This source refactor decodes and authenticates the exact Q once, then passes the already-read P and Q by reference to the existing recipe validator. These private values do not escape the call. Every later invocation and tree traversal authenticates and charges its own reads again.

The duplicate-command reader retains its separate legacy-membership fallback. Guarded witnesses still require an actual protected Q and do not adopt a legacy member. The common validator still checks the exact anchor, request fingerprint, original bytes and schema-one events, complete private projection-write footprint, saved guard and inventory recipe, and any original execution snapshot. It does not compare historical source to the current execution state or grant current execution authority.

All existing charge calls, per-row bounds and final charge/check are retained. The archive replay page reader, protected-survivor union, deterministic intermediate page set and final census checks are unchanged. Neither the 32 MiB aggregate limit nor the five-second deadline changes. No cross-read, cross-snapshot or Store cache is introduced.

Seven authored encrypted-Store test groups cover valid historical reads after later heads and guards, repeated full charges, final-check refusal, missing or changed P/Q/anchor/footprint/event schema, differing request recipes, private execution-source loss, and genuine pre-v9 membership without Q. Test corruption uses only a separate disposable keyed connection, with production foreign keys still enabled. The existing archive page reread and orphan-survivor tests remain required integration coverage.

This is source-only reduction of known duplicate proof work. It is not a measured performance result or a demonstrated repair of the frozen mutation census failure. Those diagnostics and native qualification remain pending.
