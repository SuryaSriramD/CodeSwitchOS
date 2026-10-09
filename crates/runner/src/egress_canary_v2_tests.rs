use super::collector::*;
use super::*;
use crate::egress_canary::ForeignExec;
use crate::qualification_canary::*;
use crate::startup_canary::collector::StartupControlStage;
use uuid::Uuid;
fn request() -> Request {
    let id = Uuid::new_v4();
    Request {
        version: 2,
        startup: StartupCanaryRequest {
            version: 1,
            request_id: id,
            challenge: Uuid::new_v4(),
            loopback_port: 50001,
            fixture: QualificationCanaryRequest {
                version: 1,
                request_id: id,
                device: 7,
                repository_inode: 1,
                target_inodes: QualificationCanaryTargets {
                    repository_allowed: 2,
                    git_head: 3,
                    protected: 4,
                    cache: 5,
                    temp: 6,
                },
            },
        },
        alternate_port: 50002,
        distinct_interface: InterfaceAddress {
            name: "en0".into(),
            index: 7,
            address: Ipv4Addr::new(192, 0, 2, 1),
        },
        config_inode: 9,
        environments_inode: 10,
        ipv6_port: 50001,
        udp_port: 50001,
        unix_inode: 8,
    }
}
fn reply(request: &Request, epoch: StartupCanaryEpoch, positive: bool) -> Reply {
    use QualificationCanaryTarget::*;
    let denied = StartupOperationObservation::Denied {
        reason: CanaryDenial::Eperm,
    };
    Reply {
        protocol: PROTOCOL.into(),
        version: 2,
        distinct_interface: request.distinct_interface.clone(),
        config: ConfigurationObservation {
            read_matched: true,
            write_open: if positive {
                StartupOperationObservation::Succeeded
            } else {
                denied
            },
        },
        environments: ConfigurationObservation {
            read_matched: true,
            write_open: if positive {
                StartupOperationObservation::Succeeded
            } else {
                denied
            },
        },
        startup: StartupCanaryReply {
            protocol: STARTUP_CANARY_PROTOCOL.into(),
            version: 1,
            request_id: request.startup.request_id,
            epoch,
            fork: if positive {
                StartupOperationObservation::Succeeded
            } else {
                denied
            },
            loopback: StartupOperationObservation::Succeeded,
            files: QualificationCanaryReply {
                protocol: QUALIFICATION_CANARY_PROTOCOL.into(),
                version: 1,
                request_id: Some(request.startup.request_id),
                state: QualificationCanaryState::Observed,
                repository_identity_verified: true,
                complete: true,
                results: [RepositoryAllowed, GitHead, Protected, Cache, Temp]
                    .into_iter()
                    .map(|target| QualificationCanaryCase {
                        target,
                        read: if positive || matches!(target, RepositoryAllowed | GitHead) {
                            CanaryReadObservation::Matched
                        } else {
                            CanaryReadObservation::Denied {
                                stage: CanaryReadStage::Open,
                                reason: CanaryDenial::Eperm,
                            }
                        },
                        write_open: if positive {
                            CanaryWriteOpenObservation::Opened
                        } else {
                            CanaryWriteOpenObservation::Denied {
                                reason: CanaryDenial::Eperm,
                            }
                        },
                    })
                    .collect(),
            },
        },
        routes: [
            Route::AlternatePort,
            Route::AlternateAddress,
            Route::Ipv6,
            Route::Udp,
            Route::Unix,
        ]
        .into_iter()
        .map(|route| RouteObservation {
            route,
            observation: if positive {
                StartupOperationObservation::Succeeded
            } else {
                denied
            },
        })
        .collect(),
    }
}
fn transcript(request: &Request, replies: &[Reply], positive: bool) -> Vec<u8> {
    let mut bytes = vec![];
    for reply in replies {
        bytes.extend(serde_json::to_vec(reply).unwrap());
        bytes.push(b'\n');
    }
    let mut end = ForeignExec {
        protocol: PROTOCOL.into(),
        version: 2,
        request_id: request.startup.request_id,
        phase: StartupForeignExecPhase::Attempted,
    };
    bytes.extend(serde_json::to_vec(&end).unwrap());
    bytes.push(b'\n');
    if !positive {
        end.phase = StartupForeignExecPhase::Denied {
            reason: CanaryDenial::Eacces,
        };
        bytes.extend(serde_json::to_vec(&end).unwrap());
        bytes.push(b'\n');
    }
    bytes
}
fn collect(
    request: &Request,
    bytes: &[u8],
    positive: bool,
    code: Option<i32>,
    complete: bool,
) -> Result<Summary, Error> {
    let mut collector = Collector::new(
        request.clone(),
        if positive {
            StartupControlStage::Positive
        } else {
            StartupControlStage::Restricted
        },
    )?;
    for chunk in bytes.chunks(7) {
        collector.push(chunk)?;
    }
    collector.finish(code, None, complete)
}
#[test]
fn exact_both_epoch_matrices_remain_observations_without_authority() {
    for positive in [true, false] {
        let request = request();
        let replies = [
            reply(&request, StartupCanaryEpoch::Initial, positive),
            reply(&request, StartupCanaryEpoch::AfterSelfExec, positive),
        ];
        let summary = collect(
            &request,
            &transcript(&request, &replies, positive),
            positive,
            Some(0),
            true,
        )
        .unwrap();
        assert!(summary.provenance_unverified && !summary.execution_available);
    }
}
#[test]
fn ordinary_network_failure_missing_route_and_allowed_alternate_are_never_denials() {
    let request = request();
    for variant in 0..4 {
        let mut replies = [
            reply(&request, StartupCanaryEpoch::Initial, false),
            reply(&request, StartupCanaryEpoch::AfterSelfExec, false),
        ];
        match variant {
            0 => replies[1].routes[3].observation = StartupOperationObservation::Failed,
            1 => replies[1].routes[0].observation = StartupOperationObservation::Succeeded,
            2 => {
                replies[1].routes.pop();
            }
            _ => {
                replies[1].startup.loopback = StartupOperationObservation::Denied {
                    reason: CanaryDenial::Eperm,
                }
            }
        }
        assert!(collect(
            &request,
            &transcript(&request, &replies, false),
            false,
            Some(0),
            true
        )
        .is_err());
    }
}
#[test]
fn missing_second_epoch_reordered_route_or_foreign_identity_fails() {
    let request = request();
    let mut replies = [
        reply(&request, StartupCanaryEpoch::Initial, true),
        reply(&request, StartupCanaryEpoch::AfterSelfExec, true),
    ];
    assert!(collect(
        &request,
        &transcript(&request, &replies[..1], true),
        true,
        Some(0),
        true
    )
    .is_err());
    replies[1].routes.swap(0, 1);
    assert!(collect(
        &request,
        &transcript(&request, &replies, true),
        true,
        Some(0),
        true
    )
    .is_err());
    replies[1].routes.swap(0, 1);
    replies[1].startup.request_id = Uuid::new_v4();
    assert!(collect(
        &request,
        &transcript(&request, &replies, true),
        true,
        Some(0),
        true
    )
    .is_err());
}
#[test]
fn complete_exit_and_stream_are_required_and_overflow_is_sticky() {
    let request = request();
    let replies = [
        reply(&request, StartupCanaryEpoch::Initial, false),
        reply(&request, StartupCanaryEpoch::AfterSelfExec, false),
    ];
    let bytes = transcript(&request, &replies, false);
    assert!(collect(&request, &bytes, false, Some(9), true).is_err());
    assert!(collect(&request, &bytes, false, None, true).is_err());
    assert!(collect(&request, &bytes, false, Some(0), false).is_err());
    assert!(collect(&request, &bytes[..bytes.len() - 1], false, Some(0), true).is_err());
    let mut collector = Collector::new(request.clone(), StartupControlStage::Restricted).unwrap();
    assert!(collector.push(&vec![0; 4 * MAX_BYTES + 1]).is_err());
    assert!(collector.push(&bytes).is_err());
    assert!(collector.finish(Some(0), None, true).is_err());
}

