//! WP-0361 (lead decision mt03-budget-uuid, spike 8): the restore ladder's identity reads find
//! library rows, download lineage and source identities whether the item id is a text key (a new
//! profile) or a UUID value (a migrated profile), with IN lists of at most 32 ids, on the pinned
//! SurrealDB 4.0.1 server.

#[path = "../../voxvulgi_sourcebook/tests/support/store.rs"]
mod store;

use std::collections::HashMap;

use serde_json::json;
use store::Store;
use voxvulgi_restore::ladder::{read_gone_identities, read_identities};

#[test]
fn wp0361_identity_reads_find_text_and_uuid_ids() {
    let store = Store::start();
    // 40 migrated items (uuid keys and uuid library_item_id values: more than one IN list of 32)
    // and 3 new ones (text keys).
    let mut ids = Vec::new();
    for i in 0..43u32 {
        let id = format!("{i:08x}-1111-4111-8111-111111111111");
        let migrated = i < 40;
        store.lib(&id, i64::from(i), &format!("m/{i}.mkv"), migrated);
        let item = Store::form(migrated);
        store.sql(&format!(
            "CREATE type::record('media_source_identity', $key) CONTENT {{service: 'youtube', media_id: $m, library_item_id: {item}}} RETURN NONE;\n\
             CREATE type::record('library_download_lineage', {item}) CONTENT {{item_id: {item}, service: 'youtube'}} RETURN NONE;"),
            json!({"key": format!("youtube__v{i}"), "m": format!("v{i}"), "id": id}));
        ids.push(id);
    }
    let found = read_identities(&store, &ids).unwrap();
    assert_eq!(found.len(), 43, "every item found");
    for (i, id) in ids.iter().enumerate() {
        let identity = &found[id].0;
        assert_eq!((identity.service.as_deref(), identity.media_id.clone()), (Some("youtube"), Some(format!("v{i}"))), "{id}");
        assert_eq!(identity.created_at_ms, i as i64);
    }
    // Items whose library row is gone keep their source identity (both forms).
    let gone = read_gone_identities(&store, &ids, &HashMap::new()).unwrap();
    assert!(ids.iter().enumerate().all(|(i, id)| gone[id].media_id == Some(format!("v{i}"))));
}
