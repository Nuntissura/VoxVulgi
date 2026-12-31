use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::library::{canonical_media_source, source_membership_kind};
use crate::paths::AppPaths;
use crate::root_rebind::{load_root_aliases, resolve_alias_path, RootAliasRecord};
use crate::subscriptions::{
    youtube_subscription_source_identity, YoutubeSubscriptionSourceIdentity,
};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::now_ms;

use super::files::{file_key_with_mapping, installed_row_file, mapped_drive, RowFile};
use super::{
    decode_first, decode_projection, has_extension, PULL_RESPONSE_LIMIT, VIDEO_EXTENSIONS,
};

// Migrated and first-run libraries can have hashed record keys, so resolve by their stable id.
const SELECTED_ROOTS: &str = "(SELECT VALUE root_path FROM video_library
    WHERE <string>vv_id = (meta:active_video_library_id.value ?? 'default-video-library') LIMIT 2)";
const MAX_JSON: u64 = 16 * 1024 * 1024;
const MAX_CSV: u64 = 64 * 1024 * 1024;

#[cfg(test)]
mod tests;

struct ArchivePathKeys {
    aliases: Vec<RootAliasRecord>,
    drives: [Option<Option<String>>; 26],
}

impl ArchivePathKeys {
    fn new(paths: &AppPaths) -> Result<Self, String> {
        Ok(Self {
            aliases: load_root_aliases(paths)
                .map_err(|error| error.to_string())?
                .aliases,
            drives: Default::default(),
        })
    }

    fn key(&mut self, path: &str) -> String {
        Self::mapped_key(&self.aliases, &mut self.drives, path)
    }

    fn resolved_key(&mut self, path: &str) -> String {
        Self::mapped_key(&[], &mut self.drives, path)
    }

    fn mapped_key(
        aliases: &[RootAliasRecord],
        drives: &mut [Option<Option<String>>; 26],
        path: &str,
    ) -> String {
        if cfg!(not(windows)) && path.starts_with('/') && !path.starts_with("//") {
            return path.to_owned();
        }
        file_key_with_mapping(aliases, path, |letter| {
            drives[usize::from(letter - b'A')]
                .get_or_insert_with(|| mapped_drive(letter))
                .clone()
        })
    }
}

pub(super) struct LooseArchive {
    root: String,
    keys: ArchivePathKeys,
}

impl LooseArchive {
    pub(super) fn contains(&mut self, path: &str) -> bool {
        if !valid_archive_path(path) {
            return false;
        }
        let key = self.keys.key(path);
        let separator = if self.root.starts_with('/') {
            '/'
        } else {
            '\\'
        };
        key.strip_prefix(&self.root)
            .is_some_and(|name| !name.is_empty() && !name.contains(separator))
    }
}

fn archive_root(root: Option<&str>, keys: &mut ArchivePathKeys) -> Result<String, String> {
    let root = root
        .filter(|path| valid_archive_path(path))
        .ok_or("Select a video library with an absolute archive root first.")?;
    let path_key = keys.key(root);
    let separator = if path_key.starts_with('/') { '/' } else { '\\' };
    let mut key = path_key.trim_end_matches(separator).to_owned();
    key.push(separator);
    Ok(key)
}

#[derive(Clone, Deserialize)]
pub struct ArchiveEvidenceFiles {
    pub subscriptions_json: String,
    pub subscription_entries_csv: Option<String>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveReconciliationCategory {
    Sources,
    Duplicates,
    Evidence,
}

#[derive(Deserialize)]
pub struct ArchiveRecoveryRequest {
    pub evidence: ArchiveEvidenceFiles,
    pub subscription_id: String,
    pub source_url: String,
    pub media_id: String,
    pub item_id: String,
    pub media_path: String,
}

#[derive(Serialize)]
pub struct ArchiveRecoveryReceipt {
    pub status: &'static str,
    pub subscription_id: String,
    pub media_id: String,
    pub item_id: String,
}

#[derive(Serialize)]
pub struct ArchiveReconciliationPage {
    root_path: Option<String>,
    evidence_loaded: bool,
    entries_loaded: bool,
    ignored_entries: usize,
    total: usize,
    rows: Vec<ReviewRow>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ReviewRow {
    Source {
        status: &'static str,
        title: String,
        source_url: String,
        subscription_ids: Vec<String>,
    },
    Duplicate {
        paths: Vec<String>,
        item_ids: Vec<String>,
        sources: Vec<ReviewSource>,
    },
    Evidence {
        status: &'static str,
        export_url: String,
        media_id: String,
        subscription_ids: Vec<String>,
        subscription_title: Option<String>,
        source_url: Option<String>,
        item_id: Option<String>,
        media_path: Option<String>,
    },
}

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd, Serialize)]
struct ReviewSource {
    service: String,
    id: String,
    title: Option<String>,
}

