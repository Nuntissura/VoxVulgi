//! WP-0361 engine-shaped archiver seeds for the host store tests (decision fixtures): subscription
//! rows of the four services with uuid-typed ids as the live store holds them (spike 8), and the
//! membership, source identity, provider item and provider metadata rows of their member items
//! (the columns of the engine's v68 fixture; the record keys the engine reads by). These are
//! test-only writes into an in-memory server the test started; Sourcebook's code never writes
//! these tables, and `row_hashes` proves it (A15).
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use voxvulgi_sourcebook_host::{CancelFlag, CommandRequest, Host, SbError, StorePort, Surface};

/// The archiver and library tables whose rows Sourcebook must never change (A15).
pub const ARCHIVER_TABLES: [&str; 11] = [
    "youtube_subscription", "instagram_subscription", "tiktok_subscription", "image_subscription",
    "youtube_subscription_archive_member", "media_source_membership", "media_source_association", "media_source_identity",
    "provider_subscription_item", "media_provider_metadata", "library_item",
];

pub const T0: i64 = 1_760_000_000_000;

#[derive(Clone, Debug)]
pub struct Sub {
    pub service: &'static str,
    pub id: String,
    pub url: String,
    pub title: String,
    pub profile_id: Option<String>,
}

impl Sub {
    pub fn new(service: &'static str, url: &str, title: &str) -> Sub {
        Sub { service, id: uuid::Uuid::new_v4().to_string(), url: url.into(), title: title.into(), profile_id: None }
    }
}

/// One member item of a subscription: its media id, its library item (None: not downloaded), the
/// provider title, and upload times from provider metadata and from the provider item.
#[derive(Clone, Debug, Default)]
pub struct Member {
    pub media_id: String,
    pub library_item: Option<String>,
    pub title: String,
    pub metadata_published_at_ms: Option<i64>,
    pub item_published_at_ms: Option<i64>,
    /// The library item is keyed by the text form of a uuid (see `library_text_keys`).
    pub text_key: bool,
}

fn commit(port: &dyn StorePort, sql: &str, params: Value) {
    port.commit(sql, params).unwrap_or_else(|e| panic!("fixture seed failed: {e:?}"));
}

/// The engine's typed_text_key: SHA-256 of `[["str", service], ["str", media_id]]`.
pub fn metadata_key(service: &str, media_id: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(json!([["str", service], ["str", media_id]]).to_string()))
}

/// A subscription row of its service, keyed and identified by a uuid value.
pub fn subscription(port: &dyn StorePort, sub: &Sub) {
    let common = json!({
        "title": sub.title, "source_url": sub.url, "output_dir_override": null, "active": 1, "refresh_interval_minutes": 60,
        "last_queued_at_ms": null, "consecutive_failures": 0, "next_allowed_refresh_at_ms": null, "created_at_ms": T0, "updated_at_ms": T0,
    });
    let extra = match sub.service {
        "youtube" => json!({"folder_map": "f", "use_browser_cookies": 0, "browser_cookie_source": null, "preset_id": null, "library_id": null,
            "last_error_at_ms": null, "source_status": "normal", "last_checked_at_ms": T0}),
        "instagram" | "tiktok" => json!({"folder_map": "f", "use_browser_cookies": 0, "browser_cookie_source": null, "canonical_profile_id": sub.profile_id,
            "max_items_per_refresh": 50, "include_posts": 1, "include_reels": 1, "include_stories": 0, "provider_name": "fixture",
            "provider_version": null, "capability_epoch": 1, "consecutive_successes": 0, "last_canonical_discovery_count": 0, "cursor_json": null}),
        _ => json!({"source_kind": "web", "max_pages": 1, "delay_ms": 0, "allow_cross_domain": 0, "follow_content_links": 0,
            "skip_url_keywords_json": "[]", "last_job_id": null}),
    };
    let mut row = common;
    row.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    commit(port, "CREATE type::record($table, <uuid>$id) CONTENT object::extend($row, {vv_id: <uuid>$id}) RETURN NONE;",
        json!({"table": format!("{}_subscription", sub.service), "id": sub.id, "row": row}));
}

