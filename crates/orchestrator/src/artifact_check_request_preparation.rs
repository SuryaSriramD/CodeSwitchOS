//! A retained Rust-only user request inspection. One bounded source page per
//! advance, no renderer token, hidden scan, saved completion or effect callback.
use super::*;
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactCheckRequestProgress {
    pub complete: bool,
    pub interrupted: bool,
    pub original_records: u64,
    pub physical_rows: u64,
}
enum Source {
    Historical,
    First(NativeNamespaceCensus),
    Current(NativeNamespaceCurrent),
}
pub struct PreparedArtifactCheckRequest<'a> {
    coordinator: &'a CoordinatorService,
    session: CoreSession,
    request: ArtifactCheckRequest,
    core_revision: u64,
    lifecycle: Option<crate::project_lifecycle::ActiveProjectFence>,
    source: Source,
    stop: Arc<AtomicBool>,
    deadline: Instant,
    interrupted: bool,
    consumed: bool,
}
impl<'service> ArtifactCheckRequests<'service> {
    pub fn prepare_user(
        &self,
        session: &CoreSession,
        request: &ArtifactCheckRequest,
        stop: Arc<AtomicBool>,
    ) -> Result<PreparedArtifactCheckRequest<'service>> {
        validate_request(request)?;
        let store = &self.coordinator.store;
        let gate = store.dispatch_guard().map_err(persist)?;
        let project = request.selection.expected_project_id;
        let registered = registered(self.coordinator, session, project)?;
        let core_revision = registered.first().ok_or_else(integrity)?.expected_revision;
        let deadline = Instant::now() + Duration::from_secs(120);
        let (source, lifecycle) = if original_receipt(store, request)?.is_some() {
            (Source::Historical, None)
        } else {
            live(&stop, deadline)?;
            let lifecycle = crate::project_lifecycle::active_project_fence(store, project)?;
            let selection = NativeNamespaceSelection::ArtifactCheckRequests { project };
            let source = match store
                .prepare_native_namespace_current_with_dispatch(&gate, selection.clone())
                .map_err(persist)?
            {
                Some(owner) => Source::Current(owner),
                None => Source::First(
                    store
                        .begin_native_namespace_census_with_dispatch(
                            &gate,
                            selection,
                            request.command_id,
                        )
                        .map_err(persist)?,
                ),
            };
            (source, Some(lifecycle))
        };
        Ok(PreparedArtifactCheckRequest {
            coordinator: self.coordinator,
            session: session.clone(),
            request: request.clone(),
            core_revision,
            lifecycle,
            source,
            stop,
            deadline,
            interrupted: false,
            consumed: false,
        })
    }
}
fn live(stop: &AtomicBool, deadline: Instant) -> Result<()> {
    if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
        return Err(Error::InvalidState(
            "Original artifact-check inspection stopped or expired".into(),
        ));
    }
    Ok(())
}
impl PreparedArtifactCheckRequest<'_> {
    pub fn progress(&self) -> ArtifactCheckRequestProgress {
        let (complete, interrupted, original_records, physical_rows) = match &self.source {
            Source::Historical => (true, false, 0, 0),
            Source::First(owner) => match owner.progress() {
                Ok(p) => (
                    p.complete && p.namespace_writes == 0,
                    p.interrupted,
                    p.original_records,
                    p.physical_rows,
                ),
                Err(_) => (false, true, 0, 0),
            },
            Source::Current(owner) => {
                let p = owner.progress();
                (
                    p.complete,
                    p.interrupted,
                    p.original_records,
                    p.physical_rows,
                )
            }
        };
        ArtifactCheckRequestProgress {
            complete: complete && !self.interrupted && !self.consumed,
            interrupted: interrupted || self.interrupted || self.consumed,
            original_records,
            physical_rows,
        }
    }
    fn source_current(&self) -> Result<()> {
        live(&self.stop, self.deadline)?;
        let core = registered(
            self.coordinator,
            &self.session,
            self.request.selection.expected_project_id,
        )?;
        let lifecycle = crate::project_lifecycle::active_project_fence(
            &self.coordinator.store,
            self.request.selection.expected_project_id,
        )?;
        let expected_lifecycle = self.lifecycle.as_ref().ok_or_else(integrity)?;
        if core.len() != 1
            || core[0].expected_revision != self.core_revision
            || lifecycle.generation != expected_lifecycle.generation
            || lifecycle.projection_guard != expected_lifecycle.projection_guard
        {
            return Err(integrity());
        }
        Ok(())
    }
    pub fn advance(&mut self) -> Result<ArtifactCheckRequestProgress> {
        if self.interrupted || self.consumed {
            return Err(integrity());
        }
        if matches!(self.source, Source::Historical) {
            return Ok(self.progress());
        }
        let result = (|| {
            let store = &self.coordinator.store;
            let gate = store.dispatch_guard().map_err(persist)?;
            self.source_current()?;
            match &mut self.source {
                Source::Historical => {}
                Source::First(owner) => {
                    let p = owner.progress().map_err(persist)?;
                    if !p.complete {
                        store
                            .advance_native_namespace_census_with_dispatch(&gate, owner)
                            .map_err(persist)?;
                    }
                    let p = owner.progress().map_err(persist)?;
                    if p.complete && p.namespace_writes != 0 {
                        return Err(integrity());
                    }
                }
                Source::Current(owner) => {
                    if !owner.progress().complete {
                        store
                            .advance_native_namespace_current_with_dispatch(&gate, owner)
                            .map_err(persist)?;
                    }
                }
            }
            self.source_current()?;
            Ok(())
        })();
        if let Err(e) = result {
            self.interrupted = true;
            return Err(e);
        }
        Ok(self.progress())
    }
    /// One fixed original metadata publication. A lost response can only recover
    /// that same authenticated receipt; it cannot repeat inspection/publication.
    pub fn submit(&mut self) -> Result<ArtifactCheckReceipt> {
        let store = &self.coordinator.store;
        let gate = store.dispatch_guard().map_err(persist)?;
        registered(
            self.coordinator,
            &self.session,
            self.request.selection.expected_project_id,
        )?;
        if let Some(receipt) = original_receipt(store, &self.request)? {
            return Ok(receipt);
        }
        if self.interrupted || self.consumed || !self.progress().complete {
            return Err(integrity());
        }
        self.consumed = true;
        let result = (|| {
            self.source_current()?;
            if let Source::Current(owner) = &self.source {
                store
                    .read_native_artifact_check_current_owner_with_dispatch(&gate, owner)
                    .map_err(persist)?;
            }
            let first = match &mut self.source {
                Source::First(owner) => Some(owner),
                Source::Current(_) => None,
                Source::Historical => return Err(integrity()),
            };
            self.coordinator.artifact_check_requests().request_user_in(
                &gate,
                &self.session,
                &self.request,
                first,
                &self.stop,
                self.deadline,
            )
        })();
        if result.is_err() {
            self.interrupted = true;
        }
        result
    }
}
impl Drop for PreparedArtifactCheckRequest<'_> {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
