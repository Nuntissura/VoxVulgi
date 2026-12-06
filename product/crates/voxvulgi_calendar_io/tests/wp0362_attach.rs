//! WP-0362 (VV-0362-TD-040, TD-041, TD-056; A26): a pasted picture through parts, stored once at
//! `<data root>/attachments/<3 hex>/<scrape id>.<type>`, the same bytes reused, refusals writing
//! nothing, the sweep removing only its own old staging names, links, Remove and Undo-by-state,
//! the 20-attachment limit; nothing is a library item.

mod support;

use serde_json::json;
use sha2::{Digest, Sha256};
use support::{define, op, sid, FakeHost};
use voxvulgi_calendar::attach::{attachment_path, encode_base64, read_part};
use voxvulgi_calendar::{CalendarHost, PART_BYTES};
use voxvulgi_calendar_io::dispatch;
use voxvulgi_kernel::CancelFlag;

fn png(len: usize, seed: u8) -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    bytes.extend((0..len.saturating_sub(8)).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)));
    bytes
}

fn upload(host: &FakeHost, id: &str, bytes: &[u8]) {
    let total = bytes.len().div_ceil(PART_BYTES) as u32;
    for (i, part) in bytes.chunks(PART_BYTES).enumerate() {
        let answer = dispatch(host, "sourcebook.calendar.attachment.part", &json!({"upload_id": id, "index": i, "total": total, "data_base64": encode_base64(part)}), Some(&op(500 + i as u32)), &CancelFlag::new()).unwrap();
        assert_eq!(answer["received_bytes"].as_u64(), Some(((i * PART_BYTES) + part.len()) as u64));
    }
}

fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

#[test]
fn wp0362_pictures_and_links() {
    let host = FakeHost::new();
    let summer = sid(21);
    host.subject(&summer, "person", &["Summer"]);
    let event = define(&host, 601, "Fansign", "2026-12-14", &[&summer])["event_id"].as_str().unwrap().to_owned();
    let big = png(10 * 1024 * 1024, 7);
    let upload_id = "11111111-1111-4111-8111-111111111111";
    upload(&host, upload_id, &big);
    let added = dispatch(&host, "sourcebook.calendar.attachment.add", &json!({"event_id": event, "upload_id": upload_id, "sha256": sha(&big), "size": big.len()}), Some(&op(602)), &CancelFlag::new()).unwrap();
    let scrape = sha(&big);
    assert_eq!((added["kind"].as_str(), added["type"].as_str(), added["scrape_id"].as_str(), added["reused_file"].as_bool()), (Some("picture"), Some("png"), Some(scrape.as_str()), Some(false)));
    let stored = attachment_path(&host.data_root(), &scrape, "png");
    assert_eq!(std::fs::read(&stored).unwrap(), big);
    assert!(stored.starts_with(host.data_root().join("attachments").join(&scrape[..3])));
    assert!(!host.data_root().join(".staging").join(format!("attach-{upload_id}.part")).exists(), "its staging name is removed");
    // read back in parts
    let first = dispatch(&host, "sourcebook.calendar.attachment.read", &json!({"attachment_id": added["attachment_id"], "offset": 0, "length": 65536}), None, &CancelFlag::new()).unwrap();
    assert_eq!((first["size"].as_u64(), first["eof"].as_bool()), (Some(big.len() as u64), Some(false)));
    assert_eq!(read_part(&host.data_root(), &scrape, "png", big.len() as u64 - 10, 65536).unwrap(), big[big.len() - 10..]);
    // the same bytes on another event reuse the file
    let other = define(&host, 603, "Concert", "2026-12-20", &[&summer])["event_id"].as_str().unwrap().to_owned();
    let again = "22222222-2222-4222-8222-222222222222";
    upload(&host, again, &big);
    let reused = dispatch(&host, "sourcebook.calendar.attachment.add", &json!({"event_id": other, "upload_id": again, "sha256": sha(&big), "size": big.len()}), Some(&op(604)), &CancelFlag::new()).unwrap();
    assert_eq!(reused["reused_file"], true);
    // a link stored as text; text that is not a link refused and not stored
    let link = ["https", "://example.org/schedule?x=1"].concat();
    let linked = dispatch(&host, "sourcebook.calendar.attachment.add", &json!({"event_id": event, "link": link}), Some(&op(605)), &CancelFlag::new()).unwrap();
    assert_eq!(host.port.get("sb_attachment", linked["attachment_id"].as_str().unwrap()).unwrap()["link"], link.as_str());
    let refused = dispatch(&host, "sourcebook.calendar.attachment.add", &json!({"event_id": event, "link": "summer was there"}), Some(&op(606)), &CancelFlag::new()).unwrap_err();
    assert_eq!(refused.message, "Paste a link or a picture; text is not read.");
    // Remove keeps the file; active again on Undo
    let removed = dispatch(&host, "sourcebook.calendar.attachment.set", &json!({"attachment_id": added["attachment_id"], "state": "removed"}), Some(&op(607)), &CancelFlag::new()).unwrap();
    assert_eq!(removed["changed"], true);
    assert!(stored.exists());
    dispatch(&host, "sourcebook.calendar.attachment.set", &json!({"attachment_id": added["attachment_id"], "state": "active"}), Some(&op(608)), &CancelFlag::new()).unwrap();
    // not library items; the store holds only scrape-id names
    assert_eq!(host.port.count("library_item"), 0);
    let page = dispatch(&host, "sourcebook.calendar.event.get", &json!({"event_id": event}), None, &CancelFlag::new()).unwrap();
    assert_eq!((page["attachments"].as_array().unwrap().len(), page["colour"].clone()), (2, serde_json::Value::Null));
    // 20 active attachments at most
    for n in 0..18 {
        dispatch(&host, "sourcebook.calendar.attachment.add", &json!({"event_id": event, "link": format!("https://example.org/{n}")}), Some(&op(610 + n)), &CancelFlag::new()).unwrap();
    }
    let full = dispatch(&host, "sourcebook.calendar.attachment.add", &json!({"event_id": event, "link": "https://example.org/21"}), Some(&op(640)), &CancelFlag::new()).unwrap_err();
    assert!(full.message.contains("at most 20 attachments"));
}

