//! Authenticated journal reads only. No effect owner or admission constructor.
use super::*;
#[path = "integration_application_runs_types.rs"]
mod wire;
pub(crate) use wire::*;

#[derive(Clone)]
struct RunBinding {
    request: ApplicationReviewRequest,
    history_read_id: Uuid,
    core_instance: Uuid,
    core_generation: u64,
    summary: RunHistorySummary,
}
#[derive(Default)]
pub(super) struct RunCache {
    binding: Option<RunBinding>,
    page: Option<RunStepPage>,
    classification: Option<(RunClassificationSummary, ApplicationRecovery)>,
}
fn same(a: &impl Serialize, b: &impl Serialize) -> Result<bool, String> {
    Ok(serde_json::to_value(a).map_err(|_| FAILED)?
        == serde_json::to_value(b).map_err(|_| FAILED)?)
}
fn clock_ms() -> Result<u64, String> {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| FAILED)?
        .as_millis();
    if time > u128::from(MAX_SAFE) {
        return Err(FAILED.into());
    }
    Ok(time as u64)
}
fn check_read(work: &ReadWork) -> Result<(), String> {
    if work.deadline.remaining().is_zero() || work.deadline.stop.is_cancelled() {
        return Err(FAILED.into());
    }
    Ok(())
}
fn history_ok(
    history: &ApplicationRunHistory,
    receipt: &ApplicationReviewReceipt,
) -> Result<(), String> {
    if history.request != receipt.request
        || receipt.phase != ApplicationReviewPhase::Ready
        || receipt.manifest_digest.as_ref() != Some(&history.manifest_digest)
        || history.operation_id.is_nil()
        || history.claim_count > MAX_STEPS
        || history.observation_count > history.claim_count
        || history.claim_count - history.observation_count > 1
        || history.revision != 1 + history.claim_count + history.observation_count
        || history.can_resume
        || history.production_authorized
        || history.source.revision != history.revision
        || history.source.event_sequence > MAX_SAFE
    {
        return Err(FAILED.into());
    }
    output_bound(history, SMALL)
}
fn actual_history(
    held: &Held,
    request: &ApplicationReviewRequest,
) -> Result<RunHistorySummary, String> {
    let service = held.service.integration_candidates();
    // Even None must refer to an actual authenticated saved review. The journal
    // lookup alone may legitimately return None for an unused command identity.
    let receipt =
        core(service.application_review_receipt(&held.session, request))?.ok_or(FAILED)?;
    receipt_ok(&receipt, request)?;
    let history = core(service.application_run_history(&held.session, request))?;
    if let Some(history) = &history {
        history_ok(history, &receipt)?;
    }
    let after = core(service.application_review_receipt(&held.session, request))?.ok_or(FAILED)?;
    if !same(&receipt, &after)? {
        return Err(FAILED.into());
    }
    Ok(RunHistorySummary {
        receipt,
        history,
        history_read_id: Uuid::nil(),
        completed_at_unix_ms: 0,
        non_atomic: true,
    })
}
impl ReviewBroker {
    fn run_binding(
        &self,
        held: &Held,
        request: &ApplicationReviewRequest,
        id: Uuid,
    ) -> Result<RunBinding, String> {
        let binding = self
            .run_cache
            .lock()
            .map_err(|_| FAILED)?
            .binding
            .clone()
            .ok_or(FAILED)?;
        if binding.request != *request
            || binding.history_read_id != id
            || binding.core_instance != held.session.instance()
            || binding.core_generation != held.session.generation()
        {
            return Err(FAILED.into());
        }
        Ok(binding)
    }
    fn authenticate_run_binding(&self, held: &Held, binding: &RunBinding) -> Result<(), String> {
        // No outer gate: both public read methods acquire their original Store
        // dispatch gate. Include outcome and reservation flags, not only count.
        let current = actual_history(held, &binding.request)?;
        if !same(&current.receipt, &binding.summary.receipt)?
            || !same(&current.history, &binding.summary.history)?
        {
            return Err(FAILED.into());
        }
        Ok(())
    }
    pub(super) fn run_journal_read(
        &self,
        held: &Held,
        work: &ReadWork,
    ) -> Result<ReviewReadResult, String> {
        check_read(work)?;
        let request = &work.request.request;
        if work.kind == ReadKind::RunHistory {
            let mut summary = actual_history(held, request)?;
            check_read(work)?;
            summary.history_read_id = work.request.read_id;
            summary.completed_at_unix_ms = clock_ms()?;
            *self.run_cache.lock().map_err(|_| FAILED)? = RunCache {
                binding: Some(RunBinding {
                    request: request.clone(),
                    history_read_id: work.request.read_id,
                    core_instance: held.session.instance(),
                    core_generation: held.session.generation(),
                    summary: summary.clone(),
                }),
                ..RunCache::default()
            };
            return Ok(ReviewReadResult::RunHistory {
                summary: Box::new(summary),
            });
        }
        let pins = work.run_pins.as_ref().ok_or(FAILED)?;
        let binding = self.run_binding(held, request, pins.history_read_id)?;
        let history = binding.summary.history.as_ref().ok_or(FAILED)?;
        self.authenticate_run_binding(held, &binding)?;
        check_read(work)?;
        let service = held.service.integration_candidates();
        match work.kind {
            ReadKind::RunSteps => {
                let after = pins.after.ok_or(FAILED)?;
                let page = core(service.application_run_steps(
                    &held.session,
                    request,
                    after,
                    &work.deadline.options(),
                ))?;
                check_read(work)?;
                self.authenticate_run_binding(held, &binding)?;
                let end = after.saturating_add(128).min(history.claim_count);
                if after > history.claim_count
                    || page.run_id != request.command_id
                    || page.head_revision != history.revision
                    || page.claimed_steps != history.claim_count
                    || page.after != after
                    || page.can_resume
                    || page.entries.len() as u64 != end - after
                    || page.next_after != (end < history.claim_count).then_some(end)
                {
                    return Err(FAILED.into());
                }
                let mut entries = Vec::with_capacity(page.entries.len());
                for (offset, entry) in page.entries.into_iter().enumerate() {
                    check_read(work)?;
                    if entry.sequence != after + offset as u64 {
                        return Err(FAILED.into());
                    }
                    entries.push(map_step(entry, history)?);
                }
                let page = RunStepPage {
                    request: request.clone(),
                    read_id: work.request.read_id,
                    history_read_id: pins.history_read_id,
                    after,
                    head_revision: history.revision,
                    claimed_steps: history.claim_count,
                    entries,
                    next_after: page.next_after,
                    can_resume: false,
                    application_available: false,
                };
                output_bound(&page, STEP_PAGE_BYTES)?;
                check_read(work)?;
                let summary = RunStepsSummary {
                    history_read_id: pins.history_read_id,
                    head_revision: history.revision,
                    after,
                    claimed_steps: history.claim_count,
                    entry_count: page.entries.len(),
                    next_after: page.next_after,
                    completed_at_unix_ms: clock_ms()?,
                    can_resume: false,
                };
                self.run_cache.lock().map_err(|_| FAILED)?.page = Some(page);
                Ok(ReviewReadResult::RunSteps { summary })
            }
            ReadKind::RunInspect => {
                let inspection = core(service.inspect_application_run(
                    &held.session,
                    request,
                    &held.blobs,
                    &work.deadline.options(),
                ))?;
                check_read(work)?;
                self.authenticate_run_binding(held, &binding)?;
                if !same(&inspection.receipt, &binding.summary.receipt)?
                    || inspection.owner_available
                    || inspection.blobs.len() > 45
                {
                    return Err(FAILED.into());
                }
                Ok(ReviewReadResult::RunInspect {
                    history_read_id: pins.history_read_id,
                    inspection,
                })
            }
            ReadKind::RunClassify => {
                // Across review and journal reads retain only one classification.
                self.clear_classifications()?;
                let data = core(service.classify_application_run(
                    &held.session,
                    request,
                    &held.blobs,
                    &work.deadline.options(),
                ))?;
                check_read(work)?;
                self.authenticate_run_binding(held, &binding)?;
                if data.manifest_digest != history.manifest_digest
                    || data.can_resume
                    || data.proves_effect_execution
                    || Some(data.entries.len()) != binding.summary.receipt.change_count
                    || data.entries.len() > 100_000
                {
                    return Err(FAILED.into());
                }
                let mut counts = RecoveryCounts::default();
                for entry in &data.entries {
                    check_read(work)?;
                    counts.add(entry.kind);
                }
                let summary = RunClassificationSummary {
                    history_read_id: pins.history_read_id,
                    classification: ClassificationSummary {
                        request: request.clone(),
                        read_id: work.request.read_id,
                        manifest_digest: history.manifest_digest.clone(),
                        completed_at_unix_ms: clock_ms()?,
                        total_entries: data.entries.len(),
                        counts,
                        git_unchanged: data.git_unchanged,
                        can_resume: false,
                        proves_effect_execution: false,
                        application_available: false,
                    },
                };
                check_read(work)?;
                self.run_cache.lock().map_err(|_| FAILED)?.classification =
                    Some((summary.clone(), data));
                Ok(ReviewReadResult::RunClassify { summary })
            }
            _ => Err(FAILED.into()),
        }
    }
    fn clear_classifications(&self) -> Result<(), String> {
        if let Some(reader) = self.reader.lock().map_err(|_| FAILED)?.as_mut() {
            reader.classification = None;
        }
        self.run_cache.lock().map_err(|_| FAILED)?.classification = None;
        Ok(())
    }
    pub(super) fn clear_run_classification(&self) -> Result<(), String> {
        self.run_cache.lock().map_err(|_| FAILED)?.classification = None;
        Ok(())
    }
}

