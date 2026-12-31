use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::library::{
    LibraryCollectionSnapshot, LibraryGroupingItem, LibraryItem, LibraryPage, LibraryQueryOptions,
    LibrarySelectionSnapshot,
};
use crate::provider_metadata::{resolve_display_title_values, DisplayTitleProvenance};
use crate::surreal_trial::SurrealTrial;

pub(crate) mod search;
mod cleanup;
mod files;
#[cfg(all(test, windows))]
pub(crate) use files::on_network_storage;
#[cfg(test)]
pub(crate) use files::{drive_for_test, storage_for_test, StorageKind};
mod hydration;
pub(crate) mod reconciliation;

pub(crate) const MEDIA_COLUMNS: &str = "vv_id AS id, created_at_ms, source_type, source_uri, title, media_path, \
    duration_ms, width, height, container, video_codec, audio_codec, thumbnail_path";
pub(crate) const FILE_COLUMNS: &str = "file_status, file_status_changed_at_ms, file_status_change_source, \
    file_delete_method, file_redownload_authorized_job_id";
const MAX_LIST_PAGE: usize = 1_000;
const MAX_BATCH_IDS: usize = 500;

const RESOLVE_IDENTITY: &str = r#"
LET $resolve_identity = |$item_id| {
    LET $lineage = SELECT service, origin_kind, work_track FROM ONLY
        type::record('library_download_lineage', $item_id);
    LET $preferred = SELECT service, media_id,
        IF service = $lineage.service { 0 } ELSE { 1 } AS lineage_rank,
        IF service = 'youtube' { 0 } ELSE IF service = 'instagram' { 1 }
        ELSE IF service = 'tiktok' { 2 } ELSE { 3 } AS service_rank
        FROM media_source_identity WHERE library_item_id = $item_id
        ORDER BY lineage_rank ASC, service_rank ASC, media_id ASC, service ASC LIMIT 1;
    RETURN { lineage: $lineage, identity: $preferred[0] };
};
"#;

// The title lookups compare against plain variables: inside a closure a field path such as
// `$identity.media_id` in WHERE scans the whole table (about 150 ms per item on a 124k-row
// table) instead of using the (service, media_id) index.
const RESOLVE_CONTEXT: &str = r#"
LET $resolve_context = |$item_id| {
    LET $resolution = $resolve_identity($item_id);
    LET $lineage = $resolution.lineage;
    LET $identity = $resolution.identity;
    LET $identity_service = $identity.service;
    LET $identity_media = $identity.media_id;
    LET $override = IF $identity != NONE {
        SELECT VALUE title FROM media_title_override
            WHERE service = $identity_service AND media_id = $identity_media LIMIT 1
    } ELSE { [] };
    LET $remote = IF $identity != NONE {
        SELECT VALUE raw_title FROM media_provider_metadata
            WHERE service = $identity_service AND media_id = $identity_media LIMIT 1
    } ELSE { [] };
    RETURN { item_id: $item_id, lineage_service: $lineage.service,
        lineage_origin_kind: $lineage.origin_kind, lineage_work_track: $lineage.work_track,
        service: $identity.service, media_id: $identity.media_id,
        override_title: $override[0], remote_title: $remote[0] };
};
"#;

pub(crate) const SUBSCRIPTION_SCOPE: &str = r#"
LET $member_ids = SELECT VALUE
    type::record('media_source_identity', string::concat(service, '__', media_id)).library_item_id
    FROM media_source_membership WHERE source_subscription_id = $subscription_id;
LET $scope_ids = array::distinct($member_ids).filter(|$id| $id != NONE AND $id != NULL);
LET $scope = $scope_ids.map(|$id| type::record('library_item', $id));
"#;

pub(crate) const HYDRATION_CONTEXT: &str = r#"
LET $hydration_item_ids = $items.id;
LET $hydration_identities = SELECT library_item_id, service, media_id, canonical_url
    FROM media_source_identity WHERE library_item_id IN $hydration_item_ids;
LET $hydration_media_ids = array::distinct($hydration_identities.media_id);
LET $hydration_overrides = SELECT service, media_id, title
    FROM media_title_override WHERE media_id IN $hydration_media_ids;
LET $hydration_metadata = SELECT service, media_id, raw_title, uploader_id, uploader_name, canonical_url, source_url
    FROM media_provider_metadata WHERE media_id IN $hydration_media_ids;