/// D16: a refused upload removes its own staging name at once: a part that is not base64, a part
/// without its index, and an add refused because the event holds 20 attachments; parts of 96,000
/// bytes (the largest the bridge carries) are stored like parts of 65,536.
#[test]
fn wp0362_refused_uploads_remove_their_staging() {
    let host = FakeHost::new();
    let summer = sid(22);
    host.subject(&summer, "person", &["Summer"]);
    let event = define(&host, 701, "Fansign", "2026-12-14", &[&summer])["event_id"].as_str().unwrap().to_owned();
    let staged = |id: &str| host.data_root().join(".staging").join(format!("attach-{id}.part"));
    let part = |id: &str, index: u32, total: u32, data: &str, n: u32| dispatch(&host, "sourcebook.calendar.attachment.part",
        &json!({"upload_id": id, "index": index, "total": total, "data_base64": data}), Some(&op(n)), &CancelFlag::new());
    let big = png(300_000, 9);
    let first = encode_base64(&big[..voxvulgi_calendar::MAX_UPLOAD_PART_BYTES]);
    // a part that is not base64
    let a = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    part(a, 0, 4, &first, 702).unwrap();
    assert!(part(a, 1, 4, "not base64!", 703).is_err());
    assert!(!staged(a).exists(), "bad base64: staging removed");
    // a part without its index
    let b = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    part(b, 0, 4, &first, 704).unwrap();
    assert!(dispatch(&host, "sourcebook.calendar.attachment.part", &json!({"upload_id": b, "total": 4, "data_base64": first}), Some(&op(705)), &CancelFlag::new()).is_err());
    assert!(!staged(b).exists(), "missing index: staging removed");
    // parts of 96,000 bytes, stored
    let c = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
    let chunks: Vec<&[u8]> = big.chunks(voxvulgi_calendar::MAX_UPLOAD_PART_BYTES).collect();
    for (i, chunk) in chunks.iter().enumerate() {
        part(c, i as u32, chunks.len() as u32, &encode_base64(chunk), 706 + i as u32).unwrap();
    }
    let added = dispatch(&host, "sourcebook.calendar.attachment.add", &json!({"event_id": event, "upload_id": c, "sha256": sha(&big), "size": big.len()}), Some(&op(720)), &CancelFlag::new()).unwrap();
    assert_eq!(std::fs::read(attachment_path(&host.data_root(), added["scrape_id"].as_str().unwrap(), "png")).unwrap(), big);
    // an add refused by the 20-attachment limit
    for n in 0..19 {
        dispatch(&host, "sourcebook.calendar.attachment.add", &json!({"event_id": event, "link": format!("https://example.org/d16/{n}")}), Some(&op(730 + n)), &CancelFlag::new()).unwrap();
    }
    let d = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";
    let small = png(2_000, 4);
    part(d, 0, 1, &encode_base64(&small), 760).unwrap();
    let full = dispatch(&host, "sourcebook.calendar.attachment.add", &json!({"event_id": event, "upload_id": d, "sha256": sha(&small), "size": small.len()}), Some(&op(761)), &CancelFlag::new()).unwrap_err();
    assert!(full.message.contains("at most 20 attachments"));
    assert!(!staged(d).exists(), "refused add: staging removed");
}
