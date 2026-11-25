//! WP-0354 K12: downloads of the SQLite application and restores are tried again on every lane.

use super::*;

/// A job row as the migration stores one: its SQLite row number and no worker ticket.
fn migrated(store: &SurrealTrial, kind: &str, track: &str, status: &str, params: Value, batch: Option<&str>) -> String {
    let id = Uuid::new_v4().to_string();
    let target = params["canonical_source_url"].as_str().or_else(|| params["url"].as_str())
        .filter(|_| kind == "download_direct_url")
        .and_then(|url| crate::job_target_migration::download_target_key(url, None));
    store.query(
        "CREATE type::record('job',$id) SET vv_id=$id, vv_sqlite_rowid=7, type=$kind, track=$track, status=$status,
            lane=IF string::ends_with($track, '_recurring') { 'recurring' } ELSE { 'single' }, attempt_no=1, created_at_ms=1,
            progress=0.0, batch_id=$batch, params_json=string::slice($params,1), logs_path='logs/jobs/x.jsonl',
            target_key=IF $target = NULL { NONE } ELSE { string::slice($target,1) },
            error=IF $status = 'failed' { 'timed out' } ELSE { NULL } RETURN NONE;",
        json!({"id":id,"kind":kind,"track":track,"status":status,"batch":batch,"params":format!("~{params}"),
            "target":target.map(|target| format!("~{target}"))}),
    ).unwrap();
    id
}

fn instagram_params(number: usize) -> Value {
    json!({"url":format!("https://scontent.cdninstagram.com/v/t51/{number}.mp4?oe=1"),
        "canonical_source_url":format!("https://www.instagram.com/p/K12VIDEO{number:04}/?vv_asset=1"),
        "provider":"direct_http_v1","use_browser_cookies":false,"output_dir":null,"provider_url_resolved_at_ms":1})
}

fn tiktok_params(number: usize) -> Value {
    json!({"url":format!("https://www.tiktok.com/@x/video/{}", 7_600_000_000_000_000_000_u64 + number as u64),
        "provider":"youtube_yt_dlp_v1","use_browser_cookies":false,"output_dir":null})
}

fn direct_params(number: usize) -> Value {
    json!({"url":format!("https://media.example/k12/{number}.mp4"),"provider":"direct_http_v1","output_dir":null})
}

fn image_params(number: usize) -> Value {
    json!({"start_urls":[format!("https://example.org/board/{number}")],"max_pages":5,"delay_ms":350,"allow_cross_domain":false,
        "follow_content_links":false,"skip_url_keywords":[],"output_subdir":"","output_dir":null,"source_subscription_id":null})
}

fn claim_lane(store: &SurrealTrial, paths: &AppPaths, track: &str) -> Option<TrialWork> {
    for provider in Provider::ALL { forget_pacing(store, paths, provider); }
    store.claim_trial_work(&["download_direct_url", "download_image_batch"], &[track], Some(paths)).unwrap()
}

fn has_ticket(store: &SurrealTrial, id: &str) -> bool {
    one(store, "RETURN type::record('trial_worker_ticket',$id).job_id != NONE;", json!({"id":id})) == true
}

