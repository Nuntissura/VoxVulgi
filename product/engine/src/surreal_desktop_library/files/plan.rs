use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::*;
use crate::library::{
    CanonicalMediaSource, LibraryFileDeletePlan, LibraryFileDeletePlanFile,
    LibraryFileDeleteStorage, LibraryFileDeleteSubscription,
};

#[derive(Deserialize)]
pub(super) struct FileRecord {
    pub id: String,
    pub media_path: String,
    pub source_uri: Option<String>,
    pub thumbnail_path: Option<String>,
}

impl FileRecord {
    pub(super) fn source(&self) -> Option<CanonicalMediaSource> {
        self.source_uri.as_deref().and_then(canonical_media_source)
    }
}

const PLAN_LINKS: &str = r#"
LET $keys = $media_keys.map(|$key| string::slice($key, 1));
LET $uris = $source_uris.map(|$uri| string::slice($uri, 1));
LET $linked = SELECT service, media_id, library_item_id FROM media_source_identity WHERE library_item_id IN $ids;
LET $named = SELECT service, media_id, library_item_id FROM $keys.map(|$key| type::record('media_source_identity', $key))
    WHERE service != NONE;
LET $identities = array::concat($linked, $named);
LET $media_ids = array::distinct(array::concat($identities.media_id, $hinted_media_ids.map(|$id| string::slice($id, 1))));
LET $members = SELECT service, media_id, source_subscription_id AS id,
    type::record(string::concat(service, '_subscription'), source_subscription_id).title AS name
    FROM media_source_membership WHERE media_id IN $media_ids AND source_subscription_id != NONE
        AND source_subscription_id != NULL;
LET $direct = SELECT service, media_id, library_item_id, subscription_id AS id,
    type::record(string::concat(service, '_subscription'), subscription_id).title AS name
    FROM provider_subscription_item WHERE library_item_id IN $ids AND subscription_id != NONE AND subscription_id != NULL;
LET $extra_ids = array::distinct($named.library_item_id).filter(|$id| $id != NONE AND $id != NULL);
LET $extras = SELECT media_path, source_uri FROM $extra_ids.map(|$id| type::record('library_item', $id))
    WHERE file_status IN ['available', 'delete_pending'];
LET $duplicates = SELECT media_path, source_uri FROM library_item WITH INDEX idx_vv_library_uri
    WHERE source_uri IN $uris AND file_status IN ['available', 'delete_pending'];
RETURN { identities: $identities, members: $members, direct: $direct, duplicates: array::concat($duplicates, $extras) };
"#;

#[derive(Deserialize)]
struct LibraryLinks {
    identities: Vec<PlanIdentity>,
    members: Vec<PlanSubscription>,
    direct: Vec<PlanSubscription>,
    duplicates: Vec<PlanDuplicate>,
}

#[derive(Deserialize)]
struct PlanIdentity {
    service: String,
    media_id: String,
    library_item_id: Option<String>,
}

#[derive(Deserialize)]
struct PlanSubscription {
    service: String,
    media_id: String,
    id: String,
    name: Option<String>,
    library_item_id: Option<String>,
}

#[derive(Deserialize)]
struct PlanDuplicate {
    media_path: String,
    source_uri: Option<String>,
}

fn media_key(source: &CanonicalMediaSource) -> (&str, &str) {
    (&source.service, &source.media_id)
}

impl SurrealTrial {
    /// Filename bounds the candidate scan. An exact alias-resolved path key establishes sharing.
    pub(super) fn records_of_files(&self, stored: &[&str]) -> Result<Vec<FileRecord>, String> {
        let names: BTreeSet<_> = stored
            .iter()
            .map(|path| format!("~{}", file_name_key(path)))
            .collect();
        let rows = self.query(
            r"LET $names = $wanted.map(|$name| string::slice($name, 1));
              SELECT <string>vv_id AS id, media_path, source_uri ?? NULL AS source_uri, thumbnail_path ?? NULL AS thumbnail_path
                FROM library_item WHERE file_status IN ['available', 'delete_pending']
                AND array::last(string::split(string::replace(string::lowercase(media_path ?? ''), '/', '\\'), '\\')) IN $names;",
            json!({"wanted": names}),
        )?;
        serde_json::from_value(
            rows.into_iter()
                .last()
                .ok_or("Missing files in the library")?,
        )
        .map_err(|error| format!("Invalid library files: {error}"))
    }

