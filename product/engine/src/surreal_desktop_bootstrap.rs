//! Native SurrealDB bootstrap for a profile that has never held a database (WP-0354-MT-01).
//!
//! The specification is the store that the SQLite migration produces from an empty schema-v68
//! database: every table defined `SCHEMALESS`, the transfer index set, the settings rows and the
//! default video library, the `vv_migration:full` verification record, the profile owner and the
//! initial queue hold. This module writes that state directly; it never touches SQLite.
//!
//! `TABLES`, `INDEXES` and the seed rows are checked against the transfer programs and against a
//! migrated empty database by the tests below, so the two cannot drift silently.

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::{paths::AppPaths, surreal_trial::SurrealTrial};

/// Marks a store and its activation as created natively instead of copied from SQLite.
pub const ORIGIN: &str = "native_bootstrap";
/// Data-model version of the tables below; equal to the last SQLite schema version.
const SCHEMA_VERSION: u64 = 68;
/// The transfer prefixes strings with this so the server stores them as text, never as a
/// record link, UUID or datetime that merely looks like one.
const TEXT_SENTINEL: char = '~';
const MANIFEST: &str = "vv_migration:full";
const QUEUE_HOLD: [(&str, &str); 3] = [
    ("jobs_queue_paused", "1"),
    ("surreal_desktop_dispatch_allowed", "0"),
    ("surreal_desktop_queue_initialized", "0"),
];

/// Every application table of data-model version 68, in name order.
const TABLES: [&str; 74] = [
    "derived_projection_state", "downloader_canary_lease", "downloader_history_reset", "downloader_outcome",
    "downloader_outcome_rollup", "downloader_policy_state", "downloader_policy_transition",
    "image_member_retry", "image_subscription", "ingest_provenance", "instagram_subscription",
    "item_speaker", "item_voice_plan", "job", "job_attempt", "job_selected_download",
    "library_download_lineage", "library_item", "library_item_smart_tag", "library_item_tag",
    "library_removal_history", "library_removal_history_source", "localization_preview_active",
    "localization_preview_publication", "localization_workspace_item", "media_availability_observation",
    "media_cleanup_action", "media_cleanup_file", "media_cleanup_group",
    "media_cleanup_reconciliation_candidate", "media_cleanup_run", "media_cleanup_variant",
    "media_file_digest_cache", "media_import_enrichment_checkpoint", "media_import_evidence",
    "media_provider_metadata", "media_provider_metadata_observation",
    "media_provider_metadata_repair_change", "media_provider_metadata_repair_checkpoint",
    "media_source_alias", "media_source_association", "media_source_identity", "media_source_membership",
    "media_title_override", "meta", "playlist_exclusion", "provider_install_lineage",
    "provider_install_owner", "provider_installed_identity", "provider_installed_identity_mutation_guard",
    "provider_subscription_item", "smart_tag", "subscription_activity_rollup", "subtitle_track", "tag",
    "tiktok_subscription", "video_library", "voice_cast_pack", "voice_cast_pack_role",
    "voice_library_profile", "voice_library_reference", "voice_template", "voice_template_reference",
    "voice_template_speaker", "youtube_archive_carrier_cleanup_cursor", "youtube_archive_merge_intent",
    "youtube_archive_merge_intent_failure", "youtube_protection_mutation_generation",
    "youtube_retention_continuation", "youtube_subscription", "youtube_subscription_archive_member",
    "youtube_subscription_archive_rollup", "youtube_subscription_group",
    "youtube_subscription_group_member",
];

/// Tables whose record key is the joined primary key (`KEYS` in the transfer schema).
const NATIVE_KEY_TABLES: [&str; 18] = [
    "job", "job_attempt", "job_selected_download", "media_source_identity", "media_source_membership",
    "playlist_exclusion", "library_item", "youtube_subscription", "youtube_subscription_archive_member",
    "meta", "media_source_alias", "image_member_retry", "image_subscription", "provider_subscription_item",
    "ingest_provenance", "library_download_lineage", "instagram_subscription", "tiktok_subscription",
];

