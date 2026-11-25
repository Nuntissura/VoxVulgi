//! WP-0354 L1 to L8: behaviours restored on the SurrealDB store, proven against a real store.
//!
//! `SurrealTrial` is an HTTP client of a running server, so each test starts the pinned
//! `surreal.exe` on a temporary new profile; they are `#[ignore]`d like the other server-backed
//! tests and run with:
//!
//! `cargo test --lib surreal_lost_behaviour_store_tests -- --ignored --nocapture`
//!
//! Nothing outside the temporary directory is written and no network name is contacted.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::paths::AppPaths;
use crate::provider_metadata::{
    parse_provider_json_line, DisplayTitleProvenance, ProviderMetadataObservation, ProviderMetadataQuality,
    ProviderMetadataUpsertReceipt,
};
use crate::surreal_desktop_runtime::{DesktopSurrealRuntime, NativeProfileSeed};
use crate::surreal_provider_metadata::{
    metadata_sink_for_current_thread, register_job_metadata_sink, typed_text_key, ENUMERATION_METADATA_CHUNK_SIZE,
};
use crate::surreal_trial::SurrealTrial;
use crate::EngineError;

pub(crate) fn pinned_server() -> PathBuf {
    std::env::var_os("VOXVULGI_SURREALDB_EXE").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../desktop/src-tauri/runtime/surrealdb/surreal.exe"),
        PathBuf::from,
    )
}

/// Starts the pinned server on a new installed-layout profile, runs the scenario, and stops the
/// server whether or not the scenario panicked.
pub(crate) fn with_native_store(scenario: impl FnOnce(&SurrealTrial, &AppPaths, &Path)) {
    let cli = pinned_server();
    assert!(cli.is_file(), "pinned SurrealDB server missing: {}", cli.display());
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let profile = root.join("profile");
    fs::create_dir_all(profile.join("config")).unwrap();
    let paths = AppPaths::installed(profile.clone(), root.join("local").join("runtime"), "0.0.0").unwrap();
    let started = std::time::Instant::now();
    let mut runtime = DesktopSurrealRuntime::start_installed_with_migration(
        &profile, &cli,
        || NativeProfileSeed::for_paths(&paths),
        |_, _| Err("a new profile must not run the SQLite migration".into()),
    ).unwrap();
    eprintln!("native store ready in {:?}", started.elapsed());
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| scenario(runtime.store(), &paths, &root)));
    runtime.shutdown().unwrap();
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}

fn rows(store: &SurrealTrial, sql: &str, params: Value) -> Vec<Value> {
    store.query(sql, params).unwrap().pop().unwrap().as_array().cloned().unwrap_or_default()
}

fn count(store: &SurrealTrial, table: &str) -> i64 {
    store.query(&format!("RETURN (SELECT count() AS total FROM {table} GROUP ALL)[0].total ?? 0;"), json!({}))
        .unwrap()[0].as_i64().unwrap()
}

fn fixture(title: &str, quality: ProviderMetadataQuality, observed_at_ms: i64) -> ProviderMetadataObservation {
    ProviderMetadataObservation {
        service: "youtube".to_string(),
        media_id: "abc123".to_string(),
        raw_title: Some(title.to_string()),
        uploader_id: Some("channel-id".to_string()),
        uploader_name: Some("채널 日本語".to_string()),
        canonical_url: Some("https://www.youtube.com/watch?v=abc123".to_string()),
        source_url: Some("https://youtu.be/abc123".to_string()),
        published_at_ms: Some(123),
        thumbnail_url: Some("https://i.example/thumb.jpg".to_string()),
        provider_name: "yt-dlp".to_string(),
        provider_version: Some("2026.07.04".to_string()),
        capability_epoch: 7,
        quality,
        source_operation: "single_metadata".to_string(),
        source_job_id: Some("job-1".to_string()),
        source_subscription_id: None,
        observed_at_ms,
    }
}

fn metadata_row(store: &SurrealTrial, service: &str, media_id: &str) -> Value {
    store.query(
        "SELECT * FROM ONLY type::record('media_provider_metadata', $key);",
        json!({"key": typed_text_key(&[service, media_id])}),
    ).unwrap().remove(0)
}

fn clear_metadata(store: &SurrealTrial) {
    store.query(
        "DELETE media_provider_metadata RETURN NONE; DELETE media_provider_metadata_observation RETURN NONE;",
        json!({}),
    ).unwrap();
}

