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
use crate::surreal_lost_behaviour_store_tests::{pinned_server, with_native_store};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_providers::Provider;
use crate::surreal_trial_work_store::{now_ms, ProviderOutcome, TrialWork};

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;

/// Runs the scenario on a new store: the pinned server in memory, which answers within seconds,
/// or with `VOXVULGI_STORE_TESTS_NATIVE` set the installed-layout profile on disk.
fn with_store(scenario: impl FnOnce(&SurrealTrial, &AppPaths, &Path)) {
    use std::os::windows::process::CommandExt;
    if std::env::var_os("VOXVULGI_STORE_TESTS_NATIVE").is_some() {
        return with_native_store(scenario);
    }
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
    struct Server(std::process::Child);
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let profile = root.join("profile");
    std::fs::create_dir_all(profile.join("config")).unwrap();
    let paths = AppPaths::installed(profile, root.join("local").join("runtime"), "0.0.0").unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let _server = Server(std::process::Command::new(pinned_server())
        .args(["start", "--user", "root", "--pass", "root", "--bind", &format!("127.0.0.1:{port}"), "memory"])
        .current_dir(&root).creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS)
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
        assert!(std::time::Instant::now() < deadline, "the in-memory server did not answer");
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    call("/sql", Some(&token), "text/plain",
        "DEFINE NAMESPACE voxvulgi_trial; USE NS voxvulgi_trial; DEFINE DATABASE copy;".into()).unwrap();
    let store = SurrealTrial::connect_for_store_test(port, token, Uuid::new_v4().simple().to_string()).unwrap();
    let seed = crate::surreal_desktop_bootstrap::NativeProfileSeed::for_paths(&paths).unwrap();
    crate::surreal_desktop_bootstrap::apply(&store, &seed).unwrap();
    scenario(&store, &paths, &root);
}

fn prepare(store: &SurrealTrial) {
    store.prepare_trial_worker_queue().unwrap();
    store.prepare_trial_providers().unwrap();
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
        store.finish_provider_refresh_failure(paths, &canary, Provider::Tiktok, "TikTok is requiring login for access").unwrap();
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