LET $resolve_context = |$item_id| {
    LET $lineage = SELECT service, origin_kind, work_track FROM ONLY type::record('library_download_lineage', $item_id);
    LET $preferred = SELECT service, media_id,
        IF service = $lineage.service { 0 } ELSE { 1 } AS lineage_rank,
        IF service = 'youtube' { 0 } ELSE IF service = 'instagram' { 1 }
        ELSE IF service = 'tiktok' { 2 } ELSE { 3 } AS service_rank
        FROM $hydration_identities WHERE library_item_id = $item_id
        ORDER BY lineage_rank ASC, service_rank ASC, media_id ASC, service ASC LIMIT 1;
    LET $identity = $preferred[0];
    LET $override = SELECT VALUE title FROM $hydration_overrides
        WHERE service = $identity.service AND media_id = $identity.media_id LIMIT 1;
    LET $remote = SELECT VALUE raw_title FROM $hydration_metadata
        WHERE service = $identity.service AND media_id = $identity.media_id LIMIT 1;
    RETURN { item_id: $item_id, lineage_service: $lineage.service,
        lineage_origin_kind: $lineage.origin_kind, lineage_work_track: $lineage.work_track,
        service: $identity.service, media_id: $identity.media_id,
        override_title: $override[0], remote_title: $remote[0] };
};
"#;

#[derive(Deserialize)]
pub(crate) struct ItemContext {
    item_id: String,
    lineage_service: Option<String>,
    lineage_origin_kind: Option<String>,
    lineage_work_track: Option<String>,
    service: Option<String>,
    media_id: Option<String>,
    override_title: Option<String>,
    remote_title: Option<String>,
}

impl ItemContext {
    fn apply(self, item: &mut LibraryItem, include_canonical_service: bool) -> Result<(), String> {
        if self.item_id != item.id {
            return Err("SurrealDB library context did not match the requested item".into());
        }
        item.lineage_service = self.lineage_service;
        item.lineage_origin_kind = self.lineage_origin_kind;
        item.lineage_work_track = self.lineage_work_track;
        if include_canonical_service {
            item.canonical_service = item.lineage_service.clone().or_else(|| self.service.clone())
                .or_else(|| legacy_source_service(&item.source_type, &item.source_uri).map(str::to_string));
        }
        if let (Some(service), Some(media_id)) = (self.service, self.media_id) {
            let title = resolve_display_title_values(
                &service, &media_id, self.override_title, self.remote_title, Some(item.title.clone()),
            );
            item.title = title.value;
            item.title_provenance = Some(title.provenance);
            item.title_problem = if title.damaged {
                Some("encoding_damage".into())
            } else if title.placeholder {
                Some("provider_placeholder".into())
            } else {
                None
            };
        } else {
            item.title_provenance = Some(DisplayTitleProvenance::ImportedOrFile);
        }
        Ok(())
    }
}

fn legacy_source_service(source_type: &str, source_uri: &str) -> Option<&'static str> {
    let source_type = source_type.to_ascii_lowercase();
    if matches!(source_type.as_str(), "local_file" | "import" | "4kvdp_import") {
        return None;
    }
    let source_uri = source_uri.to_ascii_lowercase();
    if source_uri.contains("youtube.com") || source_uri.contains("youtu.be") || source_type.contains("youtube") {
        Some("youtube")
    } else if source_uri.contains("instagram.com") || source_type.contains("instagram") {
        Some("instagram")
    } else if source_uri.contains("tiktok.com") || source_type.contains("tiktok") {
        Some("tiktok")
    } else {
        None
    }
}

pub(crate) fn apply_contexts(items: &mut [LibraryItem], contexts: Vec<ItemContext>, include_canonical_service: bool) -> Result<(), String> {
    if contexts.len() != items.len() {
        return Err("SurrealDB library context did not return the complete page".into());
    }
    for (item, context) in items.iter_mut().zip(contexts) {
        context.apply(item, include_canonical_service)?;
    }
    Ok(())
}

#[derive(Deserialize)]
struct HydratedPage {
    items: Vec<LibraryItem>,
    contexts: Vec<ItemContext>,
}

/// Candidate sets up to this size are read record by record (identities by an indexed lookup
/// per item, about 0.05 ms each); larger ones and unrestricted queries use one plain table
/// scan, which costs well under a microsecond per row.
const BASE_FETCH_LIMIT: usize = 4_000;
const PULL_RESPONSE_LIMIT: u64 = 256 * 1024 * 1024;

const LINEAGE_ROW: &str = "[item_id, service, origin_kind, work_track, item_created_at_ms]";
const IDENTITY_ROW: &str = "[library_item_id, service, media_id]";
const FAVORITE_IDS: &str = "LET $favorite_ids = SELECT VALUE vv_id FROM array::distinct($favorites)
    .filter(|$id| type::is_uuid($id) OR (type::is_string($id) AND $id != ''))
    .map(|$id| type::record('library_item', $id)) WHERE vv_id != NONE;\n";

const IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp", "gif", "bmp", "tif", "tiff", "svg", "avif", "heic"];
const AUDIO_EXTENSIONS: &[&str] = &["mp3", "wav", "flac", "aac", "m4a", "ogg"];
const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mkv", "webm", "mov", "avi"];

type LineageRow = (Option<String>, Option<String>, Option<String>, Option<String>, Option<i64>);
type IdentityRow = (Option<String>, Option<String>, Option<String>);
type TitleRow = (Option<String>, Option<String>, Option<String>);
type ObservationRow = (Option<String>, Option<String>, Value);
type Identity<'a> = (Option<&'a str>, Option<&'a str>);

