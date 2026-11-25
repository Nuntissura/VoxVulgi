//! Provider metadata writes on the SurrealDB store (WP-0354 L1).
//!
//! The SQLite desktop stored what a provider reported about one media identity (title, uploader,
//! URLs, publication time, thumbnail) in `media_provider_metadata`, and every report it ever saw
//! in `media_provider_metadata_observation` with the decision taken for it. This is that write on
//! SurrealDB: the same precedence (a higher quality class wins; the same class wins only when it
//! is newer; an equal timestamp, a lower class and an older report are kept as history and
//! rejected), the same receipt, the same batch atomicity and the same 16-per-transaction
//! enumeration chunks.
//!
//! Rows have the shape and record key the SQLite migration gives them, so the readers of migrated
//! rows read new rows unchanged: the metadata row is keyed by the SHA-256 of the JSON
//! `[["str",service],["str",media_id]]`, an observation by the SHA-256 of `[["str",id]]`.
//!
//! The shared provider code is not told its store. A worker registers a [`JobMetadataSink`] for
//! the attempt it executes on its thread; nothing is written without one.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::paths::AppPaths;
use crate::provider_metadata::{
    normalize_provider_metadata_observation, normalize_title_for_search, ProviderMetadataObservation,
    ProviderMetadataUpsertReceipt,
};
use crate::surreal_trial::SurrealTrial;
use crate::{EngineError, Result};

/// Observations one enumeration transaction holds, as in the SQLite enumeration writer.
pub(crate) const ENUMERATION_METADATA_CHUNK_SIZE: usize = 16;
/// The store reports a write-write conflict as retryable; a metadata write is small and safe to
/// repeat because nothing of a conflicted transaction is kept.
const CONFLICT_ATTEMPTS: usize = 4;
/// The transfer prefixes text with this so the server stores it as text, never as a record link,
/// UUID or datetime that merely looks like one.
const TEXT_SENTINEL: char = '~';

/// One transaction for the whole batch. Each entry reads the row as the entries before it left
/// it, so two observations of one identity in a batch are decided in order, as the SQLite loop
/// decided them. Record ids are addressed directly; no table is scanned.
const UPSERT_BATCH: &str = r#"
BEGIN TRANSACTION;
FOR $entry IN $entries {
    LET $row = object::from_entries(object::entries($entry.row).map(|$field| [
        $field[0],
        IF type::is_string($field[1]) AND string::starts_with($field[1], '~') {
            string::slice($field[1], 1)
        } ELSE { $field[1] }
    ]));
    LET $key = type::record('media_provider_metadata', $entry.key);
    LET $decision = IF $key.service = NONE { 'new_identity' }
        ELSE IF $entry.rank > $key.quality_rank { 'higher_quality' }
        ELSE IF $entry.rank = $key.quality_rank AND $entry.at > $key.observed_at_ms { 'same_quality_newer' }
        ELSE IF $entry.rank = $key.quality_rank AND $entry.at = $key.observed_at_ms {
            'same_quality_equal_timestamp_rejected'
        }
        ELSE IF $entry.rank < $key.quality_rank { 'lower_quality_rejected' }
        ELSE { 'older_observation_rejected' };
    LET $accepted = $decision IN ['new_identity', 'higher_quality', 'same_quality_newer'];
    CREATE type::record('media_provider_metadata_observation', $entry.observation_key) CONTENT {
        observation_id: $row.observation_id, service: $row.service, media_id: $row.media_id,
        observed_at_ms: $entry.at, provider_name: $row.provider_name,
        provider_version: $row.provider_version, capability_epoch: $row.capability_epoch,
        quality_class: $row.quality_class, quality_rank: $entry.rank,
        source_operation: $row.source_operation, source_job_id: $row.source_job_id,
        source_subscription_id: $row.source_subscription_id, payload_json: $row.payload_json,
        accepted: IF $accepted { 1 } ELSE { 0 }, decision_reason: $decision
    } RETURN NONE;
    IF $decision = 'new_identity' {
        CREATE $key CONTENT {
            service: $row.service, media_id: $row.media_id, raw_title: $row.raw_title,
            normalized_title: $row.normalized_title, uploader_id: $row.uploader_id,
            uploader_name: $row.uploader_name, canonical_url: $row.canonical_url,
            source_url: $row.source_url, published_at_ms: $row.published_at_ms,
            thumbnail_url: $row.thumbnail_url, provider_name: $row.provider_name,
            provider_version: $row.provider_version, capability_epoch: $row.capability_epoch,
            quality_class: $row.quality_class, quality_rank: $entry.rank,
            source_operation: $row.source_operation, source_job_id: $row.source_job_id,
            source_subscription_id: $row.source_subscription_id, observed_at_ms: $entry.at,
            updated_at_ms: $entry.at
        } RETURN NONE;
    } ELSE IF $accepted {
        UPDATE $key SET raw_title = $row.raw_title ?? raw_title,
            normalized_title = $row.normalized_title ?? normalized_title,
            uploader_id = $row.uploader_id ?? uploader_id,
            uploader_name = $row.uploader_name ?? uploader_name,
            canonical_url = $row.canonical_url ?? canonical_url,
            source_url = $row.source_url ?? source_url,
            published_at_ms = $row.published_at_ms ?? published_at_ms,
            thumbnail_url = $row.thumbnail_url ?? thumbnail_url,
            provider_name = $row.provider_name,
            provider_version = $row.provider_version ?? provider_version,
            capability_epoch = $row.capability_epoch, quality_class = $row.quality_class,
            quality_rank = $entry.rank, source_operation = $row.source_operation,
            source_job_id = $row.source_job_id ?? source_job_id,
            source_subscription_id = $row.source_subscription_id ?? source_subscription_id,
            observed_at_ms = $entry.at, updated_at_ms = $entry.at RETURN NONE;
    };
};
RETURN { decisions: (SELECT VALUE [<string> record::id(id), accepted, decision_reason]
    FROM $entries.map(|$entry| type::record('media_provider_metadata_observation', $entry.observation_key))) };
