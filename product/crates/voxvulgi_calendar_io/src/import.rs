//! Events from an old job (VV-0362-TD-017 to TD-021; lead decision job-import): the two lists read
//! through `voxvulgi_adopt::JobFs` and [`job_allowed_open`] only, the preview report (writes
//! nothing) and the import run (chunks of 50 events; the import record once at the end). Moved from
//! `voxvulgi_calendar` by decision mt02-split; only the crate path changed.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use voxvulgi_adopt::fs::forbidden_name;
use voxvulgi_adopt::JobFs;
use voxvulgi_kernel::when::{bounds, DayBounds, Precision, When};
use voxvulgi_kernel::{CancelFlag, EntryKind, ErrorCode, SbError, StorePort};

use voxvulgi_calendar::saves::ChunkWriter;
use voxvulgi_calendar::plans::{empty_event, plan_event_origin, plan_event_parts, plan_import_record, EventPart};
use voxvulgi_calendar::rows::{event_id_of, event_map, import_id_of, import_rows, list_json, origin_rows, EventRow, ImportRow, OriginRow};
use voxvulgi_calendar::{CalendarHost, Progress, RunCtx, CHUNK_EVENTS, IMPORT_MAX_ROWS, MAX_LIST_LINE, MAX_NAME_CHARS, MAX_OTHER_NAMES, MAX_OTHER_NAME_CHARS, MAX_PLACE_CHARS, MAX_RAW_JSON, MAX_RAW_STRING};

/// event_type to kind (every other type is `other`).
pub const KIND_TABLE: &[(&str, &str)] = &[
    ("fansign", "fansign"), ("music_show_performance", "music_show"), ("airport", "airport"), ("university_festival", "festival"),
    ("fanmeeting", "fan_meeting"), ("unlabeled_photo_cluster", "pictures"), ("sns_or_event_from_caption", "social_post"), ("public_sns", "social_post"), ("brand_event", "brand_event"),
];

/// The registry list's relative path.
pub const REGISTRY_PATH: &str = "assistant_workspace/notes/event_registry.jsonl";
const INDEX_SUFFIX: &str = ".public_event_index.jsonl";
/// The name of an event with no title.
pub const UNNAMED: &str = "Pictures from fan accounts";

fn parts_of(root: &Path, path: &Path) -> Option<Vec<String>> {
    path.strip_prefix(root).ok()?.components().map(|c| match c {
        Component::Normal(p) => Some(p.to_string_lossy().into_owned()),
        _ => None,
    }).collect()
}

/// True only for `assistant_workspace/notes/event_registry.jsonl` and `logs/*.public_event_index.jsonl`
/// under `root`, never a name holding cookie, credential, token or auth.
pub fn job_allowed_open(root: &Path, path: &Path) -> bool {
    let Some(parts) = parts_of(root, path) else { return false };
    let Some(name) = parts.last() else { return false };
    if forbidden_name(name) {
        return false;
    }
    match parts.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["assistant_workspace", "notes", "event_registry.jsonl"] => true,
        ["logs", file] => file.ends_with(INDEX_SUFFIX) && file.len() > INDEX_SUFFIX.len(),
        _ => false,
    }
}

/// One registry row mapped to an event (its id needs the task id: [`voxvulgi_calendar::rows::event_id_of`]).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MappedEvent {
    pub old_event_id: String,
    pub line: u64,
    pub name: String,
    pub other_names: Vec<String>,
    pub kind: String,
    pub start: When,
    pub end: Option<When>,
    pub bounds: DayBounds,
    pub venue: Option<String>,
    pub city: Option<String>,
    /// `authority`, `caption` or `unlabelled`.
    pub label_basis: String,
    pub folded: bool,
    /// The registry row, then folded index rows.
    pub raw: Vec<Value>,
}

/// Why a registry row is not an event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum SkipReason {
    NoId,
    NoDate,
    BadDate(String),
}

fn text(row: &Value, field: &str) -> Option<String> {
    row.get(field).and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned)
}

fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max { text.to_owned() } else { text.chars().take(max - 1).chain(['…']).collect() }
}

