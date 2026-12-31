//! WP-0354 K1 to K7: retry, wait, stop and removal rules, proven against a real store.
//!
//! Server-backed and `#[ignore]`d like the other store tests:
//!
//! `cargo test --lib surreal_retry_rules_store_tests -- --ignored --nocapture --test-threads=4`
//!
//! Nothing outside the temporary directory is written and no network name is contacted.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::{json, Value};
use uuid::Uuid;

use crate::paths::AppPaths;
use crate::provider_retry_rules::RetryKind;
use crate::surreal_lost_behaviour_store_tests::{pinned_server, with_native_store};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_providers::Provider;
use crate::surreal_trial_work_store::{now_ms, ProviderOutcome, TrialWork};

#[path = "surreal_migrated_retry_store_tests.rs"]
mod migrated;
#[path = "surreal_delete_store_tests.rs"]
mod delete;
#[path = "surreal_youtube_overview_tests.rs"]
mod overview;
#[path = "surreal_retry_review_store_tests.rs"]
mod review;
#[path = "surreal_store_text_store_tests.rs"]
mod store_text;

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;

/// Runs the scenario on a new store: the pinned server in memory, which answers within seconds,
/// or with `VOXVULGI_STORE_TESTS_NATIVE` set the installed-layout profile on disk.
pub(crate) fn with_store(scenario: impl FnOnce(&SurrealTrial, &AppPaths, &Path)) {
    if std::env::var_os("VOXVULGI_STORE_TESTS_NATIVE").is_some() {
        return with_native_store(scenario);
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let profile = root.join("profile");
    std::fs::create_dir_all(profile.join("config")).unwrap();
    let paths = AppPaths::installed(profile, root.join("local").join("runtime"), "0.0.0").unwrap();
    let (_server, store) = own_server(&root, "memory");
    let seed = crate::surreal_desktop_bootstrap::NativeProfileSeed::for_paths(&paths).unwrap();
    crate::surreal_desktop_bootstrap::apply(&store, &seed).unwrap();
    scenario(&store, &paths, &root);
}

/// A server of this test only; it ends with it.
struct Server(std::process::Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn own_server(root: &Path, engine: &str) -> (Server, SurrealTrial) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let server = Server(std::process::Command::new(pinned_server())
        .args(["start", "--user", "root", "--pass", "root", "--bind", &format!("127.0.0.1:{port}"), engine])
        .current_dir(root).creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS)
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .spawn().unwrap());
    let agent: ureq::Agent = ureq::Agent::config_builder().proxy(None)
        .timeout_global(Some(std::time::Duration::from_secs(10))).build().into();
    let call = |path: &str, token: Option<&str>, kind: &str, body: String| {
        let mut request = agent.post(format!("http://127.0.0.1:{port}{path}"))
            .header("Accept", "application/json").header("Content-Type", kind);
        if let Some(token) = token { request = request.header("Authorization", format!("Bearer {token}")); }
        request.send(body.as_bytes()).ok().and_then(|mut response| response.body_mut().read_to_string().ok())
            .and_then(|body| serde_json::from_str::<Value>(&body).ok())
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    let token = loop {
        let answer = call("/signin", None, "application/json", json!({"user":"root","pass":"root"}).to_string());
        if let Some(token) = answer.and_then(|answer| answer["token"].as_str().map(str::to_owned)) { break token; }
        assert!(std::time::Instant::now() < deadline, "the server did not answer");
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    call("/sql", Some(&token), "text/plain",
        "DEFINE NAMESPACE IF NOT EXISTS voxvulgi_trial; USE NS voxvulgi_trial; DEFINE DATABASE IF NOT EXISTS copy;".into()).unwrap();
    let store = SurrealTrial::connect_for_store_test(port, token, Uuid::new_v4().simple().to_string()).unwrap();
    (server, store)
}

pub(crate) fn prepare_store(store: &SurrealTrial) {
    prepare(store);
}

/// The next queued download of one track, as the workers claim it.
pub(crate) fn claim_next_single(store: &SurrealTrial, paths: &AppPaths, track: &str) -> Option<TrialWork> {
    claim(store, paths, &[track])
}

fn prepare(store: &SurrealTrial) {
    store.prepare_trial_worker_queue().unwrap();
    store.prepare_trial_providers().unwrap();
    store.prepare_auto_retry().unwrap();
    // The first preparation of a profile pauses its queue; later ones, like a restart, keep it.
    store.prepare_desktop_worker_queue().unwrap();
    store.query(
        "DEFINE TABLE IF NOT EXISTS media_source_alias SCHEMALESS;
         DEFINE TABLE IF NOT EXISTS image_member_retry SCHEMALESS;
         DEFINE TABLE IF NOT EXISTS image_subscription SCHEMALESS;", json!({})).unwrap();
    meta(store, "surreal_desktop_dispatch_allowed", "1");
    meta(store, "jobs_queue_paused", "0");
}

fn meta(store: &SurrealTrial, key: &str, value: &str) {
    store.query("UPSERT type::record('meta',$key) SET key=$key, value=$value RETURN NONE;",
        json!({"key":key,"value":value})).unwrap();
}

fn one(store: &SurrealTrial, sql: &str, params: Value) -> Value {
    store.query(sql, params).unwrap().pop().unwrap()
}

/// A queued single YouTube download with its ticket and source identity.
fn queue_youtube_single(store: &SurrealTrial, number: usize) -> String {
    let url = format!("https://www.youtube.com/watch?v=k1video{number:04}");
    let receipt = store.enqueue_desktop_video_urls(vec![url]).unwrap();
    receipt["jobs"][0]["id"].as_str().unwrap().to_owned()
}

fn claim(store: &SurrealTrial, paths: &AppPaths, tracks: &[&str]) -> Option<TrialWork> {
    store.claim_trial_work(&["download_direct_url"], tracks, Some(paths)).unwrap()
}

fn cooldown(store: &SurrealTrial, epoch: &str, due: i64) {
    store.query(
        "UPSERT type::record('downloader_policy_state',$epoch) SET provider='youtube', operation=$operation,
            auth_fingerprint='anonymous', runtime_epoch=$epoch, mode='cooldown', entered_at_ms=$now,
            last_evidence_at_ms=$now, next_eligible_probe_at_ms=$due, version=4,
            cooldown_failed_probe_count=0 RETURN NONE;",
        json!({"epoch":epoch,"operation":crate::youtube_protection::POLICY_STATE_OPERATION,"now":now_ms(),"due":due}),
    ).unwrap();
}

fn move_cooldowns(store: &SurrealTrial, due: i64) {
    store.query("UPDATE downloader_policy_state SET next_eligible_probe_at_ms=$due WHERE mode='cooldown' RETURN NONE;",
        json!({"due":due})).unwrap();
}

fn latest_wait(store: &SurrealTrial) -> i64 {
    one(store, "RETURN math::max(SELECT VALUE next_eligible_probe_at_ms FROM downloader_policy_state WHERE mode='cooldown');",
        json!({})).as_i64().unwrap()
}

fn modes(store: &SurrealTrial) -> BTreeSet<String> {
    one(store, "SELECT VALUE mode FROM downloader_policy_state;", json!({})).as_array().unwrap()
        .iter().map(|mode| mode.as_str().unwrap().to_owned()).collect()
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k1_a_youtube_wait_survives_a_new_runtime_epoch_and_ends_with_one_canary() {
    with_store(|store, paths, _| {
        prepare(store);
        for number in 1..=3 { queue_youtube_single(store, number); }
        // The waits were entered under runtime epochs this process does not have.
        assert_ne!(crate::youtube_protection::runtime_epoch_for_paths(paths), "yt-dlp:older");
        cooldown(store, "yt-dlp:older", now_ms() + HOUR);
        cooldown(store, "yt-dlp:oldest", now_ms() - HOUR);
        assert!(claim(store, paths, &["youtube_single"]).is_none(), "the wait of the older epoch still runs");
        let gate = store.desktop_jobs_track_runtime(paths, true, true).unwrap().youtube_gate;
        assert_eq!((gate.mode.as_deref(), gate.hold_reason.as_deref()), (Some("cooldown"), Some("adaptive_youtube_cooldown")));
        assert!(gate.next_eligible_at_ms.unwrap() > now_ms());
        assert!(store.copied_youtube_policy_holds(now_ms()).unwrap().contains("anonymous"));
        let status = store.desktop_youtube_protection_status(paths, None).unwrap();
        assert_eq!(serde_json::to_value(&status).unwrap()["state"]["mode"], "cooldown");

        // Due: one canary, and no second claim while it runs.
        move_cooldowns(store, now_ms() - 1);
        let canary = claim(store, paths, &["youtube_single"]).expect("one canary");
        assert!(claim(store, paths, &["youtube_single"]).is_none(), "one canary at a time");
        // An unrelated failure releases it without doubling the wait.
        let before = now_ms();
        store.finish_trial_failure(&canary, "connection reset by peer", false).unwrap();
        let due = latest_wait(store);
        assert!((before + 4 * MINUTE..=now_ms() + 5 * MINUTE).contains(&due), "released for five minutes, not doubled");
        assert!(claim(store, paths, &["youtube_single"]).is_none());

        // A refused canary doubles.
        move_cooldowns(store, now_ms() - 1);
        let canary = claim(store, paths, &["youtube_single"]).expect("the next canary");
        let before = now_ms();
        store.finish_trial_failure(&canary, "HTTP Error 429: Too Many Requests", false).unwrap();
        assert!((before + 2 * HOUR..=now_ms() + 2 * HOUR).contains(&latest_wait(store)), "one hour doubled once");

        // A successful canary ends the wait of every epoch.
        move_cooldowns(store, now_ms() - 1);
        let canary = claim(store, paths, &["youtube_single"]).expect("the last canary");
        let outcome = store.provider_policy_outcome(&canary, ProviderOutcome::Success).unwrap().unwrap();
        store.query("RETURN fn::vv_provider_policy_finish($outcome,$id,1,$nonce,$now);",
            json!({"outcome":outcome,"id":canary.id,"nonce":canary.claim_nonce,"now":now_ms()})).unwrap();
        assert_eq!(modes(store), BTreeSet::from(["normal".to_owned()]));
        assert!(store.copied_youtube_policy_holds(now_ms()).unwrap().is_empty());

        // "Return to baseline" ends the wait of every epoch too.
        cooldown(store, "yt-dlp:older", now_ms() + HOUR);
        cooldown(store, "yt-dlp:oldest", now_ms() + HOUR);
        store.desktop_youtube_protection_return_to_baseline(paths, None).unwrap();
        assert_eq!(modes(store), BTreeSet::from(["normal".to_owned()]));
        assert_eq!(store.desktop_jobs_track_runtime(paths, true, true).unwrap().youtube_gate.mode.as_deref(), Some("normal"));
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k1_youtube_work_waits_for_the_startup_checks_and_the_last_start_is_remembered() {
    use crate::provider_start_gate::{expect_startup_checks, HelperVerification, ToolUpdateCheck};
    with_store(|store, paths, _| {
        prepare(store);
        queue_youtube_single(store, 1);
        expect_startup_checks(paths);
        assert!(claim(store, paths, &["youtube_single"]).is_none());
        let gate = store.desktop_jobs_track_runtime(paths, true, true).unwrap().youtube_gate;
        assert_eq!(gate.state, "held");
        drop(ToolUpdateCheck::begin(paths));
        assert!(claim(store, paths, &["youtube_single"]).is_none(), "the helper verification still runs");
        drop(HelperVerification::begin(paths));
        assert!(claim(store, paths, &["youtube_single"]).is_some());

        assert!(store.saved_youtube_start_remaining().unwrap().is_zero());
        store.save_youtube_start(40).unwrap();
        let remaining = store.saved_youtube_start_remaining().unwrap();
        assert!((38..=40).contains(&remaining.as_secs()), "{remaining:?}");
        meta(store, "youtube_last_download_start", &format!("{}:40", now_ms() + HOUR));
        assert!(store.saved_youtube_start_remaining().unwrap().is_zero(), "a start in the future is ignored");

        // A refresh dispatched by an earlier run still paces the first refresh of this one.
        let auth = crate::jobs::surreal_youtube_saved_auth(paths).unwrap();
        meta(store, "youtube_last_refresh_start", &format!("{}:{}", now_ms(), Uuid::new_v4()));
        SurrealTrial::forget_refresh_pacing_for_restart_test(paths);
        assert!(store.copied_refresh_paced(paths, now_ms()).unwrap());
        assert!(store.copied_refresh_candidate(paths, now_ms(), &auth, true).unwrap().is_none());
        assert!(!store.copied_refresh_paced(paths, now_ms() + 24 * HOUR).unwrap());
    });
}

fn forget_start(store: &SurrealTrial, provider: &str) {
    meta(store, &format!("provider_last_start_{provider}"), &(now_ms() - HOUR).to_string());
}

fn provider_url(provider: Provider, handle: &str) -> String {
    match provider {
        Provider::Youtube => format!("https://www.youtube.com/@{handle}/videos"),
        Provider::Instagram => format!("https://www.instagram.com/{handle}/"),
        Provider::Tiktok => format!("https://www.tiktok.com/@{handle}"),
    }
}

/// A source the operator follows, saved as the window saves it and due now; its id.
fn subscription(store: &SurrealTrial, paths: &AppPaths, provider: Provider, handle: &str) -> String {
    save_subscription(store, paths, provider, None, handle, true)
}

fn save_subscription(
    store: &SurrealTrial, paths: &AppPaths, provider: Provider, id: Option<&str>, handle: &str, active: bool,
) -> String {
    let request = json!({
        "id":id, "title":handle, "source_url":provider_url(provider, handle), "active":active,
        "use_browser_cookies":false, "group_ids":[], "refresh_interval_minutes":60,
    });
    match provider {
        Provider::Youtube => store.desktop_save_youtube_subscription(
            paths, serde_json::from_value(request).unwrap(), false).unwrap().subscription.id,
        Provider::Instagram => store.desktop_save_instagram_subscription(
            paths, serde_json::from_value(request).unwrap(), false).unwrap().id,
        Provider::Tiktok => store.desktop_save_tiktok_subscription(
            serde_json::from_value(request).unwrap(), false).unwrap().id,
    }
}

fn source(store: &SurrealTrial, provider: Provider, id: &str) -> Value {
    one(store, "SELECT * FROM ONLY type::record($table,$id);", json!({"table":provider.table(),"id":id}))
}

fn claim_any(store: &SurrealTrial, paths: &AppPaths, provider: Provider, recurring: bool) -> Option<TrialWork> {
    let track = format!("{}_{}", provider.name(), if recurring { "recurring" } else { "single" });
    store.claim_trial_work(
        &["download_direct_url", provider.refresh_kind(), "instagram_single_discovery_v1"], &[&track], Some(paths),
    ).unwrap()
}

fn queue_tiktok(store: &SurrealTrial, number: usize) -> String {
    let url = format!("https://www.tiktok.com/@someone/video/{}", 7_400_000_000_000_000_000_u64 + number as u64);
    let receipt = store.enqueue_desktop_provider_urls(vec![url], "tiktok", false).unwrap();
    receipt["jobs"][0]["id"].as_str().unwrap().to_owned()
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k2_a_refusal_waits_for_the_whole_provider_and_ends_with_one_canary() {
    with_store(|store, paths, _| {
        prepare(store);
        for number in 1..=4 { queue_tiktok(store, number); }
        // Starts are spaced.
        let first = claim_any(store, paths, Provider::Tiktok, false).expect("first download");
        assert!(claim_any(store, paths, Provider::Tiktok, false).is_none(), "the next start waits 30 to 60 seconds");
        store.prepare_trial_worker_queue().unwrap();
        assert!(claim_any(store, paths, Provider::Tiktok, false).is_none(), "also after a restart");
        forget_start(store, "tiktok");
        let second = claim_any(store, paths, Provider::Tiktok, false).expect("second download");

        // An ordinary failure is no refusal.
        store.finish_trial_failure(&second, "connection reset", false).unwrap();
        assert!(store.provider_waits(now_ms()).unwrap().is_empty());

        // A block holds every lane of the provider, and only that provider.
        let before = now_ms();
        store.finish_trial_failure(&first, "TikTok HTTP Error 429: Too Many Requests", false).unwrap();
        let (provider, due) = store.provider_waits(now_ms()).unwrap()[0];
        assert_eq!(provider, Provider::Tiktok);
        assert!((before + HOUR..=now_ms() + HOUR).contains(&due));
        forget_start(store, "tiktok");
        let id = subscription(store, paths, Provider::Tiktok, "someone");
        store.enqueue_provider_refresh_for_test(paths, Provider::Tiktok, &id);
        for recurring in [false, true] {
            assert!(claim_any(store, paths, Provider::Tiktok, recurring).is_none(), "recurring={recurring}");
        }
        let tracks = store.desktop_jobs_track_runtime(paths, true, true).unwrap().tracks;
        let track = |name: &str| tracks.iter().find(|row| json!(row.track) == name).unwrap().clone();
        assert_eq!((track("tiktok_single").hold_reason.as_deref(), track("tiktok_single").next_eligible_at_ms),
            (Some("provider_cooldown"), Some(due)));
        assert_eq!(track("instagram_single").hold_reason.as_deref(), None);
        assert!(store.enqueue_desktop_provider_urls(
            vec!["https://www.instagram.com/p/ABCDEFGHIJK/?vv_asset=1".into()], "instagram", false).is_ok());

        // Neither a restart, nor editing the subscription, nor Retry shortens the wait.
        store.prepare_trial_worker_queue().unwrap();
        save_subscription(store, paths, Provider::Tiktok, Some(&id), "someone", true);
        store.desktop_retry_job(paths, &first.id).unwrap();
        assert_eq!(store.provider_waits(now_ms()).unwrap(), [(Provider::Tiktok, due)]);
        assert!(claim_any(store, paths, Provider::Tiktok, false).is_none());

        // The wait has ended: the queued refresh is the canary, one at a time.
        move_cooldowns(store, now_ms() - 1);
        assert!(claim_any(store, paths, Provider::Tiktok, false).is_none(), "the refresh goes first");
        let canary = claim_any(store, paths, Provider::Tiktok, true).expect("the refresh is the canary");
        assert_eq!(canary.kind, Provider::Tiktok.refresh_kind());
        forget_start(store, "tiktok");
        for recurring in [false, true] {
            assert!(claim_any(store, paths, Provider::Tiktok, recurring).is_none(), "one canary per provider");
        }
        // A sign-in refusal of the canary doubles the sign-in wait.
        let before = now_ms();
        store.finish_provider_refresh_failure(paths, &canary, Provider::Tiktok, "Unable to download webpage: HTTP Error 401: Unauthorized").unwrap();
        let due = store.provider_waits(now_ms()).unwrap()[0].1;
        assert!((before + 12 * HOUR..=now_ms() + 12 * HOUR).contains(&due));
        let row = source(store, Provider::Tiktok, &id);
        assert!(row["hold_reason"].is_null(), "{row}");
        assert_eq!((row["last_failure_class"].as_str(), row["next_allowed_refresh_at_ms"].as_i64()), (Some("session"), Some(due)));
        assert!(row["attention_reason"].as_str().unwrap().contains("sign-in"));

        // Without a queued refresh a download is the canary; its success ends the wait.
        move_cooldowns(store, now_ms() - 1);
        let canary = claim_any(store, paths, Provider::Tiktok, false).expect("a download is the canary");
        let outcome = store.provider_policy_outcome(&canary, ProviderOutcome::Success).unwrap().unwrap();
        store.query("RETURN fn::vv_provider_policy_finish($outcome,$id,$attempt,$nonce,$now);",
            json!({"outcome":outcome,"id":canary.id,"attempt":canary.attempt,"nonce":canary.claim_nonce,"now":now_ms()})).unwrap();
        assert!(store.provider_waits(now_ms()).unwrap().is_empty());
        forget_start(store, "tiktok");
        assert!(claim_any(store, paths, Provider::Tiktok, false).is_some());
    });
}

fn set_source(store: &SurrealTrial, provider: Provider, id: &str, fields: Value) {
    store.query("UPDATE type::record($table,$id) MERGE $fields RETURN NONE;",
        json!({"table":provider.table(),"id":id,"fields":fields})).unwrap();
}

/// As if the pauses after the last starts had passed.
fn forget_pacing(store: &SurrealTrial, paths: &AppPaths, provider: Provider) {
    store.query("DELETE meta:youtube_last_refresh_start RETURN NONE;", json!({})).unwrap();
    SurrealTrial::forget_refresh_pacing_for_restart_test(paths);
    forget_start(store, provider.name());
}

fn fail_refresh(store: &SurrealTrial, paths: &AppPaths, provider: Provider, id: &str, error: &str) -> Value {
    let job = store.enqueue_provider_refresh_for_test(paths, provider, id);
    forget_pacing(store, paths, provider);
    let work = claim_any(store, paths, provider, true).unwrap_or_else(|| panic!("{id} could not be claimed"));
    assert_eq!(work.id, job);
    store.finish_provider_refresh_failure(paths, &work, provider, error).unwrap();
    source(store, provider, id)
}

fn pending_refreshes(store: &SurrealTrial, provider: Provider) -> usize {
    one(store, "SELECT VALUE vv_id FROM job WHERE type=$kind AND status='queued';", json!({"kind":provider.refresh_kind()}))
        .as_array().unwrap().len()
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k3_every_refresh_failure_gets_a_next_try_and_counts_consecutive_failures() {
    with_store(|store, paths, _| {
        prepare(store);
        for (provider, handle, error, kind, first_wait, second_wait) in [
            (Provider::Youtube, "network", "connection reset", "soon", 5 * MINUTE, 10 * MINUTE),
            (Provider::Youtube, "helper", "PO Token is required", "local", 5 * MINUTE, 10 * MINUTE),
            (Provider::Youtube, "signin", "login required to view this playlist", "sign_in", 6 * HOUR, 12 * HOUR),
            (Provider::Youtube, "private", "Private video", "unavailable", 6 * HOUR, 12 * HOUR),
            (Provider::Instagram, "index", "Source incomplete: reels: repeated cursor", "soon", 5 * MINUTE, 10 * MINUTE),
            (Provider::Instagram, "storage", "no space left on device", "local", 5 * MINUTE, 10 * MINUTE),
            (Provider::Tiktok, "gone", "profile not found", "unavailable", 6 * HOUR, 12 * HOUR),
            (Provider::Tiktok, "api", "invalid device_id", "soon", 5 * MINUTE, 10 * MINUTE),
        ] {
            let id = subscription(store, paths, provider, handle);
            for (failures, wait) in [(1, first_wait), (2, second_wait)] {
                let before = now_ms();
                let row = fail_refresh(store, paths, provider, &id, error);
                assert!(row["hold_reason"].is_null(), "{row}");
                assert_eq!((row["retry_kind"].as_str(), row["consecutive_failures"].as_i64()), (Some(kind), Some(failures)), "{handle}");
                let next = row["next_allowed_refresh_at_ms"].as_i64().unwrap();
                assert!((before + wait..=now_ms() + wait).contains(&next), "{handle} {failures}");
            }
            // The scheduler takes it at that time, not only once per interval; the operator may check earlier.
            set_source(store, provider, &id, json!({"next_allowed_refresh_at_ms":now_ms() - 1,"last_queued_at_ms":now_ms()}));
            meta(store, "antibot_instagram_last_enum_dispatch_ms", "0");
            store.queue_due_provider_refresh(provider, Some(paths)).unwrap();
            assert_eq!(pending_refreshes(store, provider), 1, "{handle}");
            store.query("UPDATE job SET status='canceled' WHERE status='queued' RETURN NONE;", json!({})).unwrap();
            set_source(store, provider, &id, json!({"next_allowed_refresh_at_ms":now_ms() + HOUR}));
            store.queue_due_provider_refresh(provider, Some(paths)).unwrap();
            assert_eq!(pending_refreshes(store, provider), 0, "{handle} waits");
            store.enqueue_provider_refresh_for_test(paths, provider, &id);
            forget_pacing(store, paths, provider);
            assert!(claim_any(store, paths, provider, true).is_some(), "{handle}: the operator's check runs");
            store.query("UPDATE job SET status='canceled' WHERE status='running' RETURN NONE;", json!({})).unwrap();
            store.query("UPDATE type::record($table,$id) SET active=0 RETURN NONE;", json!({"table":provider.table(),"id":id})).unwrap();
        }
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k3_a_start_releases_holds_and_makes_local_failures_due_soon() {
    use crate::provider_start_gate::{expect_startup_checks, HelperVerification, ToolUpdateCheck};
    with_store(|store, paths, _| {
        prepare(store);
        let held: Vec<String> = (0..4).map(|index| subscription(store, paths, Provider::Tiktok, &format!("held{index}"))).collect();
        for id in &held {
            set_source(store, Provider::Tiktok, id, json!({"hold_reason":"TikTok session must be reconnected",
                "last_failure_class":"session","consecutive_failures":1,"next_allowed_refresh_at_ms":null}));
        }
        let archived = subscription(store, paths, Provider::Tiktok, "archived");
        store.desktop_archive_tiktok_subscription(&archived).unwrap();
        let youtube = subscription(store, paths, Provider::Youtube, "repair");
        set_source(store, Provider::Youtube, &youtube, json!({"hold_reason":"repair_youtube_provider",
            "last_failure_class":"youtube_po_provider_unavailable","consecutive_failures":3}));
        let soon = subscription(store, paths, Provider::Youtube, "soon");
        let blocked = subscription(store, paths, Provider::Youtube, "blocked");
        for (id, class) in [(&soon, "network_transient"), (&blocked, "content_unavailable_or_private")] {
            set_source(store, Provider::Youtube, id, json!({"last_failure_class":class,"consecutive_failures":2,
                "next_allowed_refresh_at_ms":now_ms() + 5 * HOUR}));
        }
        store.query("UPSERT trial_provider_subscription:tiktok__x SET provider='tiktok', hold_reason='held', failures=3 RETURN NONE;", json!({})).unwrap();
        store.notice_changed_credentials(paths, now_ms()).unwrap();

        // A start whose checks still run.
        expect_startup_checks(paths);
        let mut start = crate::surreal_desktop_retry_schedule::StartRetries::new();
        let before = now_ms();
        start.tick(store, paths).unwrap();
        let mut due: Vec<i64> = held.iter().map(|id| {
            let row = source(store, Provider::Tiktok, id);
            assert!(row["hold_reason"].is_null());
            assert_eq!(row["attention_reason"], "TikTok session must be reconnected");
            assert_eq!(row["active"], 1);
            row["next_allowed_refresh_at_ms"].as_i64().unwrap()
        }).collect();
        due.sort_unstable();
        assert!(due[0] >= before + 6 * HOUR, "a sign-in wait of six hours");
        assert!(due.windows(2).all(|pair| pair[1] - pair[0] >= MINUTE), "one per minute: {due:?}");
        assert_eq!(source(store, Provider::Tiktok, &archived)["hold_reason"], "Archived by operator");
        let row = source(store, Provider::Youtube, &youtube);
        assert_eq!(row["attention_reason"], "repair_youtube_provider");
        let next = |id: &str| source(store, Provider::Youtube, id)["next_allowed_refresh_at_ms"].as_i64().unwrap();
        assert!((before + 2 * MINUTE..=now_ms() + 6 * MINUTE).contains(&next(&youtube)));
        assert!(next(&soon) > now_ms() + 4 * HOUR, "network failures wait for the yt-dlp check of the start");
        assert!(next(&blocked) >= before + 4 * HOUR, "its stored time is kept");
        assert!(one(store, "SELECT VALUE hold_reason FROM ONLY trial_provider_subscription:tiktok__x;", json!({})).is_null());

        // Local failures wait for the end of the checks.
        let local = subscription(store, paths, Provider::Youtube, "local");
        set_source(store, Provider::Youtube, &local, json!({"retry_kind":"local","consecutive_failures":4,
            "next_allowed_refresh_at_ms":now_ms() + HOUR}));
        start.tick(store, paths).unwrap();
        assert!(next(&local) > now_ms() + 50 * MINUTE);
        drop(ToolUpdateCheck::begin(paths));
        let before = now_ms();
        start.tick(store, paths).unwrap();
        assert!((before + 2 * MINUTE..=now_ms() + 5 * MINUTE).contains(&next(&soon)), "after the yt-dlp check");
        assert!(next(&local) > now_ms() + 50 * MINUTE, "local ones wait for the helper verification too");
        drop(HelperVerification::begin(paths));
        start.tick(store, paths).unwrap();
        assert!(next(&local) <= now_ms() + 5 * MINUTE);
        // Once per start.
        set_source(store, Provider::Youtube, &soon, json!({"next_allowed_refresh_at_ms":now_ms() + HOUR}));
        start.tick(store, paths).unwrap();
        assert!(next(&soon) > now_ms() + 50 * MINUTE);

        // A changed sign-in makes what waited for it due; nothing else.
        store.query(
            "UPSERT downloader_policy_state:gate SET provider='instagram', operation='provider_gate', auth_fingerprint='provider',
                runtime_epoch='provider', mode='cooldown', reason_class='sign_in', next_eligible_probe_at_ms=$due, version=1 RETURN NONE;",
            json!({"due":now_ms() + 20 * HOUR})).unwrap();
        let secret = paths.instagram_global_auth_cookie_secret_path();
        std::fs::create_dir_all(secret.parent().unwrap()).unwrap();
        std::fs::write(&secret, "synthetic").unwrap();
        assert_eq!(store.notice_changed_credentials(paths, now_ms()).unwrap(), [Provider::Instagram]);
        assert!(store.provider_waits(now_ms()).unwrap().is_empty());
        assert!(store.notice_changed_credentials(paths, now_ms()).unwrap().is_empty());
        assert!(source(store, Provider::Tiktok, &held[0])["next_allowed_refresh_at_ms"].as_i64().unwrap() > now_ms() + 5 * HOUR);
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k3_fifty_due_sources_enter_the_queue_one_per_scheduler_pass() {
    with_store(|store, paths, _| {
        prepare(store);
        for index in 0..50 {
            let id = subscription(store, paths, Provider::Youtube, &format!("due{index}"));
            set_source(store, Provider::Youtube, &id, json!({"retry_kind":"soon","last_failure_class":"network_transient",
                "consecutive_failures":2,"next_allowed_refresh_at_ms":now_ms() - 1,"last_queued_at_ms":now_ms() - 1}));
        }
        assert_eq!(RetryKind::parse("soon"), Some(RetryKind::Soon));
        for pass in 1..=3 {
            // The lane runs this once per minute.
            store.queue_due_provider_refresh(Provider::Youtube, Some(paths)).unwrap();
            assert_eq!(pending_refreshes(store, Provider::Youtube), pass);
        }
        // With the queue paused nothing enters, as in a new profile.
        meta(store, "jobs_queue_paused", "1");
        store.queue_due_provider_refresh(Provider::Youtube, Some(paths)).unwrap();
        assert_eq!(pending_refreshes(store, Provider::Youtube), 3);
    });
}

fn job(store: &SurrealTrial, id: &str) -> Value {
    one(store, "SELECT * FROM ONLY type::record('job',$id);", json!({"id":id}))
}

fn set_job(store: &SurrealTrial, id: &str, fields: Value) {
    store.query("UPDATE type::record('job',$id) MERGE $fields RETURN NONE;", json!({"id":id,"fields":fields})).unwrap();
}

/// Waits for the indexes the retry scheduler reads, as it does itself.
fn retries_ready(store: &SurrealTrial, paths: &AppPaths) {
    for _ in 0..600 {
        let ready = ["idx_vv_job_auto_retry_kind", "idx_vv_job_track_status"].iter().all(|index|
            one(store, &format!("INFO FOR INDEX {index} ON job;"), json!({}))["building"]["status"] == "ready");
        if ready { return; }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    panic!("the retry indexes were not built for {}", paths.base_dir.display());
}

fn make_due(store: &SurrealTrial, id: &str) {
    set_job(store, id, json!({"auto_retry_not_before_ms":now_ms() - 1}));
}

fn pass(store: &SurrealTrial, paths: &AppPaths) -> Vec<String> {
    store.auto_retry_pass(paths, now_ms()).unwrap().reopened
}

fn next_minute(store: &SurrealTrial) {
    for provider in ["youtube", "instagram", "tiktok", "direct", "images"] {
        meta(store, &format!("auto_retry_last_{provider}"), &(now_ms() - 2 * MINUTE).to_string());
    }
}

fn failed_youtube(store: &SurrealTrial, paths: &AppPaths, number: usize, error: &str) -> String {
    let id = queue_youtube_single(store, number);
    let work = claim(store, paths, &["youtube_single"]).expect("claimed");
    assert_eq!(work.id, id);
    store.finish_trial_failure(&work, error, false).unwrap();
    id
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k4_a_failed_download_is_reopened_once_as_the_same_job_with_growing_waits() {
    with_store(|store, paths, _| {
        prepare(store);
        retries_ready(store, paths);
        let before = now_ms();
        let id = failed_youtube(store, paths, 1, "connection reset by peer");
        let row = job(store, &id);
        assert_eq!((row["auto_retry_provider"].as_str(), row["auto_retry_class"].as_str(), row["auto_retry_count"].as_i64()),
            (Some("youtube"), Some("soon"), Some(0)));
        let next = row["auto_retry_not_before_ms"].as_i64().unwrap();
        assert!((before + HOUR..=now_ms() + HOUR + 10 * MINUTE).contains(&next));
        let shown = store.desktop_jobs_by_exact_ids(std::iter::once(id.as_str())).unwrap().remove(0);
        assert_eq!(shown.auto_retry_not_before_ms, Some(next), "Jobs shows the next try");
        assert!(pass(store, paths).is_empty(), "not due yet");

        // Paused queue, a new profile and a full queue reopen nothing.
        make_due(store, &id);
        meta(store, "jobs_queue_paused", "1");
        assert!(pass(store, paths).is_empty());
        meta(store, "jobs_queue_paused", "0");
        meta(store, "surreal_desktop_dispatch_allowed", "0");
        assert!(pass(store, paths).is_empty());
        meta(store, "surreal_desktop_dispatch_allowed", "1");
        let queued: Vec<String> = (10..15).map(|number| queue_youtube_single(store, number)).collect();
        assert!(pass(store, paths).is_empty(), "five downloads are queued");
        store.cancel_trial_work(&queued[0]).unwrap();

        // Due: the same job, once, behind the queued videos.
        assert_eq!(pass(store, paths), [id.clone()]);
        let row = job(store, &id);
        assert_eq!((row["status"].as_str(), row["attempt_no"].as_i64(), row["auto_retry_count"].as_i64()),
            (Some("queued"), Some(2), Some(1)));
        assert!(row["auto_retry_not_before_ms"].is_null());
        assert_eq!(one(store, "RETURN (SELECT count() AS total FROM job GROUP ALL)[0].total;", json!({})), 6, "no second job");
        assert!(pass(store, paths).is_empty());
        for expected in &queued[1..] {
            let work = claim(store, paths, &["youtube_single"]).unwrap();
            assert_eq!(&work.id, expected, "newer queued videos first");
            store.cancel_trial_work(&work.id).unwrap();
        }
        let work = claim(store, paths, &["youtube_single"]).unwrap();
        assert_eq!(work.id, id);
        let before = now_ms();
        store.finish_trial_failure(&work, "connection reset by peer", false).unwrap();
        assert!(job(store, &id)["auto_retry_not_before_ms"].as_i64().unwrap() >= before + 6 * HOUR, "the second wait");

        // One per provider and minute, and at most 200 per day.
        let other = failed_youtube(store, paths, 2, "timed out");
        make_due(store, &id);
        make_due(store, &other);
        assert!(pass(store, paths).is_empty(), "still the same minute");
        next_minute(store);
        meta(store, "auto_retry_day_youtube", &format!("{}:200", now_ms().div_euclid(24 * HOUR)));
        assert!(pass(store, paths).is_empty(), "the limit of the day");
        meta(store, "auto_retry_day_youtube", "0:200");
        assert_eq!(pass(store, paths).len(), 1);
        next_minute(store);
        assert_eq!(pass(store, paths).len(), 1);
        for done in [&id, &other] { store.cancel_trial_work(done).unwrap(); }

        // A refusal waits for the provider wait and is not counted.
        let refused = failed_youtube(store, paths, 3, "HTTP Error 429: Too Many Requests");
        let row = job(store, &refused);
        assert_eq!((row["auto_retry_class"].as_str(), row["auto_retry_count"].as_i64()), (Some("blocked"), Some(0)));
        assert!(row["auto_retry_not_before_ms"].as_i64().unwrap() >= latest_wait(store));
        next_minute(store);
        make_due(store, &refused);
        assert!(pass(store, paths).is_empty(), "the provider wait runs");
        move_cooldowns(store, now_ms() - 1);
        assert_eq!(pass(store, paths), [refused.clone()], "with nothing queued it becomes the canary");
        assert_eq!(job(store, &refused)["auto_retry_count"].as_i64(), Some(0));
        let canary = claim(store, paths, &["youtube_single"]).expect("the canary");
        assert_eq!(canary.id, refused);
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k4_removed_canceled_stopped_and_saved_videos_are_never_reopened() {
    with_store(|store, paths, _| {
        prepare(store);
        retries_ready(store, paths);
        let failed: Vec<String> = (1..=6).map(|number| failed_youtube(store, paths, number, "timed out")).collect();
        let [canceled, excluded, linked, saved, restoring, stopped] = failed.as_slice() else { unreachable!() };
        let media = |number: usize| format!("k1video{number:04}");
        set_job(store, canceled, json!({"status":"canceled"}));
        store.query(
            "CREATE playlist_exclusion:1 SET vv_id=1, service='youtube', media_id=$excluded, removed_at_ms=1 RETURN NONE;
             CREATE playlist_exclusion:8 SET vv_id=8, service='youtube', media_id=$other_removal, removed_at_ms=1 RETURN NONE;
             CREATE library_item:linked SET vv_id='linked', source_uri='x', file_status='operator_deleted' RETURN NONE;
             UPDATE type::record('media_source_identity',$linked) SET library_item_id='linked' RETURN NONE;
             CREATE library_item:saved SET vv_id='saved', source_uri=string::slice($url,1), file_status='missing' RETURN NONE;",
            json!({"excluded":media(2),"other_removal":media(5),"linked":format!("youtube__{}", media(3)),
                "url":format!("~https://www.youtube.com/watch?v={}", media(4))})).unwrap();
        let params = |id: &str| serde_json::from_str::<Value>(job(store, id)["params_json"].as_str().unwrap()).unwrap();
        let mut restore = params(restoring);
        restore["playlist_restore_event_id"] = json!(7);
        set_job(store, restoring, json!({"params_json":restore.to_string()}));
        let id = subscription(store, paths, Provider::Youtube, "stopped");
        let mut of_stopped = params(stopped);
        of_stopped["subscription_id"] = json!(id);
        set_job(store, stopped, json!({"params_json":of_stopped.to_string(),"track":"youtube_recurring","lane":"recurring"}));
        set_source(store, Provider::Youtube, &id, json!({"stopped_at_ms":now_ms()}));
        for id in &failed { make_due(store, id); }
        assert!(pass(store, paths).is_empty());
        for (id, class) in [(excluded, "ended:removed"), (linked, "ended:library_record"), (saved, "ended:library_record"),
            (restoring, "ended:removed")] {
            let row = job(store, id);
            assert_eq!((row["status"].as_str(), row["auto_retry_class"].as_str()), (Some("failed"), Some(class)), "{row}");
            assert!(row["auto_retry_not_before_ms"].is_null());
        }
        assert_eq!(job(store, canceled)["status"], "canceled");
        assert!(job(store, canceled)["auto_retry_not_before_ms"].is_null());
        // The stopped one is only put back; another running subscription with the video lets it run.
        let row = job(store, stopped);
        assert_eq!(row["status"], "failed");
        assert!(row["auto_retry_not_before_ms"].as_i64().unwrap() > now_ms() + 50 * MINUTE);
        let wait = || one(store, "RETURN fn::vv_download_waits('youtube', $id, $media);", json!({"id":id,"media":media(6)}));
        assert_eq!(wait(), "stopped");
        let second = subscription(store, paths, Provider::Youtube, "second");
        store.query("CREATE media_source_membership:one SET service='youtube', media_id=$media, source_subscription_id=$id RETURN NONE;",
            json!({"media":media(6),"id":second})).unwrap();
        assert!(wait().is_null());
        // A migrated membership stores the subscription ID as text.
        store.query("UPDATE media_source_membership:one SET source_subscription_id=string::concat(<string>source_subscription_id) RETURN NONE;",
            json!({})).unwrap();
        assert!(wait().is_null());
        // The age-based purge of the job history keeps what is tried again by itself.
        store.prepare_desktop_localization_runs().unwrap();
        store.query("UPDATE job SET created_at_ms=1 RETURN NONE;", json!({})).unwrap();
        store.desktop_purge_terminal_job_history(paths, 1, true, false).unwrap();
        assert_eq!(job(store, stopped)["status"], "failed");
        assert!(job(store, excluded).is_null(), "what is not tried again is purged as before");
        set_source(store, Provider::Youtube, &second, json!({"active":0}));
        assert_eq!(wait(), "stopped");
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k4_the_backlog_enters_over_a_week_and_local_failures_follow_a_start() {
    with_store(|store, paths, _| {
        prepare(store);
        retries_ready(store, paths);
        let rows: Vec<Value> = (0..450).map(|index| json!({
            "id":Uuid::new_v4().to_string(), "status":if index % 10 == 9 { "canceled" } else { "failed" },
            "track":if index % 2 == 0 { "youtube_recurring" } else { "tiktok_single" },
            "error":if index % 2 == 0 { "ffmpeg not found" } else { "Private video" },
        })).collect();
        store.query(
            "FOR $row IN $rows { CREATE type::record('job',$row.id) SET vv_id=$row.id, type='download_direct_url',
                status=$row.status, track=$row.track, lane='recurring', error=$row.error, attempt_no=1, created_at_ms=1 RETURN NONE; };",
            json!({"rows":rows})).unwrap();
        let now = now_ms();
        let mut retry = crate::surreal_desktop_auto_retry::AutoRetry::starting_at(std::time::Instant::now());
        let mut at = std::time::Instant::now();
        for _ in 0..7 {
            retry.tick(store, paths, at).unwrap();
            at += std::time::Duration::from_secs(2);
        }
        assert_eq!(retry.wait(at), None, "the backlog is complete");
        let due = one(store, "SELECT VALUE auto_retry_not_before_ms FROM job WHERE status='failed';", json!({}));
        let due: Vec<i64> = due.as_array().unwrap().iter().map(|due| due.as_i64().unwrap()).collect();
        assert_eq!(due.len(), 405);
        assert!(due.iter().all(|due| (now + HOUR..=now_ms() + 7 * 24 * HOUR).contains(due)));
        for day in 0..7 {
            let day = now + day * 24 * HOUR..now + (day + 1) * 24 * HOUR;
            assert!((25..110).contains(&due.iter().filter(|due| day.contains(due)).count()), "spread over every day");
        }
        assert_eq!(one(store, "RETURN array::len(SELECT VALUE vv_id FROM job WHERE status='canceled' AND auto_retry_class != NONE);", json!({})), 0);
        assert_eq!(one(store, "RETURN (SELECT VALUE auto_retry_class FROM job WHERE track='tiktok_single' AND status='failed' LIMIT 1)[0];", json!({})), "unavailable");
        // A second start has nothing left to admit, and makes the local failures due.
        let mut again = crate::surreal_desktop_auto_retry::AutoRetry::starting_at(at);
        again.tick(store, paths, at).unwrap();
        again.tick(store, paths, at + std::time::Duration::from_secs(2)).unwrap();
        assert_eq!(again.wait(at), None);
        let local: Vec<i64> = serde_json::from_value(one(store, "SELECT VALUE auto_retry_not_before_ms FROM job WHERE auto_retry_class='local' ORDER BY auto_retry_not_before_ms;",
            json!({}))).unwrap();
        let after_start: Vec<i64> = local.iter().copied().filter(|due| *due <= now_ms() + 206 * MINUTE).collect();
        assert_eq!(after_start.len(), 200, "a day's worth of local failures is due after a start");
        assert!(after_start[0] <= now_ms() + 3 * MINUTE && after_start.windows(2).all(|pair| pair[1] - pair[0] > 0 && pair[1] - pair[0] < 2 * MINUTE),
            "one after the other, a minute apart");
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server; 250,000 synthetic jobs"]
fn k4_retry_reads_are_index_backed_at_library_scale() {
    use crate::surreal_desktop_auto_retry::{DUE, LATER, QUEUED, QUEUED_SCAN};
    let total: usize = std::env::var("VOXVULGI_K4_JOBS").ok().and_then(|raw| raw.parse().ok()).unwrap_or(250_000);
    with_store(|store, paths, _| {
        prepare(store);
        retries_ready(store, paths);
        let now = now_ms();
        let mut next = 0;
        while next < total {
            let rows: Vec<Value> = (next..(next + 2_000).min(total)).map(|index| json!({
                "id":format!("k4job{index:07}"), "vv_id":format!("k4job{index:07}"), "type":"download_direct_url",
                "status":match index % 10 { 0..=4 => "succeeded", 5..=7 => "queued", _ => "failed" },
                "track":if index % 4 == 0 { "youtube_single" } else { "youtube_recurring" }, "lane":"recurring",
                "params_json":"{}", "attempt_no":1, "created_at_ms":1_700_000_000_000_i64 + index as i64,
                "auto_retry_provider":if index % 10 > 7 { json!("youtube") } else { Value::Null },
                "auto_retry_class":if index % 10 > 7 { json!("soon") } else { Value::Null },
                "auto_retry_not_before_ms":if index % 10 > 7 { json!(now + (index as i64 - 100) * MINUTE) } else { Value::Null },
            })).collect();
            next += rows.len();
            store.query("INSERT INTO job $rows RETURN NONE;", json!({"rows":rows})).unwrap();
        }
        for (name, sql, params, index) in [
            ("due", DUE, json!({"provider":"youtube","class":"soon","now":now,"limit":25}), "idx_vv_job_auto_retry_kind"),
            ("queued", QUEUED, json!({"track":"youtube_single","status":"queued","limit":5,"scan":QUEUED_SCAN}), "idx_vv_job_track_status"),
            ("queued of another provider", QUEUED, json!({"track":"tiktok_single","status":"queued","limit":5,"scan":QUEUED_SCAN}), "idx_vv_job_track_status"),
            ("later", LATER, json!({"provider":"youtube","class":"soon","after":now,"limit":200}), "idx_vv_job_auto_retry_kind"),
        ] {
            let plan = store.query(&format!("EXPLAIN {}", sql.trim()), params.clone()).unwrap().remove(0).to_string();
            let mut times: Vec<u128> = (0..5).map(|_| {
                let started = std::time::Instant::now();
                store.query(sql, params.clone()).unwrap();
                started.elapsed().as_millis()
            }).collect();
            times.sort_unstable();
            eprintln!("K4 {name}: median {} ms over {total} jobs; {plan}", times[2]);
            assert!(plan.contains("IndexScan") && plan.contains(index) && !plan.contains("TableScan"), "{name}: {plan}");
            assert!(times[2] < 250, "{name}: {times:?}");
        }
        let started = std::time::Instant::now();
        store.auto_retry_pass(paths, now_ms()).unwrap();
        eprintln!("K4 whole pass: {} ms", started.elapsed().as_millis());
    });
}

/// A refresh that listed `count` videos: one queued recurring download each; their job ids.
fn queue_recurring(
    store: &SurrealTrial, paths: &AppPaths, provider: Provider, id: &str, first: usize, count: usize,
) -> Vec<String> {
    let known: BTreeSet<String> = queued_downloads(store, provider).into_iter().collect();
    store.enqueue_provider_refresh_for_test(paths, provider, id);
    forget_pacing(store, paths, provider);
    let work = store.claim_trial_work(&[provider.refresh_kind()], &[&format!("{}_recurring", provider.name())], Some(paths))
        .unwrap().unwrap_or_else(|| panic!("{} refresh of {id} was not claimed", provider.name()));
    let now = now_ms();
    let entries: Vec<_> = (first..first + count).map(|number| (match provider {
        Provider::Youtube => format!("https://www.youtube.com/watch?v=k5video{number:04}"),
        Provider::Instagram => format!("https://www.instagram.com/p/K5VIDEO{number:04}/"),
        Provider::Tiktok => format!("https://www.tiktok.com/@x/video/{}", 7_500_000_000_000_000_000_u64 + number as u64),
    }, Some(format!("video {number}")), Some(now - number as i64))).collect();
    let preset = work.legacy_youtube_refresh.as_ref()
        .map(|plan| crate::jobs::copied_youtube_refresh_preset(paths, plan).unwrap());
    store.finish_provider_index(&work, provider, &entries, preset.as_ref(), paths).unwrap();
    queued_downloads(store, provider).into_iter().filter(|id| !known.contains(id)).collect()
}

fn queued_downloads(store: &SurrealTrial, provider: Provider) -> Vec<String> {
    one(store, "SELECT VALUE <string>vv_id FROM job WHERE type='download_direct_url' AND status='queued' AND track=$track;",
        json!({"track":format!("{}_recurring", provider.name())})).as_array().unwrap()
        .iter().map(|id| id.as_str().unwrap().to_owned()).collect()
}

fn claim_download(store: &SurrealTrial, paths: &AppPaths, provider: Provider) -> Option<TrialWork> {
    forget_pacing(store, paths, provider);
    store.claim_trial_work(&["download_direct_url"], &[&format!("{}_recurring", provider.name())], Some(paths)).unwrap()
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k5_stop_and_resume_hold_the_queued_work_of_every_video_lane() {
    with_store(|store, paths, _| {
        prepare(store);
        retries_ready(store, paths);
        for provider in Provider::ALL {
            let name = provider.name();
            let id = subscription(store, paths, provider, "stopped");
            let downloads = queue_recurring(store, paths, provider, &id, 1, 4);
            assert_eq!(downloads.len(), 4, "{name}");
            let running = claim_download(store, paths, provider).expect("a download runs");
            let refresh = store.enqueue_provider_refresh_for_test(paths, provider, &id);

            // Stop: what is queued waits with the reason, what runs finishes.
            let receipt = store.desktop_set_subscription_stopped(name, &id, true, "operator").unwrap();
            assert!(receipt.changed && receipt.stopped && receipt.stopped_at_ms.is_some(), "{receipt:?}");
            assert_eq!((receipt.waiting_jobs, receipt.stopped_by.as_deref()), (4, Some("operator")), "{name}");
            assert!(store.trial_attempt_running(&running).unwrap());
            assert!(claim_download(store, paths, provider).is_none(), "{name}");
            assert!(claim_any(store, paths, provider, true).is_none(), "{name}: neither the refresh");
            for job_id in downloads.iter().chain([&refresh]).filter(|job_id| **job_id != running.id) {
                let row = job(store, job_id);
                assert_eq!((row["status"].as_str(), row["wait_reason"].as_str()), (Some("queued"), Some("subscription_stopped")), "{name}");
            }
            assert_eq!(source(store, provider, &id)["active"], 0);
            let shown: Option<i64> = match provider {
                Provider::Youtube => store.desktop_youtube_subscription(paths, &id).unwrap().unwrap().stopped_at_ms,
                Provider::Instagram => store.desktop_instagram_subscription(paths, &id).unwrap().unwrap().stopped_at_ms,
                Provider::Tiktok => store.desktop_tiktok_subscription(&id).unwrap().unwrap().stopped_at_ms,
            };
            assert_eq!(shown, receipt.stopped_at_ms);

            // Neither a restart, nor the maintenance, nor the schedulers, nor a manual check run it.
            store.prepare_desktop_worker_queue().unwrap();
            store.prepare_trial_worker_queue().unwrap();
            store.query("UPDATE type::record('job',$id) SET status='running', trial_claim_nonce=$nonce RETURN NONE;",
                json!({"id":running.id,"nonce":running.claim_nonce})).unwrap();
            store.reconcile_held_jobs("").unwrap();
            store.desktop_enqueue_provider_subscriptions(paths, name, true, None).unwrap();
            meta(store, "antibot_instagram_last_enum_dispatch_ms", "0");
            set_source(store, provider, &id, json!({"last_queued_at_ms":0,"next_allowed_refresh_at_ms":null}));
            store.queue_due_provider_refresh(provider, Some(paths)).unwrap();
            assert_eq!(pending_refreshes(store, provider), 1, "{name}");
            assert!(store.desktop_enqueue_provider_subscription(paths, name, &id, false).is_err());
            assert!(claim_any(store, paths, provider, true).is_none(), "{name}");
            // Saving the settings keeps the stop.
            save_subscription(store, paths, provider, Some(&id), "stopped", true);
            assert!(source(store, provider, &id)["stopped_at_ms"].is_number());
            let again = store.desktop_set_subscription_stopped(name, &id, true, "assistant").unwrap();
            assert_eq!((again.changed, again.stopped_by.as_deref()), (false, Some("operator")));

            // Another running subscription that lists a waiting video lets that one run.
            let second = subscription(store, paths, provider, "second");
            let shared = queue_recurring(store, paths, provider, &second, 2, 1);
            assert!(shared.is_empty(), "the same video is not queued twice");
            store.reconcile_held_jobs("").unwrap();
            let work = claim_download(store, paths, provider).unwrap_or_else(|| panic!("{name}: the shared video runs"));
            assert!(downloads.contains(&work.id));
            store.cancel_trial_work(&work.id).unwrap();
            assert!(claim_download(store, paths, provider).is_none(), "{name}");

            // Resume: everything continues.
            let receipt = store.desktop_set_subscription_stopped(name, &id, false, "assistant").unwrap();
            assert!(receipt.changed && !receipt.stopped && receipt.stopped_at_ms.is_none());
            assert!(receipt.released_jobs >= 2, "{name}: {receipt:?}");
            let mut ran = BTreeSet::new();
            while let Some(work) = claim_download(store, paths, provider) {
                ran.insert(work.id.clone());
                store.cancel_trial_work(&work.id).unwrap();
            }
            assert_eq!(ran.len(), 2, "{name}");
            let work = claim_any(store, paths, provider, true).unwrap_or_else(|| panic!("{name}: the refresh continues"));
            assert_eq!(work.id, refresh);
            assert!(job(store, &refresh)["wait_reason"].is_null());
            store.cancel_trial_work(&refresh).unwrap();
            store.cancel_trial_work(&running.id).unwrap();
        }
        assert!(store.desktop_set_subscription_stopped("youtube", "missing", true, "operator").is_err());
        assert!(store.desktop_set_subscription_stopped("reddit", "x", true, "operator").is_err());
        assert!(store.desktop_set_subscription_stopped("youtube", "x", true, "someone").is_err());
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k5_pause_archive_and_mark_deleted_hold_queued_work_too() {
    with_store(|store, paths, _| {
        prepare(store);
        retries_ready(store, paths);
        for (provider, act) in [(Provider::Youtube, "deleted"), (Provider::Instagram, "archived"), (Provider::Tiktok, "paused")] {
            let id = subscription(store, paths, provider, "held");
            let downloads = queue_recurring(store, paths, provider, &id, 1, 150);
            match act {
                "deleted" => { store.desktop_set_youtube_subscription_status(paths, &id, "deleted", "operator").unwrap(); }
                "archived" => store.desktop_archive_instagram_subscription(&id).unwrap(),
                _ => { save_subscription(store, paths, provider, Some(&id), "held", false); }
            }
            // Parked by the claims, in front of nothing: work of a running subscription behind it runs.
            let other = subscription(store, paths, provider, "other");
            let more = queue_recurring(store, paths, provider, &other, 500, 1);
            let claimed = (0..3).find_map(|_| claim_download(store, paths, provider)).expect("the running subscription is not blocked");
            assert_eq!(claimed.id, more[0], "{act}");
            store.cancel_trial_work(&claimed.id).unwrap();
            assert!(claim_download(store, paths, provider).is_none());
            assert_eq!(job(store, &downloads[0])["wait_reason"], "subscription_stopped", "{act}");
            assert_eq!(queued_downloads(store, provider).len(), 150, "nothing is canceled");
            // Active again: the maintenance step releases it.
            match act {
                "deleted" => { store.desktop_set_youtube_subscription_status(paths, &id, "normal", "operator").unwrap(); }
                "archived" => {
                    // Saving the settings restarts nothing; adding the same source again does.
                    save_subscription(store, paths, provider, Some(&id), "held", true);
                    assert!(source(store, provider, &id)["stopped_at_ms"].is_number());
                    assert_eq!(save_subscription(store, paths, provider, None, "HELD", true), id);
                }
                _ => { store.desktop_set_subscription_stopped(provider.name(), &id, false, "operator").unwrap(); }
            }
            let mut cursor = store.reconcile_held_jobs("").unwrap();
            while !cursor.is_empty() { cursor = store.reconcile_held_jobs(&cursor).unwrap(); }
            assert!(claim_download(store, paths, provider).is_some(), "{act}");
            store.query("UPDATE job SET status='canceled' WHERE status IN ['queued','running'] RETURN NONE;", json!({})).unwrap();
        }
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k5_stop_and_resume_an_image_subscription() {
    with_store(|store, paths, _| {
        prepare(store);
        retries_ready(store, paths);
        let saved = store.desktop_upsert_image_subscription(serde_json::from_value(json!({
            "title":"images","source_url":"https://example.org/gallery","active":true,
        })).unwrap()).unwrap();
        let first = store.desktop_enqueue_image_subscription(&saved.id, None).unwrap().remove(0).id;
        let claim = || store.claim_trial_work(&["download_image_batch"], &["image_archive"], Some(paths)).unwrap();
        let receipt = store.desktop_set_subscription_stopped("image", &saved.id, true, "operator").unwrap();
        assert_eq!(receipt.waiting_jobs, 1);
        assert!(claim().is_none());
        assert_eq!(job(store, &first)["wait_reason"], "subscription_stopped");
        assert!(store.desktop_image_subscription(&saved.id).unwrap().unwrap().stopped_at_ms.is_some());
        assert!(store.desktop_enqueue_image_subscription(&saved.id, None).is_err());
        store.query("UPDATE job SET status='canceled' WHERE status='queued' RETURN NONE;", json!({})).unwrap();
        store.query("UPDATE image_subscription SET last_queued_at_ms=1, next_allowed_refresh_at_ms=NULL RETURN NONE;", json!({})).unwrap();
        assert!(store.desktop_enqueue_due_image_subscriptions(None).unwrap().is_empty(), "the scheduler skips it");
        let receipt = store.desktop_set_subscription_stopped("image", &saved.id, false, "operator").unwrap();
        assert!(!receipt.stopped);
        let second = store.desktop_enqueue_due_image_subscriptions(None).unwrap().remove(0).id;
        assert_eq!(claim().expect("resumed").id, second);
    });
}

fn exclude(store: &SurrealTrial, provider: Provider, id: &str, media: &str) -> String {
    let receipt = store.desktop_playlist_exclude_selected(provider.name(), id, &[media.to_owned()]).unwrap();
    serde_json::to_value(&receipt.results[0].outcome).unwrap().as_str().unwrap().to_owned()
}

fn discovered(store: &SurrealTrial, provider: Provider, id: &str, excluded: bool) -> Vec<(String, Option<i64>)> {
    store.desktop_playlist_exclusion_page(provider.name(), id, "", excluded, 0, 100).unwrap().items.into_iter()
        .map(|item| (item.media_id, item.event_id)).collect()
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k6_a_removed_video_stays_removed_on_every_lane_until_it_is_restored() {
    with_store(|store, paths, _| {
        prepare(store);
        retries_ready(store, paths);
        for provider in Provider::ALL {
            let name = provider.name();
            let id = subscription(store, paths, provider, "source");
            let downloads = queue_recurring(store, paths, provider, &id, 1, 3);
            let listed = discovered(store, provider, &id, false);
            assert_eq!(listed.len(), 3, "{name}");
            let media = listed[0].0.clone();
            let of_media = downloads.iter().find(|job_id| {
                let params: Value = serde_json::from_str(job(store, job_id)["params_json"].as_str().unwrap()).unwrap();
                crate::library::canonical_media_source(params["url"].as_str().unwrap()).unwrap().media_id == media
            }).unwrap().clone();
            let url = serde_json::from_str::<Value>(job(store, &of_media)["params_json"].as_str().unwrap()).unwrap()["url"]
                .as_str().unwrap().to_owned();

            assert_eq!(exclude(store, provider, &id, &media), "removed", "{name}");
            assert_eq!(job(store, &of_media)["status"], "canceled");
            assert_eq!(discovered(store, provider, &id, false).len(), 2);
            let removed = discovered(store, provider, &id, true);
            assert_eq!(removed[0].0, media);
            // Refresh, a second subscription, single enqueue, preflight and Retry all honour it.
            assert!(queue_recurring(store, paths, provider, &id, 1, 1).is_empty(), "{name}: refresh");
            let second = subscription(store, paths, provider, "second");
            assert!(queue_recurring(store, paths, provider, &second, 1, 1).is_empty(), "{name}: second subscription");
            let receipt = match provider {
                Provider::Youtube => store.enqueue_desktop_video_urls(vec![url.clone()]),
                _ => store.enqueue_desktop_provider_urls(vec![url.clone()], name, false),
            }.unwrap();
            assert_eq!(receipt["results"][0]["status"], "playlist_excluded", "{name}: single enqueue");
            let preflight = store.desktop_download_preflight(paths, std::slice::from_ref(&url)).unwrap();
            assert_eq!(serde_json::to_value(&preflight[0]).unwrap()["status"], "playlist_excluded", "{name}: preflight");
            let refused = store.desktop_retry_job(paths, &of_media).unwrap_err();
            assert!(refused.contains("exclusion"), "{name}: {refused}");
            // A job that was queued before the removal is canceled at its claim.
            store.query("UPDATE type::record('job',$id) SET status='queued' RETURN NONE;", json!({"id":of_media})).unwrap();
            let claimed: BTreeSet<String> = std::iter::from_fn(|| claim_download(store, paths, provider)).take(5)
                .map(|work| { store.cancel_trial_work(&work.id).unwrap(); work.id }).collect();
            assert!(!claimed.contains(&of_media), "{name}: claim");
            let mut passes = 0;
            while job(store, &of_media)["status"] == "queued" && passes < 5 { claim_download(store, paths, provider); passes += 1; }
            assert_eq!(job(store, &of_media)["status"], "canceled", "{name}");

            store.query("UPDATE job SET status='canceled' WHERE status IN ['queued','running'] RETURN NONE;", json!({})).unwrap();
            // Restore queues it again; the exclusion ends only when the download was published.
            let selections = serde_json::from_value(json!([{"media_id":media,"event_id":removed[0].1}])).unwrap();
            let receipt = store.desktop_playlist_restore_selected_in(paths, name, &id, selections).unwrap();
            let receipt = serde_json::to_value(&receipt).unwrap();
            assert_eq!(receipt["results"][0]["outcome"], "queued", "{name}: {receipt}");
            let restored = claim_download(store, paths, provider).unwrap_or_else(|| panic!("{name}: the restore runs"));
            assert_eq!(restored.id, of_media);
            store.finish_trial_failure(&restored, "connection reset", false).unwrap();
            assert_eq!(discovered(store, provider, &id, true)[0].1, removed[0].1, "still removed after a failed restore");

            // Allowing it again undoes the removal by address.
            assert!(store.desktop_allow_downloads_again(paths, &url).unwrap());
            assert!(!store.desktop_allow_downloads_again(paths, &url).unwrap());
            let preflight = store.desktop_download_preflight(paths, std::slice::from_ref(&url)).unwrap();
            assert_ne!(serde_json::to_value(&preflight[0]).unwrap()["status"], "playlist_excluded");
        }
        assert!(store.desktop_playlist_exclude_selected("reddit", "x", &["y".into()]).is_err());
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k6_removing_a_library_record_is_a_removal_until_it_is_undone() {
    with_store(|store, paths, _| {
        prepare(store);
        retries_ready(store, paths);
        // A linked TikTok record, a YouTube record known only by its address, and an image.
        let tiktok = "https://www.tiktok.com/@someone/video/7400000000000000001";
        let youtube = "https://www.youtube.com/watch?v=k6video0001";
        let image = "https://example.org/pictures/one.jpg";
        for (id, url) in [("tt", tiktok), ("yt", youtube), ("im", image)] {
            let source = crate::library::canonical_media_source(url).unwrap();
            store.query(
                "CREATE type::record('library_item',$id) SET vv_id=$id, title=$id, source_uri=string::slice($url,1), media_path='x',
                    file_status='missing', created_at_ms=1 RETURN NONE;
                 IF $link { CREATE type::record('media_source_identity', string::concat($service,'__',string::slice($media,1)))
                    SET service=$service, media_id=string::slice($media,1), canonical_url=string::slice($url,1), library_item_id=$id RETURN NONE; };",
                json!({"id":id,"url":format!("~{}", source.canonical_url),"service":source.service,
                    "media":format!("~{}", source.media_id),"link":id != "yt"})).unwrap();
            assert!(store.desktop_remove_canonical_library_record(id).unwrap());
            assert!(!store.desktop_remove_canonical_library_record(id).unwrap(), "already gone");
        }
        let removals = one(store, "SELECT service, removal_kind FROM playlist_exclusion;", json!({}));
        assert_eq!(removals.as_array().unwrap().len(), 3, "{removals}");
        let id = subscription(store, paths, Provider::Tiktok, "someone");
        assert_eq!(store.enqueue_desktop_provider_urls(vec![tiktok.into()], "tiktok", false).unwrap()["results"][0]["status"], "playlist_excluded");
        assert_eq!(store.enqueue_desktop_video_urls(vec![youtube.into()]).unwrap()["results"][0]["status"], "playlist_excluded");
        assert!(!id.is_empty());
        // The image crawler does not fetch it again, for a single request or a second subscription.
        let request = crate::image_batch::build_image_batch_request(
            vec!["https://example.org/gallery".into()], Some(1), Some(0), Some(false), Some(false), Vec::new(), Some("images".into()), None).unwrap();
        store.enqueue_trial_image(&request).unwrap();
        let work = store.claim_trial_work(&["download_image_batch"], &["image_archive"], Some(paths)).unwrap().unwrap();
        assert_eq!(store.image_admission_for_test(&work, image), "Deleted");
        assert_eq!(store.image_admission_for_test(&work, "https://example.org/pictures/two.jpg"), "Acquire");
        // Undone, each may be downloaded again.
        for url in [tiktok, youtube, image] {
            assert!(store.desktop_allow_downloads_again(paths, url).unwrap(), "{url}");
        }
        assert_eq!(store.enqueue_desktop_provider_urls(vec![tiktok.into()], "tiktok", false).unwrap()["results"][0]["status"], "queued");
        assert_eq!(store.enqueue_desktop_video_urls(vec![youtube.into()]).unwrap()["results"][0]["status"], "queued");
        assert_eq!(store.image_admission_for_test(&work, image), "Acquire");
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k6_a_missing_file_or_unreachable_storage_is_neither_a_removal_nor_a_redownload() {
    with_store(|store, paths, root| {
        prepare(store);
        retries_ready(store, paths);
        let url = "https://www.youtube.com/watch?v=k6video0002";
        store.query(
            "CREATE library_item:offline SET vv_id='offline', title='offline', source_uri=$url, media_path=$path, file_status='available', created_at_ms=1 RETURN NONE;
             CREATE media_source_identity:youtube__k6video0002 SET service='youtube', media_id='k6video0002', canonical_url=$url, library_item_id='offline' RETURN NONE;",
            json!({"url":url,"path":root.join("gone").join("video.mkv").to_string_lossy()})).unwrap();
        let id = subscription(store, paths, Provider::Youtube, "source");
        let work = {
            store.enqueue_provider_refresh_for_test(paths, Provider::Youtube, &id);
            forget_pacing(store, paths, Provider::Youtube);
            store.claim_trial_work(&[Provider::Youtube.refresh_kind()], &["youtube_recurring"], Some(paths)).unwrap().unwrap()
        };
        let preset = crate::jobs::copied_youtube_refresh_preset(paths, work.legacy_youtube_refresh.as_ref().unwrap()).unwrap();
        store.finish_provider_index(&work, Provider::Youtube, &[(url.into(), Some("offline".into()), Some(now_ms()))], Some(&preset), paths).unwrap();
        assert!(queued_downloads(store, Provider::Youtube).is_empty());
        assert_ne!(store.enqueue_desktop_video_urls(vec![url.into()]).unwrap()["results"][0]["status"], "queued");
        assert!(one(store, "SELECT VALUE vv_id FROM playlist_exclusion;", json!({})).as_array().unwrap().is_empty());
        assert_eq!(one(store, "SELECT VALUE file_status FROM ONLY library_item:offline;", json!({})), "available");
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k7_no_refresh_waits_silently_for_ever() {
    with_store(|store, paths, _| {
        prepare(store);
        retries_ready(store, paths);
        // Edited after it was queued: replaced by a check with the current settings.
        let id = subscription(store, paths, Provider::Youtube, "edited");
        let old = store.enqueue_provider_refresh_for_test(paths, Provider::Youtube, &id);
        set_source(store, Provider::Youtube, &id, json!({"folder_map":"moved"}));
        forget_pacing(store, paths, Provider::Youtube);
        assert!(claim_any(store, paths, Provider::Youtube, true).is_none(), "the old settings are not used");
        assert_eq!(store.requeue_changed_refreshes(paths).unwrap(), 1);
        let row = job(store, &old);
        assert_eq!(row["status"], "canceled");
        assert!(row["error"].as_str().unwrap().contains("was changed"));
        forget_pacing(store, paths, Provider::Youtube);
        let work = claim_any(store, paths, Provider::Youtube, true).expect("the renewed check");
        assert_ne!(work.id, old);
        assert_eq!(store.requeue_changed_refreshes(paths).unwrap(), 0);
        store.cancel_trial_work(&work.id).unwrap();

        // A migrated Instagram refresh without a ticket neither runs nor holds the lane.
        let instagram = subscription(store, paths, Provider::Instagram, "followed");
        let migrated = Uuid::new_v4().to_string();
        store.query("CREATE type::record('job',$id) SET vv_id=$id, vv_sqlite_rowid=7, type='instagram_subscription_refresh_v1',
                status='queued', track='instagram_recurring', lane='recurring', attempt_no=1, created_at_ms=1, params_json=$params RETURN NONE;",
            json!({"id":migrated,"params":json!({"subscription_id":instagram}).to_string()})).unwrap();
        meta(store, "antibot_instagram_last_enum_dispatch_ms", "0");
        store.queue_due_provider_refresh(Provider::Instagram, Some(paths)).unwrap();
        assert_eq!(pending_refreshes(store, Provider::Instagram), 2, "only ticketed refreshes are pending");
        store.desktop_prepare_legacy_queue_admission(paths).unwrap();
        let row = job(store, &migrated);
        assert_eq!(row["status"], "canceled");
        assert!(row["error"].as_str().unwrap().starts_with("[refresh-replaced]"));
        assert_eq!(pending_refreshes(store, Provider::Instagram), 1, "the native one stays");

        // A migrated YouTube refresh whose subscription changed is canceled with the reason.
        let stale = Uuid::new_v4().to_string();
        store.query("CREATE type::record('job',$id) SET vv_id=$id, vv_sqlite_rowid=8, type='youtube_subscription_refresh_v1',
                status='queued', track='youtube_recurring', lane='recurring', attempt_no=1, created_at_ms=1, params_json=$params RETURN NONE;",
            json!({"id":stale,"params":json!({"subscription_id":id,"source_page_url":"https://www.youtube.com/@before/videos"}).to_string()})).unwrap();
        store.desktop_prepare_legacy_youtube_refreshes().unwrap();
        assert_eq!(job(store, &stale)["status"], "canceled");

        // A subscription that named a browser in an earlier version does not use it: its check
        // needs the session saved from the sign-in window, and waits for it without holding others.
        let browser = subscription(store, paths, Provider::Youtube, "browser");
        set_source(store, Provider::Youtube, &browser, json!({"use_browser_cookies":1,"browser_cookie_source":"firefox"}));
        let job_id = store.enqueue_provider_refresh_for_test(paths, Provider::Youtube, &browser);
        let other = subscription(store, paths, Provider::Youtube, "guest");
        let guest = store.enqueue_provider_refresh_for_test(paths, Provider::Youtube, &other);
        forget_pacing(store, paths, Provider::Youtube);
        assert_eq!(claim_any(store, paths, Provider::Youtube, true).expect("the guest refresh is claimed").id, guest);
        store.cancel_trial_work(&guest).unwrap();
        forget_pacing(store, paths, Provider::Youtube);
        assert!(claim_any(store, paths, Provider::Youtube, true).is_none(), "no session is saved");
        // Signed in through the window: the check runs on that session.
        crate::config::save_youtube_auth_config(paths, &crate::config::YoutubeAuthConfig {
            netscape_cookie_json: Some(r#"[{"domain":".youtube.com","name":"SID","value":"k7-session"}]"#.into()),
            ..Default::default()
        }).unwrap();
        let session = crate::jobs::surreal_youtube_saved_session(paths).unwrap().expect("saved session");
        forget_pacing(store, paths, Provider::Youtube);
        let work = claim_any(store, paths, Provider::Youtube, true).expect("the refresh is claimed on the saved session");
        assert_eq!((work.id.as_str(), work.youtube_session.as_deref()), (job_id.as_str(), Some(session.as_str())));
        assert!(work.legacy_youtube_refresh.as_ref().unwrap().requires_session);
        assert!(work.policy_scope.as_ref().unwrap().fingerprint.starts_with("cookie:"));
    });
}

fn library_file(store: &SurrealTrial, id: &str, url: &str, path: &Path) {
    store.query(
        "CREATE type::record('library_item',$id) SET vv_id=$id, title=$id, source_type='url_direct', source_uri=string::slice($url,1),
            media_path=string::slice($path,1), duration_ms=1, width=1, height=1, container='mkv', video_codec='h264', audio_codec='aac',
            thumbnail_path=NULL, file_status='available', created_at_ms=1 RETURN NONE;",
        json!({"id":id,"url":format!("~{url}"),"path":format!("~{}", path.to_string_lossy())}),
    ).unwrap();
}

fn status_of(store: &SurrealTrial, id: &str) -> String {
    one(store, "SELECT VALUE file_status FROM ONLY type::record('library_item',$id);", json!({"id":id})).as_str().unwrap().to_owned()
}

/// Neither a single request, nor a refresh of a subscription that lists it, queues this video.
fn never_downloaded(store: &SurrealTrial, paths: &AppPaths, subscription: &str, url: &str) {
    assert_ne!(store.enqueue_desktop_video_urls(vec![url.into()]).unwrap()["results"][0]["status"], "queued", "{url}");
    store.enqueue_provider_refresh_for_test(paths, Provider::Youtube, subscription);
    forget_pacing(store, paths, Provider::Youtube);
    let work = store.claim_trial_work(&[Provider::Youtube.refresh_kind()], &["youtube_recurring"], Some(paths)).unwrap().unwrap();
    let preset = crate::jobs::copied_youtube_refresh_preset(paths, work.legacy_youtube_refresh.as_ref().unwrap()).unwrap();
    store.finish_provider_index(&work, Provider::Youtube, &[(url.into(), Some("video".into()), Some(now_ms()))], Some(&preset), paths).unwrap();
    assert!(queued_downloads(store, Provider::Youtube).is_empty(), "{url}");
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k10_an_interrupted_delete_never_leads_to_a_redownload_or_a_false_record() {
    with_store(|store, paths, root| {
        prepare(store);
        retries_ready(store, paths);
        let media = root.join("media");
        std::fs::create_dir_all(&media).unwrap();
        let subscription = subscription(store, paths, Provider::Youtube, "lists_them");
        // Records known only by an address that is not the canonical one, as old records are.
        let video = |id: &str| format!("https://youtu.be/{id}");
        let canonical = |id: &str| format!("https://www.youtube.com/watch?v={id}");
        let file = |name: &str| {
            let path = media.join(name);
            std::fs::write(&path, b"x").unwrap();
            path
        };
        // 1. Stopped after the reservation, before the file was removed.
        let kept = file("kept.mkv");
        library_file(store, "kept", &video("k10video001"), &kept);
        store.reserve_delete_for_crash_test("kept", &kept.to_string_lossy(), &video("k10video001"));
        assert_eq!(status_of(store, "kept"), "delete_pending", "the record claims no deletion");
        never_downloaded(store, paths, &subscription, &canonical("k10video001"));
        // 2. Stopped after the file was removed, before the deletion was recorded.
        let gone = file("gone.mkv");
        library_file(store, "gone", &video("k10video002"), &gone);
        store.reserve_delete_for_crash_test("gone", &gone.to_string_lossy(), &video("k10video002"));
        std::fs::remove_file(&gone).unwrap();
        never_downloaded(store, paths, &subscription, &canonical("k10video002"));
        // 3. Storage that does not answer: an existing folder is required above the file.
        library_file(store, "offline", &video("k10video003"), &root.join("offline_share").join("folder").join("video.mkv"));
        store.reserve_delete_for_crash_test("offline", &root.join("offline_share").join("folder").join("video.mkv").to_string_lossy(), &video("k10video003"));

        let settled = store.reconcile_pending_deletes(paths, &mut String::new()).unwrap();
        assert_eq!((settled.recorded, settled.released, settled.waiting), (1, 1, 1), "{settled:?}");
        assert_eq!((status_of(store, "kept"), status_of(store, "gone"), status_of(store, "offline")),
            ("available".into(), "operator_deleted".into(), "delete_pending".into()));
        assert!(kept.is_file(), "settling deletes nothing");
        assert_eq!(one(store, "SELECT VALUE item_id FROM library_removal_history;", json!({})), json!(["gone"]));
        for id in ["k10video001", "k10video002", "k10video003"] {
            never_downloaded(store, paths, &subscription, &canonical(id));
        }
        assert_eq!(store.reconcile_pending_deletes(paths, &mut String::new()).unwrap().waiting, 1, "looked at again while storage is away");

        // A whole permanent delete of such a record, and what it leaves behind.
        let whole = file("whole.mkv");
        let neighbour = file("neighbour.mkv");
        library_file(store, "whole", &video("k10video004"), &whole);
        let plan = store.desktop_library_delete_plan(paths, &["whole".into(), "missing".into()]).unwrap();
        assert_eq!((plan.requested, plan.local, plan.network.len(), plan.unknown), (2, 1, 0, vec!["missing".to_owned()]));
        let receipt = store.desktop_delete_library_files(paths, &["whole".into()], "permanent", &[]).unwrap();
        assert_eq!((receipt.deleted, receipt.failed), (1, 0), "{:?}", receipt.results);
        assert!(!whole.exists() && neighbour.is_file());
        never_downloaded(store, paths, &subscription, &canonical("k10video004"));
        // Also when its record is removed later: the removal stays.
        assert!(store.desktop_remove_canonical_library_record("whole").unwrap());
        never_downloaded(store, paths, &subscription, &canonical("k10video004"));
        // Storage that does not answer: nothing is deleted and nothing is marked.
        library_file(store, "away", &video("k10video005"), &root.join("offline_share").join("folder").join("other.mkv"));
        let receipt = store.desktop_delete_library_files(paths, &["away".into()], "permanent", &["away".into()]).unwrap();
        assert_eq!((receipt.deleted, receipt.failed, status_of(store, "away").as_str()), (0, 1, "available"), "{:?}", receipt.results);
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k5_only_a_restart_or_adding_the_same_source_again_ends_a_stop() {
    with_store(|store, paths, _| {
        prepare(store);
        retries_ready(store, paths);
        let image_request = |url: &str, id: Option<&str>| serde_json::from_value(json!({
            "id":id,"title":"images","source_url":url,"active":true})).unwrap();
        let image = store.desktop_upsert_image_subscription(image_request("https://example.org/gallery", None)).unwrap().id;
        let stopped_of = |lane: &str, id: &str| one(store, "SELECT VALUE stopped_at_ms FROM ONLY type::record($table,$id);",
            json!({"table":format!("{lane}_subscription"),"id":id}));
        for (lane, provider, respelled) in [
            ("youtube", Some(Provider::Youtube), "https://m.youtube.com/@FOLLOWED/videos/"),
            ("instagram", Some(Provider::Instagram), "https://instagram.com/Followed"),
            ("tiktok", Some(Provider::Tiktok), "https://m.tiktok.com/@Followed?lang=en"),
            ("image", None, "http://www.example.org/gallery/#top"),
        ] {
            let id = match provider {
                Some(provider) => subscription(store, paths, provider, "followed"),
                None => image.clone(),
            };
            let removed = provider.map(|provider| {
                queue_recurring(store, paths, provider, &id, 900, 1);
                let media = discovered(store, provider, &id, false)[0].0.clone();
                assert_eq!(exclude(store, provider, &id, &media), "removed");
                media
            });
            // A check that runs when the stop comes.
            let running = provider.map(|provider| {
                store.enqueue_provider_refresh_for_test(paths, provider, &id);
                forget_pacing(store, paths, provider);
                store.claim_trial_work(&[provider.refresh_kind()], &[&format!("{lane}_recurring")], Some(paths)).unwrap().unwrap()
            });
            store.desktop_set_subscription_stopped(lane, &id, true, "operator").unwrap();
            let still = |event: &str| assert!(stopped_of(lane, &id).is_number(), "{lane}: {event}");
            if let (Some(provider), Some(work)) = (provider, &running) {
                let preset = work.legacy_youtube_refresh.as_ref()
                    .map(|plan| crate::jobs::copied_youtube_refresh_preset(paths, plan).unwrap());
                store.finish_provider_index(work, provider, &[], preset.as_ref(), paths).unwrap();
                assert_eq!(job(store, &work.id)["status"], "succeeded", "{lane}: running work finishes");
                still("its own running check");
            }
            // A start of the application, with everything it repairs and schedules.
            store.prepare_desktop_worker_queue().unwrap();
            store.begin_desktop_run().unwrap();
            let mut start = crate::surreal_desktop_retry_schedule::StartRetries::new();
            start.tick(store, paths).unwrap();
            store.reconcile_held_jobs("").unwrap();
            store.requeue_changed_refreshes(paths).unwrap();
            store.notice_changed_credentials(paths, now_ms()).unwrap();
            still("application start");
            match provider {
                Some(provider) => {
                    store.desktop_enqueue_provider_subscriptions(paths, lane, true, None).unwrap();
                    still("refresh all");
                    meta(store, "antibot_instagram_last_enum_dispatch_ms", "0");
                    store.queue_due_provider_refresh(provider, Some(paths)).unwrap();
                    still("schedule");
                    assert!(store.desktop_enqueue_provider_subscription(paths, lane, &id, false).is_err(), "{lane}: one check, also by an agent");
                    save_subscription(store, paths, provider, Some(&id), "followed", true);
                    still("settings edit");
                    let failed = queued_downloads(store, provider).into_iter().next();
                    if let Some(job_id) = failed {
                        set_job(store, &job_id, json!({"status":"failed"}));
                        let _ = store.desktop_retry_job(paths, &job_id);
                        still("retry");
                        assert!(claim_download(store, paths, provider).is_none());
                        let batch = job(store, &job_id)["batch_id"].as_str().unwrap().to_owned();
                        let _ = store.desktop_retry_failed_jobs_for_batch(paths, &batch);
                        store.auto_retry_pass(paths, now_ms()).unwrap();
                        still("batch retry");
                    }
                }
                None => {
                    store.desktop_enqueue_due_image_subscriptions(None).unwrap();
                    assert!(store.desktop_enqueue_image_subscription(&id, None).is_err());
                    store.desktop_upsert_image_subscription(image_request("https://example.org/gallery", Some(&id))).unwrap();
                    still("settings edit");
                }
            }
            if lane == "youtube" {
                let file = paths.base_dir.join("import.json");
                std::fs::write(&file, json!({"schema_version":1,"exported_at_ms":1,"app":"VoxVulgi","subscriptions":[{
                    "title":"followed","source_url":"https://www.youtube.com/@followed/videos","folder_map":null,
                    "output_dir_override":null,"use_browser_cookies":false,"active":true,"source_status":"normal"}]}).to_string()).unwrap();
                let imported = store.desktop_import_youtube_subscriptions_json(&file).unwrap();
                assert_eq!((imported.inserted, imported.updated), (0, 1));
                still("subscription import");
            }
            assert!(stopped_of(lane, &id).is_number());

            // Adding it again, spelled differently, restarts the same row; nothing is duplicated.
            let table = format!("{lane}_subscription");
            let rows = || one(store, &format!("RETURN array::len(SELECT VALUE vv_id FROM {table});"), json!({}));
            let before = rows();
            let again = match lane {
                "youtube" => {
                    let result = store.desktop_save_youtube_subscription(paths, serde_json::from_value(json!({
                        "title":"again","source_url":respelled,"active":true,"use_browser_cookies":false})).unwrap(), true).unwrap();
                    assert_eq!(serde_json::to_value(&result.disposition).unwrap(), "restarted");
                    result.subscription.id
                }
                "instagram" => store.desktop_save_instagram_subscription(paths, serde_json::from_value(json!({
                    "title":"again","source_url":respelled,"active":true,"use_browser_cookies":false})).unwrap(), true).unwrap().id,
                "tiktok" => store.desktop_save_tiktok_subscription(serde_json::from_value(json!({
                    "title":"again","source_url":respelled,"active":true})).unwrap(), true).unwrap().id,
                _ => store.desktop_upsert_image_subscription(image_request(respelled, None)).unwrap().id,
            };
            assert_eq!((again.as_str(), rows()), (id.as_str(), before), "{lane}");
            let row = one(store, "SELECT * FROM ONLY type::record($table,$id);", json!({"table":table,"id":id}));
            assert!(row["stopped_at_ms"].is_null() && row["active"] == 1 && row["resumed_by"] == "added_again", "{lane} {row}");
            if let (Some(provider), Some(media)) = (provider, &removed) {
                assert_eq!(discovered(store, provider, &id, true)[0].0, *media, "what was removed stays removed");
            }
            // Adding it once more changes nothing.
            if lane == "youtube" {
                let result = store.desktop_save_youtube_subscription(paths, serde_json::from_value(json!({
                    "title":"again","source_url":respelled,"active":true,"use_browser_cookies":false})).unwrap(), true).unwrap();
                assert_eq!(serde_json::to_value(&result.disposition).unwrap(), "already_known");
            }
        }
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k5_what_was_switched_off_before_is_stopped_and_every_other_pause_ends_at_a_start() {
    with_store(|store, paths, _| {
        prepare(store);
        retries_ready(store, paths);
        // As earlier builds left them: no stop is recorded.
        let off: Vec<(Provider, String)> = Provider::ALL.into_iter().map(|provider| {
            let id = subscription(store, paths, provider, "switched_off");
            set_source(store, provider, &id, json!({"active":0,"hold_reason":if provider == Provider::Tiktok { json!("Archived by operator") } else { Value::Null }}));
            (provider, id)
        }).collect();
        let deleted = subscription(store, paths, Provider::Youtube, "deleted");
        set_source(store, Provider::Youtube, &deleted, json!({"source_status":"deleted","active":1}));
        let gone = subscription(store, paths, Provider::Youtube, "confirmed_404");
        set_source(store, Provider::Youtube, &gone, json!({"source_status":"unavailable","source_status_change_source":"refresh_404"}));
        let waiting: Vec<String> = (0..5).map(|index| {
            let id = subscription(store, paths, Provider::Tiktok, &format!("waiting{index}"));
            set_source(store, Provider::Tiktok, &id, json!({"retry_kind":if index < 3 { "soon" } else { "local" },"consecutive_failures":3,
                "last_queued_at_ms":now_ms(),"next_allowed_refresh_at_ms":now_ms() + 5 * HOUR}));
            id
        }).collect();
        meta(store, "jobs_recurring_paused", "1");
        meta(store, "jobs_queue_paused", "1");
        let wait = now_ms() + 3 * HOUR;
        store.query(
            "UPSERT downloader_policy_state:gate SET provider='tiktok', operation='provider_gate', auth_fingerprint='provider',
                runtime_epoch='provider', mode='cooldown', reason_class='blocked', next_eligible_probe_at_ms=$due, version=1 RETURN NONE;",
            json!({"due":wait})).unwrap();

        assert_eq!(store.begin_desktop_run().unwrap(), 4);
        assert_eq!(store.begin_desktop_run().unwrap(), 0, "once");
        for (provider, id) in &off {
            let row = source(store, *provider, id);
            assert!(row["stopped_at_ms"].is_number());
            assert_eq!((row["stopped_by"].as_str(), row["active"].as_i64()), (Some("existing_setting"), Some(0)), "original values stay");
        }
        assert_eq!(source(store, Provider::Youtube, &deleted)["source_status"], "deleted");
        assert!(source(store, Provider::Youtube, &gone)["stopped_at_ms"].is_null(), "a confirmed 404 is a pause");
        assert!(!store.desktop_recurring_paused().unwrap(), "the recurring pause ends at a start");
        assert!(store.desktop_queue_control().unwrap().paused, "the queue pause of the operator does not");
        assert_eq!(store.provider_waits(now_ms()).unwrap(), [(Provider::Tiktok, wait)], "a provider wait is not shortened");
        let mut start = crate::surreal_desktop_retry_schedule::StartRetries::new();
        start.tick(store, paths).unwrap();
        let due = |id: &str| source(store, Provider::Tiktok, id)["next_allowed_refresh_at_ms"].as_i64().unwrap();
        assert!(waiting.iter().all(|id| (now_ms() + MINUTE..=now_ms() + 5 * MINUTE).contains(&due(id))));
        // Due, they enter one per scheduler pass.
        meta(store, "jobs_queue_paused", "0");
        for id in &waiting { set_source(store, Provider::Tiktok, id, json!({"next_allowed_refresh_at_ms":now_ms() - 1})); }
        for pass in 1..=3 {
            store.queue_due_provider_refresh(Provider::Tiktok, Some(paths)).unwrap();
            assert_eq!(pending_refreshes(store, Provider::Tiktok), pass);
        }
        assert!(claim_any(store, paths, Provider::Tiktok, true).is_none(), "behind the provider wait");
        // Marked deleted before: a restart undoes it, with the same row.
        let receipt = store.desktop_set_subscription_stopped("youtube", &deleted, false, "operator").unwrap();
        assert!(receipt.changed);
        let row = source(store, Provider::Youtube, &deleted);
        assert_eq!((row["source_status"].as_str(), row["active"].as_i64()), (Some("normal"), Some(1)));
        // An edit that switches a running subscription off stops it.
        save_subscription(store, paths, Provider::Youtube, Some(&deleted), "deleted", false);
        assert_eq!(source(store, Provider::Youtube, &deleted)["stopped_by"], "operator");
    });
}
