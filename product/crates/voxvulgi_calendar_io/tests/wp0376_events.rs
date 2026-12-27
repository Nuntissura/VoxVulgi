mod support;

use serde_json::{json, Value};
use support::{op, seoul_ms, sid, FakeHost};
use voxvulgi_calendar_io::dispatch;
use voxvulgi_kernel::CancelFlag;

#[test]
fn event_sources_count_accounts_then_unattributed_pages_across_all_rows() {
    use voxvulgi_calendar::reads::{calendar_page, event_get, PageRequest};
    use voxvulgi_subjects::profile::{added_link, source_key};
    let host = FakeHost::new();
    host.subject(&sid(1), "person", &["Summer"]);
    let event = support::define(&host, 21, "Fansign", "2024-12-01", &[&sid(1)]);
    let id = event["event_id"].as_str().unwrap();
    let empty = support::define(&host, 22, "Other", "2024-12-02", &[&sid(1)]);
    for (branch, account, page) in [
        ("one", Some("@fan"), Some("https://example.org/a")),
        ("two", Some("fan"), Some("https://example.org/b")),
        ("three", Some("another"), Some("https://example.org/a")),
        ("duplicate", None, Some("https://EXAMPLE.org/a?utm_source=test")),
        ("query", None, None),
        ("article", None, Some("https://example.org/c")),
    ] {
        host.port.put("sb_branch", branch, json!({"event_id":id, "branch":branch, "site_key":"example.org", "account":account, "page":page}));
    }
    let key = |path: &str| source_key(&added_link("page", &format!("https://example.org/{path}")).unwrap().link);
    for (branch, page, outcome) in [("one","d","ok"), ("query","e","ok"), ("query","f","error")] {
        host.port.put("sb_visit", page, json!({"event_id":id,"kind":"page","branch":branch,"page_key":key(page),"outcome":outcome}));
    }
    for (page, state) in [("c","confirmed"), ("d","confirmed"), ("g","confirmed"), ("h","by_date")] {
        host.port.put("sb_placement", page, json!({"event_id":id,"item_id":page,"state":state}));
        host.port.put("sb_book_item", page, json!({"item_id":page,"in_book":true,"page_link":format!("https://example.org/{page}")}));
    }
    // Two accounts plus c, e and g. A date match alone does not establish a source.
    assert_eq!(event_get(&host.port, id).unwrap()["source_count"], 5);
    let req = PageRequest { subject_id: None, show_all: true, today: 20251210, cursor: None, around_day: None, limit: None };
    let page = calendar_page(&host.port, &req).unwrap();
    let rows = page["rows"].as_array().unwrap();
    assert_eq!(rows.iter().find(|r| r["event_id"] == id).unwrap()["source_count"], 5);
    assert_eq!(rows.iter().find(|r| r["event_id"] == empty["event_id"]).unwrap()["source_count"], 0);
}

#[test]
fn scheduled_time_controls_confirmation_even_on_the_same_day() {
    let host = FakeHost::new();
    host.subject(&sid(1), "person", &["Summer"]);
    let start = seoul_ms(20241201, 23, 0);
    host.set_gate(|g| g.now_ms = start - 1);
    let call = |name: &str, data: &Value, n| dispatch(&host, &format!("sourcebook.calendar.event.{name}"), data, Some(&op(n)), &CancelFlag::new());
    let mut event = json!({
        "name":"Broadcast", "kind":"broadcast", "subject_ids":[sid(1)],
        "when":{"start":{"value":"2024-12-01T23:00:00+09:00","precision":"minute"}},
        "timeline_state":"verified", "evidence_url":"https://example.org/programme"
    });
    assert!(call("define", &event, 11).is_err());
    event["timeline_state"] = Value::Null;
    let id = call("define", &event, 12).unwrap()["event_id"].clone();
    let get = json!({"event_id":id,"today":20991231});
    let confirm = json!({"event_ids":[id],"confirmed":true,"today":20991231});
    let plan = call("get", &get, 13).unwrap();
    assert_eq!(plan["source_count"], 1);
    assert_eq!(plan["timeline_state"], "planned");
    assert_eq!(plan["can_confirm"], false);
    assert!(call("confirm", &confirm, 14).is_err());
    host.set_gate(|g| g.now_ms = start);
    assert_eq!(call("get", &get, 15).unwrap()["can_confirm"], true);
    call("confirm", &confirm, 16).unwrap();
    assert_eq!(call("get", &get, 17).unwrap()["timeline_state"], "verified");
}

