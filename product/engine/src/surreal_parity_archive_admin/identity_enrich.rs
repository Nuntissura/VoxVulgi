//! `youtube_imported_identity_enrich_4kvdp` over the SurrealDB store: links imported library
//! items to their YouTube identity by exact 4KVDP download path, exactly like the SQLite
//! `enrich_imported_youtube_identity_4kvdp_with_legacy`. The 4KVDP database is opened read-only
//! and fully read before any store write. Evidence rows are keyed like the SQLite unique index
//! `idx_media_import_evidence_dedupe`, so a repeated run updates rows instead of adding them, and
//! leaves rows that already hold the same values untouched.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::fourkvdp_reader::Legacy4kvdpStateDb;
use crate::subscriptions::{self, FourkvdDownloadEvidence, YoutubeImportedIdentityEnrichmentSummary};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::now_ms;
use crate::EngineError;

use super::{id_binding, projection, refused, rows};

const ITEM_BATCH: usize = 500;
/// Items whose writes share one transaction; SurrealDB commits during long write runs can stall
/// past the 20 s client timeout, so transactions stay small and are retried (they are idempotent).
const WRITE_ITEMS: usize = 250;
const EVIDENCE_KEY_PAGE: usize = 10_000;
const EVIDENCE_KIND: &str = "4kvdp_exact_path";

/// One enrichment at a time per process: the evidence key map below is read once per run.
static ENRICHMENT_RUN: Mutex<()> = Mutex::new(());

const CHECKPOINT_KEY: &str = "crypto::sha256(encoding::json::encode([['str', string::slice($path_bound, 1)]]))";

const READ_CHECKPOINT: &str = r#"
LET $record = type::record('media_import_enrichment_checkpoint', {KEY});
RETURN { found: $record.id != NONE, source_size: $record.source_size, source_modified_ms: $record.source_modified_ms,
    last_library_item_id: IF $record.last_library_item_id = NONE OR $record.last_library_item_id = NULL { NULL }
        ELSE { <string> $record.last_library_item_id },
    status: $record.status, scanned_items: $record.scanned_items ?? 0, exact_items: $record.exact_items ?? 0,
    ambiguous_items: $record.ambiguous_items ?? 0, unresolved_items: $record.unresolved_items ?? 0,
    conflict_items: $record.conflict_items ?? 0 };
"#;

const DELETE_CHECKPOINT: &str = "DELETE type::record('media_import_enrichment_checkpoint', {KEY}) RETURN NONE;";

const UPSERT_CHECKPOINT: &str = r#"
UPSERT type::record('media_import_enrichment_checkpoint', {KEY}) SET source_path = string::slice($path_bound, 1),
    source_size = $checkpoint.source_size, source_modified_ms = $checkpoint.source_modified_ms,
    last_library_item_id = IF $checkpoint.cursor = NULL { NULL }
        ELSE IF $checkpoint.cursor.uuid_reference { $checkpoint.cursor.bound }
        ELSE { string::slice($checkpoint.cursor.bound, 1) },
    status = $checkpoint.status, scanned_items = $checkpoint.scanned_items,
    exact_items = $checkpoint.exact_items, ambiguous_items = $checkpoint.ambiguous_items,
    unresolved_items = $checkpoint.unresolved_items, conflict_items = $checkpoint.conflict_items,
    updated_at_ms = $now RETURN NONE;
"#;

/// Imported items in primary-key order after the cursor (the SQLite `id > ?1 ORDER BY id`).
const ITEM_PAGE: &str = r#"
LET $after = IF $resume = NULL { $cursor } ELSE {
    type::record('library_item', IF $resume.uuid_reference { $resume.bound } ELSE { string::slice($resume.bound, 1) })
};
SELECT id AS cursor, <string> vv_id AS item_id, media_path FROM library_item
    WHERE ($after = NULL OR id > $after) AND origin = '4kvdp_import' LIMIT $limit;
"#;

