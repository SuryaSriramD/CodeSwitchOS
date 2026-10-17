//! Original acknowledgment only. Public inventory, current companions and
//! current source ownership are deliberately not claims of this read.
use super::*;

/// Authenticated historical bytes, never a current selection or ownership
/// proof. No constructor, serialization or conversion to a live source exists.
pub struct NativeDesktopSelectionHistory {
    original: CommandEvidence,
}
impl NativeDesktopSelectionHistory {
    pub fn original_catalog(&self) -> &Value {
        &self.original.projection
    }
    pub fn original_result(&self) -> &CommitResult {
        &self.original.result
    }
    pub fn original_events(&self) -> &[EventRecord] {
        &self.original.events
    }
}

fn history(
    c: &Connection,
    key: &[u8; 32],
    original: &OriginalRow,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<NativeDesktopSelectionHistory> {
    if original.key != CATALOG {
        return Err(Error::IdempotencyConflict);
    }
    let result: CommitResult = serde_json::from_str(&original.result_json)?;
    let projection = Projection {
        revision: result.revision,
        value: serde_json::from_str(&original.projection_json)?,
    };
    catalog_shape(&projection, &original.command)?;
    if original.events.len() != 1 {
        return Err(Error::IntegrityFailed);
    }
    let event = &original.events[0].0;
    if event.project_id != "application:projects"
        || event.kind != "localProjectSelected"
        || Some(&event.payload) != projection.value.get("receipt")
    {
        return Err(Error::IntegrityFailed);
    }
    // This checks P, protected Q/anchor, the complete private footprint and
    // original primary/content binding in this transaction. Missing witnesses
    // cannot become legacy data. Public inventory is neither classified nor
    // validated; the separate strict native readers continue to require it.
    original_companion::authenticate_primary(
        c,
        key,
        CATALOG,
        &original.command,
        &projection,
        charge,
    )?;
    charge(0)?;
    Ok(NativeDesktopSelectionHistory {
        original: CommandEvidence {
            projection: projection.value,
            result,
            events: original
                .events
                .iter()
                .map(|(event, _)| event.clone())
                .collect(),
        },
    })
}

impl Store {
    /// Read an exact protected historical acknowledgment without classifying
    /// public inventory or requiring old companion bodies to remain current.
    /// An intact receipt can survive damaged public inventory; that supplies no
    /// ownership, currentness, lifecycle or fresh-publication permission.
    pub fn read_native_desktop_selection_history(
        &self,
        command: &str,
    ) -> Result<Option<NativeDesktopSelectionHistory>> {
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = Budget::new();
        let result = original_bounded(&tx, command, &mut |n| budget.charge(n))?
            .map(|original| history(&tx, &self.key, &original, &mut |n| budget.charge(n)))
            .transpose()?;
        budget.charge(0)?;
        tx.commit()?;
        Ok(result)
    }
}