/// `INDEXES`, the publication-date observation index and `EXTRA_INDEXES` of the transfer.
const INDEXES: [(&str, &str, &str); 36] = [
    ("idx_vv_job_target", "job", "target_key"),
    ("idx_vv_job_status", "job", "status"),
    ("idx_vv_job_created", "job", "created_at_ms,vv_id"),
    ("idx_vv_attempt_job", "job_attempt", "job_id,attempt_no"),
    ("idx_vv_priority", "job_selected_download", "ordinal"),
    ("idx_vv_media_source", "media_source_identity", "service,media_id"),
    ("idx_vv_playlist_subscription", "media_source_membership", "source_subscription_id,source_kind"),
    ("idx_vv_playlist_exclusion", "playlist_exclusion", "service,media_id"),
    ("idx_vv_library_uri", "library_item", "source_uri"),
    ("idx_vv_library_created", "library_item", "created_at_ms,vv_id"),
    ("idx_vv_archive_member", "youtube_subscription_archive_member", "subscription_id,video_id"),
    ("idx_vv_provider_metadata_observation_source", "media_provider_metadata_observation", "service,media_id"),
    ("idx_vv_image_alias_url", "media_source_alias", "source_url"),
    ("idx_vv_image_retry_due", "image_member_retry", "job_id,not_before_ms"),
    ("idx_vv_download_lineage_job", "library_download_lineage", "source_job_id,source_job_attempt_no"),
    ("idx_vv_provider_members", "provider_subscription_item", "service,subscription_id"),
    ("idx_vv_provider_member_job", "provider_subscription_item", "job_id"),
    ("idx_vv_downloader_policy_scope", "downloader_policy_state", "provider,operation,auth_fingerprint,runtime_epoch"),
    ("idx_vv_instagram_source", "instagram_subscription", "source_url"),
    ("idx_vv_tiktok_source", "tiktok_subscription", "source_url"),
    ("idx_vv_provider_metadata_source", "media_provider_metadata", "service,media_id"),
    ("idx_vv_title_override_source", "media_title_override", "service,media_id"),
    ("idx_vv_attempt_created", "job_attempt", "job_id,created_at_ms"),
    ("idx_vv_job_batch_created", "job", "batch_id,created_at_ms"),
    ("idx_vv_job_item_created", "job", "item_id,created_at_ms"),
    ("idx_vv_job_type_status_created", "job", "type,status,created_at_ms"),
    ("idx_vv_source_identity_library_item", "media_source_identity", "library_item_id"),
    ("idx_vv_search_membership_media", "media_source_membership", "media_id"),
    ("idx_vv_search_override_media", "media_title_override", "media_id"),
    ("idx_vv_search_metadata_media", "media_provider_metadata", "media_id"),
    ("idx_vv_search_item_tag", "library_item_tag", "item_id"),
    ("idx_vv_search_item_smart_tag", "library_item_smart_tag", "item_id"),
    ("idx_vv_search_tag_vv_id", "tag", "vv_id"),
    ("idx_vv_search_smart_tag_vv_id", "smart_tag", "vv_id"),
    ("idx_vv_library_status_created", "library_item", "file_status,created_at_ms"),
    ("idx_vv_library_import_path", "library_item", "media_path.?.lowercase()"),
];

/// Profile-specific values of the seed rows.
pub struct NativeProfileSeed {
    default_video_library_root: String,
    now_ms: i64,
}

impl NativeProfileSeed {
    /// Resolves the default video library root exactly as a first SQLite launch stored it.
    pub fn for_paths(paths: &AppPaths) -> Result<Self, String> {
        let root = crate::video_libraries::default_video_library_root(paths).map_err(|error| error.to_string())?;
        Ok(Self {
            default_video_library_root: root.to_string_lossy().to_string(),
            now_ms: crate::surreal_trial_work_store::now_ms(),
        })
    }
}

/// Record key the transfer gives a row: the joined primary key for tables with a native key
/// contract, otherwise the SHA-256 of the typed primary key.
fn record_key(table: &str, primary: &[Value]) -> String {
    if NATIVE_KEY_TABLES.contains(&table) {
        return primary.iter().map(|value| match value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        }).collect::<Vec<_>>().join("__");
    }
    let typed: Vec<Value> = primary.iter().map(|value| match value {
        Value::String(_) => json!(["str", value]),
        _ => json!(["int", value]),
    }).collect();
    format!("{:x}", Sha256::digest(Value::Array(typed).to_string()))
}

