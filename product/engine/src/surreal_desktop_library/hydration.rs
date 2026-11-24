//! `library_query_rows`: one page of full rows with lineage, title context, cached availability and
//! the search match reason. The server only reads bare rows, by record key or by one indexed
//! equality lookup per id; the joins and the reason ranking run here, because every closure the
//! server evaluates per row costs about a millisecond on a page (several seconds per page in all).

use std::collections::HashMap;

use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use voxvulgi_library_query::LibrarySearchMatchReason;

use super::{
    apply_contexts, id_text, preferred_identity, search, ItemContext, LineageRow, FILE_COLUMNS, LINEAGE_ROW,
    MEDIA_COLUMNS,
};
use crate::library::{HydratedLibraryItem, LibraryItem};
use crate::provider_metadata::resolve_display_title_values;
use crate::surreal_trial::SurrealTrial;

type IdentityRow = (Value, Option<String>, Option<String>, Option<String>);
type OverrideRow = (Option<String>, Option<String>, Option<String>);
type MetadataRow = (Option<String>, Option<String>, Option<String>, Option<String>, Option<String>, Option<String>, Option<String>);
type MembershipRow = (Option<String>, Option<String>, Option<String>, Option<String>);
type ObservationRow = (Value, Value, Value, Value);
type LinkRow = (Value, Value);
type TagRow = (Value, Option<String>);
type SmartTagRow = (Value, Option<String>, Option<String>);
type SourceKey<'a> = (Option<&'a str>, Option<&'a str>);

/// The page statement, its statement count and its named results by statement position.
fn page_statement(searching: bool) -> (String, usize, Vec<(&'static str, usize)>) {
    let mut statements = vec![
        "BEGIN READ ONLY".to_string(),
        "LET $records = array::distinct($item_ids).map(|$id| type::record('library_item', $id))".into(),
        format!("LET $items = SELECT {MEDIA_COLUMNS}, {FILE_COLUMNS} FROM $records WHERE vv_id != NONE"),
        "LET $ids = $items.id".into(),
        "LET $paths = array::distinct($items.media_path)".into(),
    ];
    let mut named = Vec::new();
    let mut read = |statements: &mut Vec<String>, name: &'static str, sql: String| {
        named.push((name, statements.len()));
        statements.push(sql);
    };
    read(&mut statements, "items", "RETURN $items".into());
    read(&mut statements, "lineage", format!(
        "SELECT VALUE {LINEAGE_ROW} FROM $ids.map(|$id| type::record('library_download_lineage', $id))"
    ));
    statements.push("LET $identities = array::flatten($ids.map(|$id| (SELECT VALUE \
        [library_item_id, service, media_id, canonical_url] FROM media_source_identity WHERE library_item_id = $id)))".into());
    read(&mut statements, "identities", "RETURN $identities".into());
    statements.push("LET $media_ids = array::distinct($identities.map(|$row| $row[2]))".into());
    let by_media_id = |table: &str, row: &str| format!(
        "array::flatten($media_ids.map(|$id| (SELECT VALUE {row} FROM {table} WHERE media_id = $id)))"
    );
    read(&mut statements, "overrides", by_media_id("media_title_override", "[service, media_id, title]"));
    read(&mut statements, "metadata", by_media_id("media_provider_metadata",
        "[service, media_id, raw_title, uploader_id, uploader_name, canonical_url, source_url]"));
    // Observations are keyed by the SHA-256 of the path's key; other rows of an unkeyed path are
    // found by path (no index; read only when a page has such a path).
    statements.push("LET $keyed = SELECT VALUE [path, state, observed_at_ms, invalidated_at_ms] FROM \
        $paths.map(|$path| type::record('media_availability_observation', crypto::sha256(encoding::json::encode([['str', $path]]))))".into());
    read(&mut statements, "keyed_observations", "RETURN $keyed".into());
    statements.push("LET $other_paths = array::complement($paths, $keyed.map(|$row| $row[0]))".into());
    read(&mut statements, "other_observations", "IF array::len($other_paths) != 0 { \
        SELECT VALUE [path, state, observed_at_ms, NONE] FROM media_availability_observation \
        WHERE path IN $other_paths AND (invalidated_at_ms = NONE OR invalidated_at_ms = NULL) } ELSE { [] }".into());
    if searching {
        read(&mut statements, "memberships", by_media_id("media_source_membership",
            "[service, media_id, source_title_snapshot, source_url_snapshot]"));
        for (links, table, column) in [("tag_links", "library_item_tag", "tag_id"),
            ("smart_tag_links", "library_item_smart_tag", "smart_tag_id")] {
            statements.push(format!("LET ${links} = array::flatten($ids.map(|$id| (SELECT VALUE [item_id, {column}] \
                FROM {table} WHERE item_id = $id)))"));
            read(&mut statements, links, format!("RETURN ${links}"));
        }
        read(&mut statements, "tags", "array::flatten(array::distinct($tag_links.map(|$row| $row[1])).map(|$id| \
            (SELECT VALUE [vv_id, name] FROM tag WHERE vv_id = $id)))".into());
        read(&mut statements, "smart_tags", "array::flatten(array::distinct($smart_tag_links.map(|$row| $row[1])).map(|$id| \
            (SELECT VALUE [vv_id, kind, value] FROM smart_tag WHERE vv_id = $id)))".into());
    }
    statements.push("COMMIT".into());
    (statements.join(";\n") + ";", statements.len(), named)
}

