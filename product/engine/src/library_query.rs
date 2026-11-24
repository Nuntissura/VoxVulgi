use super::{library_item_from_lifecycle_lineage_row, LibraryPage};
use crate::{db, paths::AppPaths, provider_metadata, Result};
use std::collections::HashMap;
pub use voxvulgi_library_query::{LibraryQueryOptions, LibrarySelectionSnapshot};

pub(crate) fn register_search_functions(conn: &rusqlite::Connection) -> rusqlite::Result<()> {
    voxvulgi_library_query::configure_connection(
        conn,
        |service, media_id, override_title, remote_title, imported| {
            provider_metadata::resolve_display_title_values(
                service,
                media_id,
                override_title,
                remote_title,
                imported,
            )
            .value
        },
    )
}

pub fn query_items_page_with_options(
    paths: &AppPaths,
    limit: usize,
    offset: usize,
    options: &LibraryQueryOptions,
) -> Result<LibraryPage> {
    let conn = db::open_readonly(paths)?;
    register_search_functions(&conn)?;
    let tx = conn.unchecked_transaction()?;
    let result = query_items_page_in_read_snapshot(&tx, limit, offset, options)?;
    tx.commit()?;
    Ok(result)
}

pub(crate) fn query_items_page_in_read_snapshot(
    conn: &rusqlite::Connection,
    limit: usize,
    offset: usize,
    options: &LibraryQueryOptions,
) -> Result<LibraryPage> {
    let page = voxvulgi_library_query::query_page(conn, limit, offset, options)?;
    let ids = page
        .hits
        .iter()
        .map(|hit| hit.id.as_str())
        .collect::<Vec<_>>();
    let mut statement = conn.prepare(
        "SELECT li.id,li.created_at_ms,li.source_type,li.source_uri,li.title,li.media_path,\
          li.duration_ms,li.width,li.height,li.container,li.video_codec,li.audio_codec,li.thumbnail_path,\
          lineage.service,lineage.origin_kind,lineage.work_track,li.file_status,\
          li.file_status_changed_at_ms,li.file_status_change_source,li.file_delete_method,\
          li.file_redownload_authorized_job_id \
         FROM library_item li LEFT JOIN library_download_lineage lineage ON lineage.item_id=li.id \
         WHERE li.id IN (SELECT value FROM json_each(?1))",
    )?;
    let mut by_id = statement
        .query_map(
            [serde_json::to_string(&ids)?],
            library_item_from_lifecycle_lineage_row,
        )?
        .map(|result| result.map(|item| (item.id.clone(), item)))
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    drop(statement);
    let mut items = Vec::with_capacity(page.hits.len());
    for hit in page.hits {
        if let Some(mut item) = by_id.remove(&hit.id) {
            item.canonical_service = hit.canonical_service;
            items.push(item);
        }
    }
    super::hydrate_library_display_titles_conn(conn, &mut items)?;
    Ok(LibraryPage {
        filtered_total: page.filtered_total,
        items,
    })
}

pub fn query_item_ids_snapshot(
    paths: &AppPaths,
    options: &LibraryQueryOptions,
) -> Result<LibrarySelectionSnapshot> {
    let conn = db::open_readonly(paths)?;
    register_search_functions(&conn)?;
    let tx = conn.unchecked_transaction()?;
    let snapshot = voxvulgi_library_query::query_ids_snapshot(&tx, options)?;
    tx.commit()?;
    Ok(snapshot)
}

pub fn query_items_by_ids(paths: &AppPaths, ids: &[String]) -> Result<Vec<super::LibraryItem>> {
    validate_hydration_ids(ids)?;
    if ids.is_empty() { return Ok(Vec::new()); }
    let conn = db::open_readonly(paths)?;
    register_search_functions(&conn)?;
    let tx = conn.unchecked_transaction()?;
    let items = hydrate_items_by_ids(&tx, ids)?;
    tx.commit()?;
    Ok(items)
}

fn validate_hydration_ids(ids: &[String]) -> Result<()> {
    if ids.len() > 1000 {
        return Err(rusqlite::Error::InvalidParameterName("at most 1000 library IDs may be hydrated".into()).into());
    }
    Ok(())
}