    fn delete_plan_links(&self, rows: &[FileRecord]) -> Result<LibraryLinks, String> {
        let mut ids = Vec::new();
        let mut media_keys = BTreeSet::new();
        let mut media_ids = BTreeSet::new();
        let mut uris = BTreeSet::new();
        for row in rows {
            ids.push(&row.id);
            let Some(source) = row.source() else { continue };
            media_keys.insert(format!("~{}__{}", source.service, source.media_id));
            media_ids.insert(format!("~{}", source.media_id));
            uris.insert(format!("~{}", source.canonical_url));
            if let Some(uri) = &row.source_uri {
                uris.insert(format!("~{}", uri));
            }
            if source.service == "youtube" {
                uris.insert(format!("~https://youtu.be/{}", source.media_id));
                uris.insert(format!(
                    "~https://www.youtube.com/shorts/{}",
                    source.media_id
                ));
                uris.insert(format!("~https://www.youtube.com/live/{}", source.media_id));
            }
        }
        let result = self.query(PLAN_LINKS, json!({
            "ids": ids, "media_keys": media_keys, "hinted_media_ids": media_ids, "source_uris": uris,
        }))?;
        serde_json::from_value(result.into_iter().last().ok_or("Missing archive links")?)
            .map_err(|error| format!("Invalid archive links: {error}"))
    }

    pub(super) fn verify_delete_plan_links(
        &self,
        confirmed: &LibraryFileDeletePlanFile,
        rows: &[FileRecord],
        aliases: &[RootAliasRecord],
    ) -> Result<(), String> {
        let links = self.delete_plan_links(rows)?;
        let mut current = confirmed.clone();
        let rows: Vec<_> = rows.iter().collect();
        fill_file_links(&mut current, &rows, &links, aliases);
        if current.subscriptions != confirmed.subscriptions
            || current.restorable_item_ids != confirmed.restorable_item_ids
        {
            return Err(
                "The file's subscriptions or restore options changed. Review the deletion again."
                    .into(),
            );
        }
        Ok(())
    }

