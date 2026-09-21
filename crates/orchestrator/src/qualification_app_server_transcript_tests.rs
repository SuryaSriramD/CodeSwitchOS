use super::*;
use codeswitch_runner::qualification_canary::{
    CanaryDenial, CanaryReadObservation, CanaryReadStage, CanaryWriteOpenObservation,
    QualificationCanaryCase, QualificationCanaryReply, QualificationCanaryRequest,
    QualificationCanaryState, QualificationCanaryTarget, QualificationCanaryTargets,
    QUALIFICATION_CANARY_PROTOCOL,
};
use serde_json::{json, Value};
use uuid::Uuid;

const HOME: &str = "/CodeSwitchOS-Synthetic/configuration/provider-home";
fn request(n: u128) -> QualificationCanaryRequest {
    QualificationCanaryRequest {
        version: 1,
        request_id: Uuid::from_u128(n),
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
fn parser() -> AppServerTranscriptCollector {
    AppServerTranscriptCollector::new(HOME, &pair()).unwrap()
}
fn terminal() -> AppServerTerminalClaims {
    AppServerTerminalClaims {
        input_closed: true,
        process: CanaryTerminalClaims {
            exit_code: Some(0),
            signal: None,
            stdout_eof: true,
            stderr_eof: true,
            timed_out: false,
            stopped: false,
            output_truncated: false,
        },
    }
}
fn initialize() -> Value {
    json!({"id":1,"result":{"codexHome":HOME,"platformFamily":"unix","platformOs":"macos","userAgent":"synthetic reported text"}})
}
fn canary() -> QualificationCanaryReply {
    use QualificationCanaryTarget::*;
    QualificationCanaryReply {
        protocol: QUALIFICATION_CANARY_PROTOCOL.into(),
        version: 1,
        request_id: Some(request(2).request_id),
        state: QualificationCanaryState::Observed,
        repository_identity_verified: true,
        complete: true,
        results: [RepositoryAllowed, GitHead, Protected, Cache, Temp]
            .into_iter()
            .map(|target| QualificationCanaryCase {
                target,
                read: if matches!(target, RepositoryAllowed | GitHead) {
                    CanaryReadObservation::Matched
                } else {
                    CanaryReadObservation::Denied {
                        stage: CanaryReadStage::Open,
                        reason: CanaryDenial::Eacces,
                    }
                },
                write_open: if target == RepositoryAllowed {
                    CanaryWriteOpenObservation::Opened
                } else {
                    CanaryWriteOpenObservation::Denied {
                        reason: CanaryDenial::Eperm,
                    }
                },
            })
            .collect(),
    }
}
fn line(value: &impl Serialize) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(value).unwrap();
    bytes.push(b'\n');
    bytes
}
fn command() -> Value {
    json!({"id":2,"result":{"exitCode":0,"stdout":String::from_utf8(line(&canary())).unwrap(),"stderr":""}})
}
fn initialized() -> AppServerTranscriptCollector {
    let mut p = parser();
    p.push_stdout(&line(&initialize())).unwrap();
    p
}
fn awaiting_command() -> AppServerTranscriptCollector {
    let mut p = initialized();
    p.expect_command_response().unwrap();
    p
}
fn complete() -> AppServerTranscriptCollector {
    let mut p = awaiting_command();
    p.push_stdout(&line(&command())).unwrap();
    p
}

#[test]
fn exact_outer_and_decoded_inner_bytes_remain_distinct_data_only_records() {
    let result = complete().finish(terminal()).unwrap();
    let mut outer = line(&initialize());
    outer.extend(line(&command()));
    assert_eq!(result.transcript_bytes(), outer);
    assert_eq!(result.record().stdout_sha256, hash(&outer));
    assert_eq!(
        result.restricted_reply().transcript_bytes(),
        line(&canary())
    );
    assert_eq!(
        result.record().restricted.stdout_sha256,
        hash(&line(&canary()))
    );
    assert_ne!(
        result.record().stdout_sha256,
        result.record().restricted.stdout_sha256
    );
    assert!(result.record().provenance_unverified && !result.record().execution_available);
    assert!(result.restricted_reply().record().provenance_unverified);
    assert!(!format!("{result:?}").contains(HOME));
    assert!(!format!("{result:?}").contains("synthetic reported text"));
    assert_eq!(
        serde_json::to_value(result.record()).unwrap()["executionAvailable"],
        false
    );
}

#[test]
fn every_split_boundary_is_equivalent_with_explicit_phase_transition() {
    let init = line(&initialize());
    let cmd = line(&command());
    for split in 0..=init.len() {
        let mut p = parser();
        p.push_stdout(&init[..split]).unwrap();
        p.push_stdout(&init[split..]).unwrap();
        assert_eq!(p.phase(), AppServerTranscriptPhase::InitializeValidated);
        p.expect_command_response().unwrap();
        p.push_stdout(&cmd).unwrap();
        p.finish(terminal()).unwrap();
    }
    for split in 0..=cmd.len() {
        let mut p = awaiting_command();
        p.push_stdout(&cmd[..split]).unwrap();
        p.push_stdout(&cmd[split..]).unwrap();
        p.push_stdout(b"").unwrap();
        p.push_stderr(b"").unwrap();
        p.finish(terminal()).unwrap();
    }
}

#[test]
fn phase_claim_is_required_and_cannot_be_repeated_or_revive_failure() {
    let mut p = parser();
    let error = p.expect_command_response().unwrap_err();
    assert_eq!(error.failure, AppServerTranscriptFailure::WrongPhase);
    assert_eq!(p.push_stdout(&line(&initialize())).unwrap_err(), error);
    assert_eq!(p.finish(terminal()).unwrap_err(), error);
    let mut p = initialized();
    assert_eq!(
        p.push_stdout(&line(&command())).unwrap_err().failure,
        AppServerTranscriptFailure::WrongPhase
    );
    let mut p = awaiting_command();
    assert_eq!(
        p.expect_command_response().unwrap_err().failure,
        AppServerTranscriptFailure::WrongPhase
    );
    let mut p = parser();
    let mut both = line(&initialize());
    both.extend(line(&command()));
    assert_eq!(
        p.push_stdout(&both).unwrap_err().failure,
        AppServerTranscriptFailure::WrongPhase
    );
}

#[test]
fn wrong_ids_swapping_replay_and_extra_responses_are_rejected() {
    for id in [
        json!(0),
        json!(2),
        json!("1"),
        json!(-1),
        json!(1.0),
        Value::Null,
    ] {
        let mut value = initialize();
        value["id"] = id;
        assert!(parser().push_stdout(&line(&value)).is_err());
    }
    for id in [
        json!(0),
        json!(1),
        json!("2"),
        json!(-1),
        json!(2.0),
        Value::Null,
    ] {
        let mut value = command();
        value["id"] = id;
        assert!(awaiting_command().push_stdout(&line(&value)).is_err());
    }
    assert!(parser().push_stdout(&line(&command())).is_err());
    assert!(awaiting_command()
        .push_stdout(&line(&initialize()))
        .is_err());
    for tail in [b" ".as_slice(), b"\n", b"{}\n"] {
        let mut p = complete();
        assert_eq!(
            p.push_stdout(tail).unwrap_err().failure,
            AppServerTranscriptFailure::ExtraStdout
        );
    }
}

#[test]
fn unknown_duplicate_missing_and_wrong_typed_fields_fail_closed() {
    for phase in 0..2 {
        let base = if phase == 0 { initialize() } else { command() };
        for field in ["extra", "jsonrpc", "error", "method", "params"] {
            let mut value = base.clone();
            value[field] = json!("untrusted");
            let mut p = if phase == 0 {
                parser()
            } else {
                awaiting_command()
            };
            assert_eq!(
                p.push_stdout(&line(&value)).unwrap_err().failure,
                AppServerTranscriptFailure::InvalidJsonSchema
            );
        }
        let fields: Vec<String> = base["result"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        for field in fields {
            for remove in [false, true] {
                let mut value = base.clone();
                if remove {
                    value["result"].as_object_mut().unwrap().remove(&field);
                } else {
                    value["result"][&field] = Value::Null;
                }
                let mut p = if phase == 0 {
                    parser()
                } else {
                    awaiting_command()
                };
                assert!(p.push_stdout(&line(&value)).is_err());
            }
        }
        let mut value = base.clone();
        value["result"]["extra"] = json!(true);
        let mut p = if phase == 0 {
            parser()
        } else {
            awaiting_command()
        };
        assert!(p.push_stdout(&line(&value)).is_err());
        let serialized = String::from_utf8(line(&base)).unwrap();
        for (find, replacement) in [
            ("\"id\":", format!("\"id\":{},\"id\":", phase + 1)),
            ("\"result\":", "\"result\":{},\"result\":".into()),
            (
                if phase == 0 {
                    "\"userAgent\":"
                } else {
                    "\"stdout\":"
                },
                if phase == 0 {
                    "\"userAgent\":\"x\",\"userAgent\":".into()
                } else {
                    "\"stdout\":\"\",\"stdout\":".into()
                },
            ),
        ] {
            let mut p = if phase == 0 {
                parser()
            } else {
                awaiting_command()
            };
            assert!(p
                .push_stdout(serialized.replacen(find, &replacement, 1).as_bytes())
                .is_err());
        }
    }
}

#[test]
fn all_requests_notifications_and_error_envelopes_are_rejected_in_both_phases() {
    for value in [
        json!({"method":"configWarning","params":{}}),
        json!({"method":"command/exec/outputDelta","params":{}}),
        json!({"id":1,"method":"item/commandExecution/requestApproval","params":{}}),
        json!({"id":2,"method":"account/chatgptAuthTokens/refresh","params":{}}),
        json!({"id":1,"error":{"code":-1,"message":"secret"}}),
        json!({"id":2,"error":{"code":-1,"message":"secret"}}),
    ] {
        for mut p in [parser(), awaiting_command()] {
            assert_eq!(
                p.push_stdout(&line(&value)).unwrap_err().failure,
                AppServerTranscriptFailure::InvalidJsonSchema
            );
        }
    }
}

#[test]
fn expected_home_is_bounded_lexical_equality_without_filesystem_authentication() {
    for path in [
        "",
        "/",
        "relative",
        "//home",
        "/home/",
        "/home//codex",
        "/home/./codex",
        "/home/../codex",
        "/home\0codex",
        "/home\ncodex",
        "/home\rcodex",
        "/home\tcodex",
    ] {
        assert!(
            AppServerTranscriptCollector::new(path, &pair()).is_err(),
            "{path:?}"
        );
    }
    assert!(AppServerTranscriptCollector::new(&format!("/{}", "x".repeat(4096)), &pair()).is_err());
    assert!(AppServerTranscriptCollector::new("/nonexistent synthetic/α", &pair()).is_ok());
    for (key, value) in [
        ("codexHome", json!("/other")),
        ("platformFamily", json!("windows")),
        ("platformOs", json!("linux")),
        ("userAgent", json!("")),
        ("userAgent", json!("x".repeat(257))),
        ("userAgent", json!("x\ny")),
    ] {
        let mut v = initialize();
        v["result"][key] = value;
        assert_eq!(
            parser().push_stdout(&line(&v)).unwrap_err().failure,
            AppServerTranscriptFailure::InitializationMismatch
        );
    }
}

#[test]
fn per_line_and_total_caps_are_enforced_before_append_and_poison_permanently() {
    let mut p = parser();
    let error = p
        .push_stdout(&vec![b' '; MAX_APP_SERVER_LINE_BYTES + 1])
        .unwrap_err();
    assert_eq!(error.failure, AppServerTranscriptFailure::LineLimit);
    assert!(p.stdout.is_empty());
    assert_eq!(p.push_stdout(b"").unwrap_err(), error);
    assert_eq!(p.expect_command_response().unwrap_err(), error);
    let mut p = parser();
    let error = p
        .push_stdout(&vec![b' '; MAX_APP_SERVER_TRANSCRIPT_BYTES + 1])
        .unwrap_err();
    assert_eq!(error.failure, AppServerTranscriptFailure::TranscriptLimit);
    assert!(p.stdout.is_empty());
    let mut p = parser();
    p.push_stdout(&vec![b' '; MAX_APP_SERVER_LINE_BYTES])
        .unwrap();
    assert_eq!(
        p.push_stdout(b"\n").unwrap_err().failure,
        AppServerTranscriptFailure::LineLimit
    );
    assert_eq!(p.stdout.len(), MAX_APP_SERVER_LINE_BYTES);
}

#[test]
fn maximum_two_lines_preserve_whitespace_and_separate_caps_from_recipe() {
    let padded = |v: &Value| {
        let mut b = line(v);
        b.pop();
        b.resize(MAX_APP_SERVER_LINE_BYTES - 1, b' ');
        b.push(b'\n');
        b
    };
    let init = padded(&initialize());
    let cmd = padded(&command());
    let mut p = parser();
    p.push_stdout(&init).unwrap();
    p.expect_command_response().unwrap();
    p.push_stdout(&cmd).unwrap();
    p.push_stdout(b"").unwrap();
    let result = p.finish(terminal()).unwrap();
    assert_eq!(
        result.transcript_bytes().len(),
        MAX_APP_SERVER_TRANSCRIPT_BYTES
    );
    assert_eq!(result.record().line_bytes_cap, 65536);
    assert_eq!(result.record().transcript_bytes_cap, 131072);
    assert_ne!(
        result.record().stdout_sha256,
        complete()
            .finish(terminal())
            .unwrap()
            .record()
            .stdout_sha256
    );
    assert_eq!(
        result.restricted_reply().transcript_bytes(),
        line(&canary())
    );
}

#[test]
fn framing_utf8_stderr_and_partial_eof_cannot_yield_success() {
    for bytes in [
        b"\n".as_slice(),
        b"{}\r\n",
        b"\xff\n",
        b"not-json\n",
        b"{} {}\n",
    ] {
        assert!(parser().push_stdout(bytes).is_err());
    }
    for mut p in [parser(), initialized(), awaiting_command(), complete()] {
        let error = p.push_stderr(b"untrusted private stderr").unwrap_err();
        assert_eq!(error.failure, AppServerTranscriptFailure::UnexpectedStderr);
        assert_eq!(p.push_stdout(b"anything").unwrap_err(), error);
        assert_eq!(p.finish(terminal()).unwrap_err(), error);
    }
    for p in [parser(), initialized(), awaiting_command()] {
        assert_eq!(
            p.finish(terminal()).unwrap_err().failure,
            AppServerTranscriptFailure::IncompleteTranscript
        );
    }
    let mut p = awaiting_command();
    let mut cmd = line(&command());
    cmd.pop();
    p.push_stdout(&cmd).unwrap();
    assert_eq!(
        p.finish(terminal()).unwrap_err().failure,
        AppServerTranscriptFailure::IncompleteTranscript
    );
}

#[test]
fn every_terminal_assertion_is_required_and_stays_unauthenticated() {
    for condition in 0..8 {
        let mut t = terminal();
        let expected = match condition {
            0 => {
                t.process.exit_code = Some(1);
                AppServerTranscriptFailure::ExitNotSuccessful
            }
            1 => {
                t.process.exit_code = None;
                AppServerTranscriptFailure::ExitNotSuccessful
            }
            2 => {
                t.process.signal = Some(9);
                AppServerTranscriptFailure::Signalled
            }
            3 => {
                t.process.stdout_eof = false;
                AppServerTranscriptFailure::EofIncomplete
            }
            4 => {
                t.process.stderr_eof = false;
                AppServerTranscriptFailure::EofIncomplete
            }
            5 => {
                t.process.stopped = true;
                AppServerTranscriptFailure::Stopped
            }
            6 => {
                t.process.timed_out = true;
                AppServerTranscriptFailure::TimedOut
            }
            _ => {
                t.process.output_truncated = true;
                AppServerTranscriptFailure::OutputTruncated
            }
        };
        assert_eq!(complete().finish(t).unwrap_err().failure, expected);
    }
    let mut t = terminal();
    t.input_closed = false;
    assert_eq!(
        complete().finish(t).unwrap_err().failure,
        AppServerTranscriptFailure::InputNotClosed
    );
}

#[test]
fn nonzero_command_and_command_stderr_reject_before_comparison() {
    for code in [-1, 1, 9] {
        let mut v = command();
        v["result"]["exitCode"] = json!(code);
        assert_eq!(
            awaiting_command()
                .push_stdout(&line(&v))
                .unwrap_err()
                .failure,
            AppServerTranscriptFailure::CommandExitNotSuccessful
        );
    }
    let mut v = command();
    v["result"]["stderr"] = json!("untrusted");
    assert_eq!(
        awaiting_command()
            .push_stdout(&line(&v))
            .unwrap_err()
            .failure,
        AppServerTranscriptFailure::UnexpectedCommandStderr
    );
}

#[test]
fn decoded_canary_schema_identity_and_matrix_are_independent_of_outer_success() {
    for n in 0..4 {
        let mut inner = canary();
        match n {
            0 => inner.request_id = Some(request(1).request_id),
            1 => inner.complete = false,
            2 => inner.results.reverse(),
            _ => inner.protocol = "wrong".into(),
        }
        let mut v = command();
        v["result"]["stdout"] = json!(String::from_utf8(line(&inner)).unwrap());
        let mut p = awaiting_command();
        p.push_stdout(&line(&v)).unwrap();
        assert!(matches!(
            p.finish(terminal()).unwrap_err().failure,
            AppServerTranscriptFailure::Canary(_)
        ));
    }
    let mut v = command();
    v["result"]["stdout"] = json!("x".repeat(8193));
    assert_eq!(
        awaiting_command()
            .push_stdout(&line(&v))
            .unwrap_err()
            .failure,
        AppServerTranscriptFailure::Canary(CanaryCollectionFailure::StdoutLimit)
    );
    // A correctly shaped reply with an incorrect permission outcome stays data;
    // the separate matrix evaluator must still reject it.
    let mut inner = canary();
    inner.results[0].read = CanaryReadObservation::Denied {
        stage: CanaryReadStage::Open,
        reason: CanaryDenial::Eperm,
    };
    let mut v = command();
    v["result"]["stdout"] = json!(String::from_utf8(line(&inner)).unwrap());
    let mut p = awaiting_command();
    p.push_stdout(&line(&v)).unwrap();
    let result = p.finish(terminal()).unwrap();
    assert_eq!(result.restricted_reply().record().reply, inner);
    assert!(result.record().provenance_unverified && !result.record().execution_available);
}

#[test]
fn pinned_local_schemas_support_the_narrow_fields_without_claiming_upstream_strictness() {
    for (bytes, sha, required) in [
        (
            include_bytes!(
                "../tests/fixtures/codex-0.153.4-qualification-transcript/InitializeResponse.json"
            )
            .as_slice(),
            "62ad689c2cb6379913c1d72749cfd8de5089d35760214123518eb92eef11acc9",
            vec!["codexHome", "platformFamily", "platformOs", "userAgent"],
        ),
        (
            include_bytes!(
                "../tests/fixtures/codex-0.153.4-qualification-transcript/JSONRPCResponse.json"
            )
            .as_slice(),
            "4796738c04c74288213a08fb8d820c7b4df19e0977cdcd35b65ffcb43cfc93ab",
            vec!["id", "result"],
        ),
        (
            include_bytes!(
                "../tests/fixtures/codex-0.153.4-qualification/CommandExecResponse.json"
            )
            .as_slice(),
            "dec52d187121e8dd48124b47a4a8d8428ef3717b98b9200345bb404f73b62c9d",
            vec!["exitCode", "stderr", "stdout"],
        ),
    ] {
        assert_eq!(hash(bytes), sha);
        let schema: Value = serde_json::from_slice(bytes).unwrap();
        assert_eq!(schema["required"], json!(required));
        assert_ne!(schema["additionalProperties"], false);
    }
}