COMMIT TRANSACTION;
"#;

/// Record key of a row whose SQLite primary key was these text columns: the SHA-256 of the
/// compact JSON `[["str", a], ["str", b], ...]`, as the migration computes it.
pub(crate) fn typed_text_key(primary: &[&str]) -> String {
    let typed: Vec<Value> = primary.iter().map(|part| json!(["str", part])).collect();
    hex::encode(Sha256::digest(Value::Array(typed).to_string()))
}

fn is_canonical_uuid(text: &str) -> bool {
    text.len() == 36 && text.bytes().enumerate().all(|(index, byte)| match index {
        8 | 13 | 18 | 23 => byte == b'-',
        _ => byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte),
    })
}

/// A field value in the transfer's transport form: text carries the sentinel, except a canonical
/// UUID in an `_id` field, which the migration also sends as it is.
fn transport(field: &str, value: Option<&str>) -> Value {
    match value {
        None => Value::Null,
        Some(text) if field.ends_with("_id") && is_canonical_uuid(text) => json!(text),
        Some(text) => json!(format!("{TEXT_SENTINEL}{text}")),
    }
}

struct Entry {
    observation: ProviderMetadataObservation,
    observation_id: String,
    observation_key: String,
}

fn entry_value(entry: &Entry) -> Result<Value> {
    let observation = &entry.observation;
    let payload_json = serde_json::to_string(observation)?;
    let normalized_title = observation.raw_title.as_deref().map(normalize_title_for_search);
    let mut row = Map::new();
    let text: [(&str, Option<&str>); 15] = [
        ("observation_id", Some(&entry.observation_id)),
        ("service", Some(&observation.service)),
        ("media_id", Some(&observation.media_id)),
        ("raw_title", observation.raw_title.as_deref()),
        ("normalized_title", normalized_title.as_deref()),
        ("uploader_id", observation.uploader_id.as_deref()),
        ("uploader_name", observation.uploader_name.as_deref()),
        ("canonical_url", observation.canonical_url.as_deref()),
        ("source_url", observation.source_url.as_deref()),
        ("thumbnail_url", observation.thumbnail_url.as_deref()),
        ("provider_name", Some(&observation.provider_name)),
        ("provider_version", observation.provider_version.as_deref()),
        ("quality_class", Some(observation.quality.as_str())),
        ("source_operation", Some(&observation.source_operation)),
        ("payload_json", Some(&payload_json)),
    ];
    for (field, value) in text {
        row.insert(field.into(), transport(field, value));
    }
    row.insert("source_job_id".into(), transport("source_job_id", observation.source_job_id.as_deref()));
    row.insert(
        "source_subscription_id".into(),
        transport("source_subscription_id", observation.source_subscription_id.as_deref()),
    );
    row.insert("published_at_ms".into(), json!(observation.published_at_ms));
    row.insert("capability_epoch".into(), json!(observation.capability_epoch));
    Ok(json!({
        "key": typed_text_key(&[&observation.service, &observation.media_id]),
        "observation_key": entry.observation_key,
        "rank": observation.quality.rank(),
        "at": observation.observed_at_ms,
        "row": row,
    }))
}