fn date_when(value: &str) -> Result<When, SkipReason> {
    let precision = match value.len() {
        7 => Precision::Month,
        10 => Precision::Date,
        _ => return Err(SkipReason::BadDate(value.to_owned())),
    };
    let w = When::new(value, precision);
    bounds(&w, None).map(|_| w).map_err(|_| SkipReason::BadDate(value.to_owned()))
}

/// Maps one registry row (decision job-import).
pub fn map_registry_row(row: &Value, line: u64) -> Result<MappedEvent, SkipReason> {
    let old_event_id = text(row, "event_id").ok_or(SkipReason::NoId)?;
    let start_text = text(row, "date_start").ok_or(SkipReason::NoDate)?;
    let mut start = date_when(&start_text)?;
    let end = match text(row, "date_end").filter(|e| *e != start_text) {
        Some(e) => {
            start.precision = Precision::Range;
            Some(date_when(&e)?)
        }
        None => None,
    };
    let b = bounds(&start, end.as_ref()).map_err(|_| SkipReason::BadDate(start_text.clone()))?;
    let (title_en, title_kr) = (text(row, "title_en"), text(row, "title_kr"));
    let name = cut(title_en.as_deref().or(title_kr.as_deref()).unwrap_or(UNNAMED), MAX_NAME_CHARS);
    let other_names = match (&title_en, &title_kr) {
        (Some(_), Some(kr)) => vec![cut(kr, MAX_OTHER_NAME_CHARS)],
        _ => Vec::new(),
    };
    let event_type = text(row, "event_type").unwrap_or_default();
    let kind = KIND_TABLE.iter().find(|(t, _)| *t == event_type).map_or("other", |(_, k)| k).to_owned();
    let label_basis = match text(row, "label_source").as_deref() {
        Some("authority") => "authority",
        Some("caption") => "caption",
        _ => "unlabelled",
    };
    let folded = text(row, "label_status").as_deref() == Some("needs_label") || label_basis == "unlabelled";
    Ok(MappedEvent {
        old_event_id, line, name, other_names, kind, start, end, bounds: b,
        venue: text(row, "venue").map(|v| cut(&v, MAX_PLACE_CHARS)), city: text(row, "city").map(|v| cut(&v, MAX_PLACE_CHARS)),
        label_basis: label_basis.to_owned(), folded, raw: vec![row.clone()],
    })
}

/// The raw rows as one JSON text `[...]` (strings over 2,048 characters cut with "…", at most
/// 32 KiB; later rows dropped to fit) and whether anything was cut.
pub fn raw_text(rows: &[Value]) -> (String, bool) {
    fn cut_strings(v: &mut Value) -> bool {
        match v {
            Value::String(s) if s.chars().count() > MAX_RAW_STRING => {
                *s = cut(s, MAX_RAW_STRING);
                true
            }
            Value::Array(items) => items.iter_mut().fold(false, |a, v| cut_strings(v) | a),
            Value::Object(map) => map.values_mut().fold(false, |a, v| cut_strings(v) | a),
            _ => false,
        }
    }
    let mut kept: Vec<Value> = Vec::new();
    let mut truncated = false;
    for row in rows {
        let mut row = row.clone();
        truncated |= cut_strings(&mut row);
        kept.push(row);
        if voxvulgi_adopt::canonical_json(&Value::Array(kept.clone())).len() > MAX_RAW_JSON {
            kept.pop();
            truncated = true;
            break;
        }
    }
    (voxvulgi_adopt::canonical_json(&Value::Array(kept)), truncated)
}

/// The preview input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportInput {
    /// The task folder or its parent holding exactly one `task_*` folder.
    pub job_root: PathBuf,
    pub subject_id: Option<String>,
    pub app_data: PathBuf,
    pub data_root: PathBuf,
}

/// One list file's facts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct FileFacts {
    pub name: String,
    pub rows: u64,
    pub unreadable_lines: u64,
    pub sha256: String,
}