/// Every stored metadata value of both tables except the generated observation identity, sorted.
fn metadata_tables(store: &SurrealTrial) -> (Vec<String>, Vec<String>) {
    let table = |name: &str| {
        let mut rows: Vec<String> = rows(store, &format!("SELECT * OMIT id, observation_id FROM {name};"), json!({}))
            .iter().map(Value::to_string).collect();
        rows.sort();
        rows
    };
    (table("media_provider_metadata"), table("media_provider_metadata_observation"))
}

fn enumeration_observations(count: usize) -> Vec<ProviderMetadataObservation> {
    (0..count).map(|index| {
        let mut value = fixture("한국어 日本語", ProviderMetadataQuality::RemotePartial, 100 + index as i64);
        value.media_id = format!("enumeration-{index:02}");
        value
    }).collect()
}

fn decisions(receipts: Vec<ProviderMetadataUpsertReceipt>) -> Vec<(String, String, bool, String, String, i64, i64)> {
    receipts.into_iter().map(|receipt| (
        receipt.service, receipt.media_id, receipt.accepted, receipt.decision_reason, receipt.quality_class,
        receipt.quality_rank, receipt.observed_at_ms,
    )).collect()
}

/// Trace rows of this test process: `(event, details)`.
fn collected_trace() -> &'static std::sync::Mutex<Vec<(String, Value)>> {
    static TRACE: std::sync::OnceLock<std::sync::Mutex<Vec<(String, Value)>>> = std::sync::OnceLock::new();
    TRACE.get_or_init(Default::default)
}

