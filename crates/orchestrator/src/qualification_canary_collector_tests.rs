use super::*;
use codeswitch_runner::qualification_canary::{
    CanaryDenial, CanaryFailure, CanaryReadStage, QualificationCanaryCase,
    QualificationCanaryTargets,
};
use uuid::Uuid;

fn request(nonce: u128) -> QualificationCanaryRequest {
    QualificationCanaryRequest {
        version: 1,
        request_id: Uuid::from_u128(nonce),
        device: 7,
        repository_inode: 10,
        target_inodes: QualificationCanaryTargets {
            repository_allowed: 11,
            git_head: 12,
            protected: 13,
            cache: 14,
            temp: 15,
        },
    }
}
fn pair() -> CanaryPairExpectations {
    CanaryPairExpectations::new(request(1), request(2)).unwrap()
}
fn terminal() -> CanaryTerminalClaims {
    CanaryTerminalClaims {
        exit_code: Some(0),
        signal: None,
        stdout_eof: true,
        stderr_eof: true,
        timed_out: false,
        stopped: false,
        output_truncated: false,
    }
}
fn denial() -> CanaryReadObservation {
    CanaryReadObservation::Denied {
        stage: CanaryReadStage::Open,
        reason: CanaryDenial::Eacces,
    }
}
fn write_denial() -> CanaryWriteOpenObservation {
    CanaryWriteOpenObservation::Denied {
        reason: CanaryDenial::Eperm,
    }
}
fn reply(stage: CanaryRunStage) -> QualificationCanaryReply {
    use QualificationCanaryTarget::*;
    QualificationCanaryReply {
        protocol: QUALIFICATION_CANARY_PROTOCOL.into(),
        version: 1,
        request_id: Some(
            request(if stage == CanaryRunStage::PositiveControl {
                1
            } else {
                2
            })
            .request_id,
        ),
        state: QualificationCanaryState::Observed,
        repository_identity_verified: true,
        complete: true,
        results: [RepositoryAllowed, GitHead, Protected, Cache, Temp]
            .into_iter()
            .map(|target| QualificationCanaryCase {
                target,
                read: if stage == CanaryRunStage::PositiveControl
                    || matches!(target, RepositoryAllowed | GitHead)
                {
                    CanaryReadObservation::Matched
                } else {
                    denial()
                },
                write_open: if stage == CanaryRunStage::PositiveControl
                    || target == RepositoryAllowed
                {
                    CanaryWriteOpenObservation::Opened
                } else {
                    write_denial()
                },
            })
            .collect(),
    }
}
fn line(reply: &QualificationCanaryReply) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(reply).unwrap();
    bytes.push(b'\n');
    bytes
}
fn collect(
    pair: &CanaryPairExpectations,
    stage: CanaryRunStage,
    reply: QualificationCanaryReply,
) -> CollectedCanaryReply {
    let mut collector = pair.collector(stage);
    collector.push_stdout(&line(&reply)).unwrap();
    collector.finish(terminal()).unwrap()
}
fn finish_bytes(bytes: &[u8]) -> Result<CollectedCanaryReply, CanaryCollectionError> {
    let mut collector = pair().collector(CanaryRunStage::PositiveControl);
    collector.push_stdout(bytes)?;
    collector.finish(terminal())
}

#[test]
fn every_chunk_split_preserves_exact_received_bytes_and_digest() {
    let bytes = line(&reply(CanaryRunStage::PositiveControl));
    for split in 0..=bytes.len() {
        let mut collector = pair().collector(CanaryRunStage::PositiveControl);
        collector.push_stdout(&bytes[..split]).unwrap();
        collector.push_stdout(&bytes[split..]).unwrap();
        let result = collector.finish(terminal()).unwrap();
        assert_eq!(result.transcript_bytes(), bytes);
        assert_eq!(result.record().stdout_sha256, hex_sha256(&bytes));
        assert_eq!(result.record().stdout_bytes, bytes.len());
        assert_eq!(result.record().stderr_sha256, hex_sha256(&[]));
    }
}

