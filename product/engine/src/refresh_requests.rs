//! Refresh requests retain their original rows; only proven successful work can satisfy aliases.
use super::*;

const PREFIX: &str = "youtube_refresh_v1:";
static PENDING: OnceLock<Mutex<HashMap<PathBuf, HashMap<String, Vec<(String, String)>>>>> =
    OnceLock::new();
static ADMISSION: Mutex<()> = Mutex::new(());
static SCAN_OFFSETS: OnceLock<Mutex<HashMap<PathBuf, u64>>> = OnceLock::new();

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
struct Context {
    sid: String,
    canonical: String,
    preset: String,
    cap: usize,
    auth_generation: u64,
    auth_fingerprint: String,
    output_snapshot: Option<String>,
    snapshot_known: bool,
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct Intent {
    revision: u64,
    manual: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct Frozen {
    id: String,
    params: String,
    attempt: i64,
    intent_revision: u64,
}

#[derive(Clone, Serialize, Deserialize)]
struct Claim {
    context: Context,
    attempt: i64,
    started: i64,
    frozen: Vec<Frozen>,
}

pub(super) struct Prepared {
    context: Context,
    candidates: Vec<(String, String)>,
}

fn key(kind: &str, id: &str) -> String {
    format!("{PREFIX}{kind}:{id}")
}

fn read<T: for<'a> Deserialize<'a>>(conn: &rusqlite::Connection, name: &str) -> Result<Option<T>> {
    let raw: Option<String> = conn
        .query_row("SELECT value FROM meta WHERE key=?1", [name], |r| r.get(0))
        .optional()?;
    raw.map(|v| serde_json::from_str(&v).map_err(EngineError::from))
        .transpose()
}

fn write<T: Serialize>(conn: &rusqlite::Connection, name: &str, value: &T) -> Result<()> {
    conn.execute("INSERT INTO meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![name, serde_json::to_string(value)?])?;
    Ok(())
}

fn canonical(conn: &rusqlite::Connection, sid: &str) -> Result<String> {
    // Timestamps are deliberately excluded: queueing and successful refreshes update them.
    let fields: Option<(String, String, String, Option<String>, Option<String>, Option<String>, bool, Option<String>, Option<String>)> = conn.query_row(
        "SELECT s.id,s.source_url,s.title,s.folder_map,s.output_dir_override,s.library_id,s.use_browser_cookies,s.browser_cookie_source, l.root_path FROM youtube_subscription s LEFT JOIN video_library l ON l.id=s.library_id WHERE s.id=?1 AND s.source_status<>'deleted'", [sid],
        |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?,r.get(8)?))).optional()?;
    fields
        .map(|v| serde_json::to_string(&v).map_err(EngineError::from))
        .transpose()?
        .ok_or_else(|| EngineError::InstallFailed("refresh source is absent or deleted".into()))
}

fn context(
    conn: &rusqlite::Connection,
    p: &YoutubeSubscriptionRefreshV1Params,
    guard: &config::YoutubeAuthRevisionGuard,
) -> Result<Context> {
    let inherited: Option<String> = conn.query_row(
        "SELECT preset_id FROM youtube_subscription WHERE id=?1",
        [&p.subscription_id],
        |r| r.get(0),
    )?;
    let effective = p
        .preset_id
        .as_ref()
        .or(inherited.as_ref())
        .or(guard.presets.default_preset_id.as_ref());
    let preset = effective.and_then(|id| guard.presets.presets.iter().find(|v| &v.id == id));
    let canonical = canonical(conn, &p.subscription_id)?;
    let values: serde_json::Value = serde_json::from_str(&canonical)?;
    let snapshot_known = (effective.is_none() || preset.is_some())
        && p.source_page_url
            .as_deref()
            .is_some_and(|url| Some(url) == values.get(1).and_then(|v| v.as_str()));
    Ok(Context {
        sid: p.subscription_id.clone(),
        canonical,
        preset: serde_json::to_string(&preset)?,
        cap: p.max_items.map(|value| value.max(1)).unwrap_or(0),
        auth_generation: guard.revision.credential_generation,
        auth_fingerprint: guard.revision.credential_fingerprint.clone(),
        output_snapshot: p.output_dir.clone(),
        snapshot_known,
    })
}

fn no_secret(paths: &AppPaths, id: &str) -> bool {
    // Even when currently shadowed by global auth, a historical secret may become active later.
    matches!(std::fs::symlink_metadata(paths.job_cookie_secret_path(id)),Err(error) if error.kind()==std::io::ErrorKind::NotFound)
}

fn load_pending_rows(paths: &AppPaths) -> Result<Vec<(String, String)>> {
    let conn = db::open_readonly(paths)?;
    let mut stmt=conn.prepare("SELECT id,params_json FROM job INDEXED BY idx_job_track_status_type_created WHERE track='youtube_recurring' AND status='queued' AND type='youtube_subscription_refresh_v1' LIMIT 20001")?;
    let mut rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);
    let mut legacy=conn.prepare("SELECT id,params_json FROM job INDEXED BY idx_job_legacy_typed_keyset WHERE status='queued' AND type='youtube_subscription_refresh_v1' AND (track IS NULL OR track='') LIMIT 20001")?;
    rows.extend(
        legacy
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?,
    );
    if rows.len() > 20000 {
        return Err(EngineError::InstallFailed(
            "refresh historical adoption exceeds bounded metadata limit".into(),
        ));
    }
    Ok(rows)
}

fn group_pending_rows(rows: Vec<(String, String)>) -> HashMap<String, Vec<(String, String)>> {
    let mut by_sid: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for (id, raw) in rows {
        if let Ok(p) = serde_json::from_str::<YoutubeSubscriptionRefreshV1Params>(&raw) {
            let candidates = by_sid.entry(p.subscription_id).or_default();
            if candidates.len() < 256 {
                candidates.push((id, raw));
            }
        }
    }
    by_sid
}

fn snapshot(paths: &AppPaths, sid: &str) -> Result<Vec<(String, String)>> {
    let mut cache = PENDING
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| EngineError::InstallFailed("refresh pending registry poisoned".into()))?;
    let root = paths.db_dir();
    if !cache.contains_key(&root) {
        let rows=load_pending_rows(paths)?;
        let by_sid=group_pending_rows(rows);
        cache.insert(root.clone(), by_sid);
    }
    Ok(cache[&root].get(sid).cloned().unwrap_or_default())
}

fn remember(paths: &AppPaths, row: &JobRow, sid: &str) {
    if let Ok(mut cache) = PENDING.get_or_init(Default::default).lock() {
        let entries = cache
            .entry(paths.db_dir())
            .or_default()
            .entry(sid.to_string())
            .or_default();
        if entries.len() >= 256 {
            entries.remove(0);
        }
        entries.push((row.id.clone(), row.params_json.clone()));
    }
}

