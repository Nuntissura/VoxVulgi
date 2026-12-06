//! The notes, read and never written (VV-0362-TD-022 to TD-026; lead decision vault): through
//! [`VaultFs`] (no write method) only `timeline-maintenance.yaml` (its `event_log:` and
//! `planned_log:` lines, no YAML parser) and the two JSON-lines logs. Every line is one version of
//! an occurrence; the highest `sequence` wins; an occurrence in both logs shows the event log's.
//! Moved from `voxvulgi_calendar` by decision mt02-split; only the crate path changed.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::Serialize;
use serde_json::{json, Value};
use voxvulgi_kernel::when::{bounds, fixed_offset, instant, Precision, When};
use voxvulgi_kernel::{CancelFlag, SbError};

use voxvulgi_calendar::rows::{all_vault_links, event_id_of, event_map, list_json, SubjectNames, VaultLinkRow};
use voxvulgi_calendar::{CalendarHost, RunCtx, CHUNK_VAULT, MAX_LIST_LINE, VAULT_MAX_FILE, VAULT_MAX_LINES};

/// Reading the notes: metadata, one file for reading, folder test. No write method.
pub trait VaultFs: Send + Sync {
    /// (size, last write ms) of a file.
    fn meta(&self, path: &Path) -> io::Result<(u64, i64)>;
    fn open(&self, path: &Path) -> io::Result<Box<dyn Read>>;
    fn is_dir(&self, path: &Path) -> bool;
}

/// The file system, read only.
pub struct RealVaultFs;

impl VaultFs for RealVaultFs {
    fn meta(&self, path: &Path) -> io::Result<(u64, i64)> {
        let meta = std::fs::metadata(path)?;
        if !meta.is_file() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a file"));
        }
        let modified = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as i64);
        Ok((meta.len(), modified))
    }

    fn open(&self, path: &Path) -> io::Result<Box<dyn Read>> {
        Ok(Box::new(std::fs::File::open(path)?))
    }

    fn is_dir(&self, path: &Path) -> bool {
        path.is_dir()
    }
}

/// The notes' settings file at the notes folder's root.
pub const SETTINGS_FILE: &str = "timeline-maintenance.yaml";
pub const DEFAULT_EVENT_LOG: &str = "timeline-data/event-registry.jsonl";
pub const DEFAULT_PLANNED_LOG: &str = "timeline-data/planned-events.jsonl";
/// `<app data>/config/<NOTES_SETTING>` holds the notes folder.
pub const NOTES_SETTING: &str = "sourcebook_notes_dir.txt";

/// The relative parts of a path inside `root` without `..`, a root, a prefix or a dot folder.
fn inner_parts(rel: &Path) -> Option<Vec<String>> {
    rel.components()
        .map(|c| match c {
            Component::Normal(p) => Some(p.to_string_lossy().into_owned()).filter(|p| !p.starts_with('.')),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()
        .filter(|p| !p.is_empty())
}

/// True for the settings file and for a `.jsonl` path inside `root` without `..` or a dot folder.
pub fn vault_allowed_open(root: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(root) else { return false };
    match inner_parts(rel) {
        Some(parts) if parts.len() == 1 && parts[0] == SETTINGS_FILE => true,
        Some(parts) => parts.last().is_some_and(|n| n.ends_with(".jsonl")),
        None => false,
    }
}

/// One log file's facts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LogFacts {
    pub path: String,
    pub size: u64,
    pub modified_ms: i64,
    pub lines: u64,
    pub unreadable: u64,
}

/// One occurrence after the fold.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VaultEntity {
    pub occurrence_id: String,
    /// `event` or `planned`.
    pub log: &'static str,
    pub sequence: i64,
    /// One of the eleven status words.
    pub status: String,
    pub title: String,
    /// None: not published (no date).
    pub start: Option<When>,
    pub end: Option<When>,
    pub venue: Option<String>,
    pub city: Option<String>,
    /// Participant member ids and the group id.
    pub people: Vec<String>,
    /// The winning record.
    pub record: Value,
}

