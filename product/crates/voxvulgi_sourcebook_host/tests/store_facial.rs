//! WP-0364 Facial folder on the pinned server (A21 to A24): the canonical set of the view walked
//! to its end (1,050 pictures, more than one page), hidden and videos left out, names are scrape
//! ids, a rerun places nothing.

mod store_harness;

use serde_json::{json, Value};
use store_harness::{call, insert, item, op, picture, run_to_end, sha256_hex, Rig};
use voxvulgi_sourcebook_host::ErrorCode;

#[test]
fn wp0364_facial_walks_full_view() {
    let rig = Rig::memory("facial");
    let (host, _) = rig.host();
    let mut rows: Vec<Value> = Vec::new();
    let mut expected = std::collections::BTreeSet::new();
    for i in 0..1_051 {
        let bytes = format!("facial picture {i}").into_bytes();
        let (_, row) = picture(&rig, &format!("f-{i:04}"), i, &bytes);
        if i != 7 {
            expected.insert(sha256_hex(&bytes));
        }
        rows.push(row);
    }
    rows.push(item("v-1", 5_000, "D_media/v-1.mkv", true));
    rows.push(item("v-2", 5_001, "D_media/v-2.mkv", true));
    insert(&rig, "library_item", &rows);
    call(&host, "sourcebook.item.hidden.set", json!({"item_ids": ["f-0007"], "hidden": true}), Some(&op())).unwrap();
    assert_eq!(call(&host, "sourcebook.facial.preview", json!({"view": "hidden"}), None).unwrap_err().message, "Hidden pictures are not sent to Facial.");
    let all = call(&host, "sourcebook.facial.preview", json!({"view": "all"}), None).unwrap();
    assert_eq!((all["pictures"].clone(), all["videos_left_out"].clone(), all["need_hashing"].clone(), all["over_limit"].clone()),
        (json!(1_050), json!(2), json!(1_050), json!(false)), "{all}");
    assert!(all["folder_id"].is_null());
    let run = run_to_end(&host, "sourcebook.facial.make", json!({"view": "pictures"}), Some(&op()));
    assert_eq!(run["state"], "done", "{run}");
    let report = &run["report"];
    assert_eq!((report["pictures"].clone(), report["placed_now"].clone(), report["linked"].clone()), (json!(1_050), json!(1_050), json!(1_050)), "{report}");
    let folder = std::path::PathBuf::from(report["folder_path"].as_str().unwrap());
    let names: std::collections::BTreeSet<String> = std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    let stems: std::collections::BTreeSet<String> = names.iter().map(|n| n.trim_end_matches(".jpg").to_owned()).collect();
    assert_eq!(stems, expected, "the folder holds exactly the view's pictures, named by scrape id");
    for name in names.iter().take(20) {
        assert_eq!(sha256_hex(&std::fs::read(folder.join(name)).unwrap()), name.trim_end_matches(".jpg"));
    }
    let folder_id = report["folder_id"].as_str().unwrap();
    let sorted: String = expected.iter().map(|h| format!("{h}\n")).collect();
    assert_eq!(folder_id, sha256_hex(sorted.as_bytes()), "folder id = SHA-256 of the sorted ids");
    let list = folder.parent().unwrap().join(format!("{folder_id}.json"));
    let list_bytes = std::fs::read(&list).unwrap();
    // The preview now names the same folder; a rerun places nothing and leaves the list.
    assert_eq!(call(&host, "sourcebook.facial.preview", json!({"view": "pictures"}), None).unwrap()["folder_id"], folder_id);
    let again = run_to_end(&host, "sourcebook.facial.make", json!({"view": "pictures"}), Some(&op()));
    assert_eq!((again["report"]["placed_now"].clone(), again["report"]["already"].clone()), (json!(0), json!(1_050)), "{again}");
    assert_eq!(std::fs::read(&list).unwrap(), list_bytes, "the list is written once");
    // One run at a time; the same operation with the same input is the same run.
    let traces = rig.traced("sourcebook_facial");
    assert_eq!(traces.len(), 2);
    assert!(!traces[0].to_string().contains(folder_id), "no folder path in the trace row");
    let view_two = call(&host, "sourcebook.facial.preview", json!({"view": "favourites", "favourite_ids": ["f-0001", "f-0002", "v-1"]}), None).unwrap();
    assert_eq!((view_two["pictures"].clone(), view_two["videos_left_out"].clone()), (json!(2), json!(1)));
    assert_ne!(view_two["folder_id"], json!(folder_id), "another set gives another folder");
    assert_eq!(call(&host, "sourcebook.facial.make", json!({"view": "hidden"}), Some(&op())).unwrap_err().code, ErrorCode::InvalidInput);
}
