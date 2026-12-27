//! WP-0364 A14, A20, VV-0364-TD-027: `vv verify`, `vv rebuild` and `vv show` on a journal copy
//! and a damaged copy; vv's sources open no socket, start no process and use no store.
//! Every folder is new under the cargo target folder and left in place (tests delete nothing).
//! WP-0360 A19, VV-0360-TD-024: tag definitions in the header, links per item, the tag kinds counted.

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use voxvulgi_journal::{check_source, fold_source, DefinitionFolder, ItemFolder, Journal, JournalConfig};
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
        for needle in ["std::net", "TcpStream", "UdpSocket", "process::Command", "Command::new", "StorePort", "surreal", "voxvulgi_annotations"].into_iter().filter(|n| entry.file_name() != "client.rs" || !["std::net", "TcpStream"].contains(n)) {
            assert!(!text.contains(needle), "{} uses {needle}", entry.path().display());
        }
        read += 1;
    }
    assert!(read >= 2);
    let manifest = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    let deps: Vec<&str> = manifest.split("[dependencies]").nth(1).unwrap().lines().map(str::trim).filter(|l| !l.is_empty()).map(|l| l.split(' ').next().unwrap()).collect();
    assert_eq!(deps, ["voxvulgi_kernel", "voxvulgi_journal", "serde", "serde_json"]);
}

const T1: &str = "7a4f2c1e-9b3d-4e5f-8a6b-0c1d2e3f4a5b";
const T2: &str = "0f1e2d3c-4b5a-4968-8776-655443322110";
const A1: &str = "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d";

/// A tag definition line (key {tag_id, tag_kind}).
fn def(kind: EntryKind, tag: &str, tag_kind: &str, rev: u64, after: Value) -> EntryDraft {
    let mut d = draft(EntryKind::NoteText, 0, rev, after, false);
    d.kind = kind;
    d.field = kind.field().unwrap().into();
    d.key = Map::from_iter([("tag_id".to_string(), json!(tag)), ("tag_kind".to_string(), json!(tag_kind))]);
    d
}

/// A link line (the item key of `draft` plus tag_id and tag_kind).
fn link(kind: EntryKind, item: u64, tag: &str, tag_kind: &str, rev: u64, after: Value) -> EntryDraft {
    let mut d = draft(EntryKind::NoteText, item, rev, after, item < 10);
    d.kind = kind;
    d.field = kind.field().unwrap().into();
    d.key.insert("tag_id".into(), json!(tag));
    d.key.insert("tag_kind".into(), json!(tag_kind));
    d
}

/// The WP-0364 source plus tags: two tags (one renamed, one merged), an album with positions, links
/// on items 0 to 5, an unlink, a voided link and a link-only item 30.
fn tagged_source() -> PathBuf {
    let dir = fresh("tagged");
    let journal = Journal::open(JournalConfig::new(dir.join("safety_copy"), dir.join("mirror"))).unwrap();
    journal.set_store_id(STORE);
    for item in 0..6u64 {
        journal.append(&[draft(EntryKind::NoteText, item, 1, json!(format!("note {item}")), false)]).unwrap();
    }
    journal.append(&[def(EntryKind::TagName, T1, "tag", 1, json!("red gown")), def(EntryKind::TagState, T1, "tag", 1, json!("active"))]).unwrap();
    journal.append(&[def(EntryKind::TagName, T2, "tag", 1, json!("scarlet")), def(EntryKind::TagState, T2, "tag", 1, json!("active"))]).unwrap();
    journal.append(&[def(EntryKind::TagName, A1, "album", 1, json!("best")), def(EntryKind::TagState, A1, "album", 1, json!("active"))]).unwrap();
    journal.append(&[def(EntryKind::TagName, T1, "tag", 2, json!("Red Gown"))]).unwrap();
    for item in 0..4u64 {
        journal.append(&[link(EntryKind::TagLink, item, T1, "tag", 1, json!(true))]).unwrap();
    }
    for (i, item) in [2u64, 0, 5].iter().enumerate() {
        let pos = ["a0", "a1", "a2"][i];
        journal.append(&[link(EntryKind::TagLink, *item, A1, "album", 1, json!(true)), link(EntryKind::TagPos, *item, A1, "album", 1, json!(pos))]).unwrap();
    }
    journal.append(&[link(EntryKind::TagPos, 5, A1, "album", 2, json!("Zz"))]).unwrap(); // a move to the start
    journal.append(&[link(EntryKind::TagLink, 3, T1, "tag", 2, json!(false))]).unwrap(); // an unlink
    let voided = journal.append(&[link(EntryKind::TagLink, 1, T2, "tag", 1, json!(true))]).unwrap();
    journal.append_void(&[voided[0].seq], "operator", 1).unwrap();
    // merge T2 into T1 (T2 had no links left), and an item known only by its link
    journal.append(&[def(EntryKind::TagState, T2, "tag", 2, json!(format!("merged:{T1}")))]).unwrap();
    journal.append(&[link(EntryKind::TagLink, 30, T1, "tag", 1, json!(true))]).unwrap();
    dir.join("safety_copy")
}