/// What a read of the notes found.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct VaultRead {
    pub event_log: LogFacts,
    pub planned_log: LogFacts,
    pub entities: Vec<VaultEntity>,
    pub events: u64,
    pub planned: u64,
    pub not_dated: u64,
}

fn refused(why: &str) -> SbError {
    SbError::invalid_input(format!("Your notes cannot be read: {why}; check the folder."))
}

/// The configured log path of a `<key>:` line, when it is a `.jsonl` path inside the folder.
fn log_path(yaml: &str, key: &str, default: &str) -> String {
    yaml.lines()
        .filter_map(|l| l.trim().strip_prefix(key)?.strip_prefix(':').map(|v| v.trim().trim_matches(['"', '\'']).to_owned()))
        .find(|v| !v.is_empty())
        .filter(|v| v.ends_with(".jsonl") && !Path::new(v).is_absolute() && !v.contains(':') && inner_parts(Path::new(v)).is_some())
        .unwrap_or_else(|| default.to_owned())
}

fn read_log(fs: &dyn VaultFs, root: &Path, rel: &str, log: &'static str, out: &mut BTreeMap<String, VaultEntity>) -> Result<LogFacts, SbError> {
    let path = root.join(rel);
    let mut facts = LogFacts { path: rel.to_owned(), ..LogFacts::default() };
    let Ok((size, modified_ms)) = fs.meta(&path) else { return Ok(facts) };
    facts.size = size;
    facts.modified_ms = modified_ms;
    if !vault_allowed_open(root, &path) {
        return Err(refused("a log path leaves the folder"));
    }
    let file = fs.open(&path).map_err(|e| refused(&e.to_string()))?;
    let mut reader = BufReader::new(file.take(VAULT_MAX_FILE));
    let mut buf = Vec::new();
    while facts.lines < VAULT_MAX_LINES as u64 {
        buf.clear();
        if reader.read_until(b'\n', &mut buf).map_err(|e| refused(&e.to_string()))? == 0 {
            break;
        }
        if buf.iter().all(|b| b.is_ascii_whitespace()) {
            continue;
        }
        facts.lines += 1;
        let parsed = (buf.len() <= MAX_LIST_LINE).then(|| serde_json::from_slice::<Value>(&buf).ok()).flatten();
        match parsed.as_ref().and_then(|v| entity(v, log)) {
            Some(e) => {
                let keep = match out.get(&e.occurrence_id) {
                    None => true,
                    Some(have) => (have.log == log && e.sequence >= have.sequence) || (have.log == "planned" && log == "event"),
                };
                if keep {
                    out.insert(e.occurrence_id.clone(), e);
                }
            }
            None => facts.unreadable += 1,
        }
    }
    Ok(facts)
}

fn text(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned)
}

fn when_of(v: Option<&Value>) -> Option<When> {
    let v = v.filter(|v| v.is_object())?;
    let precision = Precision::parse(v.get("precision")?.as_str()?)?;
    let value = text(v.get("value")).unwrap_or_default();
    Some(When { value, precision, timezone: text(v.get("timezone")), basis: text(v.get("basis")), confidence: text(v.get("confidence")) })
}

fn entity(v: &Value, log: &'static str) -> Option<VaultEntity> {
    let occurrence_id = text(v.get("occurrence_id"))?;
    let status = if log == "event" {
        text(v.get("occurrence_status")).or_else(|| text(v.get("status")))
    } else {
        text(v.get("transition")).or_else(|| text(v.get("status"))).or_else(|| text(v.get("occurrence_status")))
    }?;
    let time = if log == "event" { v.get("temporal") } else { v.get("schedule") };
    let start = when_of(time.and_then(|t| t.get("start"))).filter(|w| w.precision != Precision::NotPublished && !w.value.is_empty());
    let end = when_of(time.and_then(|t| t.get("end"))).filter(|w| w.precision != Precision::NotPublished && !w.value.is_empty());
    let location = v.get("location").filter(|l| text(l.get("status")).as_deref() != Some("not-publicly-stated"));
    let mut people: Vec<String> = v.get("participants").and_then(Value::as_array).into_iter().flatten()
        .filter_map(|p| p.as_str().map(str::to_owned).or_else(|| text(p.get("member_id"))))
        .collect();
    people.extend(text(v.get("group_id")));
    Some(VaultEntity {
        occurrence_id,
        log,
        sequence: v.get("sequence").and_then(Value::as_i64).unwrap_or(0),
        status,
        title: text(v.get("title")).unwrap_or_else(|| "Event from your notes".into()),
        start,
        end,
        venue: location.and_then(|l| text(l.get("venue"))),
        city: location.and_then(|l| text(l.get("city"))),
        people,
        record: v.clone(),
    })
}