/// The preview report (`sourcebook.run.status` result `report`).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ImportReport {
    pub report_hash: String,
    pub job: Value,
    pub files: Vec<FileFacts>,
    pub registry: Value,
    pub index: Value,
    pub subject: Value,
    pub samples: Value,
    pub elapsed_ms: u64,
}

/// What an approved start brings in.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImportPlan {
    pub report_hash: String,
    pub task_dir: PathBuf,
    pub task_id: String,
    pub label: String,
    pub files: Vec<FileFacts>,
    pub events: Vec<MappedEvent>,
    pub rows_without_event: Vec<Value>,
    pub subject_id: Option<String>,
    pub finished_at_ms: i64,
}

fn refuse(message: &str) -> SbError {
    SbError::invalid_input(message)
}

fn inside(path: &Path, root: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('\\', "/").to_ascii_lowercase().trim_end_matches('/').to_owned();
    let (p, r) = (norm(path), norm(root));
    !r.is_empty() && (p == r || p.starts_with(&format!("{r}/")))
}

/// The task folder of the chosen folder (it, or its one `task_*` child holding the registry).
pub fn resolve_task(fs: &dyn JobFs, chosen: &Path, app_data: &Path, data_root: &Path) -> Result<PathBuf, SbError> {
    let text = chosen.to_string_lossy();
    if text.trim().is_empty() || !chosen.is_absolute() {
        return Err(refuse("Choose the full path of the old job's folder."));
    }
    if text.starts_with(r"\\") || text.starts_with("//") {
        return Err(refuse("Choose a folder on a local disk; network paths are not read."));
    }
    if chosen.parent().is_none() {
        return Err(refuse("Choose the old job's folder, not a whole disk."));
    }
    if inside(chosen, app_data) || inside(chosen, data_root) {
        return Err(refuse("Choose the old job's folder; VoxVulgi's own folders are not read."));
    }
    let has_registry = |dir: &Path| fs.list_files(&dir.join("assistant_workspace").join("notes")).is_ok_and(|(files, _)| files.iter().any(|f| f.name == "event_registry.jsonl"));
    if has_registry(chosen) {
        return Ok(chosen.to_path_buf());
    }
    if fs.list_files(chosen).is_err() {
        return Err(refuse("That folder does not exist or cannot be read; choose the old job's folder."));
    }
    let children: Vec<String> = fs.list_dirs(chosen).unwrap_or_default().into_iter().filter(|n| n.starts_with("task_") && has_registry(&chosen.join(n))).collect();
    match children.as_slice() {
        [one] => Ok(chosen.join(one)),
        [] => Err(refuse("This folder is not an old job with events: it has no assistant_workspace/notes/event_registry.jsonl.")),
        _ => Err(refuse("This folder holds more than one job; choose one task folder.")),
    }
}