#[derive(Deserialize)]
struct ExportSubscription {
    id: i64,
    url: String,
    #[serde(default)]
    dirname: String,
}

#[derive(Deserialize)]
struct ExportEntry {
    downloader_subscription_info_id: i64,
    reference: String,
    status: i64,
}

struct ExportEvidence {
    sources: BTreeMap<i64, ExportSubscription>,
    entries: BTreeSet<(String, String)>,
    entries_loaded: bool,
    ignored_entries: usize,
}

fn read_export(path: &str, extension: &str, limit: u64) -> Result<Vec<u8>, String> {
    let path = Path::new(path);
    if !path.is_absolute()
        || !path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|value| value.eq_ignore_ascii_case(extension))
    {
        return Err(format!("Select a {extension} export file."));
    }
    let file =
        File::open(path).map_err(|error| format!("Cannot open the {extension} export: {error}"))?;
    if !file
        .metadata()
        .map_err(|error| error.to_string())?
        .is_file()
    {
        return Err(format!(
            "The selected {extension} export is not a regular file."
        ));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("Cannot read the {extension} export: {error}"))?;
    if bytes.len() as u64 > limit {
        return Err(format!(
            "The {extension} export exceeds {} MiB.",
            limit / (1024 * 1024)
        ));
    }
    Ok(bytes)
}

