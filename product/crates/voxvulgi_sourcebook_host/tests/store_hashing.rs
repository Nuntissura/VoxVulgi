//! WP-0364 picture hashing on the pinned server (A18, A19): item.hash lines in chunks of at most
//! 200, gallery rows carry the scrape id, the upkeep status counts hashed pictures.

mod store_harness;

use serde_json::{json, Value};
use store_harness::{call, insert, item, op, picture, run_to_end, sha256_hex, Rig};
use voxvulgi_kernel::EntryKind;

#[test]
fn wp0364_hashing_writes_chunks() {
    let rig = Rig::memory("hashing");
    let (host, _) = rig.host();
    let mut rows: Vec<Value> = Vec::new();
    let mut hashes = std::collections::BTreeMap::new();
    for i in 0..450 {
        let bytes = format!("fixture picture {i}").into_bytes();
        let (_, row) = picture(&rig, &format!("pic-{i:03}"), i, &bytes);
        hashes.insert(format!("pic-{i:03}"), sha256_hex(&bytes));
        rows.push(row);
    }
    rows.push(item("vid-1", 999, "D_media/vid-1.mkv", true));
    insert(&rig, "library_item", &rows);
    let run = run_to_end(&host, "sourcebook.pictures.hash", json!({"max_files": 300}), Some(&op()));
    assert_eq!(run["report"]["hashed"], 300, "{run}");
    assert!(run["report"]["mb_per_s"].as_f64().is_some());
    let run = run_to_end(&host, "sourcebook.pictures.hash", json!({}), Some(&op()));
    assert_eq!(run["report"]["hashed"], 150, "the next run hashes the rest");
    for (id, hash) in &hashes {
        assert_eq!(rig.sql("SELECT VALUE hash FROM ONLY type::record('sb_item', $id);", json!({"id": id}))[0], json!(hash), "{id}");
    }
    let saves = rig.traced("sourcebook_save");
    assert!(saves.iter().all(|t| t["items"].as_u64().unwrap() <= 200 && t["hold_ms"].as_u64().unwrap() < 250), "{saves:?}");
    let lines = host.journal().unwrap().lines_after(0, u64::MAX).unwrap();
    assert_eq!(lines.iter().filter(|l| l.kind == EntryKind::ItemHash).count(), 450);
    let traces = rig.traced("sourcebook_pictures_hash");
    assert_eq!(traces.len(), 2);
    assert!(!traces[0].to_string().contains("media"), "no path in the trace row");
    let upkeep = call(&host, "sourcebook.journal.status", json!({}), None).unwrap()["upkeep"].clone();
    assert_eq!((upkeep["pictures_hashed"].clone(), upkeep["pictures_total"].clone()), (json!(450), json!(450)), "{upkeep}");
    // Gallery rows carry scrape_id for hashed pictures, none for a video.
    let page = call(&host, "sourcebook.gallery.page", json!({"view": "all", "limit": 5}), None).unwrap();
    let first = &page["rows"][0];
    assert_eq!((first["id"].clone(), first["scrape_id"].clone()), (json!("vid-1"), Value::Null));
    assert_eq!(page["rows"][1]["scrape_id"], json!(hashes["pic-449"]));
    let full = call(&host, "sourcebook.gallery.rows", json!({"item_ids": ["pic-001"]}), None).unwrap();
    assert_eq!(full["rows"][0]["scrape_id"], json!(hashes["pic-001"]));
    let verify = call(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "{verify}");
}
