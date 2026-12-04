//! The Facial folder (lead decisions facial-input, facial-folder-id, facial-placement;
//! VV-0364-TD-022 to TD-025): the pictures of the gallery's current view, walked server-side to
//! the end, hashed where they have no scrape id, placed into `<data root>/handoff/<folder id>/` as
//! `<scrape id>.<type>` by hard link or copy, with the placement list written once next to it.
//! No name carries a person, event, date, place, source or job (O3).

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Instant;

use serde::Serialize;
use serde_json::{json, Value};
use voxvulgi_handoff::{create_folder, folder_id, sha256_file, How, ListedPicture, Placed, Placer, PlacementList};
use voxvulgi_kernel::{now_ms, ErrorCode, OperationId, SbError};
use voxvulgi_restore::write_hashes;
use voxvulgi_sourcebook::bulk::Progress;

use crate::gallery::view_pictures;
use crate::journal_service::{data_root, display};
use crate::restore_host::{saves_on, with_env};
use crate::runs::{self, Finished, RunCtx};
use crate::{canonical_sha256, Host};

/// Facial's identity_dedup cap.
pub(crate) const MAX_PICTURES: usize = 20_000;
/// The fixed infrastructure root of Facial folders (VV-0364-TD-023).
pub(crate) const HANDOFF_FOLDER: &str = "handoff";

/// (view, query and favourites stay parsed for the WP-0364 input test; the walk takes `request`.)
#[allow(dead_code)]
struct ViewInput {
    view: String,
    query: Option<String>,
    favourites: Vec<String>,
    /// WP-0360: the request itself, with its tag and album filters (VV-0360-TD-025).
    request: Value,
}