const IDENTITY_LINKS: &str = r#"
SELECT media_id, IF library_item_id = NONE OR library_item_id = NULL { NULL } ELSE { <string> library_item_id } AS library_item_id
    FROM $media.map(|$bound| type::record('media_source_identity', string::concat('youtube__', string::slice($bound, 1))));
"#;

const EVIDENCE_KEYS: &str = "SELECT id AS cursor, <string> id AS record, evidence_kind, source_record_key,
    IF library_item_id = NONE OR library_item_id = NULL { '' } ELSE { <string> library_item_id } AS item,
    IF media_id = NONE OR media_id = NULL { '' } ELSE { media_id } AS media,
    source_path_snapshot AS path, source_url_snapshot AS url, match_state AS state, details_json AS details
    FROM media_import_evidence WHERE $cursor = NULL OR id > $cursor LIMIT $limit;";

/// One item batch: identity links and provenance for unlinked exact matches, evidence upserts
/// and the resume checkpoint, in one transaction (the SQLite batch transaction).
const WRITE_BATCH: &str = r#"
BEGIN TRANSACTION;
LET $text = |$bound| IF $bound = NULL { NULL } ELSE { string::slice($bound, 1) };
LET $id = |$binding| IF $binding.uuid_reference { $binding.bound } ELSE { string::slice($binding.bound, 1) };
FOR $link IN $links {
    LET $media_id = string::slice($link.media, 1);
    LET $item = $id($link.item);
    LET $source_url = string::slice($link.source_url, 1);
    LET $canonical = IF string::trim($source_url) = '' { string::concat('https://www.youtube.com/watch?v=', $media_id) }
        ELSE { string::trim($source_url) };
    LET $identity = type::record('media_source_identity', string::concat('youtube__', $media_id));
    IF $identity.id = NONE {
        CREATE $identity SET service = 'youtube', media_id = $media_id, canonical_url = $canonical,
            library_item_id = NULL, active_job_id = NULL, repair_state = 'imported_unresolved',
            last_failed_url = NULL, last_error = NULL, created_at_ms = $now, updated_at_ms = $now RETURN NONE;
    } ELSE {
        UPDATE $identity SET canonical_url = IF canonical_url = '' { $canonical } ELSE { canonical_url },
            updated_at_ms = $now RETURN NONE;
    };
    LET $alias = type::record('media_source_alias', string::concat('youtube__', $media_id, '__', $canonical));
    IF $alias.id = NONE {
        CREATE $alias SET service = 'youtube', media_id = $media_id, source_url = $canonical, created_at_ms = $now RETURN NONE;
    };
    UPDATE $identity SET library_item_id = $item, repair_state = 'ready', updated_at_ms = $now
        WHERE library_item_id = NONE OR library_item_id = NULL RETURN NONE;
    LET $provenance = type::record('ingest_provenance', $item);
    IF $provenance.id = NONE {
        CREATE $provenance SET item_id = $item, provider = '4kvdp_import', source_url = $source_url,
            rights_note = 'Imported from read-only 4K Video Downloader evidence.',
            attested_at_ms = $now, created_at_ms = $now RETURN NONE;
    };
};
FOR $row IN $evidence {
    LET $record = IF $row.record != NULL { $row.record }
        ELSE { type::record('media_import_evidence', crypto::sha256(encoding::json::encode([
            'media_import_evidence', $row.kind, $text($row.record_key), <string> $id($row.item), $text($row.media) ?? ''
        ]))) };
    IF $record.id = NONE {
        CREATE $record SET vv_id = rand::uuid::v4(), library_item_id = $id($row.item), service = 'youtube',
            media_id = $text($row.media), evidence_kind = $row.kind, source_record_key = $text($row.record_key),
            source_path_snapshot = $text($row.path), source_url_snapshot = $text($row.url),
            match_state = $row.state, details_json = $row.details, created_at_ms = $now, updated_at_ms = $now RETURN NONE;
    } ELSE {
        UPDATE $record SET source_path_snapshot = $text($row.path), source_url_snapshot = $text($row.url),
            match_state = $row.state, details_json = $row.details, updated_at_ms = $now RETURN NONE;
    };
};
{UPSERT_CHECKPOINT}
RETURN { committed: true };
COMMIT TRANSACTION;
"#;

