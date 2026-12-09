//! WP-0357: the `vvtile` scheme that serves Sourcebook gallery tiles to the main webview, and
//! the tile cache folder commands. The cache itself is the crate `voxvulgi_tiles`; this file
//! resolves an item to a tile source and turns cache events into diagnostics trace rows
//! (VV-0357-TD-003 to TD-020, TD-024, TD-025). Nothing here writes the database.

use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, OnceLock,
    },
    time::Duration,
};

use serde_json::json;
use tauri::{http, Manager, Runtime, State, UriSchemeContext, UriSchemeResponder};
use voxvulgi_engine::{
    library, paths::AppPaths, surreal_desktop_localization::localization_profile_file, surreal_trial::SurrealTrial,
};
use voxvulgi_tiles::{
    fnv1a32_hex, CounterSnapshot, FfmpegGenerator, Priority, Resolution, TileCache, TileConfig,
    TileEvent, TileKey, TileKind, TileOutcome, TileSource,
};

use super::Startup;

pub(super) const SCHEME: &str = "vvtile";
/// The app's own WebView origin (`uiPreferences.ts` pins it for the preference migration).
const APP_ORIGIN: &str = "http://tauri.localhost";
const OVERRIDE_FILE: &str = "sourcebook_tile_cache_dir.txt";
const FREE_SPACE_TIMEOUT: Duration = Duration::from_secs(2);

static TILES: OnceLock<TileCache> = OnceLock::new();
static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

#[derive(Debug, PartialEq)]
pub(super) struct TileRequest {
    key: TileKey,
    priority: Priority,
}