#[test]
fn wp0360_vv_facts_have_tags_and_links() {
    let src = tagged_source();
    let out_dir = fresh("tagged_out");
    let out = vv(&["rebuild", s(&src), "--out", s(&out_dir)]);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let head = check_source(&src, u64::MAX).unwrap().head_sha;
    let text = fs::read_to_string(out_dir.join(format!("{head}.jsonl"))).unwrap();
    let lines: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    // header: tags sorted by tag id, with kind, latest name and state
    assert_eq!(
        lines[0]["tags"],
        json!([
            {"tag_id": T2, "kind": "tag", "name": "scarlet", "state": format!("merged:{T1}")},
            {"tag_id": T1, "kind": "tag", "name": "Red Gown", "state": "active"},
            {"tag_id": A1, "kind": "album", "name": "best", "state": "active"},
        ])
    );
    assert_eq!(lines[0]["items"], json!(7), "items 0 to 5 and the link-only item 30");
    let item = |id: &str| lines[1..].iter().find(|l| l["identity"]["item_id"] == json!(id)).unwrap_or_else(|| panic!("{id}")).clone();
    let item0 = item("item000");
    assert_eq!(item0["links"][T1]["linked"], json!(true));
    assert_eq!(item0["links"][T1]["pos"], Value::Null);
    assert_eq!((item0["links"][A1]["linked"].clone(), item0["links"][A1]["pos"].clone()), (json!(true), json!("a1")));
    assert!(item0["links"][A1]["seq"].as_u64().unwrap() > 0 && item0["links"][A1]["at_ms"].as_i64().unwrap() > 0);
    assert_eq!(item("item005")["links"][A1]["pos"], json!("Zz"), "the move is the latest position");
    assert_eq!(item("item003")["links"][T1]["linked"], json!(false), "an unlink is a fact");
    assert!(item("item001")["links"].get(T2).is_none(), "the voided link is not a fact");
    assert_eq!(item("item004").get("links"), None, "an item without links has no links key");
    let item30 = item("item030");
    assert_eq!(item30["facts"], json!({}));
    assert_eq!(item30["links"][T1]["linked"], json!(true));
    assert_eq!(item30["identity"]["media_path"], json!(r"\\?\X:\media\30.jpg"), "link lines carry the identity");
    // every line is RFC 8785
    for line in text.lines() {
        assert_eq!(serde_json::to_string(&serde_json::from_str::<Value>(line).unwrap()).unwrap(), line);
    }
    // show prints an item's links and the definitions of the tags they name
    let shown = json_out(&vv(&["show", s(&src), "--item-id", "item000"]));
    assert_eq!(shown["items"][0]["links"][A1]["pos"], json!("a1"));
    let named: Vec<&str> = shown["tags"].as_array().unwrap().iter().map(|t| t["tag_id"].as_str().unwrap()).collect();
    assert_eq!(named, [T1, A1]);
    let plain = json_out(&vv(&["show", s(&src), "--item-id", "item004"]));
    assert!(plain.get("tags").is_none());
    // a copy without tag lines: the facts file has no tags and no links keys (WP-0364 shape)
    let old_out = fresh("untagged_out");
    let plain_src = source();
    assert_eq!(vv(&["rebuild", s(&plain_src), "--out", s(&old_out)]).status.code(), Some(0));
    let name = format!("{}.jsonl", check_source(&plain_src, u64::MAX).unwrap().head_sha);
    let plain_text = fs::read_to_string(old_out.join(name)).unwrap();
    assert!(!plain_text.contains("\"tags\"") && !plain_text.contains("\"links\""));
}

