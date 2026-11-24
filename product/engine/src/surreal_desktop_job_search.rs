use std::collections::HashSet;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::jobs::{job_title_identities, JobRow};
use crate::library::canonical_media_source;
use crate::provider_metadata::resolve_display_title_values;
use crate::surreal_trial::SurrealTrial;

use super::{decode_rows, exact_id_binding};

/// A search reads the context of its first candidates job by job (about 1 ms each); past this
/// many it reads the shared `TEXT_CONTEXT` once (1-3 s on the 58k-job profile copy) and decides
/// the rest from it.
const PER_JOB_LOOKUPS: usize = 1_024;
/// Jobs the shared context cannot decide still get a per-job read; past this many in one search
/// the search is refused as too broad instead of running for minutes. See `decide`.
const EXACT_LOOKUP_BUDGET: usize = 2_000;
/// Above this many matching library items the source identities are read in one pass instead
/// of one index read per item.
const LINKED_ITEM_READS: usize = 512;
const TEXT_CONTEXT_RESPONSE_BYTES: u64 = 256 * 1024 * 1024;

/// For one lowercased search text: every source whose title override, provider metadata or
/// source membership contains it, and every library item whose title, media path, source
/// address or tags contain it. Each table is read once, whatever the number of jobs searched.
/// `string::lowercase` and Rust's `to_lowercase` apply the same Unicode mapping. The scans are
/// separate statements (overrides, provider metadata, memberships, tagged items, library, in
/// that order after the four bindings): nested in one returned object they run about three
/// times slower.
/// Only string values are compared, as the per-job match reads fields with `as_str`.
const TEXT_CONTEXT: &str = r#"
LET $q = string::slice($query, 1);
LET $tag_ids = SELECT VALUE vv_id FROM tag
    WHERE type::is_string(name) AND string::contains(string::lowercase(name), $q);
LET $smart_tag_ids = SELECT VALUE vv_id FROM smart_tag
    WHERE (type::is_string(kind) AND string::contains(string::lowercase(kind), $q))
        OR (type::is_string(value) AND string::contains(string::lowercase(value), $q));
LET $tagged = array::distinct(array::concat(
    IF array::len($tag_ids) > 0 {
        (SELECT VALUE item_id FROM library_item_tag WHERE tag_id IN $tag_ids)
    } ELSE { [] },
    IF array::len($smart_tag_ids) > 0 {
        (SELECT VALUE item_id FROM library_item_smart_tag WHERE smart_tag_id IN $smart_tag_ids)
    } ELSE { [] }));
SELECT VALUE [service, media_id] FROM media_title_override
    WHERE type::is_string(title) AND string::contains(string::lowercase(title), $q);
SELECT VALUE [service, media_id] FROM media_provider_metadata
    WHERE (type::is_string(raw_title) AND string::contains(string::lowercase(raw_title), $q))
        OR (type::is_string(uploader_id) AND string::contains(string::lowercase(uploader_id), $q))
        OR (type::is_string(uploader_name) AND string::contains(string::lowercase(uploader_name), $q))
        OR (type::is_string(canonical_url) AND string::contains(string::lowercase(canonical_url), $q))
        OR (type::is_string(source_url) AND string::contains(string::lowercase(source_url), $q));
SELECT VALUE [service, media_id] FROM media_source_membership
    WHERE (type::is_string(source_title_snapshot)
            AND string::contains(string::lowercase(source_title_snapshot), $q))
        OR (type::is_string(source_url_snapshot)
            AND string::contains(string::lowercase(source_url_snapshot), $q));
SELECT VALUE [vv_id, source_uri] FROM $tagged.map(|$id| type::record('library_item', $id));
SELECT VALUE [vv_id, source_uri,
        (type::is_string(title) AND string::contains(string::lowercase(title), $q))
        OR (type::is_string(media_path) AND string::contains(string::lowercase(media_path), $q))]
    FROM library_item
    WHERE (type::is_string(title) AND string::contains(string::lowercase(title), $q))
        OR (type::is_string(media_path) AND string::contains(string::lowercase(media_path), $q))
        OR (type::is_string(source_uri) AND string::contains(string::lowercase(source_uri), $q));
