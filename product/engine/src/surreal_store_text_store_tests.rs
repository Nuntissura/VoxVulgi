//! WP-0372-MT-03 (VV-0372-TD-004 to TD-012): engine free text is stored exactly, proven on the
//! pinned SurrealDB 4.0.1. A child of `surreal_retry_rules_store_tests`, so it uses its store
//! helpers; server-backed and `#[ignore]`d like them:
//!
//! `cargo test --lib wp0372 -- --ignored --nocapture --test-threads=2`
//!
//! Nothing outside the temporary directory is written and no network name is contacted.

use serde_json::{json, Value};
use uuid::Uuid;

use super::{claim_any, fail_refresh, forget_pacing, job, one, prepare, save_subscription, set_source, source, with_store};
use crate::surreal_store_text::{guard_artifact, guard_voice_report, with_text};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_providers::Provider;
use crate::surreal_trial_work_store::{bounded_reason, now_ms, TrialWork};

/// VV-0362-TD-010 A09 / VV-0372-TD-006: the shapes JSON `/rpc` re-parses, and texts that must
/// stay exactly as they are.
fn shapes() -> Vec<String> {
    let mut long = "x".repeat(4990);
    long.push_str("2004-02-29");
    vec![
        "2004-02-29".into(), "2024-05-01T12:00:00Z".into(), "a:b".into(), "mailto:x".into(), "tel:123".into(),
        "x:@summer".into(), "0f8fad5b-d9cb-469f-a165-70867728950e".into(), "D:\\x".into(), "D:\\\\x".into(),
        "250426".into(), "한국어 e\u{301}".into(), long,
    ]
}

/// The stored value and its `type::of`.
fn stored(store: &SurrealTrial, sql: &str, params: Value) -> (Value, String) {
    let row = one(store, sql, params);
    let row = if row[0].is_array() { row[0].clone() } else { row };
    (row[0].clone(), row[1].as_str().unwrap_or_default().to_owned())
}

fn assert_text(store: &SurrealTrial, what: &str, sql: &str, params: Value, expected: &str) {
    let (value, kind) = stored(store, sql, params);
    assert_eq!((value.as_str(), kind.as_str()), (Some(expected), "string"), "{what}: {}", &expected[..expected.len().min(40)]);
}

/// A running download attempt of `id` with its ticket and source identity, as a claim leaves it.
fn running_download(store: &SurrealTrial, id: &str, identity: &str, extra: Value) {
    store.query(
        "CREATE type::record('job',$id) SET vv_id=$id, type='download_direct_url', track='direct', lane='single',
            status='running', attempt_no=1, trial_claim_nonce='nonce', created_at_ms=1, params_json='{}' RETURN NONE;
         UPDATE type::record('job',$id) MERGE $extra RETURN NONE;
         CREATE type::record('trial_worker_ticket',$id) SET job_id=$id, attempt_no=1, enrolled_at_ms=1 RETURN NONE;
         CREATE type::record('media_source_identity',string::slice($identity,1)) SET service='direct',
            media_id=$id, active_job_id=$id, created_at_ms=1 RETURN NONE;",
        json!({"id":id,"identity":format!("~{identity}"),"extra":extra}),
    ).unwrap();
}

