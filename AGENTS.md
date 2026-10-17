# Repository instructions

`Progress.md` is the only progress record for this project.

- Before starting work, every agent must read `Progress.md`: the overview, agent workflow, latest work-log entries, current baseline and relevant work items. Apply this requirement to delegated agents too.
- Follow the sequential delivery plan in `Progress.md`: one active delivery step, with later feature work queued. Specialists may work in parallel only within that step. Earlier parallel-phase instructions are superseded by the user's 15 October direction.
- Complete and record the active step's acceptance before advancing. A necessary cross-cutting prerequisite must be named and bounded in the active step; it does not open another feature workstream. Preserve already-written later-phase work.
- After each meaningful increment, update the relevant work item and add a dated entry to the work log in `Progress.md`. Include what changed, affected files or commit, checks with actual outcomes, remaining work, blockers and the next action. Log partial or interrupted work before handing off.
- Before reporting completion, make sure the work is recorded in `Progress.md`. A parent agent may record a specialist's work during integration, but must include the specialist's verification and remaining limitations.
- Re-read the latest affected content before editing so concurrent updates are preserved. Do not overwrite another agent's work or change an acceptance gate without evidence.
- Keep implementation, automated verification, live-provider checks and installed acceptance distinct. Do not infer product completion from test-pass percentages or historical feature counts.
- Do not create or maintain another progress tracker, status summary or milestone-plan file. Keep technical designs and immutable verification artifacts in their appropriate locations, and link their outcomes from `Progress.md`.
- Earlier documents imported into `Progress.md` are historical records. Their instructions to update separate tracking files are superseded by this workflow and the user's current request.
