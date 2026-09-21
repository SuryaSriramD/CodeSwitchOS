use super::*;
use serde_json::json;

const KEY: [u8; 32] = [91; 32];

// Preserve the original full-row query as an independent oracle for deferred payload fetching.
fn original_query(
    store: &Store,
    project: &str,
    kind: Option<&str>,
    query: &str,
    limit: usize,
) -> Vec<EventRecord> {
    let literal = query
        .split_whitespace()
        .map(|word| format!("\"{}\"", word.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" AND ");
    if literal.is_empty() {
        return Vec::new();
    }
    let connection = store.lock().unwrap();
    let mut statement = connection.prepare(
        "SELECT e.sequence, e.event_id, e.project_id, e.kind, e.payload_json, e.recorded_at FROM event_search JOIN events e ON e.sequence = event_search.rowid WHERE event_search MATCH ?1 AND e.project_id = ?2 AND (?3 IS NULL OR e.kind = ?3) ORDER BY bm25(event_search), e.sequence DESC LIMIT ?4",
    ).unwrap();
    let rows = statement
        .query_map(params![literal, project, kind, limit.min(1_000)], event_row)
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    rows
}

fn commit_events(store: &Store, events: &[NewEvent]) {
    for (index, batch) in events.chunks(1_000).enumerate() {
        store
            .commit(
                "ranking-fixture",
                index as u64,
                &format!("ranking-batch-{index}"),
                &json!({"batch":index}),
                batch,
            )
            .unwrap();
    }
}

fn assert_original(
    store: &Store,
    project: &str,
    kind: Option<&str>,
    query: &str,
    limit: usize,
) -> Vec<EventRecord> {
    let expected = original_query(store, project, kind, query, limit);
    let actual = match kind {
        Some(kind) => store.search_kind(project, kind, query, limit),
        None => store.search(project, query, limit),
    }
    .unwrap();
    assert_eq!(
        actual, expected,
        "project={project} kind={kind:?} query={query:?} limit={limit}"
    );
    actual
}

#[test]
fn ranked_search_preserves_full_rows_across_frequency_length_and_scope() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("ranking.db"), &KEY).unwrap();
    let events = vec![
        NewEvent::new(
            "selected",
            "evidence",
            json!({"body":"needle ".repeat(20),"nested":{"marker":1}}),
        ),
        NewEvent::new(
            "selected",
            "evidence",
            json!({"body":"needle","nested":{"marker":2}}),
        ),
        NewEvent::new(
            "selected",
            "evidence",
            json!({"body":format!("needle {}", "padding ".repeat(400)),"nested":{"marker":3}}),
        ),
        NewEvent::new(
            "selected",
            "evidence",
            json!({"body":"unrelated","nested":{"marker":4}}),
        ),
        NewEvent::new(
            "foreign",
            "evidence",
            json!({"body":"needle ".repeat(30),"nested":{"marker":5}}),
        ),
        NewEvent::new(
            "selected",
            "nativeResult",
            json!({"body":"needle ".repeat(30),"nested":{"marker":6}}),
        ),
    ];
    commit_events(&store, &events);
    for project in ["selected", "foreign", "absent"] {
        for kind in [
            None,
            Some("evidence"),
            Some("nativeResult"),
            Some("missing"),
        ] {
            for limit in [0, 1, 2, 100] {
                assert_original(&store, project, kind, "needle", limit);
            }
        }
    }
    let ranked = assert_original(&store, "selected", Some("evidence"), "needle", 100);
    assert_eq!(ranked.len(), 3);
    assert_eq!(ranked[0].payload, events[0].payload);
    assert_eq!(ranked[2].payload, events[2].payload);
    assert!(ranked
        .windows(2)
        .any(|pair| pair[0].sequence < pair[1].sequence));
    assert!(assert_original(&store, "selected", None, "needle", 100)
        .iter()
        .any(|event| event.kind == "nativeResult"));
}

#[test]
fn ranked_search_keeps_literal_multiterm_unicode_and_empty_query_semantics() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("literal.db"), &KEY).unwrap();
    let events = vec![
        NewEvent::new(
            "selected",
            "evidence",
            json!({"body":"café 雪 alpha beta", "exact":[1,true,null]}),
        ),
        NewEvent::new(
            "selected",
            "evidence",
            json!({"body":"alpha OR beta", "exact":[2,false,null]}),
        ),
        NewEvent::new(
            "selected",
            "evidence",
            json!({"body":"alpha only", "exact":[3,true,null]}),
        ),
        NewEvent::new(
            "selected",
            "nativeResult",
            json!({"body":"café 雪 alpha beta", "exact":[4,false,null]}),
        ),
        NewEvent::new(
            "foreign",
            "evidence",
            json!({"body":"café 雪 alpha OR beta", "exact":[5,true,null]}),
        ),
    ];
    commit_events(&store, &events);
    for query in [
        "café 雪",
        "alpha beta",
        "alpha OR beta",
        "\"alpha\" beta",
        "absentword",
        "",
        " \t\n ",
    ] {
        for kind in [None, Some("evidence"), Some("nativeResult")] {
            for limit in [0, 1, 100] {
                assert_original(&store, "selected", kind, query, limit);
            }
        }
    }
    let unicode = assert_original(&store, "selected", Some("evidence"), "café 雪", 100);
    assert_eq!(unicode.len(), 1);
    assert_eq!(unicode[0].payload, events[0].payload);
    let literal_or = assert_original(&store, "selected", Some("evidence"), "alpha OR beta", 100);
    assert_eq!(literal_or.len(), 1);
    assert_eq!(literal_or[0].payload, events[1].payload);
    assert!(assert_original(&store, "selected", None, "absentword", 100).is_empty());
}

#[test]
fn ranked_search_caps_after_scope_filters_and_orders_equal_ranks_by_descending_sequence() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("limits.db"), &KEY).unwrap();
    let payload = json!({"body":"equalrank", "nested":{"original":[1,2,3]}});
    let mut events: Vec<_> = (0..1_005)
        .map(|_| NewEvent::new("selected", "evidence", payload.clone()))
        .collect();
    events.extend((0..5).map(|_| NewEvent::new("selected", "nativeResult", payload.clone())));
    events.extend((0..7).map(|_| NewEvent::new("foreign", "evidence", payload.clone())));
    commit_events(&store, &events);
    for kind in [None, Some("evidence")] {
        for limit in [0, 1, 3, 999, 1_000, 1_001, usize::MAX] {
            let rows = assert_original(&store, "selected", kind, "equalrank", limit);
            assert_eq!(rows.len(), limit.min(1_000));
            assert!(rows
                .windows(2)
                .all(|pair| pair[0].sequence > pair[1].sequence));
            assert!(rows
                .iter()
                .all(|row| row.project_id == "selected" && row.payload == payload));
            if kind.is_some() {
                assert!(rows.iter().all(|row| row.kind == "evidence"));
                if let Some(first) = rows.first() {
                    assert_eq!(first.sequence, 1_005);
                }
            } else if let Some(first) = rows.first() {
                assert_eq!(first.sequence, 1_010);
            }
        }
    }
}