/// Reads the notes folder `root` (decision vault).
pub fn read_vault(fs: &dyn VaultFs, root: &Path) -> Result<VaultRead, SbError> {
    let settings = root.join(SETTINGS_FILE);
    let (size, _) = fs.meta(&settings).map_err(|_| refused("timeline-maintenance.yaml is missing"))?;
    if size > 1_048_576 {
        return Err(refused("timeline-maintenance.yaml is larger than 1 MiB"));
    }
    let mut yaml = String::new();
    fs.open(&settings).and_then(|f| f.take(1_048_576).read_to_string(&mut yaml)).map_err(|e| refused(&e.to_string()))?;
    let mut found: BTreeMap<String, VaultEntity> = BTreeMap::new();
    let planned_log = read_log(fs, root, &log_path(&yaml, "planned_log", DEFAULT_PLANNED_LOG), "planned", &mut found)?;
    let event_log = read_log(fs, root, &log_path(&yaml, "event_log", DEFAULT_EVENT_LOG), "event", &mut found)?;
    let entities: Vec<VaultEntity> = found.into_values().collect();
    let count = |log: &str| entities.iter().filter(|e| e.log == log).count() as u64;
    let not_dated = entities.iter().filter(|e| e.start.is_none()).count() as u64;
    Ok(VaultRead { event_log, planned_log, events: count("event"), planned: count("planned"), not_dated, entities })
}

/// The five words of the eleven statuses (kept in the model, `voxvulgi_calendar::reads`, which shows them).
pub use voxvulgi_calendar::reads::status_word;

/// The one active subject a notes id (`KTL-MBR-<group>-<member>`, `KTL-GRP-<group>`) names: the
/// shortest word ending (hyphens as spaces) that folds equal to a name of exactly one subject.
pub fn match_member(id: &str, subjects: &[SubjectNames]) -> Option<String> {
    let rest = id.strip_prefix("KTL-MBR-").or_else(|| id.strip_prefix("KTL-GRP-"))?;
    let words: Vec<&str> = rest.split('-').filter(|w| !w.is_empty()).collect();
    (1..=words.len()).find_map(|k| {
        let fold = voxvulgi_annotations::fold_tag_name(&words[words.len() - k..].join(" "));
        let hits: BTreeSet<&str> = subjects.iter().filter(|s| s.names.iter().any(|n| n.fold == fold)).map(|s| s.subject_id.as_str()).collect();
        (hits.len() == 1).then(|| hits.into_iter().next().map(str::to_owned)).flatten()
    })
}

/// `<app data>/config/sourcebook_notes_dir.txt` (written by `commands::save_notes_folder`).
pub fn setting_path(app_data: &Path) -> PathBuf {
    app_data.join("config").join(NOTES_SETTING)
}

/// The notes folder setting (None: not set).
pub fn notes_folder(app_data: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(setting_path(app_data)).ok()?;
    let line = text.lines().next()?.trim();
    (!line.is_empty()).then(|| PathBuf::from(line))
}