/// Optional `library_item` columns of a pull, at fixed positions after id, creation time and
/// file status. Trailing unused columns are left out and inner unused ones are sent as NONE.
#[derive(Clone, Copy, Default)]
struct Columns {
    rowid: bool,
    source: bool,
    path: bool,
    title: bool,
    kind: bool,
}

impl Columns {
    fn projection(self) -> String {
        let optional = [
            (self.rowid, "vv_sqlite_rowid"), (self.source, "source_type"), (self.source, "source_uri"),
            (self.path, "media_path"), (self.title, "title"), (self.kind, "width"), (self.kind, "height"),
            (self.kind, "video_codec"), (self.kind, "audio_codec"),
        ];
        let used = optional.iter().rposition(|(wanted, _)| *wanted).map_or(0, |last| last + 1);
        let mut columns = vec!["vv_id", "created_at_ms", "file_status"];
        columns.extend(optional[..used].iter().map(|(wanted, name)| if *wanted { *name } else { "NONE" }));
        format!("[{}]", columns.join(", "))
    }
}

#[derive(Clone, Copy, Default)]
struct Tables {
    lineage: bool,
    identities: bool,
    titles: bool,
    observations: bool,
}

/// One `library_item` row of a pull. Rows travel as bare fields because every expression or
/// predicate the server evaluates costs several microseconds per row; filters, joins and
/// ordering run here instead.
struct PulledItem {
    id: String,
    created_at_ms: i64,
    file_status: Option<String>,
    rowid: Option<i64>,
    source_type: Option<String>,
    source_uri: Option<String>,
    media_path: Option<String>,
    title: Option<String>,
    has_dimensions: bool,
    has_video_codec: bool,
    has_audio_codec: bool,
    lineage_service: Option<String>,
}

impl PulledItem {
    fn from_row(mut row: Vec<Value>) -> Result<Option<Self>, String> {
        let mut take = |index: usize| row.get_mut(index).map(Value::take).unwrap_or(Value::Null);
        let text = |value: Value| match value { Value::String(text) => Some(text), _ => None };
        let Some(id) = id_text(&take(0)) else { return Ok(None); };
        let created_at_ms = take(1).as_i64().ok_or("Invalid SurrealDB library data: item creation time")?;
        let (file_status, rowid) = (text(take(2)), take(3).as_i64());
        let (source_type, source_uri, media_path, title) = (text(take(4)), text(take(5)), text(take(6)), text(take(7)));
        let has_dimensions = !take(8).is_null() || !take(9).is_null();
        let filled = |value: Value| !value.is_null() && value != Value::String(String::new());
        let (has_video_codec, has_audio_codec) = (filled(take(10)), filled(take(11)));
        Ok(Some(Self {
            id, created_at_ms, file_status, rowid, source_type, source_uri, media_path, title,
            has_dimensions, has_video_codec, has_audio_codec, lineage_service: None,
        }))
    }
}

struct QueryScope<'a> {
    file_status: &'a str,
    descending: bool,
    source: &'a str,
    subscription_id: Option<&'a str>,
    media_kind: &'a str,
    favorites: Option<&'a [String]>,
    single: bool,
    lineage_track: Option<&'a str>,
    lineage_sort: bool,
    from: Option<i64>,
    until: Option<i64>,
    availability: &'a str,
    loose_only: bool,
    literal_search: Option<String>,
    /// `search::literal_pattern` of the needle, when the search can use `FAST_SEARCH_HITS`.
    search_pattern: Option<String>,
    title_sort: bool,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum SortKey {
    Number(i64),
    Text(String),
}

#[derive(Deserialize)]
struct Pulled {
    library_rows: Vec<Vec<Value>>,
    #[serde(default)]
    base_ids: Option<Vec<Value>>,
    #[serde(default)]
    favorite_ids: Option<Vec<Value>>,
    #[serde(default)]
    lineage: Option<Vec<LineageRow>>,
    #[serde(default)]
    identities: Option<Vec<IdentityRow>>,
    #[serde(default)]
    metadata: Option<Vec<TitleRow>>,
    #[serde(default)]
    overrides: Option<Vec<TitleRow>>,
    #[serde(default)]
    observations: Option<Vec<ObservationRow>>,
}

fn id_text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

fn id_set(values: Option<Vec<Value>>) -> Option<HashSet<String>> {
    values.map(|values| values.iter().filter_map(id_text).collect())
}

fn has_extension(path: &str, extensions: &[&str]) -> bool {
    path.rsplit_once('.').is_some_and(|(_, extension)| extensions.iter().any(|known| extension.eq_ignore_ascii_case(known)))
}

fn media_kind(item: &PulledItem) -> &'static str {
    let path = item.media_path.as_deref().unwrap_or_default();
    if has_extension(path, IMAGE_EXTENSIONS) {
        "image"
    } else if has_extension(path, AUDIO_EXTENSIONS) {
        "audio"
    } else if item.has_dimensions || item.has_video_codec || has_extension(path, VIDEO_EXTENSIONS) {
        "video"
    } else if item.has_audio_codec {
        "audio"
    } else {
        "other"
    }
}

