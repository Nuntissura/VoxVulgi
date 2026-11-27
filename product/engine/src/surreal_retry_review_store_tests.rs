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

#[test]
#[ignore = "starts the pinned SurrealDB server on disk; about a minute"]
fn k18_a_store_of_an_older_build_starts_while_its_new_job_indexes_are_first_built() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let (_server, store) = own_server(&root, "surrealkv://store");
    store.query("DEFINE TABLE job SCHEMALESS; DEFINE TABLE meta SCHEMALESS;", json!({})).unwrap();
    for page in 0..30 {
        let rows: Vec<Value> = (0..2_000).map(|index| json!({"id":format!("k18job{page:03}{index:05}"),"status":"failed","track":"youtube_single",
            "auto_retry_provider":"youtube","auto_retry_class":"soon","auto_retry_not_before_ms":page * 2_000 + index + 1,"params_json":"x".repeat(400)})).collect();
        store.query("INSERT INTO job $rows RETURN NONE;", json!({"rows":rows})).unwrap();
    }
    // A store converted by a build before 81b5fc8: only the old retry index, none of the new ones.
    store.query("DEFINE INDEX idx_vv_job_auto_retry ON job FIELDS auto_retry_provider, auto_retry_not_before_ms;", json!({})).unwrap();
    // The desktop start defines the new indexes; the queue admission prepares them again while that first build runs.
    store.prepare_auto_retry().unwrap();
    let between = one(&store, "INFO FOR INDEX idx_vv_job_track_status ON job;", json!({}))["building"]["status"].clone();
    assert_ne!(between, json!("ready"), "the first build still runs when the queue admission prepares the indexes");
    store.prepare_auto_retry().expect("an index whose first build runs is not built again");
    assert!(store.mark_auto_retry_indexes_when_built(std::time::Duration::from_secs(300)).unwrap());
    assert!(one(&store, "INFO FOR TABLE job;", json!({}))["indexes"].get("idx_vv_job_auto_retry").is_none());
}

/// What the proxy does to the first request whose text holds the marker.
#[derive(Clone, Copy)]
enum Slow {
    /// Holds it back, as a disk under load does.
    Delay(std::time::Duration),
    /// Ends the connection before the server sees it.
    Drop,
}

/// A proxy in front of the test's own server; it counts the requests with each marker it let pass.
struct SlowProxy {
    port: u16,
    passed: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

fn slow_proxy(target: u16, rules: Vec<(&'static str, Slow)>) -> SlowProxy {
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let rules = Arc::new(Mutex::new(rules));
    let passed = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&passed);
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let Ok(mut client) = client else { continue };
            let Ok(mut server) = std::net::TcpStream::connect(("127.0.0.1", target)) else { continue };
            let (mut client_back, mut server_back) = (client.try_clone().unwrap(), server.try_clone().unwrap());
            std::thread::spawn(move || { let _ = std::io::copy(&mut server_back, &mut client_back); });
            let (rules, seen) = (Arc::clone(&rules), Arc::clone(&seen));
            std::thread::spawn(move || {
                let mut buffer = vec![0_u8; 1 << 20];
                loop {
                    let Ok(read) = client.read(&mut buffer) else { break };
                    if read == 0 { break; }
                    let text = String::from_utf8_lossy(&buffer[..read]).into_owned();
                    let rule = {
                        let mut rules = rules.lock().unwrap();
                        rules.iter().position(|(marker, _)| text.contains(marker)).map(|index| rules.remove(index).1)
                    };
                    match rule {
                        Some(Slow::Drop) => {
                            let _ = client.shutdown(std::net::Shutdown::Both);
                            let _ = server.shutdown(std::net::Shutdown::Both);
                            break;
                        }
                        Some(Slow::Delay(pause)) => std::thread::sleep(pause),
                        None => {}
                    }
                    for marker in ["k15_read_marker", "k15_write_marker", "DEFINE TABLE"] {
                        if text.contains(marker) { seen.lock().unwrap().push(marker.to_owned()); }
                    }
                    if server.write_all(&buffer[..read]).is_err() { break; }
                }
            });
        }
    });
    SlowProxy { port, passed }
}