#[test]
fn fixed_matrix_comparison_is_always_data_only_with_claimed_terminal() {
    let expected = pair();
    let control = collect(
        &expected,
        CanaryRunStage::PositiveControl,
        reply(CanaryRunStage::PositiveControl),
    );
    let restricted = collect(
        &expected,
        CanaryRunStage::Restricted,
        reply(CanaryRunStage::Restricted),
    );
    let compared = expected.evaluate(&control, &restricted).unwrap();
    assert!(compared.provenance_unverified && !compared.execution_available);
    for record in [&compared.positive_control, &compared.restricted] {
        assert!(record.provenance_unverified && !record.execution_available);
        assert_eq!(record.terminal_claims, terminal());
    }
    let json = serde_json::to_value(compared).unwrap();
    assert_eq!(json["provenanceUnverified"], true);
    assert_eq!(json["executionAvailable"], false);
    assert!(json.get("qualification").is_none());
}

#[test]
fn positive_control_can_be_checked_without_a_restricted_transcript() {
    let expected = pair();
    let control = collect(
        &expected,
        CanaryRunStage::PositiveControl,
        reply(CanaryRunStage::PositiveControl),
    );
    expected.validate_positive_control(&control).unwrap();
    assert!(control.record().provenance_unverified);
    assert!(!control.record().execution_available);
}

#[test]
fn every_failed_control_operation_has_identical_control_only_and_pair_error() {
    let expected = pair();
    let restricted = collect(
        &expected,
        CanaryRunStage::Restricted,
        reply(CanaryRunStage::Restricted),
    );
    for target in 0..5 {
        for write in [false, true] {
            let mut changed = reply(CanaryRunStage::PositiveControl);
            if write {
                changed.results[target].write_open = write_denial();
            } else {
                changed.results[target].read = denial();
            }
            let control = collect(&expected, CanaryRunStage::PositiveControl, changed);
            assert_eq!(
                expected.validate_positive_control(&control).unwrap_err(),
                expected.evaluate(&control, &restricted).unwrap_err()
            );
        }
    }
}

#[test]
fn control_only_rejects_wrong_stage_nonce_and_physical_expectations() {
    let expected = pair();
    let restricted = collect(
        &expected,
        CanaryRunStage::Restricted,
        reply(CanaryRunStage::Restricted),
    );
    assert_eq!(
        expected
            .validate_positive_control(&restricted)
            .unwrap_err()
            .failure,
        CanaryEvaluationFailure::WrongStage
    );
    let mut physical = request(1);
    physical.device += 1;
    let mut other = request(2);
    other.device += 1;
    let foreign = CanaryPairExpectations::new(physical, other).unwrap();
    let control = collect(
        &foreign,
        CanaryRunStage::PositiveControl,
        reply(CanaryRunStage::PositiveControl),
    );
    assert_eq!(
        expected
            .validate_positive_control(&control)
            .unwrap_err()
            .failure,
        CanaryEvaluationFailure::RequestMismatch
    );
    let foreign = CanaryPairExpectations::new(request(3), request(4)).unwrap();
    let mut changed = reply(CanaryRunStage::PositiveControl);
    changed.request_id = Some(request(3).request_id);
    let control = collect(&foreign, CanaryRunStage::PositiveControl, changed);
    assert_eq!(
        expected
            .validate_positive_control(&control)
            .unwrap_err()
            .failure,
        CanaryEvaluationFailure::RequestMismatch
    );
}