#[test]
fn wp0360_vv_verify_counts_tag_kinds() {
    let src = tagged_source();
    let out = vv(&["verify", s(&src)]);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let report = json_out(&out);
    // lines per kind: 3 names + 1 rename, 3 states + 1 merge, 4 + 3 + 1 + 1 + 1 links, 3 + 1 positions
    assert_eq!(report["lines_per_kind"]["tag.name"], json!(4));
    assert_eq!(report["lines_per_kind"]["tag.state"], json!(4));
    assert_eq!(report["lines_per_kind"]["tag.link"], json!(10));
    assert_eq!(report["lines_per_kind"]["tag.pos"], json!(4));
    assert_eq!(report["lines_per_kind"]["void"], json!(1));
    assert_eq!(report["tags"], json!(3));
    // facts per kind equal the folders of the good lines (the in-app preview's "in the copy")
    let summary = check_source(&src, u64::MAX).unwrap();
    let (mut items, mut defs) = (ItemFolder::default(), DefinitionFolder::default());
    fold_source(&src, &summary, &mut |l| {
        items.push(l);
        defs.push(l);
    })
    .unwrap();
    let mut per_kind: BTreeMap<String, u64> = BTreeMap::new();
    for facts in items.finish().values() {
        for kind in facts.values.keys() {
            *per_kind.entry(kind.as_str().into()).or_default() += 1;
        }
        for l in facts.links.values() {
            *per_kind.entry("tag.link".into()).or_default() += u64::from(l.linked.is_some());
            *per_kind.entry("tag.pos".into()).or_default() += u64::from(l.pos.is_some());
        }
    }
    for t in defs.finish().values() {
        *per_kind.entry("tag.name".into()).or_default() += u64::from(t.name.is_some());
        *per_kind.entry("tag.state".into()).or_default() += u64::from(t.state.is_some());
    }
    assert_eq!(report["facts_per_kind"], json!(per_kind));
    // 3 tags with names and states; links (item, tag): 0-3 x T1, 30 x T1, 2/0/5 x A1 = 8; 3 positions
    assert_eq!(per_kind["tag.name"], 3);
    assert_eq!(per_kind["tag.state"], 3);
    assert_eq!(per_kind["tag.link"], 8);
    assert_eq!(per_kind["tag.pos"], 3);
    assert_eq!(per_kind["note.text"], 6);
}


const P1: &str = "11111111-aaaa-4bbb-8ccc-000000000001";
const P2: &str = "11111111-aaaa-4bbb-8ccc-000000000002";
const G1: &str = "11111111-aaaa-4bbb-8ccc-0000000000g1";
const K1: &str = "0123456789abcdef0123456789abcdef";

/// A WP-0361 line whose key is exactly `pairs`.
fn keyed(kind: EntryKind, pairs: &[(&str, &str)], rev: u64, after: Value) -> EntryDraft {
    let mut d = draft(EntryKind::NoteText, 0, rev, after, false);
    d.kind = kind;
    d.field = kind.field().map(str::to_owned).unwrap_or_else(|| "later_field".into());
    d.key = pairs.iter().map(|(k, v)| (k.to_string(), json!(v))).collect();
    d
}

/// A book line: the item key of `draft` plus subject_id.
fn book(kind: EntryKind, item: u64, subject: &str, rev: u64, after: Value) -> EntryDraft {
    let mut d = draft(EntryKind::NoteText, item, rev, after, item < 2);
    d.kind = kind;
    d.field = kind.field().unwrap().into();
    d.key.insert("subject_id".into(), json!(subject));
    d
}

/// Two persons and a group, a member, a source linked to the group, books, a hide, a subject note
/// and a line of a kind this build does not know.
fn subject_source() -> PathBuf {
    let dir = fresh("subjects");
    let journal = Journal::open(JournalConfig::new(dir.join("safety_copy"), dir.join("mirror"))).unwrap();
    journal.set_store_id(STORE);
    let names = |list: &[&str]| json!(list.iter().map(|n| json!({"name": n, "match": true})).collect::<Vec<_>>());
    for (id, kind, list) in [(P1, "person", vec!["Summer", "\u{C368}\u{BA38}"]), (P2, "person", vec!["Aria"]), (G1, "group", vec!["ODD YOUTH"])] {
        journal
            .append(&[
                keyed(EntryKind::SubjectNames, &[("subject_id", id), ("subject_kind", kind)], 1, names(&list)),
                keyed(EntryKind::SubjectInfo, &[("subject_id", id)], 1, json!({"kind": kind, "begin_date": if id == P1 { json!("2004") } else { Value::Null }})),
                keyed(EntryKind::SubjectState, &[("subject_id", id)], 1, json!("active")),
            ])
            .unwrap();
    }
    journal.append(&[keyed(EntryKind::SubjectMember, &[("group_id", G1), ("person_id", P1)], 1, json!(true))]).unwrap();
    journal.append(&[keyed(EntryKind::SourceDef, &[("source_key", K1), ("service", "youtube"), ("profile_link", "youtube:@odd_youth/videos")], 1, json!({"profile_id": null, "label": "ODD YOUTH", "via": "subscription", "state": "listed"}))]).unwrap();
    journal.append(&[keyed(EntryKind::SourceLink, &[("subject_id", G1), ("source_key", K1), ("service", "youtube"), ("profile_link", "youtube:@odd_youth/videos")], 1, json!(true))]).unwrap();
    for item in 0..3u64 {
        journal.append(&[book(EntryKind::BookMember, item, G1, 1, json!({"sources": [K1], "group_sources": [], "added": false}))]).unwrap();
    }
    journal.append(&[book(EntryKind::BookMember, 0, P1, 1, json!({"sources": [], "group_sources": [K1], "added": false}))]).unwrap();
    journal.append(&[book(EntryKind::BookHidden, 0, P1, 2, json!(true))]).unwrap();
    journal.append(&[keyed(EntryKind::NoteText, &[("target_kind", "subject"), ("subject_id", P1)], 1, json!("her note"))]).unwrap();
    journal.append(&[draft(EntryKind::NoteText, 9, 1, json!("item note"), false)]).unwrap();
    journal.append(&[keyed(EntryKind::from_wire("future.kind"), &[("event_id", "e1")], 1, json!("Seoul"))]).unwrap();
    journal.append(&[keyed(EntryKind::SubjectState, &[("subject_id", P2)], 2, json!("deleted"))]).unwrap();
    dir.join("safety_copy")
}