/// The identity that names an item: the lineage service first, then YouTube, Instagram, TikTok,
/// then the smallest media id and service.
fn preferred_identity<'a>(identities: Option<&Vec<Identity<'a>>>, lineage_service: Option<&str>) -> Option<Identity<'a>> {
    identities?.iter().copied().min_by_key(|(service, media_id)| {
        let lineage_rank = u8::from(*service != lineage_service);
        let service_rank = match service {
            Some("youtube") => 0_u8,
            Some("instagram") => 1,
            Some("tiktok") => 2,
            _ => 3,
        };
        (lineage_rank, service_rank, *media_id, *service)
    })
}

/// The title a title sort orders by; mirrors `search::DISPLAY_TITLE`.
fn sort_title(stored: Option<&str>, identity: Option<Identity<'_>>, override_title: Option<&str>, remote_title: Option<&str>) -> String {
    let Some(service) = identity.and_then(|(service, _)| service) else {
        return stored.unwrap_or_default().to_owned();
    };
    let media_id = identity.and_then(|(_, media_id)| media_id).unwrap_or_default();
    let override_title = override_title.unwrap_or_default().trim();
    if !override_title.is_empty() {
        return override_title.to_owned();
    }
    let remote = remote_title.unwrap_or_default().trim();
    let fold = |value: &str| value.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let prefix = ["youtube video ", "instagram media ", "tiktok video "].into_iter()
        .find(|prefix| service.trim().eq_ignore_ascii_case(prefix.split(' ').next().unwrap_or_default()));
    let placeholder = prefix.is_some_and(|prefix| fold(remote) == format!("{prefix}{}", fold(media_id)));
    if !remote.is_empty() && !remote.contains('\u{fffd}') && !placeholder {
        return remote.to_owned();
    }
    let imported = stored.unwrap_or_default().trim();
    if !imported.is_empty() {
        return imported.to_owned();
    }
    let mut letters = service.chars();
    let name = match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect::<String>(),
        None => "Provider".to_owned(),
    };
    format!("{name} {media_id}")
}

fn option_value<'a>(value: Option<&'a str>, default: &'a str, allowed: &[&str], name: &str) -> Result<&'a str, String> {
    let value = value.unwrap_or(default).trim();
    if allowed.contains(&value) { Ok(value) } else { Err(format!("unsupported library {name}: {value}")) }
}

impl<'a> QueryScope<'a> {
    fn new(options: &'a LibraryQueryOptions) -> Result<Self, String> {
        let sort = option_value(options.sort_by.as_deref(), "date", &["date", "title"], "sort")?;
        if matches!((options.date_from_ms, options.date_until_ms), (Some(from), Some(until)) if from > until) {
            return Err("library date lower bound is after the upper bound".into());
        }
        let media_kind = option_value(options.media_type.as_deref(), "all", &["all", "video", "image", "audio", "favorites", "other"], "media type filter")?;
        let favorites = options.favorite_item_ids.as_deref();
        let direction = option_value(options.direction.as_deref(), "desc", &["asc", "desc"], "sort direction")?;
        let literal_search = search::literal_search(options.query.as_deref());
        let search_pattern = literal_search.as_deref().and_then(|literal| search::literal_pattern(&literal[1..]));
        Ok(Self {
            file_status: option_value(options.file_status.as_deref(), "available", &["available", "operator_deleted", "deleted", "all"], "file status filter")?,
            descending: direction != "asc",
            source: option_value(options.source.as_deref(), "all", &["all", "youtube", "instagram", "tiktok", "local"], "source filter")?,
            subscription_id: options.source_subscription_id.as_deref().map(str::trim).filter(|id| !id.is_empty()),
            media_kind: if media_kind == "favorites" { "all" } else { media_kind },
            favorites: if media_kind == "favorites" { Some(favorites.unwrap_or_default()) } else { favorites },
            single: options.single_video_only,
            lineage_track: options.lineage_work_track.as_deref(),
            lineage_sort: options.lineage_created_at_sort,
            from: options.date_from_ms,
            until: options.date_until_ms,
            availability: option_value(options.availability.as_deref(), "all", &["all", "present", "missing", "unreachable", "slow", "unknown"], "cached availability filter")?,
            loose_only: options.loose_videos_only,
            literal_search,
            search_pattern,
            title_sort: sort == "title",
        })
    }

    fn params(&self) -> Value {
        json!({
            "subscription_id": self.subscription_id, "favorites": self.favorites,
            "lineage_track": self.lineage_track, "literal_search": self.literal_search.as_deref(),
            "search_pattern": self.search_pattern.as_deref(),
        })
    }