fn exact_youtube_id(raw: &str) -> Option<String> {
    let url = url::Url::parse(raw.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return None;
    }
    let id = match url.host_str()? {
        "youtu.be" => url.path().strip_prefix('/')?.to_owned(),
        "youtube.com" | "www.youtube.com" | "m.youtube.com" if url.path() == "/watch" => {
            let mut ids = url
                .query_pairs()
                .filter_map(|(key, value)| (key == "v").then(|| value.into_owned()));
            let id = ids.next()?;
            if ids.next().is_some() {
                return None;
            }
            id
        }
        "youtube.com" | "www.youtube.com" | "m.youtube.com" => url
            .path()
            .strip_prefix("/shorts/")
            .or_else(|| url.path().strip_prefix("/live/"))?
            .to_owned(),
        _ => return None,
    };
    (id.len() == 11
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')))
    .then_some(id)
}

impl ExportEvidence {
    fn read(files: &ArchiveEvidenceFiles) -> Result<Self, String> {
        let raw_json = read_export(&files.subscriptions_json, "json", MAX_JSON)?;
        let raw_csv = files
            .subscription_entries_csv
            .as_deref()
            .map(|path| read_export(path, "csv", MAX_CSV))
            .transpose()?;
        Self::parse(&raw_json, raw_csv.as_deref())
    }

    fn parse(raw_json: &[u8], raw_csv: Option<&[u8]>) -> Result<Self, String> {
        let raw_json = raw_json.strip_prefix(b"\xef\xbb\xbf").unwrap_or(raw_json);
        let exported: Vec<ExportSubscription> = serde_json::from_slice(raw_json)
            .map_err(|error| format!("Invalid 4K subscriptions JSON: {error}"))?;
        let mut sources = BTreeMap::new();
        for source in exported {
            if let Some(previous) = sources.insert(source.id, source) {
                if sources[&previous.id].url != previous.url {
                    return Err("The 4K export assigns more than one source URL to the same subscription ID.".into());
                }
            }
        }
        let mut entries = BTreeSet::new();
        let mut ignored_entries = 0;
        if let Some(bytes) = raw_csv {
            let mut csv = csv::Reader::from_reader(bytes);
            let headers = csv
                .headers()
                .map_err(|error| format!("Invalid 4K subscription entries CSV: {error}"))?;
            for field in ["downloader_subscription_info_id", "reference", "status"] {
                if headers.iter().filter(|header| *header == field).count() != 1 {
                    return Err(format!(
                        "The 4K subscription entries CSV needs one {field} column."
                    ));
                }
            }
            for entry in csv.deserialize::<ExportEntry>() {
                let entry = entry
                    .map_err(|error| format!("Invalid 4K subscription entries CSV: {error}"))?;
                match (
                    entry.status,
                    sources.get(&entry.downloader_subscription_info_id),
                    exact_youtube_id(&entry.reference),
                ) {
                    (1, Some(source), Some(id))
                        if youtube_subscription_source_identity(&source.url).is_some() =>
                    {
                        entries.insert((source.url.clone(), id));
                    }
                    _ => ignored_entries += 1,
                }
            }
        }
        Ok(Self {
            sources,
            entries,
            entries_loaded: raw_csv.is_some(),
            ignored_entries,
        })
    }
}

#[derive(Deserialize)]
struct SavedSource {
    id: String,
    title: String,
    source_url: String,
    source_status: Option<String>,
}

#[derive(Deserialize)]
struct MediaRow {
    id: String,
    media_path: String,
    source_uri: Option<String>,
    file_status: Option<String>,
    video_codec: Option<String>,
}

impl MediaRow {
    fn video(&self) -> bool {
        has_extension(&self.media_path, VIDEO_EXTENSIONS)
            || self
                .video_codec
                .as_ref()
                .is_some_and(|codec| !codec.is_empty())
    }
}

#[derive(Deserialize)]
struct IdentityRow {
    key: String,
    service: String,
    media_id: String,
    library_item_id: Option<String>,
}

#[derive(Deserialize)]
struct MembershipRow {
    service: String,
    media_id: String,
    source_subscription_id: String,
    source_title_snapshot: Option<String>,
}

#[derive(Deserialize)]
struct ArchiveSnapshot {
    root_path: Option<String>,
    items: Vec<MediaRow>,
    sources: Vec<SavedSource>,
    identities: Vec<IdentityRow>,
    memberships: Vec<MembershipRow>,
    excluded_ids: Vec<String>,
    removed_pairs: Vec<(String, String)>,
}

impl ArchiveSnapshot {
    fn read(store: &SurrealTrial) -> Result<Self, String> {
        let statement = format!(
            r#"
            BEGIN READ ONLY;
            LET $roots = {SELECTED_ROOTS};
            LET $root = IF array::len($roots) = 1 {{ $roots[0] }} ELSE {{ NONE }};
            LET $items = SELECT <string>vv_id AS id, media_path, source_uri, file_status, video_codec
                FROM library_item WHERE vv_id != NONE AND vv_id != NULL AND media_path != NONE AND media_path != NULL;
            LET $sources = SELECT <string>vv_id AS id, <string>title AS title, source_url, source_status FROM youtube_subscription;
            LET $identities = SELECT <string>record::id(id) AS key, service, media_id, library_item_id
                FROM media_source_identity WHERE service != NONE AND service != NULL AND media_id != NONE AND media_id != NULL;
            LET $memberships = SELECT service, media_id, source_subscription_id, source_title_snapshot
                FROM media_source_membership WHERE source_subscription_id != NONE AND source_subscription_id != NULL
                    AND service != NONE AND service != NULL AND media_id != NONE AND media_id != NULL;
            LET $excluded = SELECT VALUE media_id FROM playlist_exclusion WHERE service = 'youtube'
                AND (restored_at_ms = NULL OR restored_at_ms = NONE) AND media_id != NONE AND media_id != NULL;
            LET $removed = SELECT VALUE [subscription_id, media_id] FROM provider_subscription_item WHERE service = 'youtube'
                AND state IN ['removed','excluded','operator_deleted'] AND subscription_id != NONE AND subscription_id != NULL
                AND media_id != NONE AND media_id != NULL;
            RETURN {{ root_path: $root, items: $items, sources: $sources, identities: $identities,
                memberships: $memberships, excluded_ids: $excluded, removed_pairs: $removed }};
            COMMIT;
        "#
        );
        decode_projection(
            store.query_with_response_limit(&statement, json!({}), PULL_RESPONSE_LIMIT)?,
            "memberships",
        )
    }
}

struct ArchiveIndex<'a> {
    sources: Vec<(&'a SavedSource, YoutubeSubscriptionSourceIdentity)>,
    by_id: HashMap<&'a str, &'a MediaRow>,
    by_path: BTreeMap<String, Vec<&'a MediaRow>>,
    path_by_id: HashMap<&'a str, String>,
    explicit_youtube_ids: HashMap<String, BTreeSet<&'a str>>,
    bound_items: HashMap<(&'a str, &'a str), BTreeSet<&'a str>>,
    verified_identities: HashMap<(&'a str, &'a str), &'a str>,
    ids_by_item: HashMap<&'a str, HashSet<(&'a str, &'a str)>>,
    memberships: HashMap<(&'a str, &'a str), Vec<&'a MembershipRow>>,
    excluded_ids: HashSet<&'a str>,
    removed_pairs: HashSet<(&'a str, &'a str)>,
}

impl<'a> ArchiveIndex<'a> {
    fn new(data: &'a ArchiveSnapshot, keys: &mut ArchivePathKeys) -> Self {
        let mut index = Self {
            sources: data
                .sources
                .iter()
                .filter_map(|source| {
                    Some((
                        source,
                        youtube_subscription_source_identity(&source.source_url)?,
                    ))
                })
                .collect(),
            by_id: HashMap::new(),
            by_path: BTreeMap::new(),
            path_by_id: HashMap::new(),
            explicit_youtube_ids: HashMap::new(),
            bound_items: HashMap::new(),
            verified_identities: HashMap::new(),
            ids_by_item: HashMap::new(),
            memberships: HashMap::new(),
            excluded_ids: data.excluded_ids.iter().map(String::as_str).collect(),
            removed_pairs: data
                .removed_pairs
                .iter()
                .map(|(source, id)| (source.as_str(), id.as_str()))
                .collect(),
        };
        for item in &data.items {
            index.by_id.insert(item.id.as_str(), item);
            if valid_archive_path(&item.media_path) {
                let key = keys.key(&item.media_path);
                index.by_path.entry(key.clone()).or_default().push(item);
                index.path_by_id.insert(item.id.as_str(), key);
            }
            if let Some(id) = item.source_uri.as_deref().and_then(exact_youtube_id) {
                index
                    .explicit_youtube_ids
                    .entry(id)
                    .or_default()
                    .insert(&item.id);
            }
        }
        for identity in &data.identities {
            if let Some(item) = identity.library_item_id.as_deref() {
                let key = (identity.service.as_str(), identity.media_id.as_str());
                index.bound_items.entry(key).or_default().insert(item);
                index.ids_by_item.entry(item).or_default().insert(key);
                if identity.key == format!("{}__{}", identity.service, identity.media_id) {
                    index.verified_identities.insert(key, item);
                }
            }
        }
        for membership in &data.memberships {
            index
                .memberships
                .entry((&membership.service, &membership.media_id))
                .or_default()
                .push(membership);
        }
        index
    }

    fn source_matches(&self, url: &str) -> Vec<&'a SavedSource> {
        let Some(identity) = youtube_subscription_source_identity(url) else {
            return Vec::new();
        };
        let mut source_matches: Vec<_> = self
            .sources
            .iter()
            .filter_map(|(source, other)| (*other == identity).then_some(*source))
            .collect();
        source_matches.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        source_matches
    }

    fn memberships_for(&self, item: &'a MediaRow) -> impl Iterator<Item = &MembershipRow> {
        self.ids_by_item
            .get(item.id.as_str())
            .into_iter()
            .flatten()
            .filter(move |key| {
                self.verified_identities
                    .get(*key)
                    .is_some_and(|id| *id == item.id.as_str())
            })
            .filter_map(|key| self.memberships.get(key))
            .flatten()
            .copied()
    }

    fn evaluate(&self, root: &str, export_url: &str, media_id: &str) -> EvidenceMatch<'a> {
        let mut found = EvidenceMatch {
            status: "unmatched_source",
            sources: self.source_matches(export_url),
            item: None,
        };
        let source = match found.sources.as_slice() {
            [] => return found,
            [source] => *source,
            _ => {
                found.status = "ambiguous_source";
                return found;
            }
        };
        let identity = ("youtube", media_id);
        let current = self.bound_items.get(&identity);
        let explicit = self.explicit_youtube_ids.get(media_id);
        if current.is_some_and(|ids| ids.len() > 1) || explicit.is_some_and(|ids| ids.len() > 1) {
            found.status = "ambiguous_media";
            return found;
        }
        let Some(&item_id) = self.verified_identities.get(&identity) else {
            found.status = "unbound_media";
            return found;
        };
        let Some(item) = self.by_id.get(item_id).copied() else {
            found.status = "unbound_media";
            return found;
        };
        found.item = Some(item);
        let Some(path) = self.path_by_id.get(item_id) else {
            found.status = "outside_root";
            return found;
        };
        let path_conflicts = self.by_path[path].iter().any(|row| {
            self.ids_by_item
                .get(row.id.as_str())
                .is_some_and(|ids| ids.iter().any(|id| *id != identity))
                || row
                    .source_uri
                    .as_deref()
                    .and_then(canonical_media_source)
                    .is_some_and(|other| other.service != "youtube" || other.media_id != media_id)
        });
        found.status = if explicit.is_some_and(|ids| ids.iter().any(|id| *id != item_id)) {
            "ambiguous_media"
        } else if path_conflicts {
            "conflicting_path"
        } else if source.source_status.as_deref() == Some("deleted") {
            "source_deleted"
        } else if self.excluded_ids.contains(media_id)
            || self.removed_pairs.contains(&(source.id.as_str(), media_id))
        {
            "excluded"
        } else if item.file_status.as_deref() != Some("available") || !item.video() {
            "not_available"
        } else if !path.starts_with(root) || path.len() == root.len() {
            "outside_root"
        } else if self.memberships.get(&identity).is_some_and(|members| {
            members
                .iter()
                .any(|member| member.source_subscription_id == source.id)
        }) {
            "already_linked"
        } else {
            "recoverable"
        };
        found
    }
}