#[test]
fn wp0361_vv_facts_have_subjects_and_books() {
    let src = subject_source();
    let out_dir = fresh("subjects_out");
    let out = vv(&["rebuild", s(&src), "--out", s(&out_dir)]);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let head = check_source(&src, u64::MAX).unwrap().head_sha;
    let text = fs::read_to_string(out_dir.join(format!("{head}.jsonl"))).unwrap();
    let lines: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let header = &lines[0];
    let subjects = header["subjects"].as_array().unwrap();
    assert_eq!(subjects.iter().map(|s| s["subject_id"].as_str().unwrap()).collect::<Vec<_>>(), [P1, P2, G1], "sorted by subject id");
    assert_eq!(subjects[0], json!({"subject_id": P1, "kind": "person", "names": [{"name": "Summer", "match": true}, {"name": "\u{C368}\u{BA38}", "match": true}], "begin_date": "2004", "state": "active", "note": "her note"}));
    assert_eq!((subjects[1]["state"].clone(), subjects[1]["note"].clone()), (json!("deleted"), Value::Null));
    assert_eq!(header["members"], json!([{"group_id": G1, "person_id": P1, "linked": true}]));
    assert_eq!(header["sources"], json!([{"source_key": K1, "service": "youtube", "profile_link": "youtube:@odd_youth/videos", "profile_id": null, "label": "ODD YOUTH"}]));
    assert_eq!(header["source_links"], json!([{"subject_id": G1, "source_key": K1, "linked": true}]));
    assert_eq!(header["items"], json!(4), "items 0 to 2 by their books and item 9 by its note; subject notes are not items");
    let item = |id: &str| lines[1..].iter().find(|l| l["identity"]["item_id"] == json!(id)).unwrap_or_else(|| panic!("{id}")).clone();
    let item0 = item("item000");
    assert_eq!(item0["books"][G1]["basis"], json!({"sources": [K1], "group_sources": [], "added": false}));
    assert_eq!((item0["books"][P1]["hidden"].clone(), item0["books"][P1]["basis"]["group_sources"].clone()), (json!(true), json!([K1])));
    assert!(item0["books"][P1]["seq"].as_u64().unwrap() > item0["books"][G1]["seq"].as_u64().unwrap());
    assert_eq!(item0["facts"], json!({}));
    assert_eq!(item("item009").get("books"), None);
    assert_eq!(item0["identity"]["hash"], json!(hash_of(0)), "book lines carry the identity");
    for line in text.lines() {
        assert_eq!(serde_json::to_string(&serde_json::from_str::<Value>(line).unwrap()).unwrap(), line);
    }
    // show prints an item's books and the subjects they name
    let shown = json_out(&vv(&["show", s(&src), "--item-id", "item000"]));
    assert_eq!(shown["items"][0]["books"][P1]["hidden"], json!(true));
    let named: Vec<&str> = shown["subjects"].as_array().unwrap().iter().map(|t| t["subject_id"].as_str().unwrap()).collect();
    assert_eq!(named, [P1, G1]);
    assert!(json_out(&vv(&["show", s(&src), "--item-id", "item009"])).get("subjects").is_none());
    // a copy without subject lines keeps the earlier shape (no subject keys)
    let plain_out = fresh("plain_out");
    let plain_src = tagged_source();
    assert_eq!(vv(&["rebuild", s(&plain_src), "--out", s(&plain_out)]).status.code(), Some(0));
    let name = format!("{}.jsonl", check_source(&plain_src, u64::MAX).unwrap().head_sha);
    let plain_text = fs::read_to_string(plain_out.join(name)).unwrap();
    for key in ["\"subjects\"", "\"members\"", "\"sources\"", "\"source_links\"", "\"books\""] {
        assert!(!plain_text.contains(key), "{key}");
    }
}

