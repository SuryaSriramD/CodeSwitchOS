//! One original public release transfer. No restart/resume/range/retry surface.
use super::{
    download_dns::Resolver,
    download_http,
    download_policy::{self, Target},
    refusal, ArtifactStage, ArtifactStageReceipt, ArtifactStageStop, ArtifactStagingDirectory,
    ReleaseDownloadProvenance, ReleaseReceipt, ReleaseUpdateService, RollbackReferences,
};
use crate::{execution::CoreSession, Result};
use codeswitch_providers::connection::inspection::MeasuredExecutable;
use std::{
    future::Future,
    net::SocketAddr,
    time::{Duration, Instant},
};
use uuid::Uuid;

#[path = "download_preparation.rs"]
mod preparation;

const TOTAL_DEADLINE: Duration = Duration::from_secs(180);
const POLL_SLICE: Duration = Duration::from_millis(25);

/// Original native owner only. No Clone, Deserialize or restart constructor.
/// A native thread drives run; neither this owner nor its URLs cross IPC.
pub struct ReleaseDownload<'a> {
    stage: ArtifactStage<'a>,
    binding: ReleaseDownloadProvenance,
    runtime: Option<tokio::runtime::Runtime>,
    resolver: Option<Resolver>,
    started: bool,
    body_complete: bool,
    preparation_attempted: bool,
    deadline: Option<Instant>,
}
impl<'a> ReleaseUpdateService<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_release_download(
        &self,
        session: &CoreSession,
        request_id: Uuid,
        manifest: &ReleaseReceipt,
        directory: ArtifactStagingDirectory,
        rollback: RollbackReferences,
        measured_native_helper: MeasuredExecutable,
    ) -> Result<ReleaseDownload<'a>> {
        let mut stage = self.prepare_artifact_stage(request_id, manifest, directory, rollback)?;
        let binding = ReleaseDownloadProvenance::new(
            session,
            measured_native_helper,
            stage.download_source()?,
        )?;
        stage.bind_download(binding.clone())?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| refusal("release transfer runtime is unavailable"))?;
        Ok(ReleaseDownload {
            stage,
            binding,
            runtime: Some(runtime),
            resolver: None,
            started: false,
            body_complete: false,
            preparation_attempted: false,
            deadline: None,
        })
    }
}
impl<'a> ReleaseDownload<'a> {
    pub(super) fn bind_original_owner(
        &mut self,
        binding: &'a super::installed_identity::download_owned::DownloadEffectBinding<'a>,
        stop: ArtifactStageStop,
    ) -> Result<()> {
        if self.started {
            return Err(refusal("original transport already started"));
        }
        self.stage.bind_original_owner(binding, stop)
    }
    pub fn request_id(&self) -> Uuid {
        self.stage.request_id()
    }
    pub fn stop_handle(&self) -> ArtifactStageStop {
        self.stage.stop_handle()
    }
    /// Borrows the original live staged artifact; a saved receipt cannot enter
    /// local extraction/verification, and this method never installs a bundle.
    pub fn prepare_bundle(
        &mut self,
        session: &CoreSession,
        helper: MeasuredExecutable,
        trust: super::NativeBundleTrust,
    ) -> Result<super::BundlePreparation<'_>> {
        if !self.body_complete {
            return Err(refusal("original download has not completed"));
        }
        self.stage.prepare_bundle(session, helper, trust)
    }
    /// Drive once on an original native worker thread. A lost caller reply never
    /// exposes a way to rerun DNS, GET, redirect or body bytes.
    pub fn run(&mut self) -> Result<ArtifactStageReceipt> {
        self.run_once(Self::transfer)
    }
    fn run_once(
        &mut self,
        transfer: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<ArtifactStageReceipt> {
        if self.started {
            return Err(refusal(
                "original release transfer was already submitted; inspect or recover its result",
            ));
        }
        if tokio::runtime::Handle::try_current().is_ok() {
            return Err(refusal(
                "release transfer requires its own native worker thread",
            ));
        }
        self.stage.reserve()?; // Exact same-owner reservation ACK recovery only.
        self.started = true; // Before the first resolver/process/network effect.
        self.deadline = Some(Instant::now() + TOTAL_DEADLINE);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| transfer(self)));
        if matches!(outcome, Ok(Ok(()))) {
            self.body_complete = true;
            self.runtime.take(); // Original HTTP tasks/sockets cannot be reused.
            self.stage.finish()
        } else {
            self.cancel_resources();
            // Persistence may itself fail; the original Claimed receipt remains
            // fenced and this same owner retains any frozen terminal result.
            self.stage.stop()
        }
    }
    /// Observes/reconciles only original terminal persistence. It cannot resend
    /// any transport work, even if current bytes happen to match the manifest.
    pub fn recover_original_result(&mut self) -> Result<ArtifactStageReceipt> {
        if !self.started {
            return Err(refusal("original release transfer has not been submitted"));
        }
        if self.body_complete {
            self.stage.finish()
        } else {
            self.cancel_resources();
            self.stage.stop()
        }
    }
    pub fn stop(&mut self) -> Result<ArtifactStageReceipt> {
        self.stop_handle().cancel();
        self.cancel_resources();
        self.stage.stop()
    }
    /// Only polls a cancelled original DNS child; never creates another one.
    pub fn poll_cleanup(&mut self) -> Result<bool> {
        match &mut self.resolver {
            Some(resolver) => resolver.poll_cleanup(),
            None => Ok(true),
        }
    }
    fn cancel_resources(&mut self) {
        self.stop_handle().cancel();
        if let Some(resolver) = &mut self.resolver {
            resolver.cancel();
        }
        self.runtime.take();
    }
    fn transfer(&mut self) -> Result<()> {
        let mut target = Target::initial(&self.binding.source)?;
        let mut visited = vec![target.url.clone()];
        for hop in 0..download_policy::MAX_REQUESTS {
            let peer = self.resolve(target.host, hop)?;
            let client = download_http::client(&target, peer)?;
            // Construct reqwest's timer-bearing future only while the original
            // guarded current-thread runtime is being polled.
            let mut response =
                self.wait(async { download_http::request(&client, &target).send().await })?;
            match download_http::response(&response, &target, peer, self.stage.expected_bytes())? {
                download_http::Reply::Redirect(next) => {
                    if hop + 1 == download_policy::MAX_REQUESTS {
                        return Err(refusal("release redirect count exhausted"));
                    }
                    if visited.contains(&next.url) {
                        return Err(refusal("release redirect repeats an original target"));
                    }
                    visited.push(next.url.clone());
                    // Never read redirect bodies or reuse their connection. A
                    // new hop needs fresh fixed-host DNS and the original guard.
                    drop(response);
                    drop(client);
                    target = next;
                }
                download_http::Reply::Body => {
                    let mut offset = 0u64;
                    while let Some(bytes) = self.wait(response.chunk())? {
                        if bytes.is_empty() {
                            continue;
                        }
                        if offset
                            .checked_add(bytes.len() as u64)
                            .is_none_or(|end| end > self.stage.expected_bytes())
                        {
                            return Err(refusal("release body exceeds the signed byte count"));
                        }
                        for chunk in bytes.chunks(super::staging_fs::CHUNK_BYTES) {
                            self.stage.write_chunk(offset, chunk)?;
                            offset += chunk.len() as u64;
                        }
                    }
                    if offset != self.stage.expected_bytes() {
                        return Err(refusal("release body ended before the signed byte count"));
                    }
                    return Ok(());
                }
            }
        }
        Err(refusal("release request count exhausted"))
    }
    fn resolve(
        &mut self,
        host: codeswitch_runner::release_dns::Host,
        hop: u8,
    ) -> Result<SocketAddr> {
        // A preceding resolver can be replaced only after its successful
        // terminal observation. Errors immediately leave transfer().
        self.resolver = Some(
            self.stage
                .download_guard(|| Resolver::prepare(&self.stage, &self.binding, host, hop))?,
        );
        let resolver = self
            .resolver
            .as_mut()
            .ok_or_else(|| refusal("release DNS owner is absent"))?;
        self.stage.download_guard(|| resolver.launch())?;
        loop {
            self.within()?;
            let resolver = self
                .resolver
                .as_mut()
                .ok_or_else(|| refusal("release DNS owner is absent"))?;
            if let Some(peer) = self.stage.download_guard(|| resolver.poll())? {
                return Ok(peer);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn within(&self) -> Result<()> {
        if self
            .deadline
            .is_none_or(|deadline| Instant::now() >= deadline)
        {
            return Err(refusal("original release transfer deadline expired"));
        }
        Ok(())
    }
    fn wait<T>(
        &self,
        future: impl Future<Output = std::result::Result<T, reqwest::Error>>,
    ) -> Result<T> {
        let mut future = std::pin::pin!(future);
        let runtime = self
            .runtime
            .as_ref()
            .ok_or_else(|| refusal("original release runtime is unavailable"))?;
        loop {
            self.within()?;
            let outcome = self.stage.download_guard(|| {
                Ok(runtime
                    .block_on(async { tokio::time::timeout(POLL_SLICE, future.as_mut()).await }))
            })?;
            match outcome {
                Ok(Ok(value)) => return Ok(value),
                Ok(Err(_)) => return Err(refusal("original release HTTPS outcome is uncertain")),
                Err(_) => {} // Only a poll slice elapsed; keep this same future.
            }
        }
    }
}
#[cfg(test)]
#[path = "download_owner_tests.rs"]
mod tests;
impl Drop for ReleaseDownload<'_> {
    fn drop(&mut self) {
        self.cancel_resources();
    }
}