#[test]
fn timeline_occurrence_evidence_confirmation_and_plans() {
    let host = FakeHost::new();
    host.set_gate(|g| { g.from_window = false; g.actor = "agent-1".into(); });
    host.subject(&sid(1), "person", &["Summer"]);
    host.subject(&sid(2), "group", &["Group"]);
    let write = |name: &str, data: &Value, n| dispatch(&host, &format!("sourcebook.calendar.event.{name}"), data, Some(&op(n)), &CancelFlag::new());
    let get = |id: &Value| dispatch(&host, "sourcebook.calendar.event.get", &json!({"event_id":id}), None, &CancelFlag::new()).unwrap();

    let mut event = json!({
        "name":"Launch", "kind":"brand_event", "subject_ids":[sid(1), sid(2)],
        "when":{"start":{"value":"2024-02-29","precision":"date"}},
        "timeline_state":"verified", "career_phase":"era:debut", "published_on":"2024-03-01"
    });
    assert!(write("define", &event, 1).is_err());
    event["evidence_url"] = json!("https://user:secret@example.org/post");
    assert!(write("define", &event, 2).is_err());
    event["evidence_url"] = json!("https://example.org/post");
    event["published_on"] = json!("2025-02-29");
    assert!(write("define", &event, 3).is_err());
    event["published_on"] = json!("2024-03-01");
    let first = write("define", &event, 4).unwrap();
    assert_eq!(first["created"], true);
    let replay = write("define", &event, 5).unwrap();
    assert_eq!(replay["created"], false);
    assert_eq!(replay["event_id"], first["event_id"]);
    let row = get(&first["event_id"]);
    for key in ["kind", "timeline_state", "career_phase", "evidence_url", "published_on"] {
        assert_eq!(row[key], event[key], "{key}");
    }
    assert_eq!(row["confirm_state"], "confirmed");
    assert_eq!(row["subjects"].as_array().unwrap().len(), 2);

    event["name"] = json!("Group post");
    event["kind"] = json!("social_post");
    event["timeline_state"] = json!("proposed");
    event["subject_ids"] = json!([sid(2)]);
    let proposal = write("define", &event, 6).unwrap();
    let proposed = get(&proposal["event_id"]);
    assert_eq!(proposed["confirm_state"], "unconfirmed");
    assert_eq!(proposed["can_confirm"], true);
    event["when"]["start"]["value"] = json!("2099-01-01");
    event["timeline_state"] = json!("verified");
    assert!(write("define", &event, 7).is_err());
    event["timeline_state"] = Value::Null;
    let future = write("define", &event, 8).unwrap();
    let plan = get(&future["event_id"]);
    assert_eq!(plan["timeline_state"], "planned");
    assert_eq!(plan["confirm_state"], "unconfirmed");
    assert_eq!(plan["can_confirm"], false);
    host.set_gate(|g| g.from_window = true);
    let confirm = |row: &Value| json!({"event_ids":[row["event_id"]],"confirmed":true,"today":20991231});
    assert!(write("confirm", &confirm(&plan), 9).is_err());
    write("confirm", &confirm(&proposed), 10).unwrap();
    assert_eq!(get(&proposal["event_id"])["timeline_state"], "verified");
    assert_eq!(get(&future["event_id"])["confirm_state"], "unconfirmed");
}
