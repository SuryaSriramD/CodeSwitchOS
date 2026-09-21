# Explicit supervisor requests and confirmation

The production plan panel has a separate supervisor request flow. A User can prepare planning input against the displayed project, selected team, objective and draft revisions. For an approved plan, the User can load authenticated saved review triggers, choose one exact trigger and prepare a review at the returned decision revision. There is no default trigger choice, free-text trigger ID, automatic model call or confirmation on mount.

Preparation and execution eligibility are distinct. The current empty native registration produces an explicit blocked request without creating a native turn. An eligible original owner, if one becomes available through qualification, must supply its input preview, original input byte count, context/frame/review digests, charge exposure and confirmation expiry. A User reviews those facts and explicitly confirms the exact input. Unknown charge exposure has a separate acknowledgment. A redacted preview is labelled and is never hashed as if it were the original input. No dynamic tool availability or workspace-write permission is inferred.

## Original identities and recovery

The renderer retains complete original preparation and confirmation requests by API instance across component remounts and project navigation. Native status supplies the inert core-derived request ID used to correlate turns; the renderer does not recreate its private hash. Read-only status recovery has a separate bounded lane from unresolved prepare or confirmation promises. Valid exact native records retire local waiting epochs; late success, failure and finally handlers cannot regress that state. Missing records never imply settlement or that an action did not happen. Exact retries preserve the original full request and command ID.

Stop uses the original preparation command ID independently of other pending work. Local Stop intent stays sticky, while native acknowledgment is tracked separately. A missing Stop reply permits an explicit idempotent retry. Stop acknowledgment is not process-quiescence proof. Retained/reconciliation requests continue to block new work for their original team; they are not evicted on navigation.

These request and turn registries are retained in the current app session. There is no durable restart discovery or history-to-owner reconstruction. An unmatched turn is displayed read-only until its original request correlation is available. Browser preview rejects all six APIs and never fabricates readiness or records.

## Authenticated trigger discovery

The new core read uses the original Store dispatch gate. It authenticates the current project, the exact immutable selected-plan receipt and event, the latest immutable team-plan receipt, the current supervisor recipient, and the original current core. The existing trigger service authenticates each trigger and prior admission reference. Both current bindings and trigger/decision progress are re-read before returning. A cursor binds the current core instance/generation, selection/team revisions, trigger revision/count, decision revision and exact ordinal. Stale continuations reject instead of silently restarting.

A page contains at most 16 triggers with at most 16 evidence references each, capped at 4 MiB of counted serialized output without a second payload buffer. Discovery creates no decision, admission, process, approval or inferred authority. Historical trigger counts are distinct from unresolved evidence, backlog and accepted decisions. The coverage text states the currently supported evidence producers.

The native wrapper registers one bounded read lane and moves its permit and cloned original application lock into the actual blocking worker. Abandoning the awaiting IPC future cannot release these while the worker is still active. Supervisor Stop remains independent of that read lane.

The current desktop selection and native preparer require the original selected supervisor identity. A later replacement with a different supervisor UUID is not supported by this caller slice; same-ID generation changes use the current authenticated recipient. This limitation is separate from runtime qualification.

## Verification boundaries

Component verification passed on the first attempt: 49 Rust cases (17 new core selection cases, three new native wrapper/lifetime cases and 29 existing plan cases), strict orchestrator/desktop Clippy across all targets and features, and whole-copy formatting. The separate frontend phase passed all 78 exact cases in five focused suites and TypeScript. The native phase retained 451 unchanged inputs; the frontend phase retained 857 unchanged inputs. This is focused component evidence; a full frontend suite, packaged GUI journey and live model execution were not run for this component.

Three exact Rust serialization fixtures are retained separately: `supervisor-dispatch-broker.json` comes from the actual empty-registration broker, `supervisor-dispatch-registry.json` is explicitly a synthetic private-registry fixture without a native owner, and `supervisor-review-selection.json` comes from the actual encrypted selection-read service with its synthetic runtime evidence explicitly labelled. Their original bytes and producer reports are pinned in the component evidence. Controller interleavings are synthetic tests, not live qualification. The final documentation update is recorded separately from the exact tested source snapshots.

Full native supervisor qualification, successful model execution, complete read-tool delivery and safe terminal owner release remain separate obligations. This UI adds no self-approval, worker-write control, application approval or Apply action.