#[derive(Deserialize)]
struct Checkpoint {
    found: bool,
    source_size: Option<i64>,
    source_modified_ms: Option<i64>,
    last_library_item_id: Option<String>,
    status: Option<String>,
    scanned_items: i64,
    exact_items: i64,
    ambiguous_items: i64,
    unresolved_items: i64,
    conflict_items: i64,
}

#[derive(Deserialize)]
struct ItemRow {
    cursor: String,
    item_id: String,
    media_path: Option<String>,
}

#[derive(Deserialize)]
struct IdentityLink {
    media_id: String,
    library_item_id: Option<String>,
}

#[derive(Deserialize)]
struct EvidenceKeyRow {
    cursor: String,
    record: String,
    #[serde(default)]
    evidence_kind: Option<String>,
    #[serde(default)]
    source_record_key: Option<String>,
    item: String,
    media: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    details: Option<String>,
}

/// `(evidence_kind, source_record_key, library_item_id or '', media_id or '')`.
type EvidenceKey = (String, String, String, String);

/// A stored evidence row: its record (`None` once created by this run) and the values the SQLite
/// upsert would rewrite.
#[derive(Clone, PartialEq)]
struct StoredEvidence {
    record: Option<String>,
    values: (Option<String>, Option<String>, Option<String>, Option<String>),
}

/// The statements sent through `archive_admin_query_idempotent` are idempotent, so one cut off by
/// the client timeout (before or while its reply is read; during a storage stall the server may
/// still commit it) or by a write conflict is sent again.
fn retryable(error: &str) -> bool {
    error.contains("timeout") || error.contains("conflicted") || error == "Could not read the SurrealDB response"
}

fn literal(text: &str) -> String {
    format!("~{text}")
}

fn engine(error: EngineError) -> String {
    error.to_string()
}

fn usize_of(value: i64) -> usize {
    usize::try_from(value).unwrap_or(0)
}

fn count_of(value: usize) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

struct Run<'a> {
    store: &'a SurrealTrial,
    path_bound: String,
    source_size: i64,
    source_modified_ms: i64,
    evidence_keys: HashMap<EvidenceKey, StoredEvidence>,
}

impl Run<'_> {
    fn statement(template: &str) -> String {
        template.replace("{KEY}", CHECKPOINT_KEY)
    }

    fn checkpoint(&self, cursor: Option<&str>, status: &str, summary: &YoutubeImportedIdentityEnrichmentSummary) -> Value {
        json!({
            "source_size": self.source_size, "source_modified_ms": self.source_modified_ms,
            "cursor": cursor.map(id_binding), "status": status,
            "scanned_items": count_of(summary.scanned_items), "exact_items": count_of(summary.exact_items),
            "ambiguous_items": count_of(summary.ambiguous_items), "unresolved_items": count_of(summary.unresolved_items),
            "conflict_items": count_of(summary.conflict_items),
        })
    }

    fn save_checkpoint(&self, cursor: Option<&str>, status: &str, summary: &YoutubeImportedIdentityEnrichmentSummary) -> Result<(), String> {
        let _writer = self.store.lock_trial_work()?;
        self.store.query(&Self::statement(UPSERT_CHECKPOINT), json!({
            "path_bound": self.path_bound, "checkpoint": self.checkpoint(cursor, status, summary), "now": now_ms(),
        })).map(|_| ())
    }

    /// Evidence row for one candidate, routed to the existing row with the same dedupe key. A row
    /// that already holds exactly these values is not rewritten (only its `updated_at_ms` would
    /// change), so a repeated run writes little more than its checkpoints.
    #[allow(clippy::too_many_arguments)]
    fn evidence(
        &mut self, item_id: &str, media_id: Option<&str>, record_key: &str, path: Option<&str>, url: Option<&str>,
        state: &str, details: &str,
    ) -> Option<Value> {
        let key = (EVIDENCE_KIND.to_owned(), record_key.to_owned(), item_id.to_owned(), media_id.unwrap_or_default().to_owned());
        let values = (path.map(str::to_owned), url.map(str::to_owned), Some(state.to_owned()), Some(details.to_owned()));
        let stored = self.evidence_keys.get(&key).cloned();
        if stored.as_ref().is_some_and(|stored| stored.values == values) {
            return None;
        }
        // Later rows of this run with the same key reach the deterministic row created here.
        let record = stored.and_then(|stored| stored.record);
        self.evidence_keys.insert(key, StoredEvidence { record: record.clone(), values });
        Some(json!({
            "record": record, "kind": EVIDENCE_KIND, "record_key": literal(record_key),
            "item": id_binding(item_id), "media": media_id.map(literal), "path": path.map(literal), "url": url.map(literal),
            "state": state, "details": details,
        }))
    }
}

