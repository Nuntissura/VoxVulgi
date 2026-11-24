//! 4K Video Downloader+ subscription imports into the SurrealDB store, writing what the SQLite
//! `import_youtube_subscriptions_4kvdp_dir` / `_state` wrote. The 4KVDP export folder and its
//! app-state database are third-party and only ever read (the database opens read-only).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use csv::ReaderBuilder;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::fourkvdp_reader::Legacy4kvdpStateDb;
use crate::paths::AppPaths;
use crate::subscriptions::{
    self, FourkvdSubscription, FourkvdSubscriptionEntryRow, Legacy4kvdpContainerKind,
    YoutubeSubscriptionRow, YoutubeSubscriptionUpsert, YoutubeSubscriptionsImport4kvdpStateSummary,
    YoutubeSubscriptionsImport4kvdpSummary, DEFAULT_REFRESH_INTERVAL_MINUTES,
    FOURKVDP_SUBSCRIPTIONS_JSON_FILENAME, FOURKVDP_SUBSCRIPTION_ENTRIES_CSV_FILENAME,
    LEGACY_4KVDP_GROUP_ALL, LEGACY_4KVDP_GROUP_PLAYLISTS, LEGACY_4KVDP_GROUP_SUBSCRIPTIONS,
};
use crate::surreal_desktop_subscriptions::REPLACE_GROUP_MEMBERSHIPS;
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::now_ms;
use crate::EngineError;

use super::{id_binding, io_failed, projection, refused, rows};

/// Media IDs whose identity, alias, membership and association rows commit together.
const MEMBERSHIP_CHUNK: usize = 250;
const ASSOCIATION_KEY_PAGE: usize = 10_000;

/// The SQLite `INSERT ... ON CONFLICT(source_url) DO UPDATE` of an imported subscription. On a
/// conflict the library stays (`COALESCE(NULL, library_id)`); a new row has the fields the
/// SurrealDB subscription editor writes. The state import also replaces its group memberships.
const UPSERT_IMPORTED_SUBSCRIPTION: &str = r#"
BEGIN TRANSACTION;
LET $decode = |$fields| object::from_entries(object::entries($fields).map(|$field| [
    $field[0], IF type::is_string($field[1]) AND string::starts_with($field[1], '~') {
        string::slice($field[1], 1)
    } ELSE { $field[1] }
]));
LET $settings = $decode($update);
LET $source_url = string::slice($source_url_bound, 1);
LET $existing = (SELECT VALUE id FROM youtube_subscription WHERE source_url = $source_url LIMIT 1)[0];
IF $existing != NONE {
    UPDATE $existing MERGE object::extend($settings, { updated_at_ms: $now }) RETURN NONE;
} ELSE {
    CREATE type::record('youtube_subscription', $new_id) CONTENT object::extend($settings, {
        vv_id: $new_id, source_url: $source_url, library_id: NULL, source_status: 'normal',
        consecutive_failures: 0, created_at_ms: $now, updated_at_ms: $now
    }) RETURN NONE;
};
LET $saved = $existing ?? type::record('youtube_subscription', $new_id);
IF $groups != NULL {
    LET $id = $saved.vv_id;
    {REPLACE_GROUP_MEMBERSHIPS}
};
RETURN { existed: $existing != NONE, subscription_id: <string> $saved.vv_id };
COMMIT TRANSACTION;
"#;

/// The SQLite `ensure_subscription_group_by_name_conn`.
const ENSURE_GROUP: &str = r#"
BEGIN TRANSACTION;
LET $name = string::slice($name_bound, 1);
LET $found = (SELECT VALUE vv_id FROM youtube_subscription_group
    WHERE string::lowercase(name) = string::lowercase($name) LIMIT 1)[0];
IF $found = NONE {
    CREATE type::record('youtube_subscription_group', $new_id)
        SET vv_id = $new_id, name = $name, created_at_ms = $now, updated_at_ms = $now RETURN NONE;
};
RETURN { group_id: <string> ($found ?? $new_id) };
COMMIT TRANSACTION;
"#;