"#;

const LINKED_SOURCES_BY_ITEM: &str = r#"
RETURN $items.map(|$item| {
    LET $id = IF $item.uuid_reference { $item.bound } ELSE { string::slice($item.bound, 1) };
    RETURN (SELECT VALUE [service, media_id] FROM media_source_identity WHERE library_item_id = $id);
});
"#;

const LINKED_SOURCES: &str = "SELECT VALUE [service, media_id, library_item_id] \
    FROM media_source_identity WHERE library_item_id != NONE AND library_item_id != NULL;";

// Per-job context for the jobs `JobTextContext` cannot decide. The library lookup by source
// address is one index read per address; a single guarded `OR` scans the library per job.
const JOB_SEARCH_CONTEXT: &str = r#"
RETURN $jobs.map(|$job| {
    LET $media_id = IF $job.media_id != NULL { string::slice($job.media_id, 1) } ELSE { NONE };
    LET $identity = IF $media_id != NONE {
        SELECT library_item_id FROM ONLY
            type::record('media_source_identity', string::concat($job.service, '__', $media_id))
    } ELSE { NONE };
    LET $remote = IF $media_id != NONE {
        SELECT raw_title, uploader_id, uploader_name, canonical_url, source_url
            FROM media_provider_metadata WHERE service = $job.service AND media_id = $media_id LIMIT 1
    } ELSE { [] };
    LET $overrides = IF $media_id != NONE {
        SELECT VALUE title FROM media_title_override
            WHERE service = $job.service AND media_id = $media_id LIMIT 1
    } ELSE { [] };
    LET $provided_item = IF $job.item_bound != NULL {
        IF $job.item_is_uuid { $job.item_bound } ELSE { string::slice($job.item_bound, 1) }
    } ELSE { NONE };
    LET $linked_id = $provided_item ?? $identity.library_item_id;
    LET $linked = IF $linked_id != NONE AND $linked_id != NULL {
        SELECT vv_id, title, media_path, source_uri FROM ONLY type::record('library_item', $linked_id)
    } ELSE { NONE };
    LET $direct_url = IF $job.raw_url != NULL { string::slice($job.raw_url, 1) } ELSE { NONE };
    LET $canonical_url = IF $job.canonical_url != NULL { string::slice($job.canonical_url, 1) } ELSE { NONE };
    LET $direct = array::concat(
        IF $direct_url != NONE {
            (SELECT vv_id, title, media_path FROM library_item WITH INDEX idx_vv_library_uri
                WHERE source_uri = $direct_url)
        } ELSE { [] },
        IF $canonical_url != NONE AND $canonical_url != $direct_url {
            (SELECT vv_id, title, media_path FROM library_item WITH INDEX idx_vv_library_uri
                WHERE source_uri = $canonical_url)
        } ELSE { [] });
    LET $linked_items = IF $linked.vv_id != NONE AND $linked.vv_id != NULL { [$linked.vv_id] } ELSE { [] };
    LET $items = array::distinct(array::concat($linked_items, $direct.vv_id));
    LET $tags = IF array::len($items) > 0 {
        LET $tag_ids = SELECT VALUE tag_id FROM library_item_tag WHERE item_id IN $items;
        SELECT VALUE name FROM tag WHERE vv_id IN $tag_ids
    } ELSE { [] };
    LET $smart_tags = IF array::len($items) > 0 {
        LET $tag_ids = SELECT VALUE smart_tag_id FROM library_item_smart_tag WHERE item_id IN $items;
        SELECT kind, value FROM smart_tag WHERE vv_id IN $tag_ids
    } ELSE { [] };
    LET $members = IF $media_id != NONE {
        SELECT source_title_snapshot, source_url_snapshot FROM media_source_membership
            WHERE service = $job.service AND media_id = $media_id
    } ELSE { [] };
    RETURN { id: string::slice($job.id, 1), remote: $remote[0], override_title: $overrides[0],
        linked: $linked, direct: $direct, tags: $tags, smart_tags: $smart_tags, members: $members };
});
"#;

