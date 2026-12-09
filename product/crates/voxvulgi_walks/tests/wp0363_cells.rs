//! WP-0363 A08 and A09 (decision cell-rule): window_of, source_cell and event_cell over every rule,
//! and the generated never-green cases: a missing undated item first seen on or after an event's
//! first day, or with no first-seen time, never lets a source cover the event; an upload time of 0
//! or less behaves exactly like none; a source with any undated listed item never starts after.

mod support;

use support::*;
use voxvulgi_calendar::EventRow;
use voxvulgi_walks::{event_cell, measure_source, source_cell, window_of, EventWindow, KnownSource, LimitProof, MemberFact, SourceCell, SubscriptionFacts, WalkRow};

const KEY: &str = "00112233445566778899aabbccddeeff";

fn window(first: u32, last: u32, offset: i32) -> EventWindow {
    EventWindow { event_id: eid("e"), first_day: first, last_day: voxvulgi_kernel::when::add_days(last, 2), offset_min: offset, ev_rev: 7 }
}

fn june() -> EventWindow {
    window(20260615, 20260615, 540)
}

fn m(id: &str, listed: i64, downloaded: bool, upload: Option<i64>, first_seen: Option<i64>) -> MemberFact {
    MemberFact { media_id: id.into(), first_seen_ms: first_seen, listed_ms: Some(listed), downloaded, operator_deleted: false, upload_ms: upload }
}

/// Members read at `at`: three dated, downloaded items from 2025 plus `extra`.
fn members(at: i64, extra: Vec<MemberFact>) -> Vec<MemberFact> {
    let mut out: Vec<MemberFact> = (0..3).map(|i| m(&format!("v{i}"), at, true, Some(noon(20250301) + i * DAY_MS), Some(noon(20250301)))).collect();
    out.extend(extra);
    out
}

/// The walks of one subscription checked at `success` (error time `error`, limit, members).
fn walks(success: Option<i64>, error: Option<i64>, limit: LimitProof, list: Vec<MemberFact>) -> (WalkRow, Option<WalkRow>) {
    let mut ev = evidence("youtube", "sub-1", "https://www.youtube.com/@cell", success, error);
    ev.page_limit = None;
    measure_source(KEY, &[SubscriptionFacts { evidence: ev, limit, members: list }], None, now_ms())
}

fn known(w: (WalkRow, Option<WalkRow>)) -> KnownSource {
    KnownSource { source_key: KEY.into(), out_of_reach: false, via_group: false, last: Some(w.0), clean: w.1.filter(|c| c.qualifies) }
}

/// A source read to its end at `at` with `extra` members.
fn read(at: i64, extra: Vec<MemberFact>) -> KnownSource {
    known(walks(Some(at), None, LimitProof::None, members(at, extra)))
}

fn got(c: &SourceCell) -> (Option<&str>, &str, Option<i64>, Option<i64>) {
    (c.s.as_deref(), c.r.as_str(), c.a, c.b)
}

#[test]
fn wp0363_window_of() {
    let ev = |first: u32, last: u32, offset: Option<i32>| EventRow { event_id: eid("w"), earliest_day: first, latest_day: last, offset_min: offset, rev: 4, ..EventRow::default() };
    let w = window_of(&ev(20260615, 20260615, None), 540).unwrap();
    assert_eq!((w.first_day, w.last_day, w.offset_min, w.ev_rev), (20260615, 20260617, 540, 4));
    let month = window_of(&ev(20260601, 20260630, Some(-300)), 540).unwrap();
    assert_eq!((month.first_day, month.last_day, month.offset_min), (20260601, 20260702, -300));
    let range = window_of(&ev(20261230, 20270101, None), 540).unwrap();
    assert_eq!((range.first_day, range.last_day), (20261230, 20270103));
    for (a, b) in [(0, 20260615), (20260615, 0), (20260230, 20260301), (20260615, 20261301)] {
        assert_eq!(window_of(&ev(a, b, None), 540), None, "{a} {b}");
    }
}

