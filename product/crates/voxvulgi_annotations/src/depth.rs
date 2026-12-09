//! The colour rule of an event (WP-0363, decision cell-rule; VV-0356-POLICY-023): the first match
//! of the five rows in their literal order, the month roll-up of the year strip and the 21 reason
//! codes. Pure: no store, no clock, no text for the screen (the frontend builds every sentence).

/// An event's or a month's colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Colour {
    Green,
    Amber,
    Grey,
}

impl Colour {
    pub fn as_str(self) -> &'static str {
        match self {
            Colour::Green => "green",
            Colour::Amber => "amber",
            Colour::Grey => "grey",
        }
    }

    pub fn parse(word: &str) -> Option<Colour> {
        [Colour::Green, Colour::Amber, Colour::Grey].into_iter().find(|c| c.as_str() == word)
    }
}

/// What one reachable source says about an event's days.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellState {
    Covered,
    StartsAfter,
    Open,
}

impl CellState {
    pub fn as_str(self) -> &'static str {
        match self {
            CellState::Covered => "covered",
            CellState::StartsAfter => "starts_after",
            CellState::Open => "open",
        }
    }

    pub fn parse(word: &str) -> Option<CellState> {
        [CellState::Covered, CellState::StartsAfter, CellState::Open].into_iter().find(|s| s.as_str() == word)
    }
}

/// The five labels of VV-0356-POLICY-023.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Label {
    NoSource,
    BeforeStart,
    NotStarted,
    Partly,
    Dug,
}

impl Label {
    pub fn as_str(self) -> &'static str {
        match self {
            Label::NoSource => "no_source",
            Label::BeforeStart => "before_start",
            Label::NotStarted => "not_started",
            Label::Partly => "partly",
            Label::Dug => "dug",
        }
    }

    pub fn parse(word: &str) -> Option<Label> {
        [Label::NoSource, Label::BeforeStart, Label::NotStarted, Label::Partly, Label::Dug].into_iter().find(|l| l.as_str() == word)
    }
}

/// One reachable known source of an event: its state, its reason code with up to two integers, and
/// the day of its proven start (`starts_after` only).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reachable {
    pub state: CellState,
    pub reason: &'static str,
    pub a: Option<i64>,
    pub b: Option<i64>,
    pub start_day: Option<u32>,
}

/// An event's colour: label, reason and numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventColour {
    pub colour: Colour,
    pub label: Label,
    pub reason: &'static str,
    /// Covered sources.
    pub n: u32,
    /// Every known source, reachable and out of reach.
    pub m: u32,
    pub out_of_reach: u32,
    pub reachable: u32,
    /// The earliest proven start when every reachable source starts after the event.
    pub since_day: Option<u32>,
    pub a: Option<i64>,
    pub b: Option<i64>,
}

/// The first match of VV-0356-POLICY-023 in its literal order: (a) no reachable source, grey
/// `no_source` (reason `no_subject`, `only_out_of_reach` with a = out-of-reach count, or
/// `no_source`); (b) every reachable source starts after, grey `before_start` with the earliest
/// start; (c) none covered, grey `not_started`; (d) a reachable source open or a fetchable link
/// left, amber `partly`; (e) green `dug`. The reason of (c) and (d) is the open source's own when
/// exactly one is open, else `several` with a = the number open.
pub fn first_match(has_subject: bool, reachable: &[Reachable], out_of_reach: u32, fetchable_link_left: bool) -> EventColour {
    let n = reachable.iter().filter(|r| r.state == CellState::Covered).count() as u32;
    let open: Vec<&Reachable> = reachable.iter().filter(|r| r.state == CellState::Open).collect();
    let out = |colour, label, reason, a, b, since_day| EventColour {
        colour,
        label,
        reason,
        n,
        m: reachable.len() as u32 + out_of_reach,
        out_of_reach,
        reachable: reachable.len() as u32,
        since_day,
        a,
        b,
    };
    let open_reason = || match open.as_slice() {
        [one] => (one.reason, one.a, one.b),
        _ => ("several", Some(open.len() as i64), None),
    };
    if reachable.is_empty() {
        return match (has_subject, out_of_reach) {
            (false, _) => out(Colour::Grey, Label::NoSource, "no_subject", None, None, None),
            (true, 0) => out(Colour::Grey, Label::NoSource, "no_source", None, None, None),
            (true, oor) => out(Colour::Grey, Label::NoSource, "only_out_of_reach", Some(oor as i64), None, None),
        };
    }
    if reachable.iter().all(|r| r.state == CellState::StartsAfter) {
        let since = reachable.iter().filter_map(|r| r.start_day).min();
        return out(Colour::Grey, Label::BeforeStart, "before_start", None, None, since);
    }
    if n == 0 {
        let (reason, a, b) = open_reason();
        return out(Colour::Grey, Label::NotStarted, reason, a, b, None);
    }
    if !open.is_empty() || fetchable_link_left {
        let (reason, a, b) = open_reason();
        return out(Colour::Amber, Label::Partly, reason, a, b, None);
    }
    out(Colour::Green, Label::Dug, "dug", None, None, None)
}

/// The strip's month colour over the month's coloured events: None for none, green when all are
/// green, grey when none is green or amber, else amber.
pub fn month_colour(colours: &[Colour]) -> Option<Colour> {
    if colours.is_empty() {
        None
    } else if colours.iter().all(|c| *c == Colour::Green) {
        Some(Colour::Green)
    } else if colours.iter().all(|c| *c == Colour::Grey) {
        Some(Colour::Grey)
    } else {
        Some(Colour::Amber)
    }
}

/// The reason codes, in the order of the contract's `interface.reasons`.
pub const REASONS: [&str; 21] = [
    "no_subject",
    "no_source",
    "only_out_of_reach",
    "before_start",
    "dug",
    "several",
    "never_checked",
    "failed",
    "limited",
    "not_measured",
    "empty_listing",
    "vanished",
    "image_pages",
    "partial_kinds",
    "subscription_gone",
    "not_read_since",
    "not_downloaded",
    "read_past",
    "read_past_then_failed",
    "starts_later",
    "out_of_reach",
];

/// The static code of a known reason (None for any other text).
pub fn known_reason(code: &str) -> Option<&'static str> {
    REASONS.iter().copied().find(|r| *r == code)
}