#[derive(Deserialize)]
struct SearchContext {
    id: String,
    remote: Option<Value>,
    override_title: Option<String>,
    linked: Option<Value>,
    direct: Vec<Value>,
    tags: Vec<Option<String>>,
    smart_tags: Vec<Value>,
    members: Vec<Value>,
}

type SourceKey = (String, String);

type SourceRows = Vec<(Option<String>, Option<String>)>;

fn text_context_rows<T: serde::de::DeserializeOwned>(rows: Value) -> Result<T, String> {
    serde_json::from_value(rows)
        .map_err(|error| format!("Invalid SurrealDB job text search context: {error}"))
}

/// The state of one text search across the candidate jobs it matches against their context:
/// the lowercased search text, and the shared context once enough candidates justify it.
pub(crate) struct JobTextSearch {
    query: String,
    per_job_left: usize,
    context: Option<JobTextContext>,
}

impl JobTextSearch {
    /// `query` is the trimmed, lowercased search text.
    pub(crate) fn new(query: &str) -> Self {
        Self { query: query.to_owned(), per_job_left: PER_JOB_LOOKUPS, context: None }
    }
}

/// What one search text matches outside the job rows themselves, read once per search.
/// `decide` then answers `context_matches` for a job without reading its context.
struct JobTextContext {
    query: String,
    /// Sources whose title override, provider metadata or source membership contain the text.
    sources: HashSet<SourceKey>,
    /// Library items matching as a job's linked item: title, media path, source address, tags.
    linked_items: HashSet<String>,
    /// Sources whose identity points at one of `linked_items`.
    linked_sources: HashSet<SourceKey>,
    /// Source addresses of the items matching by title, media path or tags.
    addresses: HashSet<String>,
    exact_lookups_left: usize,
}

impl JobTextContext {
    /// `Some` when the stored context settles the job; `None` when only its display title can
    /// still match, which depends on that job's own title sources.
    fn decide(&self, job: &JobRow, lookup: &Value) -> Option<bool> {
        let plain = |key: &str| {
            lookup[key].as_str().map(|value| value.strip_prefix('~').unwrap_or(value))
        };
        let source = lookup["service"].as_str().zip(plain("media_id"))
            .map(|(service, media)| (service.to_owned(), media.to_owned()));
        let linked = match job.item_id.as_deref() {
            Some(item) => self.linked_items.contains(item),
            None => source.as_ref().is_some_and(|source| self.linked_sources.contains(source)),
        };
        if linked
            || source.as_ref().is_some_and(|source| self.sources.contains(source))
            || ["raw_url", "canonical_url"].into_iter()
                .any(|key| plain(key).is_some_and(|address| self.addresses.contains(address)))
        {
            return Some(true);
        }
        // An override, a provider title or a library title that contained the text matched
        // above. What is left of the display title is the job's own title, or the generated
        // provider name used when no title source exists.
        let Some((service, media)) = source else {
            return Some(false);
        };
        let own_title = job.target_title.as_deref().map(str::trim).filter(|title| !title.is_empty());
        let undecided = match own_title {
            Some(title) => text_matches(title, &self.query),
            None => text_matches(
                &resolve_display_title_values(&service, &media, None, None, None).value,
                &self.query,
            ),
        };
        (!undecided).then_some(false)
    }
}