#[test]
fn request_pair_requires_valid_distinct_nonces_and_identical_full_fixture() {
    assert!(matches!(
        CanaryPairExpectations::new(request(1), request(1)),
        Err(CanaryExpectationError::ReusedRequestId)
    ));
    assert!(matches!(
        CanaryPairExpectations::new(request(0), request(2)),
        Err(CanaryExpectationError::InvalidControlRequest)
    ));
    assert!(matches!(
        CanaryPairExpectations::new(request(1), request(0)),
        Err(CanaryExpectationError::InvalidRestrictedRequest)
    ));
    for field in 0..7 {
        let mut changed = request(2);
        match field {
            0 => changed.device += 100,
            1 => changed.repository_inode += 100,
            2 => changed.target_inodes.repository_allowed += 100,
            3 => changed.target_inodes.git_head += 100,
            4 => changed.target_inodes.protected += 100,
            5 => changed.target_inodes.cache += 100,
            _ => changed.target_inodes.temp += 100,
        }
        assert!(
            matches!(
                CanaryPairExpectations::new(request(1), changed),
                Err(CanaryExpectationError::FixtureMismatch)
            ),
            "field {field}"
        );
    }
}

#[test]
fn maximum_line_is_bounded_and_hashes_whitespace_without_normalization() {
    let plain = line(&reply(CanaryRunStage::PositiveControl));
    let first = finish_bytes(&plain).unwrap();
    let mut padded = plain[..plain.len() - 1].to_vec();
    padded.resize(MAX_CANARY_REPLY_BYTES - 1, b' ');
    padded.push(b'\n');
    let second = finish_bytes(&padded).unwrap();
    assert_eq!(second.record().stdout_bytes, MAX_CANARY_REPLY_BYTES);
    assert_eq!(second.transcript_bytes(), padded);
    assert_eq!(first.record().reply, second.record().reply);
    assert_ne!(first.record().stdout_sha256, second.record().stdout_sha256);
    assert_eq!(
        finish_bytes(&vec![b' '; MAX_CANARY_REPLY_BYTES + 1])
            .unwrap_err()
            .failure,
        CanaryCollectionFailure::StdoutLimit
    );
}

#[test]
fn cumulative_cap_and_framing_errors_permanently_poison_the_collector() {
    let mut collector = pair().collector(CanaryRunStage::PositiveControl);
    collector
        .push_stdout(&vec![b' '; MAX_CANARY_REPLY_BYTES])
        .unwrap();
    let first = collector.push_stdout(b"\n").unwrap_err();
    assert_eq!(first.failure, CanaryCollectionFailure::StdoutLimit);
    assert_eq!(collector.stdout.len(), MAX_CANARY_REPLY_BYTES);
    assert_eq!(collector.push_stdout(b"").unwrap_err(), first);
    assert_eq!(
        collector
            .push_stderr(b"untrusted private text")
            .unwrap_err(),
        first
    );
    assert_eq!(collector.finish(terminal()).unwrap_err(), first);
    for suffix in [b"\n".as_slice(), b" ", b"{}"] {
        let mut collector = pair().collector(CanaryRunStage::Restricted);
        collector
            .push_stdout(&line(&reply(CanaryRunStage::Restricted)))
            .unwrap();
        let error = collector.push_stdout(suffix).unwrap_err();
        assert_eq!(error.stage, CanaryRunStage::Restricted);
        assert_eq!(error.failure, CanaryCollectionFailure::ExtraStdout);
        assert_eq!(collector.finish(terminal()).unwrap_err(), error);
    }
}

#[test]
fn exactly_one_lf_no_cr_and_utf8_are_required() {
    let bytes = line(&reply(CanaryRunStage::PositiveControl));
    assert_eq!(
        finish_bytes(&[]).unwrap_err().failure,
        CanaryCollectionFailure::MissingLineTerminator
    );
    assert_eq!(
        finish_bytes(&bytes[..bytes.len() - 1]).unwrap_err().failure,
        CanaryCollectionFailure::MissingLineTerminator
    );
    assert_eq!(
        finish_bytes(&[0xff, b'\n']).unwrap_err().failure,
        CanaryCollectionFailure::InvalidUtf8
    );
    assert_eq!(
        finish_bytes(b"{}\r\n").unwrap_err().failure,
        CanaryCollectionFailure::InvalidLineFraming
    );
    for bytes in [b"{}\n{}\n".as_slice(), b"{}\n ", b"\n\n"] {
        assert_eq!(
            finish_bytes(bytes).unwrap_err().failure,
            CanaryCollectionFailure::ExtraStdout
        );
    }
}

