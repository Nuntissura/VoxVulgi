//! WP-0367 A05 (decision journal-kinds; lead ruling R2 (a), moved from MT-03 to MT-04): a journal
//! tail holding `fetch.capture` and `fetch.second` lines and voids of them beside lines of every
//! value kind (with repair lines, voids and a checkpoint) gives the same fold, the same startup
//! repair plan (the same row reads, voids and repair lines) and the same Check now result as the
//! same tail without them. Pure functions and a recording store port; no server.

use std::collections::{BTreeMap, HashSet};
use std::sync::Mutex;

use serde_json::{json, Map, Value};
use voxvulgi_journal::{fold, Line};
use voxvulgi_kernel::{EntryKind, StoreError, StorePort};
use voxvulgi_sourcebook::repair::{field_key, plan_repair, read_rows, FieldKey, RowField};
use voxvulgi_sourcebook::verify::{covers, row_values};

/// A key naming every subject field any value kind reads (`kernel::subject_of` picks its own).
fn key(n: usize) -> Map<String, Value> {
    ["item_id", "tag_id", "subject_id", "group_id", "person_id", "source_key", "capture_id", "batch_id", "event_id", "attachment_id", "import_id", "vault_id"]
        .iter().map(|f| (f.to_string(), json!(format!("{f}-{n}")))).collect()
}

fn line(seq: u64, kind: EntryKind, key: Map<String, Value>, field: &str, rev: u64, save: &str, after: Value) -> Line {
    Line { v: 1, seq, prev: "0".repeat(64), at_ms: 1_764_000_000_000, save_id: save.into(), op_id: None, actor: "operator".into(), actor_verified: true, kind, key, field: field.into(), rev, after }
}

fn void(seq: u64, of: u64) -> Line {
    let mut key = Map::new();
    key.insert("of_seq".into(), json!(of));
    line(seq, EntryKind::Void, key, "", 0, &format!("void-{seq}"), Value::Null)
}

/// (the tail without fetch lines, the same tail with fetch lines and their voids). Base lines use
/// seqs that are multiples of 10 so the fetch lines sit between them without renumbering.
fn tails() -> (Vec<Line>, Vec<Line>) {
    let mut base = Vec::new();
    let mut seq = 0u64;
    let mut next = || {
        seq += 10;
        seq
    };
    for (n, kind) in EntryKind::VALUE_KINDS.into_iter().enumerate() {
        let field = kind.field().unwrap();
        for rev in 1..=3 {
            base.push(line(next(), kind, key(n), field, rev, &format!("save-{n}-{rev}"), json!(format!("{field} {n} {rev}"))));
        }
        if n % 5 == 0 {
            base.push(line(next(), EntryKind::Repair, key(n), field, 4, &format!("save-{n}-4"), json!("repaired")));
        }
    }
    let first = base[0].seq;
    base.push(void(next(), first));
    base.push(line(next(), EntryKind::Checkpoint, Map::new(), "", 0, "checkpoint", json!({"rows": {}})));
    let mut with = Vec::new();
    for (i, l) in base.iter().enumerate() {
        with.push(l.clone());
        if i % 7 == 3 {
            let kind = if i % 2 == 0 { EntryKind::FetchCapture } else { EntryKind::FetchSecond };
            let mut k = Map::new();
            k.insert("fetch_id".into(), json!(format!("{i:064x}")));
            k.insert("scrape_id".into(), json!(format!("{:064x}", i + 1_000)));
            // a fetch line whose key also carries every subject field: still no subject
            let mut wide = key(i);
            wide.extend(k.clone());
            with.push(line(l.seq + 3, kind, if i % 3 == 0 { wide } else { k }, kind.field().unwrap(), 1, &format!("fetch-{i}"), json!({"type": "jpg", "item_id": "item_id-0"})));
            if i % 2 == 1 {
                with.push(void(l.seq + 6, l.seq + 3));
            }
        }
    }
    assert!(with.iter().filter(|l| EntryKind::FETCH_KINDS.contains(&l.kind)).count() >= 10);
    (base, with)
}