/// The SQLite `upsert_imported_source_membership` for one chunk of media IDs of one
/// subscription: identity (`imported_unresolved` when new), canonical watch-URL alias, source
/// membership (inserted, else its snapshot refreshed) and the origin association (only keys the
/// store does not hold yet; deterministic IDs keep a repeat from adding a second row).
const UPSERT_IMPORTED_MEMBERSHIPS: &str = r#"
BEGIN TRANSACTION;
LET $sub = IF $subscription.uuid_reference { $subscription.bound } ELSE { string::slice($subscription.bound, 1) };
LET $sub_text = <string> $sub;
LET $source_url = string::slice($source_url_bound, 1);
LET $title = string::slice($title_bound, 1);
LET $memberships = $media.map(|$bound| type::record('media_source_membership',
    string::concat('youtube__', string::slice($bound, 1), '__', $sub_text)));
LET $existing = SELECT VALUE id FROM $memberships;
FOR $bound IN $media {
    LET $media_id = string::slice($bound, 1);
    LET $canonical = string::concat('https://www.youtube.com/watch?v=', $media_id);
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
        CREATE $alias SET service = 'youtube', media_id = $media_id, source_url = $canonical,
            created_at_ms = $now RETURN NONE;
    };
    LET $membership = type::record('media_source_membership', string::concat('youtube__', $media_id, '__', $sub_text));
    IF $membership.id = NONE {
        CREATE $membership SET service = 'youtube', media_id = $media_id, source_subscription_id = $sub,
            source_kind = $source_kind, source_url_snapshot = $source_url, source_title_snapshot = $title,
            evidence_kind = $evidence_kind, created_at_ms = $now, updated_at_ms = $now RETURN NONE;
    } ELSE {
        UPDATE $membership SET source_kind = $source_kind, source_url_snapshot = $source_url,
            source_title_snapshot = $title, evidence_kind = $evidence_kind, updated_at_ms = $now RETURN NONE;
    };
};
INSERT IGNORE INTO media_source_association $new_associations.map(|$bound| {
    id: crypto::sha256(encoding::json::encode(['media_source_association', 'youtube', string::slice($bound, 1),
        $source_kind, $sub_text])),
    vv_id: rand::uuid::v4(), service: 'youtube', media_id: string::slice($bound, 1), origin_kind: $source_kind,
    source_subscription_id: $sub, source_job_id: NULL, created_at_ms: $now
}) RETURN NONE;
RETURN { inserted: array::len($media) - array::len($existing) };
COMMIT TRANSACTION;
"#;

/// Origin associations already in the store, keyed like the SQLite unique index
/// `(service, media_id, origin_kind, COALESCE(source_subscription_id, ''))`.
const ASSOCIATION_KEYS: &str = "SELECT id AS cursor, service, media_id, origin_kind,
    IF source_subscription_id = NONE OR source_subscription_id = NULL { '' } ELSE { <string> source_subscription_id } AS subscription
    FROM media_source_association WHERE $cursor = NULL OR id > $cursor LIMIT $limit;";

#[derive(serde::Deserialize)]
struct AssociationKeyRow {
    cursor: String,
    #[serde(default)]
    service: Option<String>,
    #[serde(default)]
    media_id: Option<String>,
    #[serde(default)]
    origin_kind: Option<String>,
    subscription: String,
}

pub(super) type AssociationKey = (String, String, String, String);

/// One imported subscription, normalized like the SQLite import.
struct ImportedSubscription {
    source_url: String,
    title: String,
    folder_map: String,
    output_dir_override: Option<String>,
    active: bool,
}

fn literal(text: &str) -> String {
    format!("~{text}")
}

fn engine(error: EngineError) -> String {
    error.to_string()
}