#[derive(Debug, PartialEq)]
pub(super) enum Answer {
    Tile { bytes: Vec<u8>, kind: TileKind },
    BadRequest,
    Forbidden,
    NotFound(&'static str),
    MethodNotAllowed,
    Unavailable(&'static str),
}

/// The scheme handler. It answers at once from the callback thread (treated as the UI thread)
/// and moves every file, store and ffmpeg step to a blocking worker.
pub(super) fn handle<R: Runtime>(
    ctx: UriSchemeContext<'_, R>, request: http::Request<Vec<u8>>, responder: UriSchemeResponder,
) {
    let origin = request.headers().get(http::header::ORIGIN).and_then(|value| value.to_str().ok()).map(str::to_owned);
    let tile = match check_request(ctx.webview_label(), request.method(), request.uri()) {
        Ok(tile) => tile,
        Err(answer) => return responder.respond(response(answer, origin.as_deref())),
    };
    if SHUTTING_DOWN.load(Ordering::Acquire) {
        return responder.respond(response(Answer::Unavailable("shutting_down"), origin.as_deref()));
    }
    let app = ctx.app_handle().clone();
    tauri::async_runtime::spawn_blocking(move || serve(&app, tile, origin, responder));
}

/// Caller, method and URL checks, in that order: another webview 403, another method 405, a
/// malformed URL 400.
pub(super) fn check_request(label: &str, method: &http::Method, uri: &http::Uri) -> Result<TileRequest, Answer> {
    if label != "main" {
        return Err(Answer::Forbidden);
    }
    if method != http::Method::GET {
        return Err(Answer::MethodNotAllowed);
    }
    parse_request(uri.path(), uri.query()).ok_or(Answer::BadRequest)
}

/// `/<tier>/<item id>` with `v=<8 lowercase hex>&p=<view|ahead>`; the item id is percent-decoded
/// before its character check, so an encoded slash or dot is refused.
pub(super) fn parse_request(path: &str, query: Option<&str>) -> Option<TileRequest> {
    let mut segments = path.strip_prefix('/')?.split('/');
    let (tier, raw_id) = (segments.next()?, segments.next()?);
    if segments.next().is_some() {
        return None;
    }
    let item_id = percent_decode(raw_id)?;
    let (mut version, mut priority) = (None, None);
    for pair in query?.split('&') {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        let slot = match name {
            "v" => &mut version,
            "p" => &mut priority,
            _ => continue,
        };
        if slot.replace(value).is_some() {
            return None;
        }
    }
    let key = TileKey::parse(&item_id, tier, version?).ok()?;
    Some(TileRequest { key, priority: Priority::parse(priority?)? })
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = std::str::from_utf8(bytes.get(at + 1..at + 3)?).ok()?;
            decoded.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
        } else {
            decoded.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

/// `Access-Control-Allow-Origin` is the app origin, and only for a request from it; never `*`.
pub(super) fn allowed_origin(origin: Option<&str>) -> Option<&'static str> {
    (origin == Some(APP_ORIGIN)).then_some(APP_ORIGIN)
}

pub(super) fn response(answer: Answer, origin: Option<&str>) -> http::Response<Vec<u8>> {
    use http::header;
    let mut builder = http::Response::builder();
    if answer != Answer::Forbidden {
        builder = builder.header(header::VARY, "Origin").header(header::ACCESS_CONTROL_EXPOSE_HEADERS, "X-VV-Tile");
        if let Some(allowed) = allowed_origin(origin) {
            builder = builder.header(header::ACCESS_CONTROL_ALLOW_ORIGIN, allowed);
        }
    }
    let no_store = |builder: http::response::Builder| builder.header(header::CACHE_CONTROL, "no-store");
    let (builder, status, body) = match answer {
        Answer::Tile { bytes, kind } => (
            builder.header(header::CONTENT_TYPE, "image/jpeg")
                .header(header::CACHE_CONTROL, "private, max-age=31536000, immutable")
                .header("X-VV-Tile", kind.as_str()),
            200,
            bytes,
        ),
        Answer::BadRequest => (no_store(builder).header("X-VV-Tile", "bad_request"), 400, Vec::new()),
        Answer::Forbidden => (builder, 403, Vec::new()),
        Answer::NotFound(reason) => (no_store(builder).header("X-VV-Tile", reason), 404, Vec::new()),
        Answer::MethodNotAllowed => (no_store(builder).header(header::ALLOW, "GET"), 405, Vec::new()),
        Answer::Unavailable(reason) => (
            no_store(builder).header(header::RETRY_AFTER, "1").header("X-VV-Tile", reason),
            503,
            Vec::new(),
        ),
    };
    builder.status(status).body(body).unwrap_or_else(|_| {
        let mut fallback = http::Response::new(Vec::new());
        *fallback.status_mut() = http::StatusCode::INTERNAL_SERVER_ERROR;
        fallback
    })
}

fn answer_for(outcome: TileOutcome) -> Answer {
    match outcome {
        TileOutcome::Ready { bytes, kind } => Answer::Tile { bytes, kind },
        TileOutcome::NotFound(reason) => Answer::NotFound(reason.as_str()),
        TileOutcome::Failed(_) => Answer::NotFound("failed"),
        TileOutcome::Busy => Answer::Unavailable("busy"),
        TileOutcome::ShuttingDown => Answer::Unavailable("shutting_down"),
    }
}

/// Runs on a blocking worker. Until publication has managed the store, `AppPaths` and `Startup`
/// (after database readiness, VV-STARTUP-001) every request answers 503 `not_ready`.
fn serve<R: Runtime>(app: &tauri::AppHandle<R>, tile: TileRequest, origin: Option<String>, responder: UriSchemeResponder) {
    let ready = (|| {
        let store = Arc::clone(app.try_state::<Arc<SurrealTrial>>()?.inner());
        let paths = app.try_state::<AppPaths>()?.inner().clone();
        let startup = *app.try_state::<Startup>()?.inner();
        Some((store, paths, startup))
    })();
    let Some((store, paths, startup)) = ready else {
        return responder.respond(response(Answer::Unavailable("not_ready"), origin.as_deref()));
    };
    let Some(cache) = tile_cache(&paths) else {
        return responder.respond(response(Answer::Unavailable("shutting_down"), origin.as_deref()));
    };
    let item_id = tile.key.item_id.clone();
    // The only store call per cold tile is this read; a cache hit makes none.
    let resolve = Box::new(move || match store.desktop_get_library_item(&item_id) {
        Ok(item) => resolve_media(&paths, startup, &item.media_path, item.thumbnail_path.as_deref(), item.duration_ms),
        Err(error) if error.contains("library item not found") => Resolution::UnknownItem,
        Err(error) => Resolution::Failed(error),
    });
    cache.request(tile.key, tile.priority, resolve, Box::new(move |outcome| {
        responder.respond(response(answer_for(outcome), origin.as_deref()));
    }));
}

/// Today's thumbnail rules: only the installed profile reads media outside the profile; an
/// isolated profile reads only files `localization_profile_file` accepts. A recorded thumbnail
/// is copied when readable under the same rule; the seek is min(10% of the length, 5 s).
pub(super) fn resolve_media(
    paths: &AppPaths, startup: Startup, media_path: &str, thumbnail_path: Option<&str>, duration_ms: Option<i64>,
) -> Resolution {
    let version = fnv1a32_hex(media_path);
    let external = startup == Startup::Installed;
    let readable = |path: &str| -> Option<PathBuf> {
        if external { Path::new(path).is_file().then(|| PathBuf::from(path)) } else { localization_profile_file(paths, path).ok() }
    };
    if let Some(thumbnail) = thumbnail_path.filter(|path| !path.trim().is_empty()).and_then(readable) {
        return Resolution::Source(TileSource::Copy(thumbnail), version);
    }
    let media = if external {
        match library::resolve_media_path(paths, media_path.trim()) {
            Ok(path) => path,
            Err(_) => return Resolution::NoMedia,
        }
    } else {
        match localization_profile_file(paths, media_path.trim()) {
            Ok(path) => path,
            Err(_) if inside_profile(paths, media_path.trim()) => return Resolution::NoMedia,
            Err(_) => return Resolution::OutsideProfile,
        }
    };
    if !media.is_file() {
        return Resolution::NoMedia;
    }
    let still_jpeg = media.extension().and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg"));
    let seek_seconds = match duration_ms {
        Some(ms) if ms > 0 => (ms as f64 / 1000.0 * 0.10).clamp(0.0, 5.0),
        _ => 0.0,
    };
    Resolution::Source(TileSource::Media { path: media, seek_seconds, still_jpeg }, version)
}

fn inside_profile(paths: &AppPaths, path: &str) -> bool {
    let path = Path::new(path);
    let canonical = paths.base_dir.canonicalize().ok();
    let plain = canonical.as_deref().map(without_verbatim_prefix);
    [Some(paths.base_dir.clone()), canonical, plain].into_iter().flatten().any(|root| path.starts_with(root))
}

/// `\\?\D:\x` to `D:\x` and `\\?\UNC\server\share` to `\\server\share`, for display and
/// comparison with stored paths.
fn without_verbatim_prefix(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path.to_path_buf(),
    }
}

pub(super) fn default_dir(paths: &AppPaths) -> PathBuf {
    paths.cache_dir().join("sourcebook_tiles")
}

fn override_path(paths: &AppPaths) -> PathBuf {
    paths.config_dir().join(OVERRIDE_FILE)
}

fn override_dir(paths: &AppPaths) -> Option<PathBuf> {
    let text = std::fs::read_to_string(override_path(paths)).ok()?;
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
}

pub(super) fn effective_dir(paths: &AppPaths) -> PathBuf {
    override_dir(paths).unwrap_or_else(|| default_dir(paths))
}

fn tile_cache(paths: &AppPaths) -> Option<&'static TileCache> {
    if SHUTTING_DOWN.load(Ordering::Acquire) {
        return None;
    }
    let cache = TILES.get_or_init(|| {
        let config = TileConfig::new(effective_dir(paths), paths.ffmpeg_cmd());
        let generator = Arc::new(FfmpegGenerator::new(config.ffmpeg.clone()));
        let trace_paths = paths.clone();
        TileCache::new(config, generator, Arc::new(free_space), Arc::new(move |event| trace(&trace_paths, event)))
    });
    if SHUTTING_DOWN.load(Ordering::Acquire) {
        cache.shutdown(Duration::ZERO);
        return None;
    }
    Some(cache)
}

