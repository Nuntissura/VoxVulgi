//! WP-0362 (VV-0362-TD-006, TD-007, TD-036; A05, A06): the notes' time shape and day bounds, and
//! the eight calendar kinds.

use voxvulgi_kernel::when::{add_days, bounds, day_of, fixed_offset, instant, is_real_day, DayBounds, Precision, When};
use voxvulgi_kernel::{subject_of, value_kind_for_field, EntryKind};

fn w(value: &str, precision: Precision) -> When {
    When::new(value, precision)
}

fn b(earliest: u32, latest: u32) -> Option<DayBounds> {
    Some(DayBounds { earliest, latest })
}

#[test]
fn wp0362_when_bounds_table() {
    use Precision::*;
    let table: Vec<(When, Option<When>, Option<DayBounds>)> = vec![
        (w("2026", Year), None, b(2026_01_01, 2026_12_31)),
        (w("2026-07-15", Year), None, b(2026_01_01, 2026_12_31)),
        (w("2026-12", Month), None, b(2026_12_01, 2026_12_31)),
        (w("2024-02", Month), None, b(2024_02_01, 2024_02_29)),
        (w("2026-02", Month), None, b(2026_02_01, 2026_02_28)),
        (w("2026-12-14", Date), None, b(2026_12_14, 2026_12_14)),
        (w("2026-08-08T18:00:00+09:00", Minute), None, b(2026_08_08, 2026_08_08)),
        // the window's event-page shape (lead decision mt05-points): minute with the fixed offset
        (w("2026-12-06T19:00:00+09:00", Minute), None, b(2026_12_06, 2026_12_06)),
        (w("2026-12-06T23:30:00-05:00", Minute), None, b(2026_12_06, 2026_12_06)),
        (w("2026-08-08T18:00:05.250+09:00", Second), None, b(2026_08_08, 2026_08_08)),
        (w("2026-08-08T18:00", Minute), None, b(2026_08_08, 2026_08_08)),
        (w("2026-12-01", Approximate), None, b(2026_11_28, 2026_12_04)),
        (w("2026-12", Approximate), None, b(2026_11_28, 2027_01_03)),
        // a range: start {precision range} with end {precision date} (the window's shape)
        (w("2026-12-14", Range), Some(w("2026-12-15", Date)), b(2026_12_14, 2026_12_15)),
        (w("2026-12-14", Range), Some(w("2027-01-02", Date)), b(2026_12_14, 2027_01_02)),
        (w("2026-12", Range), Some(w("2027-02", Month)), b(2026_12_01, 2027_02_28)),
        (w("2026-12-14", Range), None, b(2026_12_14, 2026_12_14)),
        (w("2026-12-14", Date), Some(w("2026-12-16", Date)), b(2026_12_14, 2026_12_16)),
        // leap days
        (w("2024-02-29", Date), None, b(2024_02_29, 2024_02_29)),
        (w("2000-02-29", Date), None, b(2000_02_29, 2000_02_29)),
        (w("2026-02-29", Date), None, None),
        (w("1900-02-29", Date), None, None),
        (w("2100-02-29", Date), None, None),
        // refused days and shapes
        (w("2026-11-31", Date), None, None),
        (w("2026-13", Month), None, None),
        (w("1899-12-31", Date), None, None),
        (w("2101-01-01", Date), None, None),
        (w("1900-01-01", Date), None, b(1900_01_01, 1900_01_01)),
        (w("2100-12-31", Date), None, b(2100_12_31, 2100_12_31)),
        (w("14 dec", Date), None, None),
        (w("", Date), None, None),
        (w("2026", Date), None, None),
        (w("20261214", Date), None, None),
        (w("2026-12-14", Date), Some(w("2026-12-13", Date)), None),
        // not published: refused for the calendar
        (w("", NotPublished), None, None),
        (w("2026-12-14", NotPublished), None, None),
        (w("2026-12-14", Date), Some(w("", NotPublished)), None),
    ];
    for (start, end, want) in &table {
        assert_eq!(bounds(start, end.as_ref()).ok(), *want, "{start:?} {end:?}");
    }
    assert!(table.len() >= 30);
    // every precision has a wire word and parses back
    for p in Precision::ALL {
        assert_eq!(Precision::parse(p.as_str()), Some(p));
        assert_eq!(serde_json::to_value(p).unwrap(), serde_json::json!(p.as_str()));
    }
    assert_eq!(Precision::NotPublished.as_str(), "not-published");
    let parsed: When = serde_json::from_value(serde_json::json!({"value": "2026-08-08", "precision": "date", "timezone": "Asia/Seoul", "basis": "official", "confidence": "high"})).unwrap();
    assert_eq!(parsed.timezone.as_deref(), Some("Asia/Seoul"));
    assert!(serde_json::from_value::<When>(serde_json::json!({"value": "x", "precision": "week"})).is_err());
}