struct SeedRow {
    table: &'static str,
    record: Map<String, Value>,
}

fn seed_row(table: &'static str, rowid: i64, primary: &[&str], fields: Value) -> SeedRow {
    let Value::Object(fields) = fields else { unreachable!("seed rows are objects") };
    let key: Vec<Value> = primary.iter().map(|column| fields[*column].clone()).collect();
    let mut record = Map::new();
    record.insert("id".into(), json!(record_key(table, &key)));
    record.insert("vv_sqlite_rowid".into(), json!(rowid));
    for (column, value) in fields {
        record.insert(if column == "id" { "vv_id".into() } else { column }, value);
    }
    SeedRow { table, record }
}

/// The rows a first SQLite launch left in an empty database, in the shape the transfer gives
/// them (`vv_id` for `id`, `vv_sqlite_rowid`, transfer record keys). Runtime code already reads
/// migrated rows of exactly this shape.
fn seed_rows(seed: &NativeProfileSeed) -> Vec<SeedRow> {
    let projection = |rowid, name: &str, dirty| seed_row(
        "derived_projection_state", rowid, &["projection"],
        json!({"projection": name, "dirty": dirty, "updated_at_ms": 0}),
    );
    vec![
        projection(1, "subscription_activity", 1),
        projection(2, "youtube_archive", 1),
        projection(3, "library_source_candidates", 0),
        seed_row("media_provider_metadata_repair_checkpoint", 1, &["singleton"], json!({
            "singleton": 1, "state": "idle", "after_job_created_at_ms": null, "after_job_id": null,
            "scanned_count": 0, "repaired_count": 0, "unavailable_count": 0, "conflict_count": 0,
            "last_error": null, "updated_at_ms": 0,
        })),
        seed_row("meta", 1, &["key"], json!({"key": "schema_version", "value": SCHEMA_VERSION.to_string()})),
        seed_row("meta", 2, &["key"], json!({"key": "active_video_library_id", "value": "default-video-library"})),
        seed_row("video_library", 1, &["id"], json!({
            "id": "default-video-library", "name": "Default video library",
            "root_path": seed.default_video_library_root, "active": 1, "kind": "default",
            "created_at_ms": seed.now_ms, "updated_at_ms": seed.now_ms,
        })),
        seed_row("youtube_archive_carrier_cleanup_cursor", 1, &["singleton"], json!({
            "singleton": 1, "after_intent_id": null, "generation": 0, "updated_at_ms": 0,
        })),
        seed_row("youtube_retention_continuation", 1, &["singleton"], json!({
            "singleton": 1, "pending": 1, "consecutive_failures": 0, "updated_at_ms": 0,
        })),
    ]
}

fn transport(record: &Map<String, Value>) -> Value {
    Value::Object(record.iter().map(|(field, value)| {
        let value = match value {
            Value::String(text) if field != "id" => json!(format!("{TEXT_SENTINEL}{text}")),
            other => other.clone(),
        };
        (field.clone(), value)
    }).collect())
}

