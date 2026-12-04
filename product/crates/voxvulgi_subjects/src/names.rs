//! Subject names, the begin date and title matching (lead decision names-and-matching;
//! VV-0361-TD-006, TD-007).
//!
//! Each name is normalised by `annotations::normalise_display_name` and folded by
//! `annotations::fold_tag_name`; the first name is the display name. A subject is named by an item
//! when one of its `match`-true name folds occurs in the fold of one of the item's titles, at a
//! position where a spaced-script letter at the name's edge is not glued to another alphanumeric
//! character. Hangul, Han, Hiragana, Katakana and Thai match anywhere (UAX #29: their words need a
//! dictionary to split; Korean particles attach to names).

use crate::schema::MAX_NAMES;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use voxvulgi_annotations::{fold_tag_name, normalise_display_name};
use voxvulgi_kernel::{ErrorCode, SbError};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubjectName {
    pub name: String,
    pub fold: String,
    /// Used to find the subject in titles.
    pub r#match: bool,
}

/// 1 to [`MAX_NAMES`] names, each through `normalise_display_name`, order kept; a name whose fold
/// another name of the list has is refused.
pub fn normalise_names(input: &[(String, bool)]) -> Result<Vec<SubjectName>, SbError> {
    if input.is_empty() {
        return Err(SbError::invalid_input("Give the subject at least one name."));
    }
    if input.len() > MAX_NAMES {
        return Err(SbError::new(
            ErrorCode::TooLarge,
            format!("A subject has at most {MAX_NAMES} names ({} were sent); remove one before adding another.", input.len()),
        ));
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(input.len());
    for (text, matches) in input {
        let name = normalise_display_name(text)?;
        let fold = fold_tag_name(&name);
        if !seen.insert(fold.clone()) {
            return Err(SbError::invalid_input(format!("The name {name} is listed twice; keep it once.")));
        }
        out.push(SubjectName { name, fold, r#match: *matches });
    }
    Ok(out)
}

/// The journal's `after` of `subject.names`: `[{name, match}]`.
pub fn names_value(names: &[SubjectName]) -> Value {
    json!(names.iter().map(|n| json!({"name": n.name, "match": n.r#match})).collect::<Vec<_>>())
}

/// `[{name, match}]` back to the planner input (restore, undo); a missing `match` is true.
pub fn names_input(value: &Value) -> Result<Vec<(String, bool)>, SbError> {
    let list = value.as_array().ok_or_else(|| SbError::invalid_input("A name list must be a list of {name, match}."))?;
    list.iter()
        .map(|entry| {
            let name = entry["name"].as_str().ok_or_else(|| SbError::invalid_input("Each name needs a name text."))?;
            Ok((name.to_owned(), entry.get("match").and_then(Value::as_bool).unwrap_or(true)))
        })
        .collect()
}

fn leap(year: u32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// `YYYY`, `YYYY-MM` or `YYYY-MM-DD` (a valid calendar date, years 1900 to 2100); None, an empty or
/// blank text is no date. Shown only, never used to compute an age or to filter (O2).
pub fn normalise_begin_date(text: Option<&str>) -> Result<Option<String>, SbError> {
    let Some(text) = text.map(str::trim).filter(|t| !t.is_empty()) else { return Ok(None) };
    let refuse = || SbError::invalid_input(format!("'{text}' is not a date; type a year (2004), a month (2004-02) or a day (2004-02-29) between 1900 and 2100."));
    let parts: Vec<&str> = text.split('-').collect();
    let digits = |part: &str, len: usize| part.len() == len && part.bytes().all(|b| b.is_ascii_digit());
    if parts.is_empty() || parts.len() > 3 || !digits(parts[0], 4) {
        return Err(refuse());
    }
    let year: u32 = parts[0].parse().map_err(|_| refuse())?;
    if !(1900..=2100).contains(&year) {
        return Err(refuse());
    }
    if let Some(month) = parts.get(1) {
        if !digits(month, 2) {
            return Err(refuse());
        }
        let month: u32 = month.parse().map_err(|_| refuse())?;
        if !(1..=12).contains(&month) {
            return Err(refuse());
        }
        if let Some(day) = parts.get(2) {
            if !digits(day, 2) {
                return Err(refuse());
            }
            let day: u32 = day.parse().map_err(|_| refuse())?;
            let days = match month {
                2 if leap(year) => 29,
                2 => 28,
                4 | 6 | 9 | 11 => 30,
                _ => 31,
            };
            if !(1..=days).contains(&day) {
                return Err(refuse());
            }
        }
    }
    Ok(Some(text.to_owned()))
}

fn in_ranges(c: char, ranges: &[(u32, u32)]) -> bool {
    let code = c as u32;
    ranges.iter().any(|(lo, hi)| (*lo..=*hi).contains(&code))
}

/// Scripts written without spaces between words (VV-0361-TD-007): Hangul, Han, Hiragana and
/// Katakana, Thai.
const UNSPACED: &[(u32, u32)] = &[
    (0x1100, 0x11FF),
    (0x3130, 0x318F),
    (0xA960, 0xA97F),
    (0xAC00, 0xD7AF),
    (0xD7B0, 0xD7FF),
    (0x3400, 0x4DBF),
    (0x4E00, 0x9FFF),
    (0xF900, 0xFAFF),
    (0x20000, 0x2FFFF),
    (0x3040, 0x30FF),
    (0x31F0, 0x31FF),
    (0xFF66, 0xFF9F),
    (0x0E00, 0x0E7F),
];

/// An alphanumeric character outside the unspaced scripts.
pub fn is_spaced_letter(c: char) -> bool {
    c.is_alphanumeric() && !in_ranges(c, UNSPACED)
}

/// The folds of an item's titles, for [`names_folded`].
pub fn fold_titles(titles: &[&str]) -> Vec<String> {
    titles.iter().map(|t| fold_tag_name(t)).collect()
}

/// [`names_title`] over titles already folded.
pub fn names_folded(names: &[SubjectName], folded_titles: &[String]) -> bool {
    names.iter().filter(|n| n.r#match && !n.fold.is_empty()).any(|n| {
        let first = n.fold.chars().next().expect("non-empty");
        let last = n.fold.chars().next_back().expect("non-empty");
        folded_titles.iter().any(|title| {
            title.match_indices(n.fold.as_str()).any(|(at, found)| {
                let before_ok = !is_spaced_letter(first) || title[..at].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
                let after_ok = !is_spaced_letter(last) || title[at + found.len()..].chars().next().is_none_or(|c| !c.is_alphanumeric());
                before_ok && after_ok
            })
        })
    })
}

/// True when one of the subject's `match`-true names occurs in one of the titles (decision
/// names-and-matching): "summer" matches "ODD YOUTH Summer fancam" and "Summer's" but not
/// "summertime"; "써머" matches "써머가" and "오드유스써머".
pub fn names_title(names: &[SubjectName], titles: &[&str]) -> bool {
    names_folded(names, &fold_titles(titles))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(names: &[&str]) -> Vec<(String, bool)> {
        names.iter().map(|n| (n.to_string(), true)).collect()
    }

    #[test]
    fn wp0361_names_normalise_and_limits() {
        let names = normalise_names(&[("  Summer  ".into(), false), ("\u{110A}\u{1165}\u{1106}\u{1165}".into(), true), ("Lee Eunseo".into(), true)]).unwrap();
        assert_eq!(names[0], SubjectName { name: "Summer".into(), fold: "summer".into(), r#match: false });
        assert_eq!(names[1].name, "\u{C368}\u{BA38}", "decomposed Hangul composes");
        assert_eq!(names_value(&names), json!([{"name": "Summer", "match": false}, {"name": "\u{C368}\u{BA38}", "match": true}, {"name": "Lee Eunseo", "match": true}]));
        assert_eq!(names_input(&names_value(&names)).unwrap(), vec![("Summer".to_string(), false), ("\u{C368}\u{BA38}".to_string(), true), ("Lee Eunseo".to_string(), true)]);
        // decomposed and composed Hangul are one name: the second is a duplicate
        let dup = normalise_names(&input(&["\u{C368}\u{BA38}", "\u{110A}\u{1165}\u{1106}\u{1165}"])).unwrap_err();
        assert_eq!(dup.code, ErrorCode::InvalidInput);
        assert_eq!(normalise_names(&input(&["Summer", "SUMMER"])).unwrap_err().code, ErrorCode::InvalidInput);
        // 1 to 32 names, 1 to 64 characters
        assert_eq!(normalise_names(&[]).unwrap_err().code, ErrorCode::InvalidInput);
        let many: Vec<String> = (0..33).map(|i| format!("n{i}")).collect();
        let refs: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(normalise_names(&input(&refs[..32])).unwrap().len(), 32);
        assert_eq!(normalise_names(&input(&refs)).unwrap_err().code, ErrorCode::TooLarge);
        assert_eq!(normalise_names(&input(&[&"x".repeat(64)])).unwrap()[0].name.chars().count(), 64);
        assert_eq!(normalise_names(&input(&[&"x".repeat(65)])).unwrap_err().code, ErrorCode::TooLarge);
        assert_eq!(normalise_names(&input(&["  "])).unwrap_err().code, ErrorCode::InvalidInput);
        assert_eq!(normalise_names(&input(&["a\u{2028}b"])).unwrap_err().code, ErrorCode::InvalidInput);
        for error in [normalise_names(&[]).unwrap_err(), normalise_names(&input(&refs)).unwrap_err()] {
            assert!(error.message.ends_with('.'), "{}", error.message);
        }
    }

    #[test]
    fn wp0361_begin_date_table() {
        for ok in ["2004", "2004-02", "2004-02-29", "2000-02-29", "1900", "2100-12-31", " 2004-11 "] {
            assert_eq!(normalise_begin_date(Some(ok)).unwrap(), Some(ok.trim().to_owned()), "{ok:?}");
        }
        for none in [None, Some(""), Some("   ")] {
            assert_eq!(normalise_begin_date(none).unwrap(), None);
        }
        for bad in ["2003-02-29", "1900-02-29", "1899", "2101", "2004-13", "2004-00", "2004-04-31", "2004-1", "04", "2004/02", "2004-02-29-01", "200a", "２００４", "2004-02-00"] {
            let error = normalise_begin_date(Some(bad)).unwrap_err();
            assert_eq!(error.code, ErrorCode::InvalidInput, "{bad:?}");
            assert!(error.message.ends_with('.'));
        }
    }

    #[test]
    fn wp0361_title_match_table() {
        let summer = normalise_names(&input(&["Summer"])).unwrap();
        for (title, want) in [
            ("ODD YOUTH Summer fancam", true),
            ("SUMMER", true),
            ("Summer's birthday live", true),
            ("[4K] summer", true),
            ("summer!", true),
            ("(Summer)", true),
            ("summertime sadness cover", false),
            ("Summerfest 2025", false),
            ("Midsummer", false),
            ("summer2", false),
            ("2summer", false),
            ("", false),
            ("summer summertime", true),
            ("summertime summer", true),
        ] {
            assert_eq!(names_title(&summer, &[title]), want, "{title:?}");
        }
        // a Hangul name matches with particles and inside an unspaced compound
        let hangul = normalise_names(&input(&["\u{C368}\u{BA38}"])).unwrap();
        for (title, want) in [
            ("\u{C368}\u{BA38}\u{AC00} \u{C88B}\u{C544}\u{D558}\u{B294}", true), // 써머가 ...
            ("\u{C624}\u{B4DC}\u{C720}\u{C2A4}\u{C368}\u{BA38}", true),         // 오드유스써머
            ("\u{C368}\u{BA38}\u{C758} \u{BE0C}\u{C774}\u{B85C}\u{adf8}", true), // 써머의 브이로그
            ("summer vlog", false),
        ] {
            assert_eq!(names_title(&hangul, &[title]), want, "{title:?}");
        }
        // an NFD title matches a composed name
        assert!(names_title(&hangul, &["\u{110A}\u{1165}\u{1106}\u{1165}\u{1100}\u{1161}"]));
        // a match-false name never matches; any title of several may name her
        let off = normalise_names(&[("Summer".into(), false)]).unwrap();
        assert!(!names_title(&off, &["Summer fancam"]));
        assert!(names_title(&summer, &["unrelated", "summer stage"]));
        assert!(!names_title(&summer, &["unrelated", "summertime"]));
        // a Latin name glued to another letter (any script) is not a match at that edge
        assert!(!names_title(&summer, &["\u{C624}\u{B4DC}\u{C720}\u{C2A4}summer"]));
        assert!(names_title(&summer, &["\u{C624}\u{B4DC}\u{C720}\u{C2A4} summer"]));
        assert!(is_spaced_letter('a') && is_spaced_letter('9') && is_spaced_letter('\u{e9}'));
        assert!(!is_spaced_letter('\u{C368}') && !is_spaced_letter('\u{4E00}') && !is_spaced_letter('\u{3042}') && !is_spaced_letter('\u{0E01}') && !is_spaced_letter(' '));
    }
}
