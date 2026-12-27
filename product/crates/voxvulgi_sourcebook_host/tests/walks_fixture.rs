//! WP-0363 MT-04 engine-shaped refresh evidence for the host store tests (decision fixtures): each
//! check of a fixture subscription is published with the engine's own statement text
//! (`surreal_trial_provider_index.surql`, read with include_str!) and test bindings shaped as
//! `finish_provider_index` builds them (a running refresh job row and its worker ticket, the
//! enrollment row, `$now`, `$children`, `$cursor`, `$indexed_count`); the index receipt is the
//! engine's own `SubscriptionIndexReceipt` written to `<profile>/derived/jobs/<job id>/` with the
//! job row's attempt and start; a failed check writes the field list of the engine's two failure
//! writers (finish_provider_refresh_failure, and FINISH_FAILURE of the installed YouTube refresh);
//! removals from downloads go through the engine's own `desktop_playlist_exclude_selected`; the two
//! other operator deletions use the engine's stored words. Every day and time is an offset from one
//! `today` (the Seoul day the seed is made). These are test-only writes into an in-memory server the
//! test started; the download jobs and tickets a publication creates stay there (no worker runs).
#![allow(dead_code)]

use serde_json::{json, Value};
use voxvulgi_engine::jobs::SubscriptionIndexReceipt;
use voxvulgi_kernel::when::{add_days, day_of, epoch_ms_of};
use voxvulgi_sourcebook_host::StorePort;

// The harness and the archiver seeds are this module's own (so this file also builds as its own
// test target); test files use them through `walks_fixture::{store_harness, archiver_fixture}`.
#[path = "archiver_fixture.rs"]
pub mod archiver_fixture;
#[path = "store_harness.rs"]
pub mod store_harness;

use archiver_fixture::{subscription, Sub};
use store_harness::Rig;

pub const PUBLICATION: &str = include_str!("../../../engine/src/surreal_trial_provider_index.surql");
pub const SEOUL: i32 = 540;

/// The seed's one `today` and the days and times taken from it.
#[derive(Clone, Copy, Debug)]
pub struct Seed {
    pub today: u32,
}

impl Seed {
    /// The Seoul day the seed is made.
    pub fn now() -> Seed {
        Seed { today: day_of(voxvulgi_kernel::now_ms(), SEOUL) }
    }

    pub fn day(&self, offset: i32) -> u32 {
        add_days(self.today, offset)
    }

    /// Noon (Seoul) of the day `offset` days from today, plus `minutes`.
    pub fn at(&self, offset: i32, minutes: u32) -> i64 {
        epoch_ms_of(self.day(offset), 12 * 60 + minutes, SEOUL)
    }
}

fn commit(port: &dyn StorePort, sql: &str, params: Value) -> Vec<Value> {
    port.commit(sql, params).unwrap_or_else(|e| panic!("fixture write failed: {e:?}\n{sql}"))
}

fn digits(key: &str, n: usize) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(key.as_bytes()).iter().map(|b| char::from(b'0' + b % 10)).take(n).collect()
}

fn letters(key: &str, n: usize) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(key.as_bytes()))[..n].to_owned()
}

/// A public item address of `service` named by `key` (stories for keys starting with `story`).
pub fn item_url(service: &str, key: &str) -> String {
    match service {
        "youtube" => format!("https://www.youtube.com/watch?v={}", letters(key, 11)),
        "instagram" if key.starts_with("story") => format!("https://www.instagram.com/stories/fixture/{}/", digits(key, 18)),
        "instagram" => format!("https://www.instagram.com/p/{}/", letters(key, 11)),
        "tiktok" => format!("https://www.tiktok.com/@fixture/video/{}", digits(key, 19)),
        other => panic!("no item address for {other}"),
    }
}

/// `(media_id, canonical url)` by the engine's own canonical_media_source.
pub fn media(url: &str) -> (String, String) {
    let source = voxvulgi_engine::library::canonical_media_source(url).unwrap_or_else(|| panic!("no media identity for {url}"));
    (source.media_id, source.canonical_url)
}