/// Free bytes on the volume of `dir`, or of its nearest existing parent when it is not created
/// yet; bounded by the engine's path probe so a stalled share cannot hold a worker.
fn free_space(dir: &Path) -> Option<u64> {
    let existing = dir.ancestors().find(|candidate| candidate.is_dir())?;
    voxvulgi_engine::paths::free_space_available_bounded(&[existing.to_path_buf()], FREE_SPACE_TIMEOUT)
        .into_iter().next().flatten()
}

fn counters_json(counters: &CounterSnapshot) -> serde_json::Value {
    json!({
        "hit": counters.hit, "generated": counters.generated, "copied": counters.copied,
        "uncached": counters.uncached, "no_media": counters.no_media, "failed": counters.failed, "busy": counters.busy,
    })
}

/// The trace rows of the contract's `trace_rows_written_by_MT-01`.
fn trace(paths: &AppPaths, event: TileEvent) {
    let (name, level, details) = match event {
        TileEvent::Ready { item_id, tier, priority, requested_at_ms, started_at_ms, ready_at_ms, source, bytes, written } => (
            "sourcebook_tile_ready", "info",
            json!({
                "item_id": item_id, "tier": tier.as_str(), "priority": priority.as_str(),
                "requested_at_ms": requested_at_ms, "started_at_ms": started_at_ms, "ready_at_ms": ready_at_ms,
                "source": source.as_str(), "bytes": bytes, "written": written,
            }),
        ),
        TileEvent::Failed { item_id, tier, reason } => (
            "sourcebook_tile_failed", "warn", json!({"item_id": item_id, "tier": tier.as_str(), "reason": reason}),
        ),
        TileEvent::Summary { counters, queue_depth, in_progress, used_bytes, tile_count, writing_paused } => (
            "sourcebook_tile_summary", "info",
            json!({
                "counters": counters_json(&counters), "queue_depth": queue_depth, "in_progress": in_progress,
                "used_bytes": used_bytes, "tile_count": tile_count, "writing_paused": writing_paused,
            }),
        ),
        TileEvent::Evicted { removed_files, removed_bytes, used_bytes_after } => (
            "sourcebook_tile_evicted", "info",
            json!({"removed_files": removed_files, "removed_bytes": removed_bytes, "used_bytes_after": used_bytes_after}),
        ),
        TileEvent::WritesPaused { free_bytes, min_free_bytes, dir_available } => (
            "sourcebook_tile_writes_paused", "warn",
            json!({"free_bytes": free_bytes, "min_free_bytes": min_free_bytes, "dir_available": dir_available}),
        ),
        TileEvent::WritesResumed { free_bytes, min_free_bytes, dir_available } => (
            "sourcebook_tile_writes_resumed", "info",
            json!({"free_bytes": free_bytes, "min_free_bytes": min_free_bytes, "dir_available": dir_available}),
        ),
    };
    let _ = crate::append_diagnostics_trace_row_best_effort(paths, name, details, level);
}

