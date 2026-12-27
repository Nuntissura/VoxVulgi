use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

// WP-0372 (VV-0372-TD-010): stored text is read through `<string>(… ?? '')` before a string function.
pub(crate) const DISPLAY_TITLE: &str = r#"
LET $fold_title_spaces = |$value| string::lowercase(string::replace(string::trim(<string>($value ?? '')), /\s+/, ' '));
LET $display_title_for = |$item_id, $stored_title| {
    LET $context = $resolve_context($item_id);
    LET $service = $context.service;
    IF $service = NONE OR $service = NULL { RETURN $stored_title; };
    LET $override = string::trim(<string>($context.override_title ?? ''));
    IF $override != '' { RETURN $override; };
    LET $remote = string::trim(<string>($context.remote_title ?? ''));
    LET $normalized_service = string::trim($service);
    LET $prefix = IF string::matches($normalized_service, '^(?i-u:youtube)$') { 'youtube video ' }
        ELSE IF string::matches($normalized_service, '^(?i-u:instagram)$') { 'instagram media ' }
        ELSE IF string::matches($normalized_service, '^(?i-u:tiktok)$') { 'tiktok video ' }
        ELSE { NONE };
    LET $placeholder = IF $prefix = NONE { false }
        ELSE { $fold_title_spaces($remote) = string::concat($prefix, $fold_title_spaces($context.media_id)) };
    IF $remote != '' AND !string::contains($remote, '�') AND !$placeholder { RETURN $remote; };
    LET $imported = string::trim(<string>($stored_title ?? ''));
    IF $imported != '' { RETURN $imported; };
    LET $name = IF $service = '' { 'Provider' }
        ELSE { string::concat(string::uppercase(string::slice($service, 0, 1)), string::slice($service, 1)) };
    RETURN string::concat($name, ' ', $context.media_id);
};
"#;

pub(crate) const FIELD_MATCHERS: &str = r#"
LET $needle = string::slice($literal_search, 1);
LET $contains = |$value| string::contains(string::lowercase(<string>($value ?? '')), $needle);
LET $item_reason = |$item_id, $title, $path, $url, $video_codec, $audio_codec| {
    IF $contains($title) { RETURN 1; };
    IF string::trim(<string>($title ?? '')) = '' AND $contains($display_title_for($item_id, $title)) { RETURN 1; };
    RETURN IF $contains($url) { 8 } ELSE IF $contains($path) { 9 }
        ELSE IF $contains($video_codec) OR $contains($audio_codec) { 10 } ELSE { NONE };
};
LET $identity_reason = |$media_id, $url| IF $contains($media_id) { 7 } ELSE IF $contains($url) { 8 } ELSE { NONE };
LET $override_reason = |$title| IF $contains($title) { 2 } ELSE { NONE };
LET $metadata_reason = |$title, $uploader_id, $uploader_name, $canonical_url, $source_url| {
    RETURN IF $contains($title) { 3 } ELSE IF $contains($uploader_id) OR $contains($uploader_name) { 4 }
        ELSE IF $contains($canonical_url) OR $contains($source_url) { 8 } ELSE { NONE };
};
LET $membership_reason = |$title, $url| IF $contains($title) { 5 } ELSE IF $contains($url) { 8 } ELSE { NONE };
LET $tag_reason = |$first, $second| IF $contains($first) OR $contains($second) { 6 } ELSE { NONE };
"#;

// Every predicate is a bare `field = $search_regex` match, which SurrealDB evaluates on its scan
// fast path (about 25 ms per 163k-row table on the full profile); a function call or closure in a
// WHERE clause costs several microseconds per row instead (about 1 s per table). `literal_pattern`
// builds the regex so it matches exactly the values whose `to_lowercase()` contains the needle.
// The record lookup and closures run only for matching or blank-title rows.
pub(super) const FAST_SEARCH_HITS: &str = r#"
LET $search_regex = <regex> $search_pattern;
LET $item_hits = SELECT VALUE vv_id FROM library_item
    WHERE title = $search_regex OR media_path = $search_regex OR source_uri = $search_regex
        OR video_codec = $search_regex OR audio_codec = $search_regex;
LET $blank_titles = SELECT VALUE [vv_id, title] FROM library_item WHERE (title ?? '') = /^\s*$/;
LET $derived_title_hits = $blank_titles
    .filter(|$row| ($display_title_for($row[0], $row[1]) ?? '') = $search_regex).map(|$row| $row[0]);