#[derive(Default)]
struct BatchTiming {
    batch_count: usize,
    committed_count: usize,
    started_at_ms: i64,
    phase: &'static str,
    normalize_ms: Option<u64>,
    transaction_ms: Option<u64>,
    transaction_attempts: usize,
    total_ms: u64,
}

fn error_kind(error: &EngineError) -> &'static str {
    match error {
        EngineError::DatabaseRuntime(_) => "database_runtime",
        EngineError::Json(_) => "json",
        EngineError::InstallFailed(_) => "install_failed",
        _ => "other",
    }
}

/// The `provider_metadata_batch_phase` trace row. It names counts, timings and the error class
/// only: never a title, a URL or the store's error text.
fn batch_phase_details(timing: &BatchTiming, error: Option<&EngineError>) -> Value {
    json!({
        "batch_count": timing.batch_count,
        "committed_count": timing.committed_count,
        "started_at_ms": timing.started_at_ms,
        "phase": timing.phase,
        "normalize_ms": timing.normalize_ms,
        "transaction_ms": timing.transaction_ms,
        "transaction_attempts": timing.transaction_attempts,
        "total_ms": timing.total_ms,
        "outcome": if error.is_some() { "failed" } else { "completed" },
        "error_kind": error.map(error_kind),
        "atomic_batch": true,
        "store": "surrealdb",
    })
}

fn elapsed_ms(start: Instant) -> u64 {
    start.elapsed().as_millis().min(u64::MAX as u128) as u64
}

impl SurrealTrial {
    /// Stores one observation and returns the decision taken for it.
    pub(crate) fn upsert_provider_metadata(
        &self, paths: &AppPaths, observation: ProviderMetadataObservation,
    ) -> Result<ProviderMetadataUpsertReceipt> {
        let mut receipts = self.upsert_provider_metadata_batch(paths, vec![observation])?;
        receipts.pop().ok_or_else(|| EngineError::DatabaseRuntime("provider metadata write returned no receipt".into()))
    }

    /// Stores all observations in one transaction, in order, or none of them.
    pub(crate) fn upsert_provider_metadata_batch(
        &self, paths: &AppPaths, observations: Vec<ProviderMetadataObservation>,
    ) -> Result<Vec<ProviderMetadataUpsertReceipt>> {
        if observations.is_empty() {
            return Ok(Vec::new());
        }
        let started = Instant::now();
        let mut timing = BatchTiming {
            batch_count: observations.len(),
            started_at_ms: crate::surreal_trial_work_store::now_ms(),
            phase: "normalize",
            ..Default::default()
        };
        let result = (|| -> Result<Vec<ProviderMetadataUpsertReceipt>> {
            let phase_started = Instant::now();
            let normalized = observations.into_iter()
                .map(normalize_provider_metadata_observation).collect::<Result<Vec<_>>>();
            timing.normalize_ms = Some(elapsed_ms(phase_started));
            let entries: Vec<Entry> = normalized?.into_iter().map(|observation| {
                let observation_id = Uuid::new_v4().to_string();
                let observation_key = typed_text_key(&[&observation_id]);
                Entry { observation, observation_id, observation_key }
            }).collect();
            let values = entries.iter().map(entry_value).collect::<Result<Vec<_>>>()?;
            timing.phase = "transaction";
            let phase_started = Instant::now();
            let committed = self.commit_provider_metadata(json!({"entries": values}), &mut timing.transaction_attempts);
            timing.transaction_ms = Some(elapsed_ms(phase_started));
            let decisions = committed?;
            let receipts = entries.into_iter().map(|entry| {
                let decision = decisions.get(&entry.observation_key).ok_or_else(|| {
                    EngineError::DatabaseRuntime("provider metadata write returned no decision".into())
                })?;
                Ok(ProviderMetadataUpsertReceipt {
                    quality_class: entry.observation.quality.as_str().to_string(),
                    quality_rank: entry.observation.quality.rank(),
                    observed_at_ms: entry.observation.observed_at_ms,
                    service: entry.observation.service,
                    media_id: entry.observation.media_id,
                    observation_id: entry.observation_id,
                    accepted: decision.0,
                    decision_reason: decision.1.clone(),
                })
            }).collect::<Result<Vec<_>>>()?;
            timing.committed_count = receipts.len();
            timing.phase = "completed";
            Ok(receipts)
        })();
        timing.total_ms = elapsed_ms(started);
        // The transaction is settled; the trace row is written after it.
        crate::diagnostics::emit_trace_event(
            paths, "provider_metadata_batch_phase", if result.is_err() { "warn" } else { "info" },
            batch_phase_details(&timing, result.as_ref().err()),
        );
        result
    }