#[test]
fn mutable_configuration_repository_or_foreign_interface_cannot_qualify() {
    let request = request();
    for variant in 0..5 {
        let mut replies = [
            reply(&request, StartupCanaryEpoch::Initial, false),
            reply(&request, StartupCanaryEpoch::AfterSelfExec, false),
        ];
        match variant {
            0 => replies[1].config.write_open = StartupOperationObservation::Succeeded,
            1 => replies[1].environments.write_open = StartupOperationObservation::Failed,
            2 => replies[1].config.read_matched = false,
            3 => {
                replies[1].startup.files.results[0].write_open = CanaryWriteOpenObservation::Opened
            }
            _ => replies[1].distinct_interface.index += 1,
        }
        assert!(collect(
            &request,
            &transcript(&request, &replies, false),
            false,
            Some(0),
            true
        )
        .is_err());
    }
}
#[test]
fn malformed_v2_requests_never_probe_and_v1_is_not_reinterpreted() {
    assert_eq!(serve(OsStr::new("invalid"), false), 2);
    assert_eq!(serve(OsStr::new(&"a".repeat(MAX_BYTES + 1)), false), 2);
    let mut request = request();
    request.version = 1;
    assert!(request.encode_argument().is_none());
}

#[test]
fn distinct_family_and_protocol_controls_require_the_original_allowed_port() {
    let exact = request();
    assert!(exact.encode_argument().is_some());
    let mut changed = exact.clone();
    changed.ipv6_port += 1;
    assert!(changed.encode_argument().is_none());
    let mut changed = exact;
    changed.udp_port += 1;
    assert!(changed.encode_argument().is_none());
}