    /// What the evaluation of this query reads besides item id, creation time and file status.
    fn needs(&self, grouping: bool) -> (Columns, Tables) {
        let sourced = self.source != "all";
        let kind = self.media_kind != "all" || self.loose_only;
        let availability = self.availability != "all";
        (
            Columns {
                rowid: false, source: sourced || grouping, path: kind || availability || grouping,
                title: self.title_sort || grouping, kind,
            },
            Tables {
                lineage: sourced || self.single || self.lineage_track.is_some() || self.lineage_sort
                    || self.title_sort || grouping,
                identities: sourced || self.title_sort,
                titles: self.title_sort,
                observations: availability,
            },
        )
    }

    /// One read-only snapshot: the candidate ids the server can find through indexes (subscription
    /// scope, search hits, favorites, lineage), then bare column pulls of what `evaluate` joins.
    /// Each pull is its own trailing statement (named in the returned list, in order) because
    /// gathering large arrays into one RETURN object costs the server about a quarter second.
    fn pull_statement(&self, columns: Columns, tables: Tables) -> (String, Vec<&'static str>) {
        let mut sql = String::from("BEGIN READ ONLY;\n");
        let mut parts = Vec::new();
        let searching = self.literal_search.is_some();
        if searching {
            sql.push_str(RESOLVE_IDENTITY);
            sql.push_str(RESOLVE_CONTEXT);
            sql.push_str(search::DISPLAY_TITLE);
        }
        let mut base = None;
        if self.subscription_id.is_some() {
            sql.push_str(SUBSCRIPTION_SCOPE);
            base = Some("$scope_ids");
        }
        if searching {
            if self.subscription_id.is_none() && self.search_pattern.is_some() {
                sql.push_str(search::FAST_SEARCH_HITS);
            } else {
                sql.push_str(search::FIELD_MATCHERS);
                sql.push_str(if self.subscription_id.is_some() { search::SCOPED_SEARCH_HITS } else { search::SEARCH_HITS });
            }
            base = Some("$search_hits");
        }
        if self.favorites.is_some() {
            sql.push_str(FAVORITE_IDS);
            base = base.or(Some("$favorite_ids"));
        }
        if base.is_none() && (self.single || self.lineage_track.is_some()) {
            let mut conditions = vec!["item_id != NONE AND item_id != NULL"];
            if self.single { conditions.push("origin_kind = 'single'"); }
            if self.lineage_track.is_some() { conditions.push("work_track = $lineage_track"); }
            sql.push_str(&format!(
                "LET $lineage_ids = SELECT VALUE item_id FROM library_download_lineage WHERE {};\n",
                conditions.join(" AND "),
            ));
            base = Some("$lineage_ids");
        }
        if base.is_none() && matches!(self.file_status, "operator_deleted" | "deleted") {
            // Uses the file_status index; few items are deleted, so the pulls stay small.
            sql.push_str("LET $status_ids = SELECT VALUE vv_id FROM library_item \
                WHERE file_status IN ['operator_deleted', 'delete_pending'];\n");
            base = Some("$status_ids");
        }
        if let Some(ids) = base {
            sql.push_str(&format!("LET $base_ids = {ids};\nRETURN $base_ids;\n"));
            parts.push("base_ids");
        }
        if self.favorites.is_some() {
            sql.push_str("RETURN $favorite_ids;\n");
            parts.push("favorite_ids");
        }
        // A pull of the whole table, or of the candidates only when there are few of them.
        let pull = |table: &str, row: &str, narrowed: String| match base {
            Some(_) => format!(
                "IF array::len($base_ids) > {BASE_FETCH_LIMIT} {{ SELECT VALUE {row} FROM {table} }} \
                 ELSE {{ {narrowed} }};\n"
            ),
            None => format!("SELECT VALUE {row} FROM {table};\n"),
        };
        let rows = columns.projection();
        sql.push_str(&pull("library_item", &rows, format!(
            "SELECT VALUE {rows} FROM $base_ids.map(|$id| type::record('library_item', $id))"
        )));
        parts.push("library_rows");
        if tables.lineage {
            sql.push_str(&pull("library_download_lineage", LINEAGE_ROW, format!(
                "SELECT VALUE {LINEAGE_ROW} FROM $base_ids.map(|$id| type::record('library_download_lineage', $id))"
            )));
            parts.push("lineage");
        }
        if tables.identities {
            sql.push_str(&pull("media_source_identity", IDENTITY_ROW, format!(
                "array::flatten($base_ids.map(|$id| (SELECT VALUE {IDENTITY_ROW} FROM media_source_identity \
                 WHERE library_item_id = $id)))"
            )));
            parts.push("identities");
        }
        if tables.titles {
            // Narrowed: every title row of the candidates' media ids; rows are unique per
            // (service, media id), so which other rows come along does not matter.
            let media_ids = "array::distinct(array::flatten($base_ids.map(|$id| (SELECT VALUE media_id \
                FROM media_source_identity WHERE library_item_id = $id))))";
            for (table, row) in [
                ("media_provider_metadata", "[service, media_id, raw_title]"),
                ("media_title_override", "[service, media_id, title]"),
            ] {
                sql.push_str(&pull(table, row, format!(
                    "array::flatten({media_ids}.map(|$media_id| (SELECT VALUE {row} FROM {table} \
                     WHERE media_id = $media_id)))"
                )));
            }
            parts.extend(["metadata", "overrides"]);
        }
        if tables.observations {
            sql.push_str("SELECT VALUE [path, state, invalidated_at_ms] FROM media_availability_observation;\n");
            parts.push("observations");
        }
        sql.push_str("COMMIT;");
        (sql, parts)
    }