impl SurrealTrial {
    pub(super) fn archive_admin_query_idempotent(&self, sql: &str, params: Value) -> Result<Vec<Value>, String> {
        let mut attempt = 0;
        loop {
            match self.query(sql, params.clone()) {
                Err(error) if retryable(&error) && attempt < 4 => {
                    attempt += 1;
                    std::thread::sleep(std::time::Duration::from_secs(2 * attempt));
                }
                result => return result,
            }
        }
    }

    fn archive_admin_evidence_keys(&self) -> Result<HashMap<EvidenceKey, StoredEvidence>, String> {
        let mut keys = HashMap::new();
        let mut cursor: Option<String> = None;
        loop {
            let page: Vec<EvidenceKeyRow> = rows(self.archive_admin_query_idempotent(
                EVIDENCE_KEYS, json!({"cursor": cursor, "limit": EVIDENCE_KEY_PAGE}),
            )?)?;
            let complete = page.len() < EVIDENCE_KEY_PAGE;
            cursor = page.last().map(|row| row.cursor.clone());
            for row in page {
                keys.insert((
                    row.evidence_kind.unwrap_or_default(), row.source_record_key.unwrap_or_default(), row.item, row.media,
                ), StoredEvidence { record: Some(row.record), values: (row.path, row.url, row.state, row.details) });
            }
            if complete || cursor.is_none() {
                return Ok(keys);
            }
        }
    }

    /// `youtube_imported_identity_enrich_4kvdp`.
    pub fn desktop_enrich_imported_youtube_identity_4kvdp(
        &self, sqlite_path: Option<&Path>, dry_run: bool, max_items: Option<usize>,
    ) -> Result<YoutubeImportedIdentityEnrichmentSummary, String> {
        let sqlite_path = subscriptions::resolve_legacy_4kvdp_state_db_path(sqlite_path).ok_or_else(|| refused(
            "4K Video Downloader app-state database not found; provide a valid SQLite path",
        ))?;
        let legacy = Legacy4kvdpStateDb::open(&sqlite_path).map_err(engine)?;
        self.archive_admin_enrich_with_legacy(&legacy, &sqlite_path, dry_run, max_items)
    }

