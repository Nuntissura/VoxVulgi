//! WP-0372 (VV-0372-TD-002, TD-011): free text sent through JSON `/rpc` is re-parsed by the
//! pinned SurrealDB 4.0.1; a string that fully parses as a record id (`a:b`, `mailto:x`), a
//! datetime (`2004-02-29`) or a uuid is stored as that type, at any depth. Text therefore
//! travels as `"~" + text` and the statement stores `string::slice(value, 1)`.
//!
//! Top-level text uses `format!("~{…}")` or `bind_literal_text_fields`. A whole or nested
//! object names its text leaves here, once per shape: Rust prefixes exactly those leaves
//! (`guard_leaves`) and the statement strips exactly those leaves (`$vv_strip`, given the same
//! list as a parameter), so the two lists cannot drift. A null or absent leaf is sent as it is
//! and never sliced; ids are never named.

use serde_json::Value;

/// `library_item` text written whole (`CREATE … CONTENT $item`) or column by column from `$item`.
pub(crate) const LIBRARY_ITEM_TEXT: &[&str] = &[
    "title", "source_uri", "media_path", "thumbnail_path", "container", "video_codec", "audio_codec",
    "title_problem",
];

/// `ingest_provenance` text.
pub(crate) const PROVENANCE_TEXT: &[&str] = &["source_url"];

/// `job` text written whole (`CREATE … CONTENT $job`).
pub(crate) const JOB_TEXT: &[&str] = &["target_title"];

/// `job_attempt` text (history rows written whole).
pub(crate) const JOB_ATTEMPT_TEXT: &[&str] = &["error"];

/// Text of a dub or job-type artifact (`dub_artifact`); `files[]` is handled per element.
pub(crate) const ARTIFACT_TEXT: &[&str] = &["variant_key", "path"];

/// Text of one artifact file (`dub_artifact.files[]`).
pub(crate) const ARTIFACT_FILE_TEXT: &[&str] = &["path"];

/// Source voice reference report: bundles, their clips, and failures; `warnings[]`, `notes[]` and
/// `unavailable_speakers[]` are arrays of text.
pub(crate) const VOICE_BUNDLE_TEXT: &[&str] = &["speaker_key", "candidate_path", "json_path"];
pub(crate) const VOICE_CLIP_TEXT: &[&str] = &["text_preview", "clip_path"];
pub(crate) const VOICE_FAILURE_TEXT: &[&str] = &["speaker_key", "error"];

/// `library_transfer_run.summary` text (the bundle path of an import).
pub(crate) const TRANSFER_SUMMARY_TEXT: &[&str] = &["path"];

fn list(leaves: &[&str]) -> String {
    let quoted: Vec<String> = leaves.iter().map(|leaf| format!("'{leaf}'")).collect();
    format!("[{}]", quoted.join(", "))
}

/// Statements every query that strips guarded values runs first (`with_text`):
/// - `$vv_text(v)`: the text of a guarded string; any other value (null, none) unchanged.
/// - `$vv_strip(o, keys)`: `o` with each named leaf that is a string unguarded.
/// - `$vv_artifact(a)`, `$vv_voice_report(r)`: the nested shapes above.
/// - `$vv_<shape>_text`: the leaf lists above, generated from the Rust constants.
pub(crate) fn text_sql() -> &'static str {
    static SQL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SQL.get_or_init(|| format!(
        "LET $vv_text = |$v| IF type::is_string($v) {{ string::slice($v, 1) }} ELSE {{ $v }};
LET $vv_strip = |$o, $keys| IF type::is_object($o) {{ object::extend($o, object::from_entries(
    $keys.filter(|$k| type::is_string($o[$k])).map(|$k| [$k, string::slice($o[$k], 1)]))) }} ELSE {{ $o }};
LET $vv_item_text = {item};
LET $vv_provenance_text = {provenance};
LET $vv_job_text = {job};
LET $vv_attempt_text = {attempt};
LET $vv_transfer_summary_text = {summary};
LET $vv_artifact = |$a| IF type::is_object($a) {{ object::extend($vv_strip($a, {artifact}),
    IF type::is_array($a.files) {{ {{ files: $a.files.map(|$f| $vv_strip($f, {file})) }} }} ELSE {{ {{}} }}) }} ELSE {{ $a }};
LET $vv_voice_report = |$r| IF type::is_object($r) {{ object::extend($r, {{
    bundles: ($r.bundles ?? []).map(|$b| object::extend($vv_strip($b, {bundle}), {{
        warnings: ($b.warnings ?? []).map(|$w| $vv_text($w)), notes: ($b.notes ?? []).map(|$n| $vv_text($n)),
        clips: ($b.clips ?? []).map(|$c| $vv_strip($c, {clip})) }})),
    unavailable_speakers: ($r.unavailable_speakers ?? []).map(|$s| $vv_text($s)),
    errors: ($r.errors ?? []).map(|$e| $vv_strip($e, {failure})) }}) }} ELSE {{ $r }};
",
        item = list(LIBRARY_ITEM_TEXT), provenance = list(PROVENANCE_TEXT), job = list(JOB_TEXT),
        attempt = list(JOB_ATTEMPT_TEXT), summary = list(TRANSFER_SUMMARY_TEXT), artifact = list(ARTIFACT_TEXT),
        file = list(ARTIFACT_FILE_TEXT), bundle = list(VOICE_BUNDLE_TEXT), clip = list(VOICE_CLIP_TEXT),
        failure = list(VOICE_FAILURE_TEXT),
    ))
}