/// Why a folder cannot be the notes folder (None: it can).
pub fn folder_refusal(fs: &dyn VaultFs, folder: &Path, app_data: &Path, data_root: &Path) -> Option<&'static str> {
    let text = folder.to_string_lossy();
    let inside = |outer: &Path| {
        let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        canon(folder).starts_with(canon(outer))
    };
    if !folder.is_absolute() {
        Some("Choose a whole folder path, for example one on drive D.")
    } else if text.starts_with(r"\\") || text.starts_with("//") {
        Some("A network folder cannot be your notes folder; choose a folder on this PC.")
    } else if folder.parent().is_none() {
        Some("A drive itself cannot be your notes folder; choose the timeline project's folder.")
    } else if !fs.is_dir(folder) {
        Some("That folder does not exist; choose another.")
    } else if inside(app_data) || inside(data_root) {
        Some("Your notes folder cannot be inside VoxVulgi's own folders; choose the timeline project's folder.")
    } else if fs.meta(&folder.join(SETTINGS_FILE)).is_err() {
        Some("That folder holds no timeline-maintenance.yaml; choose the timeline project's folder.")
    } else {
        None
    }
}

/// What the last notes read in this process found (for `notes.status`).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct NotesState {
    pub folder: String,
    pub event_log: LogFacts,
    pub planned_log: LogFacts,
    pub events: u64,
    pub planned: u64,
    pub not_dated: u64,
    pub gone: u64,
    pub unmatched: Vec<Value>,
    pub read_at_ms: i64,
}

fn state() -> &'static Mutex<Option<NotesState>> {
    static STATE: OnceLock<Mutex<Option<NotesState>>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(None))
}

/// The last read of this process (None: none yet).
pub fn last_read() -> Option<NotesState> {
    state().lock().ok()?.clone()
}

/// True when either log's size or last-write time differs from the last read (or none was read).
pub fn notes_changed(fs: &dyn VaultFs, root: &Path) -> bool {
    let Some(last) = last_read().filter(|s| s.folder == root.display().to_string()) else { return true };
    [&last.event_log, &last.planned_log].iter().any(|f| fs.meta(&root.join(&f.path)).map(|(s, m)| (s, m) != (f.size, f.modified_ms)).unwrap_or(f.size != 0))
}

fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max { text.to_owned() } else { text.chars().take(max - 1).chain(['…']).collect() }
}

/// The wanted event row of a dated notes occurrence (subjects given).
pub fn vault_event(e: &VaultEntity, subject_ids: &[String]) -> Option<voxvulgi_calendar::rows::EventRow> {
    let start = e.start.clone()?;
    let b = bounds(&start, e.end.as_ref()).ok()?;
    let (start_ms, offset) = match instant(&start.value) {
        Some((ms, o)) => (Some(ms), Some(o)),
        None => (None, start.timezone.as_deref().and_then(fixed_offset)),
    };
    let mut row = voxvulgi_calendar::plans::empty_event();
    row.event_id = event_id_of(&format!("vault\n{}", e.occurrence_id));
    row.origin = "vault".into();
    row.name = cut(&e.title, voxvulgi_calendar::MAX_NAME_CHARS);
    row.when_json = voxvulgi_adopt::canonical_json(&json!({"start": start, "end": e.end}));
    row.precision = start.precision.as_str().into();
    (row.earliest_day, row.latest_day, row.sort_day) = (b.earliest, b.latest, b.earliest);
    (row.start_ms, row.offset_min, row.zone) = (start_ms, offset, start.timezone.clone());
    row.venue = e.venue.as_deref().map(|v| cut(v, voxvulgi_calendar::MAX_PLACE_CHARS));
    row.city = e.city.as_deref().map(|v| cut(v, voxvulgi_calendar::MAX_PLACE_CHARS));
    row.label_basis = Some("vault".into());
    row.vault_status = Some(e.status.clone());
    row.subjects_json = list_json(subject_ids);
    Some(row)
}

