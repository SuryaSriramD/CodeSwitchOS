# Native ordinary archive reads

The native `ordinary_history` service resolves saved-project membership, current core ownership and the active project lifecycle before catalog ranking or blob reads. The complete composite observation stays under the same Store dispatch guard. Caller-provided project IDs are selectors, not access grants; duplicate/foreign scopes fail instead of silently widening the query.

The view separates the authenticated active pointer, its exact original body, a requested original receipt, and the closed-history page. Missing, redacted or corrupt content cannot turn an occupied request into an unused one. A page/body error does not discard an independently authenticated operation identity. These observations do not restore a live process, authorize a submit, or prove writer release. Restored/uncertain operations still require their native recovery paths.

Header/latest/active reads cross-check archive epoch and lifecycle revisions. The latest header revision is checked independently of a frozen closed-turn cursor. History responses have a 16 MiB combined body budget; a smaller page or separate exact request read is required when it is exceeded. Content is never truncated to fit. The active and requested recovery results remain available if history exceeds that budget.

This native API is additive and has no renderer command or migration activation path. It does not remove any lifetime limit or replace the legacy journal by itself. DTO conversion, producer write fences, body-copy coverage, cutover and installed acceptance remain separate requirements. Tests exercise dormant archive refusal, foreign scopes, old core sessions, deletion fences and bounded requests; positive archive/storage integrity fixtures are validated in the storage cohort.