    pub(super) fn archive_admin_enrich_with_legacy(
        &self, legacy: &Legacy4kvdpStateDb, sqlite_path: &Path, dry_run: bool, max_items: Option<usize>,
    ) -> Result<YoutubeImportedIdentityEnrichmentSummary, String> {
        let _run = ENRICHMENT_RUN.lock().map_err(|_| "The identity enrichment lock is poisoned")?;
        let source_schema_supported = legacy.has_download_evidence_schema().map_err(engine)?;
        let download_evidence = legacy.download_evidence().map_err(engine)?;
        let mut summary = YoutubeImportedIdentityEnrichmentSummary {
            sqlite_path: sqlite_path.to_string_lossy().to_string(),
            dry_run,
            source_schema_supported,
            source_download_evidence_rows: download_evidence.len(),
            ..YoutubeImportedIdentityEnrichmentSummary::default()
        };
        let mut evidence_by_path: HashMap<String, Vec<FourkvdDownloadEvidence>> = HashMap::new();
        for evidence in download_evidence {
            evidence_by_path.entry(subscriptions::normalize_import_match_path(&evidence.filename)).or_default().push(evidence);
        }
        let metadata = std::fs::metadata(sqlite_path).map_err(super::io_failed)?;
        let source_modified_ms = metadata.modified().ok()
            .and_then(|value| value.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|value| i64::try_from(value.as_millis()).unwrap_or(i64::MAX))
            .unwrap_or(0);
        let mut run = Run {
            store: self,
            path_bound: literal(&summary.sqlite_path),
            source_size: i64::try_from(metadata.len()).unwrap_or(i64::MAX),
            source_modified_ms,
            evidence_keys: if dry_run { HashMap::new() } else { self.archive_admin_evidence_keys()? },
        };
        let mut scanned_this_call = 0_usize;
        let mut resume: Option<String> = None;
        if !dry_run {
            let checkpoint: Checkpoint = projection(self.query(&Run::statement(READ_CHECKPOINT), json!({
                "path_bound": run.path_bound,
            }))?, "found")?;
            if checkpoint.found {
                if checkpoint.source_size == Some(run.source_size)
                    && checkpoint.source_modified_ms == Some(run.source_modified_ms)
                    && matches!(checkpoint.status.as_deref(), Some("in_progress" | "paused"))
                {
                    resume = checkpoint.last_library_item_id.filter(|id| !id.is_empty());
                    summary.scanned_items = usize_of(checkpoint.scanned_items);
                    summary.exact_items = usize_of(checkpoint.exact_items);
                    summary.ambiguous_items = usize_of(checkpoint.ambiguous_items);
                    summary.unresolved_items = usize_of(checkpoint.unresolved_items);
                    summary.conflict_items = usize_of(checkpoint.conflict_items);
                } else {
                    let _writer = self.lock_trial_work()?;
                    self.query(&Run::statement(DELETE_CHECKPOINT), json!({"path_bound": run.path_bound}))?;
                }
            }
            run.save_checkpoint(resume.as_deref(), "in_progress", &summary)?;
        }
        let mut cursor_text = resume.clone();
        let mut page_cursor: Option<String> = None;
        loop {
            let limit = max_items.map(|limit| limit.max(1).saturating_sub(scanned_this_call).min(ITEM_BATCH))
                .unwrap_or(ITEM_BATCH);
            if limit == 0 {
                summary.complete = false;
                summary.next_cursor = cursor_text.clone();
                return Ok(summary);
            }
            let items: Vec<ItemRow> = rows(self.archive_admin_query_idempotent(ITEM_PAGE, json!({
                "cursor": page_cursor, "resume": if page_cursor.is_none() { resume.as_deref().map(id_binding) } else { None },
                "limit": limit,
            }))?.into_iter().skip(1).collect())?;
            if items.is_empty() {
                break;
            }
            // Each write transaction stays small; the identity links it decides on are read under
            // the same writer lock, and the resume checkpoint moves with every transaction.
            let statement = Run::statement(&WRITE_BATCH.replace("{UPSERT_CHECKPOINT}", UPSERT_CHECKPOINT));
            for chunk in items.chunks(WRITE_ITEMS) {
                let writer = if dry_run { None } else { Some(self.lock_trial_work()?) };
                let mut candidate_media: Vec<String> = chunk.iter()
                    .flat_map(|item| evidence_by_path.get(&subscriptions::normalize_import_match_path(item.media_path.as_deref().unwrap_or_default())))
                    .flatten().map(|evidence| literal(&evidence.media_id)).collect();
                candidate_media.sort();
                candidate_media.dedup();
                let links: Vec<IdentityLink> = rows(self.archive_admin_query_idempotent(IDENTITY_LINKS, json!({"media": candidate_media}))?)?;
                let mut linked: HashMap<String, Option<String>> = links.into_iter()
                    .map(|row| (row.media_id, row.library_item_id)).collect();
                let mut link_ops = Vec::new();
                let mut evidence_ops = Vec::new();
                for item in chunk {
                    summary.scanned_items += 1;
                    scanned_this_call += 1;
                    let media_path = item.media_path.clone().unwrap_or_default();
                    let candidates = evidence_by_path.get(&subscriptions::normalize_import_match_path(&media_path))
                        .map(Vec::as_slice).unwrap_or(&[]);
                    let mut distinct: Vec<&str> = Vec::new();
                    for candidate in candidates {
                        if !distinct.contains(&candidate.media_id.as_str()) {
                            distinct.push(&candidate.media_id);
                        }
                    }
                    match distinct.len() {
                        0 => {
                            summary.unresolved_items += 1;
                            if !dry_run {
                                evidence_ops.extend(run.evidence(
                                    &item.item_id, None, &format!("library_item:{}", item.item_id), Some(&media_path), None,
                                    "unresolved", r#"{"reason":"no_exact_download_path"}"#,
                                ));
                            }
                        }
                        1 => {
                            let evidence = candidates.iter().find(|candidate| candidate.media_id == distinct[0])
                                .ok_or("missing single 4KVDP evidence")?;
                            let mut state = "exact";
                            match linked.get(&evidence.media_id).cloned().flatten() {
                                Some(existing) if existing != item.item_id => {
                                    summary.conflict_items += 1;
                                    state = "conflict";
                                }
                                Some(_) => summary.already_linked_items += 1,
                                None if !dry_run => {
                                    link_ops.push(json!({
                                        "media": literal(&evidence.media_id), "item": id_binding(&item.item_id),
                                        "source_url": literal(&evidence.source_url),
                                    }));
                                    linked.insert(evidence.media_id.clone(), Some(item.item_id.clone()));
                                }
                                None => {}
                            }
                            if state == "exact" {
                                summary.exact_items += 1;
                            }
                            if !dry_run {
                                for candidate in candidates {
                                    evidence_ops.extend(run.evidence(
                                        &item.item_id, Some(&candidate.media_id), &candidate.record_key,
                                        Some(&candidate.filename), Some(&candidate.source_url), state,
                                        r#"{"path_match":"normalized_exact"}"#,
                                    ));
                                }
                            }
                        }
                        _ => {
                            summary.ambiguous_items += 1;
                            if !dry_run {
                                for candidate in candidates {
                                    evidence_ops.extend(run.evidence(
                                        &item.item_id, Some(&candidate.media_id), &candidate.record_key,
                                        Some(&candidate.filename), Some(&candidate.source_url), "ambiguous",
                                        r#"{"reason":"multiple_media_ids_for_exact_path"}"#,
                                    ));
                                }
                            }
                        }
                    }
                }
                cursor_text = chunk.last().map(|item| item.item_id.clone()).or(cursor_text);
                if writer.is_some() {
                    summary.evidence_rows_written += evidence_ops.len();
                    let outcome: Value = projection(self.archive_admin_query_idempotent(&statement, json!({
                        "links": link_ops, "evidence": evidence_ops, "path_bound": run.path_bound,
                        "checkpoint": run.checkpoint(cursor_text.as_deref(), "in_progress", &summary), "now": now_ms(),
                    }))?, "committed")?;
                    if outcome["committed"] != true {
                        return Err("SurrealDB did not confirm the identity enrichment batch".into());
                    }
                }
                drop(writer);
            }
            page_cursor = items.last().map(|item| item.cursor.clone());
            if max_items.is_some_and(|limit| scanned_this_call >= limit.max(1)) {
                summary.complete = false;
                summary.next_cursor = cursor_text.clone();
                if !dry_run {
                    run.save_checkpoint(cursor_text.as_deref(), "paused", &summary)?;
                }
                return Ok(summary);
            }
        }
        summary.complete = true;
        summary.next_cursor = None;
        if !dry_run {
            run.save_checkpoint(None, "complete", &summary)?;
        }
        Ok(summary)
    }
}
