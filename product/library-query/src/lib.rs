//! Read-only queries over VoxVulgi's canonical library schema. The engine owns
//! connection admission, transactions, title policy, hydration and mutations.

use rusqlite::{functions::FunctionFlags, Connection};
use serde::{Deserialize, Serialize};

mod search_reason;
pub use search_reason::{query_match_reasons, LibrarySearchMatchReason};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LibraryQueryOptions {
    pub file_status: Option<String>,
    pub query: Option<String>,
    pub media_type: Option<String>,
    pub source: Option<String>,
    pub single_video_only: bool,
    pub sort_by: Option<String>,
    pub direction: Option<String>,
    /// None means unrestricted; Some(empty) means an empty favorite set.
    pub favorite_item_ids: Option<Vec<String>>,
    pub source_subscription_id: Option<String>,
    pub lineage_work_track: Option<String>,
    pub lineage_created_at_sort: bool,
    pub date_from_ms: Option<i64>,
    pub date_until_ms: Option<i64>,
    pub availability: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibrarySelectionSnapshot {
    pub item_ids: Vec<String>,
    pub filtered_total: usize,
}

#[derive(Debug)]
pub struct LibraryQueryHit {
    pub id: String,
    pub canonical_service: Option<String>,
}

pub struct LibraryQueryPage {
    pub hits: Vec<LibraryQueryHit>,
    pub filtered_total: usize,
}

pub type DisplayTitleResolver =
    fn(&str, &str, Option<String>, Option<String>, Option<String>) -> String;

/// Register deterministic connection-local adapters. No schema, I/O or stored
/// values are changed; the resolver is the engine's existing display-title policy.
pub fn configure_connection(
    conn: &Connection,
    resolve_title: DisplayTitleResolver,
) -> rusqlite::Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    conn.create_scalar_function("vv_library_contains", 2, flags, |ctx| {
        let text = borrowed_text(ctx.get_raw(0))?;
        let needle = borrowed_text(ctx.get_raw(1))?;
        Ok(text.to_lowercase().contains(needle))
    })?;
    conn.create_scalar_function("vv_library_fold", 1, flags, |ctx| {
        Ok(borrowed_text(ctx.get_raw(0))?.to_lowercase())
    })?;
    conn.create_scalar_function("vv_library_blank", 1, flags, |ctx| {
        Ok(borrowed_text(ctx.get_raw(0))?.trim().is_empty())
    })?;
    conn.create_scalar_function("vv_library_display_title", 5, flags, move |ctx| {
        Ok(resolve_title(
            &ctx.get::<String>(0)?,
            &ctx.get::<String>(1)?,
            ctx.get(2)?,
            ctx.get(3)?,
            ctx.get(4)?,
        ))
    })
}

fn borrowed_text(value: rusqlite::types::ValueRef<'_>) -> rusqlite::Result<&str> {
    match value {
        rusqlite::types::ValueRef::Null => Ok(""),
        value => value
            .as_str()
            .map_err(|error| rusqlite::Error::UserFunctionError(Box::new(error))),
    }
}

struct Predicate {
    status: String,
    query: String,
    media_type: String,
    source: String,
    single: bool,
    favorites_json: Option<String>,
    subscription_id: Option<String>,
    lineage_work_track: Option<String>,
    date_from_ms: Option<i64>,
    date_until_ms: Option<i64>,
    availability: String,
    order: String,
    title_sort: bool,
    lineage_sort: bool,
}

fn choice(
    value: Option<&str>,
    fallback: &str,
    allowed: &[&str],
    label: &str,
) -> rusqlite::Result<String> {
    let value = value.unwrap_or(fallback).trim();
    if allowed.contains(&value) {
        Ok(value.to_string())
    } else {
        Err(rusqlite::Error::InvalidParameterName(format!(
            "unsupported library {label}: {value}"
        )))
    }
}