/// Stops accepting tiles, kills running ffmpeg children and joins the tile threads; called in
/// the Exit arm after the queue workers stop and before the SurrealDB runtime stops.
pub(super) fn shutdown(timeout: Duration) {
    SHUTTING_DOWN.store(true, Ordering::Release);
    if let Some(cache) = TILES.get() {
        if !cache.shutdown(timeout) {
            eprintln!("Sourcebook tile threads did not stop within {} ms", timeout.as_millis());
        }
    }
}

// ---- Tile cache folder setting (Options > Diagnostics > Gallery tile cache) ----

#[derive(serde::Serialize, Debug)]
pub(super) struct TileCacheStatusView {
    current_dir: String,
    default_dir: String,
    using_default: bool,
    exists: bool,
    cap_bytes: u64,
    used_bytes: u64,
    tile_count: u64,
    index_ready: bool,
    free_bytes: Option<u64>,
    min_free_bytes: u64,
    writing_paused: bool,
    counters: serde_json::Value,
}

pub(super) fn display(path: &Path) -> String {
    without_verbatim_prefix(path).to_string_lossy().into_owned()
}

pub(super) fn status_view(paths: &AppPaths, cache: Option<&TileCache>) -> TileCacheStatusView {
    let default = default_dir(paths);
    let using_default = override_dir(paths).is_none();
    let status = match cache {
        Some(cache) => cache.status(),
        None => {
            // Before the first tile, or at shutdown: the folder and the fixed budgets only.
            let config = TileConfig::new(effective_dir(paths), PathBuf::new());
            let free_bytes = free_space(&config.root);
            let usable = config.root.is_dir() || !config.root.exists();
            voxvulgi_tiles::TileCacheStatus {
                exists: config.root.is_dir(),
                current_dir: config.root,
                cap_bytes: config.cap_bytes,
                used_bytes: 0,
                tile_count: 0,
                index_ready: false,
                free_bytes,
                min_free_bytes: config.min_free_bytes,
                writing_paused: !usable || free_bytes.is_none_or(|free| free < config.min_free_bytes),
                counters: CounterSnapshot::default(),
                queue_depth: 0,
                in_progress: 0,
            }
        }
    };
    TileCacheStatusView {
        current_dir: display(&status.current_dir),
        default_dir: display(&default),
        using_default,
        exists: status.exists,
        cap_bytes: status.cap_bytes,
        used_bytes: status.used_bytes,
        tile_count: status.tile_count,
        index_ready: status.index_ready,
        free_bytes: status.free_bytes,
        min_free_bytes: status.min_free_bytes,
        writing_paused: status.writing_paused,
        counters: counters_json(&status.counters),
    }
}

fn checked_folder(dir: &Path, create_if_missing: bool, what: &str) -> Result<(), String> {
    if create_if_missing {
        std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    }
    if !dir.exists() {
        return Err(format!("{what} does not exist: {}", dir.to_string_lossy()));
    }
    if !dir.is_dir() {
        return Err(format!("{what} is not a folder: {}", dir.to_string_lossy()));
    }
    Ok(())
}

/// Writes the override file; new tiles go to the new folder, existing tiles stay where they are.
pub(super) fn set_dir(paths: &AppPaths, path: &str, create_if_missing: bool) -> Result<PathBuf, String> {
    let dir = PathBuf::from(path.trim());
    if dir.as_os_str().is_empty() {
        return Err("folder path is empty".into());
    }
    if !dir.is_absolute() {
        return Err(format!("folder path is not absolute: {}", dir.to_string_lossy()));
    }
    checked_folder(&dir, create_if_missing, "folder")?;
    let normalized = dir.canonicalize().map(|path| without_verbatim_prefix(&path)).unwrap_or(dir);
    let target = override_path(paths);
    std::fs::create_dir_all(paths.config_dir()).map_err(|error| error.to_string())?;
    let part = target.with_extension("txt.part");
    std::fs::write(&part, format!("{}\n", normalized.to_string_lossy()))
        .and_then(|()| std::fs::rename(&part, &target))
        .map_err(|error| {
            let _ = std::fs::remove_file(&part);
            error.to_string()
        })?;
    Ok(normalized)
}