impl SurrealTrial {
    fn desktop_job_text_context(&self, query: &str) -> Result<JobTextContext, String> {
        let result = self.query_with_response_limit(
            TEXT_CONTEXT, json!({"query": format!("~{query}")}), TEXT_CONTEXT_RESPONSE_BYTES,
        )?;
        let [_, _, _, _, overrides, remote, members, tagged, library]: [Value; 9] = result.try_into()
            .map_err(|_| "SurrealDB did not return the job text search context")?;
        let mut context = JobTextContext {
            query: query.to_owned(),
            sources: [overrides, remote, members].into_iter()
                .map(text_context_rows::<SourceRows>)
                .collect::<Result<Vec<_>, _>>()?
                .into_iter().flatten()
                .filter_map(|(service, media)| service.zip(media))
                .collect(),
            linked_items: HashSet::new(),
            linked_sources: HashSet::new(),
            addresses: HashSet::new(),
            exact_lookups_left: EXACT_LOOKUP_BUDGET,
        };
        let library = text_context_rows::<Vec<(Option<String>, Option<String>, bool)>>(library)?
            .into_iter()
            .chain(text_context_rows::<SourceRows>(tagged)?.into_iter()
                .map(|(item, address)| (item, address, true)));
        for (item, address, by_address) in library {
            context.linked_items.extend(item);
            if by_address {
                context.addresses.extend(address);
            }
        }
        if context.linked_items.len() > LINKED_ITEM_READS {
            let result = self.query_with_response_limit(
                LINKED_SOURCES, json!({}), TEXT_CONTEXT_RESPONSE_BYTES,
            )?;
            let identities: Vec<(Option<String>, Option<String>, Option<String>)> =
                decode_rows(result, "job text search identities")?;
            context.linked_sources = identities.into_iter()
                .filter(|(_, _, item)| item.as_ref().is_some_and(|item| context.linked_items.contains(item)))
                .filter_map(|(service, media, _)| service.zip(media))
                .collect();
        } else if !context.linked_items.is_empty() {
            let items = context.linked_items.iter().map(|item| {
                let (bound, uuid_reference) = exact_id_binding(item);
                json!({"bound": bound, "uuid_reference": uuid_reference})
            }).collect::<Vec<_>>();
            let result = self.query(LINKED_SOURCES_BY_ITEM, json!({"items": items}))?;
            let identities: Vec<Vec<(Option<String>, Option<String>)>> =
                decode_rows(result, "job text search identities")?;
            context.linked_sources = identities.into_iter().flatten()
                .filter_map(|(service, media)| service.zip(media))
                .collect();
        }
        Ok(context)
    }

    /// Ids of the candidate jobs whose provider metadata, library item, tags or source
    /// membership contain the search text: `context_matches` on each job's own context record,
    /// answered from the shared context where that settles it.
    pub(crate) fn desktop_match_job_context(
        &self,
        search: &mut JobTextSearch,
        candidates: &[&JobRow],
    ) -> Result<HashSet<String>, String> {
        let lookups = candidates.iter().map(|job| (*job, job_context_lookup(job))).collect::<Vec<_>>();
        if search.context.is_none() && lookups.len() <= search.per_job_left {
            search.per_job_left -= lookups.len();
            return self.desktop_match_job_records(&lookups, &search.query);
        }
        let context = match search.context.take() {
            Some(context) => context,
            None => self.desktop_job_text_context(&search.query)?,
        };
        let context = search.context.insert(context);
        let mut matched = HashSet::new();
        let mut undecided = Vec::new();
        for (job, lookup) in lookups {
            match context.decide(job, &lookup) {
                Some(true) => {
                    matched.insert(job.id.clone());
                }
                Some(false) => {}
                None => undecided.push((job, lookup)),
            }
        }
        if undecided.len() > context.exact_lookups_left {
            return Err(format!(
                "This search text is too broad: more than {EXACT_LOOKUP_BUDGET} jobs can only match \
                 through their generated titles. Use a longer search text."
            ));
        }
        context.exact_lookups_left -= undecided.len();
        matched.extend(self.desktop_match_job_records(&undecided, &search.query)?);
        Ok(matched)
    }