struct PageRows {
    results: Vec<Value>,
    named: Vec<(&'static str, usize)>,
}

impl PageRows {
    fn take<T: DeserializeOwned>(&mut self, name: &str) -> Result<T, String> {
        let index = self.named.iter().find(|(part, _)| *part == name).map(|(_, index)| *index)
            .ok_or("SurrealDB library page statement is missing a projection")?;
        let value = self.results.get_mut(index).map(Value::take)
            .ok_or("SurrealDB did not return the requested library projection")?;
        serde_json::from_value(value).map_err(|error| format!("Invalid SurrealDB library projection ({name}): {error}"))
    }
}

fn text_key(value: &Value) -> Option<String> {
    id_text(value)
}

/// Rows per (service, media id), in pulled order.
fn by_source<'a, T>(rows: &'a [T], key: impl Fn(&'a T) -> SourceKey<'a>) -> HashMap<SourceKey<'a>, Vec<&'a T>> {
    let mut grouped: HashMap<SourceKey<'a>, Vec<&'a T>> = HashMap::new();
    for row in rows {
        grouped.entry(key(row)).or_default().push(row);
    }
    grouped
}

/// What the search reasons of a page read besides the items and their identities.
struct ReasonRows {
    memberships: Vec<MembershipRow>,
    tag_links: Vec<LinkRow>,
    smart_tag_links: Vec<LinkRow>,
    tags: Vec<TagRow>,
    smart_tags: Vec<SmartTagRow>,
}

/// Mirrors the SQLite build's `query_match_reasons`: per source the first matching field in reason
/// order, then the smallest reason of the item.
struct Reasons<'a> {
    needle: &'a str,
    overrides: HashMap<SourceKey<'a>, Vec<&'a OverrideRow>>,
    metadata: HashMap<SourceKey<'a>, Vec<&'a MetadataRow>>,
    memberships: HashMap<SourceKey<'a>, Vec<&'a MembershipRow>>,
    tag_links: HashMap<String, Vec<String>>,
    smart_tag_links: HashMap<String, Vec<String>>,
    tags: HashMap<String, &'a TagRow>,
    smart_tags: HashMap<String, &'a SmartTagRow>,
}

impl<'a> Reasons<'a> {
    fn new(needle: &'a str, overrides: &'a [OverrideRow], metadata: &'a [MetadataRow], rows: &'a ReasonRows) -> Self {
        let links = |rows: &[LinkRow]| {
            let mut links: HashMap<String, Vec<String>> = HashMap::new();
            for (item_id, tag_id) in rows {
                if let (Some(item_id), Some(tag_id)) = (text_key(item_id), text_key(tag_id)) {
                    links.entry(item_id).or_default().push(tag_id);
                }
            }
            links
        };
        Self {
            needle,
            overrides: by_source(overrides, |row| (row.0.as_deref(), row.1.as_deref())),
            metadata: by_source(metadata, |row| (row.0.as_deref(), row.1.as_deref())),
            memberships: by_source(&rows.memberships, |row| (row.0.as_deref(), row.1.as_deref())),
            tag_links: links(&rows.tag_links),
            smart_tag_links: links(&rows.smart_tag_links),
            tags: rows.tags.iter().filter_map(|row| Some((text_key(&row.0)?, row))).collect(),
            smart_tags: rows.smart_tags.iter().filter_map(|row| Some((text_key(&row.0)?, row))).collect(),
        }
    }