/// Removes the override file; the default folder is `<app data>/cache/sourcebook_tiles`.
pub(super) fn use_default_dir(paths: &AppPaths, create_if_missing: bool) -> Result<PathBuf, String> {
    let dir = default_dir(paths);
    checked_folder(&dir, create_if_missing, "default folder")?;
    match std::fs::remove_file(override_path(paths)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.to_string()),
        _ => {}
    }
    Ok(dir)
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work).await.map_err(|error| error.to_string())?
}

#[tauri::command]
pub(super) async fn sourcebook_tile_cache_status(paths: State<'_, AppPaths>) -> Result<TileCacheStatusView, String> {
    let _timer = crate::InvokeTimer::start(paths.inner().clone(), "sourcebook_tile_cache_status");
    let paths = paths.inner().clone();
    blocking(move || Ok(status_view(&paths, tile_cache(&paths)))).await
}

#[tauri::command]
pub(super) async fn sourcebook_tile_cache_dir_set(
    paths: State<'_, AppPaths>, path: String, create_if_missing: bool,
) -> Result<TileCacheStatusView, String> {
    let _timer = crate::InvokeTimer::start(paths.inner().clone(), "sourcebook_tile_cache_dir_set");
    let paths = paths.inner().clone();
    blocking(move || {
        let dir = set_dir(&paths, &path, create_if_missing)?;
        let cache = tile_cache(&paths);
        if let Some(cache) = cache {
            cache.set_root(dir);
        }
        Ok(status_view(&paths, cache))
    }).await
}

