//! Read-only originals. Discovery bounds are not completeness or currentness.
use super::*;
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectionHistoryRequest {
    pub after_revision: Option<u64>,
    pub through_revision: Option<u64>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionHistoryEntry {
    pub original: String,
    pub registry: ConnectionRegistry,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionHistoryPage {
    pub historical: bool,
    pub entries: Vec<ConnectionHistoryEntry>,
    pub through_revision: Option<u64>,
    pub next_revision: Option<u64>,
    pub omissions: Vec<String>,
}
impl CoordinatorService {
    pub fn connection_history(
        &self,
        request: ConnectionHistoryRequest,
    ) -> Result<ConnectionHistoryPage> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        let budget = self
            .store
            .evidence_read_budget(&gate)
            .map_err(persistence)?;
        let page = self
            .store
            .command_ids_page(KEY, request.after_revision, request.through_revision, 8)
            .map_err(persistence)?;
        let next_revision = if page.has_more {
            page.entries.last().map(|entry| entry.revision)
        } else {
            None
        };
        let mut entries = vec![];
        let mut omissions = vec!["Historical originals do not prove current account status or a complete history. Missing or redacted public locators may omit records.".into()];
        for entry in page.entries {
            budget.check().map_err(persistence)?;
            match self.connection_history_original(&gate, &entry.command_id, entry.revision) {
                Ok(registry) => entries.push(ConnectionHistoryEntry {
                    original: entry.command_id,
                    registry,
                }),
                Err(_) => omissions.push(format!(
                    "Revision {} could not be authenticated; its content is omitted.",
                    entry.revision
                )),
            }
        }
        budget.check().map_err(persistence)?;
        Ok(ConnectionHistoryPage {
            historical: true,
            entries,
            through_revision: page.through_revision,
            next_revision,
            omissions,
        })
    }
    fn connection_history_original(
        &self,
        gate: &codeswitch_storage::DispatchGuard<'_>,
        original: &str,
        revision: u64,
    ) -> Result<ConnectionRegistry> {
        if let Some(id) = original.strip_prefix("native-provider-connections-bootstrap:v1:") {
            let parsed = Uuid::parse_str(id).map_err(persistence)?;
            if parsed.to_string() != id {
                return Err(Error::Persistence(
                    "Historical provider original is noncanonical".into(),
                ));
            }
            let id = parsed;
            let receipt = self
                .store
                .read_native_namespace_initialization_with_dispatch(
                    gate,
                    codeswitch_storage::NativeNamespaceSelection::ProviderConnections,
                    id,
                )
                .map_err(persistence)?
                .ok_or_else(|| {
                    Error::Persistence("Original provider initialization is unavailable".into())
                })?;
            if receipt.projection.revision != revision {
                return Err(Error::Persistence(
                    "Historical provider revision changed".into(),
                ));
            }
            return decode_registry(receipt.projection);
        }
        let command = original;
        let original = self
            .store
            .load_command_evidence(KEY, command)
            .map_err(persistence)?
            .ok_or_else(|| {
                Error::Persistence("Original provider connection is unavailable".into())
            })?;
        if revision == 0
            || original.result.revision != revision
            || original.events.len() != 1
            || original.events[0].project_id != EVENTS_SCOPE
            || !matches!(
                original.events[0].kind.as_str(),
                "providerConnectionBound" | "providerConnectionDisconnected"
            )
        {
            return Err(Error::Persistence(
                "Historical provider recipe is invalid".into(),
            ));
        }
        let receipt: Receipt =
            serde_json::from_value(original.projection.clone()).map_err(persistence)?;
        if receipt.registry.revision != revision
            || receipt.digest.len() != 64
            || !receipt
                .digest
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err(Error::Persistence(
                "Historical provider body is invalid".into(),
            ));
        }
        let events: Vec<_> = original
            .events
            .iter()
            .map(|event| NewEvent {
                project_id: event.project_id.clone(),
                kind: event.kind.clone(),
                payload: event.payload.clone(),
            })
            .collect();
        if let Err(error) = self.store.observe_inventoried_commit_with_dispatch(
            gate,
            KEY,
            revision - 1,
            command,
            &original.projection,
            &events,
            &[],
            &connection_inventory(),
        ) {
            self.store
                .observe_guarded_commit_with_dispatch(
                    gate,
                    KEY,
                    revision - 1,
                    command,
                    &original.projection,
                    &events,
                    &[],
                )
                .map_err(|_| persistence(error))?;
        }
        Ok(receipt.registry)
    }
}