/// One listed item of a check: its address, its upload date (None, 0 or below: undated) and
/// whether it is downloaded (a library item `lib` linked from its source identity before the check).
#[derive(Clone, Debug)]
pub struct Item {
    pub url: String,
    pub date: Option<i64>,
    pub lib: Option<String>,
}

impl Item {
    pub fn new(service: &str, key: &str, date: Option<i64>, downloaded: bool) -> Item {
        Item { url: item_url(service, key), date, lib: downloaded.then(|| uuid::Uuid::new_v4().to_string()) }
    }

    pub fn media_id(&self) -> String {
        media(&self.url).0
    }
}

/// `n` items `<prefix>-<i>` of `service`, dated `date(i)`, downloaded unless `i` is in `missing`.
pub fn items(service: &str, prefix: &str, n: usize, date: impl Fn(usize) -> Option<i64>, missing: &[usize]) -> Vec<Item> {
    (0..n).map(|i| Item::new(service, &format!("{prefix}-{i}"), date(i), !missing.contains(&i))).collect()
}

/// A subscription row of `service` as the engine's readers answer it, before any check (no success,
/// error or check time); Instagram reads posts and reels unless switched off.
pub fn new_sub(rig: &Rig, service: &'static str, url: &str, title: &str, created_ms: i64) -> Sub {
    let mut sub = Sub::new(service, url, title);
    if service == "instagram" || service == "tiktok" {
        sub.profile_id = Some(format!("{service}-{}", letters(url, 8)));
    }
    subscription(rig.port(), &sub);
    commit(rig.port(), "UPDATE type::record($t, <uuid>$id) SET last_checked_at_ms = NULL, last_success_at_ms = NULL, last_error_at_ms = NULL,
        last_attempt_at_ms = NULL, created_at_ms = $at, updated_at_ms = $at RETURN NONE;",
        json!({"t": format!("{service}_subscription"), "id": sub.id, "at": created_ms}));
    sub
}

/// Switches an Instagram subscription's kinds (decision qualifying-test step 2).
pub fn kinds(rig: &Rig, sub: &Sub, posts: bool, reels: bool) {
    commit(rig.port(), "UPDATE type::record('instagram_subscription', <uuid>$id) SET include_posts = $p, include_reels = $r RETURN NONE;",
        json!({"id": sub.id, "p": i64::from(posts), "r": i64::from(reels)}));
}

/// Sets the row's updated_at_ms (F_ig_changed: a row changed after its last good check).
pub fn row_time(rig: &Rig, sub: &Sub, at: i64) {
    commit(rig.port(), "UPDATE type::record($t, <uuid>$id) SET updated_at_ms = $at RETURN NONE;",
        json!({"t": format!("{}_subscription", sub.service), "id": sub.id, "at": at}));
}

/// How the receipt of a check is left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Receipt {
    /// Phase complete, source complete, no limit.
    Complete,
    /// The receipt names a requested limit.
    Requested(usize),
    /// The receipt names an effective limit only.
    Effective(usize),
    /// A canary-only check (no number).
    Canary,
    /// No receipt file (the job row stays).
    Missing,
    /// No receipt file and no job row (in-memory server only).
    NoJob,
}

fn refresh_type(service: &str) -> String {
    format!("{service}_subscription_refresh_v1")
}

/// Library rows and source identities of the downloaded items not yet known (before a check, as an
/// earlier download leaves them).
fn downloaded_before(rig: &Rig, service: &str, items: &[Item]) {
    for item in items.iter().filter(|i| i.lib.is_some()) {
        let (media_id, canonical) = media(&item.url);
        let lib = item.lib.clone().unwrap();
        commit(rig.port(), "IF record::exists(type::record('media_source_identity', $ikey)) = false {
            CREATE type::record('library_item', <uuid>$lib) CONTENT {vv_id: <uuid>$lib, created_at_ms: 1, file_status: 'available', source_type: 'url',
                source_uri: $url, title: $title, media_path: $path, duration_ms: NULL, width: NULL, height: NULL, container: NULL,
                video_codec: NULL, audio_codec: NULL, thumbnail_path: NULL} RETURN NONE;
            CREATE type::record('media_source_identity', $ikey) CONTENT {service: $service, media_id: $media_id, canonical_url: $url,
                library_item_id: <uuid>$lib, repair_state: 'ready', created_at_ms: 1, updated_at_ms: 1} RETURN NONE;
        };", json!({"ikey": format!("{service}__{media_id}"), "lib": lib, "url": canonical, "title": format!("title {media_id}"),
            "path": format!("D_media/{lib}.mkv"), "service": service, "media_id": media_id}));
    }
}

