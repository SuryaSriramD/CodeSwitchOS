//! Genuine local process reads and original Send custody; fixture runtime
//! qualification is synthetic. These tests create no provider or network call.
use super::*;
fn input_sent() -> Fixture {
    let mut f = Fixture::new(ChargeExposure::SubscriptionOnly, "none");
    f.ready();
    assert_eq!(f.admit().unwrap(), OrdinaryStartupProgress::InputHeld);
    let deadline = Instant::now() + Duration::from_secs(3);
    while f.write().unwrap() != OrdinaryStartupProgress::InputSent {
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    f
}
fn capture(f: &mut Fixture) -> NativeOrdinaryOutputBatch {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(batch) = f
            .service
            .capture_ordinary_history_startup_output(&f.session, &mut f.owner)
            .unwrap()
        {
            return batch;
        }
        assert!(
            Instant::now() < deadline,
            "original local output did not arrive"
        );
        thread::sleep(Duration::from_millis(1));
    }
}
#[test]
fn actual_consumed_batch_survives_lost_ack_and_raw_reader_cannot_poll_past_it() {
    let mut f = input_sent();
    let first = capture(&mut f);
    assert_eq!(first.original(), f.owner.identity());
    assert_eq!(first.sequence(), 1);
    assert!(!first.output().chunks.is_empty());
    let original = first.output() as *const OrdinaryStartupOutput;
    let bytes: Vec<_> = first
        .output()
        .chunks
        .iter()
        .flat_map(|chunk| chunk.bytes.iter().copied())
        .collect();
    assert!(!bytes.is_empty());
    assert!(first.retained_bytes() >= bytes.len());
    assert!(f
        .service
        .ordinary_history_startup_output(&f.session, &mut f.owner)
        .is_err());
    drop(first); // Simulated lost outward acknowledgment; native Send retains it.
    let recovered = capture(&mut f);
    assert_eq!(recovered.output() as *const OrdinaryStartupOutput, original);
    assert_eq!(recovered.sequence(), 1);
    assert_eq!(
        recovered
            .output()
            .chunks
            .iter()
            .flat_map(|chunk| chunk.bytes.iter().copied())
            .collect::<Vec<_>>(),
        bytes
    );
    f.assert_held();
}
#[test]
fn only_the_same_live_batch_can_prepare_original_bookkeeping() {
    let mut f = input_sent();
    let batch = capture(&mut f);
    let foreign = input_sent();
    assert!(foreign
        .service
        .prepare_ordinary_history_output_observation(
            &foreign.session,
            &foreign.owner,
            &batch,
            OrdinarySendBookkeeping::None
        )
        .is_err());
    f.service
        .prepare_ordinary_history_output_observation(
            &f.session,
            &f.owner,
            &batch,
            OrdinarySendBookkeeping::None,
        )
        .unwrap();
    f.owner.cancellation_control().request_stop();
    f.service
        .stop_ordinary_history_startup(&mut f.owner)
        .unwrap();
    let repeated = capture(&mut f);
    assert!(std::ptr::eq(repeated.output(), batch.output()));
    // A native Stop does not turn consumed bytes into a new batch or a writer release.
    assert_eq!(repeated.sequence(), 1);
    f.assert_held();
}