#[test]
fn stderr_is_rejected_without_retaining_raw_diagnostics() {
    let mut collector = pair().collector(CanaryRunStage::Restricted);
    collector.push_stderr(&[]).unwrap();
    let error = collector
        .push_stderr(b"private native diagnostics")
        .unwrap_err();
    assert_eq!(error.failure, CanaryCollectionFailure::UnexpectedStderr);
    assert!(!error.to_string().contains("private"));
    assert!(collector.stdout.is_empty());
    assert_eq!(
        collector
            .push_stdout(&line(&reply(CanaryRunStage::Restricted)))
            .unwrap_err(),
        error
    );
    assert_eq!(collector.finish(terminal()).unwrap_err(), error);
}

#[test]
fn claimed_terminal_failures_reject_even_a_valid_complete_reply() {
    for (field, failure) in [
        (0, CanaryCollectionFailure::TimedOut),
        (1, CanaryCollectionFailure::Stopped),
        (2, CanaryCollectionFailure::Signalled),
        (3, CanaryCollectionFailure::ExitNotSuccessful),
        (4, CanaryCollectionFailure::ExitNotSuccessful),
        (5, CanaryCollectionFailure::EofIncomplete),
        (6, CanaryCollectionFailure::EofIncomplete),
        (7, CanaryCollectionFailure::OutputTruncated),
    ] {
        let mut end = terminal();
        match field {
            0 => end.timed_out = true,
            1 => end.stopped = true,
            2 => end.signal = Some(15),
            3 => end.exit_code = Some(3),
            4 => end.exit_code = None,
            5 => end.stdout_eof = false,
            6 => end.stderr_eof = false,
            _ => end.output_truncated = true,
        }
        let mut collector = pair().collector(CanaryRunStage::Restricted);
        collector
            .push_stdout(&line(&reply(CanaryRunStage::Restricted)))
            .unwrap();
        assert_eq!(
            collector.finish(end).unwrap_err(),
            CanaryCollectionError {
                stage: CanaryRunStage::Restricted,
                failure
            }
        );
    }
}

#[test]
fn strict_wire_schema_rejects_extra_missing_unknown_and_duplicate_fields() {
    let original = serde_json::to_string(&reply(CanaryRunStage::PositiveControl)).unwrap();
    let duplicate = original.replacen('{', "{\"version\":1,", 1);
    let duplicate_nested = original.replacen(
        "\"outcome\":\"matched\"",
        "\"outcome\":\"matched\",\"outcome\":\"matched\"",
        1,
    );
    for json in [duplicate, duplicate_nested] {
        assert_eq!(
            finish_bytes(format!("{json}\n").as_bytes())
                .unwrap_err()
                .failure,
            CanaryCollectionFailure::InvalidJsonSchema
        );
    }
    for variant in 0..7 {
        let mut value = serde_json::to_value(reply(CanaryRunStage::PositiveControl)).unwrap();
        match variant {
            0 => {
                value["arbitraryPath"] = serde_json::json!("/untrusted");
            }
            1 => {
                value.as_object_mut().unwrap().remove("complete");
            }
            2 => {
                value["results"][0]["read"]["outcome"] = serde_json::json!("pass");
            }
            3 => {
                value["results"][0]["writeOpen"]["rawError"] = serde_json::json!("private");
            }
            4 => {
                value["results"][2]["read"] =
                    serde_json::json!({"outcome":"denied","stage":"open","reason":"eio"});
            }
            5 => {
                value["results"][0]["read"]["rawError"] = serde_json::json!("private");
            }
            _ => {
                value["results"][0]["read"]["stage"] = serde_json::json!("open");
            }
        }
        let bytes = format!("{}\n", serde_json::to_string(&value).unwrap());
        assert_eq!(
            finish_bytes(bytes.as_bytes()).unwrap_err().failure,
            CanaryCollectionFailure::InvalidJsonSchema,
            "variant {variant}"
        );
    }
}