#[tauri::command]
pub(crate) async fn read_application_run_history(
    state: State<'_, DesktopState>,
    request: ReviewReadRequest,
) -> Result<ReviewReadView, String> {
    read_command_with_pins(state, request, ReadKind::RunHistory, None, None).await
}
#[tauri::command]
pub(crate) async fn read_application_run_steps(
    state: State<'_, DesktopState>,
    request: RunStepsRequest,
) -> Result<ReviewReadView, String> {
    read_command_with_pins(
        state,
        ReviewReadRequest {
            request: request.request,
            read_id: request.read_id,
        },
        ReadKind::RunSteps,
        None,
        Some(RunPins {
            history_read_id: request.history_read_id,
            after: Some(request.after),
        }),
    )
    .await
}
#[tauri::command]
pub(crate) async fn inspect_application_run(
    state: State<'_, DesktopState>,
    request: RunPinnedRequest,
) -> Result<ReviewReadView, String> {
    read_command_with_pins(
        state,
        ReviewReadRequest {
            request: request.request,
            read_id: request.read_id,
        },
        ReadKind::RunInspect,
        None,
        Some(RunPins {
            history_read_id: request.history_read_id,
            after: None,
        }),
    )
    .await
}
#[tauri::command]
pub(crate) async fn classify_application_run(
    state: State<'_, DesktopState>,
    request: RunPinnedRequest,
) -> Result<ReviewReadView, String> {
    read_command_with_pins(
        state,
        ReviewReadRequest {
            request: request.request,
            read_id: request.read_id,
        },
        ReadKind::RunClassify,
        None,
        Some(RunPins {
            history_read_id: request.history_read_id,
            after: None,
        }),
    )
    .await
}
#[tauri::command]
pub(crate) async fn get_application_run_step_page(
    state: State<'_, DesktopState>,
    request: RunStepsRequest,
) -> Result<RunStepPage, String> {
    super::super::run(state, move |held, parent| {
        let broker = &parent.reviews;
        request_ok(&request.request)?;
        let read = broker
            .read_view(&ReviewReadRequest {
                request: request.request.clone(),
                read_id: request.read_id,
            })?
            .ok_or(FAILED)?;
        if read.kind != ReadKind::RunSteps || read.phase != ReadPhase::Complete || read.in_flight {
            return Err(FAILED.into());
        }
        let binding = broker.run_binding(&held, &request.request, request.history_read_id)?;
        broker.authenticate_run_binding(&held, &binding)?;
        let page = {
            let cache = broker.run_cache.lock().map_err(|_| FAILED)?;
            let page = cache.page.as_ref().ok_or(FAILED)?;
            if page.request != request.request
                || page.read_id != request.read_id
                || page.history_read_id != request.history_read_id
                || page.after != request.after
            {
                return Err(FAILED.into());
            }
            page.clone()
        };
        output_bound(&page, STEP_PAGE_BYTES)?;
        broker.authenticate_run_binding(&held, &binding)?;
        Ok(page)
    })
    .await
}
#[tauri::command]
pub(crate) async fn get_application_run_classification_page(
    state: State<'_, DesktopState>,
    request: RunClassificationPageRequest,
) -> Result<RunClassificationPage, String> {
    super::super::run(state, move |held, parent| {
        let broker = &parent.reviews;
        request_ok(&request.request)?;
        let read = broker
            .read_view(&ReviewReadRequest {
                request: request.request.clone(),
                read_id: request.read_id,
            })?
            .ok_or(FAILED)?;
        if read.kind != ReadKind::RunClassify || read.phase != ReadPhase::Complete || read.in_flight
        {
            return Err(FAILED.into());
        }
        let binding = broker.run_binding(&held, &request.request, request.history_read_id)?;
        broker.authenticate_run_binding(&held, &binding)?;
        let page = {
            let cache = broker.run_cache.lock().map_err(|_| FAILED)?;
            let (summary, data) = cache.classification.as_ref().ok_or(FAILED)?;
            let original = &summary.classification;
            if original.request != request.request
                || original.read_id != request.read_id
                || summary.history_read_id != request.history_read_id
                || original.manifest_digest != request.manifest_digest
            {
                return Err(FAILED.into());
            }
            let range = page_range(request.after, data.entries.len())?;
            RunClassificationPage {
                history_read_id: request.history_read_id,
                page: ClassificationPage {
                    request: request.request,
                    read_id: request.read_id,
                    manifest_digest: request.manifest_digest,
                    after: range.start,
                    total_entries: data.entries.len(),
                    entries: data.entries[range.clone()].iter().map(Into::into).collect(),
                    next_after: (range.end < data.entries.len()).then_some(range.end),
                    can_resume: false,
                    proves_effect_execution: false,
                    application_available: false,
                },
            }
        };
        output_bound(&page, PAGE_BYTES)?;
        broker.authenticate_run_binding(&held, &binding)?;
        Ok(page)
    })
    .await
}

#[cfg(test)]
#[path = "integration_application_runs_tests.rs"]
mod tests;