    fn has(&self, value: Option<&str>) -> bool {
        search::contains(value, self.needle)
    }

    fn reason(&self, item: &LibraryItem, identities: &[&IdentityRow], display_title: Option<&str>) -> Option<i64> {
        let mut ranks = Vec::new();
        ranks.push(if self.has(Some(&item.title)) || (item.title.trim().is_empty() && self.has(display_title)) {
            Some(1)
        } else if self.has(Some(&item.source_uri)) {
            Some(8)
        } else if self.has(Some(&item.media_path)) {
            Some(9)
        } else if self.has(item.video_codec.as_deref()) || self.has(item.audio_codec.as_deref()) {
            Some(10)
        } else {
            None
        });
        for (_, service, media_id, canonical_url) in identities {
            let key = (service.as_deref(), media_id.as_deref());
            ranks.push(if self.has(media_id.as_deref()) { Some(7) } else if self.has(canonical_url.as_deref()) { Some(8) } else { None });
            for row in self.overrides.get(&key).into_iter().flatten() {
                ranks.push(self.has(row.2.as_deref()).then_some(2));
            }
            for row in self.metadata.get(&key).into_iter().flatten() {
                ranks.push(if self.has(row.2.as_deref()) {
                    Some(3)
                } else if self.has(row.3.as_deref()) || self.has(row.4.as_deref()) {
                    Some(4)
                } else if self.has(row.5.as_deref()) || self.has(row.6.as_deref()) {
                    Some(8)
                } else {
                    None
                });
            }
            for row in self.memberships.get(&key).into_iter().flatten() {
                ranks.push(if self.has(row.2.as_deref()) { Some(5) } else if self.has(row.3.as_deref()) { Some(8) } else { None });
            }
        }
        for tag_id in self.tag_links.get(&item.id).into_iter().flatten() {
            ranks.push(self.tags.get(tag_id).and_then(|row| self.has(row.1.as_deref()).then_some(6)));
        }
        for tag_id in self.smart_tag_links.get(&item.id).into_iter().flatten() {
            ranks.push(self.smart_tags.get(tag_id)
                .and_then(|row| (self.has(row.1.as_deref()) || self.has(row.2.as_deref())).then_some(6)));
        }
        ranks.into_iter().flatten().min()
    }
}