/// Number of statements `text_sql` runs in front of a query (for result indexes).
#[cfg(test)]
pub(crate) const TEXT_SQL_STATEMENTS: usize = 9;

/// `sql` with `text_sql` in front.
pub(crate) fn with_text(sql: &str) -> String {
    format!("{}{sql}", text_sql())
}

/// Guards the text leaves of a dub or job-type artifact (`$vv_artifact` strips them).
pub(crate) fn guard_artifact(artifact: &mut Value) {
    guard_leaves(artifact, ARTIFACT_TEXT);
    if let Some(files) = artifact.get_mut("files") {
        guard_each(files, ARTIFACT_FILE_TEXT);
    }
}

/// Guards the text of a source voice reference report (`$vv_voice_report` strips it).
pub(crate) fn guard_voice_report(report: &mut Value) {
    let guard_texts = |values: Option<&mut Value>| {
        if let Some(Value::Array(values)) = values {
            for value in values {
                *value = guard_value(value);
            }
        }
    };
    if let Some(bundles) = report.get_mut("bundles").and_then(Value::as_array_mut) {
        for bundle in bundles {
            guard_leaves(bundle, VOICE_BUNDLE_TEXT);
            guard_texts(bundle.get_mut("warnings"));
            guard_texts(bundle.get_mut("notes"));
            if let Some(clips) = bundle.get_mut("clips") {
                guard_each(clips, VOICE_CLIP_TEXT);
            }
        }
    }
    guard_texts(report.get_mut("unavailable_speakers"));
    if let Some(errors) = report.get_mut("errors") {
        guard_each(errors, VOICE_FAILURE_TEXT);
    }
}

/// `"~" + text`.
pub(crate) fn guard(text: &str) -> String {
    format!("~{text}")
}

/// A string becomes `"~" + text`; any other value (null) is returned unchanged.
pub(crate) fn guard_value(value: &Value) -> Value {
    match value.as_str() {
        Some(text) => Value::String(guard(text)),
        None => value.clone(),
    }
}

/// Prefixes the named leaves of an object that are strings; anything else is left as it is.
pub(crate) fn guard_leaves(value: &mut Value, leaves: &[&str]) {
    if let Some(object) = value.as_object_mut() {
        for leaf in leaves {
            if let Some(Value::String(text)) = object.get_mut(*leaf) {
                *text = guard(text);
            }
        }
    }
}

/// `guard_leaves` for every object of an array.
pub(crate) fn guard_each(values: &mut Value, leaves: &[&str]) {
    if let Some(array) = values.as_array_mut() {
        for value in array {
            guard_leaves(value, leaves);
        }
    }
}

/// Guarded and raw forms of the same texts, for reads that must also find rows stored typed
/// before WP-0372 (VV-0372-TD-005): `field IN array::concat($g.map(|$x| string::slice($x, 1)), $raw)`.
pub(crate) fn guarded_and_raw<'a>(texts: impl IntoIterator<Item = &'a str>) -> (Vec<String>, Vec<String>) {
    texts.into_iter().map(|text| (guard(text), text.to_owned())).unzip()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn wp0372_named_string_leaves_only_are_guarded() {
        let mut item = json!({"vv_id": "0f8fad5b-d9cb-469f-a165-70867728950e", "title": "a:b",
            "thumbnail_path": null, "duration_ms": 5, "media_path": "D:\\x"});
        guard_leaves(&mut item, LIBRARY_ITEM_TEXT);
        assert_eq!(item, json!({"vv_id": "0f8fad5b-d9cb-469f-a165-70867728950e", "title": "~a:b",
            "thumbnail_path": null, "duration_ms": 5, "media_path": "~D:\\x"}));
        assert_eq!(guard_value(&json!(null)), json!(null));
        assert_eq!(guard_value(&json!("2004-02-29")), json!("~2004-02-29"));
        let mut files = json!([{"path": "a:b", "kind": "x"}, {"path": null}]);
        guard_each(&mut files, ARTIFACT_FILE_TEXT);
        assert_eq!(files, json!([{"path": "~a:b", "kind": "x"}, {"path": null}]));
        assert!(!LIBRARY_ITEM_TEXT.iter().any(|leaf| leaf.ends_with("_id")), "ids are never guarded");
        assert_eq!(text_sql().matches("\nLET $vv_").count() + 1, TEXT_SQL_STATEMENTS);
        assert!(text_sql().starts_with("LET $vv_text"));
    }
}