/// One list read through the guard: (rows with their line numbers, facts, unreadable line numbers).
fn read_list(fs: &dyn JobFs, task_dir: &Path, path: &Path, cancel: &CancelFlag) -> Result<(Vec<(u64, Value)>, FileFacts, Vec<u64>), SbError> {
    if !job_allowed_open(task_dir, path) {
        return Err(SbError::new(ErrorCode::NotPermitted, "This file is outside the old job's event lists and is not opened."));
    }
    let file = fs.open(path).map_err(|e| refuse(&format!("The old job's event list cannot be read ({e}).")))?;
    let mut reader = BufReader::new(file);
    let (mut hasher, mut rows, mut bad, mut line, mut buf) = (Sha256::new(), Vec::new(), Vec::new(), 0u64, Vec::new());
    loop {
        if cancel.is_cancelled() {
            return Err(SbError::new(ErrorCode::Cancelled, "The check was cancelled; check again."));
        }
        buf.clear();
        if reader.read_until(b'\n', &mut buf).map_err(|e| refuse(&format!("The old job's event list cannot be read ({e}).")))? == 0 {
            break;
        }
        hasher.update(&buf);
        line += 1;
        if buf.iter().all(|b| b.is_ascii_whitespace()) {
            continue;
        }
        match (buf.len() <= MAX_LIST_LINE).then(|| serde_json::from_slice::<Value>(&buf).ok()).flatten().filter(Value::is_object) {
            Some(v) if rows.len() < IMPORT_MAX_ROWS => rows.push((line, v)),
            _ => bad.push(line),
        }
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let facts = FileFacts { name, rows: rows.len() as u64, unreadable_lines: bad.len() as u64, sha256: hex::encode(hasher.finalize()) };
    Ok((rows, facts, bad))
}

fn index_path(fs: &dyn JobFs, task_dir: &Path) -> Option<PathBuf> {
    let (files, _) = fs.list_files(&task_dir.join("logs")).ok()?;
    let found: Vec<&str> = files.iter().map(|f| f.name.as_str()).filter(|n| n.ends_with(INDEX_SUFFIX) && !forbidden_name(n)).collect();
    (found.len() == 1).then(|| task_dir.join("logs").join(found[0]))
}

/// The SHA-256 of the two lists now (the registry's, then the index's when there is one).
pub fn list_hashes(fs: &dyn JobFs, task_dir: &Path) -> Result<Vec<String>, SbError> {
    let cancel = CancelFlag::new();
    let mut out = vec![read_list(fs, task_dir, &task_dir.join("assistant_workspace").join("notes").join("event_registry.jsonl"), &cancel)?.1.sha256];
    if let Some(index) = index_path(fs, task_dir) {
        out.push(read_list(fs, task_dir, &index, &cancel)?.1.sha256);
    }
    Ok(out)
}

/// A six-digit YYMMDD token of a label (bounded by non-digits).
fn label_day(label: &str) -> Option<u32> {
    label.split(|c: char| !c.is_ascii_digit()).filter(|r| r.len() == 6).filter_map(|r| r.parse::<u32>().ok()).map(|n| 20_000_000 + n).find(|d| voxvulgi_kernel::when::is_real_day(*d))
}

/// Reads the two lists and reports, writing nothing.
pub fn import_preview(fs: &dyn JobFs, port: &dyn StorePort, input: &ImportInput, cancel: &CancelFlag, progress: &mut dyn FnMut(Progress)) -> Result<(ImportReport, ImportPlan), SbError> {
    let started = std::time::Instant::now();
    let task_dir = resolve_task(fs, &input.job_root, &input.app_data, &input.data_root)?;
    let task_id = task_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    progress(Progress { phase: "reading", done: 0, total: 2, per_item_ms: 0 });
    let (registry, registry_facts, mut unreadable) = read_list(fs, &task_dir, &task_dir.join("assistant_workspace").join("notes").join("event_registry.jsonl"), cancel)?;
    let mut files = vec![registry_facts];
    let mut events: Vec<MappedEvent> = Vec::new();
    for (line, row) in &registry {
        match map_registry_row(row, *line) {
            Ok(e) => events.push(e),
            Err(_) => unreadable.push(*line),
        }
    }
    let (mut by_date, mut by_label, mut without) = (0u64, 0u64, Vec::new());
    let mut index_rows = 0u64;
    if let Some(index) = index_path(fs, &task_dir) {
        let (rows, facts, bad) = read_list(fs, &task_dir, &index, cancel)?;
        files.push(facts);
        unreadable.extend(bad);
        index_rows = rows.len() as u64;
        for (_, row) in rows {
            let date = text(&row, "event_date").and_then(|d| date_when(&d).ok()).filter(|w| w.precision == Precision::Date).and_then(|w| bounds(&w, None).ok()).map(|b| b.earliest);
            let label = text(&row, "event_label").unwrap_or_default();
            let (day, by) = match date {
                Some(d) => (Some(d), 0),
                None => (label_day(&label), 1),
            };
            match day.and_then(|d| events.iter_mut().find(|e| e.bounds.earliest == d && e.bounds.latest == d)) {
                Some(e) => {
                    if !label.is_empty() && e.other_names.len() < MAX_OTHER_NAMES && !e.other_names.iter().any(|n| voxvulgi_annotations::fold_tag_name(n) == voxvulgi_annotations::fold_tag_name(&label)) && label != e.name {
                        e.other_names.push(cut(&label, MAX_OTHER_NAME_CHARS));
                    }
                    e.raw.push(row);
                    if by == 0 { by_date += 1 } else { by_label += 1 }
                }
                None => without.push(row),
            }
        }
    }
    progress(Progress { phase: "reading", done: 2, total: 2, per_item_ms: 0 });
    let ids: Vec<String> = events.iter().map(|e| event_id_of(&format!("job\n{task_id}\n{}", e.old_event_id))).collect();
    let current: HashMap<String, OriginRow> = origin_rows(port, &ids)?.into_iter().map(|r| (r.event_id.clone(), r)).collect();
    let (mut new, mut unchanged, mut changed) = (0u64, 0u64, 0u64);
    for (e, id) in events.iter().zip(&ids) {
        match current.get(id) {
            None => new += 1,
            Some(o) if o.raw_json == raw_text(&e.raw).0 => unchanged += 1,
            Some(_) => changed += 1,
        }
    }
    let count = |basis: &str| events.iter().filter(|e| e.label_basis == basis).count();
    let precision_count = |p: Precision| events.iter().filter(|e| e.start.precision == p || (p == Precision::Date && e.start.precision == Precision::Range)).count();
    let subject_name = match &input.subject_id {
        Some(s) => voxvulgi_subjects::reads::subject_row(port, s)?.filter(|r| r.is_active()).map(|r| r.name).ok_or_else(|| refuse("The subject was deleted or merged; choose another subject."))?,
        None => String::new(),
    };
    unreadable.sort_unstable();
    let mut report = ImportReport {
        report_hash: String::new(),
        job: json!({"label": task_id, "task_id": task_id, "folder_read": task_dir.display().to_string()}),
        files: files.clone(),
        registry: json!({
            "rows": events.len(), "authority": count("authority"), "caption": count("caption"), "unlabelled": count("unlabelled"),
            "day": precision_count(Precision::Date), "month": precision_count(Precision::Month),
            "first_day": events.iter().map(|e| e.bounds.earliest).min(), "last_day": events.iter().map(|e| e.bounds.latest).max(),
            "new": new, "unchanged": unchanged, "changed": changed,
        }),
        index: json!({"rows": index_rows, "folded_by_date": by_date, "folded_by_label": by_label, "kept_not_events": without.len()}),
        subject: json!({"subject_id": input.subject_id, "name": (!subject_name.is_empty()).then_some(subject_name)}),
        samples: json!({
            "unreadable": unreadable.iter().take(200).collect::<Vec<_>>(),
            "kept_not_events": without.iter().take(200).map(|r| text(r, "event_label").unwrap_or_default()).collect::<Vec<_>>(),
        }),
        elapsed_ms: 0,
    };
    report.report_hash = report_hash(&report);
    report.elapsed_ms = started.elapsed().as_millis() as u64;
    let plan = ImportPlan {
        report_hash: report.report_hash.clone(), task_dir, task_id: task_id.clone(), label: task_id, files, events, rows_without_event: without,
        subject_id: input.subject_id.clone(), finished_at_ms: 0,
    };
    Ok((report, plan))
}

/// SHA-256 of the report's canonical JSON without its hash and elapsed time.
pub fn report_hash(report: &ImportReport) -> String {
    let mut value = serde_json::to_value(report).unwrap_or(Value::Null);
    if let Some(map) = value.as_object_mut() {
        map.remove("report_hash");
        map.remove("elapsed_ms");
    }
    voxvulgi_calendar::sha_hex(&voxvulgi_adopt::canonical_json(&value))
}

fn plans() -> &'static Mutex<Vec<(String, ImportPlan)>> {
    static PLANS: OnceLock<Mutex<Vec<(String, ImportPlan)>>> = OnceLock::new();
    PLANS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Keeps a finished preview's plan under its run id (the last 20).
pub fn keep_plan(run_id: &str, plan: ImportPlan) {
    if let Ok(mut kept) = plans().lock() {
        kept.retain(|(id, _)| id != run_id);
        kept.push((run_id.to_owned(), plan));
        let excess = kept.len().saturating_sub(20);
        kept.drain(..excess);
    }
}

/// The kept plan of a finished preview run.
pub fn kept_plan(run_id: &str) -> Option<ImportPlan> {
    plans().lock().ok()?.iter().find(|(id, _)| id == run_id).map(|(_, p)| p.clone())
}

/// An approved start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportStart {
    pub preview_run_id: String,
    pub report_hash: String,
    pub subject_id: Option<String>,
    pub run_id: String,
    pub actor: String,
    pub actor_verified: bool,
}