/// Rows for the startup repair: per key, the last save (nothing to do), none (void all), an
/// earlier save (void the later lines) or an unknown save (a repair line).
fn rows_of(lines: &[Line]) -> BTreeMap<FieldKey, RowField> {
    let mut last: BTreeMap<FieldKey, Vec<&Line>> = BTreeMap::new();
    for l in lines {
        if let Some(k) = field_key(l) {
            last.entry(k).or_default().push(l);
        }
    }
    last.into_iter().enumerate().filter_map(|(i, (k, ls))| {
        let save = match i % 4 {
            0 => ls.last().unwrap().save_id.clone(),
            1 => return None,
            2 => ls[0].save_id.clone(),
            _ => "unknown-save".to_owned(),
        };
        Some((k, RowField { save: Some(save), value: json!(format!("row {i}")), rev: 9 }))
    }).collect()
}

/// A store answering every statement with empty lists, recording each read.
#[derive(Default)]
struct Recording(Mutex<Vec<(String, Value)>>);

impl StorePort for Recording {
    fn read(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        self.0.lock().unwrap().push((sql.to_owned(), params));
        Ok(vec![json!([]); 8])
    }
    fn commit(&self, _: &str, _: Value) -> Result<Vec<Value>, StoreError> {
        panic!("no commit")
    }
    fn define(&self, _: &[&str]) -> Result<(), StoreError> {
        Ok(())
    }
    fn with_engine_write_lock(&self, work: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError> {
        work()
    }
}

/// The comparison of Check now (the host's journal_service::verify): folded fields against rows.
fn check_now(lines: &[Line], rows: &BTreeMap<FieldKey, RowField>) -> (bool, Vec<Value>, usize) {
    let folded = fold(lines);
    let mut mismatches = Vec::new();
    for (k, row) in rows {
        if folded.get(k).map(|f| &f.after) != Some(&row.value) {
            mismatches.push(json!({"kind": k.0.as_str(), "subject": k.1, "field": k.2}));
        }
    }
    for k in folded.keys().filter(|k| !rows.contains_key(*k)) {
        mismatches.push(json!({"kind": k.0.as_str(), "subject": k.1, "field": k.2, "row": null}));
    }
    (mismatches.is_empty(), mismatches, folded.len())
}

#[test]
fn wp0367_a05_fetch_lines_change_no_fold_repair_or_check() {
    let (base, with) = tails();
    assert_eq!(EntryKind::VALUE_KINDS.len(), 26);
    // fold
    let folded = fold(&base);
    assert_eq!(fold(&with), folded, "the same fold");
    assert!(folded.keys().all(|k| !EntryKind::FETCH_KINDS.contains(&k.0)));
    assert!(with.iter().filter(|l| EntryKind::FETCH_KINDS.contains(&l.kind)).all(|l| field_key(l).is_none()));
    // startup repair: the same row reads, voids and repair lines
    let (plain, fetch) = (Recording::default(), Recording::default());
    let (rows_plain, gone_plain) = read_rows(&plain, &base).unwrap();
    let (rows_fetch, gone_fetch) = read_rows(&fetch, &with).unwrap();
    assert_eq!(*fetch.0.lock().unwrap(), *plain.0.lock().unwrap(), "the same statements and parameters");
    assert_eq!((rows_fetch, gone_fetch), (rows_plain, gone_plain));
    let rows = rows_of(&base);
    let gone: HashSet<String> = ["item_id-3".to_owned()].into();
    let shape = |plan: voxvulgi_sourcebook::repair::RepairPlan| {
        let repairs: Vec<_> = plan.repairs.into_iter().map(|d| (d.kind, d.key, d.field, d.rev, d.after, d.save_id)).collect();
        (plan.voids, repairs, plan.unknown_kind_lines)
    };
    let expected = shape(plan_repair(&base, &rows, &gone));
    assert!(!expected.0.is_empty() && !expected.1.is_empty(), "the fixture exercises voids and repairs");
    assert_eq!(shape(plan_repair(&with, &rows, &gone)), expected, "the same repair plan");
    // Check now: the same covered keys read, the same comparison
    let covered = |lines: &[Line]| fold(lines).keys().filter(|k| covers(k)).cloned().collect::<Vec<_>>();
    let (plain, fetch) = (Recording::default(), Recording::default());
    assert_eq!(row_values(&fetch, &covered(&with)).unwrap(), row_values(&plain, &covered(&base)).unwrap());
    assert_eq!(*fetch.0.lock().unwrap(), *plain.0.lock().unwrap());
    assert_eq!(check_now(&with, &rows), check_now(&base, &rows), "the same Check now result");
    assert!(!check_now(&base, &rows).0, "the fixture holds mismatches to compare");
}