#[tauri::command]
pub(super) async fn sourcebook_tile_cache_dir_use_default(
    paths: State<'_, AppPaths>, create_if_missing: bool,
) -> Result<TileCacheStatusView, String> {
    let _timer = crate::InvokeTimer::start(paths.inner().clone(), "sourcebook_tile_cache_dir_use_default");
    let paths = paths.inner().clone();
    blocking(move || {
        let dir = use_default_dir(&paths, create_if_missing)?;
        let cache = tile_cache(&paths);
        if let Some(cache) = cache {
            cache.set_root(dir);
        }
        Ok(status_view(&paths, cache))
    }).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxvulgi_tiles::NotFoundReason;

    fn uri(text: &str) -> http::Uri {
        text.parse().unwrap()
    }

    fn header(response: &http::Response<Vec<u8>>, name: &str) -> Option<String> {
        response.headers().get(name).map(|value| value.to_str().unwrap().to_owned())
    }

    fn production_source(text: &str) -> &str {
        &text[..text.find("#[cfg(test)]\nmod tests").or_else(|| text.find("#[cfg(test)]\r\nmod tests")).unwrap()]
    }

    #[test]
    fn wp0357_tile_request_parsing() {
        let id = "2f51bbfa-cf0c-44ed-9cfe-d4b09b78b6cd";
        let parsed = parse_request(&format!("/t480/{id}"), Some("v=8c719b3b&p=view")).unwrap();
        assert_eq!(parsed.key, TileKey::parse(id, "t480", "8c719b3b").unwrap());
        assert_eq!(parsed.priority, Priority::View);
        assert_eq!(parse_request("/t480/abc_D-1", Some("p=ahead&v=0000abcd")).unwrap().priority, Priority::Ahead);
        // An encoded ordinary id is accepted after decoding.
        assert!(parse_request("/t480/a%62c", Some("v=0000abcd&p=view")).is_some());
        // Through the URL the WebView sends after wry's scheme rewrite.
        let rewritten = uri(&format!("vvtile://localhost/t480/{id}?v=8c719b3b&p=view"));
        assert!(check_request("main", &http::Method::GET, &rewritten).is_ok());
        let long = "a".repeat(129);
        for (path, query) in [
            ("/t240/abc", Some("v=0000abcd&p=view")),            // bad tier
            ("/t480/a.b", Some("v=0000abcd&p=view")),            // bad id character
            ("/t480/a b", Some("v=0000abcd&p=view")),
            ("/t480/a%2Fb", Some("v=0000abcd&p=view")),          // percent-encoded slash
            ("/t480/%2e%2e", Some("v=0000abcd&p=view")),         // encoded dot-dot
            ("/t480/..", Some("v=0000abcd&p=view")),             // dot-dot
            ("/t480/../x", Some("v=0000abcd&p=view")),
            ("/t480/a/b", Some("v=0000abcd&p=view")),            // three segments
            ("/t480/a/", Some("v=0000abcd&p=view")),
            ("/t480", Some("v=0000abcd&p=view")),
            ("/t480/a%zz", Some("v=0000abcd&p=view")),           // broken escape
            ("/t480/a%2", Some("v=0000abcd&p=view")),
            ("/t480/abc", None),                                 // no query
            ("/t480/abc", Some("p=view")),                       // missing v
            ("/t480/abc", Some("v=0000ABCD&p=view")),            // uppercase v
            ("/t480/abc", Some("v=0000abc&p=view")),             // short v
            ("/t480/abc", Some("v=0000abcd")),                   // missing p
            ("/t480/abc", Some("v=0000abcd&p=later")),           // bad p
            ("/t480/abc", Some("v=0000abcd&p=view&v=11111111")), // repeated v
            (&format!("/t480/{long}") as &str, Some("v=0000abcd&p=view")), // 129 characters
        ] {
            assert_eq!(parse_request(path, query), None, "{path} {query:?}");
        }
        assert!(parse_request(&format!("/t480/{}", "a".repeat(128)), Some("v=0000abcd&p=view")).is_some());
    }

    #[test]
    fn wp0357_tile_response_headers() {
        let tile = response(Answer::Tile { bytes: vec![0xFF, 0xD8], kind: TileKind::Generated }, Some(APP_ORIGIN));
        assert_eq!(tile.status(), 200);
        assert_eq!(tile.body(), &vec![0xFF, 0xD8]);
        assert_eq!(header(&tile, "content-type").as_deref(), Some("image/jpeg"));
        assert_eq!(header(&tile, "cache-control").as_deref(), Some("private, max-age=31536000, immutable"));
        assert_eq!(header(&tile, "x-vv-tile").as_deref(), Some("generated"));
        assert_eq!(header(&tile, "access-control-allow-origin").as_deref(), Some("http://tauri.localhost"));
        assert_eq!(header(&tile, "vary").as_deref(), Some("Origin"));
        assert_eq!(header(&tile, "access-control-expose-headers").as_deref(), Some("X-VV-Tile"));
        for kind in [TileKind::Hit, TileKind::Copied, TileKind::Uncached] {
            let answer = response(Answer::Tile { bytes: vec![1], kind }, None);
            assert_eq!(header(&answer, "x-vv-tile").as_deref(), Some(kind.as_str()));
        }
        // ACAO only for the app origin, never `*`.
        for origin in [None, Some("http://evil.localhost"), Some("https://tauri.localhost"), Some("null")] {
            let answer = response(Answer::Tile { bytes: vec![1], kind: TileKind::Hit }, origin);
            assert_eq!(header(&answer, "access-control-allow-origin"), None, "{origin:?}");
            assert_eq!(header(&answer, "vary").as_deref(), Some("Origin"));
        }
        let bad = response(Answer::BadRequest, Some(APP_ORIGIN));
        assert_eq!((bad.status().as_u16(), header(&bad, "cache-control"), header(&bad, "x-vv-tile")),
            (400, Some("no-store".into()), Some("bad_request".into())));
        for (outcome, label) in [
            (TileOutcome::NotFound(NotFoundReason::UnknownItem), "unknown_item"),
            (TileOutcome::NotFound(NotFoundReason::NoMedia), "no_media"),
            (TileOutcome::NotFound(NotFoundReason::OutsideProfile), "outside_profile"),
            (TileOutcome::Failed("ffmpeg timed out".into()), "failed"),
        ] {
            let answer = response(answer_for(outcome), Some(APP_ORIGIN));
            assert_eq!(answer.status(), 404);
            assert_eq!(header(&answer, "cache-control").as_deref(), Some("no-store"));
            assert_eq!(header(&answer, "x-vv-tile").as_deref(), Some(label));
            assert_eq!(header(&answer, "access-control-allow-origin").as_deref(), Some(APP_ORIGIN));
            assert!(answer.body().is_empty());
        }
        for (answer, label) in [
            (answer_for(TileOutcome::Busy), "busy"),
            (answer_for(TileOutcome::ShuttingDown), "shutting_down"),
            (Answer::Unavailable("not_ready"), "not_ready"),
        ] {
            let answer = response(answer, Some(APP_ORIGIN));
            assert_eq!(answer.status(), 503);
            assert_eq!(header(&answer, "cache-control").as_deref(), Some("no-store"));
            assert_eq!(header(&answer, "retry-after").as_deref(), Some("1"));
            assert_eq!(header(&answer, "x-vv-tile").as_deref(), Some(label));
        }
    }

    #[test]
    fn wp0357_tile_refuses_other_webviews() {
        let good = uri("vvtile://localhost/t480/abc?v=0000abcd&p=view");
        for label in ["sign-in", "sign_in_youtube", "", "Main"] {
            let refused = check_request(label, &http::Method::GET, &good).unwrap_err();
            assert_eq!(refused, Answer::Forbidden);
            let answer = response(refused, Some(APP_ORIGIN));
            assert_eq!(answer.status(), 403);
            assert!(answer.body().is_empty());
            assert!(answer.headers().is_empty(), "a refused webview gets no CORS or tile headers");
        }
        assert!(check_request("main", &http::Method::GET, &good).is_ok());
        // The label check comes first, before method and URL.
        assert_eq!(check_request("other", &http::Method::POST, &uri("vvtile://localhost/x")).unwrap_err(), Answer::Forbidden);
    }

    #[test]
    fn wp0357_tile_refuses_non_get() {
        let good = uri("vvtile://localhost/t480/abc?v=0000abcd&p=view");
        for method in [http::Method::POST, http::Method::PUT, http::Method::DELETE, http::Method::OPTIONS, http::Method::HEAD] {
            let refused = check_request("main", &method, &good).unwrap_err();
            assert_eq!(refused, Answer::MethodNotAllowed);
            let answer = response(refused, Some(APP_ORIGIN));
            assert_eq!(answer.status(), 405);
            assert_eq!(header(&answer, "allow").as_deref(), Some("GET"));
        }
        assert_eq!(check_request("main", &http::Method::GET, &uri("vvtile://localhost/t480/a.b?v=0000abcd&p=view")).unwrap_err(), Answer::BadRequest);
    }

    #[test]
    fn wp0357_tile_dir_override_roundtrip() {
        let base = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(base.path().to_path_buf());
        let default = paths.cache_dir().join("sourcebook_tiles");
        assert_eq!(default_dir(&paths), default);
        assert_eq!(effective_dir(&paths), default);
        assert!(status_view(&paths, None).using_default);

        let chosen = base.path().join("moved").join("tiles");
        let set = set_dir(&paths, &chosen.to_string_lossy(), true).unwrap();
        assert!(chosen.is_dir());
        assert_eq!(override_path(&paths), paths.config_dir().join("sourcebook_tile_cache_dir.txt"));
        assert_eq!(std::fs::read_to_string(override_path(&paths)).unwrap().trim(), set.to_string_lossy());
        assert_eq!(effective_dir(&paths), set);
        let status = status_view(&paths, None);
        assert!(!status.using_default && status.exists);
        assert_eq!(status.current_dir, set.to_string_lossy());
        assert_eq!((status.cap_bytes, status.min_free_bytes), (5_000_000_000, 20_000_000_000));
        let json = serde_json::to_value(&status).unwrap();
        for field in [
            "current_dir", "default_dir", "using_default", "exists", "cap_bytes", "used_bytes", "tile_count",
            "index_ready", "free_bytes", "min_free_bytes", "writing_paused", "counters",
        ] {
            assert!(json.get(field).is_some(), "TileCacheStatus.{field}");
        }
        for counter in ["hit", "generated", "copied", "uncached", "no_media", "failed", "busy"] {
            assert!(json["counters"].get(counter).is_some(), "counters.{counter}");
        }

        assert!(set_dir(&paths, "", true).unwrap_err().contains("empty"));
        assert!(set_dir(&paths, "relative\\tiles", true).unwrap_err().contains("not absolute"));
        assert!(set_dir(&paths, &base.path().join("missing").to_string_lossy(), false).unwrap_err().contains("does not exist"));
        // A failed change keeps the previous folder.
        assert_eq!(effective_dir(&paths), set);

        let back = use_default_dir(&paths, true).unwrap();
        assert_eq!(back, default);
        assert!(!override_path(&paths).exists());
        assert!(default.is_dir());
        assert!(chosen.is_dir(), "the old folder is neither moved nor deleted");
        assert!(status_view(&paths, None).using_default);
    }

    #[test]
    fn wp0357_isolated_profile_reads_only_profile_media() {
        let base_dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        // The long form of the temp folder, as an isolated profile records its media paths.
        let base = without_verbatim_prefix(&base_dir.path().canonicalize().unwrap());
        let paths = AppPaths::new(base.clone());
        let inside_media = base.join("wp0357_media").join("a.jpg");
        std::fs::create_dir_all(inside_media.parent().unwrap()).unwrap();
        std::fs::write(&inside_media, [0xFF, 0xD8, 0xFF, 0xD9]).unwrap();
        let outside_media = outside.path().join("b.jpg");
        std::fs::write(&outside_media, [0xFF, 0xD8, 0xFF, 0xD9]).unwrap();
        let text = |path: &Path| path.to_string_lossy().into_owned();

        for startup in [Startup::NormalCopy, Startup::InstalledProof] {
            assert_eq!(resolve_media(&paths, startup, &text(&outside_media), None, None), Resolution::OutsideProfile);
            // An outside thumbnail is never copied in an isolated profile.
            assert_eq!(resolve_media(&paths, startup, &text(&outside_media), Some(&text(&outside_media)), None), Resolution::OutsideProfile);
            assert_eq!(resolve_media(&paths, startup, &text(&base.join("gone.mkv")), None, None), Resolution::NoMedia);
            match resolve_media(&paths, startup, &text(&inside_media), None, Some(120_000)) {
                Resolution::Source(TileSource::Media { still_jpeg, seek_seconds, .. }, version) => {
                    assert!(still_jpeg);
                    assert_eq!(seek_seconds, 5.0);
                    assert_eq!(version, fnv1a32_hex(&text(&inside_media)));
                }
                other => panic!("inside media: {other:?}"),
            }
            assert!(matches!(
                resolve_media(&paths, startup, &text(&outside_media), Some(&text(&inside_media)), None),
                Resolution::Source(TileSource::Copy(_), _)
            ));
        }
        // Only the installed profile reads outside media.
        assert!(matches!(
            resolve_media(&paths, Startup::Installed, &text(&outside_media), None, Some(10_000)),
            Resolution::Source(TileSource::Media { seek_seconds, .. }, _) if seek_seconds == 1.0
        ));
    }

    /// D-6: the isolated profile resolves media to a `\\?\` path; ffmpeg gets the plain one.
    #[test]
    fn wp0357_ffmpeg_gets_plain_profile_media_path() {
        let base_dir = tempfile::tempdir().unwrap();
        let base = without_verbatim_prefix(&base_dir.path().canonicalize().unwrap());
        let paths = AppPaths::new(base.clone());
        let media = base.join("wp0357_media").join("webp_named.jpg");
        std::fs::create_dir_all(media.parent().unwrap()).unwrap();
        std::fs::write(&media, b"RIFF\0\0\0\0WEBPVP8X").unwrap();
        let Resolution::Source(TileSource::Media { path, seek_seconds, .. }, _) =
            resolve_media(&paths, Startup::NormalCopy, &media.to_string_lossy(), None, None)
        else {
            panic!("inside media resolves to a media source");
        };
        assert!(path.to_string_lossy().starts_with(r"\\?\"), "the shell's path is verbatim: {}", path.display());
        let args = voxvulgi_tiles::ffmpeg_args(&path, seek_seconds, 0, 480);
        let input = &args[args.iter().position(|arg| arg == "-i").unwrap() + 1];
        assert_eq!(Path::new(input), media.as_path());
    }

    #[test]
    fn wp0357_tiles_never_write_store() {
        let source = include_str!("sourcebook_tiles.rs").replace("\r\n", "\n");
        let production = production_source(&source);
        for forbidden in [["desktop_ensure_", "thumbnail_path"], ["set_library_", "thumbnail_path"], ["lock_trial", "_work"]] {
            let forbidden = forbidden.concat();
            assert!(!production.contains(&forbidden), "sourcebook_tiles.rs must not call {forbidden}");
        }
        // The only store call is the read of one library item.
        let calls: Vec<&str> = production.match_indices("store.").map(|(at, _)| {
            let rest = &production[at + 6..];
            &rest[..rest.find('(').unwrap_or(rest.len())]
        }).collect();
        assert_eq!(calls, vec!["desktop_get_library_item"]);
    }

    #[test]
    fn wp0357_library_thumbnail_data_url_is_timed() {
        let source = include_str!("surreal_desktop_commands_library.rs").replace("\r\n", "\n");
        let start = source.find("async fn library_thumbnail_data_url(").unwrap();
        let body = &source[start..];
        let body = &body[body.find(") -> Result<Option<String>, String> {\n").unwrap()..];
        let first = body.lines().nth(1).unwrap().trim();
        assert_eq!(first, "let _timer = super::InvokeTimer::start(paths.inner().clone(), \"library_thumbnail_data_url\");");
    }

    #[test]
    fn wp0357_exit_stops_tiles_before_store() {
        let source = include_str!("surreal_desktop_mode.rs").replace("\r\n", "\n");
        let exit = &source[source.find("if matches!(event, tauri::RunEvent::Exit) {").unwrap()..];
        let queue = exit.find("queue.workers.stop();").unwrap();
        let tiles = exit.find("sourcebook_tiles::shutdown(Duration::from_secs(2));").unwrap();
        let store = exit.find("runtime.shutdown()").unwrap();
        assert!(queue < tiles && tiles < store, "tile threads stop after the queue workers and before SurrealDB");
        let run = &source[source.find("\npub(super) fn run(").unwrap()..];
        let builder = &run[..run.find(".build(context)?").unwrap()];
        assert!(builder.contains(".register_asynchronous_uri_scheme_protocol(sourcebook_tiles::SCHEME, sourcebook_tiles::handle)"));
        for command in ["sourcebook_tile_cache_status", "sourcebook_tile_cache_dir_set", "sourcebook_tile_cache_dir_use_default"] {
            assert!(builder.contains(&format!("sourcebook_tiles::{command}")), "{command} is registered");
        }
    }

    #[test]
    fn wp0357_navigate_accepts_sourcebook() {
        let (status, body) = crate::agent_handle_navigate(r#"{"page":"sourcebook"}"#);
        assert_eq!(status, "200 OK", "{body}");
        assert_eq!(crate::agent_handle_navigate(r#"{"page":"no_such_page"}"#).0, "400 Bad Request");
    }
}