    /// Read the physical scope and known sizes without writing any availability observations.
    pub fn desktop_library_delete_plan(
        &self,
        paths: &AppPaths,
        item_ids: &[String],
    ) -> Result<LibraryFileDeletePlan, String> {
        let mut seen = HashSet::new();
        let ids: Vec<_> = item_ids
            .iter()
            .map(|id| id.trim())
            .filter(|id| !id.is_empty() && seen.insert(*id))
            .collect();
        let mut plan = LibraryFileDeletePlan {
            requested: ids.len(),
            local: 0,
            network: Vec::new(),
            unknown: Vec::new(),
            shared: Vec::new(),
            files: Vec::new(),
            known_bytes: 0,
        };
        if ids.is_empty() {
            return Ok(plan);
        }
        let aliases = self.alias_records(paths);
        let isolated = self_contained_profile(paths);
        let mut drives = HashMap::new();
        let mut path_key = |path: &str| {
            file_key_with_mapping(&aliases, path, |letter| {
                drives
                    .entry(letter)
                    .or_insert_with(|| mapped_drive(letter))
                    .clone()
            })
        };
        let mut groups = HashMap::new();
        let mut probe_paths = Vec::new();
        let mut same_rows = Vec::new();
        let mut found = HashMap::new();
        for page in ids.chunks(500) {
            let rows = self.query(
                "RETURN SELECT <string>vv_id AS id, media_path, source_uri ?? NULL AS source_uri, thumbnail_path ?? NULL AS thumbnail_path \
                 FROM $ids.map(|$id| type::record('library_item', $id)) WHERE vv_id != NONE;",
                json!({"ids": page}),
            )?;
            let selection: Vec<FileRecord> =
                serde_json::from_value(rows.into_iter().last().ok_or("Missing deletion plan")?)
                    .map_err(|error| format!("Invalid deletion plan: {error}"))?;
            let selected_paths: Vec<_> = selection
                .iter()
                .map(|row| row.media_path.as_str())
                .collect();
            if !selected_paths.is_empty() {
                same_rows.extend(self.records_of_files(&selected_paths)?);
            }
            found.extend(selection.into_iter().map(|row| (row.id.clone(), row)));
        }
        for id in ids {
            let Some(row) = found.remove(id) else {
                plan.unknown.push(id.to_owned());
                continue;
            };
            let resolved = resolve_preview_path(&aliases, &row.media_path);
            let storage = resolved
                .as_ref()
                .map_or(StorageKind::Unknown, |(target, _)| storage_kind(target));
            let storage = match storage {
                StorageKind::Local => {
                    plan.local += 1;
                    LibraryFileDeleteStorage::Local
                }
                StorageKind::Network => {
                    plan.network.push(row.id.clone());
                    LibraryFileDeleteStorage::Network
                }
                StorageKind::Unknown => {
                    plan.unknown.push(row.id.clone());
                    LibraryFileDeleteStorage::Unknown
                }
            };
            let key = path_key(&row.media_path);
            let index = *groups.entry(key.clone()).or_insert_with(|| {
                let index = plan.files.len();
                plan.files.push(LibraryFileDeletePlanFile {
                    path: row.media_path.clone(),
                    path_key: key,
                    storage: LibraryFileDeleteStorage::Unknown,
                    bytes: None,
                    file_identity: None,
                    selected_item_ids: Vec::new(),
                    affected_item_ids: Vec::new(),
                    subscriptions: Vec::new(),
                    restorable_item_ids: Vec::new(),
                    possible_duplicate_paths: Vec::new(),
                });
                index
            });
            let file = &mut plan.files[index];
            file.selected_item_ids.push(row.id);
            if file.storage == LibraryFileDeleteStorage::Unknown
                && storage != LibraryFileDeleteStorage::Unknown
            {
                if let Some((target, alias_source)) = resolved {
                    file.path = target.to_string_lossy().into_owned();
                    file.storage = storage;
                    probe_paths.push((index, target, alias_source, file.path_key.clone()));
                }
            }
        }
        same_rows.sort_by(|left, right| left.id.cmp(&right.id));
        same_rows.dedup_by(|left, right| left.id == right.id);
        let mut affected: BTreeMap<_, Vec<_>> = BTreeMap::new();
        same_rows.retain(|row| groups.contains_key(&path_key(&row.media_path)));
        let links = self.delete_plan_links(&same_rows)?;
        for row in &same_rows {
            if let Some(index) = groups.get(&path_key(&row.media_path)) {
                affected.entry(*index).or_default().push(row);
            }
        }
        for (index, rows) in affected {
            let file = &mut plan.files[index];
            file.affected_item_ids = rows.iter().map(|row| row.id.clone()).collect();
            if rows.iter().any(|row| !seen.contains(row.id.as_str())) {
                plan.shared.extend(file.selected_item_ids.iter().cloned());
            }
            fill_file_links(file, &rows, &links, &aliases);
        }
        let files = probe_file_identities(paths, isolated, probe_paths);
        for (index, identity) in files {
            plan.files[index].bytes = Some(identity.bytes);
            plan.files[index].file_identity = Some(identity.stamp);
            plan.known_bytes = plan.known_bytes.saturating_add(identity.bytes);
        }
        Ok(plan)
    }
}

fn resolve_preview_path(
    aliases: &[RootAliasRecord],
    stored: &str,
) -> Option<(PathBuf, Option<String>)> {
    if stored.trim() != stored
        || stored.contains('\0')
        || !single_absolute_file_path(Path::new(stored))
    {
        return None;
    }
    let plain = plain_windows_path(stored);
    let mapped = (!aliases.is_empty())
        .then(|| mapped_spelling(&plain, mapped_drive))
        .flatten();
    let (target, source) = match delete_alias_resolution(aliases, stored, mapped.as_deref()).ok()? {
        Some((source, target)) => (target, Some(source)),
        None => (stored.to_owned(), None),
    };
    single_absolute_file_path(Path::new(&target)).then(|| (PathBuf::from(target), source))
}