pub(super) fn prepare(
    paths: &AppPaths,
    raw: &str,
    guard: &config::YoutubeAuthRevisionGuard,
) -> Result<Prepared> {
    let p: YoutubeSubscriptionRefreshV1Params = serde_json::from_str(raw)?;
    let candidates = snapshot(paths, &p.subscription_id)?;
    let conn = db::open_readonly(paths)?;
    let wanted = context(&conn, &p, guard)?;
    drop(conn);
    // All filesystem reads occur after dropping the reader and before writer admission.
    let candidates = candidates
        .into_iter()
        .filter(|(id, _)| no_secret(paths, id))
        .collect();
    Ok(Prepared {
        context: wanted,
        candidates,
    })
}

pub(super) fn prepare_claim(
    paths: &AppPaths,
    id: &str,
    raw: &str,
    guard: &config::YoutubeAuthRevisionGuard,
) -> Result<Prepared> {
    let mut prepared = prepare(paths, raw, guard)?;
    let conn = db::open_readonly(paths)?;
    let secret = read::<bool>(&conn, &key("secret", id))?.unwrap_or(false);
    drop(conn);
    if !no_secret(paths, id) || secret || !prepared.context.snapshot_known {
        prepared.candidates.clear();
    }
    Ok(prepared)
}

fn equivalent(
    conn: &rusqlite::Connection,
    raw: &str,
    wanted: &Context,
    guard: &config::YoutubeAuthRevisionGuard,
) -> bool {
    wanted.snapshot_known
        && serde_json::from_str::<YoutubeSubscriptionRefreshV1Params>(raw)
            .ok()
            .and_then(|p| context(conn, &p, guard).ok())
            .is_some_and(|v| v == *wanted)
}

pub(super) fn enqueue(
    paths: &AppPaths,
    p: &YoutubeSubscriptionRefreshV1Params,
    raw: String,
    batch: Option<String>,
    manual: bool,
    explicit_secret: bool,
) -> Result<JobRow> {
    let _admission = ADMISSION
        .lock()
        .map_err(|_| EngineError::InstallFailed("refresh admission lock poisoned".into()))?;
    let guard = config::guard_youtube_auth_revision(paths)?;
    let prepared = prepare(paths, &raw, &guard)?;
    let mut conn = db::write_context(paths)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if canonical(&tx, &p.subscription_id)? != prepared.context.canonical {
        return Err(EngineError::InstallFailed(
            "refresh source changed before enqueue".into(),
        ));
    }
    let pending_key = key(
        "pending",
        &format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&prepared.context)?)
        ),
    );
    let mut candidates = prepared.candidates;
    if let Some(id) = read::<String>(&tx, &pending_key)? {
        if let Some(raw) = tx
            .query_row(
                "SELECT params_json FROM job WHERE id=?1 AND status='queued'",
                [&id],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            // Registry IDs are accepted only if present in the preflight secret-free snapshot.
            if candidates.iter().any(|(old, _)| old == &id) {
                candidates.insert(0, (id, raw));
            }
        }
    }
    if !explicit_secret {
        for (id, expected) in &candidates {
            if read::<bool>(&tx, &key("secret", id))?.unwrap_or(false) {
                continue;
            }
            let current: Option<(String, String)> = tx
                .query_row(
                    "SELECT status,params_json FROM job WHERE id=?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if !matches!(current,Some((ref status,ref params)) if status=="queued" && params==expected)
                || !equivalent(&tx, expected, &prepared.context, &guard)
            {
                continue;
            }
            let mut intent = read::<Intent>(&tx, &key("intent", id))?.unwrap_or_default();
            intent.revision = intent.revision.checked_add(1).ok_or_else(|| {
                EngineError::InstallFailed("refresh intent revision exhausted".into())
            })?;
            intent.manual |= manual;
            write(&tx, &key("intent", id), &intent)?;
            if manual {
                remember_manual(&tx, id)?;
            }
            write(&tx, &pending_key, id)?;
            let row = tx.query_row(JOB_SELECT_BY_ID, [id], job_row_from_query_row)?;
            tx.commit()?;
            return Ok(row);
        }
    }
    let row = enqueue_with_type_item_batch_track_and_id_conn(
        &tx,
        paths,
        JobType::YoutubeSubscriptionRefreshV1,
        raw,
        None,
        batch,
        JobTrack::YoutubeRecurring,
        Uuid::new_v4().to_string(),
    )?;
    write(
        &tx,
        &key("intent", &row.id),
        &Intent {
            revision: 1,
            manual,
        },
    )?;
    if explicit_secret {
        write(&tx, &key("secret", &row.id), &true)?;
    }
    if manual {
        remember_manual(&tx, &row.id)?;
    }
    if !explicit_secret {
        write(&tx, &pending_key, &row.id)?;
    }
    tx.commit()?;
    drop(conn);
    remember(paths, &row, &p.subscription_id);
    Ok(row)
}

// Same projection/order as job_row_from_query_row; kept local to avoid changing generic jobs.
const JOB_SELECT_BY_ID:&str="SELECT id,item_id,batch_id,type,status,progress,error,created_at_ms,started_at_ms,finished_at_ms,logs_path,params_json,target_title,retry_of_job_id,retry_replacement_job_id,track,attempt_no FROM job WHERE id=?1";