    /// Reads each job's own context record and applies `context_matches`.
    fn desktop_match_job_records(
        &self,
        jobs: &[(&JobRow, Value)],
        query: &str,
    ) -> Result<HashSet<String>, String> {
        let mut matched = HashSet::new();
        for page in jobs.chunks(48) {
            let lookups = page.iter().map(|(_, lookup)| lookup).collect::<Vec<_>>();
            let result = self.query(JOB_SEARCH_CONTEXT, json!({"jobs": lookups}))?;
            let contexts: Vec<SearchContext> = decode_rows(result, "job text search contexts")?;
            if contexts.len() != page.len() {
                return Err("SurrealDB did not return all job text search contexts".into());
            }
            for ((job, lookup), record) in page.iter().zip(contexts) {
                if record.id != job.id {
                    return Err("SurrealDB returned a different job text search context".into());
                }
                if context_matches(job, lookup, &record, query) {
                    matched.insert(record.id);
                }
            }
        }
        Ok(matched)
    }
}

fn job_context_lookup(job: &JobRow) -> Value {
    let source = job_title_identities(std::slice::from_ref(job))
        .into_iter()
        .next()
        .and_then(|(_, _, url)| canonical_media_source(&url));
    let params = serde_json::from_str::<Value>(&job.params_json).ok();
    let raw_url = params.as_ref().and_then(|value| value["url"].as_str());
    let item = job.item_id.as_deref().map(exact_id_binding);
    json!({
        "id": format!("~{}", job.id),
        "item_bound": item.as_ref().map(|(bound, _)| bound),
        "item_is_uuid": item.as_ref().is_some_and(|(_, uuid)| *uuid),
        "service": source.as_ref().map(|source| &source.service),
        "media_id": source.as_ref().map(|source| format!("~{}", source.media_id)),
        "raw_url": raw_url.map(|url| format!("~{url}")),
        "canonical_url": source.as_ref().map(|source| format!("~{}", source.canonical_url)),
    })
}

pub(crate) fn job_text_matches(job: &JobRow, raw_status: &str, query: &str) -> bool {
    [
        Some(job.id.as_str()),
        job.batch_id.as_deref(),
        Some(job.job_type.as_str()),
        Some(raw_status),
        job.error.as_deref(),
        Some(job.params_json.as_str()),
        job.target_title.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|value| text_matches(value, query))
}

fn context_matches(job: &JobRow, lookup: &Value, context: &SearchContext, query: &str) -> bool {
    let contains = |value: &str| text_matches(value, query);
    let fields = |record: &Value, keys: &[&str]| {
        keys.iter()
            .filter_map(|key| record[key].as_str())
            .any(contains)
    };
    context.override_title.as_deref().is_some_and(contains)
        || context.remote.as_ref().is_some_and(|row| {
            fields(
                row,
                &[
                    "raw_title",
                    "uploader_id",
                    "uploader_name",
                    "canonical_url",
                    "source_url",
                ],
            )
        })
        || context
            .linked
            .as_ref()
            .is_some_and(|row| fields(row, &["title", "media_path", "source_uri"]))
        || context
            .direct
            .iter()
            .any(|row| fields(row, &["title", "media_path"]))
        || context.tags.iter().flatten().any(|tag| contains(tag))
        || context
            .smart_tags
            .iter()
            .any(|row| fields(row, &["kind", "value"]))
        || context
            .members
            .iter()
            .any(|row| fields(row, &["source_title_snapshot", "source_url_snapshot"]))
        || lookup["service"]
            .as_str()
            .zip(lookup["media_id"].as_str())
            .is_some_and(|(service, media)| {
                let media = media.strip_prefix('~').unwrap_or(media);
                let remote = context
                    .remote
                    .as_ref()
                    .and_then(|row| row["raw_title"].as_str())
                    .map(str::to_owned);
                let title = job.target_title.clone().or_else(|| {
                    context
                        .linked
                        .as_ref()
                        .and_then(|row| row["title"].as_str())
                        .map(str::to_owned)
                });
                contains(
                    &resolve_display_title_values(
                        service,
                        media,
                        context.override_title.clone(),
                        remote,
                        title,
                    )
                    .value,
                )
            })
}

fn text_matches(value: &str, query: &str) -> bool {
    value.to_lowercase().contains(query)
}
