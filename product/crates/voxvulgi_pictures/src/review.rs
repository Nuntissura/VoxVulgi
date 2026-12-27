//! One review per subject, event and captured hash. A repeat find reuses the decision.
use serde_json::{json, Value};
use voxvulgi_kernel::{store_ext::read_last, text::text_leaves, ErrorCode, SbError, StorePort};
use voxvulgi_toolbox::{add::TOOLBOX_COMMIT_SQL, site_record_key};

pub const SCHEMA: &[&str] = &["DEFINE TABLE IF NOT EXISTS sb_picture_review TYPE NORMAL SCHEMALESS PERMISSIONS NONE;"];

pub fn measure(item: &mut Value, bytes: &[u8]) {
    if let Ok(size) = imagesize::blob_size(bytes) {
        item["width"] = json!(size.width);
        item["height"] = json!(size.height);
    }
}

fn validate(input: &Value, item: &Value) -> Result<(), SbError> {
    if input["evidence"].as_str().is_none_or(|s| s.trim().is_empty() || s.len() > 4096) {
        return Err(SbError::invalid_input("Record visual review evidence in at most 4096 bytes."));
    }
    match input["decision"].as_str() {
        Some("accepted") => {
            if ["width", "height"].iter().any(|k| item[*k].as_u64().unwrap_or(0) < 1080) {
                return Err(SbError::invalid_input("The captured picture needs a measured short edge of at least 1080 pixels for job 0007."));
            }
            for key in ["identity_supported", "source_native", "visually_distinct", "unmasked", "no_sunglasses",
                        "sharp", "unobstructed", "unedited", "not_proxy", "not_derivative"] {
                if input[key] != true {
                    return Err(SbError::invalid_input(format!("Check {key} before accepting this original.")));
                }
            }
        }
        Some("lower_original" | "uncertain" | "rejected" | "frame") => {}
        _ => return Err(SbError::invalid_input("Choose accepted, lower_original, uncertain, rejected or frame.")),
    }
    Ok(())
}

