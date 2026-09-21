//! Bounded discovery of authenticated saved reviews, never execution owners.
use super::*;

/// In-memory continuation bound to one project and core generation. It is not
/// serializable authority. Restart discovery with None after core replacement.
#[derive(Debug, Clone)]
pub struct ApplicationReviewHistoryCursor {
    project_id: Uuid,
    core_instance: Uuid,
    core_generation: u64,
    after: String,
    upper: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ApplicationReviewHistoryIssue {
    MalformedKey,
    /// The key exists but its original request, phase chain, current head or
    /// source evidence could not be authenticated. This is not a diagnosis of
    /// corruption: temporarily unavailable evidence is also unverifiable.
    UnverifiableRecord,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationReviewHistoryEntry {
    pub command_id: Option<Uuid>,
    pub receipt: Option<ApplicationReviewReceipt>,
    pub issue: Option<ApplicationReviewHistoryIssue>,
}

#[derive(Debug, Clone)]
pub struct ApplicationReviewHistoryPage {
    pub project_id: Uuid,
    pub entries: Vec<ApplicationReviewHistoryEntry>,
    pub scanned_keys: usize,
    pub next_cursor: Option<ApplicationReviewHistoryCursor>,
}

impl IntegrationCandidates<'_> {
    /// Discover up to sixteen distinct committed review keys. The scan captures
    /// a fixed lexical high key on its first page; later insertions behind its
    /// cursor require a new scan. Receipts are authenticated at each read, not
    /// frozen across pages. This neither checks physical blobs/current checkout
    /// eligibility nor restores any original owner or application permission.
    pub fn list_application_reviews(
        &self,
        session: &CoreSession,
        project_id: Uuid,
        cursor: Option<&ApplicationReviewHistoryCursor>,
        limit: usize,
        options: &VolumeOperationOptions,
    ) -> Result<ApplicationReviewHistoryPage> {
        if project_id.is_nil() || !(1..=16).contains(&limit) {
            return Err(invalid());
        }
        let budget = Budget::new(options, READ_CEILING)?;
        let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
        budget.check()?;
        registered(self.coordinator, session, project_id)?;
        if cursor.is_some_and(|c| {
            c.project_id != project_id
                || c.core_instance != session.instance()
                || c.core_generation != session.generation()
        }) {
            return Err(invalid());
        }
        let prefix = format!("integration.application.review.v1.{project_id}.");
        let keys = self
            .coordinator
            .store
            .command_projection_keys_page(
                &prefix,
                cursor.map(|c| c.after.as_str()),
                cursor.map(|c| c.upper.as_str()),
                limit,
            )
            .map_err(persist)?;
        let mut entries = Vec::with_capacity(keys.keys.len());
        for key in &keys.keys {
            budget.check()?;
            let command_id = key.strip_prefix(&prefix).and_then(|s| {
                Uuid::parse_str(s)
                    .ok()
                    .filter(|id| !id.is_nil() && id.to_string() == s)
            });
            let Some(command_id) = command_id else {
                entries.push(ApplicationReviewHistoryEntry {
                    command_id: None,
                    receipt: None,
                    issue: Some(ApplicationReviewHistoryIssue::MalformedKey),
                });
                continue;
            };
            // A discovery key or decoded request is never enough to display a
            // receipt. Authenticate the immutable Intent and the complete saved
            // ledger, including later phases and current source evidence.
            let authenticated = authenticate(self.coordinator, project_id, command_id, key);
            budget.check()?;
            entries.push(match authenticated {
                Ok(receipt) => ApplicationReviewHistoryEntry {
                    command_id: Some(command_id),
                    receipt: Some(receipt),
                    issue: None,
                },
                Err(_) => ApplicationReviewHistoryEntry {
                    command_id: Some(command_id),
                    receipt: None,
                    issue: Some(ApplicationReviewHistoryIssue::UnverifiableRecord),
                },
            });
        }
        budget.check()?;
        registered(self.coordinator, session, project_id)?;
        let next_cursor = if keys.has_more {
            Some(ApplicationReviewHistoryCursor {
                project_id,
                core_instance: session.instance(),
                core_generation: session.generation(),
                after: keys.keys.last().cloned().ok_or_else(invalid)?,
                upper: keys.upper_bound.ok_or_else(invalid)?,
            })
        } else {
            None
        };
        Ok(ApplicationReviewHistoryPage {
            project_id,
            scanned_keys: entries.len(),
            entries,
            next_cursor,
        })
    }
}

fn authenticate(
    service: &CoordinatorService,
    project_id: Uuid,
    command_id: Uuid,
    key: &str,
) -> Result<ApplicationReviewReceipt> {
    let intent = service
        .store
        .load_command_evidence(key, &format!("application-review:{command_id}:1"))
        .map_err(persist)?
        .ok_or_else(invalid)?;
    if !bounded_metadata(&intent.projection, RECORD_BYTES)? {
        return Err(invalid());
    }
    let record: ledger::Record = serde_json::from_value(intent.projection).map_err(persist)?;
    if record.revision != 1
        || record.request.project_id != project_id
        || record.request.command_id != command_id
        || ledger::key(&record.request) != key
    {
        return Err(invalid());
    }
    ledger::read(service, &record.request)?
        .ok_or_else(invalid)?
        .receipt(true)
}
