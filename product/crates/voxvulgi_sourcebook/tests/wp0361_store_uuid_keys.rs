//! WP-0361 (lead decision mt03-budget-uuid, spike 8): every by-id library_item read of
//! voxvulgi_sourcebook finds rows keyed by text (a new profile) and by the UUID value (a migrated
//! profile), on the pinned SurrealDB 4.0.1 server.

mod support;

use serde_json::json;
use support::Store;
use voxvulgi_kernel::StorePort;
use voxvulgi_sourcebook::{find, gallery_plans as gp, repair, tags};

#[test]
fn wp0361_library_reads_find_text_and_uuid_keys() {
    let store = Store::start();
    let (text, uuid) = ("11111111-1111-4111-8111-111111111111", "22222222-2222-4222-8222-222222222222");
    store.lib(text, 1, "m/a.jpg", false);
    store.lib(uuid, 2, "m/b.jpg", true);
    store.lib("plain-id", 3, "m/c.mkv", false);
    let ids: Vec<String> = [text, uuid, "plain-id", "33333333-3333-4333-8333-333333333333"].iter().map(|s| s.to_string()).collect();
    // The id as sent (a uuid value over the RPC) misses the row keyed by the uuid's text.
    let old = store.sql("SELECT VALUE vv_id FROM $ids.map(|$i| type::record('library_item', $i)) WHERE vv_id != NONE;", json!({"ids": ids}));
    assert_eq!(old[0].as_array().unwrap().len(), 2, "{old:?}");
    let (rows, _) = gp::rows_by_ids(&store, &ids).unwrap();
    let mut found: Vec<(String, i64)> = rows.iter().map(|r| (r.id.clone(), r.created_at_ms)).collect();
    found.sort();
    assert_eq!(found, [("11111111-1111-4111-8111-111111111111".to_owned(), 1), ("22222222-2222-4222-8222-222222222222".to_owned(), 2), ("plain-id".to_owned(), 3)]);
    for sql in [find::CREATED_SQL, repair::ITEMS_PRESENT_SQL] {
        let answer = store.read(sql, json!({"ids": ids})).unwrap();
        assert_eq!(answer[0].as_array().unwrap().len(), 3, "{sql}: {answer:?}");
    }
    // A tag's available count reads both forms too.
    store.sql("CREATE library_item_tag CONTENT {tag_id: 't1', item_id: $a}; CREATE library_item_tag CONTENT {tag_id: 't1', item_id: $b};", json!({"a": text, "b": uuid}));
    let counts = store.read(&tags::counts_sql(1), json!({"t0": "t1"})).unwrap();
    assert_eq!(counts[1][0]["count"], 2, "{counts:?}");
}