/// Definition requests in the order they are sent. The pinned server takes about a second to
/// define one index, so each index is its own request and stays far below the client timeout;
/// repeating any of them on an existing store is a no-op.
fn definitions() -> Vec<String> {
    let tables: Vec<String> = ["vv_migration", "trial_profile"].iter().chain(TABLES.iter())
        .map(|table| format!("DEFINE TABLE IF NOT EXISTS {table} SCHEMALESS;
")).collect();
    tables.chunks(16).map(|chunk| chunk.concat())
        .chain(INDEXES.iter().map(|(name, table, fields)| {
            format!("DEFINE INDEX IF NOT EXISTS {name} ON {table} FIELDS {fields};")
        }))
        .collect()
}

fn counts(rows: &[SeedRow]) -> Map<String, Value> {
    TABLES.iter().map(|table| {
        ((*table).to_string(), json!(rows.iter().filter(|row| row.table == *table).count()))
    }).collect()
}

/// Identifies exactly what was written: definitions plus every seed row.
fn content_sha256(rows: &[SeedRow]) -> String {
    let rows: Vec<Value> = rows.iter().map(|row| json!([row.table, row.record])).collect();
    let content = json!({
        "origin": ORIGIN, "user_version": SCHEMA_VERSION, "tables": TABLES.as_slice(),
        "indexes": INDEXES.iter().map(|(name, table, fields)| json!([name, table, fields])).collect::<Vec<_>>(),
        "rows": rows,
    });
    format!("{:x}", Sha256::digest(content.to_string()))
}

fn create_store(store: &SurrealTrial, seed: &NativeProfileSeed) -> Result<(), String> {
    let rows = seed_rows(seed);
    let counts = counts(&rows);
    let row_count = rows.len();
    let mut params = Map::new();
    let mut sql = String::from("BEGIN TRANSACTION;\n");
    for table in TABLES {
        let page: Vec<Value> = rows.iter().filter(|row| row.table == table).map(|row| transport(&row.record)).collect();
        if page.is_empty() {
            continue;
        }
        // Same statement the transfer uses to store a page of rows.
        sql.push_str(&format!(
            "INSERT INTO {table} $rows_{table}.map(|$row| object::from_entries(
                object::entries($row).map(|$field| [
                    $field[0],
                    IF $field[0] != 'id' AND type::is_string($field[1]) {{
                        IF string::starts_with($field[1], '{TEXT_SENTINEL}') {{
                            string::slice($field[1], 1)
                        }} ELSE {{ $field[1] }}
                    }} ELSE {{ $field[1] }}
                ])
            )) RETURN NONE;\n"
        ));
        params.insert(format!("rows_{table}"), Value::Array(page));
    }
    sql.push_str(&format!("CREATE {MANIFEST} CONTENT $manifest RETURN NONE;\n"));
    sql.push_str("UPSERT trial_profile:owner SET nonce = $nonce RETURN NONE;\n");
    for (key, value) in QUEUE_HOLD {
        sql.push_str(&format!("UPSERT meta:{key} SET key = '{key}', value = '{value}' RETURN NONE;\n"));
    }
    sql.push_str("COMMIT TRANSACTION;");
    params.insert("manifest".into(), json!({
        "status": "complete", "exact_verified": true, "format_version": 1, "origin": ORIGIN,
        "source_sha256": content_sha256(&rows), "user_version": SCHEMA_VERSION,
        "counts": counts, "table_count": TABLES.len(), "row_count": row_count,
    }));
    params.insert("nonce".into(), json!(store.profile_nonce()));
    store.query(&sql, Value::Object(params))?;

    // Read every seed row back before the store may be activated.
    for table in TABLES {
        let expected: Vec<&SeedRow> = rows.iter().filter(|row| row.table == table).collect();
        if expected.is_empty() {
            continue;
        }
        let queue_rows = if table == "meta" { QUEUE_HOLD.len() } else { 0 };
        let stored = store.query(
            &format!("SELECT *, <string> record::id(id) AS vv_bootstrap_key FROM {table};"), json!({}),
        )?;
        let stored = stored.first().and_then(Value::as_array).ok_or("New SurrealDB store returned no seed rows")?;
        if stored.len() != expected.len() + queue_rows {
            return Err(format!("New SurrealDB store holds unexpected rows: {table}"));
        }
        for row in expected {
            let found = stored.iter().find(|candidate| candidate["vv_bootstrap_key"] == row.record["id"])
                .and_then(Value::as_object).ok_or_else(|| format!("New SurrealDB store lost a seed row: {table}"))?;
            let same = found.len() == row.record.len() + 1
                && row.record.iter().all(|(field, value)| field == "id" || found.get(field) == Some(value));
            if !same {
                return Err(format!("New SurrealDB store changed a seed row: {table}"));
            }
        }
    }
    Ok(())
}

/// Refuses a store that was not created by this bootstrap.
pub(crate) fn require_native_origin(store: &SurrealTrial) -> Result<(), String> {
    let origin = store.query(&format!("RETURN {MANIFEST}.origin;"), json!({}))?;
    if origin.as_slice() != [json!(ORIGIN)] {
        return Err("SurrealDB store was not created as a new profile".into());
    }
    Ok(())
}