    fn commit_provider_metadata(
        &self, params: Value, attempts: &mut usize,
    ) -> Result<HashMap<String, (bool, String)>> {
        let mut delay = Duration::from_millis(25);
        loop {
            *attempts += 1;
            match self.query(UPSERT_BATCH, params.clone()) {
                Ok(result) => {
                    let rows = result.iter().find_map(|value| value.get("decisions")).and_then(Value::as_array)
                        .ok_or_else(|| EngineError::DatabaseRuntime("provider metadata write returned no decisions".into()))?;
                    return Ok(rows.iter().filter_map(|row| Some((
                        row[0].as_str()?.to_owned(),
                        (row[1].as_i64()? == 1, row[2].as_str()?.to_owned()),
                    ))).collect());
                }
                Err(error) if error.contains("conflicted") && *attempts < CONFLICT_ATTEMPTS => {
                    std::thread::sleep(delay);
                    delay *= 2;
                }
                Err(error) => return Err(EngineError::DatabaseRuntime(error)),
            }
        }
    }

    /// Stores an enumeration in transactions of at most [`ENUMERATION_METADATA_CHUNK_SIZE`]
    /// observations. An invalid member is rejected before anything is written. A failed chunk
    /// leaves the chunks before it stored; the caller must propagate that failure.
    pub(crate) fn upsert_provider_metadata_enumeration(
        &self, paths: &AppPaths, observations: Vec<ProviderMetadataObservation>,
    ) -> Result<Vec<ProviderMetadataUpsertReceipt>> {
        self.upsert_provider_metadata_enumeration_controlled(paths, observations, |_| Ok(()))
    }

    pub(crate) fn upsert_provider_metadata_enumeration_controlled(
        &self, paths: &AppPaths, observations: Vec<ProviderMetadataObservation>,
        mut after_chunk: impl FnMut(usize) -> Result<()>,
    ) -> Result<Vec<ProviderMetadataUpsertReceipt>> {
        if observations.is_empty() {
            return Ok(Vec::new());
        }
        let input_count = observations.len();
        let mut committed_count = 0;
        let result = (|| -> Result<Vec<ProviderMetadataUpsertReceipt>> {
            let normalized = observations.into_iter()
                .map(normalize_provider_metadata_observation).collect::<Result<Vec<_>>>()?;
            let mut pending = normalized.into_iter();
            let mut receipts = Vec::with_capacity(input_count);
            loop {
                let chunk = pending.by_ref().take(ENUMERATION_METADATA_CHUNK_SIZE).collect::<Vec<_>>();
                if chunk.is_empty() {
                    break;
                }
                let mut completed = self.upsert_provider_metadata_batch(paths, chunk)?;
                committed_count += completed.len();
                receipts.append(&mut completed);
                after_chunk(committed_count)?;
            }
            Ok(receipts)
        })();
        crate::diagnostics::emit_trace_event(
            paths, "provider_metadata_enumeration_persistence",
            if result.is_err() { "warn" } else { "info" },
            json!({
                "input_count": input_count, "committed_count": committed_count,
                "chunk_limit": ENUMERATION_METADATA_CHUNK_SIZE, "chunk_atomic": true,
                "whole_enumeration_atomic": false,
                "outcome": if result.is_err() { "failed" } else { "completed" },
                "error_kind": result.as_ref().err().map(error_kind),
            }),
        );
        result
    }
}

