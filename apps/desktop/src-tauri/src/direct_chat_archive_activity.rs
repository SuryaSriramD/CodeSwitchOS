//! Fixed native activity join for the actual shared pending container.
use super::*;
use crate::native_activity::{archive_publications as native, NativeActivity};

pub(super) enum Binding {
    Original(native::Link),
    #[cfg(test)]
    Fixture,
}
impl Binding {
    pub(super) fn before_new(&self) -> Result<()> {
        match self {
            Self::Original(link) => link.before_new(),
            #[cfg(test)]
            Self::Fixture => Ok(()),
        }
    }
    pub(super) fn before_existing(&self) -> Result<()> {
        match self {
            Self::Original(link) => link.before_existing(),
            #[cfg(test)]
            Self::Fixture => Ok(()),
        }
    }
    pub(super) fn note_negative(&self) {
        match self {
            Self::Original(link) => link.note_negative(),
            #[cfg(test)]
            Self::Fixture => {}
        }
    }
}
#[derive(PartialEq, Eq)]
pub(crate) struct PendingSnapshot {
    originals: Vec<(PendingKey, u8, usize)>,
    bytes: usize,
}
impl PendingSnapshot {
    pub(crate) fn is_empty(&self) -> bool {
        self.originals.is_empty() && self.bytes == 0
    }
}
impl PendingPublications {
    pub(in crate::direct_chat) fn tracked(
        backend: &Backend,
        activity: &Arc<NativeActivity>,
        original: Uuid,
    ) -> Result<(Arc<Mutex<Self>>, native::Owner)> {
        let admission = native::Admission::retain(
            activity,
            original,
            &backend.service,
            &backend.session,
            &backend.blobs,
            &backend._application_lock,
        )?;
        let pending = Arc::new(Mutex::new(Self::new_bound(
            backend,
            Binding::Original(admission.link()),
        )?));
        let owner = admission.install(Arc::clone(&pending))?;
        Ok((pending, owner))
    }
    pub(crate) fn activity_matches(
        &self,
        link: &native::Link,
        service: &Arc<codeswitch_orchestrator::service::CoordinatorService>,
        session: &Arc<codeswitch_orchestrator::execution::CoreSession>,
        blobs: &Arc<codeswitch_storage::BlobStore>,
    ) -> bool {
        matches!(&self.activity, Binding::Original(own) if own.same_original(link))
            && Arc::ptr_eq(&self.backend.service, service)
            && Arc::ptr_eq(&self.backend.session, session)
            && Arc::ptr_eq(&self.backend.blobs, blobs)
    }
    pub(crate) fn activity_snapshot(&self) -> PendingSnapshot {
        PendingSnapshot {
            originals: self
                .originals
                .entries
                .values()
                .map(|v| {
                    let kind = match v {
                        Publication::Send(_) => 0,
                        Publication::Append(_) => 1,
                        Publication::Update(_) => 2,
                        Publication::Domain(_) => 3,
                    };
                    (v.key(), kind, v.retained_bytes())
                })
                .collect(),
            bytes: self.originals.retained_bytes,
        }
    }
}
#[cfg(test)]
#[path = "direct_chat_archive_activity_tests.rs"]
mod tests;
