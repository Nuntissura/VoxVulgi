//! WP-0354 K13: findings of the independent review, each against a real store.

use super::*;

fn fail_next(store: &SurrealTrial, paths: &AppPaths, track: &str, error: &str) -> String {
    for provider in Provider::ALL { forget_pacing(store, paths, provider); }
    let work = claim(store, paths, &[track]).unwrap_or_else(|| panic!("nothing to claim on {track}"));
    store.finish_trial_failure(&work, error, false).unwrap();
    work.id
}

fn next_try(store: &SurrealTrial, id: &str) -> i64 {
    job(store, id)["auto_retry_not_before_ms"].as_i64().unwrap_or_else(|| panic!("{id} has no next try"))
}

fn far(store: &SurrealTrial, id: &str, class: &str) {
    set_job(store, id, json!({"auto_retry_class":class,"auto_retry_not_before_ms":now_ms() + 100 * HOUR}));
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k13_h2_queued_jobs_that_cannot_run_do_not_hold_back_the_retries() {
    with_store(|store, paths, _| {
        prepare(store);
        retries_ready(store, paths);
        let failed = failed_youtube(store, paths, 1, "connection reset");
        make_due(store, &failed);
        // Far more than the limit: parked behind a stop, without a ticket, with a ticket of another attempt.
        let parked: Vec<String> = (10..25).map(|number| queue_youtube_single(store, number)).collect();
        for (index, id) in parked.iter().enumerate() {
            let sql = match index % 3 {
                0 => "UPDATE type::record('trial_worker_ticket',$id) SET held_dispatch_queue='standard', dispatch_queue='subscription_held' RETURN NONE;
                      UPDATE type::record('job',$id) SET wait_reason='subscription_stopped' RETURN NONE;",
                1 => "DELETE type::record('trial_worker_ticket',$id) RETURN NONE;",
                _ => "UPDATE type::record('trial_worker_ticket',$id) SET attempt_no=9 RETURN NONE;",
            };
            store.query(sql, json!({"id":id})).unwrap();
        }
        assert_eq!(pass(store, paths), [failed.clone()], "none of them can run");
        store.cancel_trial_work(&failed).unwrap();
        // Five that can run do hold it back.
        let again = failed_youtube(store, paths, 2, "connection reset");
        for number in 30..35 { queue_youtube_single(store, number); }
        make_due(store, &again);
        next_minute(store);
        assert!(pass(store, paths).is_empty());
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k13_h5_a_reopened_subscription_download_runs_without_the_check_and_the_sign_in_copy_it_came_from() {
    with_store(|store, paths, _| {
        prepare(store);
        retries_ready(store, paths);
        let id = subscription(store, paths, Provider::Youtube, "source");
        let purge_parent = |job_id: &str| store.query(
            "DELETE type::record('job', type::record('job',$id).batch_id) RETURN NONE;", json!({"id":job_id})).unwrap();
        // The check that found the video was purged.
        queue_recurring(store, paths, Provider::Youtube, &id, 1, 1);
        let first = fail_next(store, paths, "youtube_recurring", "connection reset");
        purge_parent(&first);
        make_due(store, &first);
        assert_eq!(pass(store, paths), [first.clone()]);
        assert_eq!(claim_download(store, paths, Provider::Youtube).expect("claimable without its check").id, first);
        store.cancel_trial_work(&first).unwrap();

        // It took its sign-in from the check, and that copy is gone.
        queue_recurring(store, paths, Provider::Youtube, &id, 2, 1);
        let second = fail_next(store, paths, "youtube_recurring", "connection reset");
        let inherits = |job_id: &str| store.query(
            "UPDATE type::record('trial_worker_ticket',$id) SET dispatch_queue='copied_recurring_inherited',
                copied_recurring=object::extend(copied_recurring, {requires_session:true,
                    inherited_refresh_credential:{parent_attempt:1, digest:$digest}}) RETURN NONE;",
            json!({"id":job_id,"digest":"a".repeat(64)})).unwrap();
        inherits(&second);
        purge_parent(&second);
        make_due(store, &second);
        next_minute(store);
        assert!(pass(store, paths).is_empty(), "no sign-in is saved");
        let row = job(store, &second);
        assert_eq!((row["status"].as_str(), row["wait_reason"].as_str()), (Some("failed"), Some("sign_in_needed")), "it says why");
        assert!((now_ms() + 5 * HOUR..=now_ms() + 7 * HOUR).contains(&next_try(store, &second)), "and when");
        let refused = store.desktop_retry_job(paths, &second).unwrap_err();
        assert!(refused.contains("needs a YouTube sign-in"), "{refused}");
        // A browser is named for it: it runs on its own session, not on the copy.
        let mut params: Value = serde_json::from_str(job(store, &second)["params_json"].as_str().unwrap()).unwrap();
        params["use_browser_cookies"] = json!(true);
        params["browser_cookie_source"] = json!("firefox");
        set_job(store, &second, json!({"params_json":params.to_string()}));
        store.query("UPDATE type::record('trial_worker_ticket',$id) SET copied_destination_sha256=$digest RETURN NONE;", json!({
            "id":second,"digest":crate::surreal_copy_destination::copied_destination_binding(&params.to_string(), 1).unwrap()})).unwrap();
        make_due(store, &second);
        next_minute(store);
        assert_eq!(pass(store, paths), [second.clone()]);
        let row = job(store, &second);
        assert!(row["wait_reason"].is_null());
        let work = claim_download(store, paths, Provider::Youtube).expect("claimable on its own session");
        assert_eq!((work.id.as_str(), work.youtube_browser.as_deref()), (second.as_str(), Some("firefox")));
        store.cancel_trial_work(&second).unwrap();

        // The history purge keeps the check of a download that is tried again.
        queue_recurring(store, paths, Provider::Youtube, &id, 3, 1);
        let third = fail_next(store, paths, "youtube_recurring", "connection reset");
        let parent = job(store, &third)["batch_id"].as_str().unwrap().to_owned();
        store.prepare_desktop_localization_runs().unwrap();
        store.query("UPDATE job SET created_at_ms=1 RETURN NONE;", json!({})).unwrap();
        store.desktop_purge_terminal_job_history(paths, 1, true, false).unwrap();
        assert!(!job(store, &parent).is_null() && !job(store, &third).is_null());
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k13_m1_tiktok_and_the_retries_of_a_start_wait_for_the_ytdlp_check() {
    use crate::provider_start_gate::{expect_startup_checks, HelperVerification, ToolUpdateCheck};
    with_store(|store, paths, _| {
        prepare(store);
        retries_ready(store, paths);
        queue_tiktok(store, 1);
        queue_youtube_single(store, 1);
        let id = subscription(store, paths, Provider::Instagram, "soon");
        set_source(store, Provider::Instagram, &id, json!({"retry_kind":"soon","consecutive_failures":2,"next_allowed_refresh_at_ms":now_ms() + 5 * HOUR}));
        let due = || source(store, Provider::Instagram, &id)["next_allowed_refresh_at_ms"].as_i64().unwrap();
        expect_startup_checks(paths);
        let mut start = crate::surreal_desktop_retry_schedule::StartRetries::new();
        start.tick(store, paths).unwrap();
        assert!(claim_any(store, paths, Provider::Tiktok, false).is_none());
        assert!(due() > now_ms() + 4 * HOUR, "the retries of a start wait for the yt-dlp check");
        drop(HelperVerification::begin(paths));
        assert!(claim(store, paths, &["youtube_single"]).is_none(), "YouTube waits for both");
        assert!(claim_any(store, paths, Provider::Tiktok, false).is_none());
        drop(ToolUpdateCheck::begin(paths));
        start.tick(store, paths).unwrap();
        assert!(due() <= now_ms() + 5 * MINUTE);
        assert!(claim(store, paths, &["youtube_single"]).is_some());
        assert!(claim_any(store, paths, Provider::Tiktok, false).is_some());
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k13_m3_a_start_makes_network_and_local_failures_due_and_nothing_else() {
    with_store(|store, paths, _| {
        prepare(store);
        retries_ready(store, paths);
        let kinds = ["soon", "soon", "soon", "local", "unavailable", "sign_in", "blocked"];
        let failed: Vec<String> = kinds.iter().enumerate().map(|(number, class)| {
            let id = failed_youtube(store, paths, number + 1, "connection reset");
            far(store, &id, class);
            id
        }).collect();
        let before = now_ms();
        let at = std::time::Instant::now();
        crate::surreal_desktop_auto_retry::AutoRetry::starting_at(at).tick(store, paths, at).unwrap();
        let due: Vec<i64> = failed.iter().map(|id| next_try(store, id) - before).collect();
        for (class, due) in kinds.iter().zip(&due) {
            let soon = (2 * MINUTE..=10 * MINUTE).contains(due);
            assert_eq!(soon, matches!(*class, "soon" | "local"), "{class}: {due}");
        }
        let mut staggered = due[..3].to_vec();
        staggered.sort_unstable();
        assert!(staggered.windows(2).all(|pair| pair[1] - pair[0] > 0) && staggered[2] - staggered[0] > 30_000, "one after the other: {staggered:?}");
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k13_m4_what_can_work_again_goes_before_what_is_gone_and_gone_videos_have_a_small_budget() {
    with_store(|store, paths, _| {
        prepare(store);
        retries_ready(store, paths);
        // Gone videos that have been due for long, in front of one network failure.
        let gone: Vec<String> = (1..=30).map(|number| {
            let id = failed_youtube(store, paths, number, "Private video");
            set_job(store, &id, json!({"auto_retry_not_before_ms":1}));
            id
        }).collect();
        let local = failed_youtube(store, paths, 40, "connection reset");
        make_due(store, &local);
        assert_eq!(pass(store, paths), [local.clone()]);
        store.cancel_trial_work(&local).unwrap();
        next_minute(store);
        let first = pass(store, paths);
        assert!(first.len() == 1 && gone.contains(&first[0]), "then one that is gone");
        store.cancel_trial_work(&first[0]).unwrap();
        // Their budget of the day is used; the others' is not.
        meta(store, "auto_retry_day_unavailable_youtube", &format!("{}:20", now_ms().div_euclid(24 * HOUR)));
        next_minute(store);
        assert!(pass(store, paths).is_empty());
        let other = failed_youtube(store, paths, 41, "connection reset");
        make_due(store, &other);
        assert_eq!(pass(store, paths), [other.clone()]);
        store.cancel_trial_work(&other).unwrap();
        // The other way round: the day's budget of the rest is used, a gone one may still be asked about.
        meta(store, "auto_retry_day_unavailable_youtube", "0:0");
        meta(store, "auto_retry_day_youtube", &format!("{}:200", now_ms().div_euclid(24 * HOUR)));
        next_minute(store);
        assert_eq!(pass(store, paths).len(), 1);
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k13_m5_allowed_again_a_running_subscription_downloads_it() {
    with_store(|store, paths, _| {
        prepare(store);
        retries_ready(store, paths);
        for provider in Provider::ALL {
            let name = provider.name();
            let id = subscription(store, paths, provider, "lists_it");
            let jobs = queue_recurring(store, paths, provider, &id, 500, 2);
            let url = |job_id: &str| serde_json::from_str::<Value>(job(store, job_id)["params_json"].as_str().unwrap()).unwrap()["url"].as_str().unwrap().to_owned();
            let media = |job_id: &str| crate::library::canonical_media_source(&url(job_id)).unwrap().media_id;
            let (canceled, stopped) = (&jobs[0], &jobs[1]);
            assert_eq!(exclude(store, provider, &id, &media(canceled)), "removed", "{name}");
            assert_eq!(job(store, canceled)["status"], "canceled", "{name}");
            assert!(store.desktop_allow_downloads_again(paths, &url(canceled)).unwrap());
            assert_eq!(job(store, canceled)["status"], "queued", "{name}: the refresh would never queue a video that has a job");
            assert_eq!(claim_download(store, paths, provider).expect("it runs").id, *canceled, "{name}");
            store.cancel_trial_work(canceled).unwrap();
            // A video that was downloaded, whose record the operator removed, and allowed again.
            store.query("UPDATE type::record('job',$id) SET status='succeeded' RETURN NONE;", json!({"id":canceled})).unwrap();
            assert_eq!(exclude(store, provider, &id, &media(canceled)), "removed", "{name}");
            assert!(store.desktop_allow_downloads_again(paths, &url(canceled)).unwrap());
            assert_eq!(job(store, canceled)["status"], "queued", "{name}: downloaded before");
            store.cancel_trial_work(canceled).unwrap();
            // No running subscription lists it: allowed, not downloaded.
            assert_eq!(exclude(store, provider, &id, &media(stopped)), "removed", "{name}");
            store.desktop_set_subscription_stopped(name, &id, true, "operator").unwrap();
            assert!(store.desktop_allow_downloads_again(paths, &url(stopped)).unwrap());
            assert_eq!(job(store, stopped)["status"], "canceled", "{name}: stopped");
        }
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k13_l2_parked_work_is_released_by_its_own_subscription_and_video() {
    with_store(|store, paths, _| {
        prepare(store);
        retries_ready(store, paths);
        let provider = Provider::Youtube;
        let first = subscription(store, paths, provider, "first");
        let second = subscription(store, paths, provider, "second");
        let jobs = queue_recurring(store, paths, provider, &first, 1, 3);
        store.desktop_set_subscription_stopped("youtube", &first, true, "operator").unwrap();
        // One parked row that cannot be read stands in front of the others.
        let unreadable = jobs.iter().min().unwrap();
        store.query("UPDATE type::record('trial_worker_ticket',$id) SET held_provider='unknown' RETURN NONE;", json!({"id":unreadable})).unwrap();
        // Another running subscription lists exactly one of them.
        let listed = jobs.iter().max().unwrap();
        let url = serde_json::from_str::<Value>(job(store, listed)["params_json"].as_str().unwrap()).unwrap()["url"].as_str().unwrap().to_owned();
        let media = crate::library::canonical_media_source(&url).unwrap().media_id;
        store.query("CREATE media_source_membership:other SET service='youtube', media_id=$media, source_subscription_id=$id RETURN NONE;",
            json!({"media":media,"id":second})).unwrap();
        store.reconcile_held_jobs("").unwrap();
        let waits: Vec<bool> = jobs.iter().map(|id| job(store, id)["wait_reason"].is_string()).collect();
        for (id, waits) in jobs.iter().zip(waits) {
            assert_eq!(!waits, id == listed, "{id}");
        }
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k13_l5_l6_l7_first_image_wait_skipped_sources_and_a_wrong_clock() {
    with_store(|store, paths, _| {
        prepare(store);
        retries_ready(store, paths);
        // L5: the first failed check of an image source waits five minutes, the second ten.
        let image = store.desktop_upsert_image_subscription(serde_json::from_value(json!({
            "title":"images","source_url":"https://example.org/gallery","active":true})).unwrap()).unwrap().id;
        for minutes in [5, 10] {
            store.desktop_enqueue_image_subscription(&image, None).unwrap();
            let work = store.claim_trial_work(&["download_image_batch"], &["image_archive"], Some(paths)).unwrap().unwrap();
            let before = now_ms();
            store.finish_trial_failure(&work, "connection reset", false).unwrap();
            let next = store.desktop_image_subscription(&image).unwrap().unwrap().next_allowed_refresh_at_ms.unwrap();
            assert!((before + minutes * MINUTE..=now_ms() + minutes * MINUTE).contains(&next), "{minutes}: {}", (next - before) / MINUTE);
        }
        // L6: a source whose saved settings cannot be used says so and is looked at again.
        let id = subscription(store, paths, Provider::Youtube, "bad_folder");
        set_source(store, Provider::Youtube, &id, json!({"output_dir_override":"..\\outside"}));
        store.queue_due_provider_refresh(Provider::Youtube, Some(paths)).unwrap();
        let row = source(store, Provider::Youtube, &id);
        assert!(row["attention_reason"].as_str().is_some_and(|reason| reason.contains("output folder")), "{row}");
        assert!(row["next_allowed_refresh_at_ms"].as_i64().unwrap() > now_ms());
        let id = subscription(store, paths, Provider::Tiktok, "bad_address");
        set_source(store, Provider::Tiktok, &id, json!({"source_url":"https://www.tiktok.com/explore/x/y"}));
        store.queue_due_provider_refresh(Provider::Tiktok, Some(paths)).unwrap();
        let row = source(store, Provider::Tiktok, &id);
        assert!(row["attention_reason"].as_str().is_some_and(|reason| reason.contains("address")), "{row}");
        // Repaired, it is checked at that look.
        set_source(store, Provider::Tiktok, &id, json!({"source_url":"https://www.tiktok.com/@bad_address","next_allowed_refresh_at_ms":1}));
        store.queue_due_provider_refresh(Provider::Tiktok, Some(paths)).unwrap();
        assert_eq!(pending_refreshes(store, Provider::Tiktok), 1);

        // L7: times from a clock that was years ahead.
        let years = now_ms() + 24 * 365 * 5 * HOUR;
        set_source(store, Provider::Tiktok, &id, json!({"retry_kind":"soon","consecutive_failures":1,"next_allowed_refresh_at_ms":years}));
        store.query("UPSERT downloader_policy_state:gate SET provider='tiktok', operation='provider_gate', auth_fingerprint='provider',
            runtime_epoch='provider', mode='cooldown', reason_class='blocked', next_eligible_probe_at_ms=$due, version=1 RETURN NONE;
            UPSERT downloader_policy_state:youtube SET provider='youtube', operation='x', auth_fingerprint='anonymous',
            runtime_epoch='e', mode='cooldown', next_eligible_probe_at_ms=$due, version=1 RETURN NONE;", json!({"due":years})).unwrap();
        let failed = failed_youtube_after_wait(store, paths);
        set_job(store, &failed, json!({"auto_retry_not_before_ms":years}));
        store.cap_stored_waits(now_ms()).unwrap();
        store.cap_auto_retries(now_ms()).unwrap();
        assert!(source(store, Provider::Tiktok, &id)["next_allowed_refresh_at_ms"].as_i64().unwrap() <= now_ms() + 6 * HOUR);
        assert!(latest_wait(store) <= now_ms() + 24 * HOUR);
        assert!(next_try(store, &failed) <= now_ms() + 24 * 7 * HOUR + HOUR);
        // A real wait is not shortened.
        let real = now_ms() + 20 * HOUR;
        move_cooldowns(store, real);
        store.cap_stored_waits(now_ms()).unwrap();
        assert_eq!(one(store, "SELECT VALUE next_eligible_probe_at_ms FROM ONLY downloader_policy_state:gate;", json!({})), json!(real));
    });
}

/// A failed YouTube download of the direct lane's shape, independent of the YouTube wait above.
fn failed_youtube_after_wait(store: &SurrealTrial, paths: &AppPaths) -> String {
    store.query("UPDATE downloader_policy_state:youtube SET mode='normal' RETURN NONE;", json!({})).unwrap();
    let id = failed_youtube(store, paths, 90, "connection reset");
    store.query("UPDATE downloader_policy_state:youtube SET mode='cooldown' RETURN NONE;", json!({})).unwrap();
    id
}

#[test]
#[ignore = "starts the pinned SurrealDB server on disk; about two minutes"]
fn k13_m2_an_index_build_that_the_end_of_the_server_cut_off_is_built_again_before_it_is_read() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let wait_for = |store: &SurrealTrial, wanted: &str, seconds: u64| {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
        loop {
            let state = one(store, "INFO FOR INDEX idx_vv_job_auto_retry_kind ON job;", json!({}))["building"]["status"].as_str().unwrap_or_default().to_owned();
            if state == wanted { return; }
            assert!(std::time::Instant::now() < until, "still {state}");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    let counted = |store: &SurrealTrial| one(store,
        "RETURN array::len(SELECT VALUE id FROM job WITH INDEX idx_vv_job_auto_retry_kind WHERE auto_retry_provider='youtube' AND auto_retry_class='soon' AND auto_retry_not_before_ms > 0);",
        json!({}));
    let total = 60_000;
    {
        let (_server, store) = own_server(&root, "surrealkv://store");
        store.query("DEFINE TABLE job SCHEMALESS; DEFINE TABLE meta SCHEMALESS;", json!({})).unwrap();
        for page in 0..total / 2_000 {
            let rows: Vec<Value> = (0..2_000).map(|index| json!({"id":format!("m2job{page:03}{index:05}"),"status":"failed","track":"youtube_single",
                "auto_retry_provider":"youtube","auto_retry_class":"soon","auto_retry_not_before_ms":page * 2_000 + index + 1,"params_json":"x".repeat(400)})).collect();
            store.query("INSERT INTO job $rows RETURN NONE;", json!({"rows":rows})).unwrap();
        }
        store.prepare_auto_retry().unwrap();
        wait_for(&store, "indexing", 60);
        // The application closes: its server ends with the build unfinished.
    }
    let (server, store) = own_server(&root, "surrealkv://store");
    let state = one(&store, "INFO FOR INDEX idx_vv_job_auto_retry_kind ON job;", json!({}))["building"]["status"].clone();
    eprintln!("M2 status after the restart: {state}");
    assert!(!store.auto_retry_indexes_ready().unwrap(), "nothing reads it");
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert!(!store.auto_retry_indexes_ready().unwrap(), "it does not finish by itself");
    let started = std::time::Instant::now();
    store.prepare_auto_retry().unwrap();
    assert!(!store.auto_retry_indexes_ready().unwrap(), "not until it is rebuilt");
    while !store.auto_retry_indexes_ready().unwrap() {
        assert!(started.elapsed().as_secs() < 300);
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    eprintln!("M2 rebuilt after {:?}", started.elapsed());
    assert_eq!(counted(&store), json!(total));
    // A whole build: the next start reads it at once and builds nothing.
    drop((server, store));
    let (_server, store) = own_server(&root, "surrealkv://store");
    store.prepare_auto_retry().unwrap();
    assert!(store.auto_retry_indexes_ready().unwrap());
    // An index without the mark of a whole build is built again, whatever its status says.
    store.query("DELETE meta WHERE string::starts_with(key, 'index_built_') RETURN NONE;", json!({})).unwrap();
    store.prepare_auto_retry().unwrap();
    assert!(!store.auto_retry_indexes_ready().unwrap());
}

#[test]
#[ignore = "starts the pinned SurrealDB server on disk; about two minutes"]
fn k14_1_reads_by_track_and_status_do_not_go_through_an_index_an_earlier_run_cut_off() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let profile = root.join("profile");
    std::fs::create_dir_all(profile.join("config")).unwrap();
    let paths = AppPaths::installed(profile, root.join("local").join("runtime"), "0.0.0").unwrap();
    let (filler, migrated, listed) = (60_000, 150, 50);
    let job_row = |id: String, track: &str, status: &str, params: String, rowid: Value| {
        let mut row = json!({"id":id,"vv_id":id,"status":status,"track":track,
            "type":"download_direct_url","params_json":params,"attempt_no":1,"created_at_ms":1_700_000_000_000_i64});
        if !rowid.is_null() { row["vv_sqlite_rowid"] = rowid; }
        row
    };
    {
        let (_server, store) = own_server(&root, "surrealkv://store");
        let seed = crate::surreal_desktop_bootstrap::NativeProfileSeed::for_paths(&paths).unwrap();
        crate::surreal_desktop_bootstrap::apply(&store, &seed).unwrap();
        for page in 0..filler / 2_000 {
            let rows: Vec<Value> = (0..2_000).map(|index| job_row(format!("m2job{page:03}{index:05}"), "youtube_single", "failed",
                "x".repeat(400), Value::Null)).collect();
            store.query("INSERT INTO job $rows RETURN NONE;", json!({"rows":rows})).unwrap();
        }
        // Behind the rest: the queued work of the SQLite application and of a subscription.
        let mut rows: Vec<Value> = (0..migrated).map(|index| job_row(format!("zzmig{index:05}"), "tiktok_single", "queued",
            "{}".into(), json!(index + 1))).collect();
        rows.extend((0..listed).map(|index| job_row(format!("zzsub{index:05}"), "tiktok_recurring", "queued",
            json!({"subscription_id":"k14sub","url":format!("https://www.tiktok.com/@k14/video/{index}")}).to_string(), Value::Null)));
        store.query("INSERT INTO job $rows RETURN NONE;", json!({"rows":rows})).unwrap();
        store.prepare_auto_retry().unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while one(&store, "INFO FOR INDEX idx_vv_job_track_status ON job;", json!({}))["building"]["status"] != "indexing" {
            assert!(std::time::Instant::now() < until);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // The application closes: its server ends with the build unfinished.
    }
    let (_server, store) = own_server(&root, "surrealkv://store");
    eprintln!("K14 1 status after the restart: {}", one(&store, "INFO FOR INDEX idx_vv_job_track_status ON job;", json!({}))["building"]);
    assert!(!store.auto_retry_indexes_ready().unwrap());
    // The start prepares the indexes, then admits the queue of the SQLite application, which
    // prepares them again while that build runs.
    store.prepare_auto_retry().unwrap();
    let receipt = store.desktop_prepare_legacy_queue_admission(&paths).unwrap();
    assert_eq!(receipt.enrolled + receipt.held_by_reason.get("migrated_download").copied().unwrap_or(0), migrated,
        "every queued job of the SQLite application is looked at: {}", serde_json::to_string(&receipt).unwrap());
    assert_eq!(store.queued_jobs_naming("tiktok_recurring", "k14sub").unwrap().len(), listed, "a stop finds all its queued work");
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k14_2_the_index_of_9e3025b_is_removed_and_no_job_changes() {
    with_store(|store, paths, _| {
        // SurrealDB 4.0.1 changes no index of a table while another of its indexes is being built.
        prepare(store);
        retries_ready(store, paths);
        store.query("DEFINE INDEX idx_vv_job_auto_retry ON job FIELDS auto_retry_provider, auto_retry_not_before_ms;
            CREATE job:k14 SET vv_id='k14', status='failed', auto_retry_provider='youtube', auto_retry_not_before_ms=5 RETURN NONE;", json!({})).unwrap();
        let before = one(store, "SELECT * FROM ONLY job:k14;", json!({}));
        for _ in 0..2 {
            store.prepare_auto_retry().unwrap();
            let indexes = one(store, "INFO FOR TABLE job;", json!({}))["indexes"].clone();
            assert!(indexes.get("idx_vv_job_auto_retry").is_none(), "{indexes}");
            assert!(indexes.get("idx_vv_job_auto_retry_kind").is_some());
        }
        assert_eq!(one(store, "SELECT * FROM ONLY job:k14;", json!({})), before);
    });
}