#[test]
#[ignore = "starts the pinned SurrealDB server; about a minute"]
fn k15_1_a_start_on_a_slow_disk_waits_retries_reads_only_and_names_the_request() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let profile = root.join("profile");
    std::fs::create_dir_all(profile.join("config")).unwrap();
    let paths = AppPaths::installed(profile, root.join("local").join("runtime"), "0.0.0").unwrap();
    let (_server, direct) = own_server(&root, "memory");
    // The schema of a new profile while the disk is so busy that one request takes 25 s.
    let proxy = slow_proxy(direct.port_for_test(), vec![
        ("DEFINE TABLE", Slow::Delay(std::time::Duration::from_secs(25))),
        ("k15_read_marker", Slow::Drop),
        ("k15_write_marker", Slow::Drop),
    ]);
    let store = direct.through_port_for_test(proxy.port);
    let watcher = std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(18));
        crate::surreal_trial::slowest_request()
    });
    let seed = crate::surreal_desktop_bootstrap::NativeProfileSeed::for_paths(&paths).unwrap();
    let started = std::time::Instant::now();
    crate::surreal_desktop_bootstrap::apply(&store, &seed).expect("the start waits for a slow disk");
    assert!(started.elapsed() >= std::time::Duration::from_secs(25));
    let (label, waited) = watcher.join().unwrap().expect("the waiting request is known while it waits");
    assert!(label.contains("DEFINE TABLE") && label.ends_with("during database schema"), "{label}");
    assert!(waited >= std::time::Duration::from_secs(15));
    // A read whose connection broke is asked again.
    assert_eq!(store.query("RETURN 'k15_read_marker';", json!({})).unwrap(), [json!("k15_read_marker")]);
    // A write is never sent again by itself: it fails, names itself, and the server never saw it.
    let refused = store.query("UPSERT meta:k15 SET key = 'k15', value = 'k15_write_marker' RETURN NONE;", json!({})).unwrap_err();
    assert!(refused.starts_with("SurrealDB request failed (UPSERT meta:k15"), "{refused}");
    assert!(one(&direct, "RETURN meta:k15.value;", json!({})).is_null());
    let passed = proxy.passed.lock().unwrap().clone();
    assert_eq!(passed.iter().filter(|marker| *marker == "k15_read_marker").count(), 1, "{passed:?}");
    assert_eq!(passed.iter().filter(|marker| *marker == "k15_write_marker").count(), 0, "{passed:?}");
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k15_2_without_queue_workers_a_whole_index_build_is_marked_and_not_built_again() {
    with_store(|store, _, _| {
        store.prepare_auto_retry().unwrap();
        assert!(store.mark_auto_retry_indexes_when_built(std::time::Duration::from_secs(120)).unwrap());
        // The next start, as Safe Mode has it: a new connection, no workers.
        let next = store.through_port_for_test(store.port_for_test());
        next.prepare_auto_retry().unwrap();
        assert!(next.auto_retry_rebuilt.lock().unwrap().is_empty(), "a whole build is not built again");
        assert!(next.auto_retry_indexes_ready().unwrap());
    });
}