/// One good check of `sub` published at `now` with the engine's own statement text; answers the
/// refresh job id. The receipt is written as `receipt` says.
pub fn publish(rig: &Rig, sub: &Sub, now: i64, items: &[Item], receipt: Receipt) -> String {
    let service = sub.service;
    downloaded_before(rig, service, items);
    let (job, nonce, start) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().simple().to_string(), now - 60_000);
    let params = json!({"url": sub.url, "subscription_id": sub.id, "title": sub.title, "auth_required": false}).to_string();
    commit(rig.port(), "
        UPSERT type::record('job', $id) CONTENT {vv_id: $id, type: $type, track: $track, lane: 'recurring', status: 'running', progress: 0.0,
            attempt_no: 1, trial_claim_nonce: $nonce, created_at_ms: $start, started_at_ms: $start, params_json: $params,
            logs_path: string::concat('logs/jobs/', <string>$id, '.jsonl')} RETURN NONE;
        UPSERT type::record('trial_worker_ticket', $id) SET job_id = $id, attempt_no = 1, enrolled_at_ms = $start, dispatch_queue = 'standard' RETURN NONE;
        UPSERT type::record('trial_provider_subscription', $enrollment) SET source_id = $sid, provider = $service, source_url = $url, job_id = $id RETURN NONE;",
        json!({"id": job, "type": refresh_type(service), "track": format!("{service}_recurring"), "nonce": nonce, "start": start, "params": params,
            "enrollment": format!("{service}__{}", sub.id), "sid": sub.id, "service": service, "url": sub.url}));
    // WP-0372: child and source addresses guarded as finish_provider_index sends them (url plus url_raw).
    let mut children = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for item in items {
        let (media_id, canonical) = media(&item.url);
        if !seen.insert(media_id.clone()) {
            continue;
        }
        let (id, target) = (uuid::Uuid::new_v4().to_string(), format!("download_direct_url:{service}:{media_id}"));
        let title = format!("title {media_id}");
        children.push(json!({
            "id": id, "url": format!("~{canonical}"), "url_raw": canonical, "title": format!("~{title}"), "date": item.date, "media_id": format!("~{media_id}"),
            "target": format!("~{target}"), "held": item.date.is_none_or(|d| d <= 0), "copied_recurring": null, "copied_destination_sha256": null,
            "job": {"vv_id": id, "type": "download_direct_url", "track": format!("{service}_recurring"), "lane": "recurring", "status": "queued",
                "progress": 0.0, "attempt_no": 1, "created_at_ms": now, "batch_id": job, "trial_source_ordinal": children.len() + 1,
                "target_title": title, "target_key": target, "logs_path": format!("logs/jobs/{id}.jsonl"), "media_retry_count": 0,
                "params_json": json!({"url": canonical, "canonical_source_url": canonical, "subscription_id": sub.id}).to_string()},
        }));
    }
    let held = children.iter().filter(|c| c["held"] == true).count();
    let cursor = json!({"schema_version": 1, "last_enumerated": children.len(), "refreshed_at_ms": now}).to_string();
    let binding = json!({
        "id": job, "attempt": 1, "nonce": nonce, "now": now, "source_id": sub.id, "source_table": format!("{service}_subscription"),
        "source_url": format!("~{}", sub.url), "source_title": format!("~{}", sub.title), "source_kind": "subscription",
        "enrollment_id": format!("{service}__{}", sub.id), "provider": service, "cursor": cursor, "legacy_refresh": null,
        "policy_outcome": null, "indexed_count": children.len(), "held_count": held, "children": children, "publish_complete": true,
    });
    // The text opens and commits its own transaction, as the engine sends it (SurrealTrial::query).
    rig.port().read(PUBLICATION, binding).unwrap_or_else(|e| panic!("the publication failed: {e:?}"));
    let status: Vec<Value> = rig.sql("SELECT VALUE status FROM ONLY type::record('job', $id);", json!({"id": job}));
    assert_eq!(status, [json!("succeeded")], "the publication accepted the check");
    match receipt {
        Receipt::Missing => {}
        Receipt::NoJob => {
            rig.write("DELETE type::record('job', $id);", json!({"id": job}));
        }
        _ => write_receipt(rig, sub, &job, start, now, items.len(), held, receipt, "complete"),
    }
    job
}