fn hydrate_items_by_ids(conn: &rusqlite::Connection, ids: &[String]) -> Result<Vec<super::LibraryItem>> {
    let page = query_items_page_in_read_snapshot(conn, ids.len(), 0, &LibraryQueryOptions {
        file_status: Some("all".into()),
        favorite_item_ids: Some(ids.to_vec()),
        ..Default::default()
    })?;
    let by_id = page.items.into_iter().map(|item| (item.id.clone(), item)).collect::<HashMap<_, _>>();
    Ok(ids.iter().map(|id| by_id.get(id).cloned().ok_or_else(|| {
        rusqlite::Error::InvalidParameterName("Library changed while loading; reload the collection".into())
    })).collect::<rusqlite::Result<Vec<_>>>()?)
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct CachedAvailabilityObservation {
    state: String,
    observed_at_ms: i64,
}

#[derive(serde::Serialize)]
pub struct HydratedLibraryItem {
    #[serde(flatten)]
    item: super::LibraryItem,
    #[serde(skip_serializing_if = "Option::is_none")]
    search_match_reason: Option<voxvulgi_library_query::LibrarySearchMatchReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    availability_observation: Option<CachedAvailabilityObservation>,
}

impl HydratedLibraryItem {
    pub(crate) fn from_context(
        item: super::LibraryItem,
        search_match_reason: Option<voxvulgi_library_query::LibrarySearchMatchReason>,
        availability: Option<(String, i64)>,
    ) -> Self {
        Self {
            item,
            search_match_reason,
            availability_observation: availability.map(|(state, observed_at_ms)| {
                CachedAvailabilityObservation { state, observed_at_ms }
            }),
        }
    }
}

pub fn query_items_by_ids_with_search(
    paths: &AppPaths,
    ids: &[String],
    search_query: Option<&str>,
) -> Result<Vec<HydratedLibraryItem>> {
    validate_hydration_ids(ids)?;
    if ids.is_empty() { return Ok(Vec::new()); }
    let conn = db::open_readonly(paths)?;
    register_search_functions(&conn)?;
    let tx = conn.unchecked_transaction()?;
    let items = hydrate_items_by_ids(&tx, ids)?;
    let reasons = voxvulgi_library_query::query_match_reasons(&tx, ids, search_query.unwrap_or_default())?;
    let mut statement = tx.prepare_cached(
        "SELECT observation.path, observation.state, observation.observed_at_ms
         FROM json_each(?1) ids
         CROSS JOIN library_item li ON li.id=ids.value
         CROSS JOIN media_availability_observation observation ON observation.path=li.media_path
         WHERE observation.invalidated_at_ms IS NULL",
    )?;
    let observations = statement.query_map([serde_json::to_string(ids)?], |row| Ok((
        row.get::<_, String>(0)?,
        CachedAvailabilityObservation { state: row.get(1)?, observed_at_ms: row.get(2)? },
    )))?.collect::<rusqlite::Result<HashMap<_, _>>>()?;
    drop(statement);
    tx.commit()?;
    Ok(items.into_iter().map(|item| {
        let search_match_reason = reasons.get(&item.id).copied();
        let availability_observation = observations.get(&item.media_path).cloned();
        HydratedLibraryItem { item, search_match_reason, availability_observation }
    }).collect())
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct LibraryGroupingItem {
    pub id: String,
    pub media_path: String,
    pub source_uri: Option<String>,
    pub title: String,
    pub source_type: String,
    pub canonical_service: Option<String>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct LibraryCollectionSnapshot {
    pub item_ids: Vec<String>,
    pub filtered_total: usize,
    pub grouping_items: Vec<LibraryGroupingItem>,
}

pub fn query_collection_snapshot(paths: &AppPaths, options: &LibraryQueryOptions, include_grouping: bool) -> Result<LibraryCollectionSnapshot> {
    let conn = db::open_readonly(paths)?;
    register_search_functions(&conn)?;
    let tx = conn.unchecked_transaction()?;
    let snapshot = voxvulgi_library_query::query_ids_snapshot(&tx, options)?;
    let grouping_items = if include_grouping {
        let mut statement = tx.prepare("SELECT li.id,li.media_path,li.source_uri,li.title,li.source_type,lineage.service FROM library_item li LEFT JOIN library_download_lineage lineage ON lineage.item_id=li.id WHERE li.id IN (SELECT value FROM json_each(?1))")?;
        let items = statement.query_map([serde_json::to_string(&snapshot.item_ids)?], |row| Ok(LibraryGroupingItem {
            id: row.get(0)?, media_path: row.get(1)?, source_uri: row.get(2)?, title: row.get(3)?, source_type: row.get(4)?, canonical_service: row.get(5)?,
        }))?.collect::<rusqlite::Result<Vec<_>>>()?;
        items
    } else { Vec::new() };
    tx.commit()?;
    Ok(LibraryCollectionSnapshot { item_ids: snapshot.item_ids, filtered_total: snapshot.filtered_total, grouping_items })
}