fn fill_file_links(
    file: &mut LibraryFileDeletePlanFile,
    rows: &[&FileRecord],
    links: &LibraryLinks,
    aliases: &[RootAliasRecord],
) {
    let mut keys = BTreeSet::new();
    let mut restorable = BTreeSet::new();
    let mut sources = BTreeSet::new();
    for identity in &links.identities {
        if let Some(id) = identity
            .library_item_id
            .as_deref()
            .filter(|id| rows.iter().any(|row| row.id == *id))
        {
            keys.insert((identity.service.as_str(), identity.media_id.as_str()));
            if identity.service == "youtube" {
                restorable.insert(id);
            }
        }
    }
    for row in rows {
        let Some(source) = row.source() else { continue };
        sources.insert((source.service, source.media_id));
    }
    let hints: Vec<_> = rows
        .iter()
        .filter_map(|row| row.source().map(|source| (row.id.as_str(), source)))
        .collect();
    // The delete reserves unowned sources in selected-then-item order. An identity on another
    // path grants no restore authority here.
    let order = file.selected_item_ids.first().map(String::as_str);
    let mut hints = hints;
    hints.sort_by_key(|(id, _)| (Some(*id) != order, *id));
    for (id, source) in &hints {
        let key = media_key(source);
        if !links.identities.iter().any(|identity| {
            (&*identity.service, &*identity.media_id) == key && identity.library_item_id.is_some()
        }) {
            if keys.insert(key) && source.service == "youtube" {
                restorable.insert(id);
            }
        }
    }
    let mut subscriptions = BTreeMap::new();
    for subscription in links.members.iter().chain(&links.direct) {
        if keys.contains(&(
            subscription.service.as_str(),
            subscription.media_id.as_str(),
        )) || subscription
            .library_item_id
            .as_ref()
            .is_some_and(|id| rows.iter().any(|row| row.id == *id))
        {
            let id = &subscription.id;
            subscriptions.insert(
                id.clone(),
                subscription.name.clone().unwrap_or_else(|| id.clone()),
            );
        }
    }
    file.subscriptions = subscriptions
        .into_iter()
        .map(|(id, name)| LibraryFileDeleteSubscription { id, name })
        .collect();
    file.restorable_item_ids = restorable.into_iter().map(str::to_owned).collect();
    let mut duplicates = BTreeMap::new();
    for candidate in &links.duplicates {
        let Some(source) = candidate
            .source_uri
            .as_deref()
            .and_then(canonical_media_source)
        else {
            continue;
        };
        if !sources.contains(&(source.service, source.media_id)) {
            continue;
        }
        let key = file_key(aliases, &candidate.media_path);
        if key != file.path_key {
            duplicates
                .entry(key)
                .or_insert_with(|| candidate.media_path.clone());
        }
    }
    file.possible_duplicate_paths = duplicates.into_values().collect();
}

/// One bounded batch for all sizes. If a NAS stalls, keep prior observations and let the next
/// confirmation explain which file sizes could be read.
fn probe_file_identities(
    paths: &AppPaths,
    isolated: bool,
    files: Vec<(usize, PathBuf, Option<String>, String)>,
) -> Vec<(usize, identity::FileIdentity)> {
    if files.is_empty() {
        return Vec::new();
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    let results = Arc::new(Mutex::new(Vec::new()));
    let writer = Arc::clone(&results);
    let paths = paths.clone();
    let _ = bounded_storage_inspection(move || {
        for (index, target, alias_source, path_key) in files {
            if Instant::now() >= deadline {
                break;
            }
            let file = if isolated {
                owned_media_target(&paths.base_dir, &target)
                    .and_then(|(path, _)| inspect_row_file(path, None))
            } else {
                let alias_root = alias_source
                    .as_deref()
                    .and_then(|source| crate::root_rebind::active_alias_target(&paths, source));
                inspect_row_file(target, alias_root.as_deref())
            };
            if let Ok(RowFile::Present(path, _)) = file {
                if let Ok(identity) =
                    anchored_file_path(&path, &path_key).and_then(|path| identity::probe(&path))
                {
                    writer.lock().unwrap().push((index, identity));
                }
            }
        }
    });
    let mut results = results.lock().unwrap();
    std::mem::take(&mut *results)
}