struct EvidenceMatch<'a> {
    status: &'static str,
    sources: Vec<&'a SavedSource>,
    item: Option<&'a MediaRow>,
}

fn valid_archive_path(path: &str) -> bool {
    let separators: &[char] = if cfg!(windows) { &['/', '\\'] } else { &['/'] };
    !path.contains('\0')
        && Path::new(path).is_absolute()
        && !path
            .split(separators)
            .any(|component| matches!(component, "." | ".."))
}

impl SurrealTrial {
    pub(super) fn desktop_loose_archive(&self, paths: &AppPaths) -> Result<LooseArchive, String> {
        let selected: Vec<String> =
            decode_first(self.query(&format!("RETURN {SELECTED_ROOTS};"), json!({}))?)?;
        let mut keys = ArchivePathKeys::new(paths)?;
        let root = archive_root(
            match selected.as_slice() {
                [root] => Some(root),
                _ => None,
            },
            &mut keys,
        )?;
        Ok(LooseArchive { root, keys })
    }

    pub fn desktop_archive_reconciliation(
        &self,
        paths: &AppPaths,
        category: ArchiveReconciliationCategory,
        evidence: Option<&ArchiveEvidenceFiles>,
        offset: usize,
        limit: usize,
    ) -> Result<ArchiveReconciliationPage, String> {
        let evidence = evidence.map(ExportEvidence::read).transpose()?;
        let data = ArchiveSnapshot::read(self)?;
        let mut keys = ArchivePathKeys::new(paths)?;
        let root = archive_root(data.root_path.as_deref(), &mut keys);
        let index = ArchiveIndex::new(&data, &mut keys);
        let rows = match category {
            ArchiveReconciliationCategory::Sources => {
                review_sources(&data, &index, evidence.as_ref())
            }
            ArchiveReconciliationCategory::Duplicates => review_duplicates(&index, &root?),
            ArchiveReconciliationCategory::Evidence => match evidence.as_ref() {
                Some(evidence) if evidence.entries_loaded => {
                    review_evidence(&index, &root?, evidence)
                }
                _ => Vec::new(),
            },
        };
        Ok(ArchiveReconciliationPage {
            root_path: data.root_path,
            evidence_loaded: evidence.is_some(),
            entries_loaded: evidence
                .as_ref()
                .is_some_and(|evidence| evidence.entries_loaded),
            ignored_entries: evidence
                .as_ref()
                .map_or(0, |evidence| evidence.ignored_entries),
            total: rows.len(),
            rows: rows
                .into_iter()
                .skip(offset)
                .take(limit.clamp(1, 200))
                .collect(),
        })
    }