#[test]
fn wp0363_source_cell_table() {
    let w = june();
    let (first, last) = (w.first_day, w.last_day);
    let at = noon(20261201);
    let d = |day: u32| day as i64;
    // out of reach, never measured, subscription gone
    let oor = KnownSource { source_key: KEY.into(), out_of_reach: true, via_group: true, ..KnownSource::default() };
    let c = source_cell(&w, &oor);
    assert_eq!((c.g.as_str(), got(&c), c.v), ("out_of_reach", (None, "out_of_reach", None, None), true));
    assert_eq!(got(&source_cell(&w, &KnownSource { source_key: KEY.into(), ..KnownSource::default() })), (Some("open"), "not_measured", None, None));
    let mut gone = read(at, vec![]);
    gone.last = Some(measure_source(KEY, &[], None, now_ms()).0);
    assert_eq!(got(&source_cell(&w, &gone)), (Some("open"), "subscription_gone", None, None));
    // no clean walk: open with the last walk's reason and numbers (instants as days)
    let failed_at = noon(20261202) + 3_600_000;
    let cases: Vec<(&str, (WalkRow, Option<WalkRow>), (Option<&str>, &str, Option<i64>, Option<i64>))> = vec![
        ("never checked", walks(None, None, LimitProof::Unproven, members(at, vec![])), (Some("open"), "never_checked", None, None)),
        ("failed", walks(None, Some(failed_at), LimitProof::Unproven, members(at, vec![])), (Some("open"), "failed", Some(20261202), None)),
        ("limited", walks(Some(at), None, LimitProof::Limited(Some(50)), members(at, vec![])), (Some("open"), "limited", Some(50), None)),
        ("limited without a number", walks(Some(at), None, LimitProof::Limited(None), members(at, vec![])), (Some("open"), "limited", None, None)),
        ("not measured", walks(Some(at), None, LimitProof::Unproven, members(at, vec![])), (Some("open"), "not_measured", None, None)),
        ("empty listing", walks(Some(at), None, LimitProof::None, vec![]), (Some("open"), "empty_listing", None, None)),
        ("vanished", walks(Some(at), None, LimitProof::None, members(at, (0..3).map(|i| m(&format!("g{i}"), at - 30 * DAY_MS, false, None, None)).collect())), (Some("open"), "vanished", Some(3), None)),
    ];
    for (name, w2, want) in cases {
        assert_eq!(got(&source_cell(&w, &known(w2))), want, "{name}");
    }
    // the read day against the window
    let read_on = |day: u32| read(noon(day), vec![]);
    assert_eq!(got(&source_cell(&w, &read_on(20260610))), (Some("open"), "not_read_since", Some(d(20260610)), None), "read before the first day");
    assert_eq!(got(&source_cell(&w, &read_on(first))), (Some("open"), "not_read_since", Some(d(first)), Some(d(last))), "read on the first day: too early to count");
    assert_eq!(got(&source_cell(&w, &read_on(last))), (Some("open"), "not_read_since", Some(d(last)), Some(d(last))), "read inside the window");
    assert_eq!(got(&source_cell(&w, &read_on(20260618))), (Some("covered"), "read_past", Some(20260618), Some(0)), "read after the window");
    // a clean walk read too early and a later failed check: the last walk's reason
    let mut early_then_failed = known(walks(Some(noon(20260610)), Some(noon(20260620)), LimitProof::None, members(noon(20260610), vec![])));
    assert!(early_then_failed.clean.is_some());
    assert_eq!(got(&source_cell(&w, &early_then_failed)), (Some("open"), "failed", Some(20260620), None));
    early_then_failed.last = None;
    assert_eq!(got(&source_cell(&w, &early_then_failed)).1, "not_measured");
    // the start: proven before, inside and after the window, and not proven
    let starting = |first_upload: u32, undated: bool| {
        let mut list: Vec<MemberFact> = (0..2).map(|i| m(&format!("s{i}"), at, true, Some(noon(first_upload) + i * DAY_MS), Some(noon(first_upload)))).collect();
        if undated {
            list.push(m("u", at, true, None, Some(noon(first_upload))));
        }
        known(walks(Some(at), None, LimitProof::None, list))
    };
    assert_eq!(got(&source_cell(&w, &starting(20250101, false))), (Some("covered"), "read_past", Some(20261201), Some(0)));
    assert_eq!(got(&source_cell(&w, &starting(20260616, false))), (Some("covered"), "read_past", Some(20261201), Some(0)), "a start inside the window");
    assert_eq!(got(&source_cell(&w, &starting(20260618, false))), (Some("starts_after"), "starts_later", Some(20260618), None));
    assert_eq!(got(&source_cell(&w, &starting(20260618, true))), (Some("covered"), "read_past", Some(20261201), Some(1)), "an unproven start never starts after");
    // dated missing items: the first day, the last day, the last day plus 2 and plus 3
    for (day, open) in [(20260614, false), (first, true), (20260615, true), (20260617, true), (20260618, false)] {
        let c = source_cell(&w, &read(at, vec![m("x", at, false, Some(noon(day)), Some(noon(day)))]));
        let want = if open { (Some("open"), "not_downloaded", Some(1), Some(0)) } else { (Some("covered"), "read_past", Some(20261201), Some(0)) };
        assert_eq!(got(&c), want, "dated missing on {day}");
    }
    // undated missing items by first-seen day; one without a first-seen time blocks every window
    for (day, open) in [(20260614, false), (first, true), (20260616, true), (20260620, true)] {
        let c = source_cell(&w, &read(at, vec![m("x", at, false, None, Some(noon(day)))]));
        let want = if open { (Some("open"), "not_downloaded", Some(1), Some(1)) } else { (Some("covered"), "read_past", Some(20261201), Some(1)) };
        assert_eq!(got(&c), want, "undated missing first seen {day}");
    }
    for event_day in [20200101, 20260615, 20261120] {
        let c = source_cell(&window(event_day, event_day, 540), &read(at, vec![m("x", at, false, None, None)]));
        assert_eq!(got(&c), (Some("open"), "not_downloaded", Some(1), Some(1)), "no first-seen time on {event_day}");
    }
    // over: open with the totals
    let mut over = read(at, vec![m("x", at, false, Some(noon(20200101)), Some(noon(20200101))), m("y", at, false, None, Some(noon(20200101)))]);
    over.clean.as_mut().unwrap().over = true;
    assert_eq!(got(&source_cell(&w, &over)), (Some("open"), "not_downloaded", Some(2), Some(1)));
    // covered after a later failed check
    let failed_later = known(walks(Some(at), Some(noon(20261203)), LimitProof::None, members(at, vec![])));
    assert_eq!(got(&source_cell(&w, &failed_later)), (Some("covered"), "read_past_then_failed", Some(20261201), Some(20261203)));
}

