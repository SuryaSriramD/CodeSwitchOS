use super::*;
#[test]
fn repeated_retained_tree_reads_spend_original_budget_before_decoding_again() {
    let dir = tempfile::tempdir().unwrap();
    let key = [79; 32];
    let store = Store::open(dir.path().join("pages.db"), &key).unwrap();
    let epoch = Uuid::new_v4();
    let manifest = "b".repeat(64);
    let (root, metadata) = {
        let c = store.lock().unwrap();
        let mut producer = Pages::new(&c, epoch, &manifest);
        let root = producer
            .set(&None, TreeKind::Scopes, "a".into(), EntryValue::Count(1))
            .unwrap();
        (root, producer.records().unwrap().pop().unwrap())
    };
    store
        .commit_with_inventory(
            &metadata.key,
            0,
            &metadata.command,
            &metadata.value,
            &[],
            &[],
            &[],
            &metadata.inventory,
        )
        .unwrap();
    let _dispatch = store.dispatch_guard().unwrap();
    let c = store.lock().unwrap();
    let before = c.total_changes();
    let mut exact_cost = 0usize;
    authenticated_page_value(&c, &key, &metadata.key, &metadata.command, &mut |n| {
        exact_cost = exact_cost.checked_add(n).unwrap();
        Ok(())
    })
    .unwrap();
    assert!(exact_cost > 0);
    let remaining = std::cell::Cell::new(exact_cost);
    let calls = std::cell::Cell::new(0usize);
    let reader = |name: &str, command: &str| {
        calls.set(calls.get() + 1);
        authenticated_page_value(&c, &key, name, command, &mut |n| {
            remaining.set(remaining.get().checked_sub(n).ok_or(Error::InvalidInput)?);
            Ok(())
        })
    };
    let pages = Pages::with_reader(&c, epoch, &manifest, &reader);
    assert!(matches!(
        pages.get(&root, TreeKind::Scopes, "a").unwrap(),
        Some(EntryValue::Count(1))
    ));
    assert_eq!(remaining.get(), 0);
    assert!(matches!(
        pages.get(&root, TreeKind::Scopes, "a"),
        Err(Error::InvalidInput)
    ));
    assert_eq!(calls.get(), 2);
    assert_eq!(c.total_changes(), before);
}
