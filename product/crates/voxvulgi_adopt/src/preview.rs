//! The preview (VV-0365-TD-009, TD-010): lists the three folders, reads the lists and the roster,
//! hashes every picture and checks each against the store; writes nothing. Its report is the run
//! record's report; its plan is kept here by run id for the start (VV-0365-TD-049).

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use voxvulgi_kernel::{CancelFlag, ErrorCode, SbError, StorePort};

use crate::claims::{claim_day, claims_json};
use crate::fs::{forbidden_name, Guarded, JobFs};
use crate::job::{JobLayout, Lane};
use crate::lists::{read_list, read_roster_hashed, LedgerName, ListRow, ListStats, RosterAccount};
use crate::rows::{batch_id_of, known_states, KnownState};
use crate::run::Progress;
use crate::{FORMAT, MAX_PICTURES, MAX_SAMPLE_NAMES};

pub struct PreviewInput {
    pub job: JobLayout,
    pub include_unlisted: bool,
    pub same_volume: bool,
    pub data_root: PathBuf,
    pub today_yyyymmdd: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ReportJob {
    pub label: String,
    pub task_id: String,
    pub format: String,
    pub folder_read: String,
    pub used_child: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReportFolder {
    pub lane: Lane,
    /// Relative to the task folder.
    pub folder: String,
    pub files: u64,
    pub pictures: u64,
    pub bytes: u64,
    pub not_pictures: u64,
    pub subfolders_not_read: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ListCounts {
    pub rows: u64,
    pub unreadable_lines: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RosterCounts {
    pub accounts: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ReportLists {
    pub media_items: ListCounts,
    pub sub1080: Option<ListCounts>,
    pub roster: Option<RosterCounts>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PictureCounts {
    /// Picture files in the three folders.
    pub total: u64,
    /// Distinct pictures (by computed hash).
    pub distinct: u64,
    pub listed_equal: u64,
    pub listed_other_hash: u64,
    pub not_listed: u64,
    /// Pictures found in two files or folders.
    pub same_picture_twice: u64,
    pub known: u64,
    pub removed_before: u64,
    pub in_store: u64,
    /// The pictures this run would bring in (new to register; files no list names only with the tick).
    pub to_register: u64,
    pub rejects_hidden: u64,
    pub small: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LaneCounts {
    pub kept: u64,
    pub rejects: u64,
    pub small: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DateCounts {
    pub event_date: u64,
    pub event_date_token: u64,
    pub label: u64,
    pub event_id: u64,
    pub seed: u64,
    pub file_name: u64,
    pub undated: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ByteCounts {
    pub total: u64,
    pub to_link: u64,
    pub to_copy: u64,
}

/// One sample name: the file or list name, the list line (None for a file no list names), the
/// list (`media_items`, `sub1080`, None) and the folder's lane (None when the row names none).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NameLine {
    pub name: String,
    pub line: Option<u64>,
    pub list: Option<&'static str>,
    pub lane: Option<Lane>,
}

impl NameLine {
    fn file(lane: Lane, name: &str) -> NameLine {
        NameLine { name: name.to_owned(), line: None, list: None, lane: Some(lane) }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Samples {
    pub listed_other_hash: Vec<NameLine>,
    pub not_listed: Vec<NameLine>,
    pub listed_missing: Vec<NameLine>,
    pub not_pictures: Vec<NameLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReportAccount {
    pub handle: String,
    pub kind: String,
}

/// The preview's report (interface `sourcebook.adopt.preview`, VV-0365-TD-010 and TD-048).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    pub report_hash: String,
    pub listing_digest: String,
    pub job: ReportJob,
    pub same_disk: bool,
    pub data_folder_disk: String,
    pub folders: Vec<ReportFolder>,
    pub lists: ReportLists,
    pub pictures: PictureCounts,
    pub changed_since_brought_in: u64,
    /// What this run brings in per primary lane (with the unlisted tick applied).
    pub to_register_by_lane: LaneCounts,
    pub listed_missing: LaneCounts,
    pub dates: DateCounts,
    pub bytes: ByteCounts,
    pub estimate_ms: u64,
    pub library_pictures_without_scrape_id: u64,
    pub samples: Samples,
    pub accounts: Vec<ReportAccount>,
    pub elapsed_ms: u64,
}

/// One distinct picture of the plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedPicture {
    /// Sorted, distinct.
    pub lanes: Vec<Lane>,
    /// Every file holding these bytes: (lane, file name), in listing order.
    pub names: Vec<(Lane, String)>,
    pub size: u64,
    /// The computed SHA-256 (the scrape id).
    pub hash: String,
    pub file_type: String,
    /// The list rows naming it: (ledger, line).
    pub rows: Vec<(LedgerName, u64)>,
    pub claims_json: String,
    pub claims_dropped: u32,
    pub claim_day: u32,
    pub claim_day_basis: Option<&'static str>,
    pub listed: bool,
    pub ledger_hash_differs: bool,
    /// The library item of a known hash.
    pub known_item: Option<String>,
    /// Known with its item folded removed: not brought back.
    pub removed: bool,
    /// `<data root>/<3 hex>/<hash>.<type>` already exists.
    pub in_store: bool,
}

/// What a start needs from its preview, kept in memory by run id.
#[derive(Debug, Clone)]
pub struct Plan {
    pub job: JobLayout,
    pub batch_id: String,
    /// Listed pictures (and, when the preview had the tick, files no list names) in listing order.
    pub pictures: Vec<PlannedPicture>,
    /// Pictures no list names (brought in only with the start's tick).
    pub unlisted: Vec<PlannedPicture>,
    pub accounts: Vec<RosterAccount>,
    /// The batch's `lists` value.
    pub lists: Value,
    pub report_hash: String,
    pub listing_digest: String,
    pub same_volume: bool,
    pub data_root: PathBuf,
    pub finished_at_ms: i64,
    /// `to_register` of the report without and with the unlisted tick.
    pub to_register: (u64, u64),
}

/// The image types a picture sniffs to.
pub const PICTURE_TYPES: [&str; 6] = ["jpg", "png", "gif", "webp", "bmp", "tif"];

/// One file of a listed folder.
struct Listed {
    lane: Lane,
    name: String,
    size: u64,
    modified_ms: i64,
}

/// One hashed picture file.
struct PictureFile {
    lane: Lane,
    name: String,
    size: u64,
    hash: String,
    file_type: String,
}

fn cancelled() -> SbError {
    SbError::new(ErrorCode::Cancelled, "The check was stopped; nothing was written.")
}

fn folder_error(lane: Lane, e: std::io::Error) -> SbError {
    SbError::invalid_input(format!("The old job's folder {} cannot be read ({e}); check the folder and try again.", lane.folder()))
}

/// The three folders, one level: every file, and the subfolders counted. A missing rejects or small
/// folder lists nothing; the kept folder must exist.
fn list_folders(fs: &dyn JobFs, job: &JobLayout) -> Result<(Vec<Listed>, Vec<(Lane, u64)>), SbError> {
    let mut files = Vec::new();
    let mut subfolders = Vec::new();
    for (lane, dir) in &job.folders {
        let (entries, folders) = match fs.list_files(dir) {
            Ok(listing) => listing,
            Err(e) if *lane != Lane::Kept && e.kind() == std::io::ErrorKind::NotFound => (Vec::new(), 0),
            Err(e) => return Err(folder_error(*lane, e)),
        };
        subfolders.push((*lane, folders as u64));
        files.extend(entries.into_iter().map(|e| Listed { lane: *lane, name: e.name, size: e.size, modified_ms: e.modified_ms }));
    }
    Ok((files, subfolders))
}

/// A listed file that may be a picture: no leading dot, more than 0 bytes, and not a name that is
/// never opened (`cookie`, `credential`, `token`, `auth`).
fn candidate(file: &Listed) -> bool {
    !file.name.starts_with('.') && file.size > 0 && !forbidden_name(&file.name)
}

fn digest_of(files: &[Listed]) -> String {
    let mut lines: Vec<String> = files.iter().filter(|f| candidate(f)).map(|f| format!("{}\t{}\t{}\t{}\n", f.lane.as_str(), f.name, f.size, f.modified_ms)).collect();
    lines.sort();
    let mut hasher = Sha256::new();
    lines.iter().for_each(|l| hasher.update(l.as_bytes()));
    hex::encode(hasher.finalize())
}

/// SHA-256 over the sorted (lane, name, size, last write time) of every file of the three folders
/// that may be a picture (a fresh listing; nothing opened).
pub fn listing_digest(fs: &dyn JobFs, job: &JobLayout) -> Result<String, SbError> {
    Ok(digest_of(&list_folders(fs, job)?.0))
}

/// Streams one file: its first bytes' type and, for a picture, its SHA-256 (1 MiB buffer, cancel
/// checked between buffers). None for a file that is not a picture.
fn hash_picture(fs: &dyn JobFs, path: &Path, cancel: &CancelFlag) -> Result<Option<(String, String, u64)>, SbError> {
    let mut file = fs.open(path).map_err(|e| SbError::invalid_input(format!("A picture of the old job cannot be read ({e}); check the folder and try again.")))?;
    let mut buffer = vec![0u8; voxvulgi_handoff::BUFFER_BYTES];
    let mut hasher = Sha256::new();
    let (mut total, mut head) = (0u64, Vec::new());
    let picture = |head: &[u8]| PICTURE_TYPES.contains(&voxvulgi_handoff::sniff_type(head, None).as_str());
    loop {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let n = match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(SbError::invalid_input(format!("A picture of the old job cannot be read ({e}); check the folder and try again."))),
        };
        if head.len() < voxvulgi_handoff::SNIFF_BYTES {
            head.extend_from_slice(&buffer[..n.min(voxvulgi_handoff::SNIFF_BYTES - head.len())]);
            if head.len() == voxvulgi_handoff::SNIFF_BYTES && !picture(&head) {
                return Ok(None);
            }
        }
        hasher.update(&buffer[..n]);
        total += n as u64;
    }
    if !picture(&head) {
        return Ok(None);
    }
    let kind = voxvulgi_handoff::sniff_type(&head, None);
    Ok(Some((hex::encode(hasher.finalize()), kind, total)))
}

fn today_of(ms: i64) -> u32 {
    let days = ms.div_euclid(86_400_000);
    // civil from days (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y * 10_000 + m * 100 + d) as u32
}

/// Today as YYYYMMDD (UTC) for epoch milliseconds.
pub fn yyyymmdd(ms: i64) -> u32 {
    today_of(ms)
}

/// The report's hash: SHA-256 of its canonical JSON without `report_hash` and `elapsed_ms`.
pub fn seal_report(report: &mut Report) {
    let mut value = serde_json::to_value(&*report).unwrap_or(Value::Null);
    if let Some(map) = value.as_object_mut() {
        map.remove("report_hash");
        map.remove("elapsed_ms");
    }
    report.report_hash = hex::encode(Sha256::digest(crate::claims::canonical_json(&value).as_bytes()));
}

fn push_sample<T>(list: &mut Vec<T>, item: T) {
    if list.len() < MAX_SAMPLE_NAMES {
        list.push(item);
    }
}

/// Runs the preview; writes nothing (no store row, no journal line, no file).
pub fn run_preview(fs: &dyn JobFs, port: &dyn StorePort, input: &PreviewInput, cancel: &CancelFlag, progress: &mut dyn FnMut(Progress)) -> Result<(Report, Plan), SbError> {
    let started = Instant::now();
    let job = &input.job;
    let guard = Guarded { inner: fs, root: &job.task_dir };
    progress(Progress { phase: "listing", ..Progress::default() });
    let (listed, subfolders) = list_folders(fs, job)?;
    let candidates: Vec<&Listed> = listed.iter().filter(|f| candidate(f)).collect();
    if candidates.len() > MAX_PICTURES {
        return Err(SbError::new(ErrorCode::TooLarge, format!(
            "This old job holds {} files that may be pictures; one bring-in takes at most {MAX_PICTURES}.", candidates.len(),
        )));
    }
    progress(Progress { phase: "lists", ..Progress::default() });
    let (mut rows, media_stats) = read_list(&guard, &job.media_items, LedgerName::MediaItems)?;
    let sub = match &job.sub1080 {
        Some(path) => Some(read_list(&guard, path, LedgerName::Sub1080)?),
        None => None,
    };
    let sub_stats = sub.as_ref().map(|(_, stats)| stats.clone());
    if let Some((sub_rows, _)) = sub {
        rows.extend(sub_rows);
    }
    let roster = match &job.roster {
        Some(path) => Some(read_roster_hashed(&guard, path)?),
        None => None,
    };
    let by_name = {
        let mut map: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, row) in rows.iter().enumerate() {
            if let Some(name) = &row.file_name {
                map.entry(name.to_lowercase()).or_default().push(i);
            }
        }
        map
    };
    let by_sha = {
        let mut map: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, row) in rows.iter().enumerate() {
            if let Some(sha) = &row.sha256 {
                map.entry(sha.as_str()).or_default().push(i);
            }
        }
        map
    };

    // Hash every file that may be a picture, one at a time.
    let mut pictures: Vec<PictureFile> = Vec::new();
    let mut not_pictures: Vec<(Lane, String)> = listed.iter().filter(|f| !candidate(f)).map(|f| (f.lane, f.name.clone())).collect();
    let total = candidates.len() as u64;
    let hashing = Instant::now();
    for (i, file) in candidates.iter().enumerate() {
        let path = job.folders.iter().find(|(l, _)| *l == file.lane).map(|(_, d)| d.join(&file.name)).unwrap_or_default();
        match hash_picture(&guard, &path, cancel)? {
            Some((hash, file_type, size)) => pictures.push(PictureFile { lane: file.lane, name: file.name.clone(), size, hash, file_type }),
            None => not_pictures.push((file.lane, file.name.clone())),
        }
        let done = i as u64 + 1;
        progress(Progress { phase: "hashing", done, total, per_item_ms: hashing.elapsed().as_millis() as u64 / done });
    }

    // Group by content, in listing order (lane kept, rejects, small; names ascending).
    pictures.sort_by(|a, b| (a.lane, &a.name).cmp(&(b.lane, &b.name)));
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<&PictureFile>> = HashMap::new();
    for p in &pictures {
        if !groups.contains_key(&p.hash) {
            order.push(p.hash.clone());
        }
        groups.entry(p.hash.clone()).or_default().push(p);
    }
    let known = known_states(port, &order)?;
    let today = input.today_yyyymmdd;
    let batch_id = batch_id_of(media_stats.task_id.as_deref().unwrap_or(&job.task_id));
    let mut report = Report::default();
    let mut planned: Vec<PlannedPicture> = Vec::new();
    let mut unlisted: Vec<PlannedPicture> = Vec::new();
    let mut claimed_by_differing: Vec<String> = Vec::new();
    for hash in &order {
        let files = &groups[hash];
        let mut row_ids: Vec<usize> = files.iter().flat_map(|f| by_name.get(&f.name.to_lowercase()).cloned().unwrap_or_default()).collect();
        let named: Vec<usize> = row_ids.clone();
        row_ids.extend(by_sha.get(hash.as_str()).cloned().unwrap_or_default());
        row_ids.sort_by_key(|i| (rows[*i].ledger, rows[*i].line));
        row_ids.dedup();
        let claimed: Vec<&str> = named.iter().filter_map(|i| rows[*i].sha256.as_deref()).collect();
        let differs = !claimed.is_empty() && !claimed.contains(&hash.as_str());
        if differs {
            claimed_by_differing.extend(claimed.iter().map(|s| (*s).to_owned()));
        }
        let picked: Vec<&ListRow> = row_ids.iter().map(|i| &rows[*i]).collect();
        let (claims_json, claims_dropped) = claims_json(&picked);
        let (claim_day, claim_day_basis) = claim_day(&picked, today);
        let mut lanes: Vec<Lane> = files.iter().map(|f| f.lane).collect();
        lanes.sort();
        lanes.dedup();
        let state = known.get(hash);
        let file_type = files[0].file_type.clone();
        let in_store = voxvulgi_handoff::filing::resolve(&input.data_root, &hash, &file_type)
            .map_err(|e| SbError::invalid_input(format!("Cannot inspect the Sourcebook picture home ({e}).")))?.is_file();
        let picture = PlannedPicture {
            lanes, names: files.iter().map(|f| (f.lane, f.name.clone())).collect(), size: files[0].size, hash: hash.clone(), file_type,
            rows: picked.iter().map(|r| (r.ledger, r.line)).collect(), claims_json, claims_dropped, claim_day, claim_day_basis,
            listed: !row_ids.is_empty(), ledger_hash_differs: differs,
            known_item: match state { Some(KnownState::Item(id)) => Some(id.clone()), _ => None },
            removed: state == Some(&KnownState::Removed), in_store,
        };
        let counts = &mut report.pictures;
        counts.total += files.len() as u64;
        counts.distinct += 1;
        counts.same_picture_twice += u64::from(files.len() > 1);
        if differs {
            counts.listed_other_hash += 1;
            if let (Some(f), Some(r)) = (files.first(), named.first().map(|i| &rows[*i])) {
                push_sample(&mut report.samples.listed_other_hash, NameLine { name: f.name.clone(), line: Some(r.line), list: Some(r.ledger.as_str()), lane: Some(f.lane) });
            }
        } else if picture.listed {
            counts.listed_equal += 1;
        } else {
            counts.not_listed += 1;
            files.iter().for_each(|f| push_sample(&mut report.samples.not_listed, NameLine::file(f.lane, &f.name)));
        }
        if picture.listed { planned.push(picture) } else { unlisted.push(picture) }
    }

    // Rows naming a file in one of the three folders that none of them holds.
    let names_anywhere: HashSet<String> = listed.iter().map(|f| f.name.to_lowercase()).collect();
    for row in &rows {
        let (Some(lane), Some(name)) = (row.lane, &row.file_name) else { continue };
        let found_by_hash = row.sha256.as_deref().is_some_and(|s| groups.contains_key(s));
        if names_anywhere.contains(&name.to_lowercase()) || found_by_hash {
            continue;
        }
        match lane {
            Lane::Kept => report.listed_missing.kept += 1,
            Lane::Rejects => report.listed_missing.rejects += 1,
            Lane::Small => report.listed_missing.small += 1,
        }
        push_sample(&mut report.samples.listed_missing, NameLine { name: name.clone(), line: Some(row.line), list: Some(row.ledger.as_str()), lane: Some(lane) });
    }
    not_pictures.iter().for_each(|(lane, name)| push_sample(&mut report.samples.not_pictures, NameLine::file(*lane, name)));

    // Pictures changed since an earlier bring-in of this batch: a row's claimed hash was captured
    // but the file's bytes now hash otherwise.
    claimed_by_differing.sort();
    claimed_by_differing.dedup();
    report.changed_since_brought_in = captured_scrape_ids(port, &batch_id, &claimed_by_differing)?;

    // Counts over what a start would bring in.
    let bring: Vec<&PlannedPicture> = planned.iter().chain(unlisted.iter().filter(|_| input.include_unlisted)).collect();
    let new = |p: &&PlannedPicture| p.known_item.is_none() && !p.removed;
    for p in &bring {
        let counts = &mut report.pictures;
        if p.removed {
            counts.removed_before += 1;
            continue;
        }
        counts.known += u64::from(p.known_item.is_some());
        counts.in_store += u64::from(p.in_store && p.known_item.is_none());
        counts.rejects_hidden += u64::from(p.lanes.contains(&Lane::Rejects));
        counts.small += u64::from(p.lanes == [Lane::Small]);
        let dates = &mut report.dates;
        match p.claim_day_basis {
            Some("event_date") => dates.event_date += 1,
            Some("event_date_token") => dates.event_date_token += 1,
            Some("label") => dates.label += 1,
            Some("event_id") => dates.event_id += 1,
            Some("seed") => dates.seed += 1,
            Some("file_name") => dates.file_name += 1,
            _ => dates.undated += 1,
        }
    }
    let to_register = |with_unlisted: bool| planned.iter().chain(unlisted.iter().filter(|_| with_unlisted)).filter(new).count() as u64;
    report.pictures.to_register = to_register(input.include_unlisted);
    for p in bring.iter().copied().filter(|p| new(&p)) {
        match crate::run::primary_lane(&p.lanes) {
            Lane::Kept => report.to_register_by_lane.kept += 1,
            Lane::Rejects => report.to_register_by_lane.rejects += 1,
            Lane::Small => report.to_register_by_lane.small += 1,
        }
    }
    let to_bytes: u64 = bring.iter().copied().filter(|p| new(&p)).map(|p| p.size).sum();
    report.bytes = ByteCounts {
        total: pictures.iter().map(|p| p.size).sum(),
        to_link: if input.same_volume { to_bytes } else { 0 },
        to_copy: if input.same_volume { 0 } else { to_bytes },
    };
    report.estimate_ms = report.pictures.to_register * crate::ESTIMATE_MS_PER_PICTURE;

    for lane in Lane::ALL.iter() {
        let in_lane: Vec<&Listed> = listed.iter().filter(|f| f.lane == *lane).collect();
        let lane_pictures: Vec<&PictureFile> = pictures.iter().filter(|p| p.lane == *lane).collect();
        report.folders.push(ReportFolder {
            lane: *lane, folder: lane.folder().to_owned(), files: in_lane.len() as u64, pictures: lane_pictures.len() as u64,
            bytes: lane_pictures.iter().map(|p| p.size).sum(), not_pictures: not_pictures.iter().filter(|(l, _)| l == lane).count() as u64,
            subfolders_not_read: subfolders.iter().find(|(l, _)| l == lane).map(|(_, n)| *n).unwrap_or(0),
        });
    }
    let list_counts = |s: &ListStats| ListCounts { rows: s.rows, unreadable_lines: s.unreadable_lines, sha256: s.sha256.clone() };
    report.lists = ReportLists {
        media_items: list_counts(&media_stats),
        sub1080: sub_stats.as_ref().map(list_counts),
        roster: roster.as_ref().map(|(accounts, _)| RosterCounts { accounts: accounts.len() as u64 }),
    };
    let accounts: Vec<RosterAccount> = roster.as_ref().map(|(a, _)| a.clone()).unwrap_or_default();
    report.accounts = accounts.iter().map(|a| ReportAccount { handle: a.handle.clone(), kind: a.kind.clone() }).collect();
    let label = job.task_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    report.job = ReportJob {
        label: label.clone(), task_id: media_stats.task_id.clone().unwrap_or_else(|| job.task_id.clone()), format: FORMAT.to_owned(),
        folder_read: job.task_dir.to_string_lossy().into_owned(), used_child: job.used_child,
    };
    report.same_disk = input.same_volume;
    report.listing_digest = digest_of(&listed);
    let lists = json!({
        "media_items": {"sha256": media_stats.sha256, "rows": media_stats.rows},
        "sub1080": sub_stats.as_ref().map(|s| json!({"sha256": s.sha256, "rows": s.rows})),
        "roster": roster.as_ref().map(|(a, sha)| json!({"sha256": sha, "accounts": a.len(), "handles": a.iter().take(MAX_SAMPLE_NAMES).map(|x| json!({"handle": plain_word(&x.handle), "kind": plain_word(&x.kind)})).collect::<Vec<_>>()})),
    });
    report.elapsed_ms = started.elapsed().as_millis() as u64;
    seal_report(&mut report);
    let to_register_pair = (to_register(false), to_register(true));
    let plan = Plan {
        job: job.clone(), batch_id, pictures: planned, unlisted, accounts, lists, report_hash: report.report_hash.clone(),
        listing_digest: report.listing_digest.clone(), same_volume: input.same_volume, data_root: input.data_root.clone(), finished_at_ms: 0,
        to_register: to_register_pair,
    };
    Ok((report, plan))
}

/// Text kept in the batch's lists without the characters that let the store read it as a
/// datetime, record id or uuid (`-`, `:`), each replaced by `_`.
pub fn plain_word(text: &str) -> String {
    text.chars().map(|c| if c == '-' || c == ':' { '_' } else { c }).collect()
}

/// How many of `scrape_ids` this batch captured (idx_sb_capture_scrape).
fn captured_scrape_ids(port: &dyn StorePort, batch_id: &str, scrape_ids: &[String]) -> Result<u64, SbError> {
    let mut count = 0;
    for chunk in scrape_ids.chunks(crate::rows::READ_CHUNK) {
        count += voxvulgi_kernel::store_ext::count_of(port, "SELECT count() FROM sb_capture WHERE scrape_id IN $ids AND batch_id = $batch GROUP ALL;", json!({"ids": chunk, "batch": batch_id}))?;
    }
    Ok(count)
}

/// The plans of finished previews by run id: the newest 20, each approvable for 60 minutes.
fn plan_store() -> &'static Mutex<VecDeque<(String, Arc<Plan>)>> {
    static PLANS: OnceLock<Mutex<VecDeque<(String, Arc<Plan>)>>> = OnceLock::new();
    PLANS.get_or_init(|| Mutex::new(VecDeque::new()))
}

/// Keeps a finished preview's plan under its run id (the newest 20 stay).
pub fn keep_plan(run_id: &str, plan: Plan) {
    if let Ok(mut plans) = plan_store().lock() {
        plans.retain(|(id, _)| id != run_id);
        plans.push_back((run_id.to_owned(), Arc::new(plan)));
        while plans.len() > crate::commands::KEEP_PLANS {
            plans.pop_front();
        }
    }
}

/// The kept plan of a finished preview run.
pub fn kept_plan(run_id: &str) -> Option<Arc<Plan>> {
    plan_store().lock().ok()?.iter().find(|(id, _)| id == run_id).map(|(_, plan)| Arc::clone(plan))
}
