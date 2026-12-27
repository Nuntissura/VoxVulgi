//! Free text stored exactly (WP-0372, VV-0372-TD-002, TD-003): over the store's JSON `/rpc` a
//! parameter string that fully parses as a datetime, a record id (`a:b`) or a uuid is stored as
//! that type. Every free text a Sourcebook planner writes is therefore sent as `"~" + text` and
//! stored through `string::slice($v, 1)` ([`text_merge!`]); ids, numbers and booleans are never
//! guarded. Rows of a conditional commit carry `fields` (sent as they are) and `text` (guarded
//! free text, merged over `fields` by the commit); [`split_text`] moves every [`TEXT_FIELDS`] key
//! from `fields` to `text`, so a planner cannot send one unguarded.

use serde_json::{Map, Value};

/// Field names that hold free text in every Sourcebook table a planner writes (never an id).
/// WP-0373: `added_by`, `note` and `site_key` (sources and sites added by an agent or the
/// operator; a site key such as `localhost:8080` has the shape of a record id).
pub const TEXT_FIELDS: [&str; 15] =
    ["text", "actor", "name", "name_fold", "names", "begin_date", "profile_link", "profile_id", "label", "store_path", "host", "wait_reason", "added_by", "note", "site_key"];

/// The guarded form of a free text: `"~" + text`.
pub fn text(s: &str) -> Value {
    Value::String(format!("~{s}"))
}

/// [`text`] of a nullable free text; null stays null (never sliced).
pub fn opt_text(s: Option<&str>) -> Value {
    s.map_or(Value::Null, text)
}

/// Every string leaf of a value guarded, through arrays and the objects in them (`names[]`);
/// numbers, booleans and null unchanged.
pub fn text_leaves(v: &Value) -> Value {
    match v {
        Value::String(s) => text(s),
        Value::Array(items) => Value::Array(items.iter().map(text_leaves).collect()),
        Value::Object(map) => Value::Object(map.iter().map(|(k, x)| (k.clone(), text_leaves(x))).collect()),
        other => other.clone(),
    }
}

/// Moves every [`TEXT_FIELDS`] key of the object `fields` into the object `text`, guarded with
/// [`text_leaves`] (a key `text` already holds is left there). `text` becomes an object.
pub fn split_text(fields: &mut Value, text: &mut Value) {
    if !text.is_object() {
        *text = Value::Object(Map::new());
    }
    let (Some(fields), Some(text)) = (fields.as_object_mut(), text.as_object_mut()) else { return };
    for key in TEXT_FIELDS {
        if let Some(value) = fields.remove(key) {
            text.entry(key).or_insert_with(|| text_leaves(&value));
        }
    }
}

/// The values the commit stores for a row's `text` (the Rust form of [`text_merge!`]: the first
/// character of every string leaf removed; used by fakes and checks).
pub fn unguarded(text: &Value) -> Map<String, Value> {
    fn strip(v: &Value) -> Value {
        match v {
            Value::String(s) => Value::String(s.chars().skip(1).collect()),
            Value::Array(items) => Value::Array(items.iter().map(strip).collect()),
            Value::Object(map) => Value::Object(map.iter().map(|(k, x)| (k.clone(), strip(x))).collect()),
            other => other.clone(),
        }
    }
    text.as_object().map(|m| m.iter().map(|(k, v)| (k.clone(), strip(v))).collect()).unwrap_or_default()
}

/// SurrealQL of `fields` with the guarded `text` merged over it (`text` may be NONE or null):
/// every string leaf of `text`, at top level, in arrays and in the objects of arrays, through
/// `string::slice(v, 1)`; null leaves stay null. Default arguments `$r.fields`, `$r.text`.
#[macro_export]
macro_rules! text_merge {
    () => {
        $crate::text_merge!("$r.fields", "$r.text")
    };
    ($fields:literal, $text:literal) => {
        concat!(
            "object::extend(", $fields, ", object::from_entries(object::entries(", $text, " ?? {}).map(|$e| [$e[0], ",
            "IF type::is_array($e[1]) { $e[1].map(|$x| IF type::is_object($x) { object::from_entries(object::entries($x).map(|$y| [$y[0], ",
            "IF type::is_string($y[1]) { string::slice($y[1], 1) } ELSE { $y[1] }])) } ",
            "ELSE IF type::is_string($x) { string::slice($x, 1) } ELSE { $x }) } ",
            "ELSE IF type::is_string($e[1]) { string::slice($e[1], 1) } ELSE { $e[1] }])))"
        )
    };
}

/// [`text_merge!`] of `$r.fields` and `$r.text`.
pub const TEXT_MERGE: &str = text_merge!();

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn wp0372_text_guards_and_strips_exactly() {
        assert_eq!(text("a:b"), json!("~a:b"));
        assert_eq!(opt_text(None), Value::Null);
        assert_eq!(opt_text(Some("")), json!("~"));
        let mut fields = json!({"rev": 2, "name": "2004-02-29", "actor": "codex:agent1", "profile_id": null, "names": [{"name": "a:b", "fold": "a:b", "match": true}], "vv_id": "0f8fad5b-d9cb-469f-a165-70867728950e"});
        let mut moved = Value::Null;
        split_text(&mut fields, &mut moved);
        assert_eq!(fields, json!({"rev": 2, "vv_id": "0f8fad5b-d9cb-469f-a165-70867728950e"}), "ids and numbers stay; text keys leave fields");
        assert_eq!(moved, json!({"name": "~2004-02-29", "actor": "~codex:agent1", "profile_id": null, "names": [{"name": "~a:b", "fold": "~a:b", "match": true}]}));
        let back = unguarded(&moved);
        assert_eq!(Value::Object(back), json!({"name": "2004-02-29", "actor": "codex:agent1", "profile_id": null, "names": [{"name": "a:b", "fold": "a:b", "match": true}]}));
        let hangul = "\u{D55C}\u{AD6D}\u{C5B4} e\u{301}";
        assert_eq!(unguarded(&json!({"t": text(hangul)}))["t"], json!(hangul), "one code point removed");
        let mut again = json!({"label": "x"});
        let mut held = json!({"label": "~kept"});
        split_text(&mut again, &mut held);
        assert_eq!(held, json!({"label": "~kept"}), "a key text already holds is kept");
        assert!(TEXT_MERGE.starts_with("object::extend($r.fields, ") && TEXT_MERGE.contains("$r.text ?? {}") && TEXT_MERGE.contains("string::slice($e[1], 1)"));
        assert_eq!(text_merge!("$row", "$text"), TEXT_MERGE.replace("$r.fields", "$row").replace("$r.text", "$text"));
    }
}