/// The engine's receipt struct, serialised where the engine keeps it.
#[allow(clippy::too_many_arguments)]
pub fn write_receipt(rig: &Rig, sub: &Sub, job: &str, start: i64, now: i64, discovered: usize, held: usize, receipt: Receipt, phase: &str) {
    let (requested_limit, effective_limit, canary_only) = match receipt {
        Receipt::Requested(n) => (Some(n), None, false),
        Receipt::Effective(n) => (None, Some(n), false),
        Receipt::Canary => (None, None, true),
        _ => (None, None, false),
    };
    let receipt = SubscriptionIndexReceipt {
        job_id: job.to_owned(), subscription_id: sub.id.clone(), source_title: Some(sub.title.clone()), attempt_no: 1, started_at_ms: Some(start),
        phase: phase.to_owned(), source_complete: phase == "complete", ordering_complete: held == 0, partial_reason: None, requested_limit,
        effective_limit, canary_only, followup_job_id: None, discovered, eligible: 0, resolved_dates: discovered - held, queued: 0, held,
        held_items: Vec::new(), last_error: (phase == "failed").then(|| "fixture failure".to_owned()), updated_at_ms: now + 1_000,
    };
    let folder = rig.paths.job_artifacts_dir(job);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("subscription_index.json"), serde_json::to_vec(&receipt).unwrap()).unwrap();
}

/// Which engine writer records a failed check (decision fixtures: one failed source per writer).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Writer {
    /// finish_provider_refresh_failure (surreal_trial_providers.rs 992-1018), any provider.
    Provider,
    /// FINISH_FAILURE of surreal_desktop_legacy_refresh.rs (156-192): YouTube on an installed profile.
    LegacyYoutube,
}

/// A failed check at `now`: a failed refresh job with its failed receipt, and the subscription row's
/// fields exactly as the writer sets them (the success time is left alone).
pub fn fail(rig: &Rig, sub: &Sub, now: i64, writer: Writer) -> String {
    assert!(writer == Writer::Provider || sub.service == "youtube", "the legacy writer is YouTube's");
    let (job, start) = (uuid::Uuid::new_v4().to_string(), now - 60_000);
    let params = json!({"url": sub.url, "subscription_id": sub.id, "title": sub.title}).to_string();
    let error = "fixture: the provider answered an error";
    commit(rig.port(), "
        UPSERT type::record('job', $id) CONTENT {vv_id: $id, type: $type, status: 'failed', progress: 0.0, attempt_no: 1, trial_claim_nonce: NULL,
            created_at_ms: $start, started_at_ms: $start, finished_at_ms: $now, error: $error, trial_failure_class: 'network', params_json: $params} RETURN NONE;
        UPDATE type::record($table, <uuid>$sid) SET last_attempt_at_ms = $now, last_error = $error, last_error_message = $error, last_error_at_ms = $now,
            last_failure_class = 'network', retry_kind = 'soon', attention_reason = NONE, hold_reason = NULL,
            consecutive_failures = (consecutive_failures ?? 0) + 1, next_allowed_refresh_at_ms = $next, updated_at_ms = $now RETURN NONE;",
        json!({"id": job, "type": refresh_type(sub.service), "start": start, "now": now, "error": error, "params": params,
            "table": format!("{}_subscription", sub.service), "sid": sub.id, "next": now + 3_600_000}));
    if writer == Writer::Provider {
        write_receipt(rig, sub, &job, start, now, 0, 0, Receipt::Complete, "failed");
    }
    job
}