LET $identity_hits = SELECT VALUE library_item_id FROM media_source_identity
    WHERE media_id = $search_regex OR canonical_url = $search_regex;
LET $override_hits = SELECT VALUE type::record('media_source_identity', string::concat(service, '__', media_id)).library_item_id
    FROM media_title_override WHERE title = $search_regex;
LET $metadata_hits = SELECT VALUE type::record('media_source_identity', string::concat(service, '__', media_id)).library_item_id
    FROM media_provider_metadata
    WHERE raw_title = $search_regex OR uploader_id = $search_regex OR uploader_name = $search_regex
        OR canonical_url = $search_regex OR source_url = $search_regex;
LET $membership_hits = SELECT VALUE type::record('media_source_identity', string::concat(service, '__', media_id)).library_item_id
    FROM media_source_membership
    WHERE source_title_snapshot = $search_regex OR source_url_snapshot = $search_regex;
LET $tags = SELECT VALUE vv_id FROM tag WHERE name = $search_regex;
LET $smart_tags = SELECT VALUE vv_id FROM smart_tag WHERE kind = $search_regex OR value = $search_regex;
LET $tag_hits = SELECT VALUE item_id FROM library_item_tag WHERE tag_id IN $tags;
LET $smart_tag_hits = SELECT VALUE item_id FROM library_item_smart_tag WHERE smart_tag_id IN $smart_tags;
LET $search_hits = array::distinct(array::complement(array::flatten([
    $item_hits, $derived_title_hits, $identity_hits, $override_hits, $metadata_hits, $membership_hits,
    $tag_hits, $smart_tag_hits
]), [NONE, NULL]));
"#;

// Keep full-table predicates inline. WP-0372 (VV-0372-TD-010): every string function over a stored
// field reads `<string>(field ?? '')`, so a value stored as a datetime, record or uuid before the
// guard never refuses the statement and is found by its rendered text. The regex fast path above
// is unchanged: a regex compare against such a value is false and refuses nothing (MT-03 probe).
// Row reasons are computed separately for hydrated items.
// Used for needles `literal_pattern` cannot express exactly.
pub(super) const SEARCH_HITS: &str = r#"
LET $item_hits = SELECT VALUE vv_id FROM library_item
    WHERE string::contains(string::lowercase(<string>(title ?? '')), $needle)
        OR string::contains(string::lowercase(<string>(media_path ?? '')), $needle)
        OR string::contains(string::lowercase(<string>(source_uri ?? '')), $needle)
        OR string::contains(string::lowercase(<string>(video_codec ?? '')), $needle)
        OR string::contains(string::lowercase(<string>(audio_codec ?? '')), $needle)
        OR (string::trim(<string>(title ?? '')) = ''
            AND string::contains(string::lowercase(<string>($display_title_for(vv_id, title) ?? '')), $needle));
LET $identity_hits = SELECT VALUE library_item_id FROM media_source_identity
    WHERE library_item_id != NONE AND library_item_id != NULL
        AND (string::contains(string::lowercase(<string>(media_id ?? '')), $needle)
            OR string::contains(string::lowercase(<string>(canonical_url ?? '')), $needle));
LET $override_hits = SELECT VALUE type::record('media_source_identity', string::concat(service, '__', media_id)).library_item_id
    FROM media_title_override WHERE string::contains(string::lowercase(<string>(title ?? '')), $needle);
LET $metadata_hits = SELECT VALUE type::record('media_source_identity', string::concat(service, '__', media_id)).library_item_id
    FROM media_provider_metadata
    WHERE string::contains(string::lowercase(<string>(raw_title ?? '')), $needle)
        OR string::contains(string::lowercase(<string>(uploader_id ?? '')), $needle)
        OR string::contains(string::lowercase(<string>(uploader_name ?? '')), $needle)
        OR string::contains(string::lowercase(<string>(canonical_url ?? '')), $needle)
        OR string::contains(string::lowercase(<string>(source_url ?? '')), $needle);
LET $membership_hits = SELECT VALUE type::record('media_source_identity', string::concat(service, '__', media_id)).library_item_id
    FROM media_source_membership
    WHERE string::contains(string::lowercase(<string>(source_title_snapshot ?? '')), $needle)
        OR string::contains(string::lowercase(<string>(source_url_snapshot ?? '')), $needle);