impl SurrealTrial {
    pub(super) fn archive_admin_association_keys(&self) -> Result<HashSet<AssociationKey>, String> {
        let mut keys = HashSet::new();
        let mut cursor: Option<String> = None;
        loop {
            let page: Vec<AssociationKeyRow> = rows(self.query(
                ASSOCIATION_KEYS, json!({"cursor": cursor, "limit": ASSOCIATION_KEY_PAGE}),
            )?)?;
            let complete = page.len() < ASSOCIATION_KEY_PAGE;
            cursor = page.last().map(|row| row.cursor.clone());
            keys.extend(page.into_iter().map(|row| (
                row.service.unwrap_or_default(), row.media_id.unwrap_or_default(),
                row.origin_kind.unwrap_or_default(), row.subscription,
            )));
            if complete || cursor.is_none() {
                return Ok(keys);
            }
        }
    }

    fn archive_admin_upsert_subscription(
        &self, imported: &ImportedSubscription, groups: Option<&[String]>,
    ) -> Result<(bool, String), String> {
        let normalized = subscriptions::normalize_copied_upsert(YoutubeSubscriptionUpsert {
            id: None,
            title: imported.title.clone(),
            source_url: imported.source_url.clone(),
            folder_map: Some(imported.folder_map.clone()),
            output_dir_override: imported.output_dir_override.clone(),
            library_id: None,
            use_browser_cookies: false,
            browser_cookie_source: None,
            auth_session_input: None,
            clear_auth_session: false,
            active: imported.active,
            preset_id: None,
            group_ids: Vec::new(),
            refresh_interval_minutes: Some(DEFAULT_REFRESH_INTERVAL_MINUTES),
        }).map_err(engine)?;
        let update = json!({
            "title": literal(&normalized.title),
            "folder_map": literal(&normalized.folder_map),
            "output_dir_override": normalized.output_dir_override.as_deref().map(literal),
            "browser_cookie_source": normalized.browser_cookie_source.as_deref().map(literal),
            "use_browser_cookies": i64::from(normalized.use_browser_cookies),
            "active": i64::from(normalized.active),
            "preset_id": normalized.preset_id.as_deref().map(literal),
            "refresh_interval_minutes": normalized.refresh_interval_minutes,
        });
        let statement = UPSERT_IMPORTED_SUBSCRIPTION.replace("{REPLACE_GROUP_MEMBERSHIPS}", REPLACE_GROUP_MEMBERSHIPS);
        let _writer = self.lock_trial_work()?;
        let outcome: Value = projection(self.query(&statement, json!({
            "update": update, "source_url_bound": literal(&normalized.source_url),
            "new_id": Uuid::new_v4().to_string(), "now": now_ms(),
            "groups": groups.map(|groups| groups.iter().map(|group| literal(group)).collect::<Vec<_>>()),
        }))?, "existed")?;
        let id = outcome["subscription_id"].as_str().ok_or("SurrealDB did not confirm the imported subscription")?;
        Ok((outcome["existed"] == true, id.to_owned()))
    }

    fn archive_admin_ensure_group(&self, name: &str) -> Result<String, String> {
        let _writer = self.lock_trial_work()?;
        let outcome: Value = projection(self.query(ENSURE_GROUP, json!({
            "name_bound": literal(name), "new_id": Uuid::new_v4().to_string(), "now": now_ms(),
        }))?, "group_id")?;
        outcome["group_id"].as_str().map(str::to_owned).ok_or_else(|| "SurrealDB did not confirm the group".into())
    }

    /// Identity, alias, membership and association rows for imported entries of one subscription.
    /// Returns the number of newly inserted memberships (the SQLite `memberships_added`).
    pub(super) fn archive_admin_upsert_imported_memberships(
        &self, sub: &YoutubeSubscriptionRow, media_ids: &HashSet<String>, evidence_kind: &str,
        associations: &mut HashSet<AssociationKey>,
    ) -> Result<usize, String> {
        let source_kind = subscriptions::youtube_source_membership_kind(&sub.source_url);
        let mut media: Vec<&String> = media_ids.iter().collect();
        media.sort();
        let mut inserted = 0_usize;
        for chunk in media.chunks(MEMBERSHIP_CHUNK) {
            let fresh: Vec<String> = chunk.iter()
                .filter(|id| !associations.contains(&(
                    "youtube".to_owned(), id.to_string(), source_kind.to_owned(), sub.id.clone(),
                )))
                .map(|id| literal(id))
                .collect();
            let _writer = self.lock_trial_work()?;
            let outcome: Value = projection(self.query(UPSERT_IMPORTED_MEMBERSHIPS, json!({
                "subscription": id_binding(&sub.id),
                "media": chunk.iter().map(|id| literal(id)).collect::<Vec<_>>(),
                "new_associations": fresh,
                "source_url_bound": literal(&sub.source_url), "title_bound": literal(&sub.title),
                "source_kind": source_kind, "evidence_kind": evidence_kind, "now": now_ms(),
            }))?, "inserted")?;
            inserted += outcome["inserted"].as_u64().ok_or("SurrealDB did not confirm the imported memberships")? as usize;
            for id in chunk {
                associations.insert(("youtube".to_owned(), (*id).clone(), source_kind.to_owned(), sub.id.clone()));
            }
        }
        Ok(inserted)
    }