pub fn apply(port: &dyn StorePort, input: &Value, actor: &str, verified: bool, window: bool, now_ms: i64) -> Result<Value, SbError> {
    let absent = || SbError::new(ErrorCode::NotFound, "Choose a captured picture from your own run.");
    let id = input["run_id"].as_str().ok_or_else(absent)?;
    let hash = input["scrape_id"].as_str().filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())).ok_or_else(absent)?;
    let row = super::row(port, id)?.ok_or_else(absent)?;
    let run = super::decode(&row["request_json"])?;
    if !window && (run["verified"] != verified || run["actor"] != actor || run["window"] == true) {
        return Err(absent());
    }
    let items = super::decode(&row["items_json"])?;
    let item = items.as_array().and_then(|a| a.iter().find(|i| i["scrape_id"] == hash &&
        matches!(i["status"].as_str(), Some("new" | "known")))).ok_or_else(absent)?;
    let job = site_record_key(&json!([run["subject_id"], run["event_id"]]).to_string());
    let key = format!("{job}_{hash}");
    let rows: Vec<Value> = read_last(port, "SELECT * OMIT id FROM type::record('sb_picture_review', $key) WHERE rev != NONE;", json!({"key":key}))?;
    let current = rows.first().cloned().unwrap_or_else(|| json!({"decision":"candidate","rev":0}));
    if input.get("decision").is_some() {
        validate(input, item)?;
        let rev = input["expected_rev"].as_u64().ok_or_else(|| SbError::invalid_input("Read the review and send expected_rev."))?;
        if rev != current["rev"].as_u64().unwrap_or(0) { return Err(SbError::new(ErrorCode::RevConflict, "Read the current review first.")); }
        if !window && rev != 0 && (current["actor"] != actor || current["verified"] != verified || current["window"] == true) {
            return Err(SbError::new(ErrorCode::NotPermitted, "A different reviewer owns this decision."));
        }
        let book = voxvulgi_subjects::book_key(run["subject_id"].as_str().ok_or_else(absent)?, item["item_id"].as_str().ok_or_else(absent)?);
        let mut fields = json!({"actor":actor, "job_id":job, "book_key":book, "scrape_id":hash, "run_id":id, "rev":rev+1, "verified":verified, "window":window, "at_ms":now_ms});
        let mut text = text_leaves(&json!({"decision":input["decision"], "evidence":input["evidence"]}));
        voxvulgi_kernel::text::split_text(&mut fields, &mut text);
        let changes = json!([{"table":"sb_picture_review","key":key,"expected_rev":rev,"fields":fields,"text":text}]);
        if port.commit(TOOLBOX_COMMIT_SQL, json!({"rows":changes}))?.last() != Some(&json!([rev])) {
            return Err(SbError::new(ErrorCode::RevConflict, "The review changed. Read it again."));
        }
        return apply(port, &json!({"run_id":id,"scrape_id":hash}), actor, verified, window, now_ms);
    }
    Ok(json!({"job_id":job,"subject_id":run["subject_id"],"event_id":run["event_id"],"branch":run["branch"],
        "actor":run["actor"],"verified":run["verified"],"item":item,"review":current}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Store(std::sync::Mutex<Value>);
    impl StorePort for Store {
        fn read(&self, sql: &str, p: Value) -> Result<Vec<Value>, voxvulgi_kernel::StoreError> {
            if sql.contains("sb_picture_run") {
                let run = json!({"actor":"seat-a","verified":true,"subject_id":"s","event_id":"e"});
                let items = json!([{"status":"known","item_id":"i","scrape_id":"a".repeat(64)}]);
                return Ok(vec![json!([{"request_json":run.to_string(),"items_json":items.to_string()}])]);
            }
            let saved = self.0.lock().unwrap();
            Ok(vec![if saved["key"] == p["key"] { json!([saved["fields"]]) } else { json!([]) }])
        }
        fn commit(&self, sql: &str, p: Value) -> Result<Vec<Value>, voxvulgi_kernel::StoreError> {
            assert_eq!(sql, TOOLBOX_COMMIT_SQL);
            let mut row = p["rows"][0].clone();
            for key in ["decision","actor","evidence"] {
                row["fields"][key] = json!(&row["text"][key].as_str().unwrap()[1..]);
            }
            *self.0.lock().unwrap() = row;
            Ok(vec![json!([0])])
        }
        fn define(&self, _: &[&str]) -> Result<(), voxvulgi_kernel::StoreError> { unreachable!() }
        fn with_engine_write_lock(&self, _: &mut dyn FnMut() -> Result<(), voxvulgi_kernel::StoreError>) -> Result<(), voxvulgi_kernel::StoreError> { unreachable!() }
    }

    #[test]
    fn repeat_run_reuses_review_but_other_seat_cannot_read_the_run() {
        let port = Store::default();
        let req = json!({"run_id":"run_a","scrape_id":"a".repeat(64)});
        assert_eq!(apply(&port, &req, "seat-b", true, false, 0).unwrap_err().code, ErrorCode::NotFound);
        assert_eq!(apply(&port, &req, "seat-a", true, false, 0).unwrap()["review"]["decision"], "candidate");
        assert_eq!(apply(&port, &req, "seat-a", false, false, 0).unwrap_err().code, ErrorCode::NotFound);
        assert!(apply(&port, &req, "operator", true, true, 0).is_ok());
        let mut write = req.clone();
        write["decision"] = json!("uncertain");
        write["expected_rev"] = json!(0);
        write["evidence"] = json!("Partial view");
        assert_eq!(apply(&port, &write, "seat-a", true, false, 1).unwrap()["review"]["rev"], 1);
        assert_eq!(apply(&port, &write, "seat-a", true, false, 2).unwrap_err().code, ErrorCode::RevConflict);
        let mut replay = req;
        replay["run_id"] = json!("run_b");
        assert_eq!(apply(&port, &replay, "seat-a", true, false, 3).unwrap()["review"]["decision"], "uncertain");
    }

    #[test]
    fn original_requires_bytes_and_all_visual_checks() {
        let mut item = json!({});
        let mut input = json!({"decision":"accepted","evidence":"Checked original and reference","identity_supported":true,
            "source_native":true,"visually_distinct":true,"unmasked":true,"no_sunglasses":true,"sharp":true,
            "unobstructed":true,"unedited":true,"not_proxy":true,"not_derivative":true});
        measure(&mut item, b"not a picture");
        assert!(validate(&input, &item).is_err());
        measure(&mut item, b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x048\0\0\x08p\x08\x02\0\0\0");
        assert_eq!(item["width"], 1080);
        validate(&input, &item).unwrap();
        item["width"] = json!(1079);
        assert!(validate(&input, &item).is_err());
        item["width"] = json!(1080);
        input["unmasked"] = json!(false);
        assert!(validate(&input, &item).is_err());
        input["decision"] = json!("rejected");
        validate(&input, &item).unwrap();
    }
}