/// Where the shared provider code stores metadata for the attempt a worker is executing.
pub(crate) struct JobMetadataSink {
    store: SurrealTrial,
    paths: AppPaths,
    job_id: String,
    subscription_id: Option<String>,
    source_page_url: Option<String>,
}

impl JobMetadataSink {
    /// The page a refresh job indexes (its subscription's source URL).
    pub(crate) fn source_page_url(&self) -> Option<&str> {
        self.source_page_url.as_deref()
    }

    pub(crate) fn job_id(&self) -> &str {
        &self.job_id
    }

    /// The subscription this job belongs to, read from the job's own parameters at claim time.
    pub(crate) fn subscription_id(&self) -> Option<&str> {
        self.subscription_id.as_deref()
    }

    pub(crate) fn upsert(&self, observation: ProviderMetadataObservation) -> Result<ProviderMetadataUpsertReceipt> {
        self.store.upsert_provider_metadata(&self.paths, observation)
    }

    pub(crate) fn upsert_enumeration(
        &self, observations: Vec<ProviderMetadataObservation>,
    ) -> Result<Vec<ProviderMetadataUpsertReceipt>> {
        self.store.upsert_provider_metadata_enumeration(&self.paths, observations)
    }
}

struct Registered {
    thread: ThreadId,
    sink: Arc<JobMetadataSink>,
}

fn sinks() -> &'static Mutex<Vec<Registered>> {
    static SINKS: OnceLock<Mutex<Vec<Registered>>> = OnceLock::new();
    SINKS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Keeps a job's sink registered while its attempt runs on the registering thread.
pub(crate) struct JobMetadataSinkGuard(Arc<JobMetadataSink>);

impl Drop for JobMetadataSinkGuard {
    fn drop(&mut self) {
        if let Ok(mut sinks) = sinks().lock() {
            sinks.retain(|registered| !Arc::ptr_eq(&registered.sink, &self.0));
        }
    }
}

/// Registers the sink of the attempt the calling worker thread is about to execute.
pub(crate) fn register_job_metadata_sink(
    store: &SurrealTrial, paths: &AppPaths, job_id: &str, subscription_id: Option<&str>,
    source_page_url: Option<&str>,
) -> JobMetadataSinkGuard {
    let text = |value: Option<&str>| value.map(str::trim).filter(|value| !value.is_empty()).map(str::to_owned);
    let sink = Arc::new(JobMetadataSink {
        store: store.clone(),
        paths: paths.clone(),
        job_id: job_id.to_owned(),
        subscription_id: text(subscription_id),
        source_page_url: text(source_page_url),
    });
    if let Ok(mut sinks) = sinks().lock() {
        sinks.push(Registered { thread: std::thread::current().id(), sink: sink.clone() });
    }
    JobMetadataSinkGuard(sink)
}