/// The status result of an import run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ImportResult {
    pub import_id: String,
    pub written: Written,
    pub unchanged: u64,
    pub changed_kept_edits: u64,
    pub chunks: u64,
    pub max_hold_ms: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Written {
    pub events: u64,
    pub origins: u64,
    pub subject_links: u64,
}

/// The wanted event row of a mapped registry row.
pub fn job_event(task_id: &str, import_id: &str, e: &MappedEvent, subject_ids: &[String]) -> EventRow {
    let mut row = empty_event();
    row.event_id = event_id_of(&format!("job\n{task_id}\n{}", e.old_event_id));
    row.origin = "job".into();
    row.import_id = Some(import_id.to_owned());
    row.name = e.name.clone();
    row.names_json = list_json(&e.other_names);
    row.kind = e.kind.clone();
    row.when_json = voxvulgi_adopt::canonical_json(&json!({"start": e.start, "end": e.end}));
    row.precision = e.start.precision.as_str().into();
    (row.earliest_day, row.latest_day, row.sort_day) = (e.bounds.earliest, e.bounds.latest, e.bounds.earliest);
    (row.venue, row.city) = (e.venue.clone(), e.city.clone());
    row.label_basis = Some(e.label_basis.clone());
    row.folded = e.folded;
    row.subjects_json = list_json(subject_ids);
    row
}

