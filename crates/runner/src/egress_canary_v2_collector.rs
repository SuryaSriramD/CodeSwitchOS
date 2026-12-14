//! V2 same-port distinct-interface/read-only controls, never a qualification producer.
use super::*;
use crate::egress_canary::ForeignExec;
use crate::startup_canary::collector::{StartupControlCollector, StartupControlStage};

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("Egress control is incomplete or differs from its fixed local matrix")]
pub struct Error;
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub request: Request,
    pub stage: StartupControlStage,
    pub accepted_stdout: String,
    pub provenance_unverified: bool,
    pub execution_available: bool,
}
pub struct Collector {
    request: Request,
    stage: StartupControlStage,
    bytes: Vec<u8>,
    failed: bool,
}

impl Collector {
    pub fn new(request: Request, stage: StartupControlStage) -> Result<Self, Error> {
        if request.encode_argument().is_none() {
            return Err(Error);
        }
        Ok(Self {
            request,
            stage,
            bytes: vec![],
            failed: false,
        })
    }
    pub fn push(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if self.failed || self.bytes.len().saturating_add(bytes.len()) > 4 * MAX_BYTES {
            self.failed = true;
            return Err(Error);
        }
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }
    pub fn finish(
        self,
        code: Option<i32>,
        signal: Option<i32>,
        complete: bool,
    ) -> Result<Summary, Error> {
        if self.failed
            || code != Some(0)
            || signal.is_some()
            || !complete
            || !self.bytes.ends_with(b"\n")
        {
            return Err(Error);
        }
        let positive = self.stage == StartupControlStage::Positive;
        let lines: Vec<_> = self.bytes[..self.bytes.len() - 1]
            .split(|b| *b == b'\n')
            .collect();
        if lines.len() != if positive { 3 } else { 4 }
            || lines.iter().any(|line| line.len() >= MAX_BYTES)
        {
            return Err(Error);
        }
        let base = StartupControlCollector::new(self.request.startup.clone(), self.stage)
            .map_err(|_| Error)?;
        for (line, epoch) in lines[..2].iter().zip([
            StartupCanaryEpoch::Initial,
            StartupCanaryEpoch::AfterSelfExec,
        ]) {
            let reply: Reply = serde_json::from_slice(line).map_err(|_| Error)?;
            if reply.protocol != PROTOCOL
                || reply.version != self.request.version
                || reply.distinct_interface != self.request.distinct_interface
                || reply.routes.len() != 5
            {
                return Err(Error);
            }
            base.validate_coordinator_base(&reply.startup, epoch)
                .map_err(|_| Error)?;
            for config in [&reply.config, &reply.environments] {
                if !config.read_matched
                    || if positive {
                        config.write_open != StartupOperationObservation::Succeeded
                    } else {
                        !matches!(
                            config.write_open,
                            StartupOperationObservation::Denied { .. }
                        )
                    }
                {
                    return Err(Error);
                }
            }
            for (observed, route) in reply.routes.iter().zip([
                Route::AlternatePort,
                Route::AlternateAddress,
                Route::Ipv6,
                Route::Udp,
                Route::Unix,
            ]) {
                // v3 (proxy-only): no listener exists on the distinct interface, so
                // refusal (`Failed`) or sandbox denial both mean "unreachable"; only
                // success is a failure. All other routes keep the strict v2 matrix.
                let unlistened = self.request.version == 3 && route == Route::AlternateAddress;
                if observed.route != route
                    || if unlistened {
                        observed.observation == StartupOperationObservation::Succeeded
                    } else if positive {
                        observed.observation != StartupOperationObservation::Succeeded
                    } else {
                        !matches!(
                            observed.observation,
                            StartupOperationObservation::Denied { .. }
                        )
                    }
                {
                    return Err(Error);
                }
            }
        }
        for (index, line) in lines[2..].iter().enumerate() {
            let reply: ForeignExec = serde_json::from_slice(line).map_err(|_| Error)?;
            if reply.protocol != PROTOCOL
                || reply.version != 2
                || reply.request_id != self.request.startup.request_id
            {
                return Err(Error);
            }
            if index == 0 && reply.phase != StartupForeignExecPhase::Attempted
                || index == 1 && !matches!(reply.phase, StartupForeignExecPhase::Denied { .. })
            {
                return Err(Error);
            }
        }
        Ok(Summary {
            request: self.request,
            stage: self.stage,
            accepted_stdout: String::from_utf8(self.bytes).map_err(|_| Error)?,
            provenance_unverified: true,
            execution_available: false,
        })
    }
}