LET $tags = SELECT VALUE vv_id FROM tag WHERE string::contains(string::lowercase(<string>(name ?? '')), $needle);
LET $smart_tags = SELECT VALUE vv_id FROM smart_tag
    WHERE string::contains(string::lowercase(<string>(kind ?? '')), $needle)
        OR string::contains(string::lowercase(<string>(value ?? '')), $needle);
LET $tag_hits = SELECT VALUE item_id FROM library_item_tag WHERE tag_id IN $tags;
LET $smart_tag_hits = SELECT VALUE item_id FROM library_item_smart_tag WHERE smart_tag_id IN $smart_tags;
LET $search_hits = array::distinct(array::flatten([
    $item_hits, $identity_hits, $override_hits, $metadata_hits, $membership_hits, $tag_hits, $smart_tag_hits
]).filter(|$id| $id != NONE AND $id != NULL));
"#;

// The scope's identities and their provider rows are read with one indexed equality lookup per
// item or media id: `field IN $list` scans the whole table (about 1 s each on the full profile).
pub(crate) const SCOPED_SEARCH_HITS: &str = r#"
LET $item_hits = SELECT VALUE vv_id FROM $scope WHERE vv_id != NONE
    AND $item_reason(vv_id, title, media_path, source_uri, video_codec, audio_codec) != NONE;
LET $identities = array::flatten($scope_ids.map(|$id| (SELECT library_item_id, media_id, canonical_url
    FROM media_source_identity WHERE library_item_id = $id)));
LET $identity_hits = $identities.filter(|$row| $identity_reason($row.media_id, $row.canonical_url) != NONE)
    .map(|$row| $row.library_item_id);
LET $media_ids = array::distinct($identities.map(|$row| $row.media_id));
LET $override_hits = array::flatten($media_ids.map(|$media_id| (SELECT VALUE
    type::record('media_source_identity', string::concat(service, '__', media_id)).library_item_id
    FROM media_title_override WHERE media_id = $media_id AND $override_reason(title) != NONE)));
LET $metadata_hits = array::flatten($media_ids.map(|$media_id| (SELECT VALUE
    type::record('media_source_identity', string::concat(service, '__', media_id)).library_item_id
    FROM media_provider_metadata WHERE media_id = $media_id
    AND $metadata_reason(raw_title, uploader_id, uploader_name, canonical_url, source_url) != NONE)));
LET $membership_hits = array::flatten($media_ids.map(|$media_id| (SELECT VALUE
    type::record('media_source_identity', string::concat(service, '__', media_id)).library_item_id
    FROM media_source_membership WHERE media_id = $media_id
    AND $membership_reason(source_title_snapshot, source_url_snapshot) != NONE)));
LET $tag_links = SELECT item_id, tag_id FROM library_item_tag WHERE item_id IN $scope_ids;
LET $tag_ids = array::distinct($tag_links.map(|$row| $row.tag_id));
LET $tags = SELECT VALUE vv_id FROM tag WHERE vv_id IN $tag_ids AND $tag_reason(name, NONE) != NONE;
LET $tag_hits = $tag_links.filter(|$row| $row.tag_id IN $tags).map(|$row| $row.item_id);
LET $smart_tag_links = SELECT item_id, smart_tag_id FROM library_item_smart_tag WHERE item_id IN $scope_ids;
LET $smart_tag_ids = array::distinct($smart_tag_links.map(|$row| $row.smart_tag_id));
LET $smart_tags = SELECT VALUE vv_id FROM smart_tag WHERE vv_id IN $smart_tag_ids AND $tag_reason(kind, value) != NONE;
LET $smart_tag_hits = $smart_tag_links.filter(|$row| $row.smart_tag_id IN $smart_tags).map(|$row| $row.item_id);
LET $search_hits = array::intersect($scope_ids, array::distinct(array::flatten([
    $item_hits, $identity_hits, $override_hits, $metadata_hits, $membership_hits, $tag_hits, $smart_tag_hits
])));
"#;

pub(crate) fn literal_search(query: Option<&str>) -> Option<String> {
    query.map(str::trim).filter(|value| !value.is_empty())
        .map(|value| format!("~{}", value.to_lowercase()))
}

/// The lowercase mapping inverted: which characters `char::to_lowercase` maps to a character.
struct LowercasePreimages {
    /// Characters whose lowercase is exactly the key, other than the key itself.
    single: HashMap<char, Vec<char>>,
    /// Characters whose lowercase expands to several characters, keyed by the first of them.
    expanding: HashMap<char, Vec<char>>,
    /// Characters that occur after the first position of such an expansion.
    expansion_tails: HashSet<char>,
}

