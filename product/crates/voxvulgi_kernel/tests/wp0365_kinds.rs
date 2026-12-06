//! WP-0365 (VV-0365-TD-026, A04): the two kinds of an old job brought in: wire names, unique
//! fields, 18 value kinds and their fold subjects.

use voxvulgi_kernel::{subject_of, value_kind_for_field, EntryKind};

fn map(pairs: &[(&str, serde_json::Value)]) -> serde_json::Map<String, serde_json::Value> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
}

#[test]
fn wp0365_adopt_kinds_wire_names_fields_and_subjects() {
    let kinds = [(EntryKind::CaptureDef, "capture.def", "capture"), (EntryKind::BatchDef, "batch.def", "batch_def")];
    for (kind, wire, field) in kinds {
        assert_eq!(kind.as_str(), wire);
        assert_eq!(serde_json::to_value(kind).unwrap(), serde_json::json!(wire));
        assert_eq!(serde_json::from_value::<EntryKind>(serde_json::json!(wire)).unwrap(), kind);
        assert_eq!(EntryKind::from_wire(wire), kind);
        assert_eq!(kind.field(), Some(field));
        assert_eq!(value_kind_for_field(field), Some(kind));
        assert!(!kind.is_unknown());
    }
    assert_eq!(EntryKind::VALUE_KINDS.len(), 26); // WP-0362: 18 to 26
    assert_eq!(EntryKind::VALUE_KINDS[16..18], EntryKind::ADOPT_KINDS); // WP-0362: the calendar kinds follow
    assert_eq!(EntryKind::VALUE_KINDS[..16].last(), Some(&EntryKind::BookHidden));
    let fields: std::collections::BTreeSet<&str> = EntryKind::VALUE_KINDS.iter().filter_map(|k| k.field()).collect();
    assert_eq!(fields.len(), 26, "fields unique across all value kinds"); // WP-0362: 18 to 26
    assert!(EntryKind::BookHidden < EntryKind::CaptureDef && EntryKind::BatchDef < EntryKind::Void);
    let capture = map(&[("capture_id", serde_json::json!("c".repeat(64))), ("batch_id", serde_json::json!("b".repeat(64))), ("scrape_id", serde_json::json!("a".repeat(64)))]);
    let batch = map(&[("batch_id", serde_json::json!("b".repeat(64)))]);
    assert_eq!(subject_of(EntryKind::CaptureDef, &capture), Some("c".repeat(64)));
    assert_eq!(subject_of(EntryKind::BatchDef, &batch), Some("b".repeat(64)));
    assert_eq!(subject_of(EntryKind::BatchDef, &capture), Some("b".repeat(64)), "a capture key also names its batch");
    assert_eq!(subject_of(EntryKind::CaptureDef, &batch), None);
    assert_eq!(subject_of(value_kind_for_field("capture").unwrap(), &capture), Some("c".repeat(64)));
    // the earlier names are unchanged and an unknown name still decodes as Unknown
    assert_eq!(EntryKind::from_wire("book.hidden"), EntryKind::BookHidden);
    assert!(EntryKind::from_wire("capture.link").is_unknown());
}