impl Predicate {
    fn new(options: &LibraryQueryOptions) -> rusqlite::Result<Self> {
        if matches!(
            (options.date_from_ms, options.date_until_ms),
            (Some(from), Some(until)) if from > until
        ) {
            return Err(rusqlite::Error::InvalidParameterName(
                "library date lower bound is after the upper bound".into(),
            ));
        }
        let status = choice(
            options.file_status.as_deref(),
            "available",
            &["available", "operator_deleted", "deleted", "all"],
            "file status filter",
        )?;
        let media_type = choice(
            options.media_type.as_deref(),
            "all",
            &["all", "video", "image", "audio", "favorites", "other"],
            "media type filter",
        )?;
        let favorite_ids = if media_type == "favorites" {
            Some(options.favorite_item_ids.clone().unwrap_or_default())
        } else {
            options.favorite_item_ids.clone()
        };
        let sort = choice(
            options.sort_by.as_deref(),
            "date",
            &["date", "title"],
            "sort",
        )?;
        let direction = choice(
            options.direction.as_deref(),
            "desc",
            &["asc", "desc"],
            "sort direction",
        )?;
        let order = format!("CASE WHEN ?1='all' AND file_status='available' THEN 0 WHEN ?1='all' THEN 1 ELSE 0 END ASC, {} {}, id {}",
            if sort == "title" { "vv_library_fold(display_title)" }
            else if options.lineage_created_at_sort { "COALESCE(lineage_item_created_at_ms,created_at_ms)" }
            else { "created_at_ms" }, direction, direction);
        Ok(Self {
            status: if status == "deleted" {
                "operator_deleted".into()
            } else {
                status
            },
            query: options
                .query
                .as_deref()
                .unwrap_or_default()
                .trim()
                .to_lowercase(),
            media_type: if media_type == "favorites" {
                "all".into()
            } else {
                media_type
            },
            source: choice(
                options.source.as_deref(),
                "all",
                &["all", "youtube", "instagram", "tiktok", "local"],
                "source filter",
            )?,
            single: options.single_video_only,
            favorites_json: favorite_ids
                .map(|ids| serde_json::to_string(&ids).expect("strings serialize")),
            subscription_id: options
                .source_subscription_id
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string),
            order,
            lineage_work_track: options.lineage_work_track.clone(),
            date_from_ms: options.date_from_ms,
            date_until_ms: options.date_until_ms,
            availability: choice(
                options.availability.as_deref(),
                "all",
                &["all", "present", "missing", "unreachable", "slow", "unknown"],
                "cached availability filter",
            )?,
            title_sort: sort == "title",
            lineage_sort: options.lineage_created_at_sort,
        })
    }

    fn values(&self) -> Vec<rusqlite::types::Value> {
        use rusqlite::types::Value;
        vec![
            self.status.clone().into(),
            self.query.clone().into(),
            self.media_type.clone().into(),
            self.source.clone().into(),
            Value::Integer(i64::from(self.single)),
            self.favorites_json
                .clone()
                .map(Value::Text)
                .unwrap_or(Value::Null),
            self.subscription_id
                .clone()
                .map(Value::Text)
                .unwrap_or(Value::Null),
            self.lineage_work_track
                .clone()
                .map(Value::Text)
                .unwrap_or(Value::Null),
            self.date_from_ms.map(Value::Integer).unwrap_or(Value::Null),
            self.date_until_ms.map(Value::Integer).unwrap_or(Value::Null),
            self.availability.clone().into(),
        ]
    }
}

const CANONICAL: &str = include_str!("canonical.sql");
const PREFERRED: &str = include_str!("preferred.sql");
/// The same text-match CTE used by library queries, exposed for query-plan diagnostics.
pub fn canonical_text_search_sql() -> &'static str {
    static SQL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SQL.get_or_init(|| search_reason::canonical_search_sql(include_str!("query.sql")))
}

