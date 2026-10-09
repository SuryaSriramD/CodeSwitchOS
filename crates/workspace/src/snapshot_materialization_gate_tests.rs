use super::*;

struct Fence {
    entered: Cell<usize>,
    held: Cell<bool>,
    fail_at: Option<usize>,
    writes: Cell<usize>,
    fail_write: Option<usize>,
}
impl Fence {
    fn new(fail_at: Option<usize>, fail_write: Option<usize>) -> Self {
        Self {
            entered: Cell::new(0),
            held: Cell::new(false),
            fail_at,
            writes: Cell::new(0),
            fail_write,
        }
    }
}
struct Guard<'a>(&'a Cell<bool>);
impl SnapshotMutationGuard for Guard<'_> {}
impl Drop for Guard<'_> {
    fn drop(&mut self) {
        assert!(self.0.replace(false));
    }
}
impl SnapshotMutationGate for Fence {
    fn enter(&self, kind: SnapshotMutationKind) -> Result<Box<dyn SnapshotMutationGuard + '_>> {
        assert!(!self.held.get(), "nested mutation guard");
        let n = self.entered.get() + 1;
        self.entered.set(n);
        if self.fail_at == Some(n) {
            return Err(Error::ReconciliationRequired);
        }
        if kind == SnapshotMutationKind::WriteChunk {
            let n = self.writes.get() + 1;
            self.writes.set(n);
            if self.fail_write == Some(n) {
                return Err(Error::ReconciliationRequired);
            }
        }
        self.held.set(true);
        Ok(Box::new(Guard(&self.held)))
    }
}

#[test]
fn refusal_before_first_effect_consumes_attempt_without_creating_destination() {
    let f = Fixture::new();
    let mut owner = f.owner();
    let gate = Fence::new(Some(1), None);
    let input = snapshot(&[("one", b"retained data", false)]);
    assert!(owner
        .materialize_with_gate(&input, &options(), &gate)
        .is_err());
    assert!(!f.destination().exists());
    assert!(!owner.retention().mutation_attempted);
    assert!(owner.retention().attempted);
    assert!(owner.materialize(&input, &options()).is_err());
    assert!(owner.observation().is_none());
    assert!(!gate.held.get());
}

#[test]
fn revocation_between_chunks_keeps_original_partial_file_and_refuses_replay() {
    let f = Fixture::new();
    let input = snapshot(&[("large", &vec![19; CHUNK * 4], false)]);
    let mut owner = f.owner();
    let gate = Fence::new(None, Some(2));
    assert!(owner
        .materialize_with_gate(&input, &options(), &gate)
        .is_err());
    assert_eq!(
        fs::read(f.destination().join("large")).unwrap(),
        vec![19; CHUNK]
    );
    assert_eq!(gate.writes.get(), 2);
    assert!(owner.retention().root_held && owner.retention().partial_file_held);
    assert!(owner.observation().is_none());
    assert!(owner
        .materialize_with_gate(&input, &options(), &Fence::new(None, None))
        .is_err());
    assert_eq!(
        fs::metadata(f.destination().join("large")).unwrap().len(),
        CHUNK as u64
    );
    assert!(!gate.held.get());
}

#[test]
fn successful_guarded_copy_has_exact_baseline_and_every_mutation_releases_its_guard() {
    let f = Fixture::new();
    let input = snapshot(&[("nested/one", b"one", false), ("tool", b"tool", true)]);
    let mut owner = f.owner();
    let gate = Fence::new(None, None);
    let observed = owner
        .materialize_with_gate(&input, &options(), &gate)
        .unwrap()
        .clone();
    assert!(!observed.execution_available);
    assert!(gate.entered.get() > observed.file_count);
    assert!(gate.writes.get() >= observed.file_count);
    assert!(!gate.held.get());
    owner.verify(&input, &options()).unwrap();
    reopen_baseline(&input, &f.destination()).unwrap();
}

#[test]
fn encoder_cannot_retry_original_refused_output_after_gate_temporarily_reopens() {
    let f = Fixture::new();
    let file_path = f.parent.join("output");
    let mut file = File::create(&file_path).unwrap();
    let control = Control::new(&options()).unwrap();
    let gate = Fence::new(None, Some(1));
    let mut accounting = Accounting {
        block: 4096,
        estimate: 65536,
        ..Default::default()
    };
    let mut output = Output {
        file: &mut file,
        control: &control,
        gate: Some(&gate),
        failed: false,
        account: &mut accounting,
        policy: SnapshotMaterializationPolicy::default(),
        size: 0,
        digest: Sha256::new(),
    };
    assert!(output.write_all(b"never retained").is_err());
    assert!(output.write_all(b"no retry").is_err());
    assert!(output.flush().is_err());
    assert_eq!(gate.writes.get(), 1);
    assert_eq!(fs::metadata(file_path).unwrap().len(), 0);
}

#[test]
fn panic_during_encoder_write_keeps_unwind_drop_from_retrying_the_original_stream() {
    struct PanicOnce(Cell<usize>);
    impl SnapshotMutationGate for PanicOnce {
        fn enter(&self, _: SnapshotMutationKind) -> Result<Box<dyn SnapshotMutationGuard + '_>> {
            let n = self.0.get() + 1;
            self.0.set(n);
            if n == 1 {
                panic!("injected mutation admission unwind");
            }
            Err(Error::Integrity)
        }
    }
    let f = Fixture::new();
    let path = f.parent.join("compressed");
    let mut file = File::create(&path).unwrap();
    let control = Control::new(&options()).unwrap();
    let gate = PanicOnce(Cell::new(0));
    let mut accounting = Accounting {
        block: 4096,
        estimate: 1024 * 1024,
        ..Default::default()
    };
    let mut output = Output {
        file: &mut file,
        control: &control,
        gate: Some(&gate),
        failed: false,
        account: &mut accounting,
        policy: SnapshotMaterializationPolicy::default(),
        size: 0,
        digest: Sha256::new(),
    };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut encoder = ZlibEncoder::new(&mut output, Compression::none());
        encoder.write_all(&vec![17; CHUNK * 4]).unwrap();
        encoder.finish().unwrap();
    }));
    assert!(result.is_err());
    assert!(output.failed);
    assert!(output.write_all(b"no later replay").is_err());
    assert_eq!(gate.0.get(), 1);
    assert_eq!(fs::metadata(path).unwrap().len(), 0);
}