    /// The SQLite `seed_archives_from_4kvdp_*_entries` second half: archive members, then the
    /// imported source memberships. Returns `(seeded_subs, failures, memberships_added)`.
    fn archive_admin_seed_imported_entries(
        &self, paths: &AppPaths, by_source_url: HashMap<String, HashSet<String>>, evidence_kind: &str,
    ) -> Result<(usize, usize, usize), String> {
        let subscriptions: HashMap<String, YoutubeSubscriptionRow> = self.desktop_youtube_subscriptions(paths)?
            .into_iter().map(|sub| (sub.source_url.clone(), sub)).collect();
        let mut associations = if by_source_url.is_empty() { HashSet::new() } else { self.archive_admin_association_keys()? };
        let mut seeded = 0_usize;
        let mut failures = 0_usize;
        let mut memberships_added = 0_usize;
        let mut ordered: Vec<_> = by_source_url.into_iter().collect();
        ordered.sort_by(|left, right| left.0.cmp(&right.0));
        for (source_url, ids) in ordered {
            let Some(sub) = subscriptions.get(&source_url) else { continue };
            if self.archive_admin_merge_subscription_archive(paths, sub, &ids).is_err() {
                failures += 1;
                continue;
            }
            memberships_added += self.archive_admin_upsert_imported_memberships(sub, &ids, evidence_kind, &mut associations)?;
            seeded += 1;
        }
        Ok((seeded, failures, memberships_added))
    }

