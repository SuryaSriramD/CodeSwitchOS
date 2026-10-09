//! Native baseline-only effects. Historical records and the generic artifact codec do not
//! acquire this gate. Each bounded blob call retains the same dispatch guard as its checks.
use super::*;
use crate::project_lifecycle::{active_project_fence, project_lifecycle_key};
use codeswitch_storage::DispatchGuard;

/// An additive saved recipe, authenticated by the original journal command. It is not a
/// capability: every use also requires this live Store/Core and the current lifecycle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Binding {
    generation: u64,
    guards: [ProjectionGuard; 3],
}
impl Binding {
    pub(super) fn capture(
        service: &CaptureArchiveService<'_>,
        project: Uuid,
        project_guard: ProjectionGuard,
        core_guard: ProjectionGuard,
    ) -> Result<Self> {
        let fence = active_project_fence(service.store, project)?;
        Ok(Self {
            generation: fence.generation,
            guards: [project_guard, core_guard, fence.projection_guard],
        })
    }
    pub(super) fn validate(&self, project: Uuid, project_guard: &ProjectionGuard) -> Result<()> {
        if self.guards[0] != *project_guard
            || self.guards[1].key != execution::KEY
            || self.guards[1].expected_revision == 0
            || self.guards[2].key != project_lifecycle_key(project)
            || (self.generation == 0) != (self.guards[2].expected_revision == 0)
        {
            return Err(integrity());
        }
        Ok(())
    }
    pub(super) fn check(&self, service: &CaptureArchiveService<'_>, project: Uuid) -> Result<()> {
        let current = active_project_fence(service.store, project)?;
        if current.generation != self.generation || current.projection_guard != self.guards[2] {
            return Err(Error::Permission(
                "The original capture lifecycle changed".into(),
            ));
        }
        Ok(())
    }
    pub(super) fn original_guards(&self) -> &[ProjectionGuard] {
        &self.guards
    }
    pub(super) fn current_guards(&self, core: ProjectionGuard) -> Vec<ProjectionGuard> {
        vec![self.guards[0].clone(), core, self.guards[2].clone()]
    }
}

impl CaptureArchiveService<'_> {
    pub(super) fn check_live_intent(&self, intent: &CaptureIntent) -> Result<()> {
        self.core_guard(&intent.core)?;
        let (_, project) = self.project(intent.request.expected_project_id)?;
        let binding = intent.lifecycle.as_ref().ok_or_else(journal::interrupted)?;
        binding.validate(intent.request.expected_project_id, &intent.guards[0])?;
        if project != intent.guards[0] {
            return Err(Error::Permission(
                "The original capture project changed".into(),
            ));
        }
        binding.check(self, intent.request.expected_project_id)
    }
}

pub(super) struct PublicationGate<'a> {
    store: &'a Store,
    intent: &'a CaptureIntent,
    stored: &'a StoredCapture,
}
impl<'a> PublicationGate<'a> {
    pub(super) fn new(
        store: &'a Store,
        intent: &'a CaptureIntent,
        stored: &'a StoredCapture,
    ) -> Self {
        Self {
            store,
            intent,
            stored,
        }
    }
    fn enter(&self) -> Result<DispatchGuard<'_>> {
        let dispatch = self.store.dispatch_guard().map_err(persistence)?;
        let service = CaptureArchiveService::new(self.store);
        service.check_live_intent(self.intent)?;
        if self.intent.existing.is_some() {
            let original = service
                .receipt(&self.intent.request, &self.intent.request_digest)?
                .ok_or_else(integrity)?;
            if digest(&original)? != digest(self.stored)? {
                return Err(integrity());
            }
        } else {
            service.authenticate_staged_publication(&dispatch, self.intent, self.stored)?;
        }
        Ok(dispatch)
    }
    pub(super) fn check(&self) -> Result<()> {
        let _dispatch = self.enter()?;
        Ok(())
    }
    pub(super) fn put(&self, blobs: &BlobStore, index: usize, bytes: &[u8]) -> Result<BlobRef> {
        let expected = self
            .stored
            .capture
            .chunks
            .get(index)
            .ok_or_else(integrity)?;
        let actual = BlobRef {
            hash: format!("{:x}", Sha256::digest(bytes)),
            size: bytes.len() as u64,
        };
        if &actual != expected || bytes.len() > CAPTURE_CHUNK_BYTES {
            return Err(integrity());
        }
        let _dispatch = self.enter()?;
        let written = blobs.put(bytes).map_err(persistence)?;
        if written != actual {
            return Err(integrity());
        }
        blobs.get(&written).map_err(persistence)?;
        Ok(written)
    }
    pub(super) fn get(
        &self,
        blobs: &BlobStore,
        index: usize,
        reference: &BlobRef,
    ) -> Result<Vec<u8>> {
        if self.stored.capture.chunks.get(index) != Some(reference) {
            return Err(integrity());
        }
        let _dispatch = self.enter()?;
        blobs.get(reference).map_err(persistence)
    }
    /// Preserve typed missing/corrupt archive classification for original resume cleanup.
    pub(super) fn precheck(
        &self,
        blobs: &BlobStore,
        index: usize,
    ) -> Result<codeswitch_storage::Result<Vec<u8>>> {
        let reference = self
            .stored
            .capture
            .chunks
            .get(index)
            .ok_or_else(integrity)?;
        let _dispatch = self.enter()?;
        Ok(blobs.get(reference))
    }
}
