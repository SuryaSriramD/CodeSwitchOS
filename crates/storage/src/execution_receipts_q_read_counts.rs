//! Test-only counts at the two exact Q lookup sites affected by local reuse.
//! These count helper lookups, not recursive SQL or cryptographic operations.
use std::{cell::RefCell, collections::BTreeMap};

thread_local! {
    static READS: RefCell<Option<BTreeMap<String, usize>>> = const { RefCell::new(None) };
}

pub(crate) fn record(command: &str) {
    READS.with(|reads| {
        if let Some(reads) = reads.borrow_mut().as_mut() {
            *reads.entry(command.to_owned()).or_default() += 1;
        }
    });
}

pub(crate) fn capture<T>(read: impl FnOnce() -> T) -> (T, BTreeMap<String, usize>) {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            READS.with(|reads| *reads.borrow_mut() = None);
        }
    }
    READS.with(|reads| {
        let mut reads = reads.borrow_mut();
        assert!(reads.is_none(), "nested Q read counter");
        *reads = Some(BTreeMap::new());
    });
    let _reset = Reset;
    let result = read();
    let counts = READS.with(|reads| reads.borrow_mut().take().unwrap());
    (result, counts)
}