/// What `prepare_trial_success` hands `finish_trial_success` for a verified video.
fn publication(id: &str, identity: &str, item_id: &str, text: &str) -> Value {
    json!({
        "id":id,"attempt":1,"kind":"download_direct_url","status":"succeeded","claim_nonce":"nonce",
        "identity_id":format!("~{identity}"),"history_id":null,"history_limit":0,"now":now_ms(),
        "media_service":null,"media_id":null,"restore_event":null,"replacement_id":null,"verified_transient":false,
        "error":null,"item":{
            "vv_id":item_id,"created_at_ms":1,"source_type":"url_direct","source_uri":text,"title":text,
            "title_provenance":null,"title_problem":null,"media_path":text,"duration_ms":1,"width":1,"height":1,
            "container":text,"video_codec":text,"audio_codec":text,"thumbnail_path":text,"file_status":"available",
            "origin":"voxvulgi_download"},
        "lineage":{"item_id":item_id,"source_job_id":id,"recorded_at_ms":1},
        "provenance":{"item_id":item_id,"provider":"direct_http_v1","source_url":text,"rights_note":"not_collected",
            "attested_at_ms":1,"created_at_ms":1},
        "archive_key":null,"provider_subscription":null,"video_id":null,"image_source_id":null,"image_failure":null,
        "auto_retry":null,"image_error":null,"policy_outcome":null,
    })
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0372_publication_and_failure_store_library_text_exactly() {
    with_store(|store, _, _| {
        prepare(store);
        for (number, text) in shapes().iter().enumerate() {
            // Publication (FINISH, new item): every text column of the item and the provenance address.
            let (id, item) = (Uuid::new_v4().to_string(), Uuid::new_v4().to_string());
            let identity = format!("direct__p{number}");
            running_download(store, &id, &identity, json!({}));
            store.finish_trial_success(&publication(&id, &identity, &item, text)).unwrap();
            for field in ["title", "source_uri", "media_path", "thumbnail_path", "container", "video_codec", "audio_codec"] {
                assert_text(store, field, &format!("SELECT VALUE [{field}, type::of({field})] FROM ONLY type::record('library_item',$id);"),
                    json!({"id":item}), text);
            }
            assert_text(store, "provenance", "SELECT VALUE [source_url, type::of(source_url)] FROM ONLY type::record('ingest_provenance',$id);",
                json!({"id":item}), text);
            assert_eq!(one(store, "SELECT VALUE <string>vv_id FROM ONLY type::record('library_item',$id);", json!({"id":item})), json!(item),
                "the item id is a uuid reference, never guarded");

            // Failure (FINISH, no item): the job's error.
            let failed = Uuid::new_v4().to_string();
            running_download(store, &failed, &format!("direct__f{number}"), json!({}));
            let work = TrialWork::for_test(&failed, "download_direct_url",
                json!({"url":format!("https://example.org/f{number}.mkv")}), "nonce");
            store.finish_trial_failure(&work, text, false).unwrap();
            assert_text(store, "job.error", "SELECT VALUE [error, type::of(error)] FROM ONLY type::record('job',$id);",
                json!({"id":failed}), &bounded_reason(text));
        }

        // A repair moves an approved record to the new file; the cached availability of the new
        // path is invalidated by the exact path text (VV-0372-TD-011).
        let (id, repaired) = (Uuid::new_v4().to_string(), Uuid::new_v4().to_string());
        let identity = "direct__repair";
        running_download(store, &id, identity, json!({"missing_repair_item_id":repaired}));
        store.query(
            "CREATE type::record('library_item',$item) SET vv_id=$item, title='old', media_path=string::slice($old,1),
                file_status='available', created_at_ms=1 RETURN NONE;
             UPDATE type::record('media_source_identity',$identity) SET library_item_id=$item RETURN NONE;
             CREATE media_availability_observation:new_path SET path=string::slice($path,1), state='missing' RETURN NONE;
             CREATE media_availability_observation:other SET path=string::slice($elsewhere,1), state='missing' RETURN NONE;",
            json!({"item":repaired,"identity":identity,"path":"~2004-02-29","old":"~D:\\old.mkv","elsewhere":"~D:\\elsewhere.mkv"})).unwrap();
        store.finish_trial_success(&publication(&id, identity, &repaired, "2004-02-29")).unwrap();
        assert_text(store, "repaired media_path", "SELECT VALUE [media_path, type::of(media_path)] FROM ONLY type::record('library_item',$id);",
            json!({"id":repaired}), "2004-02-29");
        assert!(one(store, "SELECT VALUE invalidated_at_ms FROM ONLY media_availability_observation:new_path;", json!({})).is_number(),
            "the observation of the new path is invalidated");
        assert!(one(store, "SELECT VALUE invalidated_at_ms FROM ONLY media_availability_observation:other;", json!({})).is_null());
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0372_provider_failure_index_and_parent_titles_store_text_exactly() {
    with_store(|store, paths, _| {
        prepare(store);
        let id = save_subscription(store, paths, Provider::Tiktok, None, "texts", true);
        for text in shapes() {
            // A refresh failure: the job's error and the subscription's last error (providers FINISH).
            let row = fail_refresh(store, paths, Provider::Tiktok, &id, &text);
            for field in ["last_error", "last_error_message"] {
                assert_text(store, field, &format!("SELECT VALUE [{field}, type::of({field})] FROM ONLY type::record('tiktok_subscription',$id);"),
                    json!({"id":id}), &bounded_reason(&text));
            }
            assert_eq!(row["last_error"].as_str(), Some(bounded_reason(&text).as_str()));
            let failed = one(store, "SELECT VALUE <string>vv_id FROM job WHERE type=$kind AND status='failed' ORDER BY finished_at_ms DESC LIMIT 1;",
                json!({"kind":Provider::Tiktok.refresh_kind()}))[0].as_str().unwrap().to_owned();
            assert_text(store, "refresh job.error", "SELECT VALUE [error, type::of(error)] FROM ONLY type::record('job',$id);",
                json!({"id":failed}), &bounded_reason(&text));
        }

        // The parent refresh's target title (ENQUEUE_PARENT), for a title stored as text and for one
        // stored typed before WP-0372: the job holds the text the subscription row reads back as.
        for (number, text) in shapes().iter().enumerate() {
            let other = save_subscription(store, paths, Provider::Tiktok, None, &format!("parent{number}"), true);
            store.query("UPDATE type::record('tiktok_subscription',$id) SET title=string::slice($title,1) RETURN NONE;",
                json!({"id":other,"title":format!("~{text}")})).unwrap();
            let parent = store.enqueue_provider_refresh_for_test(paths, Provider::Tiktok, &other);
            assert_text(store, "parent target_title", "SELECT VALUE [target_title, type::of(target_title)] FROM ONLY type::record('job',$id);",
                json!({"id":parent}), text);
            store.query("UPDATE type::record('job',$id) SET status='canceled' RETURN NONE;", json!({"id":parent})).unwrap();
        }
        let typed = save_subscription(store, paths, Provider::Tiktok, None, "typed", true);
        set_source(store, Provider::Tiktok, &typed, json!({"title":"a:b"}));
        assert_eq!(one(store, "SELECT VALUE type::of(title) FROM ONLY type::record('tiktok_subscription',$id);", json!({"id":typed})), "record");
        let parent = store.enqueue_provider_refresh_for_test(paths, Provider::Tiktok, &typed);
        assert_text(store, "parent title of a typed row", "SELECT VALUE [target_title, type::of(target_title)] FROM ONLY type::record('job',$id);",
            json!({"id":parent}), "a:b");

        // An index publication (surreal_trial_provider_index.surql): child titles, the item address
        // and the membership snapshot.
        forget_pacing(store, paths, Provider::Tiktok);
        let work = claim_any(store, paths, Provider::Tiktok, true).expect("the parent refresh is claimed");
        assert_eq!(work.id, parent);
        let entries: Vec<(String, Option<String>, Option<i64>)> = shapes().into_iter().enumerate().map(|(number, text)|
            (format!("https://www.tiktok.com/@someone/video/{}", 7_400_000_000_000_000_100_u64 + number as u64), Some(text), Some(now_ms())))
            .collect();
        store.finish_provider_index(&work, Provider::Tiktok, &entries, None, paths).unwrap();
        for (url, title, _) in &entries {
            let title = title.as_deref().unwrap();
            let child = one(store, "SELECT VALUE [target_title, type::of(target_title)] FROM job WHERE batch_id=$parent AND string::contains(params_json, $url);",
                json!({"parent":parent,"url":url}));
            assert_eq!((child[0][0].as_str(), child[0][1].as_str()), (Some(title), Some("string")), "{url}");
            let member = one(store, "SELECT VALUE [source_url, type::of(source_url), title, type::of(title)] FROM provider_subscription_item
                WHERE subscription_id=$id AND source_url=$url;", json!({"id":typed,"url":url}));
            assert_eq!(member[0], json!([url, "string", title, "string"]), "{url}");
        }
        assert_eq!(one(store, "SELECT VALUE [source_url_snapshot, type::of(source_url_snapshot)] FROM media_source_membership
            WHERE source_subscription_id=$id LIMIT 1;", json!({"id":typed}))[0][1], "string");
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0372_auto_retry_class_and_reopened_history_store_text_exactly() {
    with_store(|store, paths, _| {
        prepare(store);
        // A failed image check whose source ends its retries: `ended:<reason>` is record-shaped.
        let image = Uuid::new_v4().to_string();
        store.query(
            "CREATE type::record('job',$id) SET vv_id=$id, type='download_image_batch', track='image_archive',
                lane='recurring', status='failed', attempt_no=1, created_at_ms=1, error='x',
                params_json=$params RETURN NONE;",
            json!({"id":image,"params":json!({"source_subscription_id":"gone-source"}).to_string()})).unwrap();
        store.auto_retry_admit_backlog(paths, &[image.clone()], now_ms()).unwrap();
        let (class, kind) = stored(store, "SELECT VALUE [auto_retry_class, type::of(auto_retry_class)] FROM ONLY type::record('job',$id);",
            json!({"id":image}));
        assert_eq!(kind, "string", "{class}");
        assert!(class.as_str().unwrap().starts_with("ended:"), "{class}");

        // A failed download queued again: its earlier error is kept in the attempt history.
        for (number, text) in shapes().iter().enumerate() {
            let url = format!("https://www.youtube.com/watch?v=wp372r{number:05}");
            let receipt = store.enqueue_desktop_video_urls(vec![url.clone()]).unwrap();
            let id = receipt["jobs"][0]["id"].as_str().unwrap().to_owned();
            store.query("UPDATE type::record('job',$id) SET status='failed', error=string::slice($error,1), finished_at_ms=2 RETURN NONE;",
                json!({"id":id,"error":format!("~{text}")})).unwrap();
            let again = store.enqueue_desktop_video_urls(vec![url]).unwrap();
            assert_eq!(again["results"][0]["status"], "reopened", "{again}");
            assert_text(store, "job_attempt.error", "SELECT VALUE [error, type::of(error)] FROM job_attempt WHERE job_id=$id;",
                json!({"id":id}), text);
            assert_eq!(job(store, &id)["attempt_no"], 2);
        }
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0372_nested_artifacts_reports_summaries_and_job_rows_store_text_exactly() {
    with_store(|store, _, _| {
        prepare(store);
        for text in shapes() {
            // A dub or job-type artifact (`$vv_artifact`): variant, path and each file path.
            let mut artifact = json!({"kind":"render","job_id":"0f8fad5b-d9cb-469f-a165-70867728950e","attempt_no":1,
                "variant_key":text,"path":text,"bytes":1,"sha256":"00","backend":"pyttsx3",
                "files":[{"kind":"voice_report","path":text},{"kind":"speech_stem","path":null}],"voice_clone_outcome":null});
            guard_artifact(&mut artifact);
            let row = one(store, &with_text("RETURN $vv_artifact($a);"), json!({"a":artifact}));
            let kinds = one(store, &with_text("LET $s = $vv_artifact($a); RETURN [type::of($s.variant_key), type::of($s.path),
                type::of($s.files[0].path), type::of($s.files[1].path), type::of($s.job_id)];"), json!({"a":artifact}));
            assert_eq!((row["variant_key"].as_str(), row["path"].as_str(), row["files"][0]["path"].as_str()),
                (Some(text.as_str()), Some(text.as_str()), Some(text.as_str())));
            assert_eq!(kinds, json!(["string", "string", "string", "null", "uuid"]), "ids keep their coercion");

            // A source voice reference report (`$vv_voice_report`).
            let mut report = json!({"bundles":[{"speaker_key":text,"candidate_path":text,"candidate_exists":true,
                "json_path":text,"clip_count":1,"total_duration_ms":1,"warnings":[text],"notes":[text],
                "clips":[{"segment_index":0,"start_ms":0,"end_ms":1,"duration_ms":1,"text_preview":text,"clip_path":text,"clip_exists":true}]}],
                "unavailable_speakers":[text],"errors":[{"speaker_key":text,"error":text}]});
            guard_voice_report(&mut report);
            let texts = one(store, &with_text("LET $r = $vv_voice_report($r); RETURN [$r.bundles[0].speaker_key, $r.bundles[0].candidate_path,
                $r.bundles[0].json_path, $r.bundles[0].warnings[0], $r.bundles[0].notes[0], $r.bundles[0].clips[0].text_preview,
                $r.bundles[0].clips[0].clip_path, $r.unavailable_speakers[0], $r.errors[0].speaker_key, $r.errors[0].error];"),
                json!({"r":report}));
            let all: Vec<&str> = texts.as_array().unwrap().iter().filter_map(Value::as_str).collect();
            assert_eq!(all, vec![text.as_str(); 10]);

            // Job rows written whole (`$vv_job_text`) and their attempt history (`$vv_attempt_text`).
            let kinds = one(store, &with_text("LET $j = $vv_strip($job, $vv_job_text); LET $h = $vv_strip($history, $vv_attempt_text);
                RETURN [$j.target_title, type::of($j.target_title), $h.error, type::of($h.error), type::of($h.job_id)];"),
                json!({"job":{"target_title":format!("~{text}")},"history":{"error":format!("~{text}"),"job_id":"0f8fad5b-d9cb-469f-a165-70867728950e"}}));
            assert_eq!(kinds, json!([text, "string", text, "string", "uuid"]));
        }
        // A library transfer run keeps the bundle path exactly (CREATE_RUN, APPLY_CHUNK).
        let kinds = one(store, &with_text("RETURN $vv_strip($summary, $vv_transfer_summary_text);"),
            json!({"summary":{"path":"~2004-02-29","libraries":1}}));
        assert_eq!(kinds, json!({"path":"2004-02-29","libraries":1}));
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0372_image_discovery_stores_instagram_media_ids_and_addresses_exactly() {
    with_store(|store, _, _| {
        prepare(store);
        let id = Uuid::new_v4().to_string();
        store.query(
            "CREATE type::record('job',$id) SET vv_id=$id, type='download_image_batch', track='image_archive', lane='single',
                status='running', attempt_no=1, trial_claim_nonce='nonce', created_at_ms=1, params_json='{}' RETURN NONE;
             CREATE type::record('trial_worker_ticket',$id) SET job_id=$id, attempt_no=1, enrolled_at_ms=1 RETURN NONE;",
            json!({"id":id})).unwrap();
        let work = TrialWork::for_test(&id, "download_image_batch", json!({}), "nonce");
        // `post:<shortcode>` is record-shaped: unguarded it was stored as a record.
        let admission = store.image_admission_for_test(&work, "https://www.instagram.com/p/WP372abc/");
        eprintln!("image admission: {admission}");
        let identity = one(store, "SELECT VALUE [media_id, type::of(media_id), canonical_url, type::of(canonical_url)]
            FROM media_source_identity WHERE service='instagram';", json!({}));
        eprintln!("identity: {identity}");
        assert_eq!(identity[0], json!(["post:WP372abc", "string", "https://www.instagram.com/p/WP372abc/", "string"]));
        let alias = one(store, "SELECT VALUE [media_id, type::of(media_id), source_url, type::of(source_url)] FROM media_source_alias;", json!({}));
        assert_eq!(alias[0], json!(["post:WP372abc", "string", "https://www.instagram.com/p/WP372abc/", "string"]));
        // The same image again: the stored alias is found by its address (dual read).
        assert_eq!(store.image_admission_for_test(&work, "https://www.instagram.com/p/WP372abc/"), admission);
    });
}

/// A13 (VV-0372-TD-009): the legacy YouTube refresh plan, snapshot and `matches` are unchanged; this
/// records admission (ADMIT), a manual check's claim, FINISH_FAILURE and the requeue sweep for an
/// ordinary, a colon-shaped and a date-shaped title, stored as text and stored typed, with a uuid
/// library id. The statements that decide these outcomes are byte-identical to HEAD e71d574 (only
/// FINISH_FAILURE gained `LET $error = string::slice($error, 1)`).
#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0372_legacy_youtube_refresh_outcomes_for_shaped_titles() {
    with_store(|store, paths, _| {
        prepare(store);
        super::retries_ready(store, paths);
        let library = "0f8fad5b-d9cb-469f-a165-70867728950e";
        let mut outcomes = serde_json::Map::new();
        for (case, title) in [("ordinary", "Ordinary channel"), ("colon", "a:b"), ("date", "2004-02-29")] {
            for typed in [false, true] {
                let name = format!("{case}_{}", if typed { "typed" } else { "text" });
                let id = save_subscription(store, paths, Provider::Youtube, None, &format!("wp372{case}{}", u8::from(typed)), true);
                if typed {
                    set_source(store, Provider::Youtube, &id, json!({"title":title,"library_id":library}));
                } else {
                    store.query("UPDATE type::record('youtube_subscription',$id) SET title=string::slice($t,1), library_id=$library RETURN NONE;",
                        json!({"id":id,"t":format!("~{title}"),"library":library})).unwrap();
                }
                let row = source(store, Provider::Youtube, &id);
                let title_type = one(store, "SELECT VALUE [type::of(title), type::of(library_id)] FROM ONLY type::record('youtube_subscription',$id);", json!({"id":id}));

                // ADMIT of a migrated refresh of this subscription.
                let migrated = Uuid::new_v4().to_string();
                store.query("CREATE type::record('job',$id) SET vv_id=$id, vv_sqlite_rowid=9, type='youtube_subscription_refresh_v1',
                        status='queued', track='youtube_recurring', lane='recurring', attempt_no=1, created_at_ms=1, params_json=$params RETURN NONE;",
                    json!({"id":migrated,"params":json!({"subscription_id":id,"source_page_url":row["source_url"]}).to_string()})).unwrap();
                let admission = serde_json::to_value(store.desktop_prepare_legacy_youtube_refreshes().unwrap()).unwrap();
                let migrated_status = job(store, &migrated)["status"].clone();
                store.query("UPDATE type::record('job',$id) SET status='canceled' RETURN NONE;", json!({"id":migrated})).unwrap();

                // A manual check: queued, claimed, failed (FINISH_FAILURE).
                let queued = std::panic::catch_unwind(std::panic::AssertUnwindSafe(||
                    store.enqueue_provider_refresh_for_test(paths, Provider::Youtube, &id))).ok();
                forget_pacing(store, paths, Provider::Youtube);
                let claimed = claim_any(store, paths, Provider::Youtube, true);
                let claimed_own = claimed.as_ref().map(|work| Some(&work.id) == queued.as_ref());
                let failure = claimed.as_ref().map(|work| {
                    store.finish_provider_refresh_failure(paths, work, Provider::Youtube, "connection reset").unwrap();
                    let row = job(store, &work.id);
                    json!([row["status"], row["error"]])
                });
                if let Some(work) = &claimed { store.query("UPDATE type::record('job',$id) SET status='canceled' WHERE status IN ['queued','running'] RETURN NONE;", json!({"id":work.id})).unwrap(); }
                // The sweep: a queued check of an unchanged subscription is left as it is.
                let swept = queued.as_ref().map(|_| {
                    let again = store.enqueue_provider_refresh_for_test(paths, Provider::Youtube, &id);
                    let count = store.requeue_changed_refreshes(paths).unwrap();
                    let status = job(store, &again)["status"].clone();
                    store.query("UPDATE job SET status='canceled' WHERE type='youtube_subscription_refresh_v1' AND status='queued' RETURN NONE;", json!({})).unwrap();
                    json!([count, status])
                });
                outcomes.insert(name, json!({"stored_types":title_type,"admission":admission,"migrated_status":migrated_status,
                    "queued":queued.is_some(),"claimed_own":claimed_own,"failure":failure,"sweep":swept}));
            }
        }
        let outcomes = Value::Object(outcomes);
        eprintln!("A13 outcomes: {}", serde_json::to_string_pretty(&outcomes).unwrap());
        // Ordinary titles behave as they always did, whichever way they were stored.
        for name in ["ordinary_text", "ordinary_typed"] {
            assert_eq!(outcomes[name]["admission"]["enrolled"], 1, "{name}");
            assert_eq!(outcomes[name]["claimed_own"], true, "{name}");
            assert_eq!(outcomes[name]["failure"], json!(["failed", "connection reset"]), "{name}");
            assert_eq!(outcomes[name]["sweep"][0], 0, "{name}");
        }
        // Colon-shaped titles stored as text match; a title stored typed (record or datetime) or a
        // date-shaped title never matches its echoed snapshot: the existing defect VV-0372-TD-009
        // records (the `<string>` cast of the re-sent title), unchanged by this packet. Such a check
        // is held as `changed` and the sweep replaces it.
        assert_eq!(outcomes["colon_text"]["admission"]["enrolled"], 1);
        assert_eq!(outcomes["colon_text"]["claimed_own"], true);
        assert_eq!(outcomes["colon_text"]["sweep"][0], 0);
        for name in ["colon_typed", "date_text", "date_typed"] {
            assert_eq!(outcomes[name]["admission"]["held_by_reason"]["changed"], 1, "{name}");
            assert_eq!(outcomes[name]["claimed_own"], Value::Null, "{name}");
            assert_eq!(outcomes[name]["sweep"], json!([1, "canceled"]), "{name}");
        }
    });
}