/// The sink of the attempt the calling worker thread executes. The shared provider code is not
/// told its store; the command runner hands this to its output reader thread.
pub(crate) fn metadata_sink_for_current_thread() -> Option<Arc<JobMetadataSink>> {
    let thread = std::thread::current().id();
    sinks().lock().ok()?.iter().rev().find(|registered| registered.thread == thread)
        .map(|registered| registered.sink.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider_metadata::ProviderMetadataQuality;

    fn observation() -> ProviderMetadataObservation {
        ProviderMetadataObservation {
            service: "instagram".into(), media_id: "post:ig123".into(), raw_title: Some("제목  two".into()),
            uploader_id: None, uploader_name: Some("채널".into()),
            canonical_url: Some("https://www.instagram.com/p/ig123/".into()), source_url: None,
            published_at_ms: Some(123), thumbnail_url: None, provider_name: "instaloader".into(),
            provider_version: Some("4.14".into()), capability_epoch: 1,
            quality: ProviderMetadataQuality::RemoteCanonical, source_operation: "single_download".into(),
            source_job_id: Some("0b0f3c52-6f0e-4d8e-9a53-2f4a5a3f9a11".into()),
            source_subscription_id: Some("sub-not-a-uuid".into()), observed_at_ms: 100,
        }
    }

    #[test]
    fn wp0354_record_keys_are_the_migration_keys() {
        // voxvulgi_surreal_full_transfer._record_key: sha256 of the compact JSON typed key.
        let expected = hex::encode(Sha256::digest(r#"[["str","youtube"],["str","abc123"]]"#.as_bytes()));
        assert_eq!(typed_text_key(&["youtube", "abc123"]), expected);
        let unicode = hex::encode(Sha256::digest("[[\"str\",\"tiktok\"],[\"str\",\"video:한\\\"\"]]".as_bytes()));
        assert_eq!(typed_text_key(&["tiktok", "video:한\""]), unicode, "non-ASCII stays raw, quotes are escaped");
        assert_ne!(typed_text_key(&["youtube", "abc123"]), typed_text_key(&["youtube", "ABC123"]));
    }

    #[test]
    fn wp0354_text_travels_with_the_sentinel_and_uuid_references_as_they_are() {
        let entry = Entry {
            observation: observation(),
            observation_id: "6a0d9a53-93b5-4c1e-8a3b-0d4f1e2c3b4a".into(),
            observation_key: typed_text_key(&["6a0d9a53-93b5-4c1e-8a3b-0d4f1e2c3b4a"]),
        };
        let value = entry_value(&entry).unwrap();
        let row = &value["row"];
        // A media id such as `post:ig123` reads as a record link without the sentinel.
        assert_eq!(row["media_id"], "~post:ig123");
        assert_eq!(row["raw_title"], "~제목  two");
        assert_eq!(row["normalized_title"], "~제목 two");
        assert_eq!(row["observation_id"], "6a0d9a53-93b5-4c1e-8a3b-0d4f1e2c3b4a");
        assert_eq!(row["source_job_id"], "0b0f3c52-6f0e-4d8e-9a53-2f4a5a3f9a11");
        assert_eq!(row["source_subscription_id"], "~sub-not-a-uuid");
        assert!(row["uploader_id"].is_null() && row["source_url"].is_null());
        assert_eq!((value["rank"].as_i64(), value["at"].as_i64()), (Some(40), Some(100)));
        assert_eq!(value["key"], typed_text_key(&["instagram", "post:ig123"]));
        let payload: ProviderMetadataObservation =
            serde_json::from_str(row["payload_json"].as_str().unwrap().strip_prefix('~').unwrap()).unwrap();
        assert_eq!(payload, observation());
    }

    #[test]
    fn wp0354_the_statement_keeps_the_precedence_rules_and_scans_no_table() {
        for needle in [
            "IF $key.service = NONE { 'new_identity' }",
            "$entry.rank > $key.quality_rank { 'higher_quality' }",
            "$entry.rank = $key.quality_rank AND $entry.at > $key.observed_at_ms { 'same_quality_newer' }",
            "'same_quality_equal_timestamp_rejected'",
            "$entry.rank < $key.quality_rank { 'lower_quality_rejected' }",
            "ELSE { 'older_observation_rejected' }",
            "raw_title = $row.raw_title ?? raw_title",
            "published_at_ms = $row.published_at_ms ?? published_at_ms",
            "BEGIN TRANSACTION;", "COMMIT TRANSACTION;",
        ] {
            assert!(UPSERT_BATCH.contains(needle), "{needle}");
        }
        assert!(!UPSERT_BATCH.contains("FROM media_provider_metadata"), "an upsert addresses record ids only");
    }

    #[test]
    fn wp0354_batch_phase_event_names_no_title_url_or_store_text() {
        let timing = BatchTiming {
            batch_count: 2, committed_count: 0, started_at_ms: 100, phase: "transaction",
            normalize_ms: Some(1), transaction_ms: Some(40), transaction_attempts: 4, total_ms: 41,
        };
        let error = EngineError::DatabaseRuntime("private-title-url-cookie-secret".into());
        let event = batch_phase_details(&timing, Some(&error));
        assert_eq!(event["outcome"], "failed");
        assert_eq!(event["phase"], "transaction");
        assert_eq!(event["committed_count"], 0);
        assert_eq!(event["error_kind"], "database_runtime");
        assert_eq!(event["transaction_attempts"], 4);
        assert_eq!(event["atomic_batch"], true);
        assert!(!event.to_string().contains("private-title-url-cookie-secret"));
        let done = batch_phase_details(&BatchTiming { committed_count: 2, phase: "completed", ..timing }, None);
        assert_eq!((done["outcome"].as_str(), done["committed_count"].as_i64()), (Some("completed"), Some(2)));
        assert!(done["error_kind"].is_null());
    }
}