fn lowercase_preimages() -> &'static LowercasePreimages {
    static PREIMAGES: OnceLock<LowercasePreimages> = OnceLock::new();
    PREIMAGES.get_or_init(|| {
        let mut preimages = LowercasePreimages {
            single: HashMap::new(), expanding: HashMap::new(), expansion_tails: HashSet::new(),
        };
        for character in (0..=u32::from(char::MAX)).filter_map(char::from_u32) {
            let mut lower = character.to_lowercase();
            let Some(first) = lower.next() else { continue; };
            let rest: Vec<char> = lower.collect();
            if !rest.is_empty() {
                preimages.expanding.entry(first).or_default().push(character);
                preimages.expansion_tails.extend(rest);
            } else if first != character {
                preimages.single.entry(first).or_default().push(character);
            }
        }
        preimages
    })
}

/// A regex that matches a text exactly when `text.to_lowercase()` contains `needle`, which is how
/// the SQLite build matches (`vv_library_contains`). `needle` is already lowercase. Returns None
/// when no exact regex is built: Greek sigma lowercases by context, and a character that only
/// occurs inside a multi-character lowercase expansion depends on the text character before it.
pub(crate) fn literal_pattern(needle: &str) -> Option<String> {
    let preimages = lowercase_preimages();
    let characters: Vec<char> = needle.chars().collect();
    let mut pattern = String::new();
    for (index, &character) in characters.iter().enumerate() {
        if matches!(character, 'σ' | 'ς') || preimages.expansion_tails.contains(&character)
            || !character.to_lowercase().eq(std::iter::once(character))
        {
            return None;
        }
        let mut class = vec![character];
        class.extend(preimages.single.get(&character).into_iter().flatten());
        // A text character expanding to `character` and more matches only at the needle's end.
        if index + 1 == characters.len() {
            class.extend(preimages.expanding.get(&character).into_iter().flatten());
        }
        let escaped: String = class.iter().map(|member| format!("\\x{{{:x}}}", u32::from(*member))).collect();
        if class.len() == 1 { pattern.push_str(&escaped) } else { pattern.push_str(&format!("[{escaped}]")) }
    }
    (!pattern.is_empty()).then_some(pattern)
}

/// The SQLite build's `vv_library_contains`: a missing value is empty.
pub(super) fn contains(value: Option<&str>, needle: &str) -> bool {
    value.unwrap_or_default().to_lowercase().contains(needle)
}

#[cfg(test)]
mod tests {
    use super::{contains, literal_pattern};

    const TEXTS: &[&str] = &[
        "", "  ", "도리 Dori_YouTube", "VIVIZ｜은하(EUNHA)", "İstanbul İ", "KELVIN \u{212A}elvin", "Straße STRASSE ẞ",
        "ǅemal ǆ Ǆ", "ΣΟΦΙΑ σοφίας", "Iı İi", "a\u{307}b", "ＡＢＣ ａｂｃ", r"\\?\UNC\MIR\home\x.mkv",
    ];
    const NEEDLES: &[&str] = &[
        "도리", "viviz", "은하(eunha)", "i", "is", "istanbul", "k", "kelvin", "ß", "strasse", "ǆ", "ǆemal", "ı",
        "abc", "ａｂｃ", r"\unc\", ".mkv", "x", " ", "(", "[", "^", "$", "|",
    ];

    #[test]
    fn literal_pattern_matches_exactly_what_lowercase_contains_matches() {
        for needle in NEEDLES {
            let needle = needle.to_lowercase();
            let pattern = literal_pattern(&needle).unwrap_or_else(|| panic!("no pattern for {needle:?}"));
            let regex = regex::Regex::new(&pattern).unwrap();
            for text in TEXTS {
                assert_eq!(regex.is_match(text), contains(Some(text), &needle), "{needle:?} in {text:?} ({pattern})");
            }
        }
    }

    #[test]
    fn literal_pattern_declines_context_dependent_needles() {
        for needle in ["σοφ", "ς", "\u{307}", "i\u{307}"] {
            assert_eq!(literal_pattern(needle), None, "{needle:?}");
        }
        assert_eq!(literal_pattern(""), None);
        assert_eq!(literal_pattern("도리").as_deref(), Some(r"\x{b3c4}\x{b9ac}"));
    }
}

#[cfg(all(test, windows))]
#[path = "search_store_tests.rs"]
mod store_tests;