    pub fn desktop_archive_recover_membership(
        &self,
        paths: &AppPaths,
        request: &ArchiveRecoveryRequest,
    ) -> Result<ArchiveRecoveryReceipt, String> {
        let evidence = ExportEvidence::read(&request.evidence)?;
        let mut keys = ArchivePathKeys::new(paths)?;
        let mut proof = self.archive_recheck(&mut keys, &evidence, request)?;
        if proof.needs_write {
            let expected = keys.key(&request.media_path);
            let file = if crate::surreal_desktop_localization::self_contained_profile(paths) {
                let resolved = resolve_alias_path(&keys.aliases, &request.media_path)
                    .map_err(|error| error.to_string())?;
                let path = resolved.as_deref().unwrap_or(&request.media_path);
                crate::surreal_desktop_localization::localization_profile_file(paths, path).ok()
            } else {
                match installed_row_file(paths, &request.media_path) {
                    Ok(RowFile::Present(target, _)) => Some(target),
                    _ => None,
                }
            };
            if !file.is_some_and(|target| keys.resolved_key(&target.to_string_lossy()) == expected)
            {
                return Err(
                    "The indexed archive file could not be verified. No link was added.".into(),
                );
            }
            // Before the write lock, complete the mapping cache so the fresh comparison does no OS work.
            for letter in b'A'..=b'Z' {
                keys.drives[usize::from(letter - b'A')].get_or_insert_with(|| mapped_drive(letter));
            }
            let _guard = self.lock_trial_work()?;
            proof = self.archive_recheck(&mut keys, &evidence, request)?;
            if proof.needs_write {
                self.insert_recovered_archive_membership(request, proof.source_kind)?;
                return Ok(recovery_receipt(request, "recovered"));
            }
        }
        Ok(recovery_receipt(request, "already_linked"))
    }