fn matching_sql(predicate: &Predicate, canonical: bool) -> String {
    let mut conditions = Vec::new();
    let column = |name: &str| {
        if canonical {
            name.to_string()
        } else {
            format!("li.{name}")
        }
    };
    match predicate.status.as_str() {
        "available" => conditions.push(format!("{}='available'", column("file_status"))),
        "operator_deleted" => conditions.push(format!(
            "{} IN ('operator_deleted','delete_pending')",
            column("file_status")
        )),
        _ => {}
    }
    if predicate.media_type != "all" {
        conditions.push(if canonical {
            "media_kind=?3".into()
        } else {
            format!("({})=?3", include_str!("media_kind.sql"))
        });
    }
    if predicate.source != "all" {
        conditions.push(if predicate.source == "local" {
            "canonical_service IS NULL".into()
        } else {
            "canonical_service=?4".into()
        });
    }
    if predicate.single {
        conditions.push(if canonical {
            "lineage_origin_kind='single'".into()
        } else {
            "lineage.origin_kind='single'".into()
        });
    }
    if predicate.favorites_json.is_some() {
        conditions.push(format!(
            "{} IN (SELECT value FROM json_each(?6))",
            column("id")
        ));
    }
    if predicate.subscription_id.is_some() {
        conditions.push(format!("{} IN (SELECT identity.library_item_id FROM media_source_membership membership JOIN media_source_identity identity ON identity.service=membership.service AND identity.media_id=membership.media_id WHERE membership.source_subscription_id=?7)",column("id")));
    }
    if predicate.lineage_work_track.is_some() {
        conditions.push(if canonical {
            "lineage_work_track=?8".into()
        } else {
            "lineage.work_track=?8".into()
        });
    }
    if predicate.date_from_ms.is_some() {
        conditions.push(format!("{}>=?9", column("created_at_ms")));
    }
    if predicate.date_until_ms.is_some() {
        conditions.push(format!("{}<?10", column("created_at_ms")));
    }
    if predicate.availability != "all" {
        let observed = format!(
            "SELECT 1 FROM media_availability_observation observation WHERE observation.path={} AND observation.invalidated_at_ms IS NULL",
            column("media_path")
        );
        conditions.push(if predicate.availability == "unknown" {
            format!("NOT EXISTS ({observed})")
        } else {
            format!("EXISTS ({observed} AND observation.state=?11)")
        });
    }
    if conditions.is_empty() {
        "1".into()
    } else {
        conditions.join(" AND ")
    }
}

fn canonical_sql(input: &str, ranked: bool, title: bool) -> String {
    let mut sql = CANONICAL.replace("FROM library_item li", input);
    if !title {
        let start = sql
            .find("CASE WHEN display_identity.service IS NULL")
            .unwrap();
        let end = sql[start..].find("COALESCE(lineage.service").unwrap() + start;
        sql.replace_range(start..end, "li.title AS display_title,\n    ");
        let start = sql
            .find("LEFT JOIN media_title_override title_override")
            .unwrap();
        let end = sql.rfind(')').unwrap();
        sql.replace_range(start..end, "");
    }
    if ranked {
        let start = sql
            .find("LEFT JOIN media_source_identity display_identity ON")
            .expect("canonical identity join");
        let end = sql[start..]
            .find("LEFT JOIN media_title_override")
            .map(|end| end + start)
            .unwrap_or_else(|| sql.rfind(')').unwrap());
        sql.replace_range(start..end,"LEFT JOIN preferred_ranked selected_identity ON selected_identity.library_item_id=li.id AND selected_identity.rn=1\n  LEFT JOIN media_source_identity display_identity ON display_identity.rowid=selected_identity.rowid\n  ");
    }
    sql
}