    /// `youtube_subscriptions_import_4kvdp_dir`: subscriptions from an exported `subscriptions.json`
    /// and, when present, downloaded entries from `subscription_entries.csv`.
    pub fn desktop_import_youtube_subscriptions_4kvdp_dir(
        &self, paths: &AppPaths, dir: &Path,
    ) -> Result<YoutubeSubscriptionsImport4kvdpSummary, String> {
        let subscriptions_path = dir.join(FOURKVDP_SUBSCRIPTIONS_JSON_FILENAME);
        if !subscriptions_path.exists() {
            return Err(refused(format!(
                "4KVDP import: missing {} in {}", FOURKVDP_SUBSCRIPTIONS_JSON_FILENAME, dir.to_string_lossy()
            )));
        }
        let bytes = std::fs::read(&subscriptions_path).map_err(io_failed)?;
        let raw_subs: Vec<FourkvdSubscription> = serde_json::from_slice(&bytes)
            .map_err(|error| engine(EngineError::from(error)))?;
        let mut summary = YoutubeSubscriptionsImport4kvdpSummary {
            total_in_subscriptions_json: raw_subs.len(),
            imported_subscriptions: 0, inserted: 0, updated: 0, skipped_non_youtube: 0,
            archive_seeded_subscriptions: 0, archive_seeded_entries: 0, archive_skipped_entries: 0,
            archive_seed_failures: 0,
        };
        let mut fourk_id_to_source_url: HashMap<i64, String> = HashMap::new();
        for raw in &raw_subs {
            let url = raw.url.trim();
            if raw.service.trim().to_ascii_lowercase() != "youtube" || url.is_empty() {
                summary.skipped_non_youtube += 1;
                continue;
            }
            let title = subscriptions::fourkvd_title(raw);
            let source_url = subscriptions::normalize_youtube_url(url.to_owned()).map_err(engine)?;
            let imported = ImportedSubscription {
                folder_map: subscriptions::default_folder_map(&title, &source_url),
                output_dir_override: subscriptions::normalize_output_dir(
                    Some(subscriptions::fourkvd_normalize_dirname(&raw.dirname)),
                ),
                active: raw.state.unwrap_or(1) != 0,
                source_url: source_url.clone(),
                title,
            };
            let (existed, _) = self.archive_admin_upsert_subscription(&imported, None)?;
            summary.imported_subscriptions += 1;
            if existed { summary.updated += 1 } else { summary.inserted += 1 }
            fourk_id_to_source_url.insert(raw.id, source_url);
        }
        let entries_path = dir.join(FOURKVDP_SUBSCRIPTION_ENTRIES_CSV_FILENAME);
        if entries_path.exists() {
            let mut reader = ReaderBuilder::new().has_headers(true).flexible(true).from_path(&entries_path)
                .map_err(|error| engine(EngineError::from(error)))?;
            let mut by_source_url: HashMap<String, HashSet<String>> = HashMap::new();
            for row in reader.deserialize::<FourkvdSubscriptionEntryRow>() {
                let Ok(row) = row else {
                    summary.archive_skipped_entries += 1;
                    continue;
                };
                // Observed in the exported DB: status=1 means downloaded/known.
                let target = (row.status == 1).then(|| fourk_id_to_source_url.get(&row.downloader_subscription_info_id))
                    .flatten().zip(subscriptions::youtube_video_id_from_url(&row.reference));
                let Some((source_url, video_id)) = target else {
                    summary.archive_skipped_entries += 1;
                    continue;
                };
                by_source_url.entry(source_url.clone()).or_default().insert(video_id);
                summary.archive_seeded_entries += 1;
            }
            let (seeded, failures, _) = self.archive_admin_seed_imported_entries(paths, by_source_url, "4kvdp_export_entry")?;
            summary.archive_seeded_subscriptions = seeded;
            summary.archive_seed_failures = failures;
        }
        Ok(summary)
    }