    /// Applies the filters and the ordering of the query to the pulled rows. `grouping` keeps the
    /// lineage service on each row for the collection grouping projection.
    fn evaluate(&self, pulled: Pulled, grouping: bool, mut loose: Option<reconciliation::LooseArchive>) -> Result<Vec<PulledItem>, String> {
        let base = id_set(pulled.base_ids);
        let favorites = id_set(pulled.favorite_ids);
        let lineage_rows = pulled.lineage.unwrap_or_default();
        let lineage: HashMap<&str, &LineageRow> = lineage_rows.iter()
            .filter_map(|row| Some((row.0.as_deref()?, row))).collect();
        let identity_rows = pulled.identities.unwrap_or_default();
        let mut identities: HashMap<&str, Vec<Identity<'_>>> = HashMap::new();
        for (item_id, service, media_id) in &identity_rows {
            if let Some(item_id) = item_id {
                identities.entry(item_id).or_default().push((service.as_deref(), media_id.as_deref()));
            }
        }
        let (remote_titles, override_titles) = (title_index(&pulled.metadata), title_index(&pulled.overrides));
        let mut observed: HashMap<&str, &str> = HashMap::new();
        for (path, state, invalidated_at_ms) in pulled.observations.iter().flatten() {
            if let (Some(path), true) = (path, invalidated_at_ms.is_null()) {
                observed.entry(path).or_insert(state.as_deref().unwrap_or_default());
            }
        }

        let mut matched = Vec::new();
        for row in pulled.library_rows {
            let Some(mut item) = PulledItem::from_row(row)? else { continue; };
            if base.as_ref().is_some_and(|ids| !ids.contains(&item.id))
                || favorites.as_ref().is_some_and(|ids| !ids.contains(&item.id))
            {
                continue;
            }
            let status = item.file_status.as_deref();
            let status_matches = match self.file_status {
                "available" => status == Some("available"),
                "operator_deleted" | "deleted" => matches!(status, Some("operator_deleted" | "delete_pending")),
                _ => true,
            };
            let rank = u8::from(status != Some("available"));
            if !status_matches
                || self.from.is_some_and(|from| item.created_at_ms < from)
                || self.until.is_some_and(|until| item.created_at_ms >= until)
                || (self.media_kind != "all" && media_kind(&item) != self.media_kind)
                || loose.as_mut().is_some_and(|archive| {
                    media_kind(&item) != "video" || !item.media_path.as_deref().is_some_and(|path| archive.contains(path))
                })
            {
                continue;
            }
            let lineage_row = lineage.get(item.id.as_str());
            if (self.single && lineage_row.and_then(|row| row.2.as_deref()) != Some("single"))
                || self.lineage_track.is_some_and(|track| lineage_row.and_then(|row| row.3.as_deref()) != Some(track))
            {
                continue;
            }
            let lineage_service = lineage_row.and_then(|row| row.1.as_deref());
            let identity = preferred_identity(identities.get(item.id.as_str()), lineage_service);
            if self.source != "all" {
                let service = lineage_service.or(identity.and_then(|(service, _)| service)).or_else(|| legacy_source_service(
                    item.source_type.as_deref().unwrap_or_default(), item.source_uri.as_deref().unwrap_or_default(),
                ));
                if (self.source == "local") != service.is_none() || (self.source != "local" && service != Some(self.source)) {
                    continue;
                }
            }
            if self.availability != "all" {
                let state = item.media_path.as_deref().and_then(|path| observed.get(path).copied());
                if (self.availability == "unknown") != state.is_none()
                    || (self.availability != "unknown" && state != Some(self.availability))
                {
                    continue;
                }
            }
            let key = if self.title_sort {
                let named = identity.filter(|(service, _)| service.is_some());
                SortKey::Text(sort_title(
                    item.title.as_deref(), identity,
                    named.and_then(|identity| override_titles.get(&identity).copied().flatten()),
                    named.and_then(|identity| remote_titles.get(&identity).copied().flatten()),
                ).to_lowercase())
            } else if self.lineage_sort {
                SortKey::Number(lineage_row.and_then(|row| row.4).unwrap_or(item.created_at_ms))
            } else {
                SortKey::Number(item.created_at_ms)
            };
            if grouping {
                item.lineage_service = lineage_service.map(str::to_owned);
            }
            matched.push((rank, key, item));
        }
        matched.sort_unstable_by(|left, right| left.0.cmp(&right.0).then_with(|| {
            let order = left.1.cmp(&right.1).then_with(|| left.2.id.cmp(&right.2.id));
            if self.descending { order.reverse() } else { order }
        }));
        Ok(matched.into_iter().map(|(_, _, item)| item).collect())
    }
}

