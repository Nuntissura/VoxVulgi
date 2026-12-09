//! WP-0363 A06: the colour rule of voxvulgi_annotations::depth (decision cell-rule;
//! VV-0356-POLICY-023): first_match over every row in its literal order, month_colour, the wire
//! words and the 21 reason codes against the contract's interface.reasons.

use std::path::Path;

use voxvulgi_annotations::depth::{first_match, known_reason, month_colour, CellState, Colour, EventColour, Label, Reachable, REASONS};

fn src(state: CellState, reason: &'static str, a: Option<i64>, b: Option<i64>, start_day: Option<u32>) -> Reachable {
    Reachable { state, reason, a, b, start_day }
}

fn covered() -> Reachable {
    src(CellState::Covered, "read_past", Some(20261201), Some(0), None)
}

fn starts(day: u32) -> Reachable {
    src(CellState::StartsAfter, "starts_later", Some(day as i64), None, Some(day))
}

fn open(reason: &'static str, a: Option<i64>, b: Option<i64>) -> Reachable {
    src(CellState::Open, reason, a, b, None)
}

/// (colour, label, reason, n, m, out_of_reach, reachable, since_day, a, b)
type Want = (Colour, Label, &'static str, u32, u32, u32, u32, Option<u32>, Option<i64>, Option<i64>);

fn check(name: &str, got: EventColour, want: Want) {
    let (colour, label, reason, n, m, oor, reach, since, a, b) = want;
    assert_eq!(
        (got.colour, got.label, got.reason, got.n, got.m, got.out_of_reach, got.reachable, got.since_day, got.a, got.b),
        (colour, label, reason, n, m, oor, reach, since, a, b),
        "{name}"
    );
}

#[test]
fn wp0363_first_match_table() {
    use CellState::*;
    use Colour::*;
    use Label::*;
    let cases: Vec<(&str, bool, Vec<Reachable>, u32, bool, Want)> = vec![
        // (a) no reachable source
        ("no subject", false, vec![], 0, false, (Grey, NoSource, "no_subject", 0, 0, 0, 0, None, None, None)),
        ("no subject, out-of-reach sources do not matter", false, vec![], 2, false, (Grey, NoSource, "no_subject", 0, 2, 2, 0, None, None, None)),
        ("subject without a source", true, vec![], 0, false, (Grey, NoSource, "no_source", 0, 0, 0, 0, None, None, None)),
        ("only out of reach", true, vec![], 3, false, (Grey, NoSource, "only_out_of_reach", 0, 3, 3, 0, None, Some(3), None)),
        ("no reachable source with a fetchable link left", true, vec![], 0, true, (Grey, NoSource, "no_source", 0, 0, 0, 0, None, None, None)),
        // (b) every reachable source starts after: the earliest proven start
        ("one starts after", true, vec![starts(20250301)], 0, false, (Grey, BeforeStart, "before_start", 0, 1, 0, 1, Some(20250301), None, None)),
        ("all start after, earliest day", true, vec![starts(20250601), starts(20250301)], 1, false, (Grey, BeforeStart, "before_start", 0, 3, 1, 2, Some(20250301), None, None)),
        ("all start after beats a fetchable link", true, vec![starts(20250301)], 0, true, (Grey, BeforeStart, "before_start", 0, 1, 0, 1, Some(20250301), None, None)),
        // (c) none covered
        ("one open", true, vec![open("never_checked", None, None)], 0, false, (Grey, NotStarted, "never_checked", 0, 1, 0, 1, None, None, None)),
        ("one open with numbers", true, vec![open("not_downloaded", Some(2), Some(0))], 0, false, (Grey, NotStarted, "not_downloaded", 0, 1, 0, 1, None, Some(2), Some(0))),
        ("several open", true, vec![open("failed", Some(20261202), None), open("never_checked", None, None)], 0, false, (Grey, NotStarted, "several", 0, 2, 0, 2, None, Some(2), None)),
        ("one open and one starts after", true, vec![open("limited", Some(50), None), starts(20260101)], 0, false, (Grey, NotStarted, "limited", 0, 2, 0, 2, None, Some(50), None)),
        ("none covered with a fetchable link left", true, vec![open("vanished", Some(3), None)], 0, true, (Grey, NotStarted, "vanished", 0, 1, 0, 1, None, Some(3), None)),
        // (d) one covered and one open; a fetchable link left
        ("one covered one open", true, vec![covered(), open("not_downloaded", Some(2), Some(0))], 0, false, (Amber, Partly, "not_downloaded", 1, 2, 0, 2, None, Some(2), Some(0))),
        ("one covered two open", true, vec![covered(), open("vanished", Some(3), None), open("failed", Some(20261202), None)], 1, false, (Amber, Partly, "several", 1, 4, 1, 3, None, Some(2), None)),
        ("all covered with a fetchable link left", true, vec![covered(), covered()], 0, true, (Amber, Partly, "several", 2, 2, 0, 2, None, Some(0), None)),
        // (e) green
        ("all covered", true, vec![covered(), covered()], 0, false, (Green, Dug, "dug", 2, 2, 0, 2, None, None, None)),
        ("covered and starts after", true, vec![covered(), starts(20260901)], 0, false, (Green, Dug, "dug", 1, 2, 0, 2, None, None, None)),
        ("covered with out of reach", true, vec![covered()], 3, false, (Green, Dug, "dug", 1, 4, 3, 1, None, None, None)),
        ("no subject but a reachable source (subject flag only names row a)", false, vec![covered()], 0, false, (Green, Dug, "dug", 1, 1, 0, 1, None, None, None)),
    ];
    for (name, has_subject, reachable, oor, link, want) in cases {
        check(name, first_match(has_subject, &reachable, oor, link), want);
    }
    // the literal order: a single reachable source gives grey or green, never amber
    for r in [covered(), starts(20260101), open("failed", Some(1), None)] {
        assert_ne!(first_match(true, &[r], 0, false).colour, Amber);
    }
    let _ = (Covered, StartsAfter, Open);
}

#[test]
fn wp0363_month_colour() {
    use Colour::*;
    assert_eq!(month_colour(&[]), None);
    assert_eq!(month_colour(&[Green]), Some(Green));
    assert_eq!(month_colour(&[Green, Green, Green]), Some(Green));
    assert_eq!(month_colour(&[Grey]), Some(Grey));
    assert_eq!(month_colour(&[Grey, Grey]), Some(Grey));
    assert_eq!(month_colour(&[Green, Grey]), Some(Amber));
    assert_eq!(month_colour(&[Amber]), Some(Amber));
    assert_eq!(month_colour(&[Amber, Green]), Some(Amber));
    assert_eq!(month_colour(&[Grey, Amber]), Some(Amber));
    assert_eq!(month_colour(&[Green, Amber, Grey]), Some(Amber));
}

#[test]
fn wp0363_wire_words() {
    for (c, w) in [(Colour::Green, "green"), (Colour::Amber, "amber"), (Colour::Grey, "grey")] {
        assert_eq!(c.as_str(), w);
        assert_eq!(Colour::parse(w), Some(c));
    }
    assert_eq!(Colour::parse("Green"), None);
    assert_eq!(Colour::parse(""), None);
    for (s, w) in [(CellState::Covered, "covered"), (CellState::StartsAfter, "starts_after"), (CellState::Open, "open")] {
        assert_eq!(s.as_str(), w);
        assert_eq!(CellState::parse(w), Some(s));
    }
    for (l, w) in [(Label::NoSource, "no_source"), (Label::BeforeStart, "before_start"), (Label::NotStarted, "not_started"), (Label::Partly, "partly"), (Label::Dug, "dug")] {
        assert_eq!(l.as_str(), w);
        assert_eq!(Label::parse(w), Some(l));
    }
    for word in REASONS {
        assert!(!word.contains(':') && word.chars().all(|c| c.is_ascii_lowercase() || c == '_'), "{word}");
        assert_eq!(known_reason(word), Some(word));
    }
    assert_eq!(known_reason("Dug"), None);
    assert_eq!(known_reason("read_past "), None);
}

#[test]
fn wp0363_reasons_equal_the_contract() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../governance/workflow/work_packets/WP-0363_SOURCEBOOK_COLOURS_v1.json");
    let text = std::fs::read_to_string(&path).expect("the WP-0363 contract");
    let contract: serde_json::Value = serde_json::from_str(&text).expect("contract JSON");
    let codes: Vec<&str> = contract["interface"]["reasons"].as_array().expect("interface.reasons").iter().map(|r| r["code"].as_str().unwrap()).collect();
    assert_eq!(codes.len(), 21);
    assert_eq!(REASONS.len(), 21);
    assert_eq!(codes, REASONS.to_vec(), "REASONS equals interface.reasons code for code and in order");
}