/// An image subscription's check (the image discovery's own time; image sources never qualify).
pub fn image_checked(rig: &Rig, sub: &Sub, now: i64) {
    commit(rig.port(), "UPDATE type::record('image_subscription', <uuid>$id) SET last_attempt_at_ms = $now, last_success_at_ms = $now,
        last_error_at_ms = NULL, updated_at_ms = $now RETURN NONE;", json!({"id": sub.id, "now": now}));
}

/// The three recorded operator deletions (decision qualifying-test).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deletion {
    /// An active removal from downloads, through the engine's own desktop_playlist_exclude_selected.
    Removal,
    /// The provider item's state `operator_deleted`.
    ItemState,
    /// The library item's file_status `operator_deleted`.
    LibraryStatus,
}

pub fn delete_by_operator(rig: &Rig, sub: &Sub, item: &Item, how: Deletion) {
    let media_id = item.media_id();
    match how {
        Deletion::Removal => {
            let receipt = rig.store.desktop_playlist_exclude_selected(sub.service, &sub.id, &[media_id.clone()])
                .unwrap_or_else(|e| panic!("exclude {media_id}: {e}"));
            let receipt = serde_json::to_value(receipt).unwrap();
            assert_eq!(receipt["results"][0]["outcome"], "removed", "the engine recorded the removal: {receipt}");
        }
        Deletion::ItemState => {
            let changed = commit(rig.port(), "UPDATE provider_subscription_item SET state = 'operator_deleted' WHERE service = $service AND subscription_id = <uuid>$sid AND media_id = $m RETURN AFTER;",
                json!({"service": sub.service, "sid": sub.id, "m": media_id}));
            assert_eq!(changed[0].as_array().map(Vec::len), Some(1), "one provider item of {media_id}");
        }
        Deletion::LibraryStatus => {
            let lib = item.lib.clone().expect("a downloaded item");
            commit(rig.port(), "UPDATE type::record('library_item', <uuid>$lib) SET file_status = 'operator_deleted' RETURN NONE;", json!({"lib": lib}));
        }
    }
}

/// F_migrated: a uuid-typed subscription with a success time whose membership rows carry no
/// created_at_ms and no updated_at_ms, and no provider item (rows as a migration could leave them).
pub fn migrated(rig: &Rig, sub: &Sub, success: i64, items: &[Item]) {
    downloaded_before(rig, sub.service, items);
    for item in items {
        let (media_id, canonical) = media(&item.url);
        commit(rig.port(), "CREATE type::record('media_source_membership', string::concat($service, '__', $m, '__', <string>$sid)) CONTENT {
            service: $service, media_id: $m, source_subscription_id: <uuid>$sid, source_kind: 'subscription', source_url_snapshot: $url,
            evidence_kind: 'migration'} RETURN NONE;", json!({"service": sub.service, "m": media_id, "sid": sub.id, "url": canonical}));
    }
    let field = if sub.service == "youtube" { "last_checked_at_ms" } else { "last_success_at_ms" };
    commit(rig.port(), &format!("UPDATE type::record($t, <uuid>$id) SET {field} = $at, updated_at_ms = $at RETURN NONE;"),
        json!({"t": format!("{}_subscription", sub.service), "id": sub.id, "at": success}));
}

/// The five archiver tables of A14's field-by-field comparison: one subscription's rows.
pub fn evidence_rows(rig: &Rig, sub: &Sub) -> Value {
    let rows = rig.sql("
        SELECT * OMIT id FROM ONLY type::record($t, <uuid>$sid);
        SELECT * OMIT id FROM media_source_membership WHERE source_subscription_id = <uuid>$sid ORDER BY media_id;
        SELECT * OMIT id FROM media_source_identity WHERE media_id IN (SELECT VALUE media_id FROM media_source_membership WHERE source_subscription_id = <uuid>$sid) ORDER BY media_id;
        SELECT * OMIT id FROM provider_subscription_item WHERE subscription_id = <uuid>$sid ORDER BY media_id;
        SELECT * OMIT id FROM media_provider_metadata WHERE media_id IN (SELECT VALUE media_id FROM media_source_membership WHERE source_subscription_id = <uuid>$sid) ORDER BY media_id;",
        json!({"t": format!("{}_subscription", sub.service), "sid": sub.id}));
    json!({"subscription": rows[0], "membership": rows[1], "identity": rows[2], "provider_item": rows[3], "metadata": rows[4]})
}