    fn archive_recheck(
        &self,
        keys: &mut ArchivePathKeys,
        evidence: &ExportEvidence,
        request: &ArchiveRecoveryRequest,
    ) -> Result<RecoveryProof, String> {
        let data = ArchiveSnapshot::read(self)?;
        let root = archive_root(data.root_path.as_deref(), keys)?;
        let index = ArchiveIndex::new(&data, keys);
        prove_recovery(&index, &root, evidence, request)
    }

    fn insert_recovered_archive_membership(
        &self,
        request: &ArchiveRecoveryRequest,
        source_kind: &str,
    ) -> Result<(), String> {
        let (source, source_is_uuid) =
            crate::surreal_desktop_jobs::exact_id_binding(&request.subscription_id);
        let (item, item_is_uuid) = crate::surreal_desktop_jobs::exact_id_binding(&request.item_id);
        let values = json!({
            "source": source, "source_is_uuid": source_is_uuid, "bound_media_id": format!("~{}", request.media_id),
            "item": item, "item_is_uuid": item_is_uuid, "path": format!("~{}", request.media_path),
            "expected_url": format!("~{}", request.source_url), "source_kind": source_kind, "now": now_ms(),
        });
        self.query(r#"
            BEGIN TRANSACTION;
            LET $sid = IF $source_is_uuid { $source } ELSE { string::slice($source, 1) };
            LET $sub = type::record('youtube_subscription', $sid);
            LET $url = string::slice($expected_url, 1);
            LET $media_id = string::slice($bound_media_id, 1);
            LET $item_id = IF $item_is_uuid { $item } ELSE { string::slice($item, 1) };
            LET $media = type::record('library_item', $item_id);
            LET $identity = type::record('media_source_identity', string::concat('youtube__', $media_id));
            LET $existing = SELECT VALUE id FROM media_source_membership WHERE service = 'youtube'
                AND media_id = $media_id AND <string>source_subscription_id = <string>$sid LIMIT 1;
            IF $sub.source_url != $url OR $sub.source_status = 'deleted'
                OR $media.media_path != string::slice($path, 1) OR $media.file_status != 'available'
                OR <string>$identity.library_item_id != <string>$item_id {
                THROW 'The saved source or media changed. Review the export again.';
            };
            IF array::len($existing) = 0 {
                CREATE type::record('media_source_membership', string::concat('youtube__', $media_id, '__', <string>$sid)) SET
                    service = 'youtube', media_id = $media_id, source_subscription_id = $sid, source_kind = $source_kind,
                    source_url_snapshot = $url, source_title_snapshot = $sub.title,
                    evidence_kind = '4kvdp_export', created_at_ms = $now, updated_at_ms = $now RETURN NONE;
            };
            COMMIT;
        "#, values.clone())?;
        let linked: Vec<String> = decode_first(self.query(r#"
            SELECT VALUE <string>source_subscription_id FROM media_source_membership WHERE service = 'youtube'
                AND media_id = string::slice($bound_media_id, 1)
                AND <string>source_subscription_id = IF $source_is_uuid { <string>$source } ELSE { string::slice($source, 1) };
        "#, values)?)?;
        if !linked.iter().any(|id| id == &request.subscription_id) {
            return Err(
                "The archive link could not be verified. Refresh the review before retrying."
                    .into(),
            );
        }
        Ok(())
    }
}

struct RecoveryProof {
    needs_write: bool,
    source_kind: &'static str,
}

fn prove_recovery(
    index: &ArchiveIndex<'_>,
    root: &str,
    evidence: &ExportEvidence,
    request: &ArchiveRecoveryRequest,
) -> Result<RecoveryProof, String> {
    let (export_url, _) = evidence
        .entries
        .iter()
        .find(|(url, media)| {
            media == &request.media_id
                && index
                    .source_matches(url)
                    .iter()
                    .any(|source| source.id == request.subscription_id)
        })
        .ok_or("No downloaded entry in the selected exports proves this source and video ID.")?;
    let found = index.evaluate(root, export_url, &request.media_id);
    if !matches!(found.sources.as_slice(), [source] if source.id == request.subscription_id && source.source_url == request.source_url)
        || !found
            .item
            .is_some_and(|item| item.id == request.item_id && item.media_path == request.media_path)
        || !matches!(found.status, "recoverable" | "already_linked")
    {
        return Err(format!(
            "The exact link could not be verified ({}). Refresh the archive review.",
            found.status.replace('_', " ")
        ));
    }
    let media = canonical_media_source(&format!(
        "https://www.youtube.com/watch?v={}",
        request.media_id
    ))
    .ok_or("The export does not identify a YouTube video.")?;
    let source_kind = source_membership_kind(&request.source_url, &media);
    Ok(RecoveryProof {
        needs_write: found.status == "recoverable",
        source_kind,
    })
}

fn recovery_receipt(
    request: &ArchiveRecoveryRequest,
    status: &'static str,
) -> ArchiveRecoveryReceipt {
    ArchiveRecoveryReceipt {
        status,
        subscription_id: request.subscription_id.clone(),
        media_id: request.media_id.clone(),
        item_id: request.item_id.clone(),
    }
}

fn review_sources(
    data: &ArchiveSnapshot,
    index: &ArchiveIndex<'_>,
    evidence: Option<&ExportEvidence>,
) -> Vec<ReviewRow> {
    let linked: HashSet<_> = index
        .memberships
        .iter()
        .filter(|(key, _)| {
            key.0 == "youtube"
                && index
                    .verified_identities
                    .get(*key)
                    .is_some_and(|id| index.by_id.contains_key(id))
        })
        .flat_map(|(_, rows)| {
            rows.iter()
                .map(|member| member.source_subscription_id.as_str())
        })
        .collect();
    let mut sources: Vec<_> = data
        .sources
        .iter()
        .filter(|source| !linked.contains(source.id.as_str()))
        .collect();
    sources.sort_unstable_by(|a, b| (&a.title, &a.id).cmp(&(&b.title, &b.id)));
    let mut rows: Vec<_> = sources
        .into_iter()
        .map(|source| ReviewRow::Source {
            status: "no_linked_videos",
            title: source.title.clone(),
            source_url: source.source_url.clone(),
            subscription_ids: vec![source.id.clone()],
        })
        .collect();
    if let Some(evidence) = evidence {
        let mut seen = HashSet::new();
        for source in evidence
            .sources
            .values()
            .filter(|source| seen.insert(source.url.as_str()))
        {
            let matches = index.source_matches(&source.url);
            let status = match matches.len() {
                0 => "unmatched_export",
                1 => continue,
                _ => "ambiguous_export",
            };
            rows.push(ReviewRow::Source {
                status,
                title: source.dirname.clone(),
                source_url: source.url.clone(),
                subscription_ids: matches.iter().map(|source| source.id.clone()).collect(),
            });
        }
    }
    rows
}

fn review_duplicates(index: &ArchiveIndex<'_>, root: &str) -> Vec<ReviewRow> {
    let source_titles: HashMap<_, _> = index
        .sources
        .iter()
        .map(|(source, _)| (source.id.as_str(), &source.title))
        .collect();
    index
        .by_path
        .iter()
        .filter(|(key, items)| {
            key.starts_with(root) && key.len() > root.len() && items.iter().any(|item| item.video())
        })
        .filter_map(|(_, items)| {
            let mut sources = BTreeMap::new();
            for item in items {
                for member in index.memberships_for(item) {
                    let id = &member.source_subscription_id;
                    sources
                        .entry((&member.service, id))
                        .or_insert_with(|| ReviewSource {
                            service: member.service.clone(),
                            id: id.clone(),
                            title: (member.service == "youtube")
                                .then(|| source_titles.get(id.as_str()).copied())
                                .flatten()
                                .or(member.source_title_snapshot.as_ref())
                                .cloned(),
                        });
                }
            }
            if items.len() < 2 && sources.len() < 2 {
                return None;
            }
            let paths: BTreeSet<_> = items.iter().map(|row| row.media_path.clone()).collect();
            let mut item_ids: Vec<_> = items.iter().map(|row| row.id.clone()).collect();
            item_ids.sort_unstable();
            Some(ReviewRow::Duplicate {
                paths: paths.into_iter().collect(),
                item_ids,
                sources: sources.into_values().collect(),
            })
        })
        .collect()
}

fn review_evidence(
    index: &ArchiveIndex<'_>,
    root: &str,
    evidence: &ExportEvidence,
) -> Vec<ReviewRow> {
    let mut rows: Vec<_> = evidence
        .entries
        .iter()
        .map(|(url, media)| {
            let found = index.evaluate(root, url, media);
            let source = match found.sources.as_slice() {
                [source] => Some(*source),
                _ => None,
            };
            let order = match found.status {
                "recoverable" => 0,
                "already_linked" => 2,
                _ => 1,
            };
            (
                order,
                ReviewRow::Evidence {
                    status: found.status,
                    export_url: url.clone(),
                    media_id: media.clone(),
                    subscription_ids: found
                        .sources
                        .iter()
                        .map(|source| source.id.clone())
                        .collect(),
                    subscription_title: source.map(|source| source.title.clone()),
                    source_url: source.map(|source| source.source_url.clone()),
                    item_id: found.item.map(|item| item.id.clone()),
                    media_path: found.item.map(|item| item.media_path.clone()),
                },
            )
        })
        .collect();
    rows.sort_by_key(|(order, _)| *order);
    rows.into_iter().map(|(_, row)| row).collect()
}