/// The backlog of earlier failures enters the schedule.
fn admit_backlog(store: &SurrealTrial, paths: &AppPaths, ids: &[String]) {
    store.auto_retry_admit_backlog(paths, ids, now_ms()).unwrap();
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k12_a_migrated_failed_download_of_every_lane_runs_again_by_retry_and_by_itself() {
    with_store(|store, paths, root| {
        prepare(store);
        retries_ready(store, paths);
        let instagram = subscription(store, paths, Provider::Instagram, "followed");
        let tiktok = subscription(store, paths, Provider::Tiktok, "followed");
        let recurring = |mut params: Value, id: &str| { params["subscription_id"] = json!(id); params };
        // The check that queued a migrated subscription download is canceled by now.
        let parent = |kind: &str, track: &str| migrated(store, kind, track, "canceled", json!({}), None);
        let instagram_parent = parent("instagram_subscription_refresh_v1", "instagram_recurring");
        let tiktok_parent = parent("tiktok_subscription_refresh_v1", "tiktok_recurring");
        let folder = root.join("saved folder").to_string_lossy().into_owned();
        let mut saved = direct_params(9);
        saved["output_dir"] = json!(folder);
        let lanes: Vec<(&str, &str, &str, Value, Option<&str>, &str)> = vec![
            ("download_direct_url", "instagram_single", "instagram_single", instagram_params(1), None, "instagram"),
            ("download_direct_url", "instagram", "instagram_single", instagram_params(2), None, "instagram"),
            ("download_direct_url", "instagram_recurring", "instagram_recurring", recurring(instagram_params(3), &instagram), Some(&instagram_parent), "instagram"),
            ("download_direct_url", "tiktok_single", "tiktok_single", tiktok_params(4), None, "tiktok"),
            ("download_direct_url", "tiktok_recurring", "tiktok_recurring", recurring(tiktok_params(5), &tiktok), Some(&tiktok_parent), "tiktok"),
            ("download_direct_url", "other_video", "other_video", saved, None, "direct"),
            ("download_image_batch", "image_archive", "image_archive", image_params(7), None, "images"),
        ];
        for (kind, track, runs_on, params, batch, provider) in &lanes {
            // Jobs > Retry.
            let id = migrated(store, kind, track, "failed", params.clone(), *batch);
            let shown = store.desktop_retry_job(paths, &id).unwrap_or_else(|error| panic!("{track}: {error}"));
            assert_eq!((serde_json::to_value(shown.status).unwrap(), shown.attempt_no), (json!("queued"), 2), "{track}");
            assert!(has_ticket(store, &id), "{track}");
            let row = job(store, &id);
            assert_eq!((row["track"].as_str(), row["vv_sqlite_rowid"].as_i64()), (Some(*runs_on), Some(7)), "{track}");
            let stored: Value = serde_json::from_str(row["params_json"].as_str().unwrap()).unwrap();
            for (key, value) in params.as_object().unwrap() { assert_eq!(&stored[key], value, "{track}: {key} is kept"); }
            let history = one(store, "SELECT status, error, attempt_no FROM job_attempt WHERE job_id=$id;", json!({"id":id}));
            assert_eq!(history, json!([{"status":"failed","error":"timed out","attempt_no":1}]), "{track}");
            let work = claim_lane(store, paths, runs_on).unwrap_or_else(|| panic!("{track}: not claimed"));
            assert_eq!(work.id, id, "{track}");
            if *provider == "direct" {
                let output = crate::surreal_trial_workers::installed_output_for_test(store, paths, &work).unwrap();
                assert!(output.to_string_lossy().contains("saved folder"), "{output:?}");
            }
            if let Some(site) = Provider::ALL.into_iter().find(|site| site.name() == *provider) {
                let url = crate::surreal_desktop_migrated_retry::provider_media_url(site, &work.params).unwrap();
                assert!(url.contains(provider) && !url.contains("cdn"), "{url}");
            }
            // It fails again: it has a next try, and comes back by itself as the same job.
            store.finish_trial_failure(&work, "connection reset by peer", false).unwrap();
            let row = job(store, &id);
            assert_eq!((row["auto_retry_provider"].as_str(), row["auto_retry_class"].as_str()), (Some(*provider), Some("soon")), "{track}");
            make_due(store, &id);
            next_minute(store);
            assert_eq!(pass(store, paths), [id.clone()], "{track}");
            assert_eq!((job(store, &id)["status"].as_str(), job(store, &id)["attempt_no"].as_i64()), (Some("queued"), Some(3)), "{track}");
            store.cancel_trial_work(&id).unwrap();

            // By itself, without any Retry: the backlog, then the pass.
            let mut params = params.clone();
            match *provider {
                "instagram" => params["canonical_source_url"] = json!(format!("https://www.instagram.com/p/K12AUTO{}/?vv_asset=1", runs_on.len() + track.len())),
                "tiktok" => params["url"] = json!(format!("https://www.tiktok.com/@x/video/{}", 7_610_000_000_000_000_000_u64 + track.len() as u64)),
                "direct" => params["url"] = json!("https://media.example/k12/auto.mp4"),
                _ => params["start_urls"] = json!(["https://example.org/board/auto"]),
            }
            let id = migrated(store, kind, track, "failed", params, *batch);
            admit_backlog(store, paths, std::slice::from_ref(&id));
            assert!(job(store, &id)["auto_retry_not_before_ms"].as_i64().unwrap() > now_ms(), "{track}");
            make_due(store, &id);
            next_minute(store);
            assert_eq!(pass(store, paths), [id.clone()], "{track}");
            assert!(has_ticket(store, &id) && claim_lane(store, paths, runs_on).is_some_and(|work| work.id == id), "{track}");
            store.cancel_trial_work(&id).unwrap();
        }
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k12_removed_saved_stopped_canceled_and_unusable_migrated_downloads_stay_and_say_why() {
    with_store(|store, paths, _| {
        prepare(store);
        retries_ready(store, paths);
        let lanes: [(&str, &str, fn(usize) -> Value); 3] = [
            ("instagram", "instagram_single", instagram_params), ("tiktok", "tiktok_single", tiktok_params), ("direct", "other_video", direct_params),
        ];
        for (provider, track, params) in lanes {
            let make = |number: usize| {
                let id = migrated(store, "download_direct_url", track, "failed", params(number), None);
                let url = params(number)["canonical_source_url"].as_str().or(params(number)["url"].as_str()).unwrap().to_owned();
                (id, crate::library::canonical_media_source(&url).unwrap())
            };
            let (removed, removed_media) = make(1);
            let (linked, linked_media) = make(2);
            let (saved, saved_media) = make(3);
            let (canceled, _) = make(4);
            store.query(
                "LET $media = string::slice($removed_media, 1);
                 LET $event = (SELECT VALUE vv_id FROM playlist_exclusion ORDER BY vv_id DESC LIMIT 1)[0] ?? 0;
                 CREATE type::record('playlist_exclusion', <string>($event + 1)) SET vv_id=$event + 1, service=$service, media_id=$media, removed_at_ms=1 RETURN NONE;
                 CREATE type::record('library_item', string::concat('linked_',$service)) SET vv_id=string::concat('linked_',$service), source_uri='x', file_status='available' RETURN NONE;
                 UPSERT type::record('media_source_identity', string::concat($service,'__',string::slice($linked_media, 1))) SET service=$service,
                    media_id=string::slice($linked_media, 1), library_item_id=string::concat('linked_',$service) RETURN NONE;
                 CREATE type::record('library_item', string::concat('saved_',$service)) SET vv_id=string::concat('saved_',$service),
                    source_uri=string::slice($saved_url, 1), file_status='missing' RETURN NONE;",
                json!({"service":removed_media.service,"removed_media":format!("~{}", removed_media.media_id),
                    "linked_media":format!("~{}", linked_media.media_id),"saved_url":format!("~{}", saved_media.canonical_url)})).unwrap();
            set_job(store, &canceled, json!({"status":"canceled"}));
            let failed = [removed.clone(), linked.clone(), saved.clone(), canceled.clone()];
            admit_backlog(store, paths, &failed);
            for id in &failed { if id != &canceled { make_due(store, id); } }
            next_minute(store);
            assert!(pass(store, paths).is_empty(), "{provider}");
            for (id, class) in [(&removed, "ended:removed"), (&linked, "ended:library_record"), (&saved, "ended:library_record")] {
                let row = job(store, id);
                assert_eq!((row["status"].as_str(), row["auto_retry_class"].as_str()), (Some("failed"), Some(class)), "{provider}");
                assert!(!has_ticket(store, id), "{provider}");
                assert!(store.desktop_retry_job(paths, id).is_err(), "{provider}: Retry refuses it too");
            }
            assert!(job(store, &canceled)["auto_retry_class"].is_null(), "{provider}: canceled stays canceled until the operator retries it");
            assert_eq!(serde_json::to_value(store.desktop_retry_job(paths, &canceled).unwrap().status).unwrap(), "queued");
            store.cancel_trial_work(&canceled).unwrap();

            // Not enough to run safely: the same reason by itself, from Retry and from the batch.
            let mut broken = params(5);
            broken["output_dir"] = json!("..\\elsewhere");
            let broken = migrated(store, "download_direct_url", track, "failed", broken, Some(&Uuid::new_v4().to_string()));
            let mut without = params(6);
            without["url"] = json!("");
            without["canonical_source_url"] = Value::Null;
            let without = migrated(store, "download_direct_url", track, "failed", without, None);
            admit_backlog(store, paths, &[broken.clone(), without.clone()]);
            for (id, class, text) in [(&broken, "ended:explicit_output", "its saved folder cannot be used"), (&without, "ended:missing_url", "no address is saved with it")] {
                assert_eq!(job(store, id)["auto_retry_class"], class, "{provider}: at once, not after a week");
                set_job(store, id, json!({"auto_retry_class":null}));
                let refused = store.desktop_retry_job(paths, id).unwrap_err();
                assert!(refused.contains(text), "{provider}: {refused}");
                assert_eq!(job(store, id)["auto_retry_class"], class, "{provider}: Retry stores it");
            }
            let batch = job(store, &broken)["batch_id"].as_str().unwrap().to_owned();
            let summary = store.desktop_retry_failed_jobs_for_batch(paths, &batch).unwrap();
            assert!(summary.first_error.unwrap().contains("its saved folder cannot be used"), "{provider}");

            // Limits: one per minute, five queued, a daily number.
            let (first, _) = make(10);
            let (second, _) = make(11);
            admit_backlog(store, paths, &[first.clone(), second.clone()]);
            for id in [&first, &second] { make_due(store, id); }
            next_minute(store);
            meta(store, &format!("auto_retry_day_{provider}"), &format!("{}:200", now_ms().div_euclid(24 * HOUR)));
            assert!(pass(store, paths).is_empty(), "{provider}: the daily limit");
            meta(store, &format!("auto_retry_day_{provider}"), "0:0");
            assert_eq!(pass(store, paths).len(), 1, "{provider}");
            assert!(pass(store, paths).is_empty(), "{provider}: one per minute");
            for id in [&first, &second] { set_job(store, id, json!({"status":"canceled"})); }
        }
        // A stopped subscription: put back, and Retry parks it behind the stop.
        for provider in [Provider::Instagram, Provider::Tiktok] {
            let id = subscription(store, paths, provider, "stopped");
            let mut params = if provider == Provider::Instagram { instagram_params(20) } else { tiktok_params(20) };
            params["subscription_id"] = json!(id);
            let track = format!("{}_recurring", provider.name());
            let failed = migrated(store, "download_direct_url", &track, "failed", params, None);
            store.desktop_set_subscription_stopped(provider.name(), &id, true, "operator").unwrap();
            admit_backlog(store, paths, std::slice::from_ref(&failed));
            make_due(store, &failed);
            next_minute(store);
            assert!(pass(store, paths).is_empty());
            assert!(job(store, &failed)["auto_retry_not_before_ms"].as_i64().unwrap() > now_ms() + 50 * MINUTE);
            store.desktop_retry_job(paths, &failed).unwrap();
            assert!(claim_lane(store, paths, &track).is_none());
            assert_eq!(job(store, &failed)["wait_reason"], "subscription_stopped");
            store.desktop_set_subscription_stopped(provider.name(), &id, false, "operator").unwrap();
            assert_eq!(claim_lane(store, paths, &track).expect("restarted").id, failed);
        }
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k12_a_migrated_queued_download_gets_its_ticket_or_says_why_it_cannot_start() {
    with_store(|store, paths, _| {
        prepare(store);
        retries_ready(store, paths);
        let queued = |track: &str, kind: &str, params: Value| migrated(store, kind, track, "queued", params, None);
        let runs = [
            ("instagram_single", queued("instagram_single", "download_direct_url", instagram_params(1))),
            ("tiktok_single", queued("tiktok_single", "download_direct_url", tiktok_params(2))),
            ("other_video", queued("other_video", "download_direct_url", direct_params(3))),
            ("image_archive", queued("image_archive", "download_image_batch", image_params(4))),
        ];
        // It owned its media before the migration, as SQLite recorded it.
        let media = crate::library::canonical_media_source(tiktok_params(2)["url"].as_str().unwrap()).unwrap();
        store.query("UPSERT type::record('media_source_identity',string::slice($key,1)) SET service='tiktok', media_id=string::slice($media,1), active_job_id=$id RETURN NONE;",
            json!({"key":format!("~tiktok__{}", media.media_id),"media":format!("~{}", media.media_id),"id":runs[1].1})).unwrap();
        let mut broken = instagram_params(5);
        broken["output_dir"] = json!("..\\elsewhere");
        let broken = queued("instagram_single", "download_direct_url", broken);
        let owned = queued("tiktok_single", "download_direct_url", tiktok_params(6));
        let media = crate::library::canonical_media_source(tiktok_params(6)["url"].as_str().unwrap()).unwrap();
        store.query("CREATE library_item:own SET vv_id='own', source_uri='x', file_status='available' RETURN NONE;
            UPSERT type::record('media_source_identity',string::slice($key,1)) SET service='tiktok', media_id=string::slice($media,1), library_item_id='own' RETURN NONE;",
            json!({"key":format!("~tiktok__{}", media.media_id),"media":format!("~{}", media.media_id)})).unwrap();
        // A queued check of an image source kept that source from ever being due.
        let source = store.desktop_upsert_image_subscription(serde_json::from_value(json!({
            "title":"images","source_url":"https://example.org/gallery","active":true})).unwrap()).unwrap().id;
        let mut params = image_params(8);
        params["source_subscription_id"] = json!(source);
        let check = queued("image_archive", "download_image_batch", params);
        store.query("UPDATE type::record('image_subscription',$id) SET last_job_id=$job, last_queued_at_ms=1 RETURN NONE;", json!({"id":source,"job":check})).unwrap();
        assert!(store.desktop_enqueue_due_image_subscriptions(None).unwrap().is_empty());

        let receipt = store.desktop_prepare_legacy_queue_admission(paths).unwrap();
        assert_eq!((receipt.enrolled, receipt.held_by_reason.get("migrated_download").copied()), (4, Some(2)));
        assert_eq!((job(store, &broken)["wait_reason"].as_str(), job(store, &owned)["wait_reason"].as_str()),
            (Some("migrated_explicit_output"), Some("migrated_library_record")));
        assert_eq!(job(store, &check)["status"], "canceled");
        assert!(job(store, &check)["error"].as_str().unwrap().starts_with("[refresh-replaced]"));
        assert_eq!(store.desktop_enqueue_due_image_subscriptions(None).unwrap().len(), 1, "its source is checked again");
        for (track, id) in &runs {
            assert_eq!(claim_lane(store, paths, track).unwrap_or_else(|| panic!("{track}")).id, *id);
        }
        // A YouTube download of a removed video and a job no worker takes say it too.
        let youtube = queued("youtube_single", "download_direct_url",
            json!({"url":"https://www.youtube.com/watch?v=k12video001","provider":"youtube_yt_dlp_v1"}));
        store.query("UPSERT media_source_identity:youtube__k12video001 SET service='youtube', media_id='k12video001',
                canonical_url='https://www.youtube.com/watch?v=k12video001', active_job_id=$id RETURN NONE;
             CREATE playlist_exclusion:90 SET vv_id=90, service='youtube', media_id='k12video001', removed_at_ms=1 RETURN NONE;",
            json!({"id":youtube})).unwrap();
        let other = queued("localization", "asr_local", json!({}));
        // A restore that was queued before the migration is the operator's, and runs.
        let restore = queued("tiktok_recurring", "download_direct_url", {
            let mut params = tiktok_params(30);
            params["playlist_restore_event_id"] = json!(91);
            params
        });
        let media = crate::library::canonical_media_source(tiktok_params(30)["url"].as_str().unwrap()).unwrap();
        store.query("CREATE playlist_exclusion:91 SET vv_id=91, service='tiktok', media_id=string::slice($media,1), removed_at_ms=1,
            restore_job_id=$id, restore_attempt_no=1 RETURN NONE;", json!({"media":format!("~{}", media.media_id),"id":restore})).unwrap();
        assert_eq!(store.desktop_prepare_legacy_queue_admission(paths).unwrap().enrolled, 1);
        assert_eq!((job(store, &youtube)["wait_reason"].as_str(), job(store, &other)["wait_reason"].as_str()),
            (Some("migrated_removed"), Some("migrated_unsupported_job")));
        assert!(has_ticket(store, &restore) && claim_lane(store, paths, "tiktok_recurring").is_none_or(|work| work.id == restore));
        // A second start changes nothing.
        assert_eq!(store.desktop_prepare_legacy_queue_admission(paths).unwrap().enrolled, 0);
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k12_what_a_failed_image_check_did_not_save_is_taken_by_the_next_check() {
    with_store(|store, paths, _| {
        prepare(store);
        retries_ready(store, paths);
        let source = store.desktop_upsert_image_subscription(serde_json::from_value(json!({
            "title":"images","source_url":"https://example.org/gallery","active":true})).unwrap()).unwrap().id;
        let mut params = image_params(1);
        params["source_subscription_id"] = json!(source);
        let failed = migrated(store, "download_image_batch", "image_archive", "failed", params.clone(), None);
        params["source_subscription_id"] = json!(Uuid::new_v4().to_string());
        let orphan = migrated(store, "download_image_batch", "image_archive", "failed", params, None);
        admit_backlog(store, paths, &[failed.clone(), orphan.clone()]);
        assert_eq!((job(store, &failed)["auto_retry_class"].as_str(), job(store, &orphan)["auto_retry_class"].as_str()),
            (Some("ended:source_check"), Some("ended:source_gone")));
        let refused = store.desktop_retry_job(paths, &failed).unwrap_err();
        assert!(refused.contains("next check of its source"), "{refused}");
        // The failed job still holds an image, under its own name and under another address.
        let image = "https://example.org/pictures/one.jpg";
        let media = crate::library::canonical_media_source(image).unwrap();
        store.query("UPSERT type::record('media_source_identity',string::slice($key,1)) SET service=$service, media_id=string::slice($media,1),
            canonical_url=string::slice($url,1), active_job_id=$id, repair_state='downloading' RETURN NONE;",
            json!({"key":format!("~{}__{}", media.service, media.media_id),"service":media.service,"media":format!("~{}", media.media_id),
                "url":format!("~{image}"),"id":failed})).unwrap();
        let check = store.desktop_enqueue_image_subscription(&source, None).unwrap().remove(0).id;
        let work = claim_lane(store, paths, "image_archive").expect("the next check");
        assert_eq!(work.id, check);
        assert_eq!(store.image_admission_for_test(&work, image), "Acquire");
        // Another job that still runs keeps it.
        store.query("UPDATE media_source_identity SET active_job_id=$id RETURN NONE; UPDATE type::record('job',$id) SET status='running' RETURN NONE;",
            json!({"id":failed})).unwrap();
        assert_eq!(store.image_admission_for_test(&work, image), "Existing");
        // A check of this build that fails says the same.
        store.finish_trial_failure(&work, "connection reset", false).unwrap();
        assert_eq!(job(store, &check)["auto_retry_class"], "ended:source_check");
        assert!(job(store, &check)["auto_retry_not_before_ms"].is_null());
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k12_a_failed_restore_is_asked_for_again_while_the_removal_is_its_own() {
    with_store(|store, paths, root| {
        prepare(store);
        retries_ready(store, paths);
        for provider in Provider::ALL {
            let name = provider.name();
            let id = subscription(store, paths, provider, "source");
            queue_recurring(store, paths, provider, &id, 700, 1);
            let media = discovered(store, provider, &id, false)[0].0.clone();
            assert_eq!(exclude(store, provider, &id, &media), "removed");
            let event = discovered(store, provider, &id, true)[0].1.unwrap();
            let restore = || {
                let selections = serde_json::from_value(json!([{"media_id":media,"event_id":event}])).unwrap();
                let receipt = serde_json::to_value(store.desktop_playlist_restore_selected_in(paths, name, &id, selections).unwrap()).unwrap();
                assert_eq!(receipt["results"][0]["outcome"], "queued", "{name}: {receipt}");
            };
            restore();
            let work = claim_download(store, paths, provider).unwrap_or_else(|| panic!("{name}: the restore runs"));
            // The network was away.
            store.finish_trial_failure(&work, "connection reset by peer", false).unwrap();
            let row = job(store, &work.id);
            assert_eq!((row["auto_retry_class"].as_str(), row["auto_retry_provider"].as_str()), (Some("soon"), Some(name)), "{name}");
            make_due(store, &work.id);
            next_minute(store);
            assert_eq!(pass(store, paths), [work.id.clone()], "{name}: by itself");
            assert_eq!(job(store, &work.id)["auto_retry_count"], 1, "{name}");
            let again = claim_download(store, paths, provider).unwrap_or_else(|| panic!("{name}: the restore runs again"));
            assert_eq!((again.id.as_str(), again.params["playlist_restore_event_id"].as_i64()), (work.id.as_str(), Some(event)), "{name}");
            assert_eq!(discovered(store, provider, &id, true).len(), 1, "{name}: removed until it was published");
            store.finish_trial_failure(&again, "connection reset", false).unwrap();
            // Jobs > Retry asks for the same restore.
            assert_eq!(serde_json::to_value(store.desktop_retry_job(paths, &work.id).unwrap().status).unwrap(), "queued", "{name}");
            let again = claim_download(store, paths, provider).unwrap_or_else(|| panic!("{name}: after Retry"));
            store.finish_trial_failure(&again, "connection reset", false).unwrap();
            // A stopped subscription holds it.
            store.desktop_set_subscription_stopped(name, &id, true, "operator").unwrap();
            make_due(store, &work.id);
            next_minute(store);
            assert!(pass(store, paths).is_empty(), "{name}: stopped");
            assert!(job(store, &work.id)["auto_retry_not_before_ms"].as_i64().unwrap() > now_ms() + 50 * MINUTE, "{name}");
            store.desktop_set_subscription_stopped(name, &id, false, "operator").unwrap();
            // The removal now belongs to another event: nothing is restored any more.
            store.query("UPDATE playlist_exclusion SET restore_job_id=NULL WHERE vv_id=$event RETURN NONE;", json!({"event":event})).unwrap();
            make_due(store, &work.id);
            next_minute(store);
            assert!(pass(store, paths).is_empty(), "{name}: removed again");
            assert_eq!(job(store, &work.id)["auto_retry_class"], "ended:removed", "{name}");
            // Allowed again by the operator: it is an ordinary download.
            let url = serde_json::from_str::<Value>(job(store, &work.id)["params_json"].as_str().unwrap()).unwrap()["url"].as_str().unwrap().to_owned();
            assert!(store.desktop_allow_downloads_again(paths, &url).unwrap(), "{name}");
            assert_eq!(serde_json::to_value(store.desktop_retry_job(paths, &work.id).unwrap().status).unwrap(), "queued", "{name}");
            let ordinary = claim_download(store, paths, provider).unwrap_or_else(|| panic!("{name}: ordinary"));
            assert_eq!(ordinary.id, work.id);
            assert!(ordinary.params["playlist_restore_event_id"].is_null(), "{name}");
            store.cancel_trial_work(&ordinary.id).unwrap();
        }

        // A deleted library video that the operator asked for again.
        let folder = root.join("library");
        std::fs::create_dir_all(&folder).unwrap();
        library_file(store, "deleted", "https://www.youtube.com/watch?v=k12video900", &folder.join("gone.mkv"));
        store.query("UPDATE library_item:deleted SET file_status='operator_deleted' RETURN NONE;
            UPSERT media_source_identity:youtube__k12video900 SET service='youtube', media_id='k12video900',
                canonical_url='https://www.youtube.com/watch?v=k12video900', library_item_id='deleted', updated_at_ms=1 RETURN NONE;", json!({})).unwrap();
        let receipt = store.desktop_manual_deleted_redownload(paths, &["deleted".into()], None).unwrap();
        let id = receipt.results[0].job_id.clone().unwrap_or_else(|| panic!("{}", receipt.results[0].message));
        let work = claim(store, paths, &["youtube_single"]).expect("the replacement runs");
        assert_eq!(work.id, id);
        store.finish_trial_failure(&work, "download folder unreachable", false).unwrap();
        assert!(one(store, "SELECT VALUE file_redownload_authorized_job_id FROM ONLY library_item:deleted;", json!({})).is_null());
        make_due(store, &id);
        next_minute(store);
        assert_eq!(pass(store, paths), [id.clone()]);
        let work = claim(store, paths, &["youtube_single"]).expect("the replacement runs again");
        assert_eq!(work.params["operator_deleted_replacement_item_id"], "deleted");
        assert_eq!(status_of(store, "deleted"), "operator_deleted", "deleted until it was published");
        store.finish_trial_failure(&work, "connection reset", false).unwrap();
        // The record was removed: it stays removed.
        store.query("UPDATE media_source_identity:youtube__k12video900 SET library_item_id=NULL RETURN NONE; DELETE library_item:deleted RETURN NONE;", json!({})).unwrap();
        make_due(store, &id);
        next_minute(store);
        assert!(pass(store, paths).is_empty());
        assert_eq!(job(store, &id)["auto_retry_class"], "ended:removed");
    });
}
