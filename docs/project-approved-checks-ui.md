# Project-approved check catalog UI

The project check catalog appears below Plan review and is scoped to the selected project, independently of whether that project has a team. Plan acceptance-check prose remains declared metadata; it cannot become an executable check definition by being mentioned in a plan or provider response.

## User flow

1. Explicitly refresh the selected project's saved catalog.
2. Create a definition or edit an existing definition using structured fields. A definition describes a program, individual arguments, relative working directory, limits and required environment variable names. It contains no environment values. This slice executes nothing.
3. Save a new draft version. Saving a changed definition withdraws its existing approval.
4. Review the exact saved definition, revision and content hash returned by the core. Approve that exact version explicitly. Unsaved edits are separate from the saved approval review.
5. Disable an approved definition to remove current approval while permitting later explicit reapproval. Revoke a definition version to permanently prevent that version's approval; a new draft version is required afterward.

Approval records authorization for the exact definition. It does not run a check, validate output, establish native execution eligibility or prove that an artifact passed. Actual future check requests and results must independently bind current authorization to their exact candidate inputs.

## Pending outcomes and navigation

A pending mutation retains its original command identity and project label across errors and navigation. Checking its saved receipt is distinct from refreshing the current catalog and does not switch projects. An uncertain request is never automatically retried. A historical receipt is displayed as historical bookkeeping and cannot replace newer catalog state or restore revoked approval.

Current reads and controls are fenced to the selected project and revision. Approval acknowledgment is reset when the reviewed version or project changes. Failed or invalid reads preserve the last verified saved facts with a visible error, while disabling mutations that require a fresh current view. Error text does not expose raw native errors or user command payloads.

The catalog and history retain bounded records. History uses replacement pagination, with one retained page. Browser preview supplies neither native check authority nor simulated approval evidence.

## IPC and bounded validation

All four native commands receive one `request` object; browser implementations reject without fallback:

| API | Native command | Scope |
| --- | --- | --- |
| `getProjectCheckCatalog` | `get_project_check_catalog` | Exact selected project and desktop snapshot revision |
| `changeProjectCheckCatalog` | `change_project_check_catalog` | Original command UUID, selected project/revision, expected catalog revision, and structured operation |
| `getProjectCheckReceipt` | `get_project_check_receipt` | Original project and command UUID; historical lookup may occur off selection |
| `getProjectCheckHistory` | `get_project_check_history` | Registered project, check ID, exclusive definition revision, and page limit |

The component has access only to these metadata APIs. The native broker supplies the User actor; the renderer does not submit an authoritative actor. Receipt source IDs use `project-check:{UserCommandUUID}`. A source revision is the catalog revision at that fact's commit, not its definition revision.

Definitions use a literal program and argument array without shell splitting, environment names without values, a safe relative working directory, a 1000–3600000 ms timeout, and a worker or integration target. Network is fixed to denied. The frontend enforces the agreed UTF-8 limits, 64 arguments, 32 unique environment names, and an 8192-byte serialized definition; native secret screening is independently required. Native values are copied into fixed bounded objects before retention. Command text is rendered as escaped text.

Each catalog contains at most 32 heads with at most 64 immutable versions per check. Approval is present only for approved heads and must match the exact definition revision/hash and authorization generation. A newer approval requires a new source after the previously observed catalog revision; a reused receipt cannot acquire a higher generation by changing its label. Current-state regressions, deletion of a known check, changed immutable definitions, and reapproval of a revoked version are rejected.

History starts at the displayed head revision plus one, then walks backward with one retained page of at most 16 entries. Every expected version must be present, contiguous and ordered, with an exact cursor. New versions cannot grow that traversal. History flags are observed later than the catalog: a newly revoked or no-longer-current pinned head invalidates current catalog controls and pending catalog-read tickets. A later read must respect known revocation and superseded-version facts; even an explicitly refreshed stale catalog cannot revive that head. This memory is bounded to 32 checks with 64 revoked versions and one minimum latest revision per check in the current project scope. Historical flags never enable approval.

The per-API owner retains at most one pending request, one saved receipt and one unresolved retired-request summary. Remounted components subscribe to that owner without resubmitting. A successful historical receipt invalidates the current view for mutation; it cannot replace that view. Explicit retry requires a fresh absent-receipt observation plus the original project selection and catalog revision. Local retirement requires absence and no in-flight request, preserves the unresolved summary, and requires a fresh catalog before any new mutation.

Component tests cover exact approval, structured arguments, edit/disable/revoke behavior, missing-team placement, lost replies, remount completion, original-project receipt recovery, stale scope responses, malformed definitions/receipts, bounded history, browser rejection and zero execution calls. These are synthetic frontend tests; packaged native interaction and actual check execution remain separate verification work.