/// Writes the plan's events unconfirmed in chunks of 50 (fields the operator saved are kept) and
/// then the import record (one `calendar.import` line per run). The lists are hashed again first.
pub fn import_run(host: &dyn CalendarHost, fs: &dyn JobFs, plan: &ImportPlan, start: &ImportStart, ctx: &RunCtx, cancel: &CancelFlag) -> Result<ImportResult, SbError> {
    let fresh = list_hashes(fs, &plan.task_dir)?;
    if fresh != plan.files.iter().map(|f| f.sha256.clone()).collect::<Vec<_>>() {
        return Err(refuse("The event list changed since the check; check again."));
    }
    let import_id = import_id_of(&plan.task_id);
    let subject: Vec<String> = start.subject_id.iter().cloned().collect();
    let mut result = ImportResult { import_id: import_id.clone(), ..ImportResult::default() };
    let mut writer = ChunkWriter::new(host, "sourcebook.calendar.import.start", voxvulgi_calendar::saves::RUN_IMPORT, &ctx.run_id);
    let started_at = host.gate().now_ms;
    let total = plan.events.len() as u64;
    for (n, chunk) in plan.events.chunks(CHUNK_EVENTS).enumerate() {
        if cancel.is_cancelled() {
            return Err(SbError::new(ErrorCode::Cancelled, "Bringing in events was cancelled; start again to finish."));
        }
        let mut kept_edits = 0u64;
        let saved = writer.save(chunk.len(), &mut |port: &dyn voxvulgi_kernel::StorePort, sctx: &voxvulgi_annotations::SaveContext| {
            let wanted: Vec<EventRow> = chunk.iter().map(|e| job_event(&plan.task_id, &import_id, e, &subject)).collect();
            let current = event_map(port, &wanted.iter().map(|w| w.event_id.clone()).collect::<Vec<_>>())?;
            let origins_now: HashMap<String, OriginRow> = origin_rows(port, &wanted.iter().map(|w| w.event_id.clone()).collect::<Vec<_>>())?.into_iter().map(|o| (o.event_id.clone(), o)).collect();
            kept_edits = 0;
            let mut events = Vec::new();
            let mut origins = Vec::new();
            for (want, e) in wanted.into_iter().zip(chunk) {
                let (raw_json, truncated) = raw_text(&e.raw);
                let changed_raw = origins_now.get(&want.event_id).is_none_or(|o| o.raw_json != raw_json);
                let want = match current.get(&want.event_id) {
                    Some(have) if have.def_source.as_deref() == Some("operator") => {
                        kept_edits += u64::from(changed_raw);
                        have.clone()
                    }
                    Some(have) => {
                        let ids: BTreeSet<String> = have.subject_ids().into_iter().chain(subject.iter().cloned()).collect();
                        EventRow { subjects_json: list_json(&ids.into_iter().collect::<Vec<_>>()), ..want }
                    }
                    None => want,
                };
                origins.push(OriginRow {
                    event_id: want.event_id.clone(), origin_key: format!("job\n{}\n{}", plan.task_id, e.old_event_id), import_id: Some(import_id.clone()),
                    label_basis: Some(e.label_basis.clone()), folded: e.folded, raw_json, source_label: format!("Old job event list, line {}", e.line),
                    rows: e.raw.len() as u64, truncated, rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None,
                });
                events.push(want);
            }
            Ok(vec![plan_event_parts(port, &events, &[EventPart::Def], "import", sctx)?, plan_event_origin(port, &origins, sctx)?])
        })?;
        result.written.events += saved.rows_of("sb_event");
        result.written.origins += saved.lines_of(EntryKind::EventOrigin);
        result.written.subject_links += saved.rows_of("sb_event_subject");
        result.changed_kept_edits += kept_edits;
        (ctx.progress)(&Progress { phase: "events", done: ((n + 1) * CHUNK_EVENTS).min(total as usize) as u64, total, per_item_ms: 0 });
    }
    result.unchanged = total.saturating_sub(result.written.events.max(result.written.origins));
    let counts = json!({
        "events": plan.events.len(), "authority": plan.events.iter().filter(|e| e.label_basis == "authority").count(),
        "caption": plan.events.iter().filter(|e| e.label_basis == "caption").count(), "unlabelled": plan.events.iter().filter(|e| e.label_basis == "unlabelled").count(),
        "index_rows": plan.events.iter().map(|e| e.raw.len() - 1).sum::<usize>() + plan.rows_without_event.len(), "not_events": plan.rows_without_event.len(),
    });
    writer.save(1, &mut |port: &dyn voxvulgi_kernel::StorePort, sctx: &voxvulgi_annotations::SaveContext| {
        let current = import_rows(port, std::slice::from_ref(&import_id))?.into_iter().next();
        let row = ImportRow {
            import_id: import_id.clone(), label: plan.label.clone(), task_id: plan.task_id.clone(),
            files_json: voxvulgi_adopt::canonical_json(&serde_json::to_value(&plan.files).unwrap_or(Value::Null)), subject_id: start.subject_id.clone(),
            counts_json: voxvulgi_adopt::canonical_json(&counts), state: "active".into(), rows_without_event_json: raw_text(&plan.rows_without_event).0,
            runs: current.as_ref().map_or(0, |c| c.runs) + 1, started_at_ms: current.as_ref().map_or(started_at, |c| c.started_at_ms), finished_at_ms: Some(sctx.at_ms),
            rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None,
        };
        Ok(vec![plan_import_record(port, &[row], sctx)?])
    })?;
    result.chunks = writer.chunks;
    result.max_hold_ms = writer.max_hold_ms;
    host.trace(json!({"run_id": ctx.run_id, "kind": voxvulgi_calendar::saves::RUN_IMPORT, "phase": "end", "rows": total, "events": result.written.events, "chunks": writer.chunks, "max_hold_ms": writer.max_hold_ms, "store_requests": writer.requests}));
    Ok(result)
}

/// The text of a JobFs read failure.
pub fn read_all(fs: &dyn JobFs, path: &Path) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    fs.open(path)?.read_to_end(&mut out)?;
    Ok(out)
}
