//! Quick add (VV-0362-TD-012; lead decisions quick-add, s0-gaps): one line of at most 200
//! characters read into who, what, when and where, with the tokens' spans (Unicode code points,
//! as the window reads them; lead decision mt05-points) and refusal sentences. Roles in order over the words: who, date, time, zone,
//! city, venue, kind; the other words, in their order, are the name (a kind word stays in it).
//! Nothing is saved here.

use serde::Serialize;
use voxvulgi_annotations::fold_tag_name;
use voxvulgi_kernel::when::{add_days, bounds, days_between, epoch_ms_of, fixed_offset, is_real_day, weekday, DayBounds, Precision, When};

use crate::rows::SubjectNames;
use crate::MAX_LINE_CHARS;

/// The `sourcebook.calendar.parse` input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseInput {
    pub line: String,
    /// The operator's local day, YYYYMMDD.
    pub today: u32,
    /// The window's IANA zone.
    pub local_zone: String,
    /// The window's offset (minutes east of UTC) for the event's date.
    pub local_offset_min: i32,
    /// [`crate::DEFAULT_ZONE`].
    pub default_zone: String,
    pub subject_id: Option<String>,
    /// Spans (code points, end exclusive) the operator turned back into name words.
    pub dropped_spans: Vec<(usize, usize)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Token {
    pub start: usize,
    pub end: usize,
    /// who, date, time, zone, city, venue, kind or name.
    pub role: &'static str,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Who {
    pub subject_id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct What {
    pub name: String,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ParsedWhen {
    pub start: When,
    pub end: Option<When>,
    pub bounds: DayBounds,
    pub start_ms: Option<i64>,
    pub offset_min: Option<i32>,
    pub zone: String,
    /// The full date as the chips show it ("Sun 6 Dec 2026 19:00").
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Where {
    pub venue: Option<String>,
    pub city: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ParseAnswer {
    pub tokens: Vec<Token>,
    pub who: Vec<Who>,
    pub what: What,
    pub when: Option<ParsedWhen>,
    pub r#where: Where,
    pub problems: Vec<String>,
    pub can_save: bool,
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
const MONTH_NAMES: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const DAY_NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// Cities of the add line: (words, display name, IANA zone).
pub const CITIES: &[(&str, &str, &str)] = &[
    ("seoul", "Seoul", "Asia/Seoul"), ("서울", "Seoul", "Asia/Seoul"), ("busan", "Busan", "Asia/Seoul"), ("부산", "Busan", "Asia/Seoul"),
    ("incheon", "Incheon", "Asia/Seoul"), ("인천", "Incheon", "Asia/Seoul"), ("daegu", "Daegu", "Asia/Seoul"), ("대구", "Daegu", "Asia/Seoul"),
    ("daejeon", "Daejeon", "Asia/Seoul"), ("대전", "Daejeon", "Asia/Seoul"), ("gwangju", "Gwangju", "Asia/Seoul"), ("광주", "Gwangju", "Asia/Seoul"),
    ("suwon", "Suwon", "Asia/Seoul"), ("수원", "Suwon", "Asia/Seoul"), ("goyang", "Goyang", "Asia/Seoul"), ("고양", "Goyang", "Asia/Seoul"),
    ("ilsan", "Ilsan", "Asia/Seoul"), ("일산", "Ilsan", "Asia/Seoul"), ("tokyo", "Tokyo", "Asia/Tokyo"), ("도쿄", "Tokyo", "Asia/Tokyo"),
    ("osaka", "Osaka", "Asia/Tokyo"), ("오사카", "Osaka", "Asia/Tokyo"), ("nagoya", "Nagoya", "Asia/Tokyo"), ("fukuoka", "Fukuoka", "Asia/Tokyo"),
    ("taipei", "Taipei", "Asia/Taipei"), ("타이베이", "Taipei", "Asia/Taipei"), ("bangkok", "Bangkok", "Asia/Bangkok"), ("방콕", "Bangkok", "Asia/Bangkok"),
    ("manila", "Manila", "Asia/Manila"), ("jakarta", "Jakarta", "Asia/Jakarta"), ("singapore", "Singapore", "Asia/Singapore"), ("싱가포르", "Singapore", "Asia/Singapore"),
    ("hong kong", "Hong Kong", "Asia/Hong_Kong"), ("홍콩", "Hong Kong", "Asia/Hong_Kong"), ("macau", "Macau", "Asia/Macau"), ("마카오", "Macau", "Asia/Macau"),
    ("los angeles", "Los Angeles", "America/Los_Angeles"), ("new york", "New York", "America/New_York"), ("뉴욕", "New York", "America/New_York"),
    ("london", "London", "Europe/London"), ("런던", "London", "Europe/London"), ("paris", "Paris", "Europe/Paris"), ("파리", "Paris", "Europe/Paris"),
    ("brussels", "Brussels", "Europe/Brussels"), ("브뤼셀", "Brussels", "Europe/Brussels"),
];

/// Kind words of the add line (Hangul words match inside a word): (words, kind).
pub const KIND_WORDS: &[(&str, &str)] = &[
    ("fansign", "fansign"), ("팬사인", "fansign"), ("mcountdown", "music_show"), ("music bank", "music_show"), ("inkigayo", "music_show"),
    ("show champion", "music_show"), ("music core", "music_show"), ("the show", "music_show"), ("mma", "award_show"), ("mama", "award_show"),
    ("gda", "award_show"), ("award", "award_show"), ("awards", "award_show"), ("concert", "concert"), ("festival", "festival"), ("airport", "airport"),
    ("공항", "airport"), ("fanmeeting", "fan_meeting"), ("팬미팅", "fan_meeting"), ("live", "live"), ("broadcast", "broadcast"),
];

#[derive(Debug, Clone)]
struct Word {
    text: String,
    lower: String,
    start: usize,
    end: usize,
    role: Option<&'static str>,
    dropped: bool,
}

fn words_of(line: &str, dropped: &[(usize, usize)]) -> Vec<Word> {
    let mut out = Vec::new();
    let (mut at, mut current, mut start) = (0usize, String::new(), 0usize);
    let flush = |current: &mut String, start: usize, end: usize, out: &mut Vec<Word>| {
        if !current.is_empty() {
            let text = std::mem::take(current);
            let lower = text.to_lowercase().trim_end_matches(',').to_owned();
            let dropped = dropped.iter().any(|(a, b)| *a < end && start < *b);
            out.push(Word { text, lower, start, end, role: None, dropped });
        }
    };
    for c in line.chars() {
        if c.is_whitespace() {
            flush(&mut current, start, at, &mut out);
        } else if c == '@' {
            flush(&mut current, start, at, &mut out);
            out.push(Word { text: "@".into(), lower: "@".into(), start: at, end: at + 1, role: None, dropped: dropped.iter().any(|(a, b)| *a <= at && at < *b) });
        } else {
            if current.is_empty() {
                start = at;
            }
            current.push(c);
        }
        at += 1;
    }
    flush(&mut current, start, at, &mut out);
    out
}

fn free(words: &[Word], i: usize, n: usize) -> bool {
    i + n <= words.len() && words[i..i + n].iter().all(|w| w.role.is_none() && !w.dropped)
}

fn joined(words: &[Word], i: usize, n: usize) -> String {
    words[i..i + n].iter().map(|w| w.lower.as_str()).collect::<Vec<_>>().join(" ")
}

fn has_unspaced(text: &str) -> bool {
    text.chars().any(|c| c.is_alphanumeric() && !voxvulgi_subjects::is_spaced_letter(c))
}

fn month_of(word: &str) -> Option<u32> {
    let w = word.trim_end_matches('.');
    if w.len() < 3 {
        return None;
    }
    let full = ["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"];
    (0..12).find(|i| w == MONTHS[*i] || (w.len() >= 3 && full[*i].starts_with(w) && (w.len() > 3 || w == MONTHS[*i])) || (w == "sept" && *i == 8)).map(|i| i as u32 + 1)
}

fn weekday_of(word: &str) -> Option<u32> {
    let full = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];
    let short = [&["mon"][..], &["tue", "tues"], &["wed"], &["thu", "thur", "thurs"], &["fri"], &["sat"], &["sun"]];
    (0..7).find(|i| word == full[*i] || short[*i].contains(&word)).map(|i| i as u32)
}

fn number(word: &str, max_len: usize) -> Option<u32> {
    (!word.is_empty() && word.len() <= max_len && word.bytes().all(|b| b.is_ascii_digit())).then(|| word.parse().ok()).flatten()
}

fn month_days(year: u32, month: u32) -> u32 {
    (28..=31).rev().find(|d| is_real_day(year * 10_000 + month * 100 + d)).unwrap_or(0)
}

/// A day the line names (`year` None: not written).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Dm {
    year: Option<u32>,
    month: u32,
    day: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hit {
    Day(Dm),
    Exact(u32),
    Month(u32, u32),
    Span(Dm, Dm),
}

fn dm_text(dm: Dm) -> String {
    let month = MONTH_NAMES.get(dm.month.saturating_sub(1) as usize).copied().unwrap_or("?");
    match dm.year {
        Some(y) => format!("{} {month} {y}", dm.day),
        None => format!("{} {month}", dm.day),
    }
}

fn hit_text(hit: Hit) -> String {
    match hit {
        Hit::Day(dm) => dm_text(dm),
        Hit::Exact(d) => dm_text(Dm { year: None, month: d / 100 % 100, day: d % 100 }),
        Hit::Month(y, m) => format!("{} {y}", MONTH_NAMES[(m - 1) as usize]),
        Hit::Span(a, b) => format!("{}-{}", dm_text(a), dm_text(b)),
    }
}

/// (words used, hit) of a date starting at `i`.
fn date_at(words: &[Word], i: usize, today: u32) -> Option<(usize, Hit)> {
    let w = |k: usize| if free(words, i, k + 1) { Some(words[i + k].lower.as_str()) } else { None };
    let first = w(0)?;
    match first {
        "today" => return Some((1, Hit::Exact(today))),
        "tomorrow" | "tmr" => return Some((1, Hit::Exact(add_days(today, 1)))),
        _ => {}
    }
    let next_day = |wd: u32| add_days(today, ((wd + 7 - weekday(today)) % 7) as i32);
    if first == "next" {
        if let Some(wd) = w(1).and_then(weekday_of) {
            return Some((2, Hit::Exact(add_days(next_day(wd), 7))));
        }
    }
    if let Some(wd) = weekday_of(first) {
        return Some((1, Hit::Exact(next_day(wd))));
    }
    // 2026-12-14, 2026.12.14, 2026/12/14
    let parts: Vec<&str> = first.split(['-', '.', '/']).collect();
    if parts.len() == 3 && parts[0].len() == 4 {
        if let (Some(y), Some(m), Some(d)) = (number(parts[0], 4), number(parts[1], 2), number(parts[2], 2)) {
            return Some((1, Hit::Day(Dm { year: Some(y), month: m, day: d })));
        }
    }
    // 14/12 and 14/12/2026, day first
    let slash: Vec<&str> = first.split('/').collect();
    if (2..=3).contains(&slash.len()) {
        if let (Some(d), Some(m)) = (number(slash[0], 2), number(slash[1], 2)) {
            let year = if slash.len() == 3 { Some(number(slash[2], 4).filter(|y| *y >= 1900)?) } else { None };
            return Some((1, Hit::Day(Dm { year, month: m, day: d })));
        }
    }
    // 261214: YYMMDD of 2000 to 2099
    if first.len() == 6 {
        if let Some(n) = number(first, 6) {
            let day = 20_000_000 + n;
            return is_real_day(day).then_some((1, Hit::Exact(day)));
        }
    }
    // 14-15 dec [2026]
    if let Some((a, b)) = first.split_once(['-', '–']) {
        if let (Some(a), Some(b), Some(m)) = (number(a, 2), number(b, 2), w(1).and_then(month_of)) {
            let year = w(2).and_then(|y| number(y, 4)).filter(|y| *y >= 1900);
            let used = 2 + usize::from(year.is_some());
            return Some((used, Hit::Span(Dm { year, month: m, day: a }, Dm { year, month: m, day: b })));
        }
    }
    // 14 dec [2026] [- 2 jan [2027]]
    if let (Some(d), Some(m)) = (number(first, 2), w(1).and_then(month_of)) {
        let year = w(2).and_then(|y| number(y, 4)).filter(|y| *y >= 1900);
        let mut used = 2 + usize::from(year.is_some());
        let start = Dm { year, month: m, day: d };
        if matches!(w(used), Some("-") | Some("–") | Some("to")) {
            if let (Some(d2), Some(m2)) = (w(used + 1).and_then(|t| number(t, 2)), w(used + 2).and_then(month_of)) {
                let y2 = w(used + 3).and_then(|y| number(y, 4)).filter(|y| *y >= 1900);
                used += 3 + usize::from(y2.is_some());
                return Some((used, Hit::Span(start, Dm { year: y2, month: m2, day: d2 })));
            }
        }
        return Some((used, Hit::Day(start)));
    }
    if let Some(m) = month_of(first) {
        // dec 14 [2026] or dec 2026
        if let Some(second) = w(1) {
            if let Some(y) = number(second, 4).filter(|y| *y >= 1900 && second.len() == 4) {
                return Some((2, Hit::Month(y, m)));
            }
            if let Some(d) = number(second, 2) {
                let year = w(2).and_then(|y| number(y, 4)).filter(|y| *y >= 1900);
                return Some((2 + usize::from(year.is_some()), Hit::Day(Dm { year, month: m, day: d })));
            }
        }
    }
    None
}

/// The date nearest `today` for a day and month without a year (ties forward); None when no year
/// around today has that day.
fn nearest_year(today: u32, month: u32, day: u32) -> Option<u32> {
    let year = today / 10_000;
    [year - 1, year, year + 1]
        .into_iter()
        .map(|y| y * 10_000 + month * 100 + day)
        .filter(|d| is_real_day(*d))
        .min_by_key(|d| (days_between(today, *d).abs(), std::cmp::Reverse(*d)))
}

fn resolve(dm: Dm, today: u32) -> Result<u32, String> {
    let day = match dm.year {
        Some(y) => Some(y * 10_000 + dm.month * 100 + dm.day).filter(|d| is_real_day(*d)),
        None => (1..=12).contains(&dm.month).then(|| nearest_year(today, dm.month, dm.day)).flatten(),
    };
    day.ok_or_else(|| format!("{} is not a day.", dm_text(dm)))
}

fn iso(day: u32) -> String {
    format!("{:04}-{:02}-{:02}", day / 10_000, day / 100 % 100, day % 100)
}

fn long_day(day: u32) -> String {
    format!("{} {} {} {}", DAY_NAMES[weekday(day) as usize], day % 100, MONTH_NAMES[(day / 100 % 100 - 1) as usize], day / 10_000)
}

/// A clock word (`19:00`, `7pm`, `7.30pm`, `19h`) as minutes of the day.
fn time_of(word: &str) -> Option<u32> {
    let (body, half) = if let Some(b) = word.strip_suffix("pm") {
        (b, Some(12))
    } else if let Some(b) = word.strip_suffix("am") {
        (b, Some(0))
    } else if let Some(b) = word.strip_suffix('h') {
        (b, None)
    } else {
        (word, None)
    };
    let (h, m) = match body.split_once([':', '.']) {
        Some((h, m)) if m.len() == 2 => (number(h, 2)?, number(m, 2)?),
        None if half.is_some() || word.ends_with('h') => (number(body, 2)?, 0),
        _ => return None,
    };
    let h = match half {
        Some(add) if (1..=12).contains(&h) => h % 12 + add,
        Some(_) => return None,
        None => h,
    };
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// Reads one line (decision quick-add).
pub fn parse_line(input: &ParseInput, subjects: &[SubjectNames]) -> ParseAnswer {
    let mut problems: Vec<String> = Vec::new();
    if input.line.chars().count() > MAX_LINE_CHARS {
        problems.push(format!("The line is longer than {MAX_LINE_CHARS} characters; shorten it."));
    }
    let mut words = words_of(&input.line, &input.dropped_spans);
    let mut tokens: Vec<Token> = Vec::new();
    let mark = |words: &mut [Word], tokens: &mut Vec<Token>, i: usize, n: usize, role: &'static str| {
        for w in &mut words[i..i + n] {
            w.role = Some(role);
        }
        tokens.push(Token { start: words[i].start, end: words[i + n - 1].end, role, text: input.line_chars(words[i].start, words[i + n - 1].end) });
    };
    // who: a word run equal to a subject's name (fold), or an unspaced-script word naming one
    let mut who: Vec<Who> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let mut found = None;
        for n in (1..=3).rev() {
            if !free(&words, i, n) {
                continue;
            }
            let fold = fold_tag_name(&joined(&words, i, n));
            let hit = subjects.iter().find(|s| {
                s.names.iter().any(|name| name.fold == fold)
                    || (n == 1 && has_unspaced(&words[i].text) && {
                        let all: Vec<_> = s.names.iter().filter(|x| has_unspaced(&x.name)).map(|x| voxvulgi_subjects::SubjectName { r#match: true, ..x.clone() }).collect();
                        voxvulgi_subjects::names_title(&all, &[words[i].text.as_str()])
                    })
            });
            if let Some(s) = hit {
                found = Some((n, s));
                break;
            }
        }
        match found {
            Some((n, s)) => {
                mark(&mut words, &mut tokens, i, n, "who");
                if !who.iter().any(|w| w.subject_id == s.subject_id) {
                    who.push(Who { subject_id: s.subject_id.clone(), name: s.name.clone() });
                }
                i += n;
            }
            None => i += 1,
        }
    }
    // date
    let mut hits: Vec<Hit> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        match date_at(&words, i, input.today) {
            Some((n, hit)) => {
                mark(&mut words, &mut tokens, i, n, "date");
                hits.push(hit);
                i += n;
            }
            None => i += 1,
        }
    }
    // time
    let mut minute: Option<u32> = None;
    for i in 0..words.len() {
        if free(&words, i, 1) && minute.is_none() {
            if let Some(m) = time_of(&words[i].lower) {
                minute = Some(m);
                mark(&mut words, &mut tokens, i, 1, "time");
            }
        }
    }
    // zone
    let mut zone: Option<(String, Option<i32>)> = None;
    for i in 0..words.len() {
        if zone.is_some() {
            break;
        }
        let two = if free(&words, i, 2) { joined(&words, i, 2) } else { String::new() };
        let (n, found) = match (two.as_str(), free(&words, i, 1).then(|| words[i].lower.as_str())) {
            ("seoul time", _) => (2, Some(("Asia/Seoul".to_owned(), Some(540)))),
            ("my time", _) => (2, Some((input.local_zone.clone(), Some(input.local_offset_min)))),
            (_, Some("kst")) => (1, Some(("Asia/Seoul".to_owned(), Some(540)))),
            (_, Some("jst")) => (1, Some(("Asia/Tokyo".to_owned(), Some(540)))),
            (_, Some("utc")) => (1, Some(("UTC".to_owned(), Some(0)))),
            (_, Some("local")) => (1, Some((input.local_zone.clone(), Some(input.local_offset_min)))),
            _ => (0, None),
        };
        if let Some(z) = found {
            mark(&mut words, &mut tokens, i, n, "zone");
            zone = Some(z);
        }
    }
    // city
    let mut city: Option<(&str, &str)> = None;
    'cities: for i in 0..words.len() {
        for n in [2, 1] {
            if city.is_none() && free(&words, i, n) {
                let text = joined(&words, i, n);
                if let Some((_, name, z)) = CITIES.iter().find(|(w, _, _)| *w == text) {
                    city = Some((name, z));
                    mark(&mut words, &mut tokens, i, n, "city");
                    break 'cities;
                }
            }
        }
    }
    // venue: the words after '@' or 'at' up to the next recognised word
    let mut venue: Option<String> = None;
    for i in 0..words.len() {
        if venue.is_none() && free(&words, i, 1) && (words[i].lower == "@" || (words[i].lower == "at" && i > 0)) {
            let n = (i + 1..words.len()).take_while(|k| free(&words, *k, 1)).count();
            if n > 0 {
                let text: Vec<&str> = words[i + 1..=i + n].iter().map(|w| w.text.as_str()).collect();
                venue = Some(text.join(" "));
                mark(&mut words, &mut tokens, i, n + 1, "venue");
            }
        }
    }
    // kind (the word stays in the name)
    let mut kind = "other";
    let mut kind_words: Vec<usize> = Vec::new();
    for i in 0..words.len() {
        if kind != "other" {
            break;
        }
        for n in [2, 1] {
            if !free(&words, i, n) {
                continue;
            }
            let text = joined(&words, i, n);
            if let Some((_, k)) = KIND_WORDS.iter().find(|(w, _)| *w == text || (n == 1 && has_unspaced(w) && text.contains(w))) {
                kind = k;
                kind_words.extend(i..i + n);
                tokens.push(Token { start: words[i].start, end: words[i + n - 1].end, role: "kind", text: input.line_chars(words[i].start, words[i + n - 1].end) });
                break;
            }
        }
    }
    // name: the other words in order
    let name_words: Vec<&Word> = words.iter().filter(|w| w.role.is_none()).collect();
    for w in &name_words {
        if !kind_words.iter().any(|k| words[*k].start == w.start) {
            tokens.push(Token { start: w.start, end: w.end, role: "name", text: w.text.clone() });
        }
    }
    tokens.sort_by_key(|t| (t.start, t.role != "kind"));
    let name = name_words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ").trim_end_matches(',').to_owned();
    if who.is_empty() {
        if let Some(s) = input.subject_id.as_deref().and_then(|id| subjects.iter().find(|s| s.subject_id == id)) {
            who.push(Who { subject_id: s.subject_id.clone(), name: s.name.clone() });
        }
    }
    // when
    let (zone_name, offset) = match (&zone, city) {
        (Some((z, o)), _) => (z.clone(), *o),
        (None, Some((_, z))) => (z.to_owned(), fixed_offset(z).or((z == input.local_zone).then_some(input.local_offset_min))),
        (None, None) => (input.default_zone.clone(), fixed_offset(&input.default_zone)),
    };
    let mut when = None;
    match hits.as_slice() {
        [] => {
            problems.push("No date found. Add one, for example 14 dec.".into());
            if minute.is_some() {
                problems.push("A time needs a day; add one, for example 14 dec 19:00.".into());
            }
        }
        [a, b, ..] => problems.push(format!("Two dates found: {} and {}. For a span write 14-15 dec.", hit_text(*a), hit_text(*b))),
        [hit] => match make_when(*hit, minute, &zone_name, offset, input.today) {
            Ok(w) => when = Some(w),
            Err(sentence) => problems.push(sentence),
        },
    }
    if name.trim().is_empty() {
        problems.push("Add what it is, for example fansign.".into());
    }
    let can_save = problems.is_empty();
    ParseAnswer {
        tokens,
        who,
        what: What { name, kind: kind.to_owned() },
        when,
        r#where: Where { venue, city: city.map(|(n, _)| n.to_owned()) },
        problems,
        can_save,
    }
}

fn make_when(hit: Hit, minute: Option<u32>, zone: &str, offset: Option<i32>, today: u32) -> Result<ParsedWhen, String> {
    let timed = |day: u32, end: Option<When>, precision: Precision| -> ParsedWhen {
        let (start, start_ms, text) = match (minute, offset) {
            (Some(m), Some(o)) => {
                let sign = if o < 0 { '-' } else { '+' };
                let value = format!("{}T{:02}:{:02}:00{sign}{:02}:{:02}", iso(day), m / 60, m % 60, o.abs() / 60, o.abs() % 60);
                (When::new(value, Precision::Minute), Some(epoch_ms_of(day, m, o)), format!("{} {:02}:{:02}", long_day(day), m / 60, m % 60))
            }
            (Some(m), None) => (When::new(format!("{}T{:02}:{:02}:00", iso(day), m / 60, m % 60), Precision::Minute), None, format!("{} {:02}:{:02}", long_day(day), m / 60, m % 60)),
            (None, _) => (When::new(iso(day), precision), None, long_day(day)),
        };
        let mut start = start;
        start.timezone = Some(zone.to_owned());
        let bounds = bounds(&start, end.as_ref()).unwrap_or(DayBounds { earliest: day, latest: day });
        ParsedWhen { start, end, bounds, start_ms, offset_min: offset, zone: zone.to_owned(), text }
    };
    match hit {
        Hit::Exact(day) => Ok(timed(day, None, Precision::Date)),
        Hit::Day(dm) => Ok(timed(resolve(dm, today)?, None, Precision::Date)),
        Hit::Month(y, m) => {
            if month_days(y, m) == 0 {
                return Err(format!("{} {y} is not a month.", MONTH_NAMES.get(m as usize - 1).unwrap_or(&"?")));
            }
            let start = When { timezone: Some(zone.to_owned()), ..When::new(format!("{y:04}-{m:02}"), Precision::Month) };
            let bounds = bounds(&start, None).map_err(|e| e.message)?;
            Ok(ParsedWhen { start, end: None, bounds, start_ms: None, offset_min: offset, zone: zone.to_owned(), text: format!("{} {y}", MONTH_NAMES[m as usize - 1]) })
        }
        Hit::Span(a, b) => {
            let first = resolve(a, today)?;
            let mut b = b;
            if b.year.is_none() {
                b.year = Some(first / 10_000 + u32::from(b.month * 100 + b.day < first % 10_000));
            }
            let last = resolve(b, today)?;
            if last <= first {
                return Err(format!("{} ends before it starts; check the dates.", hit_text(hit)));
            }
            let end = When { timezone: Some(zone.to_owned()), ..When::new(iso(last), Precision::Date) };
            let mut w = timed(first, Some(end), Precision::Range);
            w.text = format!("{} - {}", w.text, long_day(last));
            Ok(w)
        }
    }
}

trait CharSlice {
    fn line_chars(&self, start: usize, end: usize) -> String;
}

impl CharSlice for ParseInput {
    fn line_chars(&self, start: usize, end: usize) -> String {
        self.line.chars().skip(start).take(end.saturating_sub(start)).collect()
    }
}