impl SurrealTrial {
    pub fn desktop_library_query_rows(
        &self, ids: &[String], search_query: Option<&str>,
    ) -> Result<Vec<HydratedLibraryItem>, String> {
        if ids.len() > 1_000 {
            return Err("at most 1000 library IDs may be hydrated".into());
        }
        if ids.is_empty() { return Ok(Vec::new()); }
        let literal_search = search::literal_search(search_query);
        let (sql, count, named) = page_statement(literal_search.is_some());
        let results = self.query(&sql, json!({"item_ids": ids}))?;
        if results.len() != count {
            return Err("SurrealDB did not return the requested library projection".into());
        }
        let mut rows = PageRows { results, named };
        let mut items: Vec<LibraryItem> = rows.take("items")?;
        let lineage_rows: Vec<LineageRow> = rows.take("lineage")?;
        let identity_rows: Vec<IdentityRow> = rows.take("identities")?;
        let overrides: Vec<OverrideRow> = rows.take("overrides")?;
        let metadata: Vec<MetadataRow> = rows.take("metadata")?;
        let keyed: Vec<ObservationRow> = rows.take("keyed_observations")?;
        let others: Vec<ObservationRow> = rows.take("other_observations")?;
        let reason_rows = match literal_search {
            Some(_) => Some(ReasonRows {
                memberships: rows.take("memberships")?,
                tag_links: rows.take("tag_links")?,
                smart_tag_links: rows.take("smart_tag_links")?,
                tags: rows.take("tags")?,
                smart_tags: rows.take("smart_tags")?,
            }),
            None => None,
        };

        let lineage: HashMap<&str, &LineageRow> = lineage_rows.iter()
            .filter_map(|row| Some((row.0.as_deref()?, row))).collect();
        let mut identities: HashMap<String, Vec<&IdentityRow>> = HashMap::new();
        for row in &identity_rows {
            if let Some(item_id) = text_key(&row.0) {
                identities.entry(item_id).or_default().push(row);
            }
        }
        let override_titles = by_source(&overrides, |row| (row.0.as_deref(), row.1.as_deref()));
        let remote_titles = by_source(&metadata, |row| (row.0.as_deref(), row.1.as_deref()));
        // The first current observation of a path: keyed rows, then rows found by path.
        let mut observed: HashMap<String, (String, i64)> = HashMap::new();
        for (path, state, observed_at_ms, invalidated_at_ms) in keyed.iter().chain(&others) {
            let Some(path) = path.as_str() else { continue; };
            if !invalidated_at_ms.is_null() || observed.contains_key(path) { continue; }
            let state = state.as_str().ok_or("Invalid SurrealDB library availability: state")?;
            let observed_at_ms = observed_at_ms.as_i64().ok_or("Invalid SurrealDB library availability: observation time")?;
            observed.insert(path.to_owned(), (state.to_owned(), observed_at_ms));
        }
        let reasons = match (&literal_search, &reason_rows) {
            (Some(literal), Some(reason_rows)) => Some(Reasons::new(&literal[1..], &overrides, &metadata, reason_rows)),
            _ => None,
        };

        let mut contexts = Vec::with_capacity(items.len());
        let mut matched = Vec::with_capacity(items.len());
        for item in &items {
            let lineage_row = lineage.get(item.id.as_str());
            let lineage_service = lineage_row.and_then(|row| row.1.as_deref());
            let item_identities = identities.get(&item.id).map(Vec::as_slice).unwrap_or_default();
            let pairs: Vec<SourceKey<'_>> = item_identities.iter().map(|row| (row.1.as_deref(), row.2.as_deref())).collect();
            let identity = preferred_identity(Some(&pairs), lineage_service);
            let override_title = identity.and_then(|key| override_titles.get(&key)).and_then(|rows| rows.first())
                .and_then(|row| row.2.clone());
            let remote_title = identity.and_then(|key| remote_titles.get(&key)).and_then(|rows| rows.first())
                .and_then(|row| row.2.clone());
            matched.push(reasons.as_ref().and_then(|reasons| {
                let display_title = match identity {
                    Some((Some(service), Some(media_id))) => Some(resolve_display_title_values(
                        service, media_id, override_title.clone(), remote_title.clone(), Some(item.title.clone()),
                    ).value),
                    _ => None,
                };
                reasons.reason(item, item_identities, display_title.as_deref())
            }));
            contexts.push(ItemContext {
                item_id: item.id.clone(),
                lineage_service: lineage_service.map(str::to_owned),
                lineage_origin_kind: lineage_row.and_then(|row| row.2.clone()),
                lineage_work_track: lineage_row.and_then(|row| row.3.clone()),
                service: identity.and_then(|(service, _)| service).map(str::to_owned),
                media_id: identity.and_then(|(_, media_id)| media_id).map(str::to_owned),
                override_title,
                remote_title,
            });
        }
        apply_contexts(&mut items, contexts, true)?;
        let mut hydrated = HashMap::with_capacity(items.len());
        for (item, reason) in items.into_iter().zip(matched) {
            let reason = reason.map(|priority| LibrarySearchMatchReason::from_priority(priority)
                .ok_or("SurrealDB returned an unknown library search reason")).transpose()?;
            hydrated.insert(item.id.clone(), (item, reason));
        }
        ids.iter().map(|id| {
            let (item, reason) = hydrated.get(id).ok_or("Library changed while loading; reload the collection")?;
            let observation = observed.get(&item.media_path).cloned();
            Ok(HydratedLibraryItem::from_context(item.clone(), *reason, observation))
        }).collect()
    }
}
