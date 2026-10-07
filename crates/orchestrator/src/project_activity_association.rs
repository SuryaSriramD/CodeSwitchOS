//! Original native run association, not a reconstructed execution capability.
//! A later registry snapshot cannot supply an absent registration receipt.
use super::*;

pub(crate) const EVENT_KIND: &str = "projectRunRegistered";

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct OriginalAssociation {
    pub(crate) run_id: Uuid,
    pub(crate) project_id: Uuid,
    pub(crate) conversation_id: String,
    pub(crate) provider: Provider,
    pub(crate) parent_run_id: Option<Uuid>,
    pub(crate) working_copy: WorkingCopyBinding,
    pub(crate) core_instance: Uuid,
    pub(crate) core_generation: u64,
}

pub(crate) fn stream(run: Uuid) -> String {
    format!("project.run.association.v1.{run}")
}
pub(crate) fn command(run: Uuid) -> String {
    format!("project-run-registration:v1:{run}")
}

pub(super) fn require_unused(store: &Store, run: Uuid) -> Result<()> {
    if run.is_nil()
        || store
            .authenticated_command_projection(RECEIPT_KEY, &command(run))
            .map_err(persist)?
            .is_some()
        || !store
            .replay(&stream(run), 0, 1)
            .map_err(persist)?
            .is_empty()
    {
        return Err(invalid(
            "Original run association is retained or requires recovery.",
        ));
    }
    Ok(())
}

pub(super) fn event(run: &ProjectRun) -> Result<NewEvent> {
    let association = OriginalAssociation {
        run_id: run.run_id,
        project_id: run.project_id,
        conversation_id: run.conversation_id.clone(),
        provider: run.provider,
        parent_run_id: run.parent_run_id,
        working_copy: run.working_copy.clone(),
        core_instance: run.core_instance,
        core_generation: run.core_generation,
    };
    let event = NewEvent::new(
        stream(run.run_id),
        EVENT_KIND,
        serde_json::to_value(association).map_err(persist)?,
    );
    decode_event(&event)?;
    Ok(event)
}

pub(super) fn decode_event(event: &NewEvent) -> Result<OriginalAssociation> {
    let value: OriginalAssociation =
        serde_json::from_value(event.payload.clone()).map_err(persist)?;
    if event.kind != EVENT_KIND
        || event.project_id != stream(value.run_id)
        || value.run_id.is_nil()
        || value.project_id.is_nil()
        || value.core_instance.is_nil()
        || value.core_generation == 0
        || value.working_copy.project_id != value.project_id
        || value.working_copy.working_copy_id.is_empty()
        || value.working_copy.root_generation.is_empty()
        || value.conversation_id.is_empty()
        || value.conversation_id.len() > 160
    {
        return Err(invalid("Invalid original native run association."));
    }
    Ok(value)
}

pub(super) fn registration_command(events: &[NewEvent]) -> Result<Option<String>> {
    let mut registration = None;
    for event in events.iter().filter(|event| event.kind == EVENT_KIND) {
        let association = decode_event(event)?;
        if registration.replace(command(association.run_id)).is_some() {
            return Err(invalid(
                "A native registration must retain one exact original run.",
            ));
        }
    }
    Ok(registration)
}