fn parse(input: &Value) -> Result<ViewInput, SbError> {
    let view = input.get("view").and_then(Value::as_str).unwrap_or("all").to_owned();
    if view == "hidden" {
        return Err(SbError::invalid_input("Hidden pictures are not sent to Facial."));
    }
    if !matches!(view.as_str(), "all" | "pictures" | "favourites") {
        return Err(SbError::invalid_input("Send view as all, pictures or favourites."));
    }
    let query = input.get("query").and_then(Value::as_str).map(str::trim).filter(|q| !q.is_empty()).map(str::to_owned);
    let favourites = input.get("favourite_ids").and_then(Value::as_array)
        .map(|ids| ids.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
    crate::gallery::request(input)?;
    Ok(ViewInput { view, query, favourites, request: input.clone() })
}

type Members = (Vec<(String, String, Option<String>)>, u64);

fn members(host: &Host, input: &ViewInput) -> Result<Members, SbError> {
    view_pictures(host, &input.request, MAX_PICTURES)
}

/// `sourcebook.facial.preview`.
pub(crate) fn preview(host: &Host, input: &Value) -> Result<Value, SbError> {
    let started = Instant::now();
    let (pictures, videos) = members(host, &parse(input)?)?;
    let need_hashing = pictures.iter().filter(|(_, _, hash)| hash.is_none()).count();
    let over_limit = pictures.len() > MAX_PICTURES;
    let id = (!over_limit && need_hashing == 0 && !pictures.is_empty())
        .then(|| folder_id(&pictures.iter().filter_map(|(_, _, h)| h.clone()).collect::<Vec<_>>()));
    Ok(json!({
        "pictures": pictures.len(), "videos_left_out": videos, "need_hashing": need_hashing,
        "over_limit": over_limit, "folder_id": id, "elapsed_ms": started.elapsed().as_millis() as u64,
    }))
}

#[derive(Debug, Default, Serialize)]
pub(crate) struct FacialReport {
    pub folder_id: String,
    pub folder_path: String,
    pub pictures: u64,
    pub placed_now: u64,
    pub already: u64,
    pub linked: u64,
    pub copied: u64,
    pub conflicts: u64,
    pub removed_since: u64,
    pub same_picture_twice: u64,
    pub videos_left_out: u64,
    pub unreadable: u64,
    pub bytes_copied: u64,
}

/// `sourcebook.facial.make` (a background run).
pub(crate) fn make(host: &Host, input: &Value, operation: &OperationId) -> Result<Value, SbError> {
    let view = parse(input)?;
    let verify = input.get("verify").and_then(Value::as_bool).unwrap_or(false);
    saves_on(host)?;
    runs::start(host, operation.as_str().to_owned(), "facial", canonical_sha256(input), move |host: &Host, ctx: &RunCtx| {
        build(host, &view, verify, ctx).map(|report| Finished {
            counts: json!({"pictures": report.pictures, "linked": report.linked, "copied": report.copied, "already": report.already,
                "conflicts": report.conflicts, "removed_since": report.removed_since}),
            report: json!(report),
        }).map_err(|error| (error, Value::Null))
    })
}

fn build(host: &Host, view: &ViewInput, verify: bool, ctx: &RunCtx) -> Result<FacialReport, SbError> {
    ctx.progress(Progress { phase: "walk", done: 0, total: 0 });
    let (mut pictures, videos) = members(host, view)?;
    if pictures.len() > MAX_PICTURES {
        return Err(SbError::invalid_input("Narrow the view with Find or Favourites; Facial takes at most 20000 pictures."));
    }
    let mut report = FacialReport { videos_left_out: videos, ..FacialReport::default() };
    // Scrape ids for pictures that have none (no lock held while reading), then item.hash lines.
    let missing: Vec<usize> = (0..pictures.len()).filter(|&i| pictures[i].2.is_none()).collect();
    let mut new_hashes = Vec::new();
    for (done, i) in missing.iter().copied().enumerate() {
        if ctx.cancel.is_cancelled() {
            return Err(SbError::new(ErrorCode::Cancelled, "The Facial folder was cancelled before any picture was placed."));
        }
        ctx.progress(Progress { phase: "hash", done: done as u64, total: missing.len() as u64 });
        match sha256_file(Path::new(&pictures[i].1), &|| ctx.cancel.is_cancelled()) {
            Ok((hash, _)) => {
                new_hashes.push((pictures[i].0.clone(), hash.clone()));
                pictures[i].2 = Some(hash);
            }
            Err(_) => report.unreadable += 1,
        }
    }
    with_env(host, |env| write_hashes(env, "sourcebook.facial.make", &new_hashes, &ctx.cancel))?;
    pictures.retain(|(_, _, hash)| hash.is_some());
    let ids: Vec<String> = pictures.iter().filter_map(|(_, _, h)| h.clone()).collect();
    report.folder_id = folder_id(&ids);
    let root = data_root(&host.paths).join(HANDOFF_FOLDER);
    std::fs::create_dir_all(&root).map_err(|e| SbError::invalid_input(format!("The Facial folder could not be made ({e}).")))?;
    let folder = create_folder(&root, &report.folder_id).map_err(|e| SbError::invalid_input(format!("The Facial folder could not be made ({e}).")))?;
    report.folder_path = display(&folder);
    report.pictures = BTreeSet::<&String>::from_iter(&ids).len() as u64;
    let list = PlacementList::read(&root, &report.folder_id).ok().flatten();
    let placer = Placer::new();
    let mut seen = BTreeSet::new();
    let mut listed: Vec<ListedPicture> = Vec::new();
    let mut changed = Vec::new();
    let mut cancelled = false;
    for (done, (item_id, path, hash)) in pictures.iter().enumerate() {
        if ctx.cancel.is_cancelled() {
            cancelled = true;
            break;
        }
        ctx.progress(Progress { phase: "place", done: done as u64, total: pictures.len() as u64 });
        let source = Path::new(path);
        match placer.place_listed(source, &folder, hash.as_deref(), verify, list.as_ref()) {
            Placed::Placed { scrape_id, file_type, bytes, how } => {
                report.placed_now += 1;
                match how {
                    How::Link => report.linked += 1,
                    How::Copy => {
                        report.copied += 1;
                        report.bytes_copied += bytes;
                    }
                }
                if hash.as_deref() != Some(scrape_id.as_str()) {
                    // The file changed since it was hashed: its scrape id is the placed bytes'.
                    changed.push((item_id.clone(), scrape_id.clone()));
                }
                seen.insert(scrape_id.clone());
                listed.push(ListedPicture { scrape_id, file_type, bytes, how });
            }
            Placed::AlreadyThere { scrape_id } => {
                if !seen.insert(scrape_id.clone()) {
                    report.same_picture_twice += 1;
                } else {
                    report.already += 1;
                    if let Some(found) = listed_existing(&folder, &scrape_id, source) {
                        listed.push(found);
                    }
                }
            }
            Placed::Conflict { .. } => report.conflicts += 1,
            Placed::RemovedSince { .. } => report.removed_since += 1,
            Placed::Unreadable { .. } => report.unreadable += 1,
        }
    }
    with_env(host, |env| write_hashes(env, "sourcebook.facial.make", &changed, &ctx.cancel))?;
    if !cancelled && list.is_none() {
        let placement = PlacementList { v: 1, folder_id: report.folder_id.clone(), made_at_ms: now_ms(), pictures: listed };
        let _ = placement.write_once(&root);
    }
    host.emit("sourcebook_facial", json!({
        "pictures": report.pictures, "linked": report.linked, "copied": report.copied, "already": report.already,
        "conflicts": report.conflicts, "removed_since": report.removed_since,
    }), "info");
    Ok(report)
}

/// A picture already in the folder, for the first placement list (how: link when on the source's
/// volume, as the placer would have made it).
fn listed_existing(folder: &Path, scrape_id: &str, source: &Path) -> Option<ListedPicture> {
    let entry = std::fs::read_dir(folder).ok()?.flatten().find(|e| {
        e.file_name().to_string_lossy().split_once('.').is_some_and(|(stem, ext)| stem == scrape_id && ext != "part")
    })?;
    let name = entry.file_name().to_string_lossy().into_owned();
    let file_type = name.split_once('.')?.1.to_owned();
    let bytes = entry.metadata().ok()?.len();
    let how = if voxvulgi_journal::same_volume(folder, source) { How::Link } else { How::Copy };
    Some(ListedPicture { scrape_id: scrape_id.to_owned(), file_type, bytes, how })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0364_facial_input_rules() {
        assert_eq!(parse(&json!({"view": "hidden"})).err().unwrap().message, "Hidden pictures are not sent to Facial.");
        assert!(parse(&json!({"view": "videos"})).is_err());
        let input = parse(&json!({"view": "favourites", "query": "  x ", "favourite_ids": ["a", "b"]})).unwrap();
        assert_eq!((input.view.as_str(), input.query.as_deref(), input.favourites.len()), ("favourites", Some("x"), 2));
        assert_eq!(MAX_PICTURES, 20_000);
        // WP-0360: the filters travel with the request and are checked.
        let t = "0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4";
        let input = parse(&json!({"view": "pictures", "tag_ids": [t], "album_id": t})).unwrap();
        assert_eq!(input.request["tag_ids"][0], t);
        assert!(parse(&json!({"view": "pictures", "tag_ids": ["x"]})).is_err());
        assert_eq!(HANDOFF_FOLDER, "handoff");
    }
}