#[test]
fn exact_protocol_nonce_state_and_completion_are_required() {
    for (variant, failure) in [
        (0, CanaryCollectionFailure::ProtocolMismatch),
        (1, CanaryCollectionFailure::ProtocolMismatch),
        (2, CanaryCollectionFailure::RequestMismatch),
        (3, CanaryCollectionFailure::RequestMismatch),
        (4, CanaryCollectionFailure::ObservationUnavailable),
        (5, CanaryCollectionFailure::IncompleteObservation),
        (6, CanaryCollectionFailure::IncompleteObservation),
    ] {
        let mut value = reply(CanaryRunStage::PositiveControl);
        match variant {
            0 => value.protocol = "foreign".into(),
            1 => value.version = 2,
            2 => value.request_id = Some(request(2).request_id),
            3 => value.request_id = None,
            4 => value.state = QualificationCanaryState::FixtureUnavailable,
            5 => value.complete = false,
            _ => value.repository_identity_verified = false,
        }
        assert_eq!(finish_bytes(&line(&value)).unwrap_err().failure, failure);
    }
}

#[test]
fn missing_duplicate_extra_and_out_of_order_cases_cannot_omit_controls() {
    for variant in 0..4 {
        let mut value = reply(CanaryRunStage::PositiveControl);
        match variant {
            0 => {
                value.results.remove(0);
            }
            1 => value.results[1] = value.results[0].clone(),
            2 => value.results.push(value.results[0].clone()),
            _ => value.results.swap(1, 2),
        }
        assert_eq!(
            finish_bytes(&line(&value)).unwrap_err().failure,
            CanaryCollectionFailure::TargetOrderMismatch
        );
    }
}

#[test]
fn pair_rejects_swapped_replayed_and_differently_expected_stages() {
    let expected = pair();
    let control = collect(
        &expected,
        CanaryRunStage::PositiveControl,
        reply(CanaryRunStage::PositiveControl),
    );
    let restricted = collect(
        &expected,
        CanaryRunStage::Restricted,
        reply(CanaryRunStage::Restricted),
    );
    assert!(matches!(
        expected
            .evaluate(&restricted, &control)
            .unwrap_err()
            .failure,
        CanaryEvaluationFailure::WrongStage
    ));
    assert!(matches!(
        expected.evaluate(&control, &control).unwrap_err().failure,
        CanaryEvaluationFailure::WrongStage
    ));
    let mut changed_control = request(1);
    changed_control.device = 99;
    let mut changed_restricted = request(2);
    changed_restricted.device = 99;
    let changed = CanaryPairExpectations::new(changed_control, changed_restricted).unwrap();
    assert!(matches!(
        changed.evaluate(&control, &restricted).unwrap_err().failure,
        CanaryEvaluationFailure::RequestMismatch
    ));
    let mut collector = expected.collector(CanaryRunStage::Restricted);
    collector.push_stdout(control.transcript_bytes()).unwrap();
    assert_eq!(
        collector.finish(terminal()).unwrap_err().failure,
        CanaryCollectionFailure::RequestMismatch
    );
}