/// Brings an owned, empty or partly created store to the full native state and returns the
/// content hash recorded in its verification record. Safe to repeat after an interruption:
/// definitions use `IF NOT EXISTS` and all rows are written in one transaction.
pub(crate) fn apply(store: &SurrealTrial, seed: &NativeProfileSeed) -> Result<String, String> {
    for request in definitions() {
        store.query(&request, json!({}))?;
    }
    let existing = store.query(&format!("SELECT * FROM ONLY {MANIFEST};"), json!({}))?;
    if existing.first().is_none_or(Value::is_null) {
        create_store(store, seed)?;
    }
    require_native_origin(store)?;
    store.require_profile_identity()?;
    let migration = store.verified_migration()?;
    let recorded = store.query(&format!("RETURN {MANIFEST}.counts;"), json!({}))?;
    let recorded = recorded.first().and_then(Value::as_object).ok_or("New SurrealDB store has no table counts")?;
    if migration.user_version != SCHEMA_VERSION || migration.table_count != TABLES.len() as u64
        || recorded.len() != TABLES.len() || TABLES.iter().any(|table| !recorded.contains_key(*table))
    {
        return Err("New SurrealDB store does not match this build's tables".into());
    }
    let count_sql: String = TABLES.iter()
        .map(|table| format!("RETURN (SELECT count() AS total FROM {table} GROUP ALL)[0].total ?? 0;\n")).collect();
    let stored = store.query(&count_sql, json!({}))?;
    for (table, stored) in TABLES.iter().zip(&stored) {
        let held = if *table == "meta" { QUEUE_HOLD.len() as u64 } else { 0 };
        if stored.as_u64() != recorded[*table].as_u64().map(|count| count + held) {
            return Err(format!("New SurrealDB store holds unexpected rows: {table}"));
        }
    }
    let flags = store.query(
        "RETURN [meta:jobs_queue_paused.value, meta:surreal_desktop_dispatch_allowed.value,
            meta:surreal_desktop_queue_initialized.value];",
        json!({}),
    )?;
    if flags.as_slice() != [json!(QUEUE_HOLD.map(|(_, value)| value))] {
        return Err("New SurrealDB store queue is not held".into());
    }
    Ok(migration.source_sha256)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{collections::BTreeSet, path::Path};

    const TRANSFER_SCHEMA: &str = include_str!("../resources/tooling/voxvulgi_surreal_transfer_schema.py");
    const FULL_TRANSFER: &str = include_str!("../resources/tooling/voxvulgi_surreal_full_transfer.py");
    const FIRST_LAUNCH: &str = include_str!("../resources/tooling/surreal_first_launch.py");

    fn python_tuple<'a>(source: &'a str, name: &str) -> &'a str {
        let start = format!("\n{name} = (\n");
        let from = source.find(&start).unwrap_or_else(|| panic!("{name} is missing")) + start.len();
        &source[from..from + source[from..].find("\n)\n").unwrap()]
    }

    fn index_triples(block: &str) -> Vec<(String, String, String)> {
        let entry = regex::Regex::new(r#"\("([^"]+)", "([^"]+)", "([^"]+)"\)"#).unwrap();
        assert_eq!(entry.captures_iter(block).count(), block.lines().count(), "unparsed index entry");
        entry.captures_iter(block).map(|found| (found[1].into(), found[2].into(), found[3].into())).collect()
    }

    /// Frozen snapshot of the empty schema-v68 database a first SQLite launch created: the
    /// `user_version`, every table in name order, its primary key, columns and rows. It was
    /// generated once, while SQLite still built, by
    /// `wp0354_delete_in_mt05_empty_sqlite_snapshot_equals_a_real_empty_sqlite_database`.
    const EMPTY_SQLITE_V68: &str = include_str!("surreal_desktop_bootstrap_fixture/empty_sqlite_v68.json");
    /// Stands for the profile-specific default video library root in the frozen snapshots.
    pub(crate) const ROOT_PLACEHOLDER: &str = "<default_video_library_root>";
    /// Stands for the creation time of the default video library in the frozen snapshot.
    const CREATED_PLACEHOLDER: &str = "<created_at_ms>";

    /// Compares a regenerated snapshot with the checked-in file; with
    /// `VOXVULGI_WP0354_WRITE_FIXTURES` set it rewrites the file instead.
    /// WP-0354: DELETE IN MT-05 together with the two tests that call it.
    pub(crate) fn check_frozen_snapshot(name: &str, checked_in: &str, regenerated: &Value) {
        let regenerated = format!("{}\n", serde_json::to_string_pretty(regenerated).unwrap());
        if std::env::var_os("VOXVULGI_WP0354_WRITE_FIXTURES").is_some() {
            let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/surreal_desktop_bootstrap_fixture").join(name);
            std::fs::write(file, regenerated).unwrap();
            return;
        }
        assert!(checked_in.replace("\r\n", "\n") == regenerated,
            "{name} no longer equals what SQLite and the migration produce; the schema or the migration drifted");
    }

    /// Creates the empty database of a first SQLite launch. Only tests may do this.
    /// WP-0354: DELETE IN MT-05; only the two snapshot regeneration tests still call it.
    #[cfg(not(feature = "surreal_only"))]
    pub(crate) fn empty_sqlite_profile(directory: &Path) -> AppPaths {
        let paths = AppPaths::new(directory.to_path_buf());
        paths.ensure_dirs().unwrap();
        crate::db::ensure_schema(&paths).unwrap();
        crate::video_libraries::ensure_default_video_library(&paths).unwrap();
        paths
    }

    pub(crate) fn index_names() -> Vec<(&'static str, &'static str)> {
        INDEXES.iter().map(|(name, table, _)| (*name, *table)).collect()
    }

    #[test]
    fn indexes_keys_and_queue_hold_match_the_transfer_programs() {
        let schema = TRANSFER_SCHEMA.replace("\r\n", "\n");
        let transfer = FULL_TRANSFER.replace("\r\n", "\n");
        let first_launch = FIRST_LAUNCH.replace("\r\n", "\n");

        let mut expected = index_triples(python_tuple(&schema, "INDEXES"));
        expected.extend(index_triples(python_tuple(&transfer, "EXTRA_INDEXES")));
        let observation = regex::Regex::new(r#"DEFINE INDEX IF NOT EXISTS (\w+) "\s+"ON (\w+) FIELDS ([^;]+);"#).unwrap();
        let observation: Vec<_> = observation.captures_iter(&transfer)
            .map(|found| (found[1].to_string(), found[2].to_string(), found[3].to_string())).collect();
        assert_eq!(observation.len(), 1, "the transfer defines exactly one index outside its index lists");
        expected.extend(observation);
        let expected: BTreeSet<_> = expected.into_iter().collect();
        let native: BTreeSet<_> = INDEXES.iter()
            .map(|(name, table, fields)| (name.to_string(), table.to_string(), fields.to_string())).collect();
        assert_eq!(native.len(), INDEXES.len(), "duplicate native index");
        assert_eq!(native, expected);
        assert!(INDEXES.iter().all(|(_, table, _)| TABLES.contains(table)));
        // The statements this module writes are the ones the transfer writes.
        assert!(transfer.contains("DEFINE INDEX IF NOT EXISTS {name} ON {table} FIELDS {fields};"));
        assert!(transfer.contains("DEFINE TABLE IF NOT EXISTS {table.name} SCHEMALESS"));
        assert!(transfer.contains(&format!("TEXT_SENTINEL = \"{TEXT_SENTINEL}\"")));
        assert!(transfer.contains(&format!("MANIFEST = \"{MANIFEST}\"")));
        assert!(transfer.contains(&format!("SQLITE_SCHEMA_VERSION = {SCHEMA_VERSION}\n")));
        assert!(transfer.contains(&format!("SQLITE_TABLE_COUNT = {}\n", TABLES.len())));
        assert!(transfer.contains("FORMAT_VERSION = 1\n"));

        let keyed = regex::Regex::new(r#"(?m)^    "(\w+)": \("#).unwrap();
        let keyed: BTreeSet<_> = keyed.captures_iter(&schema).map(|found| found[1].to_string()).collect();
        assert_eq!(keyed, NATIVE_KEY_TABLES.iter().map(|table| table.to_string()).collect());

        let hold = regex::Regex::new(r"UPSERT meta:(\w+) SET key='(\w+)', value='(\w+)'").unwrap();
        let hold: Vec<_> = hold.captures_iter(&first_launch).map(|found| {
            assert_eq!(&found[1], &found[2]);
            (found[1].to_string(), found[3].to_string())
        }).collect();
        assert_eq!(hold, QUEUE_HOLD.map(|(key, value)| (key.to_string(), value.to_string())));
        assert!(first_launch.contains("UPSERT trial_profile:owner SET nonce=$nonce"));
    }

    #[test]
    fn every_table_and_index_is_defined_in_bounded_requests() {
        let requests = definitions();
        let all = requests.concat();
        assert_eq!(all.matches("DEFINE TABLE IF NOT EXISTS ").count(), TABLES.len() + 2);
        assert_eq!(all.matches("DEFINE INDEX IF NOT EXISTS ").count(), INDEXES.len());
        assert!(TABLES.iter().all(|table| all.contains(&format!("DEFINE TABLE IF NOT EXISTS {table} SCHEMALESS;"))));
        assert!(requests.iter().all(|request| {
            request.matches("DEFINE INDEX").count() <= 1 && request.matches("DEFINE TABLE").count() <= 16
        }));
    }

    #[test]
    fn record_keys_match_the_transfer() {
        // Keys observed in a store migrated from an empty schema-v68 database.
        assert_eq!(record_key("meta", &[json!("schema_version")]), "schema_version");
        assert_eq!(record_key("job_attempt", &[json!("a"), json!(2)]), "a__2");
        assert_eq!(record_key("video_library", &[json!("default-video-library")]),
            "30b462d947725cd3a3a7c6ff1ca8607df0be00bbe64ca401f391c320ee366c8e");
        assert_eq!(record_key("youtube_retention_continuation", &[json!(1)]),
            "973e5a5d85038ab26295e8d49943147d7bc7c31ac3dc47a5a689bffd295ce726");
    }

    fn strings(list: &Value) -> Vec<String> {
        list.as_array().unwrap().iter().map(|entry| entry.as_str().unwrap().to_string()).collect()
    }

    #[test]
    fn tables_and_seed_rows_match_an_empty_sqlite_database() {
        let snapshot: Value = serde_json::from_str(EMPTY_SQLITE_V68).unwrap();
        assert_eq!(snapshot["user_version"], json!(SCHEMA_VERSION));
        let snapshot = snapshot["tables"].as_array().unwrap();
        let tables: Vec<&str> = snapshot.iter().map(|table| table["name"].as_str().unwrap()).collect();
        assert_eq!(tables, TABLES, "SQLite schema tables differ from the native table list");
        assert!(TABLES.windows(2).all(|pair| pair[0] < pair[1]));

        let directory = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(directory.path().to_path_buf());
        paths.ensure_dirs().unwrap();
        let mut seed = NativeProfileSeed::for_paths(&paths).unwrap();
        seed.now_ms = 1_764_000_000_123;

        // Rebuild every SQLite row the way the transfer stores it.
        let mut expected = Vec::new();
        for (table, snapshot) in TABLES.into_iter().zip(snapshot) {
            let primary = strings(&snapshot["primary_key"]);
            let columns = strings(&snapshot["columns"]);
            for row in snapshot["rows"].as_array().unwrap() {
                let mut record = Map::new();
                let mut key = vec![Value::Null; primary.len()];
                assert_eq!(row.as_array().unwrap().len(), columns.len(), "{table}");
                for (index, column) in columns.iter().enumerate() {
                    let value = match &row[index] {
                        Value::String(text) if text == ROOT_PLACEHOLDER => json!(seed.default_video_library_root),
                        Value::String(text) if text == CREATED_PLACEHOLDER => json!(seed.now_ms),
                        Value::Null | Value::Number(_) | Value::String(_) => row[index].clone(),
                        other => panic!("extend the seed comparison for {table}.{column}: {other:?}"),
                    };
                    if let Some(position) = primary.iter().position(|name| name == column) {
                        key[position] = value.clone();
                    }
                    record.insert(if column == "id" { "vv_id".into() } else { column.clone() }, value);
                }
                assert!(!primary.is_empty() && key.iter().all(|value| !value.is_null()), "{table}");
                record.insert("id".into(), json!(record_key(table, &key)));
                expected.push((table.to_string(), record));
            }
        }
        let native: Vec<_> = seed_rows(&seed).into_iter().map(|row| (row.table.to_string(), row.record)).collect();
        assert_eq!(native, expected, "native seed rows differ from an empty SQLite database");
        let stored = counts(&seed_rows(&seed));
        assert_eq!(stored.values().filter_map(Value::as_u64).sum::<u64>(), native.len() as u64);
    }

    /// WP-0354: DELETE IN MT-05 together with `rusqlite`. Regenerates the frozen snapshot from a
    /// real empty SQLite database and requires it to equal the checked-in file, so the SQLite
    /// schema, its first-launch rows and the snapshot cannot drift while SQLite still builds.
    #[cfg(not(feature = "surreal_only"))]
    #[test]
    fn wp0354_delete_in_mt05_empty_sqlite_snapshot_equals_a_real_empty_sqlite_database() {
        let directory = tempfile::tempdir().unwrap();
        let paths = empty_sqlite_profile(directory.path());
        let sqlite = rusqlite::Connection::open_with_flags(
            paths.db_dir().join("app.sqlite"), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        ).unwrap();
        let version: u64 = sqlite.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        let names: Vec<String> = sqlite
            .prepare("SELECT name FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name").unwrap()
            .query_map([], |row| row.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
        // The two values of an empty database that differ per profile and per launch.
        let root = NativeProfileSeed::for_paths(&paths).unwrap().default_video_library_root;
        let created: i64 = sqlite.query_row("SELECT created_at_ms FROM video_library", [], |row| row.get(0)).unwrap();
        let mut tables = Vec::new();
        for table in &names {
            let primary: Vec<String> = sqlite
                .prepare("SELECT name FROM pragma_table_info(?1) WHERE pk > 0 ORDER BY pk").unwrap()
                .query_map([table], |row| row.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
            let mut statement = sqlite
                .prepare(&format!("SELECT rowid AS vv_sqlite_rowid, * FROM \"{table}\" ORDER BY rowid")).unwrap();
            let columns: Vec<String> = statement.column_names().into_iter().map(String::from).collect();
            let mut rows = statement.query([]).unwrap();
            let mut stored = Vec::new();
            while let Some(row) = rows.next().unwrap() {
                let mut values = Vec::new();
                for (index, column) in columns.iter().enumerate() {
                    let value = match row.get::<_, rusqlite::types::Value>(index).unwrap() {
                        rusqlite::types::Value::Null => Value::Null,
                        rusqlite::types::Value::Integer(number) => json!(number),
                        rusqlite::types::Value::Text(text) => json!(text),
                        other => panic!("extend the seed comparison for {table}.{column}: {other:?}"),
                    };
                    values.push(match (table.as_str(), column.as_str()) {
                        ("video_library", "root_path") => {
                            assert_eq!(value, json!(root), "the native seed resolves another default root");
                            json!(ROOT_PLACEHOLDER)
                        }
                        ("video_library", "created_at_ms" | "updated_at_ms") => {
                            assert_eq!(value, json!(created));
                            json!(CREATED_PLACEHOLDER)
                        }
                        _ => {
                            assert!(value != json!(ROOT_PLACEHOLDER) && value != json!(CREATED_PLACEHOLDER));
                            value
                        }
                    });
                }
                stored.push(Value::Array(values));
            }
            tables.push(json!({"name": table, "primary_key": primary, "columns": columns, "rows": stored}));
        }
        check_frozen_snapshot("empty_sqlite_v68.json", EMPTY_SQLITE_V68, &json!({
            "about": "WP-0354 frozen snapshot of the empty schema-v68 SQLite database of a first launch. \
Generated by the test wp0354_delete_in_mt05_empty_sqlite_snapshot_equals_a_real_empty_sqlite_database; \
not edited by hand. <default_video_library_root> and <created_at_ms> stand for the two profile-specific values.",
            "user_version": version,
            "tables": tables,
        }));
    }

    #[test]
    fn strings_are_sent_as_text_and_record_keys_are_not() {
        let seed = NativeProfileSeed { default_video_library_root: r"C:\Media\video".into(), now_ms: 7 };
        let rows = seed_rows(&seed);
        let library = rows.iter().find(|row| row.table == "video_library").unwrap();
        let sent = transport(&library.record);
        assert_eq!(sent["root_path"], json!(r"~C:\Media\video"));
        assert_eq!(sent["vv_id"], json!("~default-video-library"));
        assert_eq!(sent["id"], library.record["id"]);
        assert_eq!(sent["created_at_ms"], json!(7));
        assert_eq!(content_sha256(&rows).len(), 64);
        assert_ne!(content_sha256(&rows), content_sha256(&seed_rows(&NativeProfileSeed { now_ms: 8, ..seed })));
    }
}