#[test]
fn wp0362_day_of_across_midnights() {
    // 2026-12-05 15:30 UTC is 2026-12-06 00:30 in Seoul
    let ms = instant("2026-12-05T15:30:00Z").unwrap().0;
    assert_eq!(day_of(ms, 0), 2026_12_05);
    assert_eq!(day_of(ms, 540), 2026_12_06);
    assert_eq!(day_of(ms, -300), 2026_12_05);
    // one ms before the KST midnight
    let before = instant("2026-12-05T23:59:59.999+09:00").unwrap().0;
    assert_eq!(day_of(before, 540), 2026_12_05);
    assert_eq!(day_of(before + 1, 540), 2026_12_06);
    // the UTC midnight
    let utc = instant("2026-12-06T00:00:00Z").unwrap().0;
    assert_eq!((day_of(utc - 1, 0), day_of(utc, 0)), (2026_12_05, 2026_12_06));
    assert_eq!(day_of(utc - 1, 540), 2026_12_06);
    // before 1970
    assert_eq!(day_of(instant("1969-12-31T23:00:00Z").unwrap().0, 0), 1969_12_31);
    assert_eq!(day_of(-1, 0), 1969_12_31);
}

#[test]
fn wp0362_instant_offsets_and_zones() {
    let (ms, off) = instant("2026-08-08T18:00:00+09:00").unwrap();
    assert_eq!(off, 540);
    assert_eq!(instant("2026-08-08T09:00:00Z").unwrap().0, ms);
    assert_eq!(instant("2026-08-08 09:00Z").unwrap().0, ms);
    assert_eq!(instant("2026-08-08T04:00:00-05:00"), Some((ms, -300)));
    assert_eq!(instant("2026-08-08T18:00+0900"), Some((ms, 540)));
    for bad in ["2026-08-08", "2026-08-08T18:00:00", "2026-08-08T25:00:00Z", "2026-02-30T10:00:00Z", "x", "2026-08-08T18:00:00+24:00"] {
        assert_eq!(instant(bad), None, "{bad}");
    }
    for (zone, offset) in [("Asia/Seoul", Some(540)), ("KST", Some(540)), ("asia/tokyo", Some(540)), ("JST", Some(540)), ("Asia/Taipei", Some(480)), ("Asia/Shanghai", Some(480)), ("Asia/Bangkok", Some(420)), ("UTC", Some(0)), ("Europe/Brussels", None), ("America/New_York", None), ("", None)] {
        assert_eq!(fixed_offset(zone), offset, "{zone}");
    }
    assert!(is_real_day(2024_02_29) && !is_real_day(2026_02_29) && !is_real_day(2026_00_10) && !is_real_day(0));
    assert_eq!(add_days(2026_12_31, 1), 2027_01_01);
    assert_eq!(add_days(2027_03_01, -1), 2027_02_28);
    assert_eq!(add_days(2028_03_01, -1), 2028_02_29);
    // day arithmetic round trips, weekdays and day distances
    for day in [1900_01_01, 1999_12_31, 2000_02_29, 2024_02_29, 2026_12_31, 2100_12_31] {
        assert_eq!(add_days(add_days(day, 400), -400), day);
        assert!(is_real_day(day));
    }
    assert_eq!(add_days(2026_02_28, 1), 2026_03_01);
    assert_eq!(add_days(2024_02_28, 1), 2024_02_29);
    assert_eq!(voxvulgi_kernel::when::weekday(2026_12_05), 5, "Sat 5 Dec 2026");
    assert_eq!(voxvulgi_kernel::when::days_between(2026_12_05, 2027_01_20), 46);
}