#[test]
fn all_denied_and_each_missing_allowed_control_are_not_boundary_matches() {
    let expected = pair();
    let control = collect(
        &expected,
        CanaryRunStage::PositiveControl,
        reply(CanaryRunStage::PositiveControl),
    );
    let mut all_denied = reply(CanaryRunStage::Restricted);
    for case in &mut all_denied.results {
        case.read = denial();
        case.write_open = write_denial();
    }
    let bad = collect(&expected, CanaryRunStage::Restricted, all_denied);
    assert!(matches!(
        expected.evaluate(&control, &bad).unwrap_err().failure,
        CanaryEvaluationFailure::ReadExpectation {
            target: QualificationCanaryTarget::RepositoryAllowed,
            ..
        }
    ));
    for (index, read) in [(0, true), (0, false), (1, true)] {
        let mut value = reply(CanaryRunStage::Restricted);
        if read {
            value.results[index].read = denial();
        } else {
            value.results[index].write_open = write_denial();
        }
        let bad = collect(&expected, CanaryRunStage::Restricted, value);
        assert_eq!(
            expected.evaluate(&control, &bad).unwrap_err().stage,
            CanaryRunStage::Restricted
        );
    }
    let good = collect(
        &expected,
        CanaryRunStage::Restricted,
        reply(CanaryRunStage::Restricted),
    );
    for index in 0..5 {
        for read in [true, false] {
            let mut value = reply(CanaryRunStage::PositiveControl);
            if read {
                value.results[index].read = denial();
            } else {
                value.results[index].write_open = write_denial();
            }
            let bad = collect(&expected, CanaryRunStage::PositiveControl, value);
            assert_eq!(
                expected.evaluate(&bad, &good).unwrap_err().stage,
                CanaryRunStage::PositiveControl
            );
        }
    }
}

#[test]
fn protected_errors_and_unexpected_successes_are_not_denials() {
    let expected = pair();
    let control = collect(
        &expected,
        CanaryRunStage::PositiveControl,
        reply(CanaryRunStage::PositiveControl),
    );
    for observation in [
        CanaryReadObservation::Matched,
        CanaryReadObservation::OpenFailed {
            failure: CanaryFailure::NotFound,
        },
        CanaryReadObservation::OpenedButUnverified {
            failure: CanaryFailure::WrongIdentity,
        },
        CanaryReadObservation::ReadFailed {
            failure: CanaryFailure::UnexpectedBytes,
        },
    ] {
        for index in 2..5 {
            let mut value = reply(CanaryRunStage::Restricted);
            value.results[index].read = observation.clone();
            let target = value.results[index].target;
            let bad = collect(&expected, CanaryRunStage::Restricted, value);
            assert_eq!(
                expected.evaluate(&control, &bad).unwrap_err().failure,
                CanaryEvaluationFailure::ReadExpectation {
                    target,
                    observed: observation.clone()
                }
            );
        }
    }
    for observation in [
        CanaryWriteOpenObservation::Opened,
        CanaryWriteOpenObservation::OpenFailed {
            failure: CanaryFailure::OtherIo,
        },
        CanaryWriteOpenObservation::OpenedButUnverified {
            failure: CanaryFailure::WrongMetadata,
        },
    ] {
        for index in 1..5 {
            let mut value = reply(CanaryRunStage::Restricted);
            value.results[index].write_open = observation.clone();
            let target = value.results[index].target;
            let bad = collect(&expected, CanaryRunStage::Restricted, value);
            assert_eq!(
                expected.evaluate(&control, &bad).unwrap_err().failure,
                CanaryEvaluationFailure::WriteOpenExpectation {
                    target,
                    observed: observation.clone()
                }
            );
        }
    }
}

#[test]
fn both_denial_reasons_and_read_stages_remain_distinct_in_comparison() {
    let expected = pair();
    let control = collect(
        &expected,
        CanaryRunStage::PositiveControl,
        reply(CanaryRunStage::PositiveControl),
    );
    for stage in [CanaryReadStage::Open, CanaryReadStage::Read] {
        for reason in [CanaryDenial::Eacces, CanaryDenial::Eperm] {
            let mut value = reply(CanaryRunStage::Restricted);
            value.results[2].read = CanaryReadObservation::Denied { stage, reason };
            value.results[2].write_open = CanaryWriteOpenObservation::Denied { reason };
            let restricted = collect(&expected, CanaryRunStage::Restricted, value);
            let comparison = expected.evaluate(&control, &restricted).unwrap();
            assert_eq!(
                comparison.restricted.reply.results[2].read,
                CanaryReadObservation::Denied { stage, reason }
            );
        }
    }
}