fn query_sql(predicate: &Predicate, page: bool) -> String {
    // Declaring every bound option keeps one parameter contract while inactive
    // predicates and their joins disappear from the executable plan.
    let mut pieces = vec!["args AS (SELECT ?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)".to_string()];
    let text = !predicate.query.is_empty();
    let canonical = predicate.title_sort || predicate.source != "all";
    if canonical {
        pieces.push(PREFERRED.into());
    }
    if text {
        pieces.push(canonical_text_search_sql().into());
    }
    let input = if text {
        "FROM text_matches hits CROSS JOIN library_item li ON li.id=hits.id"
    } else {
        "FROM library_item li"
    };
    if canonical {
        pieces.push(canonical_sql(input, true, predicate.title_sort));
        pieces.push(format!("matching AS MATERIALIZED (SELECT id,canonical_service,file_status,created_at_ms,lineage_item_created_at_ms,display_title FROM canonical WHERE {})",matching_sql(predicate,true)));
    } else {
        let lineage =
            predicate.single || predicate.lineage_work_track.is_some() || predicate.lineage_sort;
        pieces.push(format!("matching AS MATERIALIZED (SELECT li.id,li.file_status,li.created_at_ms,{} AS lineage_item_created_at_ms {} {} WHERE {})",
            if lineage {"lineage.item_created_at_ms"} else {"NULL"},input,
            if lineage {"LEFT JOIN library_download_lineage lineage ON lineage.item_id=li.id"} else {""},matching_sql(predicate,false)));
    }
    if !page {
        return format!(
            "WITH {} SELECT id FROM matching ORDER BY {}",
            pieces.join(",\n"),
            predicate.order
        );
    }
    pieces.push("total AS (SELECT COUNT(*) AS total FROM matching)".into());
    if canonical {
        pieces.push(format!(
            "page AS MATERIALIZED (SELECT * FROM matching ORDER BY {} LIMIT ?12 OFFSET ?13)",
            predicate.order
        ));
        format!("WITH {} SELECT total.total,page.id,page.canonical_service FROM total LEFT JOIN page ON 1 ORDER BY {}",pieces.join(",\n"),predicate.order)
    } else {
        pieces.push(format!(
            "page_ids AS MATERIALIZED (SELECT id FROM matching ORDER BY {} LIMIT ?12 OFFSET ?13)",
            predicate.order
        ));
        pieces.push(canonical_sql(
            "FROM page_ids page CROSS JOIN library_item li ON li.id=page.id",
            false,
            false,
        ));
        format!("WITH {} SELECT total.total,canonical.id,canonical.canonical_service FROM total LEFT JOIN canonical ON 1 ORDER BY {}",pieces.join(",\n"),predicate.order)
    }
}

#[cfg(test)]
mod tests;

/// The caller holds one read transaction so counts, IDs and later hydration share
/// a snapshot. LIMIT bounds returned rows, never the searchable corpus.
pub fn query_page(
    conn: &Connection,
    limit: usize,
    offset: usize,
    options: &LibraryQueryOptions,
) -> rusqlite::Result<LibraryQueryPage> {
    let predicate = Predicate::new(options)?;
    let sql = query_sql(&predicate, true);
    let mut statement = conn.prepare(&sql)?;
    let mut values = predicate.values();
    values.push((limit.clamp(1, 1_000) as i64).into());
    values.push((offset.min(i64::MAX as usize) as i64).into());
    let hits = statement
        .query_map(rusqlite::params_from_iter(values), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let filtered_total = hits.first().map(|row| row.0 as usize).unwrap_or(0);
    Ok(LibraryQueryPage {
        hits: hits
            .into_iter()
            .filter_map(|(_, id, canonical_service)| {
                id.map(|id| LibraryQueryHit {
                    id,
                    canonical_service,
                })
            })
            .collect(),
        filtered_total,
    })
}

/// Capture explicit IDs from one database snapshot, without hydrating the entire
/// library or applying a page-sized cap. Mutations still require confirmation and
/// revalidation of these exact IDs at their own execution boundary.
pub fn query_ids_snapshot(
    conn: &Connection,
    options: &LibraryQueryOptions,
) -> rusqlite::Result<LibrarySelectionSnapshot> {
    let predicate = Predicate::new(options)?;
    let sql = query_sql(&predicate, false);
    let mut statement = conn.prepare(&sql)?;
    let item_ids = statement
        .query_map(rusqlite::params_from_iter(predicate.values()), |row| {
            row.get(0)
        })?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    Ok(LibrarySelectionSnapshot {
        filtered_total: item_ids.len(),
        item_ids,
    })
}