#[test]
fn wp0363_source_cell_offsets() {
    // 2026-06-17 23:30 UTC is 2026-06-18 08:30 in Seoul
    let upload = voxvulgi_kernel::when::epoch_ms_of(20260617, 23 * 60 + 30, 0);
    let at = noon(20261201);
    let source = read(at, vec![m("x", at, false, Some(upload), Some(upload))]);
    let seoul = window(20260615, 20260615, 540);
    let utc = window(20260615, 20260615, 0);
    assert_eq!(got(&source_cell(&seoul, &source)).0, Some("covered"), "in Seoul the upload is a day after the window");
    assert_eq!(got(&source_cell(&utc, &source)), (Some("open"), "not_downloaded", Some(1), Some(0)), "in the event's own offset it is inside");
    // the read day in the event's offset: read at 2026-06-18 00:30 Seoul = 2026-06-17 15:30 UTC
    let read_at = voxvulgi_kernel::when::epoch_ms_of(20260618, 30, 540);
    let src = read(read_at, vec![]);
    assert_eq!(got(&source_cell(&seoul, &src)).1, "read_past");
    assert_eq!(got(&source_cell(&utc, &src)), (Some("open"), "not_read_since", Some(20260617), Some(20260617)));
}

#[test]
fn wp0363_event_cell() {
    let w = june();
    let at = noon(20261201);
    let cover = |key: &str| KnownSource { source_key: key.into(), ..read(at, vec![]) };
    let open = |key: &str| KnownSource { source_key: key.into(), ..read(at, vec![m("x", at, false, Some(noon(20260615)), None)]) };
    let oor = |key: &str| KnownSource { source_key: key.into(), out_of_reach: true, ..KnownSource::default() };
    let now = now_ms();
    let cell = |has: bool, sources: Vec<KnownSource>| event_cell(&w, has, &sources, now);
    let c = cell(false, vec![]);
    assert_eq!((c.colour.as_str(), c.label.as_str(), c.reason.as_str(), c.n, c.m, c.as_of_day), ("grey", "no_source", "no_subject", 0, 0, None));
    let c = cell(true, vec![oor("c1"), oor("a1"), oor("b1")]);
    assert_eq!((c.colour.as_str(), c.reason.as_str(), c.a, c.n, c.m, c.oor, c.reach, c.as_of_day), ("grey", "only_out_of_reach", Some(3), 0, 3, 3, 0, None));
    let c = cell(true, vec![cover("b2"), oor("a2"), open("c2")]);
    assert_eq!((c.colour.as_str(), c.label.as_str(), c.reason.as_str(), c.a, c.b, c.n, c.m, c.oor, c.reach), ("amber", "partly", "not_downloaded", Some(1), Some(0), 1, 3, 1, 2));
    let order: Vec<(String, String)> = c.cells().into_iter().map(|s| (s.k, s.g)).collect();
    assert_eq!(order, vec![("b2".into(), "reachable".into()), ("c2".into(), "reachable".into()), ("a2".into(), "out_of_reach".into())], "reachable first, then out of reach, each by key");
    assert_eq!((c.event_id.clone(), c.ev_rev, c.rule, c.measured_at_ms), (w.event_id.clone(), 7, 1, now));
    assert_eq!(c.hash, c.content_hash());
    // as_of_day: the Seoul day of the oldest look at a reachable source
    let mut older = cover("d3");
    older.last.as_mut().unwrap().measured_at_ms = voxvulgi_kernel::when::epoch_ms_of(20261203, 23 * 60 + 50, 540);
    let mut newer = cover("e3");
    newer.last.as_mut().unwrap().measured_at_ms = noon(20261206);
    let mut out = oor("a3");
    out.last = Some(WalkRow { measured_at_ms: noon(20240101), ..WalkRow::default() });
    let c = cell(true, vec![older, newer, out]);
    assert_eq!((c.colour.as_str(), c.label.as_str(), c.n, c.m, c.as_of_day), ("green", "dug", 2, 3, Some(20261203)));
    // at most 128 entries in cells_json; N and M count all
    let many: Vec<KnownSource> = (0..140).map(|i| cover(&format!("k{i:03}"))).chain((0..5).map(|i| oor(&format!("o{i}")))).collect();
    let c = cell(true, many);
    assert_eq!((c.cells().len(), c.n, c.m, c.oor), (128, 140, 145, 5));
    // the hash ignores measured_at_ms only
    let a = event_cell(&w, true, &[cover("x")], now);
    let b = event_cell(&w, true, &[cover("x")], now + 5);
    assert_eq!(a.hash, b.hash);
    assert_ne!(a.hash, event_cell(&EventWindow { ev_rev: 8, ..w.clone() }, true, &[cover("x")], now).hash, "ev_rev is in the hash");
}