#[test]
fn wp0361_vv_verify_counts_subject_kinds() {
    let src = subject_source();
    let out = vv(&["verify", s(&src)]);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let report = json_out(&out);
    for (kind, lines) in [("subject.names", 3), ("subject.info", 3), ("subject.state", 4), ("subject.member", 1), ("source.def", 1), ("source.link", 1), ("book.member", 4), ("book.hidden", 1), ("note.text", 2), ("future.kind", 1)] {
        assert_eq!(report["lines_per_kind"][kind], json!(lines), "{kind}");
    }
    assert_eq!(report["unknown_kind_lines"], json!(1));
    assert_eq!(report["subjects"], json!(3));
    let per_kind = &report["facts_per_kind"];
    for (kind, facts) in [("subject.names", 3), ("subject.info", 3), ("subject.state", 3), ("subject.member", 1), ("source.def", 1), ("source.link", 1), ("book.member", 4), ("book.hidden", 1), ("note.text (subjects)", 1), ("note.text", 1)] {
        assert_eq!(per_kind[kind], json!(facts), "{kind}");
    }
    assert!(per_kind.get("future.kind").is_none(), "an unknown kind has no facts");
    // the earlier copies report no unknown lines
    assert_eq!(json_out(&vv(&["verify", s(&tagged_source())]))["unknown_kind_lines"], json!(0));
}

#[test]
fn wp0373_vv_facts_keep_added_sources_and_links() {
    // A source and its link added by `sourcebook.source.add`: the rebuilt facts keep who added
    // them, the note and the listing mark; an operator's link of the same source stays `linked`.
    const K2: &str = "fedcba9876543210fedcba9876543210";
    let dir = fresh("added");
    let journal = Journal::open(JournalConfig::new(dir.join("safety_copy"), dir.join("mirror"))).unwrap();
    journal.set_store_id(STORE);
    let names = json!([{"name": "Summer", "match": true}]);
    journal.append(&[keyed(EntryKind::SubjectNames, &[("subject_id", P1), ("subject_kind", "person")], 1, names)]).unwrap();
    let source_key = [("source_key", K2), ("service", "site"), ("profile_link", "site:https://fan.example.com")];
    let link_key = |subject: &'static str| [("subject_id", subject), ("source_key", K2), ("service", "site"), ("profile_link", "site:https://fan.example.com")];
    let def = json!({"profile_id": null, "label": "fan.example.com", "via": "agent", "state": "listed", "added_by": "seat-1", "added_at_ms": 7, "added_verified": true});
    journal.append(&[keyed(EntryKind::SourceDef, &source_key, 1, def)]).unwrap();
    let listing = json!({"linked": true, "added_by": "seat-1", "added_at_ms": 7, "added_verified": true, "via": "agent", "note": "2004-02-29", "listing": true});
    journal.append(&[keyed(EntryKind::SourceLink, &link_key(P1), 1, listing)]).unwrap();
    journal.append(&[keyed(EntryKind::SourceLink, &link_key(P2), 1, json!(true))]).unwrap();
    let src = dir.join("safety_copy");
    let out_dir = fresh("added_out");
    let out = vv(&["rebuild", s(&src), "--out", s(&out_dir)]);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let head = check_source(&src, u64::MAX).unwrap().head_sha;
    let text = fs::read_to_string(out_dir.join(format!("{head}.jsonl"))).unwrap();
    let header: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert_eq!(header["sources"], json!([{"source_key": K2, "service": "site", "profile_link": "site:https://fan.example.com", "profile_id": null, "label": "fan.example.com",
        "via": "agent", "added_by": "seat-1", "added_at_ms": 7, "added_verified": true}]));
    assert_eq!(header["source_links"], json!([
        {"subject_id": P1, "source_key": K2, "linked": true, "added_by": "seat-1", "added_at_ms": 7, "added_verified": true, "via": "agent", "note": "2004-02-29", "listing": true},
        {"subject_id": P2, "source_key": K2, "linked": true},
    ]));
    assert_eq!(vv(&["verify", s(&src)]).status.code(), Some(0));
}
