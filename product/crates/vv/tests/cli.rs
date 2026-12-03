//! WP-0364 A14, A20, VV-0364-TD-027: `vv verify`, `vv rebuild` and `vv show` on a journal copy
//! and a damaged copy; vv's sources open no socket, start no process and use no store.
//! Every folder is new under the cargo target folder and left in place (tests delete nothing).

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use voxvulgi_journal::{check_source, fold_source, ItemFolder, Journal, JournalConfig};
use voxvulgi_kernel::{EntryDraft, EntryKind};

const STORE: &str = "5d6e7f80-91a2-4b3c-8d4e-5f60718293a4";

fn fresh(name: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("wp0364_vv_{name}_{}_{nanos}_{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn hash_of(i: u64) -> String {
    format!("{i:064x}")
}

fn draft(kind: EntryKind, item: u64, rev: u64, after: Value, with_hash: bool) -> EntryDraft {
    let mut key = Map::new();
    key.insert("item_id".into(), json!(format!("item{item:03}")));
    key.insert("media_path".into(), json!(format!(r"\\?\X:\media\{item}.jpg")));
    key.insert("service".into(), if item % 3 == 0 { json!("instagram") } else { Value::Null });
    key.insert("media_id".into(), if item % 3 == 0 { json!(format!("m{item}")) } else { Value::Null });
    key.insert("hash".into(), if with_hash { json!(hash_of(item)) } else { Value::Null });
    EntryDraft {
        kind,
        key,
        field: kind.field().unwrap().into(),
        rev,
        after,
        save_id: "6f1c1a52-8c33-4d47-9a2b-0c5e0e7d9f10".into(),
        op_id: Some("0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4".into()),
        actor: "operator".into(),
        actor_verified: true,
        at_ms: 1_796_000_000_000 + (item * 10 + rev) as i64,
    }
}

/// A primary with notes (written with hash null, as WP-0359 did), later hashes, hides, removals
/// and voids. Returns the primary folder.
fn source() -> PathBuf {
    let dir = fresh("source");
    let mut cfg = JournalConfig::new(dir.join("safety_copy"), dir.join("mirror"));
    cfg.checkpoint_every = 30;
    let journal = Journal::open(cfg).unwrap();
    journal.set_store_id(STORE);
    for item in 0..20u64 {
        journal.append(&[draft(EntryKind::NoteText, item, 1, json!(format!("note {item}")), false)]).unwrap();
        journal.append(&[draft(EntryKind::ItemHidden, item, 1, json!(item % 2 == 0), false)]).unwrap();
        if item % 4 == 0 {
            let seqs = journal.append(&[draft(EntryKind::NoteText, item, 2, json!("undone"), false)]).unwrap();
            journal.append_void(&[seqs[0].seq], "operator", 1).unwrap();
        }
    }
    for item in 0..10u64 {
        journal.append(&[draft(EntryKind::ItemHash, item, 3, json!(hash_of(item)), true)]).unwrap();
    }
    journal.append(&[draft(EntryKind::ItemRemoved, 7, 4, json!(true), true)]).unwrap();
    journal.checkpoint(BTreeMap::from([("sb_item".into(), 20), ("sb_note".into(), 20)]), 9).unwrap();
    dir.join("safety_copy")
}

fn vv(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_vv")).args(args).output().unwrap()
}

fn json_out(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stdout)))
}

fn copy(dir: &Path, name: &str) -> PathBuf {
    let to = fresh(name);
    for entry in fs::read_dir(dir).unwrap().flatten() {
        fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
    }
    to
}

