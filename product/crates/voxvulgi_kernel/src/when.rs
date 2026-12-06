//! WP-0362 (VV-0362-TD-006, TD-007): the notes' time shape and two day bounds.
//!
//! A [`When`] is exactly the notes' `time_fields`; [`bounds`] gives its first and last calendar day
//! as `YYYYMMDD` integers. There is no zone database: an offset comes from the value itself, from
//! [`fixed_offset`]'s table of zones without daylight saving, or from the window. Days run from
//! 1900-01-01 to 2100-12-31 by the Gregorian rule. Nothing here computes an age.

use crate::error::SbError;
use serde::{Deserialize, Serialize};

/// The notes' eight `time_precisions` (wire words `year` ... `not-published`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Precision {
    Year,
    Month,
    Date,
    Minute,
    Second,
    Approximate,
    Range,
    NotPublished,
}

impl Precision {
    pub const ALL: [Precision; 8] = [
        Precision::Year, Precision::Month, Precision::Date, Precision::Minute, Precision::Second, Precision::Approximate, Precision::Range, Precision::NotPublished,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Precision::Year => "year",
            Precision::Month => "month",
            Precision::Date => "date",
            Precision::Minute => "minute",
            Precision::Second => "second",
            Precision::Approximate => "approximate",
            Precision::Range => "range",
            Precision::NotPublished => "not-published",
        }
    }

    pub fn parse(word: &str) -> Option<Precision> {
        Precision::ALL.into_iter().find(|p| p.as_str() == word.trim())
    }
}

/// One time as the notes write it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct When {
    pub value: String,
    pub precision: Precision,
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default)]
    pub basis: Option<String>,
    #[serde(default)]
    pub confidence: Option<String>,
}

impl When {
    pub fn new(value: impl Into<String>, precision: Precision) -> When {
        When { value: value.into(), precision, timezone: None, basis: None, confidence: None }
    }
}

/// First and last calendar day, `YYYYMMDD`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DayBounds {
    pub earliest: u32,
    pub latest: u32,
}

/// Days on each side of an approximate date.
pub const APPROXIMATE_DAYS: i32 = 3;
const FIRST_DAY: u32 = 1900_01_01;
const LAST_DAY: u32 = 2100_12_31;

fn leap(year: u32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn month_days(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// True for a calendar day from 1900-01-01 to 2100-12-31 (`2026-02-29` is not one).
pub fn is_real_day(yyyymmdd: u32) -> bool {
    let (y, m, d) = (yyyymmdd / 10_000, yyyymmdd / 100 % 100, yyyymmdd % 100);
    (FIRST_DAY..=LAST_DAY).contains(&yyyymmdd) && d >= 1 && d <= month_days(y, m)
}

/// Days since 1970-01-01 of a civil date (H. Hinnant's days_from_civil).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> u32 {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y * 10_000 + m * 100 + d) as u32
}

fn days_of(yyyymmdd: u32) -> i64 {
    days_from_civil(i64::from(yyyymmdd / 10_000), i64::from(yyyymmdd / 100 % 100), i64::from(yyyymmdd % 100))
}

/// The day `days` after (or before) `yyyymmdd`.
pub fn add_days(yyyymmdd: u32, days: i32) -> u32 {
    civil_from_days(days_of(yyyymmdd) + i64::from(days))
}

/// Days from `a` to `b` (negative when `b` is earlier).
pub fn days_between(a: u32, b: u32) -> i64 {
    days_of(b) - days_of(a)
}

/// The weekday of a day, 0 = Monday ... 6 = Sunday.
pub fn weekday(yyyymmdd: u32) -> u32 {
    (days_of(yyyymmdd) + 3).rem_euclid(7) as u32
}

/// The local calendar day of an instant at `offset_min` minutes east of UTC.
pub fn day_of(epoch_ms: i64, offset_min: i32) -> u32 {
    let local_ms = epoch_ms + i64::from(offset_min) * 60_000;
    civil_from_days(local_ms.div_euclid(86_400_000))
}

/// The UTC epoch ms of a local day and minute at `offset_min`.
pub fn epoch_ms_of(yyyymmdd: u32, minute_of_day: u32, offset_min: i32) -> i64 {
    days_of(yyyymmdd) * 86_400_000 + i64::from(minute_of_day) * 60_000 - i64::from(offset_min) * 60_000
}

/// Minutes east of UTC of a zone without daylight saving (any letter case), else None.
pub fn fixed_offset(zone: &str) -> Option<i32> {
    const TABLE: [(&str, i32); 10] = [
        ("asia/seoul", 540), ("kst", 540), ("asia/tokyo", 540), ("jst", 540), ("asia/taipei", 480), ("asia/shanghai", 480), ("asia/bangkok", 420),
        ("utc", 0), ("etc/utc", 0), ("z", 0),
    ];
    let lower = zone.trim().to_ascii_lowercase();
    TABLE.iter().find(|(name, _)| *name == lower).map(|(_, offset)| *offset)
}

fn digits(text: &str) -> Option<u32> {
    (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())).then(|| text.parse().ok()).flatten()
}