/// Member rows of `sub`: membership (subscription id as a uuid value), the source identity
/// (`<service>__<media_id>`, library item id as the library key's type), the provider item and the
/// provider metadata (keyed by typed_text_key). Identity and metadata are written once per media id.
pub fn members(port: &dyn StorePort, sub: &Sub, members: &[Member]) {
    for chunk in members.chunks(500) {
        let rows: Vec<Value> = chunk.iter().map(|m| json!({
            "key": format!("{}__{}__{}", sub.service, m.media_id, sub.id), "ikey": format!("{}__{}", sub.service, m.media_id),
            "mkey": metadata_key(sub.service, &m.media_id), "media_id": m.media_id, "lib": m.library_item,
            "lib_uuid": m.library_item.as_deref().is_some_and(|l| uuid::Uuid::parse_str(l).is_ok()), "text": m.text_key,
            "title": m.title, "meta_pub": m.metadata_published_at_ms, "item_pub": m.item_published_at_ms,
        })).collect();
        commit(port, "FOR $r IN $rows {
            CREATE type::record('media_source_membership', $r.key) CONTENT {service: $service, media_id: $r.media_id,
                source_subscription_id: <uuid>$sid, source_kind: 'playlist', source_url_snapshot: $url, source_title_snapshot: $title,
                evidence_kind: 'fixture', created_at_ms: 1, updated_at_ms: 1} RETURN NONE;
            CREATE type::record('provider_subscription_item', $r.key) CONTENT {service: $service, subscription_id: <uuid>$sid,
                media_id: $r.media_id, source_url: $url, title: $r.title, published_at_ms: $r.item_pub, state: 'materialized',
                library_item_id: NONE, discovered_at_ms: 1, updated_at_ms: 1} RETURN NONE;
            IF record::exists(type::record('media_source_identity', $r.ikey)) = false {
                CREATE type::record('media_source_identity', $r.ikey) CONTENT {service: $service, media_id: $r.media_id,
                    canonical_url: $url, library_item_id: IF $r.lib = NONE OR $r.lib = NULL { NONE } ELSE IF $r.text { <string>$r.lib } ELSE IF $r.lib_uuid { <uuid>$r.lib } ELSE { $r.lib },
                    created_at_ms: 1, updated_at_ms: 1} RETURN NONE;
                CREATE type::record('media_provider_metadata', $r.mkey) CONTENT {service: $service, media_id: $r.media_id,
                    raw_title: $r.title, published_at_ms: $r.meta_pub, observed_at_ms: 1, updated_at_ms: 1} RETURN NONE;
            };
        };", json!({"rows": rows, "service": sub.service, "sid": sub.id, "url": sub.url, "title": sub.title}));
    }
}

/// Library rows of `ids` (pictures), newest first by index; uuid-shaped ids are keyed by a uuid
/// value, as the migrated live store keys them (spike 8), the others by text, as fresh imports.
pub fn library(port: &dyn StorePort, ids: &[String], newest_ms: i64) {
    let rows: Vec<Value> = ids.iter().enumerate().map(|(i, id)| json!({
        "id": id, "uuid": uuid::Uuid::parse_str(id).is_ok(),
        "row": {"created_at_ms": newest_ms - i as i64 * 1_000, "file_status": "available", "source_type": "local_file",
            "source_uri": format!("file:///D_media/{id}.jpg"), "title": format!("library title {id}"), "media_path": format!("D_media/{id}.jpg"),
            "duration_ms": null, "width": null, "height": null, "container": null, "video_codec": null, "audio_codec": null, "thumbnail_path": null},
    })).collect();
    for chunk in rows.chunks(2_000) {
        commit(port, "FOR $r IN $rows {
            IF $r.uuid { CREATE type::record('library_item', <uuid>$r.id) CONTENT object::extend($r.row, {vv_id: <uuid>$r.id}) RETURN NONE; }
            ELSE { CREATE type::record('library_item', $r.id) CONTENT object::extend($r.row, {vv_id: $r.id}) RETURN NONE; };
        };", json!({"rows": chunk}));
    }
}

/// Library rows keyed by the text form of uuid-shaped ids (a uuid-shaped parameter reaches the
/// server as a uuid value, so the text form is made explicitly).
pub fn library_text_keys(port: &dyn StorePort, ids: &[String], newest_ms: i64) {
    let rows: Vec<Value> = ids.iter().enumerate().map(|(i, id)| json!({"id": id, "at": newest_ms - i as i64 * 1_000, "path": format!("D_media/{id}.jpg")})).collect();
    commit(port, "FOR $r IN $rows { CREATE type::record('library_item', <string>$r.id) CONTENT {vv_id: <string>$r.id, created_at_ms: $r.at,
        file_status: 'available', source_type: 'local_file', source_uri: 'file:///x', title: 'text key', media_path: $r.path, duration_ms: NULL,
        width: NULL, height: NULL, container: NULL, video_codec: NULL, audio_codec: NULL, thumbnail_path: NULL} RETURN NONE; };", json!({"rows": rows}));
}