pub(super) fn freeze_claim(
    conn: &rusqlite::Connection,
    id: &str,
    prepared: &Prepared,
    guard: &config::YoutubeAuthRevisionGuard,
) -> Result<()> {
    require_single_refresh(conn, id)?;
    let raw: String = conn.query_row("SELECT params_json FROM job WHERE id=?1", [id], |r| {
        r.get(0)
    })?;
    let p: YoutubeSubscriptionRefreshV1Params = serde_json::from_str(&raw)?;
    if context(conn, &p, guard)? != prepared.context {
        return Err(EngineError::InstallFailed(
            "refresh execution context changed before claim".into(),
        ));
    }
    let (attempt, started): (i64, i64) = conn.query_row(
        "SELECT attempt_no,started_at_ms FROM job WHERE id=?1 AND status='running'",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut frozen = Vec::new();
    for (other, raw) in &prepared.candidates {
        if read::<bool>(conn, &key("secret", other))?.unwrap_or(false) {
            continue;
        }
        if other == id || !equivalent(conn, raw, &prepared.context, guard) {
            continue;
        }
        let actual: Option<(String, i64)> = conn
            .query_row(
                "SELECT params_json,attempt_no FROM job WHERE id=?1 AND status='queued'",
                [other],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((actual, attempt)) = actual else {
            continue;
        };
        if actual != *raw {
            continue;
        }
        frozen.push(Frozen {
            id: other.clone(),
            params: raw.clone(),
            attempt,
            intent_revision: read::<Intent>(conn, &key("intent", other))?
                .unwrap_or_default()
                .revision,
        });
    }
    write(
        conn,
        &key("claim", id),
        &Claim {
            context: prepared.context.clone(),
            attempt,
            started,
            frozen,
        },
    )?;
    conn.execute("DELETE FROM meta WHERE key=?1", [key("claim_error", id)])?;
    let manual = read::<Intent>(conn, &key("intent", id))?
        .unwrap_or_default()
        .manual;
    let streak = read::<u64>(conn, &key("manual_streak", "all"))?.unwrap_or(0);
    write(
        conn,
        &key("manual_streak", "all"),
        &if manual { streak.saturating_add(1) } else { 0 },
    )?;
    Ok(())
}

pub(super) fn prioritize(
    conn: &rusqlite::Connection,
    rows: &mut Vec<(String, String, String)>,
) -> Result<()> {
    let streak = read::<u64>(conn, &key("manual_streak", "all"))?.unwrap_or(0);
    let ids = read::<Vec<String>>(conn, &key("manual_queue", "all"))?.unwrap_or_default();
    let mut manual = Vec::new();
    for id in ids.into_iter().take(256) {
        if let Some(row)=conn.query_row("SELECT id,type,params_json FROM job WHERE id=?1 AND status='queued' AND type='youtube_subscription_refresh_v1'",[&id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()? {manual.push(row);}
    }
    if streak < 3 || rows.is_empty() {
        manual.append(rows);
        *rows = manual;
    }
    Ok(())
}

pub(super) fn is_manual(conn: &rusqlite::Connection, id: &str) -> Result<bool> {
    Ok(read::<Intent>(conn, &key("intent", id))?
        .unwrap_or_default()
        .manual)
}

pub(super) fn order_background(
    conn: &rusqlite::Connection,
    rows: &mut Vec<(String, String, String)>,
) -> Result<()> {
    let mut keys = HashMap::new();
    for (id, _, _) in rows.iter() {
        let order:(i64,i64,i64)=conn.query_row("SELECT COALESCE((SELECT MIN(c.created_at_ms) FROM job c INDEXED BY idx_job_batch_created WHERE c.batch_id=j.batch_id AND j.batch_id<>'' AND c.status='queued' AND c.type='youtube_subscription_refresh_v1'),j.created_at_ms),CASE WHEN INSTR(LOWER(COALESCE(s.source_url,'')),'/playlist')>0 OR INSTR(LOWER(COALESCE(s.source_url,'')),'list=')>0 THEN 1 ELSE 0 END,j.created_at_ms FROM job j LEFT JOIN youtube_subscription s ON s.id=CASE WHEN json_valid(j.params_json) THEN json_extract(j.params_json,'$.subscription_id') END WHERE j.id=?1",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        keys.insert(id.clone(), order);
    }
    rows.sort_by(|a, b| keys[&a.0].cmp(&keys[&b.0]).then_with(|| a.0.cmp(&b.0)));
    Ok(())
}

pub(super) fn background_offset(paths: &AppPaths) -> Result<u64> {
    let offsets = SCAN_OFFSETS
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| EngineError::InstallFailed("refresh scan cursor poisoned".into()))?;
    Ok(offsets.get(&paths.db_dir()).copied().unwrap_or(0))
}

pub(super) fn reset_scan(paths: &AppPaths) {
    if let Ok(mut offsets) = SCAN_OFFSETS.get_or_init(Default::default).lock() {
        offsets.insert(paths.db_dir(), 0);
    }
}

pub(super) fn advance_held_background_window(paths: &AppPaths) -> Result<()> {
    let conn = db::open_readonly(paths)?;
    let exhausted = read::<u64>(&conn, &key("manual_streak", "all"))?.unwrap_or(0) >= 3;
    drop(conn);
    if exhausted {
        let mut offsets = SCAN_OFFSETS
            .get_or_init(Default::default)
            .lock()
            .map_err(|_| EngineError::InstallFailed("refresh scan cursor poisoned".into()))?;
        let offset = offsets.entry(paths.db_dir()).or_default();
        *offset = if *offset >= 20000 { 0 } else { *offset + 25 };
    }
    Ok(())
}

pub(super) fn require_single_refresh(conn: &rusqlite::Connection, id: &str) -> Result<()> {
    let other_running:i64=conn.query_row("SELECT COUNT(*) FROM job WHERE type='youtube_subscription_refresh_v1' AND status='running' AND id<>?1",[id],|r|r.get(0))?;
    if other_running != 0 {
        return Err(EngineError::InstallFailed(
            "another subscription refresh is already running".into(),
        ));
    }
    Ok(())
}

pub(super) fn record_claim_error(
    conn: &rusqlite::Connection,
    id: &str,
    message: &str,
) -> Result<()> {
    conn.execute("DELETE FROM meta WHERE key=?1", [key("claim", id)])?;
    write(conn, &key("claim_error", id), &message)
}

pub(super) fn validate_worker_claim(paths: &AppPaths, id: &str) -> Result<()> {
    let conn = db::open_readonly(paths)?;
    if let Some(error) = read::<String>(&conn, &key("claim_error", id))? {
        return Err(EngineError::InstallFailed(format!(
            "subscription refresh preflight failed: {error}"
        )));
    }
    let claim = read::<Claim>(&conn, &key("claim", id))?.ok_or_else(|| {
        EngineError::InstallFailed(
            "subscription refresh has no prepared claim context; no provider work started".into(),
        )
    })?;
    let actual: Option<(String, i64, i64)> = conn
        .query_row(
            "SELECT status,attempt_no,started_at_ms FROM job WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if actual != Some(("running".into(), claim.attempt, claim.started)) {
        return Err(EngineError::InstallFailed(
            "subscription refresh claim is no longer current".into(),
        ));
    }
    Ok(())
}

fn remember_manual(conn: &rusqlite::Connection, id: &str) -> Result<()> {
    let mut ids = read::<Vec<String>>(conn, &key("manual_queue", "all"))?.unwrap_or_default();
    // Remove terminal entries before applying the bounded registry limit.
    let mut retained = Vec::new();
    for old in ids {
        if conn
            .query_row("SELECT status='queued' FROM job WHERE id=?1", [&old], |r| {
                r.get::<_, bool>(0)
            })
            .optional()?
            .unwrap_or(false)
        {
            retained.push(old);
        }
    }
    ids = retained;
    if !ids.iter().any(|v| v == id) {
        ids.push(id.to_string());
    }
    if ids.len() > 256 {
        return Err(EngineError::InstallFailed(
            "too many pending manual refresh intents".into(),
        ));
    }
    write(conn, &key("manual_queue", "all"), &ids)
}

pub(super) fn commit_metadata(
    paths: &AppPaths,
    id: &str,
    upstream: i64,
    new_found: i64,
    queued: i64,
) -> Result<()> {
    commit_metadata_with_coverage(paths, id, Some(upstream), new_found, queued)
}

pub(super) fn commit_partial_metadata(
    paths: &AppPaths,
    id: &str,
    new_found: i64,
    queued: i64,
) -> Result<()> {
    commit_metadata_with_coverage(paths, id, None, new_found, queued)
}

fn commit_metadata_with_coverage(
    paths: &AppPaths,
    id: &str,
    upstream: Option<i64>,
    new_found: i64,
    queued: i64,
) -> Result<()> {
    let guard = config::guard_youtube_auth_revision(paths)?;
    let conn = db::open_readonly(paths)?;
    let claim = read::<Claim>(&conn, &key("claim", id))?;
    drop(conn);
    let mut conn = db::write_context(paths)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let claim = claim.ok_or_else(|| {
        EngineError::InstallFailed("refresh completion lacks an exact claim receipt".into())
    })?;
    let current: Option<(i64, i64, String)> = tx
        .query_row(
            "SELECT attempt_no,started_at_ms,status FROM job WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if current != Some((claim.attempt, claim.started, "running".into()))
        || canonical(&tx, &claim.context.sid)? != claim.context.canonical
    {
        return Err(EngineError::InstallFailed(
            "refresh changed or canceled before metadata commit".into(),
        ));
    }
    let changed=tx.execute("UPDATE youtube_subscription SET upstream_total=COALESCE(?1,upstream_total),last_new_found=?2,last_refresh_queued=?3,last_checked_at_ms=?4,consecutive_failures=0,last_error_at_ms=NULL,last_error_message=NULL,next_allowed_refresh_at_ms=NULL,source_status_changed_at_ms=CASE WHEN source_status='unavailable' THEN ?4 ELSE source_status_changed_at_ms END,source_status_change_source=CASE WHEN source_status='unavailable' THEN 'refresh_success' ELSE source_status_change_source END,source_status=CASE WHEN source_status='unavailable' THEN 'normal' ELSE source_status END,updated_at_ms=?4 WHERE id=?5 AND source_status<>'deleted'",params![upstream,new_found,queued,now_ms(),claim.context.sid])?;
    if changed != 1 {
        return Err(EngineError::InstallFailed(
            "refresh metadata commit affected no canonical source".into(),
        ));
    }
    // Changes in auth/preset content do not erase genuine metadata; they only forbid aliases.
    let p: YoutubeSubscriptionRefreshV1Params = tx
        .query_row("SELECT params_json FROM job WHERE id=?1", [id], |r| {
            r.get::<_, String>(0)
        })
        .map_err(EngineError::from)
        .and_then(|s| serde_json::from_str(&s).map_err(EngineError::from))?;
    if upstream.is_some() {
        let alias_allowed = context(&tx, &p, &guard)? == claim.context;
        write(&tx, &key("complete", id), &(claim, alias_allowed))?;
    } else {
        tx.execute("DELETE FROM meta WHERE key=?1", [key("complete", id)])?;
    }
    tx.commit()?;
    Ok(())
}

pub(super) fn coalesce_success(paths: &AppPaths, id: &str) -> Result<usize> {
    let guard = config::guard_youtube_auth_revision(paths)?;
    let conn = db::open_readonly(paths)?;
    let receipt = read::<(Claim, bool)>(&conn, &key("complete", id))?;
    drop(conn);
    let Some((claim, true)) = receipt else {
        return Ok(0);
    };
    // Never inspect credential files under writer admission.
    let frozen = claim
        .frozen
        .iter()
        .filter(|v| no_secret(paths, &v.id))
        .cloned()
        .collect::<Vec<_>>();
    if !no_secret(paths, id) {
        return Ok(0);
    }
    let mut conn = db::write_context(paths)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let winner: Option<(String, i64, i64)> = tx
        .query_row(
            "SELECT status,attempt_no,started_at_ms FROM job WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if winner != Some(("succeeded".into(), claim.attempt, claim.started))
        || canonical(&tx, &claim.context.sid)? != claim.context.canonical
    {
        return Ok(0);
    }
    let raw: String = tx.query_row("SELECT params_json FROM job WHERE id=?1", [id], |r| {
        r.get(0)
    })?;
    if !equivalent(&tx, &raw, &claim.context, &guard) {
        return Ok(0);
    }
    let mut count = 0;
    for request in frozen {
        if read::<bool>(&tx, &key("secret", &request.id))?.unwrap_or(false) {
            continue;
        }
        if read::<Intent>(&tx, &key("intent", &request.id))?
            .unwrap_or_default()
            .revision
            != request.intent_revision
        {
            continue;
        }
        let reason = format!("coalesced_by_success: {id}; request not separately executed");
        if tx.execute("UPDATE job SET status='canceled',error=?1,finished_at_ms=?2 WHERE id=?3 AND status='queued' AND params_json=?4 AND attempt_no=?5",params![reason,now_ms(),request.id,request.params,request.attempt])?==1 {
            write(&tx,&key("coalesced",&request.id),&serde_json::json!({"winner_job_id":id,"winner_attempt":claim.attempt,"winner_started_at_ms":claim.started,"intent_revision":request.intent_revision,"disposition":"coalesced_by_success","separate_execution":false}))?;count+=1;
        }
    }
    tx.commit()?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0341_partial_refresh_preserves_total_and_cannot_coalesce_full_requests() {
        let (_dir, paths, p) = fixture();
        db::write_context(&paths).unwrap().execute("UPDATE youtube_subscription SET upstream_total=9000 WHERE id='sid'", []).unwrap();
        let winner = legacy(&paths, &p, "partial-winner");
        let pending = legacy(&paths, &p, "full-pending");
        claim(&paths, &winner.id);
        commit_partial_metadata(&paths, &winner.id, 3, 0).unwrap();
        set_succeeded(&paths, &winner.id).unwrap();
        assert_eq!(coalesce_success(&paths, &winner.id).unwrap(), 0);
        assert_eq!(status(&paths, &pending.id), "queued");
        let conn = db::open_readonly(&paths).unwrap();
        let row: (i64,i64,i64) = conn.query_row("SELECT upstream_total,last_new_found,last_refresh_queued FROM youtube_subscription WHERE id='sid'", [], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?))).unwrap();
        assert_eq!(row, (9000,3,0));
        assert!(read::<(Claim,bool)>(&conn, &key("complete", &winner.id)).unwrap().is_none());
    }

    #[test]
    fn wp0341_refresh_request_coverage_distinguishes_full_and_every_explicit_limit() {
        let (_dir, paths, p) = fixture();
        let guard = config::guard_youtube_auth_revision(&paths).unwrap();
        let conn = db::open_readonly(&paths).unwrap();
        let full = context(&conn, &p, &guard).unwrap();
        assert_eq!(full.cap, 0);
        let mut bounded = p.clone();
        bounded.max_items = Some(1000);
        assert_ne!(context(&conn, &bounded, &guard).unwrap(), full);
        bounded.max_items = Some(1500);
        let capped = context(&conn, &bounded, &guard).unwrap();
        bounded.max_items = Some(1501);
        assert_ne!(context(&conn, &bounded, &guard).unwrap(), capped);
    }

    fn fixture() -> (
        tempfile::TempDir,
        AppPaths,
        YoutubeSubscriptionRefreshV1Params,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("app"));
        db::ensure_schema(&paths).unwrap();
        let conn = db::open(&paths).unwrap();
        conn.execute("INSERT INTO youtube_subscription(id,title,source_url,folder_map,created_at_ms,updated_at_ms) VALUES('sid','source','https://www.youtube.com/@fixture/videos','source',1,1)",[]).unwrap();
        drop(conn);
        let p = YoutubeSubscriptionRefreshV1Params {
            subscription_id: "sid".into(),
            source_display_name: Some("source".into()),
            source_page_url: Some("https://www.youtube.com/@fixture/videos".into()),
            max_items: None,
            output_dir: None,
            preset_id: None,
        };
        (dir, paths, p)
    }
    fn legacy(paths: &AppPaths, p: &YoutubeSubscriptionRefreshV1Params, id: &str) -> JobRow {
        let conn = db::open(paths).unwrap();
        enqueue_with_type_item_batch_track_and_id_conn(
            &conn,
            paths,
            JobType::YoutubeSubscriptionRefreshV1,
            serde_json::to_string(p).unwrap(),
            None,
            Some("old_cohort".into()),
            JobTrack::YoutubeRecurring,
            id.into(),
        )
        .unwrap()
    }
    fn queued(paths: &AppPaths, p: &YoutubeSubscriptionRefreshV1Params, manual: bool) -> JobRow {
        enqueue(
            paths,
            p,
            serde_json::to_string(p).unwrap(),
            Some("new_cohort".into()),
            manual,
            false,
        )
        .unwrap()
    }
    fn claim(paths: &AppPaths, id: &str) {
        assert!(matches!(
            claim_job_for_track(paths, id, JobTrack::YoutubeRecurring).unwrap(),
            DispatchClaimOutcome::Claimed { .. }
        ));
    }
    fn finish(paths: &AppPaths, id: &str) {
        commit_metadata(paths, id, 42, 2, 2).unwrap();
        set_succeeded(paths, id).unwrap();
    }
    fn status(paths: &AppPaths, id: &str) -> String {
        db::open_readonly(paths)
            .unwrap()
            .query_row("SELECT status FROM job WHERE id=?1", [id], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn wp0340_refresh_matching_admission_preserves_original_identity() {
        let (_dir, paths, p) = fixture();
        let old = legacy(&paths, &p, "original");
        let reused = queued(&paths, &p, true);
        assert_eq!(reused.id, old.id);
        assert_eq!(reused.params_json, old.params_json);
        assert_eq!(reused.batch_id, old.batch_id);
        assert_eq!(reused.created_at_ms, old.created_at_ms);
    }
    #[test]
    fn wp0340_refresh_parallel_admission_has_one_representative() {
        let (_dir, paths, p) = fixture();
        let a = paths.clone();
        let pa = p.clone();
        let t = thread::spawn(move || queued(&a, &pa, false).id);
        let b = queued(&paths, &p, true).id;
        assert_eq!(t.join().unwrap(), b);
    }
    #[test]
    fn wp0340_refresh_active_request_retains_one_followup() {
        let (_dir, paths, p) = fixture();
        let first = queued(&paths, &p, false);
        claim(&paths, &first.id);
        let followup = queued(&paths, &p, true);
        assert_ne!(followup.id, first.id);
        assert_eq!(queued(&paths, &p, false).id, followup.id);
    }
    #[test]
    fn wp0340_refresh_success_coalesces_without_fabricating_execution() {
        let (_dir, paths, p) = fixture();
        let winner = legacy(&paths, &p, "winner");
        let old = legacy(&paths, &p, "older_request");
        claim(&paths, &winner.id);
        finish(&paths, &winner.id);
        assert_eq!(coalesce_success(&paths, &winner.id).unwrap(), 1);
        let c = db::open_readonly(&paths).unwrap();
        let row:(String,String,Option<i64>,String,String)=c.query_row("SELECT status,error,started_at_ms,params_json,batch_id FROM job WHERE id='older_request'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap();
        assert_eq!(row.0, "canceled");
        assert!(row.1.contains("coalesced_by_success: winner"));
        assert_eq!(row.2, None);
        assert_eq!(row.3, old.params_json);
        assert_eq!(row.4, "old_cohort");
    }
    #[test]
    fn wp0340_refresh_postclaim_equal_clock_arrival_is_not_absorbed() {
        let (_dir, paths, p) = fixture();
        let winner = legacy(&paths, &p, "winner");
        claim(&paths, &winner.id);
        let later = legacy(&paths, &p, "later");
        db::open(&paths)
            .unwrap()
            .execute("UPDATE job SET created_at_ms=0 WHERE id='later'", [])
            .unwrap();
        finish(&paths, &winner.id);
        assert_eq!(coalesce_success(&paths, &winner.id).unwrap(), 0);
        assert_eq!(status(&paths, &later.id), "queued");
    }
    #[test]
    fn wp0340_refresh_postclaim_automatic_intent_revision_protects_followup() {
        let (_dir, paths, p) = fixture();
        let winner = legacy(&paths, &p, "winner");
        let sibling = legacy(&paths, &p, "sibling");
        claim(&paths, &winner.id);
        assert_eq!(queued(&paths, &p, false).id, sibling.id);
        finish(&paths, &winner.id);
        assert_eq!(coalesce_success(&paths, &winner.id).unwrap(), 0);
        assert_eq!(status(&paths, &sibling.id), "queued");
    }
    #[test]
    fn wp0340_refresh_postclaim_manual_promotion_protects_followup() {
        let (_dir, paths, p) = fixture();
        let winner = legacy(&paths, &p, "winner");
        let sibling = legacy(&paths, &p, "sibling");
        claim(&paths, &winner.id);
        assert_eq!(queued(&paths, &p, true).id, sibling.id);
        finish(&paths, &winner.id);
        assert_eq!(coalesce_success(&paths, &winner.id).unwrap(), 0);
    }
    #[test]
    fn wp0340_refresh_canceled_winner_cannot_commit_metadata() {
        let (_dir, paths, p) = fixture();
        let winner = queued(&paths, &p, false);
        claim(&paths, &winner.id);
        db::open(&paths)
            .unwrap()
            .execute("UPDATE job SET status='canceled' WHERE id=?1", [&winner.id])
            .unwrap();
        assert!(commit_metadata(&paths, &winner.id, 1, 0, 0).is_err());
        assert_eq!(coalesce_success(&paths, &winner.id).unwrap(), 0);
        let checked: Option<i64> = db::open_readonly(&paths)
            .unwrap()
            .query_row(
                "SELECT last_checked_at_ms FROM youtube_subscription WHERE id='sid'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(checked, None);
    }
    #[test]
    fn wp0340_refresh_failed_metadata_transaction_is_atomic() {
        let (_dir, paths, p) = fixture();
        let winner = queued(&paths, &p, false);
        claim(&paths, &winner.id);
        db::open(&paths).unwrap().execute_batch("CREATE TRIGGER fail_refresh BEFORE UPDATE OF last_checked_at_ms ON youtube_subscription BEGIN SELECT RAISE(ABORT,'owned metadata failure'); END").unwrap();
        assert!(commit_metadata(&paths, &winner.id, 42, 2, 2).is_err());
        let c = db::open_readonly(&paths).unwrap();
        let row: (Option<i64>, Option<i64>) = c
            .query_row(
                "SELECT upstream_total,last_checked_at_ms FROM youtube_subscription WHERE id='sid'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(row, (None, None));
        assert!(read::<(Claim, bool)>(&c, &key("complete", &winner.id))
            .unwrap()
            .is_none());
    }
    #[test]
    fn wp0340_refresh_unavailable_success_preserves_recovery_attribution() {
        let (_dir, paths, p) = fixture();
        db::open(&paths).unwrap().execute("UPDATE youtube_subscription SET source_status='unavailable',source_status_change_source='old_error' WHERE id='sid'",[]).unwrap();
        let winner = queued(&paths, &p, false);
        claim(&paths, &winner.id);
        finish(&paths, &winner.id);
        let row:(String,String,Option<i64>)=db::open_readonly(&paths).unwrap().query_row("SELECT source_status,source_status_change_source,source_status_changed_at_ms FROM youtube_subscription WHERE id='sid'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        assert_eq!(row.0, "normal");
        assert_eq!(row.1, "refresh_success");
        assert!(row.2.is_some());
    }
    #[test]
    fn wp0340_refresh_unknown_preset_and_different_cap_are_not_equivalent() {
        let (_dir, paths, mut p) = fixture();
        p.preset_id = Some("unknown_a".into());
        let a = queued(&paths, &p, false);
        p.preset_id = Some("unknown_b".into());
        let b = queued(&paths, &p, false);
        assert_ne!(a.id, b.id);
        p.preset_id = None;
        p.max_items = Some(10);
        let c = queued(&paths, &p, false);
        p.max_items = Some(20);
        assert_ne!(queued(&paths, &p, false).id, c.id);
    }
    #[test]
    fn wp0340_refresh_secret_marker_excludes_unpublished_cookie() {
        let (_dir, paths, p) = fixture();
        let winner = legacy(&paths, &p, "winner");
        let secret = legacy(&paths, &p, "secret");
        write(
            &db::open(&paths).unwrap(),
            &key("secret", &secret.id),
            &true,
        )
        .unwrap();
        claim(&paths, &winner.id);
        finish(&paths, &winner.id);
        assert_eq!(coalesce_success(&paths, &winner.id).unwrap(), 0);
        assert_eq!(status(&paths, &secret.id), "queued");
    }
    #[test]
    fn wp0340_refresh_source_change_refuses_metadata_and_aliases() {
        let (_dir, paths, p) = fixture();
        let winner = queued(&paths, &p, false);
        claim(&paths, &winner.id);
        db::open(&paths).unwrap().execute("UPDATE youtube_subscription SET source_url='https://www.youtube.com/@other/videos' WHERE id='sid'",[]).unwrap();
        assert!(commit_metadata(&paths, &winner.id, 42, 0, 0).is_err());
        assert_eq!(coalesce_success(&paths, &winner.id).unwrap(), 0);
    }
    #[test]
    fn wp0340_refresh_malformed_meta_is_not_absent_legacy_state() {
        let (_dir, paths, _p) = fixture();
        let c = db::open(&paths).unwrap();
        c.execute(
            "INSERT INTO meta(key,value) VALUES(?1,'{broken')",
            [key("manual_streak", "all")],
        )
        .unwrap();
        assert!(read::<u64>(&c, &key("manual_streak", "all")).is_err());
    }
    #[test]
    fn wp0340_refresh_fairness_does_not_consume_quota_on_peek() {
        let (_dir, paths, p) = fixture();
        let background = legacy(&paths, &p, "background");
        let c = db::open(&paths).unwrap();
        write(&c, &key("manual_streak", "all"), &3_u64).unwrap();
        drop(c);
        let mut different = p.clone();
        different.max_items = Some(20);
        let manual = queued(&paths, &different, true);
        let c = db::open_readonly(&paths).unwrap();
        let mut rows = vec![(
            background.id,
            "youtube_subscription_refresh_v1".into(),
            background.params_json,
        )];
        prioritize(&c, &mut rows).unwrap();
        assert_eq!(rows.len(), 1);
        assert_ne!(rows[0].0, manual.id);
        assert_eq!(
            read::<u64>(&c, &key("manual_streak", "all")).unwrap(),
            Some(3)
        );
    }
    #[test]
    fn wp0340_refresh_held_window_advances_before_manual_fallback() {
        let (_dir, paths, p) = fixture();
        legacy(&paths, &p, "old");
        let c = db::open(&paths).unwrap();
        write(&c, &key("manual_streak", "all"), &3_u64).unwrap();
        drop(c);
        advance_held_background_window(&paths).unwrap();
        assert_eq!(background_offset(&paths).unwrap(), 25);
    }
    #[test]
    fn wp0340_refresh_zero_row_success_helper_does_not_prove_winner() {
        let (_dir, paths, p) = fixture();
        let winner = legacy(&paths, &p, "winner");
        let sibling = legacy(&paths, &p, "sibling");
        claim(&paths, &winner.id);
        commit_metadata(&paths, &winner.id, 42, 0, 0).unwrap();
        db::open(&paths)
            .unwrap()
            .execute("UPDATE job SET status='canceled' WHERE id='winner'", [])
            .unwrap();
        set_succeeded(&paths, &winner.id).unwrap();
        assert_eq!(coalesce_success(&paths, &winner.id).unwrap(), 0);
        assert_eq!(status(&paths, &sibling.id), "queued");
    }
    #[test]
    fn wp0340_refresh_retried_sibling_attempt_is_not_absorbed() {
        let (_dir, paths, p) = fixture();
        let winner = legacy(&paths, &p, "winner");
        let sibling = legacy(&paths, &p, "sibling");
        claim(&paths, &winner.id);
        db::open(&paths)
            .unwrap()
            .execute(
                "UPDATE job SET attempt_no=attempt_no+1 WHERE id='sibling'",
                [],
            )
            .unwrap();
        finish(&paths, &winner.id);
        assert_eq!(coalesce_success(&paths, &winner.id).unwrap(), 0);
        assert_eq!(status(&paths, &sibling.id), "queued");
    }
    #[test]
    fn wp0340_refresh_preset_content_change_excludes_siblings() {
        let (_dir, paths, p) = fixture();
        let winner = legacy(&paths, &p, "winner");
        let sibling = legacy(&paths, &p, "sibling");
        claim(&paths, &winner.id);
        config::update_download_presets_config(&paths, |mut v| {
            v.presets[0].yt_dlp_sleep_requests += 1;
            Ok(v)
        })
        .unwrap();
        finish(&paths, &winner.id);
        assert_eq!(coalesce_success(&paths, &winner.id).unwrap(), 0);
        assert_eq!(status(&paths, &sibling.id), "queued");
    }
    #[test]
    fn wp0340_refresh_explicit_cookie_requests_keep_separate_rows() {
        let (_dir, paths, p) = fixture();
        let a = enqueue(
            &paths,
            &p,
            serde_json::to_string(&p).unwrap(),
            None,
            true,
            true,
        )
        .unwrap();
        let b = enqueue(
            &paths,
            &p,
            serde_json::to_string(&p).unwrap(),
            None,
            true,
            true,
        )
        .unwrap();
        assert_ne!(a.id, b.id);
    }
    #[test]
    fn wp0340_refresh_missing_context_reaches_ordinary_worker_claim() {
        let (_dir, paths, _p) = fixture();
        let c = db::open(&paths).unwrap();
        let row = enqueue_with_type_item_batch_track_and_id_conn(
            &c,
            &paths,
            JobType::YoutubeSubscriptionRefreshV1,
            "{broken".into(),
            None,
            None,
            JobTrack::YoutubeRecurring,
            "malformed".into(),
        )
        .unwrap();
        drop(c);
        claim(&paths, &row.id);
        assert_eq!(status(&paths, &row.id), "running");
        assert!(validate_worker_claim(&paths, &row.id)
            .unwrap_err()
            .to_string()
            .contains("preflight failed"));
    }
    #[test]
    fn wp0340_refresh_deleted_source_is_not_enqueued() {
        let (_dir, paths, p) = fixture();
        db::open(&paths)
            .unwrap()
            .execute(
                "UPDATE youtube_subscription SET source_status='deleted' WHERE id='sid'",
                [],
            )
            .unwrap();
        assert!(enqueue(
            &paths,
            &p,
            serde_json::to_string(&p).unwrap(),
            None,
            true,
            false
        )
        .is_err());
    }
    #[test]
    fn wp0340_refresh_idle_and_underquota_scan_never_admits_writer() {
        let (_dir, paths, _p) = fixture();
        let runtime = db::AppDatabase::for_paths(&paths).unwrap();
        let writes = |snapshot: db::DatabaseRuntimeSnapshot| {
            snapshot
                .recent_receipts
                .into_iter()
                .filter(|r| matches!(r.mode, db::DatabaseMode::Write))
                .map(|r| r.operation_id)
                .collect::<Vec<_>>()
        };
        let before = writes(runtime.snapshot());
        advance_held_background_window(&paths).unwrap();
        advance_held_background_window(&paths).unwrap();
        assert_eq!(writes(runtime.snapshot()), before);
    }
    #[test]
    fn wp0340_refresh_singleton_includes_running_legacy_null_track() {
        let (_dir, paths, p) = fixture();
        legacy(&paths, &p, "legacy_running");
        let mut other = p.clone();
        other.max_items = Some(5);
        let next = legacy(&paths, &other, "next");
        db::open(&paths).unwrap().execute("UPDATE job SET status='running',started_at_ms=1,track=NULL WHERE id='legacy_running'",[]).unwrap();
        assert!(claim_job_for_track(&paths, &next.id, JobTrack::YoutubeRecurring).is_err());
        assert_eq!(status(&paths, &next.id), "queued");
    }
    #[test]
    fn wp0340_refresh_fourth_actual_claim_serves_background() {
        let (_dir, paths, p) = fixture();
        let background = legacy(&paths, &p, "background");
        for cap in 1..=4 {
            let mut manual = p.clone();
            manual.max_items = Some(cap);
            queued(&paths, &manual, true);
        }
        for _ in 0..3 {
            let rows = fetch_queued_jobs_for_track_and_type(
                &paths,
                JobTrack::YoutubeRecurring,
                JobType::YoutubeSubscriptionRefreshV1.as_str(),
                25,
            )
            .unwrap();
            assert_ne!(rows[0].0, background.id);
            claim(&paths, &rows[0].0);
            db::open(&paths)
                .unwrap()
                .execute("UPDATE job SET status='canceled' WHERE id=?1", [&rows[0].0])
                .unwrap();
        }
        let rows = fetch_queued_jobs_for_track_and_type(
            &paths,
            JobTrack::YoutubeRecurring,
            JobType::YoutubeSubscriptionRefreshV1.as_str(),
            25,
        )
        .unwrap();
        assert_eq!(rows[0].0, background.id);
    }
    #[test]
    fn wp0340_refresh_legacy_null_and_blank_background_precedes_manual_quota() {
        for blank in [false, true] {
            let (_dir, paths, p) = fixture();
            let old = legacy(&paths, &p, "legacy_old");
            let c = db::open(&paths).unwrap();
            if blank {
                c.execute("UPDATE job SET track='' WHERE id='legacy_old'", [])
                    .unwrap();
            } else {
                c.execute("UPDATE job SET track=NULL WHERE id='legacy_old'", [])
                    .unwrap();
            }
            drop(c);
            let mut other = p.clone();
            other.max_items = Some(20);
            queued(&paths, &other, true);
            write(
                &db::open(&paths).unwrap(),
                &key("manual_streak", "all"),
                &3_u64,
            )
            .unwrap();
            let rows = fetch_queued_jobs_for_track_and_type(
                &paths,
                JobTrack::YoutubeRecurring,
                JobType::YoutubeSubscriptionRefreshV1.as_str(),
                25,
            )
            .unwrap();
            assert_eq!(rows[0].0, old.id);
        }
    }
    #[test]
    fn wp0340_refresh_existing_secret_directory_is_not_absence() {
        let (_dir, paths, _p) = fixture();
        let target = paths.job_cookie_secret_path("owned_fixture");
        std::fs::create_dir_all(&target).unwrap();
        assert!(!no_secret(&paths, "owned_fixture"));
        assert!(no_secret(&paths, "absent"));
    }

    #[test]
    fn wp0340_refresh_missing_context_singleton_is_still_enforced() {
        for track in [None, Some(""), Some("youtube_recurring")] {
            let (_dir, paths, p) = fixture();
            legacy(&paths, &p, "active");
            let conn = db::open(&paths).unwrap();
            conn.execute(
                "UPDATE job SET status='running',started_at_ms=1,track=?1 WHERE id='active'",
                [track],
            )
            .unwrap();
            enqueue_with_type_item_batch_track_and_id_conn(
                &conn,
                &paths,
                JobType::YoutubeSubscriptionRefreshV1,
                "{broken".into(),
                None,
                None,
                JobTrack::YoutubeRecurring,
                "malformed".into(),
            )
            .unwrap();
            drop(conn);
            assert!(claim_job_for_track(&paths, "malformed", JobTrack::YoutubeRecurring).is_err());
            assert_eq!(status(&paths, "malformed"), "queued");
        }
    }
    #[test]
    fn wp0340_refresh_auth_revision_change_excludes_siblings() {
        let (_dir, paths, p) = fixture();
        let winner = legacy(&paths, &p, "winner");
        let sibling = legacy(&paths, &p, "sibling");
        claim(&paths, &winner.id);
        let before = config::youtube_auth_revision(&paths).unwrap();
        config::save_youtube_auth_config(
            &paths,
            &config::YoutubeAuthConfig {
                browser_cookie_source: Some("firefox".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let after = config::youtube_auth_revision(&paths).unwrap();
        assert_ne!(before.credential_generation, after.credential_generation);
        assert_ne!(before.credential_fingerprint, after.credential_fingerprint);
        finish(&paths, &winner.id);
        assert_eq!(coalesce_success(&paths, &winner.id).unwrap(), 0);
        assert_eq!(status(&paths, &sibling.id), "queued");
    }
    #[test]
    fn wp0340_refresh_completion_receipt_failure_rolls_back_counts_preserves_children() {
        let (_dir, paths, p) = fixture();
        let winner = queued(&paths, &p, false);
        claim(&paths, &winner.id);
        let conn = db::open(&paths).unwrap();
        let child = enqueue_with_type_item_batch_track_and_id_conn(
            &conn,
            &paths,
            JobType::DownloadDirectUrl,
            "{\"url\":\"https://www.youtube.com/watch?v=fixture0001\"}".into(),
            None,
            Some("original_child_batch".into()),
            JobTrack::YoutubeRecurring,
            "already_queued_child".into(),
        )
        .unwrap();
        conn.execute_batch("CREATE TRIGGER fail_completion BEFORE INSERT ON meta WHEN NEW.key LIKE 'youtube_refresh_v1:complete:%' BEGIN SELECT RAISE(ABORT,'owned receipt failure'); END").unwrap();
        drop(conn);
        assert!(commit_metadata(&paths, &winner.id, 42, 2, 2).is_err());
        let conn = db::open_readonly(&paths).unwrap();
        let row: (Option<i64>, Option<i64>) = conn
            .query_row(
                "SELECT upstream_total,last_checked_at_ms FROM youtube_subscription WHERE id='sid'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(row, (None, None));
        assert!(read::<(Claim, bool)>(&conn, &key("complete", &winner.id))
            .unwrap()
            .is_none());
        let original: (String, String, Option<String>) = conn
            .query_row(
                "SELECT status,params_json,batch_id FROM job WHERE id=?1",
                [&child.id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            original,
            ("queued".into(), child.params_json, child.batch_id)
        );
        assert!(read::<Claim>(&conn, &key("claim", &winner.id))
            .unwrap()
            .is_some());
    }

    #[test]
    fn wp0340_refresh_pending_reader_released_before_grouping() {
        let (_dir,paths,p)=fixture();legacy(&paths,&p,"tracked");legacy(&paths,&p,"legacy");
        db::open(&paths).unwrap().execute("UPDATE job SET track=NULL WHERE id='legacy'",[]).unwrap();
        let runtime=db::AppDatabase::for_paths(&paths).unwrap();assert_eq!(runtime.snapshot().active_readers,0);
        let rows=load_pending_rows(&paths).unwrap();assert_eq!(rows.len(),2);assert_eq!(runtime.snapshot().active_readers,0,"Reader must return before JSON grouping/cache publication");
        let grouped=group_pending_rows(rows);assert_eq!(grouped["sid"].len(),2);assert_eq!(runtime.snapshot().active_readers,0);
    }

    #[test]
    fn wp0340_refresh_pending_group_preserves_invalid_rows_order_and_per_source_cap() {
        let mut rows=vec![("malformed".into(),"{".into()),("missing".into(),"{}".into())];
        let expected=(0..260).map(|n|(format!("id-{n}"),serde_json::json!({"subscription_id":"sid","marker":n}).to_string())).collect::<Vec<_>>();rows.extend(expected.clone());let other=serde_json::json!({"subscription_id":"other"}).to_string();rows.push(("other".into(),other.clone()));
        let grouped=group_pending_rows(rows);assert_eq!(grouped.len(),2);assert_eq!(grouped["sid"],expected[..256]);assert_eq!(grouped["other"],vec![("other".to_string(),other)]);
    }

    #[test]
    fn wp0340_refresh_pending_read_error_releases_reader_and_does_not_publish_cache() {
        let (_dir,paths,p)=fixture();legacy(&paths,&p,"bad");db::open(&paths).unwrap().execute("UPDATE job SET params_json=CAST('not-text' AS BLOB) WHERE id='bad'",[]).unwrap();
        let runtime=db::AppDatabase::for_paths(&paths).unwrap();let error=snapshot(&paths,"sid").unwrap_err();assert!(matches!(error,EngineError::Database(rusqlite::Error::InvalidColumnType(..))));assert_eq!(runtime.snapshot().active_readers,0);
        assert!(!PENDING.get().unwrap().lock().unwrap().contains_key(&paths.db_dir()));
        db::open(&paths).unwrap().execute("UPDATE job SET params_json=?1 WHERE id='bad'",[serde_json::to_string(&p).unwrap()]).unwrap();let first=snapshot(&paths,"sid").unwrap();assert_eq!(first.len(),1);
        let reads=|state:db::DatabaseRuntimeSnapshot|state.recent_receipts.into_iter().filter(|row|matches!(row.mode,db::DatabaseMode::Read)).map(|row|row.operation_id).collect::<Vec<_>>();let before=reads(runtime.snapshot());assert_eq!(snapshot(&paths,"sid").unwrap(),first);assert_eq!(reads(runtime.snapshot()),before,"Cached snapshot must not acquire a new reader");
    }
}