/// The `vault_refresh` run's work: reads the notes and writes only differing rows (chunks of 100):
/// events (new ones unconfirmed), their origin rows, automatic matches; an event whose record left
/// the logs keeps its row with no notes status ("No longer in your notes").
pub fn refresh_run(host: &dyn CalendarHost, fs: &dyn VaultFs, ctx: &RunCtx, cancel: &CancelFlag) -> Result<Value, SbError> {
    let started = std::time::Instant::now();
    let root = notes_folder(&host.app_data()).ok_or_else(|| SbError::invalid_input("Choose your notes folder first."))?;
    let read = read_vault(fs, &root)?;
    let port = host.port();
    let subjects = voxvulgi_calendar::rows::active_subject_names(port)?;
    let links: BTreeMap<String, VaultLinkRow> = all_vault_links(port)?.into_iter().map(|l| (l.vault_id.clone(), l)).collect();
    let mut auto: Vec<VaultLinkRow> = Vec::new();
    let mut unmatched: BTreeSet<String> = BTreeSet::new();
    let mut subject_of = |id: &str| -> Option<String> {
        if let Some(link) = links.get(id) {
            return link.subject_id.clone();
        }
        let found = match_member(id, &subjects);
        match &found {
            Some(s) => auto.push(VaultLinkRow { vault_id: id.to_owned(), subject_id: Some(s.clone()), by: "auto".into(), rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None }),
            None => {
                unmatched.insert(id.to_owned());
            }
        }
        found
    };
    let mut wanted = Vec::new();
    let mut origins = Vec::new();
    for e in read.entities.iter().filter(|e| e.start.is_some()) {
        let mut ids: Vec<String> = e.people.iter().filter_map(|p| subject_of(p)).collect::<BTreeSet<_>>().into_iter().collect();
        ids.sort();
        if let Some(row) = vault_event(e, &ids) {
            origins.push(voxvulgi_calendar::rows::OriginRow {
                event_id: row.event_id.clone(), origin_key: format!("vault\n{}", e.occurrence_id), import_id: None, label_basis: Some("vault".into()), folded: false,
                raw_json: crate::import::raw_text(std::slice::from_ref(&e.record)).0, source_label: if e.log == "event" { "Your notes, event log".into() } else { "Your notes, planned events".into() },
                rows: 1, truncated: crate::import::raw_text(std::slice::from_ref(&e.record)).1, rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None,
            });
            wanted.push(row);
        }
    }
    auto.sort_by(|a, b| a.vault_id.cmp(&b.vault_id));
    auto.dedup_by(|a, b| a.vault_id == b.vault_id);
    let mut report = json!({"events": read.events, "planned": read.planned, "not_dated": read.not_dated, "written": {"events": 0, "origins": 0, "links": 0}, "unchanged": 0, "gone": 0, "chunks": 0, "max_hold_ms": 0});
    let mut writer = voxvulgi_calendar::saves::ChunkWriter::new(host, "sourcebook.calendar.notes.refresh", voxvulgi_calendar::saves::RUN_VAULT, &ctx.run_id);
    // gone: vault events whose record left the logs
    let present: BTreeSet<String> = wanted.iter().map(|w| w.event_id.clone()).collect();
    let known: Vec<String> = voxvulgi_calendar::rows::events_of_origin(port, "vault")?.into_iter().filter(|e| !present.contains(&e.event_id) && e.vault_status.is_some()).map(|e| e.event_id).collect();
    let mut gone_rows = Vec::new();
    for (_, mut row) in event_map(port, &known)? {
        row.vault_status = None;
        gone_rows.push(row);
    }
    report["gone"] = json!(known.len());
    let total = wanted.len() + gone_rows.len();
    let all: Vec<(voxvulgi_calendar::rows::EventRow, Option<voxvulgi_calendar::rows::OriginRow>)> = wanted.into_iter().zip(origins.into_iter().map(Some)).chain(gone_rows.into_iter().map(|r| (r, None))).collect();
    for (n, chunk) in all.chunks(CHUNK_VAULT).enumerate() {
        if cancel.is_cancelled() {
            return Err(SbError::new(voxvulgi_kernel::ErrorCode::Cancelled, "The notes refresh was cancelled; refresh again to finish."));
        }
        let links_now = if n == 0 { std::mem::take(&mut auto) } else { Vec::new() };
        let (events, origins): (Vec<_>, Vec<_>) = chunk.iter().cloned().unzip();
        let origins: Vec<voxvulgi_calendar::rows::OriginRow> = origins.into_iter().flatten().collect();
        let written = writer.save(chunk.len() + links_now.len(), &mut |port: &dyn voxvulgi_kernel::StorePort, sctx: &voxvulgi_annotations::SaveContext| {
            let current = event_map(port, &events.iter().map(|e| e.event_id.clone()).collect::<Vec<_>>())?;
            let events: Vec<voxvulgi_calendar::rows::EventRow> = events.iter().map(|w| keep_operator_parts(w, current.get(&w.event_id))).collect();
            Ok(vec![
                voxvulgi_calendar::plans::plan_event_parts(port, &events, &[voxvulgi_calendar::plans::EventPart::Def], "vault", sctx)?,
                voxvulgi_calendar::plans::plan_event_origin(port, &origins, sctx)?,
                voxvulgi_calendar::plans::plan_vault_links(port, &links_now, sctx)?,
            ])
        })?;
        report["written"]["events"] = json!(report["written"]["events"].as_u64().unwrap_or(0) + written.lines_of(voxvulgi_kernel::EntryKind::EventDef));
        report["written"]["origins"] = json!(report["written"]["origins"].as_u64().unwrap_or(0) + written.lines_of(voxvulgi_kernel::EntryKind::EventOrigin));
        report["written"]["links"] = json!(report["written"]["links"].as_u64().unwrap_or(0) + written.lines_of(voxvulgi_kernel::EntryKind::VaultLink));
        (ctx.progress)(&voxvulgi_calendar::Progress { phase: "notes", done: ((n + 1) * CHUNK_VAULT).min(total) as u64, total: total as u64, per_item_ms: 0 });
    }
    report["unchanged"] = json!(total as u64 - report["written"]["events"].as_u64().unwrap_or(0).min(total as u64));
    report["chunks"] = json!(writer.chunks);
    report["max_hold_ms"] = json!(writer.max_hold_ms);
    let now = host.gate().now_ms;
    let unmatched: Vec<Value> = unmatched.iter().map(|id| json!({"vault_id": id, "label": id.trim_start_matches("KTL-MBR-").trim_start_matches("KTL-GRP-").to_lowercase()})).collect();
    let notes = NotesState {
        folder: root.display().to_string(), event_log: read.event_log.clone(), planned_log: read.planned_log.clone(), events: read.events, planned: read.planned,
        not_dated: read.not_dated, gone: known.len() as u64, unmatched: unmatched.clone(), read_at_ms: now,
    };
    writer.save_meta(&json!({"sizes": [read.event_log.size, read.planned_log.size], "times": [read.event_log.modified_ms, read.planned_log.modified_ms], "read_at_ms": now}))?;
    if let Ok(mut s) = state().lock() {
        *s = Some(notes);
    }
    report["unmatched"] = json!(unmatched);
    report["elapsed_ms"] = json!(started.elapsed().as_millis() as u64);
    host.trace(json!({"run_id": ctx.run_id, "kind": voxvulgi_calendar::saves::RUN_VAULT, "phase": "end", "events": report["written"]["events"], "chunks": writer.chunks, "max_hold_ms": writer.max_hold_ms, "store_requests": 0, "elapsed_ms": report["elapsed_ms"]}));
    Ok(report)
}

/// A notes event keeps what the operator decided: its confirmation and state, and the subjects the
/// operator saved on it (added to the matched ones).
fn keep_operator_parts(want: &voxvulgi_calendar::rows::EventRow, have: Option<&voxvulgi_calendar::rows::EventRow>) -> voxvulgi_calendar::rows::EventRow {
    let mut row = want.clone();
    if let Some(have) = have {
        row.confirm_state = have.confirm_state.clone();
        row.state = have.state.clone();
        row.merged_into = have.merged_into.clone();
        if have.def_source.as_deref() == Some("operator") {
            let mut ids: BTreeSet<String> = want.subject_ids().into_iter().collect();
            ids.extend(have.subject_ids());
            row.subjects_json = list_json(&ids.into_iter().collect::<Vec<_>>());
        }
        if want.vault_status.is_none() {
            row = voxvulgi_calendar::rows::EventRow { vault_status: None, ..have.clone() };
        }
    }
    row
}