/// A member list: `n` media ids `<prefix>-<i>`, each downloaded as library item `<prefix>-lib-<i>`
/// unless `i` is in `missing`, titled `title(i)`, dated by metadata when `dated(i)`.
pub fn member_list(prefix: &str, n: usize, title: impl Fn(usize) -> String, dated: impl Fn(usize) -> Option<i64>, missing: &[usize]) -> Vec<Member> {
    (0..n).map(|i| Member {
        media_id: format!("{prefix}-{i:05}"),
        library_item: (!missing.contains(&i)).then(|| format!("{prefix}-lib-{i:05}")),
        title: title(i),
        metadata_published_at_ms: dated(i),
        item_published_at_ms: None,
        text_key: false,
    }).collect()
}

/// Library items of a member list (those downloaded).
pub fn downloaded(list: &[Member]) -> Vec<String> {
    list.iter().filter_map(|m| m.library_item.clone()).collect()
}

// ---- Subject helpers over the command registry (the bridge's own path) ----

/// The tests of one binary run one at a time: the save gate is process-wide (one host per app),
/// so parallel tests with sync runs would fill its wait queue (BUSY) and measure each other.
pub fn serial() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A command through the registry; a BUSY answer (the process-wide save gate is shared by the
/// tests of a binary running in parallel) is asked again after its retry time, as the UI does.
pub fn cmd(host: &Host, command: &str, input: Value, op: Option<&str>) -> Result<Value, SbError> {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let answer = host.dispatch(CommandRequest {
            command: command.into(), input: input.clone(), operation_id: op.map(str::to_owned), actor: "operator".into(),
            actor_verified: true, surface: if matches!(command, "sourcebook.run.status" | "sourcebook.subject.define" | "sourcebook.calendar.event.define") { Surface::Window } else { Surface::Bridge }, cancel: CancelFlag::new(),
        });
        match answer {
            Err(error) if error.code == voxvulgi_sourcebook_host::ErrorCode::Busy && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(error.retry_after_ms.unwrap_or(250).max(50)));
            }
            other => return other,
        }
    }
}

