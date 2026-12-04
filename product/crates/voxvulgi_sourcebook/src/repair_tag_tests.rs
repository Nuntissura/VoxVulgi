//! WP-0360: the startup repair and Check now for the tag kinds.

use super::*;
use crate::test_support::{t, FakeStore};

fn tag_line(seq: u64, kind: EntryKind, tag: &str, item: Option<&str>, save: &str, after: Value) -> Line {
    let mut key = serde_json::Map::new();
    if kind == EntryKind::Void {
        key.insert("of_seq".into(), after.clone());
    } else {
        key.insert("tag_id".into(), json!(tag));
        key.insert("tag_kind".into(), json!("tag"));
        if let Some(item) = item {
            key.insert("item_id".into(), json!(item));
        }
    }
    let field = kind.field().unwrap_or_default().to_owned();
    Line {
        v: 1, seq, prev: "0".repeat(64), at_ms: 1, save_id: save.into(), op_id: None, actor: "operator".into(),
        actor_verified: true, kind, key, field, rev: 1, after: if kind == EntryKind::Void { Value::Null } else { after },
    }
}

fn row(save: Option<&str>, value: Value) -> RowField {
    RowField { save: save.map(str::to_owned), value, rev: 2 }
}

#[test]
fn wp0360_repair_two_tags_one_item() {
    let (a, b) = (t(1), t(2));
    let lines = vec![
        tag_line(1, EntryKind::TagLink, &a, Some("i1"), "s1", json!(true)),
        tag_line(2, EntryKind::TagLink, &b, Some("i1"), "s2", json!(true)),
        tag_line(3, EntryKind::TagName, &a, None, "s3", json!("stage")),
        tag_line(4, EntryKind::TagLink, &b, Some("i1"), "s4", json!(false)),
    ];
    // Two tags on one item fold apart: subject <tag>.<item>.
    let keys: BTreeSet<FieldKey> = lines.iter().filter_map(field_key).collect();
    assert_eq!(keys.len(), 3);
    assert!(keys.contains(&(EntryKind::TagLink, format!("{a}.i1"), "linked".into())));
    assert!(keys.contains(&(EntryKind::TagName, a.clone(), "tag_name".into())));
    let mut rows = BTreeMap::new();
    rows.insert((EntryKind::TagLink, format!("{a}.i1"), "linked".into()), row(Some("s1"), json!(true)));
    // b's row holds s2: s4 never committed.
    rows.insert((EntryKind::TagLink, format!("{b}.i1"), "linked".into()), row(Some("s2"), json!(true)));
    rows.insert((EntryKind::TagName, a.clone(), "tag_name".into()), row(Some("s3"), json!("stage")));
    let plan = plan_repair(&lines, &rows, &HashSet::new());
    assert_eq!((plan.voids.clone(), plan.repairs.len()), (vec![4], 0));
    // Agreement on every kind: nothing to do.
    let agree = plan_repair(&lines[..3], &rows, &HashSet::new());
    assert!(agree.voids.is_empty() && agree.repairs.is_empty());
    // A voided tail line whose save applied after all: a repair line under its own subject.
    let mut voided = lines.clone();
    voided.push(tag_line(5, EntryKind::Void, "", None, "s4", json!(4)));
    rows.insert((EntryKind::TagLink, format!("{b}.i1"), "linked".into()), row(Some("s4"), json!(false)));
    let plan = plan_repair(&voided, &rows, &HashSet::new());
    assert!(plan.voids.is_empty());
    assert_eq!(plan.repairs.len(), 1);
    assert_eq!((plan.repairs[0].key["tag_id"].clone(), plan.repairs[0].field.as_str()), (json!(b), "linked"));
}

