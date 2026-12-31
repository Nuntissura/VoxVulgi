//! Local CPU samples. Only library IDs cross the bridge. The video always remains in place.
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
    time::UNIX_EPOCH,
};
use voxvulgi_sourcebook_host::{
    filing, read_store_rows, video_evidence, ErrorCode, Host, RegisterFile, RegisterOutcome, SbError,
};

static SAMPLE: Mutex<()> = Mutex::new(());
type Answer<T> = Result<T, SbError>;
fn bad(s: &str) -> SbError {
    SbError::invalid_input(s)
}
fn changed() -> SbError {
    bad("The library video or saved sample changed. Check the media before continuing.")
}
fn unavailable() -> SbError {
    bad("Check the Sourcebook folder, available disk space and file access.")
}
fn derivative_root_unavailable() -> SbError {
    SbError::new(ErrorCode::NotReady, "The configured Sourcebook frame destination is unavailable. Reconnect its NAS or drive and retry.")
}
fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    query: String,
    after: Option<String>,
    limit: Option<u32>,
}

fn list(host: &Host, input: Value) -> Answer<Value> {
    let query: Query = serde_json::from_value(input)
        .map_err(|_| bad("Send query and optionally limit and after."))?;
    let q = query.query.trim();
    let limit = query.limit.unwrap_or(20);
    if q.is_empty()
        || q.len() > 256
        || !(1..=50).contains(&limit)
        || query.after.as_ref().is_some_and(|s| s.len() > 128)
    {
        return Err(bad("Use a title, source or ID and a limit of 1 to 50."));
    }
    let mut rows: Vec<Value> = read_store_rows(
        host.port(),
        r"
        LET $needle = string::lowercase(string::slice($q,1));
        SELECT <string>vv_id AS video_id, title FROM library_item
        WHERE file_status = 'available' AND media_path.?.lowercase().split('.').last() IN ['mp4','mkv']
        AND <string>vv_id > string::slice($cursor,1)
        AND (string::contains(string::lowercase(title ?? ''), $needle)
            OR string::contains(string::lowercase(source_uri ?? ''),$needle) OR <string>vv_id = $needle)
        ORDER BY video_id ASC LIMIT $amount;",
        json!({"q":format!("~{q}"),"cursor":format!("~{}",query.after.unwrap_or_default()),"amount":limit+1}),
    )?;
    let more = rows.len() > limit as usize;
    rows.truncate(limit as usize);
    let next = if more {
        rows.last().map(|r| &r["video_id"])
    } else {
        None
    };
    Ok(json!({"videos":rows,"next_after":next}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sampling {
    video_id: String,
    subject_id: String,
    task_id: Option<String>,
    goal_id: Option<String>,
    start_ms: u64,
    count: u64,
    fps: Option<f64>,
}
impl Sampling {
    fn step(&self) -> Answer<u64> {
        if self.video_id.is_empty()
            || self.video_id.len() > 128
            || !(1..=5).contains(&self.count)
            || self.start_ms > i64::MAX as u64 / 1000 - 10000
        {
            return Err(bad(
                "Send a library video ID, start_ms and count from 1 to 5.",
            ));
        }
        match self.fps.unwrap_or(4.) {
            0.5 => Ok(2000),
            1. => Ok(1000),
            4. => Ok(250),
            5. => Ok(200),
            _ => Err(bad("Choose 0.5, 1, 4 or 5 fps.")),
        }
    }
}

fn signature(file: &Path) -> Answer<String> {
    let m = file.metadata().map_err(|_| changed())?;
    if !m.is_file() || m.len() == 0 {
        return Err(changed());
    }
    let modified = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .ok_or_else(changed)?;
    Ok(format!("{}-{}", m.len(), modified.as_nanos()))
}

fn source(host: &Host, id: &str) -> Answer<PathBuf> {
    let video = video_evidence::library_video(host.port(), id)?.ok_or_else(changed)?;
    let path = Path::new(&video.media_path);
    if !path.is_absolute() {
        return Err(changed());
    }
    let file = path.canonicalize().map_err(|_| SbError::new(
        ErrorCode::NotReady,
        "The original library video cannot be reached at its saved path. Reconnect its NAS or drive and retry.",
    ))?;
    let ext = file
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    if !matches!(ext.as_str(), "mkv" | "mp4")
        || (host.sorter_paths().2
            && !file.starts_with(
                host.frame_paths()
                    .base_dir
                    .canonicalize()
                    .map_err(|_| changed())?,
            ))
    {
        return Err(changed());
    }
    Ok(file)
}

fn register(host: &Host, bytes: &[u8], hash: &str) -> Answer<(String, bool)> {
    let existing: Vec<Value> = read_store_rows(
        host.port(),
        r"
        LET $known = SELECT VALUE item_id FROM sb_item WHERE hash = $hash;
        SELECT vv_id,media_path FROM $known.map(|$id|type::record('library_item',$id)) WHERE vv_id != NONE LIMIT 1;",
        json!({"hash":hash}),
    )?;
    if let Some(row) = existing.first() {
        let path = Path::new(row["media_path"].as_str().ok_or_else(changed)?);
        if path.metadata().map_err(|_| changed())?.len() != bytes.len() as u64
            || fs::read(path).map_err(|_| changed())? != bytes
        {
            return Err(changed());
        }
        return Ok((row["vv_id"].as_str().ok_or_else(changed)?.into(), true));
    }
    let root = host.sorter_paths().0;
    check_derivative_root(&root)?;
    let dir = filing::folder(&root, &hash[..32]).map_err(|_| unavailable())?;
    let path = dir.join(format!("{hash}.png"));
    if !path.try_exists().map_err(|_| unavailable())? {
        if cui_safe_fs::free_space(&dir).is_some_and(|n| n < bytes.len() as u64 + 256 * 1024 * 1024)
        {
            return Err(unavailable());
        }
        let tmp = dir.join(format!("{}.part", uuid::Uuid::new_v4().simple()));
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|_| unavailable())?;
        f.write_all(bytes)
            .and_then(|_| f.sync_all())
            .map_err(|_| unavailable())?;
        drop(f);
        cui_safe_fs::move_no_replace(&tmp, &path).map_err(|_| unavailable())?;
    }
    if cui_safe_fs::is_reparse_point(&path)
        || path.metadata().map_err(|_| changed())?.len() != bytes.len() as u64
        || fs::read(&path).map_err(|_| changed())? != bytes
    {
        return Err(changed());
    }
    match host
        .register_frame(&RegisterFile {
            path,
            sha256: hash.to_owned(),
            size: bytes.len() as u64,
        })
        .map_err(|_| unavailable())?
    {
        RegisterOutcome::Registered { item_id } => Ok((item_id, false)),
        RegisterOutcome::Linked { item_id } | RegisterOutcome::Known { item_id } => {
            Ok((item_id, true))
        }
        RegisterOutcome::Failed { .. } => Err(unavailable()),
    }
}

fn check_derivative_root(root: &Path) -> Answer<()> {
    if !root.is_absolute() || !root.metadata().is_ok_and(|info| info.is_dir()) {
        return Err(derivative_root_unavailable());
    }
    Ok(())
}

pub(super) fn dispatch(host: &Host, request: &Value, verified: bool) -> Answer<Value> {
    let input = request["input"].clone();
    match request["command"].as_str() {
        Some("sourcebook.frames.list") => return list(host, input),
        Some("sourcebook.frames.evidence.list") => return video_evidence::list(host.port(), input),
        Some("sourcebook.frames.evidence.save") => {
            if !host.fetch_saves_ready() {
                return Err(SbError::new(ErrorCode::NotPermitted, "Sourcebook saves are unavailable."));
            }
            return video_evidence::save(
                host.port(),
                input,
                request["actor_id"].as_str().unwrap_or_default(),
                verified,
                request["operation_id"].as_str().unwrap_or_default(),
            );
        }
        Some("sourcebook.frames.extract") => {}
        _ => return Err(bad("Unknown Sourcebook frames command.")),
    }
    let job: Sampling = serde_json::from_value(input)
        .map_err(|_| bad("Send subject_id, video_id, start_ms, count and optional fps."))?;
    let step = job.step()?;
    let actor = request["actor_id"]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| bad("Provide the actor."))?;
    let op = request["operation_id"]
        .as_str()
        .filter(|v| uuid::Uuid::parse_str(v).is_ok())
        .ok_or_else(|| bad("Provide an operation UUID."))?;
    let _guard = SAMPLE.try_lock().map_err(|_| {
        SbError::new(
            ErrorCode::Busy,
            "Another frame window is active. Retry shortly.",
        )
        .with_retry_after(500)
    })?;
    // Saved frames must land in one root: a folder move may not overlap this window.
    let _operation = host.enter_command()?;
    host.check_bucket_subject(&job.subject_id)?;
    match (&job.task_id, &job.goal_id) {
        (None, None) => {}
        (Some(task), Some(goal)) => super::sourcebook_jobs::check_frame_goal(
            host, &job.subject_id, task, goal, job.fps.unwrap_or(4.0),
        )?,
        _ => return Err(bad("Send task_id and goal_id together for a frame goal.")),
    }
    check_derivative_root(&host.sorter_paths().0)?;
    let file = source(host, &job.video_id)?;
    let stamp = signature(&file)?;
    let mut frames = Vec::new();
    for index in 0..job.count {
        if !host.fetch_saves_ready() || host.fetch_paused() != Some(false) {
            return Err(SbError::new(
                ErrorCode::NotPermitted,
                "Sourcebook saves or fetching paused. Resume before sampling.",
            ));
        }
        let offset = job.start_ms + step * index;
        let key = sha(json!([job.video_id, job.subject_id, offset])
            .to_string()
            .as_bytes());
        let prior: Vec<Value> = read_store_rows(
            host.port(),
            "SELECT * OMIT id FROM type::record('sb_frame',$key);",
            json!({"key":key}),
        )?;
        let mut row =
            json!({"video_id":job.video_id,"subject_id":job.subject_id,"offset_ms":offset});
        if let Some(old) = prior.first() {
            if old["stamp"] != stamp {
                return Err(changed());
            }
            let paths:Vec<String>=read_store_rows(host.port(),"SELECT VALUE media_path FROM library_item WHERE <string>vv_id = <string>$item LIMIT 1;",json!({"item":old["item_id"]}))?;
            let saved = Path::new(paths.first().ok_or_else(changed)?);
            if saved.metadata().map_err(|_| changed())?.len() > 64 * 1024 * 1024
                || sha(&fs::read(saved).map_err(|_| changed())?) != old["sha256"]
            {
                return Err(changed());
            }
            row["item_id"] = old["item_id"].clone();
            row["sha256"] = old["sha256"].clone();
            row["known"] = json!(true);
            row["credited_goal_id"] = old["goal_id"].clone();
        } else {
            let bytes = voxvulgi_engine::ffmpeg::sourcebook_still(
                host.frame_paths(),
                &file,
                offset,
            )
            .map_err(|_| {
                bad("Could not decode the requested offset. Check the duration, video and FFmpeg.")
            })?;
            if stamp != signature(&file)? {
                return Err(changed());
            }
            let hash = sha(&bytes);
            let (item, known) = register(host, &bytes, &hash)?;
            // A second offset can decode to the same image. Only the new image earns credit.
            let credit = job.goal_id.as_deref().filter(|_| !known);
            let params = json!({"key":key,"video":format!("~{}",job.video_id),"subject":format!("~{}",job.subject_id),
                "task":job.task_id.as_deref().map(|s|format!("~{s}")),"goal":credit.map(|s|format!("~{s}")),
                "ms":offset,"item":format!("~{item}"),"hash":hash,"stamp":stamp,"actor":format!("~{actor}"),"verified":verified,"op":op});
            host.port().with_engine_write_lock(&mut ||{
                host.port().commit(r"CREATE type::record('sb_frame',$key) SET video_id=string::slice($video,1),
                    subject_id=string::slice($subject,1),offset_ms=$ms,item_id=string::slice($item,1),
                    task_id=IF $task = NULL { NONE } ELSE { string::slice($task,1) },
                    goal_id=IF $goal = NULL { NONE } ELSE { string::slice($goal,1) },
                    sha256=$hash,stamp=$stamp,actor=string::slice($actor,1),verified=$verified,operation_id=$op RETURN NONE;",params.clone())?;
                Ok(())
            })?;
            row["known"] = json!(known);
            row["credited_goal_id"] = json!(credit);
            row["item_id"] = json!(item);
            row["sha256"] = json!(hash);
        }
        frames.push(row);
    }
    Ok(json!({"frames":frames,"next_ms":job.start_ms+job.count*step}))
}

#[test]
fn wp0388_missing_derivative_root_does_not_create_or_redirect() {
    let temporary = tempfile::tempdir().unwrap();
    let missing = temporary.path().join("unavailable_destination");
    assert_eq!(check_derivative_root(&missing).unwrap_err().code, ErrorCode::NotReady);
    assert!(!missing.exists());
    assert!(check_derivative_root(temporary.path()).is_ok());
}

#[test]
fn frame_window_holds_the_folder_move_guard() {
    let source = include_str!("sourcebook_frames.rs").replace("\r\n", "\n");
    let body = &source[source.find("pub(super) fn dispatch(").unwrap()..];
    let body = &body[..body.find("\n}\n").unwrap()];
    let guard = body.find("let _operation = host.enter_command()?;").expect("guard held to the end");
    for work in ["host.sorter_paths()", "source(host, &job.video_id)", "register(host, &bytes"] {
        assert!(guard < body.find(work).expect(work), "{work}");
    }
}

#[test]
fn wp0375_bounds_and_rates() {
    let mut request = json!({"video_id":"test","subject_id":"test","start_ms":0,"count":5});
    let parse = |v: &Value| {
        serde_json::from_value::<Sampling>(v.clone())
            .ok()
            .and_then(|job| job.step().ok())
    };
    assert_eq!(parse(&request), Some(250));
    for (fps, step) in [(0.5, 2000), (1., 1000), (5., 200)] {
        request["fps"] = json!(fps);
        assert_eq!(parse(&request), Some(step));
    }
    request["count"] = json!(6);
    assert_eq!(parse(&request), None);
    request["count"] = json!(1);
    request["path"] = json!("untrusted");
    assert_eq!(parse(&request), None);
}