/// A small deterministic generator.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % n
    }
}

#[test]
fn wp0363_generated_never_green_from_an_unknown_date() {
    let mut rng = Lcg(0x0363);
    let mut checked = 0;
    for case in 0..200 {
        let first = voxvulgi_kernel::when::add_days(20250101, rng.next(500) as i32);
        let last = voxvulgi_kernel::when::add_days(first, rng.next(3) as i32);
        let offset = [540, 0, -300, 330][rng.next(4) as usize];
        let w = window(first, last, offset);
        let at = voxvulgi_kernel::when::epoch_ms_of(voxvulgi_kernel::when::add_days(last, 10 + rng.next(300) as i32), 600, 540);
        let mut extra: Vec<MemberFact> = (0..rng.next(4)).map(|i| m(&format!("ok{i}"), at, true, Some(noon(20240101) + i as i64 * DAY_MS), Some(noon(20240101)))).collect();
        // the hazard: a missing undated item first seen on or after the first day, or never seen
        let seen = match rng.next(3) {
            0 => None,
            k => Some(voxvulgi_kernel::when::epoch_ms_of(voxvulgi_kernel::when::add_days(first, (rng.next(40) * (k - 1)) as i32), rng.next(1_440) as u32, offset)),
        };
        let upload = [None, Some(0), Some(-1), Some(-86_400_000)][rng.next(4) as usize];
        extra.push(m("hazard", at, false, upload, seen));
        let source = read(at, extra.clone());
        let cell = source_cell(&w, &source);
        assert_ne!(cell.s.as_deref(), Some("covered"), "case {case}: {cell:?}");
        assert_ne!(cell.s.as_deref(), Some("starts_after"), "case {case}");
        // an upload time of 0 or less behaves exactly like none
        let mut plain = extra;
        plain.last_mut().unwrap().upload_ms = None;
        assert_eq!(source_cell(&w, &read(at, plain)), cell, "case {case}");
        checked += 1;
    }
    assert_eq!(checked, 200);
    // any undated listed item (downloaded or not) keeps a source from starting after
    let mut rng = Lcg(0x5eed);
    for case in 0..200 {
        let event = voxvulgi_kernel::when::add_days(20240101, rng.next(300) as i32);
        let w = window(event, event, 540);
        let start = voxvulgi_kernel::when::add_days(event, 3 + rng.next(200) as i32);
        let at = noon(voxvulgi_kernel::when::add_days(start, 400));
        let mut list: Vec<MemberFact> = (0..1 + rng.next(5)).map(|i| m(&format!("d{i}"), at, true, Some(noon(start) + i as i64 * DAY_MS), Some(noon(start)))).collect();
        let proven = known(walks(Some(at), None, LimitProof::None, list.clone()));
        assert_eq!(source_cell(&w, &proven).s.as_deref(), Some("starts_after"), "case {case}: a proven start after the window");
        let first_seen = if rng.next(2) == 0 { Some(noon(start)) } else { None };
        list.push(m("undated", at, rng.next(2) == 0, [None, Some(0), Some(-3)][rng.next(3) as usize], first_seen));
        assert_ne!(source_cell(&w, &known(walks(Some(at), None, LimitProof::None, list))).s.as_deref(), Some("starts_after"), "case {case}: an unproven start");
    }
}