#[test]
fn wp0360_repair_link_row_gone_with_item_keeps_lines() {
    let a = t(1);
    let lines = vec![
        tag_line(1, EntryKind::TagLink, &a, Some("gone"), "s1", json!(true)),
        tag_line(2, EntryKind::TagLink, &a, Some("here"), "s2", json!(true)),
        tag_line(3, EntryKind::TagPos, &a, Some("gone"), "s1", json!("a0")),
    ];
    let store = FakeStore::default();
    store.lib("here", 1, "m/here.jpg");
    let (rows, gone) = read_rows(&store, &lines).unwrap();
    assert!(rows.is_empty());
    assert_eq!(gone, ["gone".to_owned()].into_iter().collect());
    // The archive admin deleted 'gone' and its links: committed lines stay. 'here' never committed.
    let plan = plan_repair(&lines, &rows, &gone);
    assert_eq!(plan.voids, vec![2]);
    // Rows read back for every journaled field of the tag kinds (the WP-0364 D1 lesson).
    store.tag(&a, "tag", "Stage");
    store.link(&a, "here", true, None, 1, 1);
    let mut tables = store.tables();
    tables.links.get_mut(&format!("{a}.here")).unwrap()["field_save"] = json!({"linked": "s2"});
    drop(tables);
    let with_name = [lines.clone(), vec![tag_line(4, EntryKind::TagName, &a, None, "s0", json!("Stage")), tag_line(5, EntryKind::TagState, &a, None, "s0", json!("active"))]].concat();
    let (rows, gone) = read_rows(&store, &with_name).unwrap();
    assert_eq!(rows[&(EntryKind::TagLink, format!("{a}.here"), "linked".into())].value, json!(true));
    assert_eq!(rows[&(EntryKind::TagPos, format!("{a}.here"), "tag_pos".into())].value, Value::Null);
    assert_eq!(rows[&(EntryKind::TagName, a.clone(), "tag_name".into())].value, json!("Stage"));
    assert_eq!(rows[&(EntryKind::TagState, a.clone(), "tag_state".into())].save.as_deref(), Some("s0"));
    let plan = plan_repair(&with_name, &rows, &gone);
    assert!(plan.voids.is_empty() && plan.repairs.is_empty(), "{plan:?}");
}

#[test]
fn wp0360_verify_rows_tag_kinds() {
    let (a, m) = (t(1), t(2));
    let store = FakeStore::default();
    store.tag(&a, "album", "Trip");
    store.tag(&m, "tag", "old");
    {
        let mut tables = store.tables();
        let row = tables.tag.get_mut(&m).unwrap();
        row["sb_state"] = json!("merged");
        row["merged_into"] = json!(a);
    }
    store.link(&a, "i1", true, Some("a0"), 1, 1);
    store.link(&a, "i2", false, None, 1, 1);
    let keys = vec![
        (EntryKind::TagName, a.clone(), "tag_name".to_owned()),
        (EntryKind::TagState, m.clone(), "tag_state".to_owned()),
        (EntryKind::TagLink, format!("{a}.i1"), "linked".to_owned()),
        (EntryKind::TagPos, format!("{a}.i1"), "tag_pos".to_owned()),
        (EntryKind::TagLink, format!("{a}.i2"), "linked".to_owned()),
        (EntryKind::TagPos, format!("{a}.i2"), "tag_pos".to_owned()),
        (EntryKind::TagLink, format!("{a}.i9"), "linked".to_owned()),
        (EntryKind::NoteText, "i1".to_owned(), "text".to_owned()),
    ];
    let values = crate::verify::row_values(&store, &keys).unwrap();
    assert_eq!(values.len(), 6, "a missing row and the item kinds are absent");
    assert_eq!(values[&keys[0]], json!("Trip"));
    assert_eq!(values[&keys[1]], json!(format!("merged:{a}")));
    assert_eq!((values[&keys[2]].clone(), values[&keys[3]].clone()), (json!(true), json!("a0")));
    assert_eq!((values[&keys[4]].clone(), values[&keys[5]].clone()), (json!(false), Value::Null));
}