/// `YYYY-MM-DD` at the start of `text` as a real day.
fn date_prefix(text: &str) -> Option<u32> {
    let b = text.as_bytes();
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' || (b.len() > 10 && b[10].is_ascii_digit()) {
        return None;
    }
    let day = digits(text.get(..4)?)? * 10_000 + digits(text.get(5..7)?)? * 100 + digits(text.get(8..10)?)?;
    is_real_day(day).then_some(day)
}

/// RFC 3339 with an offset (`2026-08-08T18:00:00+09:00`, seconds and fraction optional, `T` or a
/// space, `Z` for UTC) to (UTC epoch ms, offset minutes); None without an offset.
pub fn instant(value: &str) -> Option<(i64, i32)> {
    let value = value.trim();
    let day = date_prefix(value)?;
    let rest = value.get(10..)?;
    let rest = rest.strip_prefix('T').or_else(|| rest.strip_prefix('t')).or_else(|| rest.strip_prefix(' '))?;
    let (clock, offset) = if let Some(clock) = rest.strip_suffix('Z').or_else(|| rest.strip_suffix('z')) {
        (clock, 0)
    } else {
        let at = rest.rfind(['+', '-'])?;
        let (clock, zone) = rest.split_at(at);
        let sign = if zone.starts_with('-') { -1 } else { 1 };
        let (hh, mm) = zone[1..].split_once(':').unwrap_or((zone.get(1..3)?, zone.get(3..).unwrap_or("00")));
        let (hh, mm) = (digits(hh)?, digits(mm)?);
        if hh > 23 || mm > 59 || zone[1..].len() > 5 {
            return None;
        }
        (clock, sign * (hh * 60 + mm) as i32)
    };
    let mut parts = clock.split(':');
    let (h, m) = (digits(parts.next()?)?, digits(parts.next()?)?);
    let seconds = parts.next().unwrap_or("0");
    let (s, frac) = seconds.split_once('.').unwrap_or((seconds, ""));
    let s = digits(s)?;
    if parts.next().is_some() || h > 23 || m > 59 || s > 60 || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let ms = frac.get(..frac.len().min(3)).map(|f| format!("{f:0<3}")).and_then(|f| f.parse::<i64>().ok()).unwrap_or(0);
    Some((epoch_ms_of(day, h * 60 + m, offset) + i64::from(s) * 1_000 + ms, offset))
}

/// The days a value names by its own shape: `YYYY`, `YYYY-MM` or a value starting `YYYY-MM-DD`.
fn shape_bounds(value: &str) -> Option<DayBounds> {
    let value = value.trim();
    if let Some(day) = date_prefix(value) {
        return Some(DayBounds { earliest: day, latest: day });
    }
    match value.len() {
        4 => {
            let y = digits(value)?;
            let b = DayBounds { earliest: y * 10_000 + 101, latest: y * 10_000 + 1231 };
            (is_real_day(b.earliest) && is_real_day(b.latest)).then_some(b)
        }
        7 if value.as_bytes()[4] == b'-' => {
            let (y, m) = (digits(&value[..4])?, digits(&value[5..])?);
            let b = DayBounds { earliest: y * 10_000 + m * 100 + 1, latest: y * 10_000 + m * 100 + month_days(y, m) };
            (is_real_day(b.earliest) && is_real_day(b.latest)).then_some(b)
        }
        _ => None,
    }
}

fn refuse(value: &str) -> SbError {
    SbError::invalid_input(format!("{value:?} is not a day from 1900 to 2100; write it as 2026, 2026-12 or 2026-12-14."))
}

/// The bounds of one time by its precision: a year, a month, a day; minute and second the day of the
/// value in its own offset (its date part); approximate the value's days widened by three days on
/// each side; range the value's own days. Not-published is refused.
fn one(w: &When) -> Result<DayBounds, SbError> {
    let shape = || shape_bounds(&w.value).ok_or_else(|| refuse(&w.value));
    let first4 = || w.value.trim().get(..4).unwrap_or_default().to_owned();
    let first7 = || w.value.trim().get(..7).unwrap_or_default().to_owned();
    match w.precision {
        Precision::NotPublished => Err(SbError::invalid_input("This time is not published, so it is not on the calendar; add a date.")),
        Precision::Year => shape_bounds(&first4()).ok_or_else(|| refuse(&w.value)),
        Precision::Month => shape_bounds(&first7()).ok_or_else(|| refuse(&w.value)),
        Precision::Date | Precision::Minute | Precision::Second => {
            let b = shape()?;
            if b.earliest != b.latest {
                return Err(refuse(&w.value));
            }
            Ok(b)
        }
        Precision::Approximate => {
            let b = shape()?;
            Ok(DayBounds { earliest: add_days(b.earliest, -APPROXIMATE_DAYS), latest: add_days(b.latest, APPROXIMATE_DAYS) })
        }
        Precision::Range => shape(),
    }
}

/// The first and last day of `start` (and `end` when given: the start's earliest to the end's
/// latest). Refused: an impossible or out-of-range day, not-published, an end before the start.
pub fn bounds(start: &When, end: Option<&When>) -> Result<DayBounds, SbError> {
    let first = one(start)?;
    let latest = match end {
        Some(end) => one(end)?.latest,
        None => first.latest,
    };
    if latest < first.earliest {
        return Err(SbError::invalid_input("The end is before the start; check the dates."));
    }
    Ok(DayBounds { earliest: first.earliest, latest })
}
