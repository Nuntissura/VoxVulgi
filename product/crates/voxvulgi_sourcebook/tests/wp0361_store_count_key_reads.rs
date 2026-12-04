//! WP-0361 (decision plan-statements): the count and record-key reads of voxvulgi_subjects that
//! `gallery_plans::plan_statements()` leaves out (it lists page plans only) get their own EXPLAIN
//! proof on the pinned SurrealDB 4.0.1 server, with the subject schema and the engine's own index
//! definitions of the archiver tables: book counts run as IndexCountScan; the member reads use
//! `idx_vv_playlist_subscription` and `idx_vv_provider_members`; provider metadata and library
//! rows are record-key point reads; none of them is a TableScan.

mod support;

use std::path::Path;

use serde_json::{json, Value};
use support::{id, Store};
use voxvulgi_sourcebook::gallery_plans::{is_page_plan, plan_statements};
use voxvulgi_subjects::archiver::{members_request, metadata_key, LIBRARY_ROWS_SQL, METADATA_BY_KEY_SQL, PROVIDER_ITEMS_SQL};
use voxvulgi_subjects::reads::{items_count_sql, BOOK_COUNTS_SQL};

/// The engine bootstrap's index definitions of `tables` (read from its source, as the host's
/// store harness does).
fn engine_indexes(tables: &[&str]) -> Vec<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../engine/src/surreal_desktop_bootstrap.rs");
    let text = std::fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
    let block = &text[text.find("const INDEXES: [(&str, &str, &str); ").unwrap()..];
    let block = &block[block.find("= [").unwrap() + 3..block.find("\n];").unwrap()];
    block.lines().map(str::trim).filter(|l| l.starts_with("(\"")).filter_map(|line| {
        let parts: Vec<&str> = line.trim_start_matches('(').trim_end_matches("),").split("\", \"").map(|p| p.trim_matches('"')).collect();
        tables.contains(&parts[1]).then(|| format!("DEFINE INDEX IF NOT EXISTS {} ON {} FIELDS {};", parts[0], parts[1], parts[2]))
    }).collect()
}

/// The plan of the last statement of `sql` with ` EXPLAIN` appended (LET lines run first).
fn explain(store: &Store, sql: &str, params: Value) -> String {
    let mut lines: Vec<String> = sql.lines().map(str::to_owned).collect();
    let last = lines.pop().unwrap();
    lines.push(format!("{} EXPLAIN;", last.trim().trim_end_matches(';')));
    let text = store.sql(&lines.join("\n"), params).pop().unwrap().to_string();
    println!("{last}\n  {text}");
    text
}

#[test]
fn wp0361_count_and_key_reads_use_indexes() {
    let store = Store::start();
    let indexes = engine_indexes(&["media_source_membership", "provider_subscription_item", "media_provider_metadata"]);
    for name in ["idx_vv_playlist_subscription", "idx_vv_provider_members", "idx_vv_provider_metadata_source"] {
        assert!(indexes.iter().any(|i| i.contains(&format!(" {name} "))), "{name}: {indexes:?}");
    }
    for statement in &indexes {
        store.sql(statement, json!({}));
    }
    let (s, sub) = (id(1), id(9));
    let book = |item: &str, in_book: bool, hidden: bool, basis: &str| json!({"id": format!("{s}.{item}"), "subject_id": s, "item_id": item,
        "in_book": in_book, "hidden_in_book": hidden, "when_basis": basis, "book_when_ms": 5, "basis": {"sources": [], "group_sources": [], "added": in_book}});
    store.insert("sb_book_item", &[book("i1", true, false, "download"), book("i2", true, true, "upload"), book("i3", false, false, "download"), book("i4", true, false, "upload")]);
    store.insert("media_source_membership", &(0..3).map(|i| json!({"source_subscription_id": sub, "source_kind": "youtube", "service": "youtube", "media_id": format!("v{i}")})).collect::<Vec<_>>());
    store.insert("provider_subscription_item", &[json!({"service": "youtube", "subscription_id": sub, "media_id": "v1", "published_at_ms": 77})]);
    store.insert("media_provider_metadata", &[json!({"id": metadata_key("youtube", "v0"), "service": "youtube", "media_id": "v0", "published_at_ms": 66})]);

    // Book counts: IndexCountScan for the shown items (the plan statement), never a TableScan.
    for (i, statement) in BOOK_COUNTS_SQL.lines().enumerate() {
        let plan = explain(&store, statement, json!({"s": s}));
        assert!(!plan.contains("TableScan"), "{statement}\n{plan}");
        if i == 0 {
            assert!(plan.contains("IndexCountScan"), "{statement}\n{plan}");
        }
    }
    let counts = store.sql(BOOK_COUNTS_SQL, json!({"s": s}));
    assert_eq!(counts.iter().map(|c| c[0]["count"].as_u64().unwrap_or(0)).collect::<Vec<_>>(), [2, 1, 1]);
    let plan = explain(&store, items_count_sql(1).trim(), json!({"s0": s}));
    assert!(plan.contains("IndexCountScan") && !plan.contains("TableScan"), "{plan}");
    // Members of a subscription: idx_vv_playlist_subscription for both id forms.
    let (members_sql, params) = members_request(&sub);
    let plan = explain(&store, &members_sql, params);
    assert!(plan.contains("idx_vv_playlist_subscription") && !plan.contains("TableScan"), "{plan}");
    // Provider items: one equality per id form through idx_vv_provider_members.
    let lines: Vec<&str> = PROVIDER_ITEMS_SQL.lines().collect();
    for select in &lines[1..] {
        let plan = explain(&store, &format!("{}\n{select}", lines[0]), json!({"sid": sub, "svc": "youtube"}));
        assert!(plan.contains("idx_vv_provider_members") && !plan.contains("TableScan"), "{select}\n{plan}");
    }
    // Provider metadata by record key (the engine's typed_text_key) and library rows by key.
    let plan = explain(&store, METADATA_BY_KEY_SQL, json!({"keys": [metadata_key("youtube", "v0"), metadata_key("youtube", "v1")]}));
    assert!(!plan.contains("TableScan") && !plan.contains("IndexScan"), "a point read: {plan}");
    let dated = store.sql(METADATA_BY_KEY_SQL, json!({"keys": [metadata_key("youtube", "v0")]}));
    assert_eq!(dated[0], json!([["youtube", "v0", 66]]));
    for select in LIBRARY_ROWS_SQL.lines() {
        let plan = explain(&store, select, json!({"u": [id(7)], "t": ["plain-id"]}));
        assert!(!plan.contains("TableScan"), "{select}\n{plan}");
    }
    // plan_statements() lists page plans only; exactly these reads are left to this test.
    assert!(plan_statements().iter().all(|(plan, _, _)| !matches!(*plan, "book_counts" | "members" | "metadata_by_key")));
    let left: Vec<&str> = voxvulgi_subjects::book_plans::plan_statements().into_iter().map(|(plan, _)| plan).filter(|p| !is_page_plan(p)).collect();
    assert_eq!(left, ["book_counts", "members", "metadata_by_key"]);
}