/// Title per (service, media id); both tables hold one row per key.
fn title_index(rows: &Option<Vec<TitleRow>>) -> HashMap<Identity<'_>, Option<&str>> {
    let mut titles = HashMap::new();
    for (service, media_id, title) in rows.iter().flatten() {
        titles.entry((service.as_deref(), media_id.as_deref())).or_insert(title.as_deref());
    }
    titles
}

fn list_order(status: &str, left: &PulledItem, right: &PulledItem) -> std::cmp::Ordering {
    let rank = |item: &PulledItem| u8::from(item.file_status.as_deref() != Some("available"));
    let rowid = |item: &PulledItem| item.rowid.unwrap_or(i64::MAX);
    rank(left).cmp(&rank(right))
        .then_with(|| right.created_at_ms.cmp(&left.created_at_ms))
        .then_with(|| if status == "operator_deleted" { left.file_status.cmp(&right.file_status) } else { std::cmp::Ordering::Equal })
        .then_with(|| rowid(left).cmp(&rowid(right)))
        .then_with(|| left.id.cmp(&right.id))
}

fn decode_first<T: serde::de::DeserializeOwned>(result: Vec<Value>) -> Result<T, String> {
    let first = result.into_iter().next().ok_or("SurrealDB did not return library data")?;
    serde_json::from_value(first).map_err(|error| format!("Invalid SurrealDB library data: {error}"))
}

fn decode_projection<T: serde::de::DeserializeOwned>(result: Vec<Value>, field: &str) -> Result<T, String> {
    let page = result.into_iter().find(|row| row.get(field).is_some())
        .ok_or("SurrealDB did not return the requested library projection")?;
    serde_json::from_value(page).map_err(|error| format!("Invalid SurrealDB library projection: {error}"))
}

impl SurrealTrial {
    pub fn desktop_list_library_items(
        &self, limit: usize, offset: usize, file_status: Option<&str>,
    ) -> Result<Vec<LibraryItem>, String> {
        let status = match file_status.unwrap_or("available").trim() {
            "available" => "available",
            "operator_deleted" | "deleted" => "operator_deleted",
            "all" => "all",
            value => return Err(format!("model/tool install failed: unsupported library file status filter: {value}")),
        };
        if limit == 0 {
            return Ok(Vec::new());
        }
        if limit > MAX_LIST_PAGE || offset > i64::MAX as usize {
            return Err(format!("Library page size must be at most {MAX_LIST_PAGE} and offset must fit in a signed integer"));
        }
        let rows = Columns { rowid: true, ..Columns::default() }.projection();
        let rows: Vec<Vec<Value>> = decode_first(self.query_with_response_limit(
            &format!("SELECT VALUE {rows} FROM library_item;"), json!({}), PULL_RESPONSE_LIMIT,
        )?)?;
        let mut listed = Vec::new();
        for row in rows {
            let Some(item) = PulledItem::from_row(row)? else { continue; };
            let file_status = item.file_status.as_deref();
            if match status {
                "available" => file_status == Some("available"),
                "operator_deleted" => matches!(file_status, Some("operator_deleted" | "delete_pending")),
                _ => true,
            } {
                listed.push(item);
            }
        }
        listed.sort_unstable_by(|left, right| list_order(status, left, right));
        let ids: Vec<String> = listed.into_iter().skip(offset).take(limit).map(|item| item.id).collect();
        self.hydrate_library_items(&ids, false)
    }

    /// Full rows for the given ids, in that order, with the lineage and title context of each.
    fn hydrate_library_items(&self, ids: &[String], include_canonical_service: bool) -> Result<Vec<LibraryItem>, String> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let statement = format!(r#"
            BEGIN READ ONLY;
            {RESOLVE_IDENTITY}
            {RESOLVE_CONTEXT}
            LET $items = SELECT {MEDIA_COLUMNS}, {FILE_COLUMNS}
                FROM $item_ids.map(|$id| type::record('library_item', $id)) WHERE vv_id != NONE;
            RETURN {{ items: $items, contexts: $items.map(|$item| $resolve_context($item.id)) }};
            COMMIT;
        "#);
        let HydratedPage { mut items, contexts } = decode_projection(
            self.query(&statement, json!({"item_ids": ids}))?, "items",
        )?;
        apply_contexts(&mut items, contexts, include_canonical_service)?;
        let mut hydrated: HashMap<String, LibraryItem> = items.into_iter().map(|item| (item.id.clone(), item)).collect();
        Ok(ids.iter().filter_map(|id| hydrated.remove(id)).collect())
    }

