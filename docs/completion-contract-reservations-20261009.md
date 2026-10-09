# Central completion contract reservations — 9 October 2026

These are source-integration reservations, not activated-store, execution or release authority. Schema 9 remains the current integrated source schema; no additional schema number is allocated here. Older receipt/format bytes remain unchanged.

| Contract | Reserved identity | Integration boundary |
| --- | --- | --- |
| History import expected references | `project.history.blob-intent.v1.<project UUID>.<original request UUID>` | Integrated; original inventoried intent precedes blob writes. |
| Skill import expected reference | `project.skills.blob-intent.v1.<project UUID>.<original request UUID>` | Reviewed source pending integration and tests. |
| Durable Skill export | `project.skills.export.v1.<project UUID>.<original save request UUID>` | Original intent before chooser/create; exact original status, no saved-path replay; source work reserved. |
| Ordinary append expected references | `ordinary.archive.v1.blob-intent.<project UUID>.<original request UUID>` | Approved source work; exact successful append joins required for accounting, unmatched intents remain protected blockers. |
| Existing ordinary mutation expected references | `ordinary.archive.v1.mutation-blob-intent.<project UUID>.<publication UUID>` | Approved source work for actual content updates and existing SourceSettlement/ParallelProposal updates; exact completed update/input/binding/children join only, incomplete originals stay protected. First-domain format4 remains separately gated. |
| Selected checkpoint observation | `codeswitchos.continuation-checkpoint.evidence.v1` | Separate read-only envelope, no execution permission; native and UI qualification pending. |
| Selected non-event project export | `codeswitchos.project-evidence.v4` and matching `.tar.v4` | Preserve v1–3. Separate typed source identities and selected-source cursor/digest/count from event watermark. |

The v4 export increment supports at most 16 explicitly selected checkpoints and 1 MiB of aggregate normalized checkpoint bytes per preview. Immutable encrypted selection pages are project-owned companions in the original preview transaction, with exact original recovery before fresh source reads. It requires no new schema or blob publication. Save authenticates those same original pages under current lifecycle/access checks; the original native destination and existing save recovery remain required. Included and omitted selections must be explicit. It must not claim a complete project checkpoint census from a discovery page. Active learned memory remains omitted until its exact typed original provenance exists; already supported staged MemoryAdd export remains unchanged.

Unfinished legacy baseline captures without original lifecycle evidence remain protected recovery records. Their current authenticated Core/project/lifecycle may authorize a separate negative interruption history write, never attachment of a new lifecycle or a fresh publication. Completed exact acknowledgments remain recoverable without source or content access. This is an explicit compatibility restriction, not full legacy publication parity.