    /// `youtube_subscriptions_import_4kvdp_state`: sources, groups and downloaded entries from the
    /// 4KVDP app-state database (read-only), then the imported-identity enrichment.
    pub fn desktop_import_youtube_subscriptions_4kvdp_state(
        &self, paths: &AppPaths, root_dir: &Path, sqlite_path: Option<&Path>,
    ) -> Result<YoutubeSubscriptionsImport4kvdpStateSummary, String> {
        let root_dir = root_dir.canonicalize().unwrap_or_else(|_| root_dir.to_path_buf());
        if !root_dir.exists() || !root_dir.is_dir() {
            return Err(refused(format!("legacy root not found: {}", root_dir.to_string_lossy())));
        }
        let sqlite_path = subscriptions::resolve_legacy_4kvdp_state_db_path(sqlite_path).ok_or_else(|| refused(
            "4KVDP app-state database not found. Analyze the legacy root first or provide a valid SQLite path.",
        ))?;
        let legacy = Legacy4kvdpStateDb::open(&sqlite_path).map_err(engine)?;
        let legacy_rows = legacy.state_rows().map_err(engine)?;
        let group_all = self.archive_admin_ensure_group(LEGACY_4KVDP_GROUP_ALL)?;
        let group_subscriptions = self.archive_admin_ensure_group(LEGACY_4KVDP_GROUP_SUBSCRIPTIONS)?;
        let group_playlists = self.archive_admin_ensure_group(LEGACY_4KVDP_GROUP_PLAYLISTS)?;
        let mut summary = YoutubeSubscriptionsImport4kvdpStateSummary {
            sqlite_path: sqlite_path.to_string_lossy().to_string(),
            total_in_legacy_state: legacy_rows.len(),
            imported_sources: 0, imported_subscription_sources: 0, imported_playlist_sources: 0,
            inserted: 0, updated: 0, skipped_non_youtube: 0, mapped_to_selected_root: 0,
            retained_existing_legacy_dir: 0, missing_target_dirs: 0, archive_seeded_subscriptions: 0,
            archive_seeded_entries: 0, archive_skipped_entries: 0, archive_seed_failures: 0,
            identity_scanned_items: 0, identity_exact_items: 0, identity_ambiguous_items: 0,
            identity_unresolved_items: 0, identity_conflict_items: 0, source_memberships_added: 0,
            group_names: [LEGACY_4KVDP_GROUP_ALL, LEGACY_4KVDP_GROUP_SUBSCRIPTIONS, LEGACY_4KVDP_GROUP_PLAYLISTS]
                .map(str::to_owned).to_vec(),
        };
        let mut fourk_id_to_source_url: HashMap<i64, String> = HashMap::new();
        for raw in &legacy_rows {
            let url = raw.source_url.trim();
            if raw.service_name.trim().to_ascii_lowercase() != "youtube" || url.is_empty() {
                summary.skipped_non_youtube += 1;
                continue;
            }
            let Ok(source_url) = subscriptions::normalize_youtube_url(url.to_owned()) else {
                summary.skipped_non_youtube += 1;
                continue;
            };
            let kind = subscriptions::classify_legacy_4kvdp_kind(raw.container_type, &source_url);
            let title: String = raw.title.trim().chars().take(160).collect();
            let title = if title.is_empty() {
                subscriptions::fourkvd_basename(&raw.dirname).unwrap_or_else(|| "Imported subscription".to_owned())
            } else {
                title
            };
            let resolved = subscriptions::resolve_legacy_output_dir(&root_dir, &raw.dirname);
            if resolved.matched_root_dir {
                summary.mapped_to_selected_root += 1;
            } else if resolved.retained_legacy_dir {
                summary.retained_existing_legacy_dir += 1;
            } else {
                summary.missing_target_dirs += 1;
            }
            let imported = ImportedSubscription {
                folder_map: subscriptions::default_folder_map(raw.title.as_str(), &source_url),
                output_dir_override: Some(resolved.path.to_string_lossy().to_string()),
                active: raw.active,
                source_url: source_url.clone(),
                title,
            };
            let groups = match kind {
                Legacy4kvdpContainerKind::Subscription => {
                    summary.imported_subscription_sources += 1;
                    [group_all.clone(), group_subscriptions.clone()]
                }
                Legacy4kvdpContainerKind::Playlist => {
                    summary.imported_playlist_sources += 1;
                    [group_all.clone(), group_playlists.clone()]
                }
            };
            let (existed, _) = self.archive_admin_upsert_subscription(&imported, Some(&groups))?;
            summary.imported_sources += 1;
            if existed { summary.updated += 1 } else { summary.inserted += 1 }
            fourk_id_to_source_url.insert(raw.id, source_url);
        }
        let mut by_source_url: HashMap<String, HashSet<String>> = HashMap::new();
        legacy.for_each_subscription_entry(|subscription, reference, status| {
            let target = (status == 1).then(|| fourk_id_to_source_url.get(&subscription))
                .flatten().zip(subscriptions::youtube_video_id_from_url(&reference));
            let Some((source_url, video_id)) = target else {
                summary.archive_skipped_entries += 1;
                return;
            };
            by_source_url.entry(source_url.clone()).or_default().insert(video_id);
            summary.archive_seeded_entries += 1;
        }).map_err(engine)?;
        let (seeded, failures, memberships) =
            self.archive_admin_seed_imported_entries(paths, by_source_url, "4kvdp_subscription_entry")?;
        summary.archive_seeded_subscriptions = seeded;
        summary.archive_seed_failures = failures;
        summary.source_memberships_added = memberships;
        let identity = self.archive_admin_enrich_with_legacy(&legacy, &sqlite_path, false, None)?;
        summary.identity_scanned_items = identity.scanned_items;
        summary.identity_exact_items = identity.exact_items;
        summary.identity_ambiguous_items = identity.ambiguous_items;
        summary.identity_unresolved_items = identity.unresolved_items;
        summary.identity_conflict_items = identity.conflict_items;
        Ok(summary)
    }
}