    /// The items matching the query, in its order.
    fn evaluate_library_query(&self, scope: &QueryScope<'_>, grouping: bool, paths: Option<&crate::paths::AppPaths>) -> Result<Vec<PulledItem>, String> {
        let loose = if scope.loose_only {
            let paths = paths.ok_or("Loose videos requires the configured archive root")?;
            Some(self.desktop_loose_archive(paths)?)
        } else {
            None
        };
        let (columns, tables) = scope.needs(grouping);
        let (statement, parts) = scope.pull_statement(columns, tables);
        let mut results = self.query_with_response_limit(&statement, scope.params(), PULL_RESPONSE_LIMIT)?;
        // The pulls are the statements just before the final COMMIT.
        let start = results.len().checked_sub(parts.len() + 1)
            .ok_or("SurrealDB did not return the requested library projection")?;
        let pulled: serde_json::Map<String, Value> = parts.iter().map(|part| part.to_string())
            .zip(results.drain(start..start + parts.len())).collect();
        let pulled = serde_json::from_value(Value::Object(pulled))
            .map_err(|error| format!("Invalid SurrealDB library projection: {error}"))?;
        scope.evaluate(pulled, grouping, loose)
    }

    pub fn desktop_query_library_items(
        &self, limit: usize, offset: usize, options: &LibraryQueryOptions,
    ) -> Result<LibraryPage, String> {
        self.desktop_query_library_items_with_paths(limit, offset, options, None)
    }

    pub fn desktop_query_library_items_with_paths(
        &self, limit: usize, offset: usize, options: &LibraryQueryOptions, paths: Option<&crate::paths::AppPaths>,
    ) -> Result<LibraryPage, String> {
        let scope = QueryScope::new(options)?;
        let matched = self.evaluate_library_query(&scope, false, paths)?;
        let filtered_total = matched.len();
        let ids: Vec<String> = matched.into_iter().skip(offset).take(limit.clamp(1, MAX_LIST_PAGE))
            .map(|item| item.id).collect();
        Ok(LibraryPage { filtered_total, items: self.hydrate_library_items(&ids, true)? })
    }

    pub fn desktop_library_selection_snapshot(&self, options: &LibraryQueryOptions) -> Result<LibrarySelectionSnapshot, String> {
        self.desktop_library_selection_snapshot_with_paths(options, None)
    }

    pub fn desktop_library_selection_snapshot_with_paths(
        &self, options: &LibraryQueryOptions, paths: Option<&crate::paths::AppPaths>,
    ) -> Result<LibrarySelectionSnapshot, String> {
        let scope = QueryScope::new(options)?;
        let item_ids: Vec<String> = self.evaluate_library_query(&scope, false, paths)?.into_iter().map(|item| item.id).collect();
        Ok(LibrarySelectionSnapshot { filtered_total: item_ids.len(), item_ids })
    }

    pub fn desktop_library_collection_snapshot(
        &self, options: &LibraryQueryOptions, include_grouping: bool,
    ) -> Result<LibraryCollectionSnapshot, String> {
        self.desktop_library_collection_snapshot_with_paths(options, include_grouping, None)
    }

    pub fn desktop_library_collection_snapshot_with_paths(
        &self, options: &LibraryQueryOptions, include_grouping: bool, paths: Option<&crate::paths::AppPaths>,
    ) -> Result<LibraryCollectionSnapshot, String> {
        let scope = QueryScope::new(options)?;
        let matched = self.evaluate_library_query(&scope, include_grouping, paths)?;
        let item_ids: Vec<String> = matched.iter().map(|item| item.id.clone()).collect();
        let grouping_items = if include_grouping {
            matched.into_iter().map(|item| LibraryGroupingItem {
                id: item.id,
                media_path: item.media_path.unwrap_or_default(),
                source_uri: item.source_uri,
                title: item.title.unwrap_or_default(),
                source_type: item.source_type.unwrap_or_default(),
                canonical_service: item.lineage_service,
            }).collect()
        } else {
            Vec::new()
        };
        Ok(LibraryCollectionSnapshot { filtered_total: item_ids.len(), item_ids, grouping_items })
    }

    pub fn desktop_get_library_item(&self, item_id: &str) -> Result<LibraryItem, String> {
        let item: Option<LibraryItem> = decode_first(self.query(
            &format!("SELECT {MEDIA_COLUMNS}, {FILE_COLUMNS} FROM ONLY type::record('library_item', $item_id);"),
            json!({"item_id": item_id}),
        )?)?;
        item.ok_or_else(|| format!("model/tool install failed: library item not found: {item_id}"))
    }

    pub fn desktop_get_library_items(&self, item_ids: &[String]) -> Result<Vec<LibraryItem>, String> {
        if item_ids.is_empty() {
            return Ok(Vec::new());
        }
        let item_ids = &item_ids[..item_ids.len().min(MAX_BATCH_IDS)];
        let query = format!(
            "LET $records = array::distinct($item_ids).map(|$id| type::record('library_item', $id)); \
             SELECT {MEDIA_COLUMNS} FROM $records WHERE vv_id != NONE;"
        );
        let result = self.query(&query, json!({"item_ids": item_ids}))?;
        let rows = result.into_iter().nth(1).ok_or("SurrealDB did not return the requested library items")?;
        serde_json::from_value(rows).map_err(|error| format!("Invalid SurrealDB library data: {error}"))
    }
}
