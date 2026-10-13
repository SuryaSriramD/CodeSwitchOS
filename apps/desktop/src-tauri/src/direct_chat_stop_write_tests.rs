//! Actual local protocol processes and the ordinary signed-policy write path.
//! Stop is injected by the real reply/context callback after the loop check;
//! no accepting provider qualification or extra settlement proof is supplied.
use super::*;
use std::cell::RefCell;

#[test]
fn codex_stop_after_reply_retrieval_sends_no_positive_answer() {
    for mode in ["approval", "question"] {
        let fixture = Fixture::with_provider_current(mode);
        let stop = AtomicBool::new(false);
        let queued = RefCell::new(Vec::new());
        let mut written = 0;
        let mut retrieved = 0;
        let outcome = provider::run_codex(
            &fixture.service.tools,
            &fixture.root,
            "Original reply Stop race",
            None,
            &stop,
            |effect| {
                match effect {
                    provider::Effect::Request(request) => {
                        let reply = if mode == "approval" {
                            provider::RequestReply::Approval {
                                decision: provider::ApprovalDecision::ApproveOnce,
                            }
                        } else {
                            provider::RequestReply::Questions {
                                answers: BTreeMap::from([("database".into(), "SQLite".into())]),
                            }
                        };
                        queued.borrow_mut().push((request.id, reply));
                    }
                    provider::Effect::RequestWritten(_) => written += 1,
                    _ => {}
                }
                Ok(())
            },
            || {
                let replies = std::mem::take(&mut *queued.borrow_mut());
                if !replies.is_empty() {
                    assert!(!stop.load(Ordering::Acquire));
                    retrieved += 1;
                    stop.store(true, Ordering::Release);
                }
                Ok(replies)
            },
            |_, _| panic!("Stop race does not authorize a project tool"),
            || Ok(None),
        )
        .unwrap();
        assert_eq!(retrieved, 1, "{mode}");
        assert_eq!(written, 0, "no original answer bytes were acknowledged");
        assert!(!fixture.root.join("answer.json").exists());
        // The unchanged exact turn interrupt + empty command listing and
        // physical final drain supply this fixture's cleanup, not Stop itself.
        assert!(outcome.stopped && outcome.settled, "{:?}", outcome.error);
        assert!(!outcome.completed);
        assert_eq!(fs::read_to_string(fixture.root.join("calls")).unwrap(), "x");
    }
}

#[test]
fn codex_stop_after_context_retrieval_sends_no_steering_frame() {
    let fixture = Fixture::with_provider_current("boundary");
    fs::write(fixture.root.join("release-boundary"), b"fixture ready").unwrap();
    let stop = AtomicBool::new(false);
    let mut retrieved = 0;
    let mut delivered = 0;
    let outcome = provider::run_codex(
        &fixture.service.tools,
        &fixture.root,
        "Original context Stop race",
        None,
        &stop,
        |effect| {
            if matches!(effect, provider::Effect::ContextDelivery { .. }) {
                delivered += 1;
            }
            Ok(())
        },
        || Ok(vec![]),
        |_, _| panic!("Stop race does not authorize a project tool"),
        || {
            assert!(!stop.load(Ordering::Acquire));
            retrieved += 1;
            stop.store(true, Ordering::Release);
            Ok(Some(provider::ContextUpdate {
                manifest_id: Uuid::new_v4(),
                text: "Original scoped fixture reference".into(),
            }))
        },
    )
    .unwrap();
    assert_eq!(retrieved, 1);
    assert_eq!(delivered, 0);
    assert!(!fixture.root.join("steer.json").exists());
    assert!(outcome.stopped && outcome.settled, "{:?}", outcome.error);
    assert!(!outcome.completed);
    assert_eq!(fs::read_to_string(fixture.root.join("calls")).unwrap(), "x");
}