pub fn new_op() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Waits for a run to end (at most 300 s) and answers its record; `Null` passes through.
pub fn wait_run(host: &Host, run_id: &Value) -> Value {
    let Some(run_id) = run_id.as_str() else { return Value::Null };
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        // A run announced before it starts (a sync after a restore) is not known for a moment.
        let status = match cmd(host, "sourcebook.run.status", json!({"run_id": run_id}), None) {
            Err(error) if error.code == voxvulgi_sourcebook_host::ErrorCode::NotFound && Instant::now() < deadline => Value::Null,
            other => other.unwrap(),
        };
        if !status.is_null() && status["state"] != "running" {
            return status;
        }
        assert!(Instant::now() < deadline, "run {run_id} did not end");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Makes a subject (a duplicate display name is confirmed); answers its id.
pub fn subject(host: &Host, kind: &str, names: &[(&str, bool)]) -> String {
    let names: Vec<Value> = names.iter().map(|(name, matching)| json!({"name": name, "match": matching})).collect();
    let answer = cmd(host, "sourcebook.subject.define", json!({"subject_id": null, "kind": kind, "names": names, "begin_date": null,
        "expected_rev": 0, "confirm_duplicate": true}), Some(&new_op())).unwrap_or_else(|e| panic!("subject.define: {e:?}"));
    answer["subject_id"].as_str().expect("subject_id").to_owned()
}

/// The subscription list entry whose profile link is `link`.
pub fn source(host: &Host, link: &str) -> Value {
    let list = cmd(host, "sourcebook.subscriptions.list", json!({"service": null, "query": null, "subject_id": null}), None).unwrap();
    list["sources"].as_array().unwrap().iter().find(|s| s["profile_link"] == link).cloned()
        .unwrap_or_else(|| panic!("no source {link} in {list}"))
}

/// The subscription list entry holding subscription `subscription_id`: `(service, profile_link)`.
pub fn source_of(host: &Host, subscription_id: &str) -> (String, String) {
    let list = cmd(host, "sourcebook.subscriptions.list", json!({}), None).unwrap();
    let entry = list["sources"].as_array().unwrap().iter()
        .find(|s| s["subscriptions"].as_array().unwrap().iter().any(|x| x["subscription_id"] == subscription_id))
        .unwrap_or_else(|| panic!("subscription {subscription_id} not listed: {list}"));
    (entry["service"].as_str().unwrap().to_owned(), entry["profile_link"].as_str().unwrap().to_owned())
}

/// Links or unlinks profile links and waits for the sync the change started.
pub fn link(host: &Host, subject_id: &str, links: &[(&str, &str)], linked: bool) -> Value {
    let links: Vec<Value> = links.iter().map(|(service, link)| json!({"service": service, "profile_link": link})).collect();
    let answer = cmd(host, "sourcebook.source.link", json!({"subject_id": subject_id, "profile_links": links, "linked": linked}), Some(&new_op()))
        .unwrap_or_else(|e| panic!("source.link: {e:?}"));
    wait_run(host, &answer["sync_run_id"]);
    answer
}

pub fn member(host: &Host, group: &str, person: &str, linked: bool) -> Value {
    let answer = cmd(host, "sourcebook.member.set", json!({"group_id": group, "person_id": person, "linked": linked}), Some(&new_op()))
        .unwrap_or_else(|e| panic!("member.set: {e:?}"));
    wait_run(host, &answer["sync_run_id"]);
    answer
}

/// Runs `sourcebook.book.sync` for one subject (or all) to its end; answers the run's report.
pub fn sync(host: &Host, subject_id: Option<&str>) -> Value {
    let started = cmd(host, "sourcebook.book.sync", json!({"subject_id": subject_id}), Some(&new_op())).unwrap();
    let run = wait_run(host, &started["run_id"]);
    assert_eq!(run["state"], "done", "{run}");
    run["report"].clone()
}

/// The book's items by an independent read of `sb_book_item`: `in_book` and not hidden there.
pub fn book(port: &dyn StorePort, subject_id: &str) -> Vec<String> {
    let rows = port.read("SELECT VALUE item_id FROM sb_book_item WHERE subject_id = $s AND in_book = true AND hidden_in_book = false;",
        json!({"s": subject_id})).unwrap();
    let mut ids: Vec<String> = serde_json::from_value(rows[0].clone()).unwrap();
    ids.sort();
    ids
}

/// Every `sb_book_item` row of a subject (in or out of the book).
pub fn book_rows(port: &dyn StorePort, subject_id: &str) -> Vec<Value> {
    let rows = port.read("SELECT * FROM sb_book_item WHERE subject_id = $s ORDER BY item_id;", json!({"s": subject_id})).unwrap();
    rows[0].as_array().cloned().unwrap_or_default()
}

pub fn last_seq(host: &Host) -> u64 {
    host.journal().and_then(|j| j.last()).map_or(0, |a| a.seq)
}

/// The kinds of the journal lines after `seq`.
pub fn kinds_after(host: &Host, seq: u64) -> Vec<String> {
    host.journal().unwrap().lines_after(seq, u64::MAX).unwrap().iter().map(|l| l.kind.as_str().to_owned()).collect()
}

/// SHA-256 per table of the canonical JSON of every row sorted by record id (A15).
pub fn row_hashes(port: &dyn StorePort) -> BTreeMap<String, String> {
    use sha2::{Digest, Sha256};
    fn sorted(value: &Value) -> Value {
        match value {
            Value::Object(map) => Value::Object(map.iter().map(|(k, v)| (k.clone(), sorted(v))).collect::<BTreeMap<_, _>>().into_iter().collect()),
            Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
            other => other.clone(),
        }
    }
    ARCHIVER_TABLES.iter().map(|table| {
        let result = port.read(&format!("SELECT * FROM {table};"), json!({})).unwrap();
        let mut rows: Vec<Value> = result[0].as_array().cloned().unwrap_or_default();
        rows.sort_by_key(|r| r["id"].to_string());
        let text: String = rows.iter().map(|r| sorted(r).to_string()).collect::<Vec<_>>().join("\n");
        ((*table).to_owned(), format!("{}:{}", rows.len(), hex::encode(Sha256::digest(text.as_bytes()))))
    }).collect()
}
