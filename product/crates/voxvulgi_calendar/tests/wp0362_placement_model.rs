//! WP-0362 (VV-0362-TD-028, TD-030, TD-032; A18, A22): the by-date rule's table, the title rule
//! with Hangul and the days titles name (the paths through the commands are tested in
//! voxvulgi_calendar_io's tests).

use voxvulgi_calendar::placement::{named, wanted_by_date, BookDated, EventWindow};
use voxvulgi_calendar::shelf::title_day;
use voxvulgi_subjects::SubjectName;

fn seoul_ms(day: u32, hour: u32, minute: u32) -> i64 {
    voxvulgi_kernel::when::epoch_ms_of(day, hour * 60 + minute, 540)
}

fn window(id: &str, earliest: u32, latest: u32, offset: Option<i32>, confirmed: bool, active: bool) -> EventWindow {
    EventWindow { event_id: id.into(), earliest_day: earliest, latest_day: latest, offset_min: offset, confirmed, active }
}

fn item(id: &str, ms: Option<i64>) -> BookDated {
    BookDated { item_id: id.into(), upload_at_ms: ms }
}

#[test]
fn wp0362_by_date_table() {
    let a = window("A", 20251130, 20251130, Some(540), true, true);
    let cases: Vec<(&str, Vec<EventWindow>, Option<i64>, Option<&str>)> = vec![
        ("same day", vec![a.clone()], Some(seoul_ms(20251130, 20, 0)), Some("A")),
        ("+1", vec![a.clone()], Some(seoul_ms(20251201, 9, 0)), Some("A")),
        ("+2", vec![a.clone()], Some(seoul_ms(20251202, 23, 59)), Some("A")),
        ("+3", vec![a.clone()], Some(seoul_ms(20251203, 0, 0)), None),
        ("before the day", vec![a.clone()], Some(seoul_ms(20251129, 23, 0)), None),
        ("two confirmed in the window", vec![a.clone(), window("B", 20251201, 20251201, Some(540), true, true)], Some(seoul_ms(20251201, 12, 0)), None),
        ("confirmed plus unconfirmed", vec![a.clone(), window("C", 20251201, 20251201, Some(540), false, true)], Some(seoul_ms(20251201, 12, 0)), Some("A")),
        ("unconfirmed only", vec![window("C", 20251130, 20251130, Some(540), false, true)], Some(seoul_ms(20251130, 12, 0)), None),
        ("retired event", vec![window("D", 20251130, 20251130, Some(540), true, false)], Some(seoul_ms(20251130, 12, 0)), None),
        ("range event, last day +2", vec![window("R", 20251128, 20251130, Some(540), true, true)], Some(seoul_ms(20251202, 12, 0)), Some("R")),
        ("range event, first day", vec![window("R", 20251128, 20251130, Some(540), true, true)], Some(seoul_ms(20251128, 0, 30)), Some("R")),
        // 2025-11-29 15:30 UTC is 30 Nov 00:30 in Seoul
        ("KST midnight, after", vec![a.clone()], Some(seoul_ms(20251130, 0, 30)), Some("A")),
        ("KST midnight, before", vec![a.clone()], Some(seoul_ms(20251129, 23, 59)), None),
        ("unknown offset uses the default zone", vec![window("A", 20251130, 20251130, None, true, true)], Some(seoul_ms(20251130, 0, 30)), Some("A")),
        ("an event in UTC", vec![window("U", 20251130, 20251130, Some(0), true, true)], Some(seoul_ms(20251130, 8, 0)), None),
        ("download date only", vec![a.clone()], None, None),
        ("title date only", vec![a.clone()], None, None),
    ];
    for (name, events, upload, want) in cases {
        let got = wanted_by_date(&events, &[item("i1", upload)], 540);
        assert_eq!(got.get("i1").map(String::as_str), want, "{name}");
    }
}

#[test]
fn wp0362_named_and_title_days() {
    let names = |list: &[&str]| list.iter().map(|n| SubjectName { name: n.to_string(), fold: voxvulgi_annotations::fold_tag_name(n), r#match: true }).collect::<Vec<_>>();
    let mma = names(&["MMA red carpet", "멜론뮤직어워드"]);
    assert!(named(&mma, &["[4K] MMA red carpet summer"]));
    assert!(named(&mma, &["2025 멜론뮤직어워드 써머 직캠"]));
    assert!(named(&mma, &["멜론뮤직어워드에서"]), "Hangul anywhere");
    assert!(!named(&mma, &["MMA red carpets"]));
    assert!(!named(&mma, &["summer vlog"]));
    for (title, want) in [
        ("251130 써머 직캠", Some(20251130)), ("[4K] 2025-11-30 fancam", Some(20251130)), ("2025.11.30 airport", Some(20251130)), ("x251130y", Some(20251130)),
        ("251130 and 251201", None), ("251130 again 251130", Some(20251130)), ("1251130", None), ("2025-11-31", None), ("2025-11-30-1", Some(20251130)), ("no date", None),
        ("20251130", None), ("2025.11-30", None),
    ] {
        assert_eq!(title_day(title), want, "{title}");
    }
}