fn map(pairs: &[(&str, serde_json::Value)]) -> serde_json::Map<String, serde_json::Value> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
}

#[test]
fn wp0362_calendar_kinds_wire_names_fields_and_subjects() {
    let kinds = [
        (EntryKind::EventDef, "event.def", "event_def"),
        (EntryKind::EventOrigin, "event.origin", "event_origin"),
        (EntryKind::EventConfirm, "event.confirm", "event_confirmed"),
        (EntryKind::EventState, "event.state", "event_state"),
        (EntryKind::EventPlace, "event.place", "placement"),
        (EntryKind::EventAttach, "event.attach", "attachment"),
        (EntryKind::CalendarImport, "calendar.import", "cal_import"),
        (EntryKind::VaultLink, "vault.link", "vault_link"),
    ];
    for (kind, wire, field) in kinds {
        assert_eq!(kind.as_str(), wire);
        assert_eq!(serde_json::to_value(kind).unwrap(), serde_json::json!(wire));
        assert_eq!(EntryKind::from_wire(wire), kind);
        assert_eq!(kind.field(), Some(field));
        assert_eq!(value_kind_for_field(field), Some(kind));
        assert!(!kind.is_unknown());
    }
    assert_eq!(EntryKind::CALENDAR_KINDS.map(EntryKind::as_str), kinds.map(|(_, w, _)| w));
    assert_eq!(EntryKind::VALUE_KINDS.len(), 26);
    assert_eq!(EntryKind::VALUE_KINDS[18..], EntryKind::CALENDAR_KINDS);
    let fields: std::collections::BTreeSet<&str> = EntryKind::VALUE_KINDS.iter().filter_map(|k| k.field()).collect();
    assert_eq!(fields.len(), 26, "fields unique across all value kinds");
    assert!(EntryKind::BatchDef < EntryKind::EventDef && EntryKind::VaultLink < EntryKind::Void);
    let e = "e".repeat(64);
    let event = map(&[("event_id", serde_json::json!(e))]);
    let mut place = map(&[("item_id", serde_json::json!("i1")), ("media_path", serde_json::Value::Null), ("service", serde_json::Value::Null), ("media_id", serde_json::Value::Null), ("hash", serde_json::Value::Null)]);
    place.insert("event_id".into(), serde_json::json!(e));
    let attach = map(&[("attachment_id", serde_json::json!("a".repeat(64))), ("event_id", serde_json::json!(e))]);
    let import = map(&[("import_id", serde_json::json!("b".repeat(64)))]);
    let link = map(&[("vault_id", serde_json::json!("KTL-MBR-odd-youth-summer"))]);
    for kind in [EntryKind::EventDef, EntryKind::EventOrigin, EntryKind::EventConfirm, EntryKind::EventState] {
        assert_eq!(subject_of(kind, &event), Some(e.clone()));
    }
    assert_eq!(subject_of(EntryKind::EventPlace, &place), Some(format!("{e}.i1")), "one subject per placement (lead decision mt02-stubs)");
    assert_eq!(subject_of(EntryKind::EventPlace, &event), None);
    assert_eq!(subject_of(EntryKind::EventAttach, &attach), Some("a".repeat(64)));
    assert_eq!(subject_of(EntryKind::CalendarImport, &import), Some("b".repeat(64)));
    assert_eq!(subject_of(EntryKind::VaultLink, &link), Some("KTL-MBR-odd-youth-summer".into()));
    // an item kind on a placement key still names the item
    assert_eq!(subject_of(EntryKind::ItemHidden, &place), Some("i1".into()));
    // the WP-0361 Unknown path still takes a planted unknown kind
    assert!(EntryKind::from_wire("future.kind").is_unknown());
    assert_eq!(subject_of(EntryKind::from_wire("future.kind"), &event), None);
}