fn provider_metadata_scenario(store: &SurrealTrial, paths: &AppPaths) {
    let tracing = crate::diagnostics::install_trace_sink(std::sync::Arc::new(|_, event, _, details| {
        collected_trace().lock().unwrap().push((event.to_owned(), details));
    }));
    // 1. Structured UTF-8 metadata is stored as it was reported; malformed UTF-8 never parses.
    let title = "한국어 日本語 😀 العربية\tline\n two";
    let bytes = serde_json::to_vec(&fixture(title, ProviderMetadataQuality::RemoteCanonical, 100)).unwrap();
    let parsed = parse_provider_json_line(&bytes).unwrap();
    let receipt = store.upsert_provider_metadata(paths, parsed).unwrap();
    assert!(receipt.accepted && receipt.decision_reason == "new_identity", "{receipt:?}");
    let stored = metadata_row(store, "youtube", "abc123");
    assert_eq!(stored["raw_title"].as_str(), Some(title));
    assert_eq!(stored["normalized_title"].as_str(), Some("한국어 日本語 😀 العربية line two"));
    assert_eq!(stored["uploader_name"].as_str(), Some("채널 日本語"));
    assert_eq!((stored["quality_class"].as_str(), stored["quality_rank"].as_i64()), (Some("remote_canonical"), Some(40)));
    assert_eq!((stored["observed_at_ms"].as_i64(), stored["updated_at_ms"].as_i64()), (Some(100), Some(100)));
    assert!(stored["source_subscription_id"].is_null(), "{stored}");
    assert!(parse_provider_json_line(b"{\"raw_title\":\"bad\xff\"}").is_err());
    // The receipt's observation is the stored history row, readable by the migration's key.
    let history = store.query(
        "SELECT * FROM ONLY type::record('media_provider_metadata_observation', $key);",
        json!({"key": typed_text_key(&[&receipt.observation_id])}),
    ).unwrap().remove(0);
    assert_eq!((history["accepted"].as_i64(), history["decision_reason"].as_str()), (Some(1), Some("new_identity")));
    assert_eq!(history["media_id"].as_str(), Some("abc123"));
    let payload: ProviderMetadataObservation = serde_json::from_str(history["payload_json"].as_str().unwrap()).unwrap();
    assert_eq!(payload.raw_title.as_deref(), Some(title));
    // The index the readers use finds the row by its stored text.
    let indexed = rows(store,
        "SELECT VALUE raw_title FROM media_provider_metadata WITH INDEX idx_vv_provider_metadata_source \
         WHERE service = 'youtube' AND media_id = 'abc123';", json!({}));
    assert_eq!(indexed, [json!(title)]);
    clear_metadata(store);

    // 2. Quality and time precedence reject a regression and keep every report as history.
    assert!(store.upsert_provider_metadata(paths, fixture("Canonical title", ProviderMetadataQuality::RemoteCanonical, 200)).unwrap().accepted);
    let lower = store.upsert_provider_metadata(paths, fixture("filename_abc123", ProviderMetadataQuality::Filename, 300)).unwrap();
    assert_eq!((lower.accepted, lower.decision_reason.as_str()), (false, "lower_quality_rejected"));
    let older = store.upsert_provider_metadata(paths, fixture("Older title", ProviderMetadataQuality::RemoteCanonical, 100)).unwrap();
    assert_eq!((older.accepted, older.decision_reason.as_str()), (false, "older_observation_rejected"));
    let equal = store.upsert_provider_metadata(paths, fixture("Conflicting equal-time title", ProviderMetadataQuality::RemoteCanonical, 200)).unwrap();
    assert_eq!((equal.accepted, equal.decision_reason.as_str()), (false, "same_quality_equal_timestamp_rejected"));
    assert_eq!(metadata_row(store, "youtube", "abc123")["raw_title"].as_str(), Some("Canonical title"));
    assert_eq!(count(store, "media_provider_metadata_observation"), 4);
    assert_eq!(count(store, "media_provider_metadata"), 1);
    assert_eq!(rows(store, "SELECT VALUE accepted FROM media_provider_metadata_observation WHERE accepted IN [1,true];", json!({})).len(), 1);
    // A newer report of the same class wins, and a field it does not carry keeps its value.
    let mut newer = fixture("unused", ProviderMetadataQuality::RemoteCanonical, 250);
    newer.raw_title = None;
    newer.thumbnail_url = None;
    newer.uploader_name = Some("New uploader".into());
    newer.source_job_id = None;
    let newer = store.upsert_provider_metadata(paths, newer).unwrap();
    assert_eq!((newer.accepted, newer.decision_reason.as_str()), (true, "same_quality_newer"));
    let stored = metadata_row(store, "youtube", "abc123");
    assert_eq!(stored["raw_title"].as_str(), Some("Canonical title"), "an absent title keeps the stored one");
    assert_eq!(stored["normalized_title"].as_str(), Some("canonical title"));
    assert_eq!(stored["thumbnail_url"].as_str(), Some("https://i.example/thumb.jpg"));
    assert_eq!(stored["uploader_name"].as_str(), Some("New uploader"));
    assert_eq!(stored["source_job_id"].as_str(), Some("job-1"));
    assert_eq!((stored["observed_at_ms"].as_i64(), stored["updated_at_ms"].as_i64()), (Some(250), Some(250)));
    clear_metadata(store);
    // A higher class wins even when it is older.
    assert!(store.upsert_provider_metadata(paths, fixture("file name", ProviderMetadataQuality::Filename, 900)).unwrap().accepted);
    let higher = store.upsert_provider_metadata(paths, fixture("Remote title", ProviderMetadataQuality::RemoteCanonical, 100)).unwrap();
    assert_eq!((higher.accepted, higher.decision_reason.as_str()), (true, "higher_quality"));
    let stored = metadata_row(store, "youtube", "abc123");
    assert_eq!((stored["raw_title"].as_str(), stored["quality_rank"].as_i64(), stored["observed_at_ms"].as_i64()),
        (Some("Remote title"), Some(40), Some(100)));
    clear_metadata(store);

    // 3. A batch is atomic and returns one receipt per observation, in order.
    let mut second = fixture("두 번째 제목", ProviderMetadataQuality::RemoteCanonical, 101);
    second.media_id = "second-id".to_string();
    let receipts = store.upsert_provider_metadata_batch(
        paths, vec![fixture("첫 번째 제목", ProviderMetadataQuality::RemoteCanonical, 100), second],
    ).unwrap();
    assert_eq!(receipts.iter().map(|receipt| (receipt.media_id.as_str(), receipt.accepted)).collect::<Vec<_>>(),
        [("abc123", true), ("second-id", true)]);
    let mut invalid = fixture("invalid batch member", ProviderMetadataQuality::RemoteCanonical, 102);
    invalid.media_id = " ".to_string();
    let mut would_be_valid = fixture("must roll back", ProviderMetadataQuality::RemoteCanonical, 102);
    would_be_valid.media_id = "rollback-id".to_string();
    assert!(store.upsert_provider_metadata_batch(paths, vec![would_be_valid, invalid]).is_err());
    assert!(metadata_row(store, "youtube", "rollback-id").is_null());
    assert_eq!((count(store, "media_provider_metadata"), count(store, "media_provider_metadata_observation")), (2, 2));
    // A statement that fails for the second member leaves nothing of the first.
    store.query(
        "DEFINE EVENT wp0354_abort ON TABLE media_provider_metadata_observation \
         WHEN $event = 'CREATE' AND $after.media_id IN ['owned-second-rollback', 'enumeration-17'] \
         THEN { THROW 'owned observation abort' };", json!({}),
    ).unwrap();
    let mut first = fixture("first must roll back", ProviderMetadataQuality::RemoteCanonical, 100);
    first.media_id = "owned-first-rollback".to_string();
    let mut aborting = fixture("second aborts", ProviderMetadataQuality::RemoteCanonical, 101);
    aborting.media_id = "owned-second-rollback".to_string();
    let error = store.upsert_provider_metadata_batch(paths, vec![first, aborting]).unwrap_err();
    assert!(matches!(error, EngineError::DatabaseRuntime(_)), "{error:?}");
    for media_id in ["owned-first-rollback", "owned-second-rollback"] {
        assert!(metadata_row(store, "youtube", media_id).is_null(), "{media_id} must not be stored");
    }
    assert_eq!((count(store, "media_provider_metadata"), count(store, "media_provider_metadata_observation")), (2, 2));
    clear_metadata(store);

    // 4. An enumeration whose second chunk fails keeps its first chunk and reports the failure.
    let mut completed = Vec::new();
    let error = store.upsert_provider_metadata_enumeration_controlled(paths, enumeration_observations(40), |count| {
        completed.push(count);
        Ok(())
    }).unwrap_err();
    assert!(matches!(error, EngineError::DatabaseRuntime(_)), "{error:?}");
    assert_eq!(completed, vec![ENUMERATION_METADATA_CHUNK_SIZE]);
    assert_eq!((count(store, "media_provider_metadata"), count(store, "media_provider_metadata_observation")), (16, 16));
    for media_id in ["enumeration-16", "enumeration-17", "enumeration-32"] {
        assert!(metadata_row(store, "youtube", media_id).is_null(), "{media_id} must not be stored");
    }
    store.query("REMOVE EVENT wp0354_abort ON TABLE media_provider_metadata_observation;", json!({})).unwrap();
    clear_metadata(store);

    // 5. A late invalid member is rejected before any chunk is written.
    let mut values = enumeration_observations(35);
    values[34].media_id = " ".to_string();
    let mut callbacks = 0;
    assert!(store.upsert_provider_metadata_enumeration_controlled(paths, values, |_| {
        callbacks += 1;
        Ok(())
    }).is_err());
    assert_eq!((callbacks, count(store, "media_provider_metadata"), count(store, "media_provider_metadata_observation")), (0, 0, 0));

    // 6. Chunked and single-transaction writes of the same ordered observations, duplicates of
    //    one identity included, take the same decisions and leave the same rows.
    let mut values = enumeration_observations(35);
    values[16] = values[0].clone();
    values[32] = values[1].clone();
    values[32].quality = ProviderMetadataQuality::RemoteCanonical;
    values[32].observed_at_ms = 1;
    values[34] = values[0].clone();
    values[34].quality = ProviderMetadataQuality::Imported;
    values[34].observed_at_ms = 9999;
    let expected = decisions(store.upsert_provider_metadata_batch(paths, values.clone()).unwrap());
    let atomic_rows = metadata_tables(store);
    assert_eq!(expected[16].3, "same_quality_equal_timestamp_rejected");
    assert_eq!(expected[32].3, "higher_quality");
    assert_eq!(expected[34].3, "lower_quality_rejected");
    assert_eq!((atomic_rows.0.len(), atomic_rows.1.len()), (32, 35));
    clear_metadata(store);
    let mut completed = Vec::new();
    let actual = store.upsert_provider_metadata_enumeration_controlled(paths, values, |count| {
        // Each chunk is committed before the next starts: another reader sees it already.
        assert_eq!(self::count(store, "media_provider_metadata_observation"), count as i64);
        completed.push(count);
        Ok(())
    }).unwrap();
    assert_eq!(completed, vec![16, 32, 35]);
    assert_eq!(decisions(actual), expected);
    assert_eq!(metadata_tables(store), atomic_rows);
    clear_metadata(store);

    // 7. The library readers show a stored remote title and refuse a damaged one.
    store.query(
        "CREATE type::record('library_item', 'item-1') CONTENT $item RETURN NONE; \
         CREATE type::record('media_source_identity', 'youtube__abc123') CONTENT $identity RETURN NONE;",
        json!({
            "item": {
                "vv_id": "item-1", "created_at_ms": 1, "source_type": "local_file", "source_uri": "C:/media/file.mkv",
                "title": "Imported clean title", "media_path": "C:/media/file.mkv", "duration_ms": 1000,
                "width": 16, "height": 16, "container": "mkv", "video_codec": "h264", "audio_codec": "aac",
                "thumbnail_path": null, "file_status": "available", "library_id": "default",
            },
            "identity": {
                "service": "youtube", "media_id": "abc123", "canonical_url": "https://www.youtube.com/watch?v=abc123",
                "library_item_id": "item-1", "created_at_ms": 1, "updated_at_ms": 1,
            },
        }),
    ).unwrap();
    let shown = |store: &SurrealTrial| {
        let item = store.desktop_list_library_items(10, 0, Some("all")).unwrap().into_iter()
            .find(|item| item.id == "item-1").unwrap();
        (item.title, item.title_provenance)
    };
    assert_eq!(shown(store), ("Imported clean title".to_string(), Some(DisplayTitleProvenance::ImportedOrFile)));
    store.upsert_provider_metadata(paths, fixture("Remote title", ProviderMetadataQuality::RemoteCanonical, 100)).unwrap();
    assert_eq!(shown(store), ("Remote title".to_string(), Some(DisplayTitleProvenance::CanonicalRemote)));
    store.upsert_provider_metadata(paths, fixture("COMPL\u{fffd}XITY", ProviderMetadataQuality::RemoteCanonical, 200)).unwrap();
    assert_eq!(shown(store), ("Imported clean title".to_string(), Some(DisplayTitleProvenance::ImportedOrFile)));
    clear_metadata(store);

    // 8. The shared provider code stores through the sink of the attempt its worker thread runs.
    assert!(metadata_sink_for_current_thread().is_none());
    let job_id = "0b0f3c52-6f0e-4d8e-9a53-2f4a5a3f9a11";
    {
        let _sink = register_job_metadata_sink(
            store, paths, job_id, Some("subscription-1"), Some("https://www.youtube.com/@channel"),
        );
        let sink = metadata_sink_for_current_thread().expect("the registering thread finds its sink");
        assert_eq!((sink.job_id(), sink.subscription_id()), (job_id, Some("subscription-1")));
        assert!(std::thread::spawn(|| metadata_sink_for_current_thread().is_none()).join().unwrap(),
            "another thread has no sink");
        // A single download: the line printed before transfer and the one after it.
        let info = json!({
            "id": "dQw4w9WgXcQ", "title": "제목 single", "webpage_url": "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "extractor": "youtube", "uploader": "Uploader", "channel_id": "UC123", "timestamp": 1_700_000_000,
            "thumbnail": "https://i.example/t.jpg",
        });
        let stdout = format!("[download] 10%\nVV_MEDIA_PRE:{info}\nnoise\nVV_MEDIA_POST:{info}\n");
        assert!(crate::jobs::ingest_ytdlp_download_metadata(paths, &sink, stdout.as_bytes(), "https://youtu.be/dQw4w9WgXcQ").unwrap());
        assert!(!crate::jobs::ingest_ytdlp_download_metadata(paths, &sink, b"no metadata line\n", "https://youtu.be/dQw4w9WgXcQ").unwrap());
        let stored = metadata_row(store, "youtube", "dQw4w9WgXcQ");
        assert_eq!(stored["raw_title"].as_str(), Some("제목 single"));
        assert_eq!(stored["source_operation"].as_str(), Some("single_download"));
        assert_eq!(stored["published_at_ms"].as_i64(), Some(1_700_000_000_000));
        assert_eq!(stored["source_subscription_id"].as_str(), Some("subscription-1"));
        assert_eq!(stored["source_job_id"].as_str(), Some(job_id));
        assert_eq!(stored["quality_class"].as_str(), Some("remote_canonical"));
        // A flat source index: every entry with an identity, in chunks.
        let flat: String = (0..20).map(|index| format!(
            "{}\n", json!({"id": format!("flat{index:07}"), "title": format!("Flat {index}"),
                "url": format!("https://www.youtube.com/watch?v=flat{index:07}"), "ie_key": "Youtube"}),
        )).collect::<String>() + "not json\n{\"id\":\"no-url\"}\n";
        crate::jobs::persist_flat_enumeration_metadata(flat.as_bytes()).unwrap();
        let flat_rows = rows(store,
            "SELECT media_id, raw_title, quality_class, source_job_id, source_subscription_id FROM media_provider_metadata \
             WITH INDEX idx_vv_provider_metadata_source WHERE service = 'youtube' AND source_operation = 'flat_enumeration';",
            json!({}));
        assert_eq!(flat_rows.len(), 20, "{flat_rows:?}");
        assert!(flat_rows.iter().all(|row| row["source_subscription_id"] == "subscription-1" && row["source_job_id"] == job_id));
        // Publication dates resolved for a refresh are stored and answer the next lookup.
        crate::jobs::playlist_index::date_resolution_store_scenario(store);
    }
    assert!(metadata_sink_for_current_thread().is_none(), "the sink ends with its attempt");
    let before = (count(store, "media_provider_metadata"), count(store, "media_provider_metadata_observation"));
    crate::jobs::persist_flat_enumeration_metadata(b"{\"id\":\"flat9999999\",\"url\":\"https://www.youtube.com/watch?v=flat9999999\"}\n").unwrap();
    assert_eq!((count(store, "media_provider_metadata"), count(store, "media_provider_metadata_observation")), before,
        "nothing is written without a sink");
    if tracing {
        let trace = collected_trace().lock().unwrap();
        let named = |event: &str| trace.iter().filter(|row| row.0 == event).count();
        assert!(named("provider_metadata_batch_phase") > 0 && named("provider_metadata_enumeration_persistence") > 0);
        let failed = trace.iter().filter(|row| row.1["outcome"] == "failed").count();
        assert!(failed >= 3, "the refused and aborted writes are traced as failed: {failed}");
        let text = serde_json::to_string(&*trace.iter().map(|row| &row.1).collect::<Vec<_>>()).unwrap();
        assert!(!text.contains("제목") && !text.contains("dQw4w9WgXcQ") && !text.contains("abort"),
            "no title, identity or store text in a trace row");
        eprintln!("trace rows: {} batch, {} enumeration, {failed} failed",
            named("provider_metadata_batch_phase"), named("provider_metadata_enumeration_persistence"));
    }
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0354_l1_provider_metadata_on_the_surrealdb_store() {
    with_native_store(|store, paths, _| provider_metadata_scenario(store, paths));
}

/// The read a download publication does before it replaces a record's file: the stored paths of
/// the authorized replacement and of the job's missing-file repair target, and nothing else.
#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0354_publication_reads_the_paths_it_is_about_to_replace() {
    with_native_store(|store, _, _| {
        let job = "00000000-0000-4000-8000-00000000aaaa";
        store.query(
            "CREATE type::record('library_item', 'old-repair') CONTENT { vv_id: 'old-repair', media_path: 'C:/media/repair.mp4' } RETURN NONE;
             CREATE type::record('library_item', 'old-replacement') CONTENT { vv_id: 'old-replacement', media_path: 'C:/media/replacement.mp4' } RETURN NONE;
             CREATE type::record('job', $job) CONTENT { vv_id: $job, missing_repair_item_id: 'old-repair' } RETURN NONE;
             CREATE type::record('job', 'plain-job') CONTENT { vv_id: 'plain-job' } RETURN NONE;",
            json!({"job": job}),
        ).unwrap();
        let read = |id: &str, replacement: Value| store.query(
            crate::surreal_trial_work_store::PUBLICATION_PREVIOUS_PATHS, json!({"id": id, "replacement_id": replacement}),
        ).unwrap().pop().unwrap();
        assert_eq!(read(job, Value::Null), json!(["C:/media/repair.mp4"]));
        assert_eq!(read("plain-job", json!("old-replacement")), json!(["C:/media/replacement.mp4"]));
        assert_eq!(read(job, json!("old-replacement")), json!(["C:/media/replacement.mp4", "C:/media/repair.mp4"]));
        assert_eq!(read("plain-job", Value::Null), json!([]), "a new item replaces nothing");
        assert_eq!(read("no-such-job", json!("no-such-item")), json!([]));
    });
}