/// A copy with line `k`'s rev raised by one: still canonical, found by the next line's chain.
fn damaged(dir: &Path, k: u64) -> PathBuf {
    let to = copy(dir, "damaged");
    let path = to.join("sbj_00000001.jsonl");
    let bytes = fs::read(&path).unwrap();
    let mut out = Vec::new();
    for line in bytes.split_inclusive(|b| *b == b'\n') {
        let mut value: Value = serde_json::from_slice(&line[..line.len() - 1]).unwrap();
        if value["seq"] == json!(k) {
            value["rev"] = json!(value["rev"].as_u64().unwrap() + 1);
            // serde_json without preserve_order sorts keys; the line stays canonical
            out.extend(serde_json::to_vec(&value).unwrap());
            out.push(b'\n');
        } else {
            out.extend_from_slice(line);
        }
    }
    fs::write(&path, out).unwrap();
    to
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn names(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    out.sort();
    out
}

#[test]
fn wp0364_vv_verify_exit_codes() {
    let src = source();
    let out = vv(&["verify", s(&src)]);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let report = json_out(&out);
    let summary = check_source(&src, u64::MAX).unwrap();
    assert_eq!(report["last_good_seq"], json!(summary.last_good_seq));
    assert_eq!(report["head_sha"], json!(summary.head_sha));
    assert_eq!(report["damage"], Value::Null);
    assert_eq!(report["torn_tail"], json!(false));
    assert_eq!(report["bound_store_id"], json!(STORE));
    assert_eq!(report["lines_per_kind"]["note.text"], json!(25));
    assert_eq!(report["lines_per_kind"]["void"], json!(5));
    // facts per kind equal the item fold of the good lines (the in-app preview's "in the copy")
    let mut folder = ItemFolder::default();
    fold_source(&src, &summary, &mut |l| folder.push(l)).unwrap();
    let mut per_kind: BTreeMap<String, u64> = BTreeMap::new();
    for facts in folder.finish().values() {
        for kind in facts.values.keys() {
            *per_kind.entry(kind.as_str().into()).or_default() += 1;
        }
    }
    assert_eq!(report["facts_per_kind"], json!(per_kind));
    assert_eq!(per_kind["note.text"], 20);
    assert_eq!(per_kind["item.hash"], 10);
    assert_eq!(per_kind["item.removed"], 1);
    // damaged: exit 2 and the damaged line
    let k = 12;
    let bad = damaged(&src, k);
    let out = vv(&["verify", s(&bad)]);
    assert_eq!(out.status.code(), Some(2));
    let report = json_out(&out);
    assert_eq!(report["damage"]["seq"], json!(k));
    assert_eq!(report["damage"]["segment"], json!("sbj_00000001.jsonl"));
    assert_eq!(report["damage"]["line_in_segment"], json!(k));
    assert_eq!(report["last_good_seq"], json!(k - 1));
    // usage and read errors: exit 1
    assert_eq!(vv(&["verify", s(&src.join("absent"))]).status.code(), Some(1));
    assert_eq!(vv(&["verify"]).status.code(), Some(1));
    assert_eq!(vv(&["check", s(&src)]).status.code(), Some(1));
    assert_eq!(vv(&["verify", s(&src), "--out", "x"]).status.code(), Some(1));
}

#[test]
fn wp0364_vv_rebuild_create_new_and_already_there() {
    let src = source();
    let before = names(&src);
    let out_dir = fresh("rebuild_out");
    let out = vv(&["rebuild", s(&src), "--out", s(&out_dir)]);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let report = json_out(&out);
    assert_eq!(report["result"], json!("written"));
    let head = check_source(&src, u64::MAX).unwrap().head_sha;
    let file = format!("{head}.jsonl");
    assert_eq!(names(&out_dir), vec![file.clone()], "the only name vv creates is <head SHA>.jsonl");
    let text = fs::read_to_string(out_dir.join(&file)).unwrap();
    let lines: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let last_seq = report["last_seq"].clone();
    assert_eq!(last_seq, json!(check_source(&src, u64::MAX).unwrap().last_good_seq));
    assert_eq!(lines[0], json!({"v": 1, "kind": "vv.facts", "head_sha": head, "last_seq": last_seq, "partial": false, "items": 20}));
    assert_eq!(lines.len(), 21);
    let ids: Vec<&str> = lines[1..].iter().map(|l| l["identity"]["item_id"].as_str().unwrap()).collect();
    let mut sorted = ids.clone();
    sorted.sort();
    assert_eq!(ids, sorted, "sorted by item id");
    let item3 = &lines[4];
    assert_eq!(item3["identity"], json!({"hash": hash_of(3), "service": "instagram", "media_id": "m3", "media_path": r"\\?\X:\media\3.jpg", "item_id": "item003"}));
    assert_eq!(item3["facts"]["note.text"]["after"], json!("note 3"));
    assert!(item3["facts"]["note.text"]["at_ms"].as_i64().unwrap() > 0);
    assert_eq!(lines[1]["facts"]["note.text"]["after"], json!("note 0"), "the voided 'undone' is not a fact");
    assert_eq!(lines[8]["facts"]["item.removed"]["after"], json!(true));
    // each line is RFC 8785 (keys sorted, compact)
    for line in text.lines() {
        let value: Value = serde_json::from_str(line).unwrap();
        assert_eq!(serde_json::to_string(&value).unwrap(), line);
    }
    // a rerun: already there, nothing new
    let again = vv(&["rebuild", s(&src), "--out", s(&out_dir)]);
    assert_eq!(again.status.code(), Some(0));
    assert_eq!(json_out(&again)["result"], json!("already there"));
    assert_eq!(names(&out_dir), vec![file.clone()]);
    // a different file under that name: refused, left as it is
    let other_dir = fresh("rebuild_other");
    fs::write(other_dir.join(&file), b"other bytes").unwrap();
    assert_eq!(vv(&["rebuild", s(&src), "--out", s(&other_dir)]).status.code(), Some(1));
    assert_eq!(fs::read(other_dir.join(&file)).unwrap(), b"other bytes");
    // --out must exist (vv creates no folder)
    assert_eq!(vv(&["rebuild", s(&src), "--out", s(&other_dir.join("new"))]).status.code(), Some(1));
    assert!(!other_dir.join("new").exists());
    // damaged: nothing without --allow-partial, the lines before the damage with it
    let k = 12;
    let bad = damaged(&src, k);
    let partial_dir = fresh("rebuild_partial");
    let refused = vv(&["rebuild", s(&bad), "--out", s(&partial_dir)]);
    assert_eq!(refused.status.code(), Some(2));
    assert!(names(&partial_dir).is_empty());
    let partial = vv(&["rebuild", s(&bad), "--out", s(&partial_dir), "--allow-partial"]);
    assert_eq!(partial.status.code(), Some(0), "{}", String::from_utf8_lossy(&partial.stderr));
    let report = json_out(&partial);
    assert_eq!((report["partial"].clone(), report["last_seq"].clone()), (json!(true), json!(k - 1)));
    let written = names(&partial_dir);
    assert_eq!(written.len(), 1);
    let header: Value = serde_json::from_str(fs::read_to_string(partial_dir.join(&written[0])).unwrap().lines().next().unwrap()).unwrap();
    assert_eq!((header["partial"].clone(), header["last_seq"].clone()), (json!(true), json!(k - 1)));
    // the source folder is unchanged
    assert_eq!(names(&src), before);
}

#[test]
fn wp0364_vv_refuses_out_inside_source() {
    let src = copy(&source(), "inside");
    let before: Vec<(String, Vec<u8>)> = names(&src).into_iter().map(|n| (n.clone(), fs::read(src.join(&n)).unwrap())).collect();
    assert_eq!(vv(&["rebuild", s(&src), "--out", s(&src)]).status.code(), Some(1));
    let sub = src.join("sub");
    fs::create_dir_all(&sub).unwrap();
    assert_eq!(vv(&["rebuild", s(&src), "--out", s(&sub)]).status.code(), Some(1));
    assert!(names(&sub).is_empty());
    let after: Vec<(String, Vec<u8>)> = names(&src).into_iter().filter(|n| n != "sub").map(|n| (n.clone(), fs::read(src.join(&n)).unwrap())).collect();
    assert_eq!(after, before);
    assert_eq!(vv(&["rebuild", s(&src)]).status.code(), Some(1), "--out is required");
}

#[test]
fn wp0364_vv_show_by_hash_service_item() {
    let src = source();
    let by_hash = vv(&["show", s(&src), "--hash", &hash_of(6).to_uppercase()]);
    assert_eq!(by_hash.status.code(), Some(0), "{}", String::from_utf8_lossy(&by_hash.stderr));
    let items = json_out(&by_hash)["items"].clone();
    assert_eq!(items.as_array().unwrap().len(), 1);
    assert_eq!(items[0]["identity"]["item_id"], json!("item006"));
    assert_eq!(items[0]["facts"]["item.hidden_everywhere"]["after"], json!(true));
    let by_source = json_out(&vv(&["show", s(&src), "--service", "instagram", "--media-id", "m9"]));
    assert_eq!(by_source["items"][0]["identity"]["item_id"], json!("item009"));
    let by_item = json_out(&vv(&["show", s(&src), "--item-id", "item007"]));
    assert_eq!(by_item["items"][0]["facts"]["item.removed"]["after"], json!(true));
    assert_eq!(by_item["items"][0]["identity"]["hash"], json!(hash_of(7)));
    // a note line written with hash null is found by the hash of a later item.hash line
    let by_late_hash = json_out(&vv(&["show", s(&src), "--hash", &hash_of(2)]));
    assert_eq!(by_late_hash["items"][0]["facts"]["note.text"]["after"], json!("note 2"));
    // no match: exit 1; usage
    assert_eq!(vv(&["show", s(&src), "--item-id", "nope"]).status.code(), Some(1));
    assert_eq!(vv(&["show", s(&src)]).status.code(), Some(1));
    assert_eq!(vv(&["show", s(&src), "--service", "instagram"]).status.code(), Some(1));
    assert_eq!(vv(&["show", s(&src), "--hash", "a", "--item-id", "b"]).status.code(), Some(1));
    // damaged: the facts before the damage, exit 2
    let bad = damaged(&src, 12);
    let out = vv(&["show", s(&bad), "--item-id", "item000"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json_out(&out)["damage"]["seq"], json!(12));
}

#[test]
fn wp0364_vv_sources_open_no_socket_process_or_store() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut read = 0;
    for entry in fs::read_dir(&src).unwrap().flatten() {
        let text = fs::read_to_string(entry.path()).unwrap();
        for needle in ["std::net", "TcpStream", "UdpSocket", "process::Command", "Command::new", "StorePort", "surreal", "voxvulgi_annotations"] {
            assert!(!text.contains(needle), "{} uses {needle}", entry.path().display());
        }
        read += 1;
    }
    assert!(read >= 2);
    let manifest = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    let deps: Vec<&str> = manifest.split("[dependencies]").nth(1).unwrap().lines().map(str::trim).filter(|l| !l.is_empty()).map(|l| l.split(' ').next().unwrap()).collect();
    assert_eq!(deps, ["voxvulgi_kernel", "voxvulgi_journal", "serde", "serde_json"]);
}