/// What the conversions of a start left, counted on the store.
fn k15_conversion_counts(store: &SurrealTrial) -> Value {
    let rows = |sql: &str| store.query(sql, json!({})).unwrap().pop().unwrap_or(Value::Null);
    let mut stopped = serde_json::Map::new();
    for table in ["youtube_subscription", "instagram_subscription", "tiktok_subscription", "image_subscription"] {
        stopped.insert(table.into(), json!({
            "total": rows(&format!("RETURN count(SELECT VALUE vv_id FROM {table});")),
            "stopped_by": rows(&format!("SELECT stopped_by, count() AS n FROM {table} WHERE (stopped_at_ms ?? NULL) != NULL GROUP BY stopped_by;")),
            "held": rows(&format!("RETURN count(SELECT VALUE vv_id FROM {table} WHERE (hold_reason ?? NULL) != NULL);")),
        }));
    }
    json!({
        "subscriptions": stopped,
        "failed_downloads": rows("SELECT auto_retry_class AS class, (auto_retry_not_before_ms ?? 0) > 0 AS next_try, count() AS n FROM job
            WHERE status = 'failed' AND type IN ['download_direct_url', 'instagram_single_discovery_v1', 'download_image_batch']
            GROUP BY class, next_try;"),
        "queued_jobs": rows("SELECT ticketed, reason, count() AS n FROM (SELECT type::record('trial_worker_ticket', vv_id).attempt_no = attempt_no AS ticketed,
            wait_reason ?? NULL AS reason FROM job WHERE status = 'queued') GROUP BY ticketed, reason;"),
        "indexes": rows("RETURN (SELECT VALUE value FROM meta WHERE string::starts_with(key, 'index_built_'));"),
    })
}

/// One start's conversions, called directly: no queue workers, no network.
fn k15_convert(store: &SurrealTrial, paths: &AppPaths) -> Value {
    let started = std::time::Instant::now();
    let mut steps = serde_json::Map::new();
    let mut step = |name: &str, run: &mut dyn FnMut() -> Value| {
        let at = std::time::Instant::now();
        let value = run();
        eprintln!("K15 5 {name}: {:.1} s", at.elapsed().as_secs_f64());
        steps.insert(name.into(), json!({"result": value, "seconds": at.elapsed().as_secs_f64()}));
    };
    // The desktop start prepares the indexes before the queue, then the queue admission prepares them again.
    step("desktop_start_index_preparation", &mut || { store.prepare_auto_retry().unwrap(); json!(store.auto_retry_rebuilt.lock().unwrap().clone()) });
    step("prepare_desktop_worker_queue", &mut || { store.prepare_desktop_worker_queue().unwrap(); Value::Null });
    step("migrated_ticket_admission_and_index_preparation", &mut || serde_json::to_value(store.desktop_prepare_legacy_queue_admission(paths).unwrap()).unwrap());
    step("youtube_refresh_admission", &mut || serde_json::to_value(store.desktop_prepare_legacy_youtube_refreshes().unwrap()).unwrap());
    step("prepare_trial_providers", &mut || { store.prepare_trial_providers().unwrap(); Value::Null });
    step("prepare_auto_retry", &mut || { store.prepare_auto_retry().unwrap(); json!(store.auto_retry_rebuilt.lock().unwrap().clone()) });
    step("stopped_conversion", &mut || json!(store.begin_desktop_run().unwrap()));
    step("held_subscriptions_released", &mut || json!(store.release_refresh_holds(now_ms()).unwrap()));
    step("index_build_until_marked", &mut || json!(store.mark_auto_retry_indexes_when_built(std::time::Duration::from_secs(1800)).unwrap()));
    step("backlog_enrolment", &mut || {
        let ids = store.auto_retry_backlog().unwrap();
        for page in ids.chunks(200) { store.auto_retry_admit_backlog(paths, page, now_ms()).unwrap(); }
        json!(ids.len())
    });
    json!({"steps": steps, "seconds": started.elapsed().as_secs_f64(), "counts": k15_conversion_counts(store)})
}

/// K15 item 5: the conversions of a start on a COPY of a real store, served by the pinned server
/// this test starts and stops. Needs VOXVULGI_K15_STORE_COPY (the copied surrealkv folder, outside
/// any installed profile), VOXVULGI_K15_CREDENTIALS (the copied profile's surreal_credentials.json;
/// its values are never printed), VOXVULGI_K15_PROFILE (a scratch profile folder holding a copy of
/// the profile's config) and VOXVULGI_K15_REPORT (where the counts go).
#[test]
#[ignore = "serves a copy of a real store; minutes"]
fn k15_5_the_conversions_of_a_start_on_a_copy_of_a_real_store() {
    use std::os::windows::process::CommandExt;
    let Some(copy) = std::env::var_os("VOXVULGI_K15_STORE_COPY").map(std::path::PathBuf::from) else {
        eprintln!("VOXVULGI_K15_STORE_COPY is not set");
        return;
    };
    let text = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"));
    let copy = copy.canonicalize().unwrap();
    assert!(!copy.to_string_lossy().to_lowercase().contains("com.voxvulgi.voxvulgi"), "never an installed profile");
    assert!(!copy.to_string_lossy().contains("final_gate"), "a copy, never the gate profile itself");
    #[derive(serde::Deserialize)]
    struct Credentials { user: String, password: String, nonce: String }
    let credentials: Credentials = serde_json::from_slice(&std::fs::read(text("VOXVULGI_K15_CREDENTIALS")).unwrap()).unwrap();
    let profile = std::path::PathBuf::from(text("VOXVULGI_K15_PROFILE"));
    let paths = AppPaths::installed(profile.clone(), profile.with_file_name("local").join("runtime"), "0.2.1").unwrap();
    let parent = copy.parent().unwrap().to_path_buf();
    std::fs::create_dir_all(parent.join("surreal_temporary")).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let log = std::fs::File::create(parent.join("k15_server.log")).unwrap();
    // An own hidden console, so the server can be stopped with CTRL+C and flush its store.
    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
    const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
    // A test runner may ignore CTRL+C; the server must not inherit that, or it cannot be stopped gracefully.
    unsafe { windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 0) };
    let mut server = std::process::Command::new(pinned_server())
        .args(["start", &format!("surrealkv:{}", copy.file_name().unwrap().to_string_lossy()), &format!("--bind=127.0.0.1:{port}"),
            &format!("--temporary-directory={}", parent.join("surreal_temporary").display()), "--deny-net", "--log=warn"])
        .current_dir(&parent).creation_flags(CREATE_NEW_CONSOLE | BELOW_NORMAL_PRIORITY_CLASS)
        .stdin(std::process::Stdio::null()).stdout(log.try_clone().unwrap()).stderr(log)
        .spawn().unwrap();
    let agent: ureq::Agent = ureq::Agent::config_builder().proxy(None).timeout_global(Some(std::time::Duration::from_secs(10))).build().into();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(900);
    let token = loop {
        let reply = agent.post(format!("http://127.0.0.1:{port}/rpc")).header("Accept", "application/json").header("Content-Type", "application/json")
            .send(serde_json::to_vec(&json!({"id":1,"method":"signin","params":[{"user":credentials.user,"pass":credentials.password}]})).unwrap().as_slice())
            .ok().and_then(|mut response| response.body_mut().read_to_string().ok())
            .and_then(|body| serde_json::from_str::<Value>(&body).ok());
        if let Some(token) = reply.as_ref().and_then(|reply| reply["result"].as_str()) { break token.to_owned(); }
        assert!(std::time::Instant::now() < deadline && server.try_wait().unwrap().is_none(), "the copy's server did not answer");
        std::thread::sleep(std::time::Duration::from_millis(500));
    };
    let store = SurrealTrial::connect_for_store_test(port, token, credentials.nonce).unwrap();
    store.require_profile_identity().unwrap();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _phase = store.startup_phase("k15 conversion proof");
        let before = k15_conversion_counts(&store);
        let first = k15_convert(&store, &paths);
        // A second start on the same store: a new connection, the same conversions.
        let again = store.through_port_for_test(port);
        let second = k15_convert(&again, &paths);
        json!({"before": before, "first": first, "second": second})
    }));
    // A graceful stop, as the path-identity tool stops its server.
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../governance/scripts/wp0354_path_identity.py");
    let signal = std::process::Command::new("python").args(["-I", "-B"]).arg(&script).args(["signal-owned", &server.id().to_string()])
        .creation_flags(0x0800_0000).status();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(300);
    while server.try_wait().unwrap().is_none() && std::time::Instant::now() < until { std::thread::sleep(std::time::Duration::from_millis(500)); }
    let stopped = server.try_wait().unwrap().is_some();
    if !stopped { let _ = server.kill(); let _ = server.wait(); }
    let report = outcome.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    let report = json!({"report": report, "graceful_stop": stopped && signal.is_ok_and(|status| status.success())});
    std::fs::write(text("VOXVULGI_K15_REPORT"), serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    eprintln!("{}", serde_json::to_string_pretty(&report).unwrap());
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k16_one_unreachable_root_costs_one_check_records_no_missing_and_no_deletion_and_recovers() {
    with_store(|store, paths, root| {
        prepare(store);
        let share = r"\\k16-store.invalid\share";
        crate::media_probe::storage_root_for_test(Path::new(r"\\k16-store.invalid\share\"), false);
        let stored: Vec<String> = (0..1_000).map(|index| format!(r"{share}\videos\{index:04}.mkv")).collect();
        for (index, path) in stored.iter().enumerate() {
            library_file(store, &format!("k16item{index:04}"), &format!("https://www.youtube.com/watch?v=k16v{index:07}"), Path::new(path));
        }
        // The library availability of all of them, as one refresh probes and stores it.
        let observed: Vec<_> = stored.iter().map(|path| crate::surreal_media_observation::probe_stored_media_path(paths, path)).collect();
        assert!(observed.iter().all(|row| row.observation == crate::media_probe::MediaPathObservation::Unreachable));
        assert_eq!(crate::media_probe::storage_root_checks(Path::new(r"\\k16-store.invalid\share\")), 1, "one root check, not 1,000");
        assert_eq!(store.commit_media_observations(&observed), 1_000);
        let states = one(store, "SELECT state, count() AS n, math::max(next_refresh_at_ms - observed_at_ms) AS refresh
            FROM media_availability_observation WHERE string::starts_with(path, $share) GROUP BY state;", json!({"share":share}));
        assert_eq!(states, json!([{"state":"unreachable","n":1000,"refresh":30_000}]));
        // A deletion the application left half done is never settled while the share does not answer.
        store.query("UPDATE library_item SET file_status = 'delete_pending' WHERE string::starts_with(vv_id, 'k16item') RETURN NONE;", json!({})).unwrap();
        let mut cursor = String::new();
        let mut settled = (0, 0, 0);
        loop {
            let pass = store.reconcile_pending_deletes(paths, &mut cursor).unwrap();
            settled = (settled.0 + pass.waiting, settled.1 + pass.recorded, settled.2 + pass.released);
            if cursor.is_empty() { break; }
        }
        assert_eq!(settled, (1_000, 0, 0));
        assert_eq!(one(store, "RETURN count(SELECT VALUE vv_id FROM library_item WHERE string::starts_with(vv_id, 'k16item') AND file_status = 'delete_pending');", json!({})), json!(1_000));
        assert_eq!(one(store, "RETURN count(SELECT VALUE vv_id FROM library_removal_history WHERE string::starts_with(item_id, 'k16item'));", json!({})), json!(0));
        // The recorded thumbnail of a file whose share does not answer is kept.
        store.query("UPDATE library_item:k16item0000 SET thumbnail_path = $thumb RETURN NONE;", json!({"thumb":format!(r"{share}\thumbs\0000.jpg")})).unwrap();
        assert_eq!(store.desktop_ensure_thumbnail_path(paths, "k16item0000", true).unwrap(), None);
        assert_eq!(one(store, "RETURN library_item:k16item0000.thumbnail_path;", json!({})), json!(format!(r"{share}\thumbs\0000.jpg")));
        // Recovery: the share's folder is reachable again through an alias, as C10b points it back.
        let back = root.join("k16_share");
        std::fs::create_dir_all(back.join("videos")).unwrap();
        std::fs::write(back.join("videos").join("0000.mkv"), b"media").unwrap();
        let aliases = crate::root_rebind::RootAliasesConfig { schema_version: 1, aliases: vec![crate::root_rebind::RootAliasRecord {
            id: "k16".into(), from_root: share.into(), to_root: back.to_string_lossy().into_owned(),
            verified_at_ms: 1, status: "active".into(), receipt_path: String::new() }] };
        std::fs::write(paths.root_aliases_config_path(), serde_json::to_vec(&aliases).unwrap()).unwrap();
        assert_eq!(store.observe_media_path_fresh(paths, &stored[0]), crate::media_probe::MediaPathObservation::Present);
        assert_eq!(store.observe_media_path_fresh(paths, &stored[1]), crate::media_probe::MediaPathObservation::Missing, "absent on a root that answers");
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k16_2_a_youtube_restore_saves_into_the_subscription_folder_as_the_sqlite_restore_did() {
    with_store(|store, paths, _| {
        prepare(store);
        retries_ready(store, paths);
        let id = subscription(store, paths, Provider::Youtube, "k16restore");
        queue_recurring(store, paths, Provider::Youtube, &id, 900, 1);
        let media = discovered(store, Provider::Youtube, &id, false)[0].0.clone();
        assert_eq!(exclude(store, Provider::Youtube, &id, &media), "removed");
        let event = discovered(store, Provider::Youtube, &id, true)[0].1.unwrap();
        let selections = serde_json::from_value(json!([{"media_id":media,"event_id":event}])).unwrap();
        let receipt = serde_json::to_value(store.desktop_playlist_restore_selected_in(paths, "youtube", &id, selections).unwrap()).unwrap();
        assert_eq!(receipt["results"][0]["outcome"], "queued", "{receipt}");
        let work = claim_download(store, paths, Provider::Youtube).expect("the restore runs");
        assert_eq!(work.params["playlist_restore_event_id"].as_i64(), Some(event));
        let expected = store.desktop_youtube_subscription_output(paths, &id).unwrap();
        let output = crate::surreal_trial_workers::installed_output_for_test(store, paths, &work).unwrap();
        assert!(output.starts_with(&expected), "{} is not in the subscription folder {}", output.display(), expected.display());
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k17_a_read_falls_back_to_the_stored_path_while_a_delete_refuses_it() {
    use crate::media_probe::MediaPathObservation;
    with_store(|store, paths, root| {
        prepare(store);
        let stored_root = root.join("k17_stored");
        let file = stored_root.join("job").join("first.mkv");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"media").unwrap();
        library_file(store, "k17item", "https://www.youtube.com/watch?v=k17video001", &file);
        let stored = file.to_string_lossy().into_owned();
        let absent = root.join("k17_alias_absent").to_string_lossy().into_owned();
        // C09: an active alias whose target folder is absent, then one whose host does not resolve.
        for target in [absent.as_str(), r"\\k17-dead.invalid\share\root"] {
            let aliases = crate::root_rebind::RootAliasesConfig { schema_version: 1, aliases: vec![crate::root_rebind::RootAliasRecord {
                id: "k17".into(), from_root: stored_root.to_string_lossy().into_owned(), to_root: target.into(),
                verified_at_ms: 1, status: "active".into(), receipt_path: String::new() }] };
            std::fs::write(paths.root_aliases_config_path(), serde_json::to_vec(&aliases).unwrap()).unwrap();
            // A read falls back to the stored path and finds the file there.
            assert_eq!(store.observe_media_path_fresh(paths, &stored), MediaPathObservation::Present, "{target}");
            // A delete does not: the copy there may be the old one.
            let receipt = store.desktop_delete_library_files(paths, &["k17item".into()], "permanent", &[]).unwrap();
            assert_eq!((receipt.deleted, receipt.failed), (0, 1), "{target}");
            assert!(receipt.results[0].message.contains("may be the old one rather than your file"), "{}", receipt.results[0].message);
            assert!(file.is_file());
            // Nor does the settling of a deletion left half done.
            store.query("UPDATE library_item:k17item SET file_status = 'delete_pending' RETURN NONE;", json!({})).unwrap();
            let mut cursor = String::new();
            let settled = store.reconcile_pending_deletes(paths, &mut cursor).unwrap();
            assert_eq!((settled.waiting, settled.recorded, settled.released), (1, 0, 0), "{target}");
            assert_eq!(one(store, "RETURN library_item:k17item.file_status;", json!({})), json!("delete_pending"));
            assert!(file.is_file());
            store.query("UPDATE library_item:k17item SET file_status = 'available' RETURN NONE;", json!({})).unwrap();
        }
    });
}
