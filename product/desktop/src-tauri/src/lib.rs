mod agent_bridge_guard;
mod agent_control;
mod library_query_rows;
mod shell_paths;
#[cfg(test)]
use shell_paths::{shell_paths_status_impl, windows_reveal_status_is_success};
mod desktop_bootstrap;
mod ui_preferences;
mod agent_snapshot;
mod install_proof;
mod phase2_transfer_delay;
mod startup_background;
mod surreal_desktop_mode;
use base64::Engine as _;
#[cfg(target_os = "windows")]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use sha2::Digest;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc::{sync_channel, SyncSender, TrySendError},
    Arc, Mutex, OnceLock,
};
use std::time::{Duration, Instant};
use sysinfo::{ProcessesToUpdate, System};
use tauri::{Emitter, Manager, State};
use tauri_runtime::ResizeDirection as TauriResizeDirection;
#[cfg(target_os = "windows")]
use windows_sys::Win32::{
    Foundation::{
        HWND, RECT,
    },
    Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits,
        GetWindowDC, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        HGDIOBJ, RGBQUAD, SRCCOPY,
    },
    UI::WindowsAndMessaging::{GetWindowRect, ShowWindowAsync, SW_HIDE},
};

#[cfg(target_os = "windows")]
extern "system" {
    fn PrintWindow(hwnd: HWND, hdcblt: windows_sys::Win32::Graphics::Gdi::HDC, nflags: u32) -> i32;
}

// ---------------------------------------------------------------------------
// Agent Bridge — localhost HTTP API for headless agent control (WP-0171)
// ---------------------------------------------------------------------------

static AGENT_APP_HANDLE: OnceLock<tauri::AppHandle> = OnceLock::new();
static AGENT_BRIDGE_STATE: OnceLock<Arc<Mutex<AgentBridgeInner>>> = OnceLock::new();
static AGENT_BRIDGE_FILES_DIR: OnceLock<std::path::PathBuf> = OnceLock::new();
static DIAGNOSTICS_TRACE_WRITE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static YOUTUBE_AUTH_OPERATION_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static YOUTUBE_PROTECTION_MUTATION_GENERATIONS: OnceLock<
    Mutex<std::collections::HashMap<String, u64>>,
> = OnceLock::new();
static YOUTUBE_PROTECTION_MUTATION_LOCKS: OnceLock<
    Mutex<std::collections::HashMap<String, Arc<Mutex<()>>>>,
> = OnceLock::new();
static DIAGNOSTICS_TRACE_QUEUE: OnceLock<SyncSender<DiagnosticsTraceWriteRequest>> =
    OnceLock::new();
static DIAGNOSTICS_TRACE_DROPPED_PENDING: AtomicU64 = AtomicU64::new(0);
static DIAGNOSTICS_TRACE_DROPPED_TOTAL: AtomicU64 = AtomicU64::new(0);
static DIAGNOSTICS_TRACE_ASYNC_WRITE_FAILURES_TOTAL: AtomicU64 = AtomicU64::new(0);
static DIAGNOSTICS_TRACE_QUEUE_REJECTIONS_TOTAL: AtomicU64 = AtomicU64::new(0);
static HEARTBEAT_DUPLICATES_TOTAL: AtomicU64 = AtomicU64::new(0);
static HEARTBEAT_LATE_TOTAL: AtomicU64 = AtomicU64::new(0);
static HEARTBEAT_LAST_SEQUENCE: OnceLock<Mutex<std::collections::HashMap<String, u64>>> =
    OnceLock::new();
static DIAGNOSTICS_TRACE_ROTATIONS_TOTAL: AtomicU64 = AtomicU64::new(0);
static DIAGNOSTICS_TRACE_COMPRESSED_TOTAL: AtomicU64 = AtomicU64::new(0);
static DIAGNOSTICS_ID_SEQUENCE: AtomicU64 = AtomicU64::new(1);
static DIAGNOSTICS_SKEW_SELF_TEST_REQUESTED: AtomicBool = AtomicBool::new(false);
static DIAGNOSTICS_CAPTURE_STATE: OnceLock<Mutex<DiagnosticsCaptureStatus>> = OnceLock::new();
const AGENT_HEADLESS_BASE_DIR_ENV: &str = "VOXVULGI_AGENT_HEADLESS_BASE_DIR";
const AGENT_LIVE_ACTIONS_ENV: &str = "VOXVULGI_AGENT_LIVE_ACTIONS";
const STARTUP_STATUS_EVENT: &str = "voxvulgi://startup-status";

#[derive(Debug, Clone, PartialEq, Eq)]
struct OfflineProofDirectoryIdentity {
    canonical_path: std::path::PathBuf,
    volume_serial: String,
    file_id: String,
}

fn resolve_agent_headless_base_dir(
    default_base_dir: std::path::PathBuf,
    agent_headless: bool,
) -> Result<std::path::PathBuf, std::io::Error> {
    if !agent_headless {
        return Ok(default_base_dir);
    }
    let Some(raw) = std::env::var_os(AGENT_HEADLESS_BASE_DIR_ENV) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "{AGENT_HEADLESS_BASE_DIR_ENV} is required for --agent-headless; refusing the production app-data root"
            ),
        ));
    };
    let override_dir = std::path::PathBuf::from(raw);
    if override_dir.as_os_str().is_empty() || !override_dir.is_absolute() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{AGENT_HEADLESS_BASE_DIR_ENV} must be an absolute non-empty path"),
        ));
    }
    let normalized_override = AppPaths::normalize_base_dir(&override_dir);
    let normalized_default = AppPaths::normalize_base_dir(&default_base_dir);
    let same_lexical = normalized_override
        .to_string_lossy()
        .eq_ignore_ascii_case(&normalized_default.to_string_lossy());
    let same_canonical = std::fs::canonicalize(&normalized_override)
        .ok()
        .zip(std::fs::canonicalize(&normalized_default).ok())
        .map(|(left, right)| {
            left.to_string_lossy()
                .eq_ignore_ascii_case(&right.to_string_lossy())
        })
        .unwrap_or(false);
    if same_lexical || same_canonical {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "{AGENT_HEADLESS_BASE_DIR_ENV} must not resolve to the production app-data root"
            ),
        ));
    }
    Ok(override_dir)
}
#[cfg(test)]
static DIAGNOSTICS_CAPTURE_TEST_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static AGENT_UI_REQUEST_SEQUENCE: AtomicU64 = AtomicU64::new(1);
static JOBS_BATCH_OPERATION_SEQUENCE: AtomicU64 = AtomicU64::new(1);
static JOBS_BATCH_OPERATIONS: OnceLock<
    Mutex<std::collections::HashMap<String, JobsBatchOperationSnapshot>>,
> = OnceLock::new();
// WP-0221: exposed so the freeze-detector Worker can POST to /agent/freeze_event
// without relying on Tauri IPC (which routes through the WebView main thread we
// are trying to observe).
static AGENT_BRIDGE_PORT: OnceLock<u16> = OnceLock::new();
static AGENT_UI_ACTION_TOKEN: OnceLock<String> = OnceLock::new();

fn run_youtube_protection_mutation<T, F>(
    operation: &str,
    mutation_generation: u64,
    action: F,
) -> Result<T, String>
where
    F: FnOnce() -> Result<T, String>,
{
    if mutation_generation == 0 {
        return Err("YouTube protection mutation generation must be non-zero".to_string());
    }
    {
        let mut generations = YOUTUBE_PROTECTION_MUTATION_GENERATIONS
            .get_or_init(|| Mutex::new(std::collections::HashMap::new()))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let latest = generations.entry(operation.to_string()).or_insert(0);
        if mutation_generation < *latest {
            return Err(format!(
                "stale YouTube protection mutation generation {mutation_generation}; latest is {latest}"
            ));
        }
        *latest = mutation_generation;
    }
    let operation_lock = {
        let mut locks = YOUTUBE_PROTECTION_MUTATION_LOCKS
            .get_or_init(|| Mutex::new(std::collections::HashMap::new()))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Arc::clone(
            locks
                .entry(operation.to_string())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    };
    let _operation_guard = operation_lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let latest = YOUTUBE_PROTECTION_MUTATION_GENERATIONS
        .get_or_init(|| Mutex::new(std::collections::HashMap::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(operation)
        .copied()
        .unwrap_or(0);
    if latest != mutation_generation {
        return Err(format!(
            "stale YouTube protection mutation generation {mutation_generation}; latest is {latest}"
        ));
    }
    action()
}

#[derive(Debug, Default)]
struct AgentBridgeInner {
    current_page: String,
    editor_item_id: Option<String>,
    safe_mode: bool,
    agent_headless: bool,
    agent_background: bool,
    runtime: Option<RuntimeProvenance>,
    snapshot_tx: Option<std::sync::mpsc::Sender<String>>,
    /// WP-0360 (VV-0360-TD-029): the pending gallery settle wait before a native capture,
    /// `(request_id, answer)`; the answer is `(settled, webview waited_ms)`.
    snapshot_settle: Option<(String, std::sync::mpsc::Sender<(bool, u64)>)>,
    /// WP-0360 remediation D3: the last `/agent/navigate` target and when it was sent, so a
    /// snapshot right after a navigate waits before the frontend reports the page.
    navigate_target: Option<(String, Instant)>,
    dump_tx: Option<std::sync::mpsc::Sender<String>>,
    ui_request_tx: Option<std::sync::mpsc::Sender<String>>,
}

fn agent_bridge_state() -> &'static Arc<Mutex<AgentBridgeInner>> {
    AGENT_BRIDGE_STATE.get_or_init(|| Arc::new(Mutex::new(AgentBridgeInner::default())))
}

#[cfg(target_os = "windows")]
fn hide_agent_headless_window(window: &tauri::WebviewWindow) -> Result<(), String> {
    let handle = window.window_handle().map_err(|error| error.to_string())?;
    let hwnd = match handle.as_raw() {
        RawWindowHandle::Win32(handle) => handle.hwnd.get() as HWND,
        _ => return Err("headless window hide requires a Win32 window".to_string()),
    };
    let accepted = unsafe { ShowWindowAsync(hwnd, SW_HIDE) };
    if accepted == 0 {
        return Err("ShowWindowAsync(SW_HIDE) failed for headless window".to_string());
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn hide_agent_headless_window(window: &tauri::WebviewWindow) -> Result<(), String> {
    window.hide().map_err(|error| error.to_string())
}

fn spawn_agent_bridge(app_data_dir: &std::path::Path) {
    let _ = AGENT_BRIDGE_FILES_DIR.set(app_data_dir.to_path_buf());
    let port_file = app_data_dir.join("agent_bridge_port.txt");
    let json_file = app_data_dir.join("agent_bridge.json");
    let action_token = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let _ = AGENT_UI_ACTION_TOKEN.set(action_token.clone());

    std::thread::spawn(move || {
        let listener = match std::net::TcpListener::bind("127.0.0.1:0") {
            Ok(l) => l,
            Err(_) => return,
        };
        let port = match listener.local_addr() {
            Ok(addr) => addr.port(),
            Err(_) => return,
        };
        let _ = AGENT_BRIDGE_PORT.set(port);
        let _ = std::fs::write(&port_file, port.to_string());
        // Sidecar with PID + start time so agents can detect a stale port file
        // (e.g., after a crash) without hitting the network and timing out.
        let _ = std::fs::write(
            &json_file,
            serde_json::json!({
                "port": port,
                "pid": std::process::id(),
                "started_at_ms": now_epoch_ms_i64(),
                "bridge_token": action_token,
            })
            .to_string(),
        );

        let _ = listener.set_nonblocking(false);

        // WP-0358: at most 16 open connections; the 17th is refused from this thread, no spawn.
        let permits = agent_bridge_guard::ConnectionPermits::new(agent_bridge_guard::MAX_CONNECTIONS);
        for stream in listener.incoming() {
            match stream {
                Ok(mut stream) => {
                    let Some(permit) = permits.try_acquire() else {
                        agent_bridge_guard::refuse_connection(&mut stream, permits.in_flight());
                        continue;
                    };
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                    std::thread::spawn(move || {
                        handle_agent_request(&mut stream, permit);
                    });
                }
                Err(_) => continue,
            }
        }
    });
}

fn agent_bridge_marker_owned_by_process(raw: &str, process_id: u32) -> bool {
    serde_json::from_str::<serde_json::Value>(raw)
        .ok()
        .and_then(|value| value.get("pid").and_then(|pid| pid.as_u64()))
        .map(|pid| pid == u64::from(process_id))
        .unwrap_or(false)
}

fn cleanup_agent_bridge_files() {
    if let Some(dir) = AGENT_BRIDGE_FILES_DIR.get() {
        let json_path = dir.join("agent_bridge.json");
        let owned = std::fs::read_to_string(&json_path)
            .ok()
            .map(|raw| agent_bridge_marker_owned_by_process(&raw, std::process::id()))
            .unwrap_or(false);
        if owned {
            let _ = std::fs::remove_file(dir.join("agent_bridge_port.txt"));
            let _ = std::fs::remove_file(json_path);
        }
    }
}

#[cfg(not(windows))]
fn spawn_watcher_supervisor(_resource_dir: &std::path::Path, _app_data_dir: &std::path::Path) {}

/// One bridge connection (WP-0358 request order, VV-0358-TD-002): the guard reads the head within
/// its caps and the 10 s deadline from accept, checks Host and Origin, answers OPTIONS (WP-0224:
/// the freeze-detector Worker's `Content-Type: application/json` preflight), decides the body cap
/// from Content-Length before reading, then `bridge_route` answers. CORS headers echo only the
/// app's own origin. The permit is released when this returns or unwinds.
fn handle_agent_request(stream: &mut std::net::TcpStream, permit: agent_bridge_guard::ConnectionPermit) {
    use std::io::Write;

    let deadline = permit.deadline();
    let local_port = stream.local_addr().map(|address| address.port()).unwrap_or(0);
    let Ok(mut input) = stream.try_clone() else {
        return;
    };
    let Some(reply) = agent_bridge_guard::answer(
        &mut input,
        local_port,
        deadline,
        surreal_desktop_mode::bridge_route,
    ) else {
        return;
    };
    let _ = stream.write_all(reply.text.as_bytes());
    let _ = stream.flush();
    if reply.drain {
        agent_bridge_guard::shutdown_and_drain(stream);
    }
    drop(permit);
}

fn agent_headless_app_paths() -> Result<AppPaths, (&'static str, String)> {
    let bridge = agent_bridge_state()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !bridge.agent_headless {
        return Err((
            "403 Forbidden",
            r#"{"error":"provider verification bridge is headless-only"}"#.to_string(),
        ));
    }
    drop(bridge);
    let app = AGENT_APP_HANDLE.get().ok_or_else(|| {
        (
            "503 Service Unavailable",
            r#"{"error":"app handle unavailable"}"#.to_string(),
        )
    })?;
    let state = app.try_state::<AppState>().ok_or_else(|| {
        (
            "503 Service Unavailable",
            r#"{"error":"app state unavailable"}"#.to_string(),
        )
    })?;
    Ok(state.paths.clone())
}

#[derive(Debug, Clone, serde::Serialize)]
struct AgentLocalizationOfflineProofStatus {
    state: String,
    run_id: Option<String>,
    started_at_ms: Option<i64>,
    finished_at_ms: Option<i64>,
    media_path: Option<String>,
    error: Option<String>,
    summary: Option<voxvulgi_engine::localization_offline_proof::OfflineLocalizationProofSummary>,
}

impl Default for AgentLocalizationOfflineProofStatus {
    fn default() -> Self {
        Self {
            state: "idle".to_string(),
            run_id: None,
            started_at_ms: None,
            finished_at_ms: None,
            media_path: None,
            error: None,
            summary: None,
        }
    }
}

static AGENT_LOCALIZATION_OFFLINE_PROOF_STATUS: OnceLock<
    Mutex<AgentLocalizationOfflineProofStatus>,
> = OnceLock::new();

fn agent_localization_offline_proof_status() -> &'static Mutex<AgentLocalizationOfflineProofStatus>
{
    AGENT_LOCALIZATION_OFFLINE_PROOF_STATUS
        .get_or_init(|| Mutex::new(AgentLocalizationOfflineProofStatus::default()))
}

fn agent_handle_state() -> String {
    let state = agent_bridge_state().lock().unwrap();
    serde_json::json!({
        "current_page": state.current_page,
        "editor_item_id": state.editor_item_id,
        "safe_mode": state.safe_mode,
        "agent_headless": state.agent_headless,
        "agent_background": state.agent_background,
        "app_version": env!("CARGO_PKG_VERSION"),
        "live_agent_actions_enabled": agent_live_actions_enabled(),
        "install_proof_ownership": AGENT_APP_HANDLE.get().and_then(|app|app.try_state::<AppState>()).and_then(|state|state.install_proof.as_ref().map(|owner|owner.provenance())),
        "runtime": state.runtime,
    })
    .to_string()
}

fn agent_handle_navigate(body: &str) -> (&'static str, String) {
    let parsed: serde_json::Value = match serde_json::from_str::<serde_json::Value>(body) {
        Ok(v) => v,
        Err(_) => return ("400 Bad Request", r#"{"error":"invalid json"}"#.to_string()),
    };
    let page = match parsed.get("page").and_then(|v| v.as_str()) {
        Some(p) => p.to_string(),
        None => {
            return (
                "400 Bad Request",
                r#"{"error":"missing page field"}"#.to_string(),
            )
        }
    };
    let valid = [
        "localization",
        "video_ingest",
        "instagram_archive",
        "tiktok_archive",
        "image_archive",
        "media_library",
        "sourcebook",
        "jobs",
        "diagnostics",
        "options",
    ];
    if !valid.contains(&page.as_str()) {
        return (
            "400 Bad Request",
            format!(
                r#"{{"error":"invalid page","valid":{}}}"#,
                serde_json::json!(valid)
            ),
        );
    }
    let item_id = parsed
        .get("item_id")
        .or_else(|| parsed.get("itemId"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string);
    let section_id = parsed
        .get("section_id")
        .or_else(|| parsed.get("sectionId"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string);
    agent_bridge_state().lock().unwrap_or_else(std::sync::PoisonError::into_inner).navigate_target = Some((page.clone(), Instant::now()));
    if let Some(app) = AGENT_APP_HANDLE.get() {
        if item_id.is_some() || section_id.is_some() {
            let _ = app.emit(
                "agent-navigate",
                serde_json::json!({
                    "page": page,
                    "item_id": item_id,
                    "section_id": section_id,
                }),
            );
        } else {
            let _ = app.emit("agent-navigate", &page);
        }
    }
    (
        "200 OK",
        serde_json::json!({
            "navigated": page,
            "item_id": item_id,
            "section_id": section_id,
        })
        .to_string(),
    )
}

fn build_snapshot_artifact_path(
    subfolder: Option<&str>,
    label: Option<&str>,
    extension: &str,
    fallback_label: &str,
) -> Result<std::path::PathBuf, String> {
    let mut snapshots_dir = std::env::current_dir().unwrap_or_default();
    while !snapshots_dir.join("governance").exists() && snapshots_dir.parent().is_some() {
        snapshots_dir = snapshots_dir.parent().unwrap().to_path_buf();
    }
    let mut target_dir = snapshots_dir.join("governance").join("snapshots");
    if let Some(sub) = subfolder {
        let sanitized = sub.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "_");
        if !sanitized.is_empty() {
            target_dir = target_dir.join(sanitized);
        }
    }
    if !target_dir.exists() {
        std::fs::create_dir_all(&target_dir)
            .map_err(|e| format!("Failed to create snapshot dir: {}", e))?;
    }

    let label_part = label
        .map(|l| l.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|', ' '], "_"))
        .filter(|l| !l.is_empty());
    let file_name = match label_part {
        Some(l) => format!("{}_{}.{}", l, now_epoch_ms_i64(), extension),
        None => format!("{}_{}.{}", fallback_label, now_epoch_ms_i64(), extension),
    };
    Ok(target_dir.join(file_name))
}

#[cfg(target_os = "windows")]
fn try_native_agent_snapshot(subfolder: &str, label: &str) -> Result<String, String> {
    let app = AGENT_APP_HANDLE
        .get()
        .ok_or_else(|| "agent app handle is unavailable".to_string())?;
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| "main webview window is unavailable".to_string())?;
    let handle = window.window_handle().map_err(|e| e.to_string())?;
    let hwnd = match handle.as_raw() {
        RawWindowHandle::Win32(handle) => handle.hwnd.get() as HWND,
        _ => return Err("native snapshot is only implemented for Win32 windows".to_string()),
    };
    capture_hwnd_snapshot_png(hwnd, subfolder, label)
}

#[cfg(not(target_os = "windows"))]
fn try_native_agent_snapshot(_subfolder: &str, _label: &str) -> Result<String, String> {
    Err("native snapshot is not implemented on this platform".to_string())
}

fn native_snapshot_has_visual_content(rgba: &[u8]) -> bool {
    let pixel_count = rgba.len() / 4;
    if pixel_count == 0 {
        return false;
    }

    let visible_pixels = rgba
        .chunks_exact(4)
        .filter(|px| px[0] > 12 || px[1] > 12 || px[2] > 12)
        .count();
    let minimum_visible_pixels = (pixel_count / 100).max(32);
    visible_pixels >= minimum_visible_pixels
}

fn emit_agent_snapshot_request(subfolder: &str, label: &str, scroll_top: Option<f64>) {
    if let Some(app) = AGENT_APP_HANDLE.get() {
        let _ = app.emit(
            "agent-snapshot-request",
            serde_json::json!({
                "subfolder": subfolder,
                "label": label,
                "scroll_top": scroll_top,
            }),
        );
    }
}

#[cfg(target_os = "windows")]
fn capture_hwnd_snapshot_png(hwnd: HWND, subfolder: &str, label: &str) -> Result<String, String> {
    if hwnd.is_null() {
        return Err("window handle is null".to_string());
    }
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let got_rect = unsafe { GetWindowRect(hwnd, &mut rect as *mut RECT) };
    if got_rect == 0 {
        return Err("GetWindowRect failed".to_string());
    }
    let width = rect.right.saturating_sub(rect.left);
    let height = rect.bottom.saturating_sub(rect.top);
    if width <= 0 || height <= 0 {
        return Err(format!("invalid window capture size: {width}x{height}"));
    }

    let window_dc = unsafe { GetWindowDC(hwnd) };
    if window_dc.is_null() {
        return Err("GetWindowDC failed".to_string());
    }
    let memory_dc = unsafe { CreateCompatibleDC(window_dc) };
    if memory_dc.is_null() {
        unsafe {
            ReleaseDC(hwnd, window_dc);
        }
        return Err("CreateCompatibleDC failed".to_string());
    }
    let bitmap = unsafe { CreateCompatibleBitmap(window_dc, width, height) };
    if bitmap.is_null() {
        unsafe {
            DeleteDC(memory_dc);
            ReleaseDC(hwnd, window_dc);
        }
        return Err("CreateCompatibleBitmap failed".to_string());
    }

    let previous = unsafe { SelectObject(memory_dc, bitmap as HGDIOBJ) };
    const PW_RENDERFULLCONTENT: u32 = 0x0000_0002;
    let printed = unsafe { PrintWindow(hwnd, memory_dc, PW_RENDERFULLCONTENT) };
    if printed == 0 {
        let copied = unsafe { BitBlt(memory_dc, 0, 0, width, height, window_dc, 0, 0, SRCCOPY) };
        if copied == 0 {
            unsafe {
                SelectObject(memory_dc, previous);
                DeleteObject(bitmap as HGDIOBJ);
                DeleteDC(memory_dc);
                ReleaseDC(hwnd, window_dc);
            }
            return Err("PrintWindow and BitBlt both failed".to_string());
        }
    }

    let mut bitmap_info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: (width as u32)
                .saturating_mul(height as u32)
                .saturating_mul(4),
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [RGBQUAD {
            rgbBlue: 0,
            rgbGreen: 0,
            rgbRed: 0,
            rgbReserved: 0,
        }],
    };
    let mut bgra = vec![0u8; (width as usize) * (height as usize) * 4];
    let scanlines = unsafe {
        GetDIBits(
            memory_dc,
            bitmap,
            0,
            height as u32,
            bgra.as_mut_ptr() as *mut core::ffi::c_void,
            &mut bitmap_info as *mut BITMAPINFO,
            DIB_RGB_COLORS,
        )
    };

    unsafe {
        SelectObject(memory_dc, previous);
        DeleteObject(bitmap as HGDIOBJ);
        DeleteDC(memory_dc);
        ReleaseDC(hwnd, window_dc);
    }

    if scanlines == 0 {
        return Err("GetDIBits failed".to_string());
    }

    let mut rgba = Vec::with_capacity(bgra.len());
    for px in bgra.chunks_exact(4) {
        rgba.push(px[2]);
        rgba.push(px[1]);
        rgba.push(px[0]);
        rgba.push(px[3]);
    }
    if !native_snapshot_has_visual_content(&rgba) {
        return Err("native snapshot was blank; falling back to frontend renderer".to_string());
    }

    let path = build_snapshot_artifact_path(Some(subfolder), Some(label), "png", "snapshot")?;
    let file = std::fs::File::create(&path)
        .map_err(|e| format!("Failed to create native snapshot: {e}"))?;
    let writer = std::io::BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder
        .write_header()
        .map_err(|e| format!("Failed to start PNG snapshot: {e}"))?;
    png_writer
        .write_image_data(&rgba)
        .map_err(|e| format!("Failed to write PNG snapshot: {e}"))?;

    let abs_path = std::fs::canonicalize(&path)
        .unwrap_or(path)
        .to_string_lossy()
        .to_string();
    Ok(abs_path)
}

/// WP-0360 (VV-0360-TD-029): longest wait for the gallery's tiles before a native capture.
const AGENT_SNAPSHOT_SETTLE_WAIT: Duration = Duration::from_millis(3_500);

/// Emits a settle request through `emit` and waits at most `wait` for `agent_snapshot_settled`
/// with the same request id. Answers `(answered, settled, waited_ms)`; a timeout is not a failure.
fn wait_for_snapshot_settle(emit: &dyn Fn(&str), wait: Duration) -> (bool, bool, u64) {
    let request_id = uuid::Uuid::new_v4().to_string();
    let (tx, rx) = std::sync::mpsc::channel::<(bool, u64)>();
    agent_bridge_state().lock().unwrap_or_else(std::sync::PoisonError::into_inner).snapshot_settle =
        Some((request_id.clone(), tx));
    let started = Instant::now();
    emit(&request_id);
    let answer = rx.recv_timeout(wait);
    let waited_ms = started.elapsed().as_millis() as u64;
    {
        let mut state = agent_bridge_state().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.snapshot_settle.as_ref().is_some_and(|(id, _)| *id == request_id) {
            state.snapshot_settle = None;
        }
    }
    match answer {
        Ok((settled, _)) => (true, settled, waited_ms),
        Err(_) => (false, false, waited_ms),
    }
}

/// A navigate target this recent counts as the page even before the frontend reports it.
const AGENT_NAVIGATE_FRESH: Duration = Duration::from_secs(10);

/// Whether a native capture waits for the gallery (remediation D3): the page the frontend reported
/// is the Sourcebook, or the last `/agent/navigate` (within AGENT_NAVIGATE_FRESH) went there; the
/// WebView answers at once when the gallery is neither current nor pending.
fn snapshot_settle_wanted(current_page: &str, navigate_target: Option<&(String, Instant)>) -> bool {
    current_page == "sourcebook"
        || navigate_target.is_some_and(|(page, at)| page == "sourcebook" && at.elapsed() <= AGENT_NAVIGATE_FRESH)
}

/// On the Sourcebook page (reported or just navigated to), waits for the gallery's tiles to settle
/// before the native capture and writes one `agent_snapshot_settle` trace row (no token, no path).
fn agent_snapshot_settle_before_native() {
    let wanted = {
        let state = agent_bridge_state().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        snapshot_settle_wanted(&state.current_page, state.navigate_target.as_ref())
    };
    if !wanted {
        return;
    }
    let page = "sourcebook";
    let Some(app) = AGENT_APP_HANDLE.get() else { return };
    let (answered, settled, waited_ms) = wait_for_snapshot_settle(
        &|request_id| {
            let _ = app.emit("agent-snapshot-settle", serde_json::json!({ "request_id": request_id }));
        },
        AGENT_SNAPSHOT_SETTLE_WAIT,
    );
    if let Some(state) = app.try_state::<AppState>() {
        let _ = append_diagnostics_trace_row_best_effort(
            &state.paths,
            "agent_snapshot_settle",
            serde_json::json!({
                "path": "native", "page": page, "answered": answered, "settled": settled, "waited_ms": waited_ms,
            }),
            "info",
        );
    }
}

fn agent_handle_snapshot(body: &str) -> (&'static str, String) {
    let parsed: serde_json::Value = serde_json::from_str(body).unwrap_or(serde_json::json!({}));
    if let Some(mode) = parsed.get("mode") {
        if mode.as_str() != Some("viewport") || parsed.get("scroll_top").is_some() || parsed.get("scrollTop").is_some() {
            return ("400 Bad Request", serde_json::json!({"error":"Unsupported snapshot mode or viewport scroll argument"}).to_string());
        }
        return match agent_snapshot::execute(
            parsed.get("subfolder").and_then(|v| v.as_str()).unwrap_or(""),
            parsed.get("label").and_then(|v| v.as_str()).unwrap_or(""),
        ) {
            Ok(path) => ("200 OK", serde_json::json!({"path":path}).to_string()),
            Err((status,error)) => (status, serde_json::json!({"error":error}).to_string()),
        };
    }
    let subfolder = parsed
        .get("subfolder")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let label = parsed
        .get("label")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let scroll_top = parsed
        .get("scroll_top")
        .or_else(|| parsed.get("scrollTop"))
        .and_then(|v| v.as_f64());

    if scroll_top.is_none() {
        agent_snapshot_settle_before_native();
        if let Ok(path) = try_native_agent_snapshot(&subfolder, &label) {
            return (
                "200 OK",
                format!(r#"{{"path":"{}"}}"#, path.replace('\\', "\\\\")),
            );
        }
    }

    let (tx, rx) = std::sync::mpsc::channel::<String>();

    {
        let mut state = agent_bridge_state().lock().unwrap();
        state.snapshot_tx = Some(tx);
    }

    // Wait for frontend to complete the snapshot (up to 30 seconds for heavy pages under load).
    // Re-emit periodically because the bridge can be available before the WebView has registered
    // its listener during startup; a single early emit is otherwise lost.
    let started_at = Instant::now();
    loop {
        emit_agent_snapshot_request(&subfolder, &label, scroll_top);
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(path) => {
                return (
                    "200 OK",
                    format!(r#"{{"path":"{}"}}"#, path.replace('\\', "\\\\")),
                )
            }
            Err(_) if started_at.elapsed() < Duration::from_secs(30) => continue,
            Err(_) => {
                // Clear stale sender so late-arriving captures don't contaminate the next request
                let mut state = agent_bridge_state().lock().unwrap();
                state.snapshot_tx = None;
                return (
                    "504 Gateway Timeout",
                    r#"{"error":"snapshot timed out (30s)"}"#.to_string(),
                );
            }
        }
    }
}

fn agent_handle_dump(body: &str) -> (&'static str, String) {
    let parsed: serde_json::Value = serde_json::from_str(body).unwrap_or(serde_json::json!({}));
    let subfolder = parsed
        .get("subfolder")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let label = parsed
        .get("label")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let (tx, rx) = std::sync::mpsc::channel::<String>();
    {
        let mut state = agent_bridge_state().lock().unwrap();
        state.dump_tx = Some(tx);
    }

    if let Some(app) = AGENT_APP_HANDLE.get() {
        let _ = app.emit(
            "agent-dump-request",
            serde_json::json!({
                "subfolder": subfolder,
                "label": label,
            }),
        );
    }

    match rx.recv_timeout(Duration::from_secs(10)) {
        Ok(path) => (
            "200 OK",
            format!(r#"{{"path":"{}"}}"#, path.replace('\\', "\\\\")),
        ),
        Err(_) => {
            let mut state = agent_bridge_state().lock().unwrap();
            state.dump_tx = None;
            (
                "504 Gateway Timeout",
                r#"{"error":"dump timed out (10s)"}"#.to_string(),
            )
        }
    }
}

fn validate_agent_ui_request(
    operation: &str,
    agent_headless: bool,
    live_actions_enabled: bool,
    expected_action_token: Option<&str>,
    body: &str,
) -> Result<serde_json::Value, (&'static str, String)> {
    if operation != "audit" && operation != "action" {
        return Err((
            "400 Bad Request",
            r#"{"error":"unsupported semantic UI operation"}"#.to_string(),
        ));
    }
    if operation == "action" && !agent_headless && !live_actions_enabled {
        return Err((
            "403 Forbidden",
            serde_json::json!({
                "error": format!(
                    "live semantic UI actions are disabled by {}; remove the explicit opt-out or set it to 1",
                    AGENT_LIVE_ACTIONS_ENV
                )
            })
            .to_string(),
        ));
    }
    if body.len() > 16 * 1024 {
        return Err((
            "413 Payload Too Large",
            r#"{"error":"UI audit request exceeds 16 KiB"}"#.to_string(),
        ));
    }
    let mut parsed: serde_json::Value = serde_json::from_str(body)
        .map_err(|_| ("400 Bad Request", r#"{"error":"invalid json"}"#.to_string()))?;
    if !parsed.is_object() {
        return Err((
            "400 Bad Request",
            r#"{"error":"UI audit request must be a JSON object"}"#.to_string(),
        ));
    }
    let supplied_token = parsed
        .get("bridge_token")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let token_matches = expected_action_token
        .filter(|expected| !expected.is_empty())
        .map(|expected| constant_time_token_eq(expected.as_bytes(), supplied_token.as_bytes()))
        .unwrap_or(false);
    if !token_matches {
        return Err((
            "403 Forbidden",
            r#"{"error":"invalid or missing bridge token"}"#.to_string(),
        ));
    }
    if let Some(object) = parsed.as_object_mut() {
        object.remove("bridge_token");
    }
    Ok(parsed)
}

fn constant_time_token_eq(expected: &[u8], supplied: &[u8]) -> bool {
    if expected.len() != supplied.len() {
        return false;
    }
    expected
        .iter()
        .zip(supplied)
        .fold(0_u8, |difference, (left, right)| difference | (left ^ right))
        == 0
}

fn agent_live_actions_enabled() -> bool {
    std::env::var(AGENT_LIVE_ACTIONS_ENV)
        .map(|value| matches!(value.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(true)
}

fn agent_handle_ui_request(operation: &'static str, body: &str) -> (&'static str, String) {
    let agent_headless = agent_bridge_state().lock().unwrap().agent_headless;
    let request = match validate_agent_ui_request(
        operation,
        agent_headless,
        agent_live_actions_enabled(),
        AGENT_UI_ACTION_TOKEN.get().map(String::as_str),
        body,
    ) {
        Ok(value) => value,
        Err(response) => return response,
    };
    let request_id = format!(
        "ui-{}-{}",
        now_epoch_ms_i64(),
        AGENT_UI_REQUEST_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    );
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    {
        let mut state = agent_bridge_state().lock().unwrap();
        if state.ui_request_tx.is_some() {
            return (
                "409 Conflict",
                r#"{"error":"another UI audit request is already active"}"#.to_string(),
            );
        }
        state.ui_request_tx = Some(tx);
    }

    let app = match AGENT_APP_HANDLE.get() {
        Some(app) => app,
        None => {
            agent_bridge_state().lock().unwrap().ui_request_tx = None;
            return (
                "503 Service Unavailable",
                r#"{"error":"agent app handle unavailable"}"#.to_string(),
            );
        }
    };
    if app
        .emit(
            "agent-ui-request",
            serde_json::json!({
                "request_id": request_id,
                "operation": operation,
                "request": request,
            }),
        )
        .is_err()
    {
        agent_bridge_state().lock().unwrap().ui_request_tx = None;
        return (
            "503 Service Unavailable",
            r#"{"error":"failed to emit UI audit request"}"#.to_string(),
        );
    }

    match rx.recv_timeout(Duration::from_secs(15)) {
        Ok(payload) => {
            if let Err(error) = serde_json::from_str::<serde_json::Value>(&payload) {
                // Says where and why, for example a lone half of an emoji, without echoing page text.
                return (
                    "502 Bad Gateway",
                    serde_json::json!({
                        "error": "frontend returned invalid UI audit JSON",
                        "detail": error.to_string(),
                        "payload_bytes": payload.len(),
                    }).to_string(),
                );
            }
            ("200 OK", payload)
        }
        Err(_) => {
            agent_bridge_state().lock().unwrap().ui_request_tx = None;
            (
                "504 Gateway Timeout",
                r#"{"error":"UI audit request timed out (15s)"}"#.to_string(),
            )
        }
    }
}

// WP-0221: Freeze-event ingress for the Worker-driven freeze detector.
// The freeze-detector Worker runs on its own browser thread and POSTs here
// when the WebView main thread stops answering pings, so the report path
// must not depend on Tauri IPC (which routes through the very thread we are
// trying to observe).
//
// WP-0358: split into a parse step and the write step so `bridge_route` rate-gates validly
// named events between them; a rate-limited event is never enriched or written.
struct AgentFreezeEvent {
    event: String,
    details: serde_json::Value,
    level: String,
}

enum AgentFreezeEventRejection {
    /// Answered as today: 400 `{"error":"invalid json"}`.
    InvalidJson,
    /// `event` missing or not one of the four names: refusal `unknown_event`.
    UnknownEvent,
}

fn agent_parse_freeze_event(body: &str) -> Result<AgentFreezeEvent, AgentFreezeEventRejection> {
    let parsed: serde_json::Value =
        serde_json::from_str(body).map_err(|_| AgentFreezeEventRejection::InvalidJson)?;

    let event = parsed
        .get("event")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| agent_bridge_guard::FREEZE_EVENT_NAMES.contains(s))
        .ok_or(AgentFreezeEventRejection::UnknownEvent)?
        .to_string();
    let details = parsed
        .get("details")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let level = parsed
        .get("level")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("warn")
        .to_string();
    Ok(AgentFreezeEvent { event, details, level })
}

fn agent_write_freeze_event(request: AgentFreezeEvent) -> (&'static str, String) {
    let AgentFreezeEvent { event, mut details, level } = request;
    if event == "freeze_detected" || event == "freeze_recovered" {
        enrich_freeze_event_invoke_context(&mut details);
    }
    if event == "worker_alive" {
        enrich_heartbeat_ingress(&event, &mut details);
    }

    if let Some(app) = AGENT_APP_HANDLE.get() {
        if let Some(state) = app.try_state::<AppState>() {
            let wait_for_persistence = matches!(
                event.as_str(),
                "worker_alive" | "heartbeat_source_acknowledged"
            );
            let receipt = append_diagnostics_trace_row_with_ack(
                &state.paths,
                &event,
                details,
                &level,
                wait_for_persistence,
            );
            return match serde_json::to_string(&receipt) {
                Ok(body) => ("200 OK", body),
                Err(error) => (
                    "500 Internal Server Error",
                    serde_json::json!({ "error": error.to_string() }).to_string(),
                ),
            };
        }
    }

    (
        "503 Service Unavailable",
        r#"{"error":"app state unavailable"}"#.to_string(),
    )
}

fn enrich_heartbeat_ingress(event: &str, details: &mut serde_json::Value) {
    let received_at_ms = now_epoch_ms_i64();
    let Some(object) = details.as_object_mut() else {
        *details = serde_json::json!({
            "source": event,
            "received_at_ms": received_at_ms,
            "outcome": "invalid_details",
        });
        return;
    };
    let source = object
        .get("source")
        .and_then(serde_json::Value::as_str)
        .unwrap_or(event)
        .to_string();
    let source_instance = object
        .get("source_instance")
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .unwrap_or("legacy")
        .to_string();
    let sequence_key = format!("{source}:{source_instance}");
    let sequence = object
        .get("sequence")
        .or_else(|| object.get("tick"))
        .and_then(serde_json::Value::as_u64);
    let emitted_at_ms = object
        .get("emitted_at_ms")
        .and_then(serde_json::Value::as_i64);
    let mut duplicate = false;
    let mut sequence_gap = 0_u64;
    if let Some(sequence) = sequence {
        let mut last_by_source = HEARTBEAT_LAST_SEQUENCE
            .get_or_init(|| Mutex::new(std::collections::HashMap::new()))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(previous) = last_by_source.get(&sequence_key).copied() {
            duplicate = sequence <= previous;
            sequence_gap = sequence.saturating_sub(previous.saturating_add(1));
        }
        if !duplicate {
            last_by_source.insert(sequence_key, sequence);
        }
    }
    if duplicate {
        HEARTBEAT_DUPLICATES_TOTAL.fetch_add(1, Ordering::Relaxed);
    }
    let late = emitted_at_ms.is_some_and(|emitted| received_at_ms.saturating_sub(emitted) > 60_000);
    if late {
        HEARTBEAT_LATE_TOTAL.fetch_add(1, Ordering::Relaxed);
    }
    object.insert("source".to_string(), serde_json::json!(source));
    object.insert(
        "source_instance".to_string(),
        serde_json::json!(source_instance),
    );
    object.insert(
        "received_at_ms".to_string(),
        serde_json::json!(received_at_ms),
    );
    object.insert("duplicate".to_string(), serde_json::json!(duplicate));
    object.insert("sequence_gap".to_string(), serde_json::json!(sequence_gap));
    object.insert("late".to_string(), serde_json::json!(late));
    object.insert(
        "duplicates_total".to_string(),
        serde_json::json!(HEARTBEAT_DUPLICATES_TOTAL.load(Ordering::Relaxed)),
    );
    object.insert(
        "late_total".to_string(),
        serde_json::json!(HEARTBEAT_LATE_TOTAL.load(Ordering::Relaxed)),
    );
    object.insert(
        "clock_source".to_string(),
        serde_json::json!("source_wall_clock_and_native_wall_clock_sequence_ordered"),
    );
}

// WP-0221: Freeze report bundling. POSTed by `vvfreeze.cmd` (or the Diagnostics
// page button) to capture a single self-contained JSON report that an agent
// can read without operator relay. Runs on the bridge thread so it works
// even while the WebView main thread is frozen.
//
// Output layout (under the active diagnostics trace dir):
//   freeze_reports/freeze_report_<ts>.json   (timestamped, kept)
//   freeze_reports/freeze_report_latest.json (overwritten each call, the
//                                             stable path agents should read)
//
// Request body (all optional):
//   { "limit": <usize, default 1000, clamped 1..=5000>,
//     "note":  "<free-form operator note saved into the report>" }
fn agent_handle_freeze_dump(body: &str) -> (&'static str, String) {
    let parsed: serde_json::Value = serde_json::from_str(body).unwrap_or(serde_json::json!({}));
    let limit = parsed
        .get("limit")
        .and_then(|v| v.as_u64())
        .map(|v| v as usize)
        .unwrap_or(1000)
        .clamp(1, 5000);
    let note = parsed
        .get("note")
        .and_then(|v| v.as_str())
        .map(str::to_string);

    let app = match AGENT_APP_HANDLE.get() {
        Some(a) => a,
        None => {
            return (
                "503 Service Unavailable",
                r#"{"error":"app handle unavailable"}"#.to_string(),
            )
        }
    };
    let state = match app.try_state::<AppState>() {
        Some(s) => s,
        None => {
            return (
                "503 Service Unavailable",
                r#"{"error":"app state unavailable"}"#.to_string(),
            )
        }
    };
    let paths = state.paths.clone();

    let trace_dir = match paths.effective_diagnostics_trace_dir() {
        Ok(d) => d,
        Err(e) => {
            return (
                "500 Internal Server Error",
                format!(r#"{{"error":"trace dir: {}"}}"#, e),
            )
        }
    };
    let out_dir = trace_dir.join("freeze_reports");
    if let Err(e) = std::fs::create_dir_all(&out_dir) {
        return (
            "500 Internal Server Error",
            format!(r#"{{"error":"create dir: {}"}}"#, e),
        );
    }

    let recent_trace = read_recent_diagnostics_trace_entries(&paths, limit).unwrap_or_default();

    let (current_page, editor_item_id, safe_mode) = {
        let s = agent_bridge_state().lock().unwrap();
        (
            s.current_page.clone(),
            s.editor_item_id.clone(),
            s.safe_mode,
        )
    };

    let report = serde_json::json!({
        "wp": "WP-0221",
        "generated_at_ms": now_epoch_ms_i64(),
        "app_version": env!("CARGO_PKG_VERSION"),
        "pid": std::process::id(),
        "bridge_port": AGENT_BRIDGE_PORT.get().copied(),
        "agent_state": {
            "current_page": current_page,
            "editor_item_id": editor_item_id,
            "safe_mode": safe_mode,
        },
        "note": note,
        "trace_limit_requested": limit,
        "recent_trace_count": recent_trace.len(),
        "recent_trace": recent_trace,
    });
    let body = match serde_json::to_string_pretty(&report) {
        Ok(s) => s,
        Err(e) => {
            return (
                "500 Internal Server Error",
                format!(r#"{{"error":"serialize: {}"}}"#, e),
            )
        }
    };

    let ts = now_epoch_ms_i64();
    let timestamped = out_dir.join(format!("freeze_report_{}.json", ts));
    let latest = out_dir.join("freeze_report_latest.json");
    if let Err(e) = std::fs::write(&timestamped, body.as_bytes()) {
        return (
            "500 Internal Server Error",
            format!(r#"{{"error":"write timestamped: {}"}}"#, e),
        );
    }
    let _ = std::fs::write(&latest, body.as_bytes());

    append_diagnostics_trace_row_best_effort(
        &paths,
        "freeze_report_written",
        serde_json::json!({
            "timestamped_path": timestamped.to_string_lossy().to_string(),
            "latest_path": latest.to_string_lossy().to_string(),
            "trace_rows_included": recent_trace.len(),
        }),
        "info",
    );

    (
        "200 OK",
        serde_json::json!({
            "path": timestamped.to_string_lossy().to_string(),
            "latest_path": latest.to_string_lossy().to_string(),
            "trace_rows_included": recent_trace.len(),
        })
        .to_string(),
    )
}

use voxvulgi_engine::models::ModelStore;
use voxvulgi_engine::paths::{AppPaths, RuntimeProvenance};
// WP-0354 MT-04: the engine has no `db` module in a SurrealDB build.
use voxvulgi_engine::{
    config, diagnostics, download_engines, jobs, library, root_rebind, subscriptions, subtitle_tracks, subtitles, tools, translate, voice_backend_adapters,
    voice_backends, voice_benchmarks, voice_cleanup,
    voice_reference_candidates, voice_reference_curation,
};

#[derive(Debug, Clone, serde::Serialize)]
struct Phase2InstallLatestState {
    exists: bool,
    path: String,
    state: Option<serde_json::Value>,
    active: bool,
    stale: bool,
    job_status: Option<String>,
    canonical_install: Option<Phase2CanonicalInstall>,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum ArtifactKind {
    SeparationStem,
    CleanupAudio,
    CleanupManifest,
    TtsManifest,
    TtsRequest,
    TtsReport,
    DubMix,
    DubSpeechStem,
    DubMux,
    ExportPack,
    QcReport,
    BenchmarkReport,
    ReferenceCurationReport,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum ArtifactRerunKind {
    SeparateSpleeter,
    SeparateDemucs,
    CleanVocals,
    TtsPyttsx3,
    TtsNeuralLocalV1,
    DubVoicePreservingV1,
    ExperimentalVoiceBackendRenderV1,
    MixDubPreviewV1,
    MuxDubPreviewV1,
    ExportPackV1,
}

#[derive(Debug, Clone, serde::Serialize)]
struct ArtifactInfo {
    id: String,
    title: String,
    path: String,
    exists: bool,
    group: String,
    kind: ArtifactKind,
    job_type: Option<String>,
    variant_label: Option<String>,
    track_id: Option<String>,
    mux_container: Option<String>,
    tts_backend_id: Option<String>,
    voice_clone_outcome: Option<jobs::VoiceCloneRunOutcome>,
    voice_clone_requested_segments: Option<usize>,
    voice_clone_converted_segments: Option<usize>,
    voice_clone_fallback_segments: Option<usize>,
    voice_clone_standard_tts_segments: Option<usize>,
    rerun_kind: Option<ArtifactRerunKind>,
}

#[derive(Debug, Clone, serde::Deserialize)]
struct ArtifactVoiceCloneMeta {
    #[serde(default)]
    voice_clone_outcome: Option<jobs::VoiceCloneRunOutcome>,
    #[serde(default)]
    voice_clone_requested_segments: Option<usize>,
    #[serde(default)]
    voice_clone_converted_segments: Option<usize>,
    #[serde(default)]
    voice_clone_fallback_segments: Option<usize>,
    #[serde(default)]
    voice_clone_standard_tts_segments: Option<usize>,
}

#[derive(Debug)]
struct AppState {
    install_proof: Option<Arc<install_proof::InstallProof>>,
    paths: AppPaths,
    safe_mode_enabled: Arc<AtomicBool>,
    safe_mode_cli: bool,
    startup: Arc<Mutex<StartupTracker>>,
}

impl Drop for AppState {
    fn drop(&mut self) {
        phase2_transfer_delay::close(&self.paths);
    }
}

#[derive(Debug, Clone, serde::Serialize)]
struct DiagnosticsInfo {
    app_data_dir: String,
    runtime: RuntimeProvenance,
    db_path: String,
    app_name: String,
    app_version: String,
    engine_version: String,
}

#[derive(Debug, Clone)]
struct StartupTracker {
    revision: u64,
    updated_at_ms: i64,
    offline_bundle_state: String,
    offline_bundle_started_at_ms: Option<i64>,
    offline_bundle_finished_at_ms: Option<i64>,
    offline_bundle_error: Option<String>,
    progress_pct: f32,
    active_phase_id: Option<String>,
    phases: Vec<StartupPhase>,
    hydration: OfflineHydrationProgress,
}

impl StartupTracker {
    fn new() -> Self {
        Self {
            revision: 0,
            updated_at_ms: now_epoch_ms_i64(),
            offline_bundle_state: "not_started".to_string(),
            offline_bundle_started_at_ms: None,
            offline_bundle_finished_at_ms: None,
            offline_bundle_error: None,
            progress_pct: 0.0,
            active_phase_id: None,
            phases: vec![
                StartupPhase::new("app_dirs", "App data + output layout"),
                StartupPhase::new("db_schema", "Database schema"),
                StartupPhase::new("job_runner", "Job runner"),
                StartupPhase::new("offline_bundle", "Offline bundle hydration"),
            ],
            hydration: OfflineHydrationProgress::new(),
        }
    }

    fn set_phase_state(&mut self, phase_id: &str, state: &str, error: Option<String>) {
        if phase_id == "offline_bundle"
            && matches!(
                self.offline_bundle_state.as_str(),
                "ready" | "error" | "skipped_safe_mode" | "skipped_headless"
            )
        {
            return;
        }
        let skipped_headless = state == "skipped_headless";
        let state = if skipped_headless { "skipped" } else { state };
        let now = now_epoch_ms_i64();
        self.revision = self.revision.saturating_add(1);
        self.updated_at_ms = now;
        if let Some(phase) = self.phases.iter_mut().find(|phase| phase.id == phase_id) {
            phase.state = state.to_string();
            if matches!(state, "pending" | "running") {
                phase.started_at_ms = phase.started_at_ms.or(Some(now));
                phase.finished_at_ms = None;
                phase.error = None;
            } else {
                phase.started_at_ms = phase.started_at_ms.or(Some(now));
                phase.finished_at_ms = Some(now);
                phase.error = error.clone();
            }
        }

        if phase_id == "offline_bundle" {
            self.offline_bundle_state = if skipped_headless {
                "skipped_headless".to_string()
            } else if state == "skipped" {
                "skipped_safe_mode".to_string()
            } else {
                state.to_string()
            };
            match state {
                "pending" | "running" => {
                    self.offline_bundle_started_at_ms =
                        self.offline_bundle_started_at_ms.or(Some(now));
                    self.offline_bundle_finished_at_ms = None;
                    self.offline_bundle_error = None;
                }
                "ready" | "skipped" => {
                    self.offline_bundle_started_at_ms =
                        self.offline_bundle_started_at_ms.or(Some(now));
                    self.offline_bundle_finished_at_ms = Some(now);
                    self.offline_bundle_error = None;
                }
                "error" => {
                    self.offline_bundle_started_at_ms =
                        self.offline_bundle_started_at_ms.or(Some(now));
                    self.offline_bundle_finished_at_ms = Some(now);
                    self.offline_bundle_error = error;
                }
                _ => {}
            }
        }

        let total = self.phases.len().max(1) as f32;
        let completed = self
            .phases
            .iter()
            .filter(|phase| matches!(phase.state.as_str(), "ready" | "skipped" | "error"))
            .count() as f32;
        self.progress_pct = (completed / total).clamp(0.0, 1.0);
        self.active_phase_id = self
            .phases
            .iter()
            .find(|phase| matches!(phase.state.as_str(), "running" | "pending"))
            .map(|phase| phase.id.clone());
    }

}

fn hydration_phase_label(phase_id: &str) -> &'static str {
    match phase_id {
        "bundle_discovery" => "Bundle discovery",
        "bundle_application" => "Bundle application",
        "provider_manifest_load" => "Provider manifest load",
        "provider_tree_verify" => "Provider tree verification",
        "provider_attestation_publish" => "Provider attestation publication",
        "ready" => "Hydration ready",
        "error" => "Hydration error",
        "skipped" => "Hydration skipped",
        _ => "Offline hydration",
    }
}

#[derive(Debug, Clone, serde::Serialize)]
struct OfflineHydrationProgress {
    revision: u64,
    phase_id: String,
    phase_label: String,
    state: String,
    files_planned: Option<u64>,
    files_completed: Option<u64>,
    bytes_planned: Option<u64>,
    provider_scan_count: Option<u64>,
    bytes_completed: Option<u64>,
    updated_at_ms: i64,
    terminal_outcome: Option<String>,
    error: Option<String>,
    provider_revision: Option<u64>,
    provider_source_identity: Option<String>,
    provider_updated_at_ms: Option<i64>,
    provider_progress_fresh: bool,
    admission_state: String,
    held_reason: Option<String>,
    resource_policy: String,
}

impl OfflineHydrationProgress {
    fn new() -> Self {
        Self {
            revision: 0,
            phase_id: "bundle_discovery".to_string(),
            phase_label: hydration_phase_label("bundle_discovery").to_string(),
            state: "pending".to_string(),
            files_planned: None,
            files_completed: None,
            bytes_planned: None,
            provider_scan_count: None,
            bytes_completed: None,
            updated_at_ms: now_epoch_ms_i64(),
            terminal_outcome: None,
            error: None,
            provider_revision: None,
            provider_source_identity: None,
            provider_updated_at_ms: None,
            provider_progress_fresh: false,
            admission_state: "pending".to_string(),
            held_reason: None,
            resource_policy: "single_flight_32_file_yield_256_file_1ms_checkpoint".to_string(),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
struct StartupPhase {
    id: String,
    label: String,
    state: String,
    started_at_ms: Option<i64>,
    finished_at_ms: Option<i64>,
    error: Option<String>,
}

impl StartupPhase {
    fn new(id: &str, label: &str) -> Self {
        Self {
            id: id.to_string(),
            label: label.to_string(),
            state: "pending".to_string(),
            started_at_ms: None,
            finished_at_ms: None,
            error: None,
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
struct StartupStatus {
    revision: u64,
    updated_at_ms: i64,
    offline_bundle_state: String,
    offline_bundle_started_at_ms: Option<i64>,
    offline_bundle_finished_at_ms: Option<i64>,
    offline_bundle_error: Option<String>,
    progress_pct: f32,
    active_phase_id: Option<String>,
    phases: Vec<StartupPhase>,
    hydration: OfflineHydrationProgress,
}

#[derive(Debug, Clone, serde::Serialize)]
struct DownloadDirStatus {
    host_download_dir: String,
    current_dir: String,
    default_dir: String,
    exists: bool,
    using_default: bool,
    free_space_bytes: Option<u64>,
    feature_roots: Vec<FeatureStorageRootStatus>,
}

#[derive(Debug, Clone, serde::Serialize)]
struct FeatureStorageRootStatus {
    key: String,
    label: String,
    current_dir: String,
    default_dir: String,
    override_dir: Option<String>,
    exists: bool,
    free_space_bytes: Option<u64>,
}

#[derive(Debug, Clone, serde::Serialize)]
struct ShellPathResult {
    path: String,
    method: String,
}

#[derive(Debug, Clone, serde::Serialize)]
struct ShellPathStatus {
    path: String,
    exists: bool,
    is_dir: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
struct SafeModeStatus {
    enabled: bool,
    persisted_enabled: bool,
    cli_enabled: bool,
    queue_paused: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
struct DiagnosticsTraceDirStatus {
    current_dir: String,
    default_dir: String,
    exists: bool,
    using_default: bool,
    retained_age_ms: i64,
    rotation_count: u64,
    compressed_files: u64,
    aggregate_path: String,
    sampling_mode: String,
    queue_capacity: usize,
    dropped_events_total: u64,
}

#[derive(Debug, Clone, serde::Serialize)]
struct DiagnosticsKeyCount {
    key: String,
    count: u64,
}

#[derive(Debug, Clone, serde::Serialize)]
struct DiagnosticsRecentJobFailure {
    id: String,
    job_type: String,
    item_id: Option<String>,
    created_at_ms: i64,
    error: String,
}

#[derive(Debug, Clone, serde::Serialize)]
struct DiagnosticsJobQueueSnapshot {
    total: u64,
    queued: u64,
    running: u64,
    succeeded: u64,
    failed: u64,
    canceled: u64,
    active_batch_count: u64,
    recent_failures: Vec<DiagnosticsRecentJobFailure>,
}

#[derive(Debug, Clone, serde::Serialize)]
struct DiagnosticsLibrarySnapshot {
    total_items: u64,
    by_source_type: Vec<DiagnosticsKeyCount>,
    by_provider: Vec<DiagnosticsKeyCount>,
    subtitle_track_count: u64,
    translated_en_track_count: u64,
    item_speaker_count: u64,
    item_voice_plan_count: u64,
    voice_template_count: u64,
    voice_cast_pack_count: u64,
    voice_library_profile_count: u64,
    youtube_subscription_count: u64,
    instagram_subscription_count: u64,
}

#[derive(Debug, Clone, serde::Serialize)]
struct DiagnosticsFeatureHealthRow {
    feature: String,
    status: String,
    detail: String,
}

#[derive(Debug, Clone, serde::Serialize)]
struct DiagnosticsAppStateSnapshot {
    generated_at_ms: i64,
    app: DiagnosticsInfo,
    startup: StartupStatus,
    download_roots: DownloadDirStatus,
    diagnostics_trace_dir: DiagnosticsTraceDirStatus,
    ffmpeg: tools::FfmpegToolsStatus,
    ytdlp: tools::YtDlpToolsStatus,
    js_runtime: tools::JsRuntimeToolsStatus,
    python: tools::PythonToolchainStatus,
    portable_python: tools::PortablePythonStatus,
    spleeter: tools::SpleeterPackStatus,
    demucs: tools::DemucsPackStatus,
    diarization: tools::DiarizationPackStatus,
    tts_preview: tools::TtsPreviewPackStatus,
    tts_neural_local_v1: tools::TtsNeuralLocalV1PackStatus,
    tts_voice_preserving_local_v1: tools::TtsVoicePreservingLocalV1PackStatus,
    voice_backend_catalog: voice_backends::VoiceBackendCatalog,
    voice_backend_recommendation: voice_backends::VoiceBackendRecommendation,
    voice_backend_adapter_count: usize,
    models: voxvulgi_engine::models::ModelInventory,
    performance_tier: tools::PerformanceTierStatus,
    batch_on_import_rules: config::BatchOnImportRules,
    optional_diarization_backend: config::OptionalDiarizationBackendStatus,
    storage: diagnostics::StorageBreakdown,
    thumbnail_cache: library::ThumbnailCacheStatus,
    jobs: DiagnosticsJobQueueSnapshot,
    // WP-0270: exact same canonical producer exposed through Jobs controls and
    // GET /agent/jobs_tracks; do not derive this from the diagnostics recent-job preview.
    jobs_tracks: jobs::JobTracksRuntimeSnapshot,
    library: DiagnosticsLibrarySnapshot,
    recent_trace: Vec<DiagnosticsTraceEntry>,
    feature_health: Vec<DiagnosticsFeatureHealthRow>,
}

#[derive(Debug, Clone, serde::Serialize)]
struct DiagnosticsAppStateSnapshotExport {
    generated_at_ms: i64,
    json_path: String,
    markdown_path: String,
    json_bytes: u64,
    markdown_bytes: u64,
}

#[derive(Debug, Clone, serde::Serialize)]
struct DiagnosticsTraceClearSummary {
    removed_entries: usize,
    removed_bytes: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct DiagnosticsProcessSnapshot {
    pid: Option<u32>,
    cpu_percent: Option<f32>,
    rss_bytes: Option<u64>,
    virtual_bytes: Option<u64>,
    system_used_bytes: Option<u64>,
    system_total_bytes: Option<u64>,
    // WP-0320 MT-2: thread count + direct child processes, attached only for
    // `database_locked`/`database_busy` rows so a lock incident carries the
    // process context that caused it. Capped defensively (see
    // `capped_process_snapshot`) so a busy system cannot blow the trace row
    // cap on its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thread_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    children: Option<Vec<DiagnosticsChildProcessSnapshot>>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct DiagnosticsChildProcessSnapshot {
    pid: u32,
    name: String,
    cmd: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct DiagnosticsTraceEntry {
    ts_ms: i64,
    event: String,
    level: String,
    details: serde_json::Value,
    process: Option<DiagnosticsProcessSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    incident_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    span_id: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct DiagnosticsCaptureStatus {
    mode: String,
    armed_trigger: Option<String>,
    incident_id: Option<String>,
    armed_at_ms: Option<i64>,
    started_at_ms: Option<i64>,
    expires_at_ms: Option<i64>,
    max_trace_bytes: u64,
    trace_bytes: u64,
    dropped_events: u64,
    artifact_dir: Option<String>,
    #[serde(default)]
    root_span_id: Option<String>,
    #[serde(default)]
    active_panel_span_id: Option<String>,
}

impl Default for DiagnosticsCaptureStatus {
    fn default() -> Self {
        Self {
            mode: "normal".to_string(),
            armed_trigger: None,
            incident_id: None,
            armed_at_ms: None,
            started_at_ms: None,
            expires_at_ms: None,
            max_trace_bytes: DIAGNOSTICS_TRACE_NORMAL_MAX_BYTES,
            trace_bytes: 0,
            dropped_events: 0,
            artifact_dir: None,
            root_span_id: None,
            active_panel_span_id: None,
        }
    }
}

struct DiagnosticsTraceWriteRequest {
    paths: AppPaths,
    event: String,
    details: serde_json::Value,
    level: String,
    received_at_ms: i64,
    enqueued_at_ms: i64,
    persistence_ack: Option<SyncSender<DiagnosticsTracePersistReceipt>>,
    barrier_ack: Option<SyncSender<()>>,
}

#[derive(Debug, Clone)]
struct DiagnosticsTracePersistReceipt {
    persisted: bool,
    persisted_at_ms: i64,
    queue_dwell_ms: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
struct DiagnosticsTraceEnqueueReceipt {
    accepted: bool,
    dropped_events_total: u64,
    async_write_failures_total: u64,
    pending_loss_events: u64,
    received_at_ms: i64,
    enqueued_at_ms: i64,
    persisted_at_ms: Option<i64>,
    acknowledged_at_ms: i64,
    acknowledgement_stage: String,
    queue_dwell_ms: Option<i64>,
    outcome: String,
    queue_overflow: bool,
    heartbeat_duplicates_total: u64,
    heartbeat_late_total: u64,
    duplicate: bool,
    late: bool,
    sequence_gap: u64,
}

#[derive(Debug, Clone, serde::Serialize)]
struct DiagnosticsPanelTransitionReceipt {
    incident_id: Option<String>,
    panel_span_id: String,
    parent_span_id: Option<String>,
    capture_mode: String,
    activated_armed_capture: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
struct JobsBatchOperationSnapshot {
    request_id: String,
    mode: String,
    batch_query: String,
    state: String,
    started_at_ms: i64,
    finished_at_ms: Option<i64>,
    summary: Option<jobs::RetryBatchFailedSummary>,
    error: Option<String>,
}

fn jobs_batch_operations(
) -> &'static Mutex<std::collections::HashMap<String, JobsBatchOperationSnapshot>> {
    JOBS_BATCH_OPERATIONS.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn prune_jobs_batch_operations(
    operations: &mut std::collections::HashMap<String, JobsBatchOperationSnapshot>,
    now_ms: i64,
) {
    const COMPLETED_RETENTION_MS: i64 = 60 * 60 * 1000;
    const MAX_RECEIPTS: usize = 128;
    operations.retain(|_, operation| {
        operation.state == "running"
            || operation
                .finished_at_ms
                .map(|finished_at_ms| {
                    now_ms.saturating_sub(finished_at_ms) <= COMPLETED_RETENTION_MS
                })
                .unwrap_or(true)
    });
    if operations.len() < MAX_RECEIPTS {
        return;
    }
    let mut completed = operations
        .values()
        .filter(|operation| operation.state != "running")
        .map(|operation| {
            (
                operation.finished_at_ms.unwrap_or(operation.started_at_ms),
                operation.request_id.clone(),
            )
        })
        .collect::<Vec<_>>();
    completed.sort_by_key(|(finished_at_ms, _)| *finished_at_ms);
    for (_, request_id) in completed {
        if operations.len() < MAX_RECEIPTS {
            break;
        }
        operations.remove(&request_id);
    }
}

#[derive(Debug, Clone, serde::Serialize)]
struct ItemOutputs {
    item_id: String,
    source_media_path: String,
    source_media_exists: bool,
    derived_item_dir: String,
    dub_preview_dir: String,
    source_track_count: usize,
    source_usable_segment_count: usize,
    latest_source_track_path: Option<String>,
    translated_en_track_count: usize,
    translated_en_usable_segment_count: usize,
    translated_en_speaker_count: usize,
    latest_translated_en_track_path: Option<String>,
    mix_dub_preview_v1_wav_path: String,
    mix_dub_preview_v1_wav_exists: bool,
    mux_dub_preview_v1_mp4_path: String,
    mux_dub_preview_v1_mp4_exists: bool,
    mux_dub_preview_v1_mkv_path: String,
    mux_dub_preview_v1_mkv_exists: bool,
    export_pack_v1_zip_path: String,
    export_pack_v1_zip_exists: bool,
    terminal_state: String,
    terminal_summary: String,
    terminal_detail: String,
    terminal_stage_label: Option<String>,
    terminal_progress: Option<f32>,
    terminal_error: Option<String>,
    deliverable_path: Option<String>,
    deliverable_exists: bool,
    recent_jobs: Vec<jobs::JobRow>,
}

#[derive(Debug, Clone, serde::Serialize)]
struct ExportedFile {
    out_path: String,
    file_bytes: u64,
}

fn now_epoch_ms_i64() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn job_status_as_str(status: &jobs::JobStatus) -> &'static str {
    match status {
        jobs::JobStatus::Queued => "queued",
        jobs::JobStatus::Running => "running",
        jobs::JobStatus::Succeeded => "succeeded",
        jobs::JobStatus::Failed => "failed",
        jobs::JobStatus::Canceled => "canceled",
    }
}

fn phase2_step_status_is_active(status: &str) -> bool {
    matches!(status, "queued" | "running")
}

fn phase2_latest_state_has_active_steps(state: &serde_json::Value) -> bool {
    state
        .get("steps")
        .and_then(|steps| steps.as_array())
        .map(|steps| {
            steps.iter().any(|step| {
                step.get("status")
                    .and_then(|value| value.as_str())
                    .map(phase2_step_status_is_active)
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

fn mark_phase2_active_steps_terminal(
    state: &mut serde_json::Value,
    status: &str,
    finished_at_ms: Option<i64>,
    message: &str,
) {
    let finished_at_ms = finished_at_ms.unwrap_or_else(now_epoch_ms_i64);
    if let Some(steps) = state
        .get_mut("steps")
        .and_then(|value| value.as_array_mut())
    {
        for step in steps {
            let current_status = step
                .get("status")
                .and_then(|value| value.as_str())
                .unwrap_or("");
            if !phase2_step_status_is_active(current_status) {
                continue;
            }
            if let Some(obj) = step.as_object_mut() {
                obj.insert("status".to_string(), serde_json::json!(status));
                obj.insert(
                    "finished_at_ms".to_string(),
                    serde_json::json!(finished_at_ms),
                );
                obj.insert("error".to_string(), serde_json::json!(message));
            }
        }
    }
    if let Some(obj) = state.as_object_mut() {
        obj.insert(
            "normalized_at_ms".to_string(),
            serde_json::json!(now_epoch_ms_i64()),
        );
        obj.insert("normalization_note".to_string(), serde_json::json!(message));
    }
}

#[derive(Debug, Clone, serde::Serialize)]
struct Phase2CanonicalInstall {
    id: String,
    attempt_no: u32,
    status: String,
    force: bool,
    held: bool,
}

/// WP-0353: the SurrealDB desktop reads the same canonical selection from its job store.
fn phase2_canonical_install_surreal(job_id: Option<&str>) -> Result<Option<Phase2CanonicalInstall>, String> {
    let Some(store) = AGENT_APP_HANDLE.get()
        .and_then(|app| app.try_state::<std::sync::Arc<voxvulgi_engine::surreal_trial::SurrealTrial>>())
    else { return Ok(None); };
    Ok(store.desktop_phase2_canonical_install(job_id)?.map(|install| Phase2CanonicalInstall {
        id: install.id, attempt_no: install.attempt_no, status: install.status, force: install.force, held: install.held,
    }))
}

// WP-0354 MT-04: a SurrealDB build has only the SurrealDB arm; the SQLite read below is not compiled.
fn phase2_canonical_install(_paths: &AppPaths, job_id: Option<&str>) -> Result<Option<Phase2CanonicalInstall>, String> {
    phase2_canonical_install_surreal(job_id)
}

/// `lookup` reads the installer job from the build's job store (SQLite, or SurrealDB once retired).
fn normalize_phase2_latest_state_with(
    mut state: serde_json::Value,
    lookup: impl FnOnce(&str) -> Result<Option<jobs::JobRow>, String>,
) -> (serde_json::Value, bool, bool, Option<String>) {
    let active = phase2_latest_state_has_active_steps(&state);
    if !active {
        return (state, false, false, None);
    }

    let Some(job_id) = state
        .get("job_id")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        mark_phase2_active_steps_terminal(
            &mut state,
            "stale",
            None,
            "Installer state is stale; no matching job id was recorded.",
        );
        return (state, false, true, None);
    };

    match lookup(job_id) {
        Ok(Some(job)) => {
            let job_status = job_status_as_str(&job.status).to_string();
            match job.status {
                jobs::JobStatus::Queued | jobs::JobStatus::Running => {
                    (state, true, false, Some(job_status))
                }
                jobs::JobStatus::Succeeded => {
                    mark_phase2_active_steps_terminal(
                        &mut state,
                        "done",
                        job.finished_at_ms,
                        "Installer job finished after this state file stopped updating.",
                    );
                    (state, false, false, Some(job_status))
                }
                jobs::JobStatus::Failed => {
                    let detail = job
                        .error
                        .as_deref()
                        .unwrap_or("Installer job failed before this state file could finish.");
                    let status = if detail.to_ascii_lowercase().contains("interrupted") {
                        "interrupted"
                    } else {
                        "failed"
                    };
                    mark_phase2_active_steps_terminal(
                        &mut state,
                        status,
                        job.finished_at_ms,
                        detail,
                    );
                    (state, false, true, Some(job_status))
                }
                jobs::JobStatus::Canceled => {
                    mark_phase2_active_steps_terminal(
                        &mut state,
                        "canceled",
                        job.finished_at_ms,
                        "Installer job was canceled before this state file could finish.",
                    );
                    (state, false, true, Some(job_status))
                }
            }
        }
        Ok(None) => {
            mark_phase2_active_steps_terminal(
                &mut state,
                "stale",
                None,
                "Installer state is stale; the matching job was not found.",
            );
            (state, false, true, None)
        }
        Err(err) => {
            let err_text = err.to_string();
            let err_text_lower = err_text.to_ascii_lowercase();
            if err_text_lower.contains("database is locked")
                || err_text_lower.contains("database table is locked")
                || err_text_lower.contains("sqlite_locked")
                || err_text_lower.contains("database is busy")
                || err_text_lower.contains("database busy")
                || err_text_lower.contains("sqlite_busy")
            {
                if let Some(obj) = state.as_object_mut() {
                    obj.insert(
                        "normalization_note".to_string(),
                        serde_json::json!("Installer job state could not be verified due temporary database lock; retaining active steps."),
                    );
                }
                return (state, active, false, None);
            }
            mark_phase2_active_steps_terminal(
                &mut state,
                "stale",
                None,
                &format!("Installer state could not be checked against the job database: {err}"),
            );
            (state, false, true, None)
        }
    }
}

fn startup_phase_label(phase_id: &str) -> &'static str {
    match phase_id {
        "app_dirs" => "App data + output layout",
        "db_schema" => "Database schema",
        "job_runner" => "Job runner",
        "offline_bundle" => "Offline bundle hydration",
        _ => "Startup task",
    }
}

fn diagnostics_trace_file_path(paths: &AppPaths) -> Result<std::path::PathBuf, String> {
    let dir = paths
        .effective_diagnostics_trace_dir()
        .map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("diagnostics_trace.jsonl"))
}

const DIAGNOSTICS_TRACE_NORMAL_MAX_BYTES: u64 = 32 * 1024 * 1024;
const DIAGNOSTICS_TRACE_INCIDENT_MAX_BYTES: u64 = 64 * 1024 * 1024;
const DIAGNOSTICS_TRACE_RETAINED_FILES: usize = 5;
const DIAGNOSTICS_TRACE_RETAINED_AGE_MS: i64 = 24 * 60 * 60 * 1000;
const DIAGNOSTICS_TRACE_QUEUE_CAPACITY: usize = 2048;
const DIAGNOSTICS_INCIDENT_DURATION_MS: i64 = 10 * 60 * 1000;
const DIAGNOSTICS_TRACE_MAX_ROW_BYTES: usize = 256 * 1024;
const DIAGNOSTICS_TRACE_TAIL_READ_BYTES: u64 = 4 * 1024 * 1024;
const DIAGNOSTICS_INCIDENT_RETAINED_COUNT: usize = 12;
const DIAGNOSTICS_INCIDENT_RETAINED_AGE_MS: i64 = 14 * 24 * 60 * 60 * 1000;

fn redact_diagnostics_value(value: serde_json::Value) -> serde_json::Value {
    fn sensitive_key(key: &str) -> bool {
        let k = key.to_ascii_lowercase();
        [
            "password",
            "passwd",
            "token",
            "secret",
            "cookie",
            "authorization",
            "api_key",
            "apikey",
            "proxy",
            "path",
            "file",
            "dir",
            "root",
            "url",
            "command_line",
        ]
        .iter()
        .any(|part| k.contains(part))
    }
    fn redact_text(input: String) -> String {
        fn redact_url_userinfo(token: &str) -> String {
            let Some(scheme) = token.find("://") else {
                return token.to_string();
            };
            let authority_start = scheme + 3;
            let authority_end = token[authority_start..]
                .find(['/', '?', '#'])
                .map(|v| authority_start + v)
                .unwrap_or(token.len());
            let Some(at_rel) = token[authority_start..authority_end].rfind('@') else {
                return token.to_string();
            };
            format!(
                "{}<redacted>@{}",
                &token[..authority_start],
                &token[authority_start + at_rel + 1..]
            )
        }
        fn tokenize_quoted(input: &str) -> Vec<String> {
            let mut tokens = Vec::new();
            let mut current = String::new();
            let mut quote = None;
            for character in input.chars() {
                if let Some(active_quote) = quote {
                    current.push(character);
                    if character == active_quote {
                        quote = None;
                    }
                } else if matches!(character, '\'' | '"') {
                    quote = Some(character);
                    current.push(character);
                } else if character.is_whitespace() {
                    if !current.is_empty() {
                        tokens.push(std::mem::take(&mut current));
                    }
                } else {
                    current.push(character);
                }
            }
            if !current.is_empty() {
                tokens.push(current);
            }
            tokens
        }
        fn sensitive_name(value: &str) -> bool {
            matches!(
                value
                    .trim()
                    .trim_start_matches('-')
                    .trim_end_matches(':')
                    .trim_matches(['\'', '"'])
                    .to_ascii_lowercase()
                    .as_str(),
                "password"
                    | "passwd"
                    | "token"
                    | "secret"
                    | "key"
                    | "api-key"
                    | "api_key"
                    | "apikey"
                    | "cookies"
                    | "cookie"
                    | "proxy"
                    | "authorization"
            )
        }
        fn authorization_name(value: &str) -> bool {
            matches!(
                value
                    .trim()
                    .trim_start_matches('-')
                    .trim_end_matches(':')
                    .trim_matches(['\'', '"'])
                    .to_ascii_lowercase()
                    .as_str(),
                "authorization" | "proxy-authorization"
            )
        }
        fn authorization_scheme(value: &str) -> bool {
            matches!(
                value
                    .trim()
                    .trim_matches(['\'', '"'])
                    .trim_end_matches([':', '='])
                    .to_ascii_lowercase()
                    .as_str(),
                "bearer" | "basic"
            )
        }
        static QUOTED_HEADER_AUTH_RE: OnceLock<regex::Regex> = OnceLock::new();
        static AUTH_TUPLE_RE: OnceLock<regex::Regex> = OnceLock::new();
        let quoted_header_auth_re = QUOTED_HEADER_AUTH_RE.get_or_init(|| {
            regex::Regex::new(
                r#"(?i)(--header(?:=|\s+))(["'])(\s*(?:proxy-)?authorization\s*:)\s*[^"']*(["'])"#,
            )
            .expect("valid quoted header redaction regex")
        });
        let input = quoted_header_auth_re
            .replace_all(&input, "$1$2$3 <redacted>$4")
            .to_string();
        let auth_tuple_re = AUTH_TUPLE_RE.get_or_init(|| regex::Regex::new(
            r#"(?i)\b((?:proxy-)?authorization)\b\s*[:=]\s*(?:bearer|basic)\s+(?:"[^"]*"|'[^']*'|[^\s,;:=]+)"#,
        ).expect("valid authorization tuple regex"));
        let input = auth_tuple_re
            .replace_all(&input, "$1: <redacted>")
            .to_string();
        let mut out = Vec::new();
        let mut redact_next = false;
        // 0 = none, 1 = authorization value or scheme, 2 = credential after a scheme.
        let mut authorization_state = 0_u8;
        for token in tokenize_quoted(&input) {
            if authorization_state != 0 {
                if matches!(token.as_str(), "=" | ":") {
                    out.push(token);
                    continue;
                }
                let value = token.trim_start_matches([':', '=']);
                let prefix_bytes = token.len() - value.len();
                if value.is_empty() {
                    out.push(token);
                    continue;
                }
                let was_scheme = authorization_state == 1 && authorization_scheme(value);
                out.push(format!("{}<redacted>", &token[..prefix_bytes]));
                authorization_state = if was_scheme { 2 } else { 0 };
                continue;
            }
            if redact_next {
                if matches!(token.as_str(), "=" | ":") {
                    out.push(token);
                    continue;
                }
                out.push("<redacted>".to_string());
                redact_next = false;
                continue;
            }
            let lower = token.to_ascii_lowercase();
            if lower == "bearer" {
                out.push(token.to_string());
                redact_next = true;
                continue;
            }
            if authorization_name(&token) {
                out.push(token.to_string());
                authorization_state = 1;
                continue;
            }
            if sensitive_name(&token) {
                out.push(token.to_string());
                redact_next = true;
                continue;
            }
            if let Some((name, value)) = token.split_once('=') {
                if sensitive_name(name) {
                    out.push(format!("{name}=<redacted>"));
                    if authorization_name(name) {
                        authorization_state = if value.is_empty() {
                            1
                        } else if authorization_scheme(value) {
                            2
                        } else {
                            0
                        };
                    } else {
                        redact_next = value.is_empty();
                    }
                    continue;
                }
            }
            if let Some((name, value)) = token.split_once(':') {
                if sensitive_name(name) {
                    out.push(format!("{name}:<redacted>"));
                    if authorization_name(name) {
                        authorization_state = if value.is_empty() {
                            1
                        } else if authorization_scheme(value) {
                            2
                        } else {
                            0
                        };
                    } else {
                        redact_next = value.is_empty();
                    }
                    continue;
                }
            }
            if lower.starts_with("authorization:") {
                out.push("authorization:<redacted>".to_string());
                continue;
            }
            if token.contains(":\\")
                || token.starts_with("\\\\")
                || token.contains("/Users/")
                || token.contains("/home/")
            {
                out.push("<redacted_path>".to_string());
                continue;
            }
            out.push(redact_url_userinfo(&token));
        }
        out.join(" ")
    }
    match value {
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.into_iter()
                .map(|(key, value)| {
                    let value = if key == "file_bytes_read" && (value.is_number() || value.is_null()) {
                        value
                    } else if sensitive_key(&key) {
                        serde_json::Value::String("<redacted>".into())
                    } else {
                        redact_diagnostics_value(value)
                    };
                    (key, value)
                })
                .collect(),
        ),
        serde_json::Value::Array(values) => {
            serde_json::Value::Array(values.into_iter().map(redact_diagnostics_value).collect())
        }
        serde_json::Value::String(value) => serde_json::Value::String(redact_text(value)),
        other => other,
    }
}

fn diagnostics_capture_state_file(paths: &AppPaths) -> Result<std::path::PathBuf, String> {
    let dir = paths
        .effective_diagnostics_trace_dir()
        .map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("capture_state.json"))
}

fn diagnostics_capture_state() -> &'static Mutex<DiagnosticsCaptureStatus> {
    DIAGNOSTICS_CAPTURE_STATE.get_or_init(|| Mutex::new(DiagnosticsCaptureStatus::default()))
}

fn ensure_diagnostics_trace_mutation_allowed(paths: &AppPaths) -> Result<(), String> {
    let status = load_diagnostics_capture_state(paths);
    if status.mode != "normal" || status.armed_trigger.is_some() {
        return Err(format!(
            "diagnostics trace folder is pinned while capture is {}",
            if status.mode == "incident" {
                "active"
            } else {
                "armed"
            }
        ));
    }
    Ok(())
}

fn diagnostics_unique_id(prefix: &str) -> String {
    format!(
        "{prefix}-{}-{}-{}",
        now_epoch_ms_i64(),
        std::process::id(),
        DIAGNOSTICS_ID_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    )
}

fn write_json_atomic(path: &std::path::Path, value: &impl serde::Serialize) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    voxvulgi_engine::persistence::atomic_write_bytes(path, &bytes).map_err(|e| e.to_string())
}

fn persist_diagnostics_capture_state(
    paths: &AppPaths,
    status: &DiagnosticsCaptureStatus,
) -> Result<(), String> {
    write_json_atomic(&diagnostics_capture_state_file(paths)?, status)
}

fn load_diagnostics_capture_state(paths: &AppPaths) -> DiagnosticsCaptureStatus {
    let loaded = diagnostics_capture_state_file(paths)
        .ok()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|raw| serde_json::from_str::<DiagnosticsCaptureStatus>(&raw).ok())
        .unwrap_or_default();
    let mut state = diagnostics_capture_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *state = loaded.clone();
    loaded
}

fn finalize_diagnostics_incident_manifest(
    status: &DiagnosticsCaptureStatus,
    outcome: &str,
) -> Result<(), String> {
    let Some(artifact_dir) = status.artifact_dir.as_deref() else {
        return Ok(());
    };
    let incident_dir = std::path::PathBuf::from(artifact_dir);
    let incident_trace_bytes = std::fs::metadata(incident_dir.join("trace.jsonl"))
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    let manifest = serde_json::json!({
        "wp": "WP-0298",
        "incident_id": status.incident_id,
        "status": outcome,
        "trace_path": incident_dir.join("trace.jsonl").to_string_lossy(),
        "incident_trace_bytes": incident_trace_bytes,
        "started_at_ms": status.started_at_ms,
        "finished_at_ms": now_epoch_ms_i64(),
        "capture": status,
    });
    write_json_atomic(&incident_dir.join("manifest.json"), &manifest)
}

fn rotate_diagnostics_trace_if_needed(
    path: &std::path::Path,
    max_bytes: u64,
    incoming_bytes: u64,
) -> Result<(), String> {
    #[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
    struct RotationState {
        current_started_at_ms: i64,
        last_rotation_at_ms: Option<i64>,
        rotation_count: u64,
        compressed_files: u64,
        last_rotation_reason: Option<String>,
    }
    let state_path = path.with_file_name("diagnostics_trace.rotation_state.json");
    let state_was_missing = !state_path.exists();
    let mut state = std::fs::read_to_string(&state_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<RotationState>(&raw).ok())
        .unwrap_or_default();
    let now = now_epoch_ms_i64();
    if state.current_started_at_ms <= 0 {
        state.current_started_at_ms = std::fs::metadata(path)
            .ok()
            .and_then(|meta| meta.created().or_else(|_| meta.modified()).ok())
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis() as i64)
            .unwrap_or(now);
    }
    let bytes = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
    let size_due = bytes.saturating_add(incoming_bytes) > max_bytes;
    let age_due = bytes > 0
        && now.saturating_sub(state.current_started_at_ms) >= DIAGNOSTICS_TRACE_RETAINED_AGE_MS;
    if !size_due && !age_due {
        // Persist the generation start once, not on every accepted trace row. Rewriting this
        // small state file for every event used to turn diagnostics into its own I/O hotspot.
        if state_was_missing {
            write_json_atomic(
                &state_path,
                &serde_json::to_value(&state).map_err(|e| e.to_string())?,
            )?;
        }
        return Ok(());
    }
    reconcile_diagnostics_trace_rotation(path)?;
    let generation_id = diagnostics_unique_id("tracegen");
    let journal_path = path.with_file_name("diagnostics_trace.rotation_journal.json");
    write_json_atomic(
        &journal_path,
        &serde_json::json!({
            "schema_version": 1,
            "generation_id": generation_id,
            "stage": "prepared",
            "created_at_ms": now,
        }),
    )?;
    reconcile_diagnostics_trace_rotation(path)?;
    state.current_started_at_ms = now;
    state.last_rotation_at_ms = Some(now);
    state.rotation_count = state.rotation_count.saturating_add(1);
    state.compressed_files = count_compressed_trace_files(path) as u64;
    state.last_rotation_reason = Some(if size_due { "size" } else { "age" }.to_string());
    DIAGNOSTICS_TRACE_ROTATIONS_TOTAL.store(state.rotation_count, Ordering::Relaxed);
    DIAGNOSTICS_TRACE_COMPRESSED_TOTAL.store(state.compressed_files, Ordering::Relaxed);
    write_json_atomic(
        &state_path,
        &serde_json::to_value(&state).map_err(|e| e.to_string())?,
    )?;
    Ok(())
}

fn reconcile_diagnostics_trace_rotation(path: &std::path::Path) -> Result<(), String> {
    let journal_path = path.with_file_name("diagnostics_trace.rotation_journal.json");
    let legacy_pending = path.with_file_name("diagnostics_trace.rotation_pending.jsonl");
    if legacy_pending.exists() && !journal_path.exists() {
        let generation_id = diagnostics_unique_id("legacy-tracegen");
        let generation_path = trace_generation_path(path, &generation_id, "jsonl");
        std::fs::rename(&legacy_pending, &generation_path).map_err(|e| e.to_string())?;
    }

    if journal_path.exists() {
        let journal: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(&journal_path).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        let generation_id = journal
            .get("generation_id")
            .and_then(|value| value.as_str())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "diagnostics rotation journal has no generation id".to_string())?;
        let generation_path = trace_generation_path(path, generation_id, "jsonl");
        if !generation_path.exists() && path.exists() {
            std::fs::rename(path, &generation_path).map_err(|e| e.to_string())?;
        }
        finalize_trace_generation(path, generation_id)?;
        std::fs::remove_file(&journal_path).map_err(|e| e.to_string())?;
    }

    // Migrate every historical numbered generation once. Keeping legacy ZIPs beside immutable
    // generations would let the retained set grow to twice the advertised bound, so ZIPs are
    // renamed into the same immutable namespace before the single global prune below.
    for index in 1..=DIAGNOSTICS_TRACE_RETAINED_FILES {
        let legacy = path.with_file_name(format!("diagnostics_trace.{index}.jsonl"));
        if legacy.exists() {
            let generation_id = diagnostics_unique_id(&format!("legacy-{index}"));
            std::fs::rename(
                &legacy,
                trace_generation_path(path, &generation_id, "jsonl"),
            )
            .map_err(|e| e.to_string())?;
        }
        let legacy_zip = path.with_file_name(format!("diagnostics_trace.{index}.zip"));
        if legacy_zip.exists() {
            let generation_id = diagnostics_unique_id(&format!("legacy-zip-{index}"));
            std::fs::rename(
                &legacy_zip,
                trace_generation_path(path, &generation_id, "zip"),
            )
            .map_err(|e| e.to_string())?;
        }
    }

    // A crash may occur after the active file was renamed but before its journal was durable.
    // Immutable generation names make those orphans safe to discover and finish exactly once.
    for generation_path in trace_generation_files(path, "jsonl")? {
        if let Some(generation_id) = trace_generation_id(&generation_path, "jsonl") {
            finalize_trace_generation(path, &generation_id)?;
        }
    }
    prune_trace_generations(path)
}

fn trace_generation_path(
    path: &std::path::Path,
    generation_id: &str,
    extension: &str,
) -> std::path::PathBuf {
    path.with_file_name(format!(
        "diagnostics_trace.generation.{generation_id}.{extension}"
    ))
}

fn trace_generation_id(path: &std::path::Path, extension: &str) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    name.strip_prefix("diagnostics_trace.generation.")?
        .strip_suffix(&format!(".{extension}"))
        .map(str::to_string)
}

fn trace_generation_files(
    path: &std::path::Path,
    extension: &str,
) -> Result<Vec<std::path::PathBuf>, String> {
    let Some(parent) = path.parent() else {
        return Ok(Vec::new());
    };
    let mut files = std::fs::read_dir(parent)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|candidate| trace_generation_id(candidate, extension).is_some())
        .collect::<Vec<_>>();
    files.sort_by_key(|candidate| {
        candidate
            .metadata()
            .ok()
            .and_then(|meta| meta.modified().ok())
    });
    Ok(files)
}

fn finalize_trace_generation(path: &std::path::Path, generation_id: &str) -> Result<(), String> {
    let source = trace_generation_path(path, generation_id, "jsonl");
    let destination = trace_generation_path(path, generation_id, "zip");
    if source.exists() {
        merge_rotated_trace_aggregate(path, &source, generation_id)?;
        if !destination.exists() {
            compress_trace_jsonl(&source, &destination)?;
        } else {
            std::fs::remove_file(&source).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn prune_trace_generations(path: &std::path::Path) -> Result<(), String> {
    let mut generations = trace_generation_files(path, "zip")?;
    generations.sort_by_key(|candidate| {
        std::cmp::Reverse(
            candidate
                .metadata()
                .ok()
                .and_then(|meta| meta.modified().ok()),
        )
    });
    for old in generations
        .into_iter()
        .skip(DIAGNOSTICS_TRACE_RETAINED_FILES)
    {
        std::fs::remove_file(old).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn count_compressed_trace_files(path: &std::path::Path) -> usize {
    let immutable = trace_generation_files(path, "zip")
        .map(|files| files.len())
        .unwrap_or(0);
    immutable
        + (1..=DIAGNOSTICS_TRACE_RETAINED_FILES)
            .filter(|index| {
                path.with_file_name(format!("diagnostics_trace.{index}.zip"))
                    .exists()
            })
            .count()
}

fn compress_trace_jsonl(
    source: &std::path::Path,
    destination: &std::path::Path,
) -> Result<(), String> {
    use std::io::{Read as _, Write as _};
    let temp = destination.with_extension("zip.tmp");
    let output = std::fs::File::create(&temp).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipWriter::new(output);
    archive
        .start_file(
            "diagnostics_trace.jsonl",
            zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Deflated),
        )
        .map_err(|e| e.to_string())?;
    let mut input = std::fs::File::open(source).map_err(|e| e.to_string())?;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = input.read(&mut buffer).map_err(|e| e.to_string())?;
        if read == 0 {
            break;
        }
        archive
            .write_all(&buffer[..read])
            .map_err(|e| e.to_string())?;
    }
    archive.finish().map_err(|e| e.to_string())?;
    std::fs::rename(&temp, destination).map_err(|e| e.to_string())?;
    std::fs::remove_file(source).map_err(|e| e.to_string())
}

fn merge_rotated_trace_aggregate(
    trace_path: &std::path::Path,
    source: &std::path::Path,
    generation_id: &str,
) -> Result<(), String> {
    use std::io::BufRead as _;
    let aggregate_path = trace_path.with_file_name("diagnostics_trace.aggregate.json");
    let mut aggregate = std::fs::read_to_string(&aggregate_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .unwrap_or_else(
            || serde_json::json!({"schema_version":1,"events":{},"rows_total":0,"updated_at_ms":0,"merged_generations":[]}),
        );
    let merged = aggregate
        .get("merged_generations")
        .and_then(|value| value.as_array())
        .map(|values| {
            values
                .iter()
                .any(|value| value.as_str() == Some(generation_id))
        })
        .unwrap_or(false);
    if merged {
        return Ok(());
    }
    let events = aggregate["events"]
        .as_object_mut()
        .ok_or_else(|| "diagnostics aggregate events is not an object".to_string())?;
    let reader = std::io::BufReader::new(std::fs::File::open(source).map_err(|e| e.to_string())?);
    let mut added = 0_u64;
    for line in reader.lines() {
        let line = line.map_err(|e| e.to_string())?;
        let Ok(row) = serde_json::from_str::<DiagnosticsTraceEntry>(&line) else {
            continue;
        };
        let count = events
            .get(&row.event)
            .and_then(|value| value.as_u64())
            .unwrap_or(0);
        events.insert(row.event, serde_json::json!(count.saturating_add(1)));
        added = added.saturating_add(1);
    }
    aggregate["rows_total"] = serde_json::json!(aggregate["rows_total"]
        .as_u64()
        .unwrap_or(0)
        .saturating_add(added));
    aggregate["updated_at_ms"] = serde_json::json!(now_epoch_ms_i64());
    if !aggregate["merged_generations"].is_array() {
        aggregate["merged_generations"] = serde_json::json!([]);
    }
    aggregate["merged_generations"]
        .as_array_mut()
        .expect("merged generation array")
        .push(serde_json::json!(generation_id));
    if let Some(generations) = aggregate["merged_generations"].as_array_mut() {
        const AGGREGATE_GENERATION_RECEIPT_CAPACITY: usize = 64;
        if generations.len() > AGGREGATE_GENERATION_RECEIPT_CAPACITY {
            generations.drain(..generations.len() - AGGREGATE_GENERATION_RECEIPT_CAPACITY);
        }
    }
    write_json_atomic(&aggregate_path, &aggregate)
}

fn prune_diagnostics_incidents(paths: &AppPaths, active: Option<&str>) -> Result<(), String> {
    let root = paths
        .effective_diagnostics_trace_dir()
        .map_err(|e| e.to_string())?
        .join("incidents");
    if !root.exists() {
        return Ok(());
    }
    let now = now_epoch_ms_i64();
    let mut dirs = std::fs::read_dir(&root)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .collect::<Vec<_>>();
    dirs.sort_by_key(|entry| {
        std::cmp::Reverse(entry.metadata().ok().and_then(|m| m.modified().ok()))
    });
    let active_present = active.is_some_and(|id| {
        dirs.iter()
            .any(|entry| entry.file_name().to_string_lossy() == id)
    });
    let nonactive_capacity =
        DIAGNOSTICS_INCIDENT_RETAINED_COUNT.saturating_sub(usize::from(active_present));
    let mut retained_nonactive = 0usize;
    for entry in dirs {
        let name = entry.file_name().to_string_lossy().to_string();
        if active == Some(name.as_str()) {
            continue;
        }
        let modified_ms = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let expired = now.saturating_sub(modified_ms) > DIAGNOSTICS_INCIDENT_RETAINED_AGE_MS;
        if expired || retained_nonactive >= nonactive_capacity {
            std::fs::remove_dir_all(entry.path()).map_err(|e| e.to_string())?;
        } else {
            retained_nonactive += 1;
        }
    }
    Ok(())
}

fn diagnostics_capture_envelope(
    paths: &AppPaths,
    event: &str,
    details: &serde_json::Value,
) -> (Option<String>, Option<String>, u64, bool) {
    let now = now_epoch_ms_i64();
    let mut state = diagnostics_capture_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if state.expires_at_ms.is_some_and(|expires| expires <= now) {
        let previous = state.clone();
        state.mode = "normal".to_string();
        state.armed_trigger = None;
        state.incident_id = None;
        state.started_at_ms = None;
        state.expires_at_ms = None;
        state.max_trace_bytes = DIAGNOSTICS_TRACE_NORMAL_MAX_BYTES;
        state.artifact_dir = None;
        state.root_span_id = None;
        state.active_panel_span_id = None;
        if finalize_diagnostics_incident_manifest(&previous, "completed_expired").is_err() {
            record_diagnostics_persistence_failure();
        }
        if persist_diagnostics_capture_state(paths, &state).is_err() {
            record_diagnostics_persistence_failure();
        }
    }
    let should_trigger = match state.armed_trigger.as_deref() {
        Some("panel_switch") => event == "panel_switch",
        Some("job_start") => matches!(event, "job_started" | "job_track_dispatched"),
        _ => false,
    };
    if should_trigger {
        let incident_id = state
            .incident_id
            .clone()
            .unwrap_or_else(|| diagnostics_unique_id("incident"));
        let trace_dir = paths.effective_diagnostics_trace_dir().ok();
        state.mode = "incident".to_string();
        state.armed_trigger = None;
        state.incident_id = Some(incident_id.clone());
        state.started_at_ms = Some(now);
        state.expires_at_ms = Some(now + DIAGNOSTICS_INCIDENT_DURATION_MS);
        state.max_trace_bytes = DIAGNOSTICS_TRACE_INCIDENT_MAX_BYTES;
        state.artifact_dir = trace_dir.map(|dir| {
            dir.join("incidents")
                .join(&incident_id)
                .to_string_lossy()
                .to_string()
        });
        state.root_span_id = details
            .get("span_id")
            .and_then(|value| value.as_str())
            .map(str::to_string)
            .or_else(|| {
                details
                    .get("transition_id")
                    .map(|value| format!("panel-{value}"))
            });
        if persist_diagnostics_capture_state(paths, &state).is_err() {
            record_diagnostics_persistence_failure();
        }
    }
    let span_id = details
        .get("span_id")
        .and_then(|value| value.as_str())
        .map(str::to_string)
        .or_else(|| {
            details
                .get("transition_id")
                .map(|value| format!("panel-{value}"))
        })
        .or_else(|| {
            details
                .get("invocation_id")
                .map(|value| format!("invoke-{value}"))
        });
    let incident_id = (state.mode == "incident")
        .then(|| state.incident_id.clone())
        .flatten();
    (incident_id, span_id, state.max_trace_bytes, should_trigger)
}

fn activate_panel_capture_before_navigation(
    paths: &AppPaths,
    page: &str,
    transition_id: u64,
    panel_span_id: &str,
    parent_span_id: Option<&str>,
) -> Result<DiagnosticsPanelTransitionReceipt, String> {
    let page = page.trim();
    let panel_span_id = panel_span_id.trim();
    if page.is_empty() || panel_span_id.is_empty() {
        return Err("panel transition page and span_id are required".to_string());
    }
    let _write_guard = DIAGNOSTICS_TRACE_WRITE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| "diagnostics trace write lock is poisoned".to_string())?;
    let details = serde_json::json!({
        "page": page,
        "transition_id": transition_id,
        "span_id": panel_span_id,
        "parent_span_id": parent_span_id,
    });
    let (incident_id, _, _, activated_armed_capture) =
        diagnostics_capture_envelope(paths, "panel_switch", &details);
    let capture_mode = {
        let mut state = diagnostics_capture_state()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.mode == "incident" {
            state.active_panel_span_id = Some(panel_span_id.to_string());
            persist_diagnostics_capture_state(paths, &state)?;
        }
        state.mode.clone()
    };
    Ok(DiagnosticsPanelTransitionReceipt {
        incident_id,
        panel_span_id: panel_span_id.to_string(),
        parent_span_id: parent_span_id.map(str::to_string),
        capture_mode,
        activated_armed_capture,
    })
}

fn cancel_superseded_panel_capture(
    paths: &AppPaths,
    incident_id: &str,
    panel_span_id: &str,
) -> Result<bool, String> {
    let _write_guard = DIAGNOSTICS_TRACE_WRITE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| "diagnostics trace write lock is poisoned".to_string())?;
    let mut state = diagnostics_capture_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if state.mode != "incident"
        || state.armed_trigger.is_some()
        || state.incident_id.as_deref() != Some(incident_id)
        || state.root_span_id.as_deref() != Some(panel_span_id)
    {
        return Ok(false);
    }
    let now = now_epoch_ms_i64();
    state.mode = "normal".to_string();
    state.armed_trigger = Some("panel_switch".to_string());
    state.armed_at_ms = Some(now);
    state.started_at_ms = None;
    state.expires_at_ms = Some(now + DIAGNOSTICS_INCIDENT_DURATION_MS);
    state.max_trace_bytes = DIAGNOSTICS_TRACE_INCIDENT_MAX_BYTES;
    state.artifact_dir = None;
    state.root_span_id = None;
    state.active_panel_span_id = None;
    persist_diagnostics_capture_state(paths, &state)?;
    Ok(true)
}

/// `include_children` attaches thread count and direct child processes
/// (WP-0320 MT-2); only `database_locked`/`database_busy` rows ask for it, so
/// every other trace row keeps the small, cheap snapshot it always had.
fn capture_process_snapshot(include_children: bool) -> Option<DiagnosticsProcessSnapshot> {
    let pid = sysinfo::get_current_pid().ok()?;
    let mut system = System::new();
    system.refresh_memory();
    if include_children {
        system.refresh_processes(ProcessesToUpdate::All, true);
    } else {
        system.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
    }
    let process = system.process(pid)?;
    let thread_count = process.tasks().map(|tasks| tasks.len());
    let cpu_percent = process.cpu_usage();
    let rss_bytes = process.memory();
    let virtual_bytes = process.virtual_memory();
    let children = include_children.then(|| {
        // Defensively bounded even in the "full" snapshot: a runaway spawn
        // storm must not make this probe itself pathological. The trace-row
        // cap below still applies its own 25-entry cap on top of this.
        const MAX_CAPTURED_CHILDREN: usize = 1000;
        let mut found: Vec<DiagnosticsChildProcessSnapshot> = system
            .processes()
            .values()
            .filter(|candidate| candidate.parent() == Some(pid))
            .take(MAX_CAPTURED_CHILDREN)
            .map(|candidate| DiagnosticsChildProcessSnapshot {
                pid: candidate.pid().as_u32(),
                name: candidate.name().to_string_lossy().to_string(),
                cmd: candidate
                    .cmd()
                    .iter()
                    .map(|part| part.to_string_lossy().to_string())
                    .collect::<Vec<_>>()
                    .join(" "),
            })
            .collect();
        found.sort_by_key(|child| child.pid);
        found
    });
    Some(DiagnosticsProcessSnapshot {
        pid: Some(pid.as_u32()),
        cpu_percent: Some(cpu_percent),
        rss_bytes: Some(rss_bytes),
        virtual_bytes: Some(virtual_bytes),
        system_used_bytes: Some(system.used_memory()),
        system_total_bytes: Some(system.total_memory()),
        thread_count,
        children,
    })
}

/// Shrinks a process snapshot for the trace-row size cap (WP-0320 MT-2):
/// keeps pid/thread count and at most 25 children, with each child's command
/// line truncated to 200 characters.
fn capped_process_snapshot(process: &DiagnosticsProcessSnapshot) -> DiagnosticsProcessSnapshot {
    const MAX_CAPPED_CHILDREN: usize = 25;
    const MAX_CHILD_CMD_CHARS: usize = 200;
    let mut capped = process.clone();
    if let Some(children) = capped.children.as_mut() {
        children.truncate(MAX_CAPPED_CHILDREN);
        for child in children.iter_mut() {
            if child.cmd.chars().count() > MAX_CHILD_CMD_CHARS {
                child.cmd = child.cmd.chars().take(MAX_CHILD_CMD_CHARS).collect::<String>() + "...";
            }
        }
    }
    capped
}

/// Shrinks an oversized `database_locked`/`database_busy` row in stages so
/// the lock evidence survives the trace-row cap instead of being replaced
/// wholesale (WP-0320 MT-2, evidence: three ~264 KB rows dropped entirely).
/// Stage 1 caps the process snapshot's child list; stage 2 drops `process`
/// entirely. If history alone exceeds the cap, retain its latest tail and
/// current-incident IDs without dropping admitted candidates or attribution.
/// Exceptionally large error text is bounded separately and explicitly marked.
fn fit_lock_row_to_cap(
    mut row: DiagnosticsTraceEntry,
    max_bytes: usize,
) -> (DiagnosticsTraceEntry, bool) {
    let fits = |row: &DiagnosticsTraceEntry| {
        serde_json::to_string(row)
            .map(|line| line.len().saturating_add(1) <= max_bytes)
            .unwrap_or(false)
    };
    if fits(&row) {
        return (row, false);
    }
    if let Some(process) = row.process.as_ref() {
        row.process = Some(capped_process_snapshot(process));
        if fits(&row) {
            return (row, false);
        }
    }
    if row.process.is_some() {
        row.process = None;
        if fits(&row) {
            return (row, false);
        }
    }
    const HISTORY_TAIL: usize = 32;
    let mut incident_ids = std::collections::HashSet::new();
    for key in ["operation_id", "failed_operation_id"] {
        if let Some(id) = row.details.get(key).and_then(serde_json::Value::as_u64) {
            incident_ids.insert(id);
        }
    }
    if let Some(candidates) = row.details.pointer("/contention/active_internal_candidates")
        .and_then(serde_json::Value::as_array) {
        for candidate in candidates {
            if let Some(id) = candidate["operation_id"].as_u64() { incident_ids.insert(id); }
        }
    }
    if let Some(contention) = row.details.get_mut("contention").and_then(serde_json::Value::as_object_mut) {
        if let Some(history) = contention.get_mut("recent_receipts").and_then(serde_json::Value::as_array_mut) {
            let original = history.len();
            let tail_start = original.saturating_sub(HISTORY_TAIL);
            let mut index = 0;
            history.retain(|receipt| {
                let retain = index >= tail_start || receipt["operation_id"].as_u64()
                    .is_some_and(|id| incident_ids.contains(&id));
                index += 1;
                retain
            });
            let retained = history.len();
            contention.insert("history_compaction".into(), serde_json::json!({
                "original_count":original,"retained_count":retained,"omitted_count":original-retained,
                "latest_tail_limit":HISTORY_TAIL,"current_incident_ids_preserved":true,
                "reason":"trace_row_cap_history_only"
            }));
        }
    }
    if fits(&row) { return (row, false); }
    if let Some(error) = row.details.get("error").and_then(serde_json::Value::as_str) {
        const MAX_ERROR_CHARS: usize = 8192;
        let bounded: String = error.chars().take(MAX_ERROR_CHARS).collect();
        if bounded.len() < error.len() {
            let original_bytes = error.len();
            let retained_bytes = bounded.len();
            row.details["error"] = serde_json::Value::String(bounded);
            row.details["error_truncation"] = serde_json::json!({
                "truncated":true,"original_bytes":original_bytes,"retained_bytes":retained_bytes,
                "max_chars":MAX_ERROR_CHARS,"retained":"prefix"
            });
        }
    }
    let still_over = !fits(&row);
    (row, still_over)
}

fn append_diagnostics_trace_row(
    paths: &AppPaths,
    event: String,
    mut details: serde_json::Value,
    level: String,
) -> Result<String, String> {
    let _write_guard = DIAGNOSTICS_TRACE_WRITE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| "diagnostics trace write lock is poisoned".to_string())?;
    let path = diagnostics_trace_file_path(paths)?;
    let (incident_id, span_id, max_trace_bytes, _) =
        diagnostics_capture_envelope(paths, &event, &details);
    if incident_id.is_some() {
        let parent_span_id = {
            let state = diagnostics_capture_state()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state
                .active_panel_span_id
                .clone()
                .or_else(|| state.root_span_id.clone())
        };
        if let (Some(parent_span_id), Some(object)) = (parent_span_id, details.as_object_mut()) {
            if span_id.as_deref() != Some(parent_span_id.as_str()) {
                object
                    .entry("parent_span_id".to_string())
                    .or_insert(serde_json::Value::String(parent_span_id));
            }
        }
    }
    // `database_locked`/`database_busy` rows must survive the row cap (WP-0320
    // MT-2): their `process` snapshot is captured with children so
    // `fit_lock_row_to_cap` below has something to shrink, and their
    // `details` (cmd/message/busy attribution) must never be replaced.
    let is_lock_row = matches!(event.as_str(), "database_locked" | "database_busy");
    let include_process_snapshot = is_lock_row
        || matches!(
            event.as_str(),
            "runtime_sample"
                | "freeze_detected"
                | "freeze_recovered"
                | "event_loop_skew"
                | "command_slow"
        );
    let mut row = DiagnosticsTraceEntry {
        ts_ms: now_epoch_ms_i64(),
        event,
        level,
        details: redact_diagnostics_value(details),
        process: include_process_snapshot
            .then(|| capture_process_snapshot(is_lock_row))
            .flatten(),
        incident_id: incident_id.clone(),
        span_id,
    };

    let mut line = serde_json::to_string(&row).map_err(|e| e.to_string())?;
    if line.len().saturating_add(1) > DIAGNOSTICS_TRACE_MAX_ROW_BYTES {
        let mut needs_generic_truncation = true;
        if is_lock_row {
            let (fitted, still_over) =
                fit_lock_row_to_cap(row.clone(), DIAGNOSTICS_TRACE_MAX_ROW_BYTES);
            row = fitted;
            needs_generic_truncation = still_over;
            if !needs_generic_truncation {
                line = serde_json::to_string(&row).map_err(|e| e.to_string())?;
            }
        }
        if needs_generic_truncation {
            let original_bytes = line.len().saturating_add(1);
            row.details = serde_json::json!({
                "reason": "trace_row_too_large",
                "original_event": row.event,
                "original_bytes": original_bytes,
                "max_row_bytes": DIAGNOSTICS_TRACE_MAX_ROW_BYTES,
            });
            row.event = "diagnostics_event_truncated".to_string();
            row.level = "warn".to_string();
            line = serde_json::to_string(&row).map_err(|e| e.to_string())?;
            record_diagnostics_loss(None);
        }
    }
    let line_bytes = line.len().saturating_add(1) as u64;
    rotate_diagnostics_trace_if_needed(&path, max_trace_bytes, line_bytes)?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| e.to_string())?;

    use std::io::Write as _;
    writeln!(file, "{line}").map_err(|e| e.to_string())?;

    // Clone once. Re-locking DIAGNOSTICS_CAPTURE_STATE in this branch used to
    // self-deadlock an armed capture on its first triggering event.
    let capture_snapshot = diagnostics_capture_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    if let (Some(incident_id), Some(artifact_dir)) =
        (incident_id, capture_snapshot.artifact_dir.clone())
    {
        let incident_dir = std::path::PathBuf::from(artifact_dir);
        std::fs::create_dir_all(&incident_dir).map_err(|e| e.to_string())?;
        let incident_path = incident_dir.join("trace.jsonl");
        let incident_bytes = std::fs::metadata(&incident_path)
            .map(|meta| meta.len())
            .unwrap_or(0);
        if incident_bytes.saturating_add(line_bytes) <= DIAGNOSTICS_TRACE_INCIDENT_MAX_BYTES {
            let mut incident_file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&incident_path)
                .map_err(|e| e.to_string())?;
            writeln!(incident_file, "{line}").map_err(|e| e.to_string())?;
        } else {
            record_diagnostics_loss(None);
        }
        let manifest_path = incident_dir.join("manifest.json");
        if !manifest_path.exists() {
            let manifest = serde_json::json!({
                "wp": "WP-0298",
                "incident_id": incident_id,
                "status": "capturing",
                "trace_path": incident_path.to_string_lossy(),
                "incident_trace_bytes": incident_bytes.saturating_add(line_bytes),
                "updated_at_ms": now_epoch_ms_i64(),
                "capture": capture_snapshot,
            });
            if write_json_atomic(&manifest_path, &manifest).is_err() {
                record_diagnostics_persistence_failure();
            }
            if prune_diagnostics_incidents(paths, Some(&incident_id)).is_err() {
                record_diagnostics_persistence_failure();
            }
        }
    }

    if let Ok(bytes) = std::fs::metadata(&path).map(|meta| meta.len()) {
        let mut state = diagnostics_capture_state()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.trace_bytes = bytes;
        state.dropped_events = DIAGNOSTICS_TRACE_DROPPED_TOTAL.load(Ordering::Relaxed);
    }

    Ok(path.to_string_lossy().to_string())
}

fn record_diagnostics_loss(category_total: Option<&AtomicU64>) {
    DIAGNOSTICS_TRACE_DROPPED_PENDING.fetch_add(1, Ordering::Relaxed);
    DIAGNOSTICS_TRACE_DROPPED_TOTAL.fetch_add(1, Ordering::Relaxed);
    if let Some(counter) = category_total {
        counter.fetch_add(1, Ordering::Relaxed);
    }
}

fn record_diagnostics_persistence_failure() {
    record_diagnostics_loss(Some(&DIAGNOSTICS_TRACE_ASYNC_WRITE_FAILURES_TOTAL));
}

fn flush_pending_diagnostics_loss_receipt(paths: &AppPaths) {
    let pending = DIAGNOSTICS_TRACE_DROPPED_PENDING.load(Ordering::Acquire);
    if pending == 0 {
        return;
    }
    match append_diagnostics_trace_row(
        paths,
        "diagnostics_events_dropped".to_string(),
        serde_json::json!({
            "dropped_events": pending,
            "dropped_events_total": DIAGNOSTICS_TRACE_DROPPED_TOTAL.load(Ordering::Relaxed),
            "async_write_failures_total": DIAGNOSTICS_TRACE_ASYNC_WRITE_FAILURES_TOTAL.load(Ordering::Relaxed),
            "queue_rejections_total": DIAGNOSTICS_TRACE_QUEUE_REJECTIONS_TOTAL.load(Ordering::Relaxed),
            "queue_capacity": DIAGNOSTICS_TRACE_QUEUE_CAPACITY,
        }),
        "warn".to_string(),
    ) {
        Ok(_) => {
            DIAGNOSTICS_TRACE_DROPPED_PENDING.fetch_sub(pending, Ordering::AcqRel);
        }
        Err(_) => {
            record_diagnostics_persistence_failure();
        }
    }
}

fn diagnostics_trace_queue() -> &'static SyncSender<DiagnosticsTraceWriteRequest> {
    DIAGNOSTICS_TRACE_QUEUE.get_or_init(|| {
        let (sender, receiver) =
            sync_channel::<DiagnosticsTraceWriteRequest>(DIAGNOSTICS_TRACE_QUEUE_CAPACITY);
        std::thread::Builder::new()
            .name("voxvulgi-diagnostics-writer".to_string())
            .spawn(move || {
                while let Ok(mut request) = receiver.recv() {
                    if let Some(barrier) = request.barrier_ack.take() {
                        let _ = barrier.try_send(());
                        continue;
                    }
                    flush_pending_diagnostics_loss_receipt(&request.paths);
                    let write_started_at_ms = now_epoch_ms_i64();
                    let queue_dwell_ms = write_started_at_ms.saturating_sub(request.enqueued_at_ms);
                    if matches!(request.event.as_str(), "main_thread_alive" | "worker_alive") {
                        if let Some(details) = request.details.as_object_mut() {
                            details.insert(
                                "received_at_ms".to_string(),
                                serde_json::json!(request.received_at_ms),
                            );
                            details.insert(
                                "enqueued_at_ms".to_string(),
                                serde_json::json!(request.enqueued_at_ms),
                            );
                            details.insert(
                                "persistence_started_at_ms".to_string(),
                                serde_json::json!(write_started_at_ms),
                            );
                            details.insert(
                                "queue_dwell_ms".to_string(),
                                serde_json::json!(queue_dwell_ms),
                            );
                            details.insert(
                                "acknowledgement_stage".to_string(),
                                serde_json::json!("persisted"),
                            );
                            details.insert("outcome".to_string(), serde_json::json!("persisted"));
                        }
                    }
                    let persisted = append_diagnostics_trace_row(
                        &request.paths,
                        request.event,
                        request.details,
                        request.level,
                    )
                    .is_ok();
                    let persisted_at_ms = now_epoch_ms_i64();
                    if !persisted {
                        record_diagnostics_persistence_failure();
                    }
                    if let Some(ack) = request.persistence_ack {
                        let _ = ack.try_send(DiagnosticsTracePersistReceipt {
                            persisted,
                            persisted_at_ms,
                            queue_dwell_ms,
                        });
                    }
                }
            })
            .unwrap_or_else(|error| panic!("diagnostics writer thread failed to start: {error}"));
        sender
    })
}

fn flush_diagnostics_trace_queue(paths: &AppPaths, timeout: Duration) -> Result<(), String> {
    let deadline = std::time::Instant::now() + timeout;
    let (ack_sender, ack_receiver) = sync_channel::<()>(1);
    let mut request = DiagnosticsTraceWriteRequest {
        paths: paths.clone(),
        event: "diagnostics_flush_barrier".to_string(),
        details: serde_json::Value::Null,
        level: "info".to_string(),
        received_at_ms: now_epoch_ms_i64(),
        enqueued_at_ms: now_epoch_ms_i64(),
        persistence_ack: None,
        barrier_ack: Some(ack_sender),
    };
    loop {
        match diagnostics_trace_queue().try_send(request) {
            Ok(()) => break,
            Err(TrySendError::Full(returned)) => {
                if std::time::Instant::now() >= deadline {
                    return Err("diagnostics trace flush barrier admission timed out".to_string());
                }
                request = returned;
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(TrySendError::Disconnected(_)) => {
                return Err("diagnostics trace writer is disconnected".to_string())
            }
        }
    }
    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
    ack_receiver
        .recv_timeout(remaining)
        .map_err(|_| "diagnostics trace flush barrier acknowledgement timed out".to_string())
}

fn append_diagnostics_trace_row_best_effort(
    paths: &AppPaths,
    event: &str,
    details: serde_json::Value,
    level: &str,
) -> DiagnosticsTraceEnqueueReceipt {
    append_diagnostics_trace_row_with_ack(paths, event, details, level, false)
}

fn append_diagnostics_trace_row_with_ack(
    paths: &AppPaths,
    event: &str,
    details: serde_json::Value,
    level: &str,
    wait_for_persistence: bool,
) -> DiagnosticsTraceEnqueueReceipt {
    let received_at_ms = details
        .get("received_at_ms")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or_else(now_epoch_ms_i64);
    let enqueued_at_ms = now_epoch_ms_i64();
    let duplicate = details
        .get("duplicate")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let late = details
        .get("late")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let sequence_gap = details
        .get("sequence_gap")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let (ack_sender, ack_receiver) = if wait_for_persistence {
        let (sender, receiver) = sync_channel::<DiagnosticsTracePersistReceipt>(1);
        (Some(sender), Some(receiver))
    } else {
        (None, None)
    };
    let request = DiagnosticsTraceWriteRequest {
        paths: paths.clone(),
        event: event.to_string(),
        details,
        level: level.to_string(),
        received_at_ms,
        enqueued_at_ms,
        persistence_ack: ack_sender,
        barrier_ack: None,
    };
    let accepted = match diagnostics_trace_queue().try_send(request) {
        Ok(()) => true,
        Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
            record_diagnostics_loss(Some(&DIAGNOSTICS_TRACE_QUEUE_REJECTIONS_TOTAL));
            false
        }
    };
    let persist_receipt = if accepted {
        ack_receiver.and_then(|receiver| receiver.recv_timeout(Duration::from_secs(2)).ok())
    } else {
        None
    };
    let acknowledged_at_ms = now_epoch_ms_i64();
    let persisted_at_ms = persist_receipt
        .as_ref()
        .map(|receipt| receipt.persisted_at_ms);
    let queue_dwell_ms = persist_receipt
        .as_ref()
        .map(|receipt| receipt.queue_dwell_ms);
    let persisted = persist_receipt
        .as_ref()
        .is_some_and(|receipt| receipt.persisted);
    let acknowledgement_stage = if persisted {
        "persisted"
    } else if accepted {
        "queued"
    } else {
        "rejected"
    };
    let outcome = if persisted {
        "persisted"
    } else if accepted {
        "queued"
    } else {
        "overflow"
    };
    DiagnosticsTraceEnqueueReceipt {
        accepted,
        dropped_events_total: DIAGNOSTICS_TRACE_DROPPED_TOTAL.load(Ordering::Relaxed),
        async_write_failures_total: DIAGNOSTICS_TRACE_ASYNC_WRITE_FAILURES_TOTAL
            .load(Ordering::Relaxed),
        pending_loss_events: DIAGNOSTICS_TRACE_DROPPED_PENDING.load(Ordering::Relaxed),
        received_at_ms,
        enqueued_at_ms,
        persisted_at_ms,
        acknowledged_at_ms,
        acknowledgement_stage: acknowledgement_stage.to_string(),
        queue_dwell_ms,
        outcome: outcome.to_string(),
        queue_overflow: !accepted,
        heartbeat_duplicates_total: HEARTBEAT_DUPLICATES_TOTAL.load(Ordering::Relaxed),
        heartbeat_late_total: HEARTBEAT_LATE_TOTAL.load(Ordering::Relaxed),
        duplicate,
        late,
        sequence_gap,
    }
}

// WP-0221: RAII timer for instrumented Tauri commands. Construct at the top of
// a command; on drop it records elapsed_ms. A `command_slow` row is also
// emitted when elapsed >= 500 ms so the trace identifies any single hang
// without flooding on fast calls.
struct InvokeTimer {
    paths: AppPaths,
    name: &'static str,
    invocation_id: u64,
    started: std::time::Instant,
    started_at_ms: i64,
    request_id: Option<String>,
    span_id: Option<String>,
}

#[derive(Clone)]
struct InvokePhaseRecorder {
    paths: AppPaths,
    name: &'static str,
    invocation_id: u64,
    request_id: Option<String>,
    span_id: Option<String>,
}

impl InvokePhaseRecorder {
    fn phase(&self, phase: &'static str, elapsed: Duration) {
        let _ = append_diagnostics_trace_row_best_effort(
            &self.paths,
            "command_phase",
            serde_json::json!({
                "cmd": self.name,
                "invocation_id": self.invocation_id,
                "span_id": self.span_id,
                "request_id": self.request_id,
                "phase": phase,
                "elapsed_ms": elapsed.as_millis() as u64,
            }),
            "info",
        );
    }
}

static INVOKE_SEQUENCE: AtomicU64 = AtomicU64::new(1);
const SKEW_SELF_TEST_DELAY_MS: u64 = 750;

#[derive(Clone)]
struct InvokeActivity {
    name: &'static str,
    invocation_id: u64,
    started_at_ms: i64,
    completed_at_ms: Option<i64>,
}

static ACTIVE_INVOKES: OnceLock<Mutex<std::collections::HashMap<u64, InvokeActivity>>> =
    OnceLock::new();
static LAST_INVOKE_ACTIVITY: OnceLock<Mutex<Option<InvokeActivity>>> = OnceLock::new();

fn record_invoke_started(activity: InvokeActivity) {
    ACTIVE_INVOKES
        .get_or_init(|| Mutex::new(std::collections::HashMap::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(activity.invocation_id, activity.clone());
    *LAST_INVOKE_ACTIVITY
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(activity);
}

fn record_invoke_completed(invocation_id: u64, completed_at_ms: i64) {
    let completed = ACTIVE_INVOKES
        .get_or_init(|| Mutex::new(std::collections::HashMap::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&invocation_id)
        .map(|mut activity| {
            activity.completed_at_ms = Some(completed_at_ms);
            activity
        });
    if let Some(activity) = completed {
        *LAST_INVOKE_ACTIVITY
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(activity);
    }
}

fn enrich_freeze_event_invoke_context(details: &mut serde_json::Value) {
    if !details.is_object() {
        *details = serde_json::json!({});
    }
    let now_ms = now_epoch_ms_i64();
    let active = ACTIVE_INVOKES
        .get_or_init(|| Mutex::new(std::collections::HashMap::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let in_flight_count = active.len();
    let latest_active = active
        .values()
        .max_by_key(|activity| activity.started_at_ms)
        .cloned();
    drop(active);
    let last_activity = latest_active.or_else(|| {
        LAST_INVOKE_ACTIVITY
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    });
    let object = details
        .as_object_mut()
        .expect("details normalized to object");
    object.insert(
        "in_flight_invoke_count".to_string(),
        serde_json::json!(in_flight_count),
    );
    object.insert(
        "last_invoke".to_string(),
        last_activity.map_or(serde_json::Value::Null, |activity| {
            serde_json::json!({
                "cmd": activity.name,
                "invocation_id": activity.invocation_id,
                "started_at_ms": activity.started_at_ms,
                "age_ms": now_ms.saturating_sub(activity.started_at_ms),
                "in_flight": activity.completed_at_ms.is_none(),
                "completed_at_ms": activity.completed_at_ms,
            })
        }),
    );
}

impl InvokeTimer {
    fn start(paths: AppPaths, name: &'static str) -> Self {
        Self::start_with_context(paths, name, None, None)
    }
    fn start_with_context(
        paths: AppPaths,
        name: &'static str,
        request_id: Option<String>,
        span_id: Option<String>,
    ) -> Self {
        let invocation_id = INVOKE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let started_at_ms = now_epoch_ms_i64();
        record_invoke_started(InvokeActivity {
            name,
            invocation_id,
            started_at_ms,
            completed_at_ms: None,
        });
        append_diagnostics_trace_row_best_effort(
            &paths,
            "command_started",
            serde_json::json!({
                "cmd": name,
                "invocation_id": invocation_id,
                "started_at_ms": started_at_ms,
                "request_id": request_id,
                "span_id": span_id,
            }),
            "info",
        );
        Self {
            paths,
            name,
            invocation_id,
            started: std::time::Instant::now(),
            started_at_ms,
            request_id,
            span_id,
        }
    }

    fn phase(&self, phase: &'static str, elapsed: Duration) {
        self.phase_recorder().phase(phase, elapsed);
    }

    fn phase_recorder(&self) -> InvokePhaseRecorder {
        InvokePhaseRecorder {
            paths: self.paths.clone(),
            name: self.name,
            invocation_id: self.invocation_id,
            request_id: self.request_id.clone(),
            span_id: self.span_id.clone(),
        }
    }
}

impl Drop for InvokeTimer {
    fn drop(&mut self) {
        let elapsed_ms = self.started.elapsed().as_millis() as u64;
        record_invoke_completed(self.invocation_id, now_epoch_ms_i64());
        append_diagnostics_trace_row_best_effort(
            &self.paths,
            "command_completed",
            serde_json::json!({
                "cmd": self.name,
                "invocation_id": self.invocation_id,
                "started_at_ms": self.started_at_ms,
                "elapsed_ms": elapsed_ms,
                "request_id": self.request_id,
                "span_id": self.span_id,
            }),
            "info",
        );
        if elapsed_ms >= 500 {
            append_diagnostics_trace_row_best_effort(
                &self.paths,
                "command_slow",
                serde_json::json!({
                    "cmd": self.name,
                    "invocation_id": self.invocation_id,
                    "started_at_ms": self.started_at_ms,
                    "elapsed_ms": elapsed_ms,
                    "request_id": self.request_id,
                    "span_id": self.span_id,
                }),
                "warn",
            );
        }
    }
}

// WP-0221: Process-scheduling skew heartbeat. Spawned on a dedicated OS thread
// at app boot. Sleeps for `target_interval_ms` and measures wall-clock vs
// expected. If the process is starved (hung syscall, SMB stall, AV scan,
// DLL loader lock, OS thrash), the actual interval exceeds expected by more
// than `skew_threshold_ms` and we emit one `event_loop_skew` trace row.
fn spawn_event_loop_skew_heartbeat(paths: AppPaths) {
    const TARGET_INTERVAL_MS: u64 = 250;
    const SKEW_THRESHOLD_MS: u64 = 500;
    std::thread::spawn(move || {
        let mut last = std::time::Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(TARGET_INTERVAL_MS));
            let self_test = DIAGNOSTICS_SKEW_SELF_TEST_REQUESTED.swap(false, Ordering::SeqCst);
            if self_test {
                std::thread::sleep(Duration::from_millis(SKEW_SELF_TEST_DELAY_MS));
            }
            let now = std::time::Instant::now();
            let elapsed_ms = now.duration_since(last).as_millis() as u64;
            last = now;
            let skew_ms = elapsed_ms.saturating_sub(TARGET_INTERVAL_MS);
            if skew_ms >= SKEW_THRESHOLD_MS {
                append_diagnostics_trace_row_best_effort(
                    &paths,
                    "event_loop_skew",
                    serde_json::json!({
                        "target_interval_ms": TARGET_INTERVAL_MS,
                        "actual_interval_ms": elapsed_ms,
                        "skew_ms": skew_ms,
                        "self_test": self_test,
                    }),
                    "warn",
                );
            }
        }
    });
}

fn read_recent_diagnostics_trace_entries(
    paths: &AppPaths,
    limit: usize,
) -> Result<Vec<DiagnosticsTraceEntry>, String> {
    let path = diagnostics_trace_file_path(paths)?;
    let _guard = DIAGNOSTICS_TRACE_WRITE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| "diagnostics trace write lock is poisoned".to_string())?;
    reconcile_diagnostics_trace_rotation(&path)?;

    use std::collections::VecDeque;
    use std::io::{Read as _, Seek as _, SeekFrom};
    let mut bytes = Vec::new();
    for zip_path in trace_generation_files(&path, "zip")? {
        let file = std::fs::File::open(&zip_path).map_err(|e| e.to_string())?;
        let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
        let mut entry = archive.by_index(0).map_err(|e| e.to_string())?;
        let entry_was_truncated = entry.size() > DIAGNOSTICS_TRACE_TAIL_READ_BYTES;
        let mut ring = VecDeque::with_capacity(DIAGNOSTICS_TRACE_TAIL_READ_BYTES as usize);
        let mut chunk = [0_u8; 64 * 1024];
        loop {
            let read = entry.read(&mut chunk).map_err(|e| e.to_string())?;
            if read == 0 {
                break;
            }
            for byte in &chunk[..read] {
                if ring.len() == DIAGNOSTICS_TRACE_TAIL_READ_BYTES as usize {
                    ring.pop_front();
                }
                ring.push_back(*byte);
            }
        }
        let mut candidate_bytes = Vec::from(ring);
        if entry_was_truncated {
            if let Some(pos) = candidate_bytes.iter().position(|byte| *byte == b'\n') {
                candidate_bytes.drain(..=pos);
            }
        }
        bytes.extend(candidate_bytes);
        if bytes.len() as u64 > DIAGNOSTICS_TRACE_TAIL_READ_BYTES {
            let excess = bytes.len() - DIAGNOSTICS_TRACE_TAIL_READ_BYTES as usize;
            bytes.drain(..excess);
            if let Some(pos) = bytes.iter().position(|byte| *byte == b'\n') {
                bytes.drain(..=pos);
            }
        }
    }
    for index in (0..=DIAGNOSTICS_TRACE_RETAINED_FILES).rev() {
        let jsonl = if index == 0 {
            path.clone()
        } else {
            path.with_file_name(format!("diagnostics_trace.{index}.jsonl"))
        };
        let zip_path = path.with_file_name(format!("diagnostics_trace.{index}.zip"));
        let mut candidate_bytes = Vec::new();
        if jsonl.exists() {
            let mut file = std::fs::File::open(&jsonl).map_err(|e| e.to_string())?;
            let length = file.metadata().map_err(|e| e.to_string())?.len();
            let start = length.saturating_sub(DIAGNOSTICS_TRACE_TAIL_READ_BYTES);
            file.seek(SeekFrom::Start(start))
                .map_err(|e| e.to_string())?;
            file.take(DIAGNOSTICS_TRACE_TAIL_READ_BYTES)
                .read_to_end(&mut candidate_bytes)
                .map_err(|e| e.to_string())?;
            if start > 0 {
                if let Some(pos) = candidate_bytes.iter().position(|byte| *byte == b'\n') {
                    candidate_bytes.drain(..=pos);
                }
            }
        } else if index > 0 && zip_path.exists() {
            let file = std::fs::File::open(&zip_path).map_err(|e| e.to_string())?;
            let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
            let mut entry = archive.by_index(0).map_err(|e| e.to_string())?;
            let entry_was_truncated = entry.size() > DIAGNOSTICS_TRACE_TAIL_READ_BYTES;
            let mut ring = VecDeque::with_capacity(DIAGNOSTICS_TRACE_TAIL_READ_BYTES as usize);
            let mut chunk = [0_u8; 64 * 1024];
            loop {
                let read = entry.read(&mut chunk).map_err(|e| e.to_string())?;
                if read == 0 {
                    break;
                }
                for byte in &chunk[..read] {
                    if ring.len() == DIAGNOSTICS_TRACE_TAIL_READ_BYTES as usize {
                        ring.pop_front();
                    }
                    ring.push_back(*byte);
                }
            }
            candidate_bytes.extend(ring);
            if entry_was_truncated {
                if let Some(pos) = candidate_bytes.iter().position(|byte| *byte == b'\n') {
                    candidate_bytes.drain(..=pos);
                }
            }
        }
        bytes.extend(candidate_bytes);
        if bytes.len() as u64 > DIAGNOSTICS_TRACE_TAIL_READ_BYTES {
            let excess = bytes.len() - DIAGNOSTICS_TRACE_TAIL_READ_BYTES as usize;
            bytes.drain(..excess);
            if let Some(pos) = bytes.iter().position(|byte| *byte == b'\n') {
                bytes.drain(..=pos);
            }
        }
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut entries: Vec<DiagnosticsTraceEntry> = text
        .lines()
        .filter(|line| line.len() <= DIAGNOSTICS_TRACE_MAX_ROW_BYTES)
        .filter_map(|line| serde_json::from_str::<DiagnosticsTraceEntry>(line).ok())
        .collect();

    if entries.len() > limit {
        let drain_until = entries.len().saturating_sub(limit);
        entries.drain(0..drain_until);
    }

    Ok(entries)
}

fn set_startup_phase(
    startup: &Arc<Mutex<StartupTracker>>,
    paths: &AppPaths,
    phase_id: &str,
    state: &str,
    error: Option<String>,
) {
    let snapshot = if let Ok(mut tracker) = startup.lock() {
        tracker.set_phase_state(phase_id, state, error.clone());
        Some(startup_status_from_tracker(&tracker))
    } else {
        None
    };
    append_diagnostics_trace_row_best_effort(
        paths,
        "startup_phase",
        serde_json::json!({
            "phase_id": phase_id,
            "label": startup_phase_label(phase_id),
            "state": state,
            "error": error,
        }),
        if state == "error" { "error" } else { "info" },
    );
    if let (Some(app), Some(snapshot)) = (AGENT_APP_HANDLE.get(), snapshot) {
        let _ = app.emit(STARTUP_STATUS_EVENT, snapshot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;
    use voxvulgi_engine::{config, paths::AppPaths};

    #[test]
    fn quiet_shell_open_rejects_missing_literal_special_character_path() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["日本語 & clip.mkv", "clip&ver&rest.mkv", "%VV_LITERAL_NAME%.mkv"] {
            let path = dir.path().join(name);
            let result = tauri_plugin_opener::open_path(&path, None::<&str>);
            assert!(result.is_err(), "missing literal path must fail before launching: {name}");
        }
    }

    #[test]
    fn visual_debugger_dump_adds_authoritative_runtime_state() {
        let enriched = enrich_visual_debugger_dump(
            r#"{"timestamp_ms":1,"viewport":{"width":800,"height":600}}"#,
            "0.1.138-test",
            "jobs",
            Some("item-42"),
            true,
        )
        .expect("enrich dump");
        let dump: serde_json::Value = serde_json::from_str(&enriched).expect("parse dump");
        assert_eq!(dump["app_version"], "0.1.138-test");
        assert_eq!(dump["current_page"], "jobs");
        assert_eq!(dump["editor_item_id"], "item-42");
        assert_eq!(dump["safe_mode"], true);
        assert_eq!(dump["viewport"]["width"], 800);
    }

    #[test]
    fn windows_reveal_accepts_exit_one_only_for_file_selection() {
        assert!(windows_reveal_status_is_success(false, true, Some(0)));
        assert!(windows_reveal_status_is_success(true, false, Some(1)));
        assert!(!windows_reveal_status_is_success(false, false, Some(1)));
        assert!(!windows_reveal_status_is_success(true, false, Some(2)));
        assert!(!windows_reveal_status_is_success(true, false, None));
    }

    #[test]
    fn media_asset_scope_accepts_only_the_item_source_and_derived_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().join("app"));
        let item_id = "item-1";
        let source = dir.path().join("source.mp4");
        let derived = paths.derived_item_dir(item_id).join("dub_preview");
        let mix = derived.join("mix.wav");
        let outside = dir.path().join("outside.wav");
        std::fs::create_dir_all(&derived).expect("derived dir");
        std::fs::write(&source, b"source").expect("source file");
        std::fs::write(&mix, b"mix").expect("mix file");
        std::fs::write(&outside, b"outside").expect("outside file");

        assert_eq!(
            validate_media_asset_candidate(
                &paths,
                item_id,
                &source.to_string_lossy(),
                &source.to_string_lossy(),
            )
            .expect("source allowed"),
            std::fs::canonicalize(&source).expect("canonical source")
        );
        assert_eq!(
            validate_media_asset_candidate(
                &paths,
                item_id,
                &source.to_string_lossy(),
                &mix.to_string_lossy(),
            )
            .expect("derived allowed"),
            std::fs::canonicalize(&mix).expect("canonical mix")
        );
        assert!(validate_media_asset_candidate(
            &paths,
            item_id,
            &source.to_string_lossy(),
            &outside.to_string_lossy(),
        )
        .expect_err("outside denied")
        .contains("outside"));
        assert!(validate_media_asset_candidate(
            &paths,
            "../escape",
            &source.to_string_lossy(),
            &mix.to_string_lossy(),
        )
        .expect_err("invalid id denied")
        .contains("invalid localization item id"));
    }

    #[test]
    fn youtube_protection_mutation_generation_serializes_overlap_and_rejects_stale_intent() {
        let operation = format!(
            "test-mutation-{}-{}",
            std::process::id(),
            DIAGNOSTICS_ID_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        );
        let final_value = Arc::new(AtomicU64::new(0));
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();

        let old_operation = operation.clone();
        let old_value = Arc::clone(&final_value);
        let old = std::thread::spawn(move || {
            run_youtube_protection_mutation(&old_operation, 1, || {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                old_value.store(1, Ordering::SeqCst);
                Ok(())
            })
        });
        entered_rx.recv().unwrap();

        let new_operation = operation.clone();
        let new_value = Arc::clone(&final_value);
        let newer = std::thread::spawn(move || {
            run_youtube_protection_mutation(&new_operation, 2, || {
                new_value.store(2, Ordering::SeqCst);
                Ok(())
            })
        });
        for _ in 0..500 {
            let registered = YOUTUBE_PROTECTION_MUTATION_GENERATIONS
                .get()
                .and_then(|generations| generations.lock().ok()?.get(&operation).copied())
                == Some(2);
            if registered {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(
            YOUTUBE_PROTECTION_MUTATION_GENERATIONS
                .get()
                .unwrap()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&operation)
                .copied(),
            Some(2),
            "newer intent must register before the older writer is released"
        );
        assert!(run_youtube_protection_mutation(&operation, 1, || Ok(())).is_err());
        release_tx.send(()).unwrap();
        old.join().unwrap().unwrap();
        newer.join().unwrap().unwrap();
        assert_eq!(final_value.load(Ordering::SeqCst), 2);

        // A bounded history reset may continue multiple batches under the same
        // authoritative generation, while a different operation remains independent.
        run_youtube_protection_mutation(&operation, 2, || Ok(())).unwrap();
        let independent = format!("{operation}-other");
        run_youtube_protection_mutation(&independent, 1, || Ok(())).unwrap();
        assert!(run_youtube_protection_mutation(&independent, 0, || Ok(())).is_err());
    }

    #[test]
    fn catalog_mutations_preserve_options_owned_downloader_fields_on_new_default() {
        let mut current = config::DownloadPresetsConfig::default();
        let current_default = current.presets.first_mut().expect("current default");
        current_default.yt_dlp_concurrent_fragments = 7;
        current_default.yt_dlp_limit_rate = Some("7M".to_string());
        current_default.yt_dlp_throttled_rate = Some("77K".to_string());
        current_default.yt_dlp_file_access_retries = 17;
        current_default.yt_dlp_retries = 27;
        current_default.yt_dlp_fragment_retries = 37;
        current_default.yt_dlp_sleep_interval = 47;
        current_default.yt_dlp_sleep_requests = 57;

        let mut next = config::DownloadPresetsConfig::default();
        let mut candidate = next.presets[0].clone();
        candidate.id = "new-default".to_string();
        candidate.yt_dlp_concurrent_fragments = 1;
        candidate.yt_dlp_limit_rate = Some("1M".to_string());
        candidate.yt_dlp_throttled_rate = Some("1K".to_string());
        candidate.yt_dlp_file_access_retries = 1;
        candidate.yt_dlp_retries = 1;
        candidate.yt_dlp_fragment_retries = 1;
        candidate.yt_dlp_sleep_interval = 1;
        candidate.yt_dlp_sleep_requests = 1;
        next.default_preset_id = Some(candidate.id.clone());
        next.presets.push(candidate);

        let protected = preserve_options_owned_downloader_fields(&current, next);
        let selected = protected
            .presets
            .iter()
            .find(|preset| Some(&preset.id) == protected.default_preset_id.as_ref())
            .expect("protected default");
        assert_eq!(selected.yt_dlp_concurrent_fragments, 7);
        assert_eq!(selected.yt_dlp_limit_rate.as_deref(), Some("7M"));
        assert_eq!(selected.yt_dlp_throttled_rate.as_deref(), Some("77K"));
        assert_eq!(selected.yt_dlp_file_access_retries, 17);
        assert_eq!(selected.yt_dlp_retries, 27);
        assert_eq!(selected.yt_dlp_fragment_retries, 37);
        assert_eq!(selected.yt_dlp_sleep_interval, 47);
        assert_eq!(selected.yt_dlp_sleep_requests, 57);
    }

    fn options_safety_fixture() -> config::DownloadPresetsConfig {
        let mut current = config::DownloadPresetsConfig::default();
        let preset = current.presets.first_mut().expect("default preset");
        preset.yt_dlp_concurrent_fragments = 7;
        preset.yt_dlp_limit_rate = Some("7M".to_string());
        preset.yt_dlp_throttled_rate = Some("77K".to_string());
        preset.yt_dlp_file_access_retries = 17;
        preset.yt_dlp_retries = 27;
        preset.yt_dlp_fragment_retries = 37;
        preset.yt_dlp_sleep_interval = 47;
        preset.yt_dlp_sleep_requests = 57;
        current
    }

    fn assert_options_safety_fields(preset: &config::DownloadPreset) {
        assert_eq!(preset.yt_dlp_concurrent_fragments, 7);
        assert_eq!(preset.yt_dlp_limit_rate.as_deref(), Some("7M"));
        assert_eq!(preset.yt_dlp_throttled_rate.as_deref(), Some("77K"));
        assert_eq!(preset.yt_dlp_file_access_retries, 17);
        assert_eq!(preset.yt_dlp_retries, 27);
        assert_eq!(preset.yt_dlp_fragment_retries, 37);
        assert_eq!(preset.yt_dlp_sleep_interval, 47);
        assert_eq!(preset.yt_dlp_sleep_requests, 57);
    }

    #[test]
    fn downloader_safety_survives_invalid_default_id() {
        let current = options_safety_fixture();
        let mut next = config::DownloadPresetsConfig::default();
        next.default_preset_id = Some("missing-default".to_string());
        let protected = preserve_options_owned_downloader_fields(&current, next);
        let selected = protected
            .default_preset_id
            .as_ref()
            .and_then(|id| protected.presets.iter().find(|preset| &preset.id == id))
            .expect("valid repaired default");
        assert_options_safety_fields(selected);
    }

    #[test]
    fn downloader_safety_survives_empty_catalog_and_final_preset_deletion() {
        let current = options_safety_fixture();
        let protected = preserve_options_owned_downloader_fields(
            &current,
            config::DownloadPresetsConfig {
                default_preset_id: None,
                presets: Vec::new(),
            },
        );
        assert_eq!(
            protected.presets.len(),
            1,
            "deleting the final preset must recreate a usable catalog"
        );
        assert_options_safety_fields(&protected.presets[0]);
    }

    #[test]
    fn downloader_safety_survives_json_import_shape() {
        let current = options_safety_fixture();
        let imported: config::DownloadPresetsConfig = serde_json::from_value(serde_json::json!({
            "default_preset_id": "imported",
            "presets": [{
                "id": "imported",
                "title": "Imported",
                "path_template": "{channel}",
                "filename_template": "{title}_{id}",
                "format_preference": null,
                "quality_preference": "best",
                "subtitle_mode": "auto"
            }]
        }))
        .expect("legacy import payload");
        let protected = preserve_options_owned_downloader_fields(&current, imported);
        assert_options_safety_fields(&protected.presets[0]);
    }

    #[test]
    fn diagnostics_trace_rotation_is_size_and_count_bounded() {
        let dir = tempfile::tempdir().expect("tempdir");
        let trace = dir.path().join("diagnostics_trace.jsonl");
        std::fs::write(&trace, b"current").expect("write trace");
        std::fs::write(trace.with_file_name("diagnostics_trace.1.jsonl"), b"old1").unwrap();
        std::fs::write(trace.with_file_name("diagnostics_trace.2.jsonl"), b"old2").unwrap();

        rotate_diagnostics_trace_if_needed(&trace, 4, 1).expect("rotate");

        assert!(!trace.exists());
        let mut contents = trace_generation_files(&trace, "zip")
            .unwrap()
            .into_iter()
            .map(|path| {
                let file = std::fs::File::open(path).unwrap();
                let mut zip = zip::ZipArchive::new(file).unwrap();
                let mut bytes = Vec::new();
                std::io::Read::read_to_end(&mut zip.by_index(0).unwrap(), &mut bytes).unwrap();
                bytes
            })
            .collect::<Vec<_>>();
        contents.sort();
        assert_eq!(
            contents,
            vec![b"current".to_vec(), b"old1".to_vec(), b"old2".to_vec()]
        );
        assert!(dir.path().join("diagnostics_trace.aggregate.json").exists());
    }

    #[test]
    fn armed_panel_capture_writes_correlated_incident_artifacts() {
        let _capture_test_guard = DIAGNOSTICS_CAPTURE_TEST_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.ensure_dirs().expect("ensure dirs");
        let armed = DiagnosticsCaptureStatus {
            mode: "normal".to_string(),
            armed_trigger: Some("panel_switch".to_string()),
            incident_id: Some("incident-test".to_string()),
            armed_at_ms: Some(now_epoch_ms_i64()),
            started_at_ms: None,
            expires_at_ms: Some(now_epoch_ms_i64() + DIAGNOSTICS_INCIDENT_DURATION_MS),
            max_trace_bytes: DIAGNOSTICS_TRACE_INCIDENT_MAX_BYTES,
            trace_bytes: 0,
            dropped_events: 0,
            artifact_dir: None,
            root_span_id: None,
            active_panel_span_id: None,
        };
        persist_diagnostics_capture_state(&paths, &armed).expect("persist armed state");
        *diagnostics_capture_state()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = armed;

        append_diagnostics_trace_row(
            &paths,
            "panel_switch".to_string(),
            serde_json::json!({ "transition_id": 7, "page": "jobs" }),
            "info".to_string(),
        )
        .expect("append panel trace");

        let rows = read_recent_diagnostics_trace_entries(&paths, 10).expect("read trace");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].incident_id.as_deref(), Some("incident-test"));
        assert_eq!(rows[0].span_id.as_deref(), Some("panel-7"));
        let status = load_diagnostics_capture_state(&paths);
        assert_eq!(status.mode, "incident");
        assert!(status.armed_trigger.is_none());
        let artifact_dir = std::path::PathBuf::from(status.artifact_dir.expect("artifact dir"));
        assert!(artifact_dir.join("trace.jsonl").is_file());
        assert!(artifact_dir.join("manifest.json").is_file());
        *diagnostics_capture_state()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = DiagnosticsCaptureStatus::default();
    }

    #[test]
    fn panel_activation_precedes_first_destination_command_and_preserves_parent_span() {
        let _capture_test_guard = DIAGNOSTICS_CAPTURE_TEST_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.ensure_dirs().expect("ensure dirs");
        let legacy_state: DiagnosticsCaptureStatus = serde_json::from_value(serde_json::json!({
            "mode": "normal",
            "armed_trigger": null,
            "incident_id": null,
            "armed_at_ms": null,
            "started_at_ms": null,
            "expires_at_ms": null,
            "max_trace_bytes": DIAGNOSTICS_TRACE_NORMAL_MAX_BYTES,
            "trace_bytes": 0,
            "dropped_events": 0,
            "artifact_dir": null,
            "root_span_id": null
        }))
        .expect("pre-active-panel capture state stays readable");
        assert!(legacy_state.active_panel_span_id.is_none());
        let armed = DiagnosticsCaptureStatus {
            mode: "normal".to_string(),
            armed_trigger: Some("panel_switch".to_string()),
            incident_id: Some("incident-race".to_string()),
            armed_at_ms: Some(now_epoch_ms_i64()),
            expires_at_ms: Some(now_epoch_ms_i64() + DIAGNOSTICS_INCIDENT_DURATION_MS),
            ..DiagnosticsCaptureStatus::default()
        };
        persist_diagnostics_capture_state(&paths, &armed).expect("persist armed state");
        *diagnostics_capture_state()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = armed;

        let activation = activate_panel_capture_before_navigation(
            &paths,
            "jobs",
            41,
            "panel-41",
            Some("operator-click-7"),
        )
        .expect("activate panel capture");
        assert_eq!(activation.incident_id.as_deref(), Some("incident-race"));
        assert_eq!(activation.panel_span_id, "panel-41");
        assert_eq!(
            activation.parent_span_id.as_deref(),
            Some("operator-click-7")
        );
        assert_eq!(activation.capture_mode, "incident");
        assert!(activation.activated_armed_capture);
        assert_eq!(load_diagnostics_capture_state(&paths).mode, "incident");

        // Counterexample order: a newly mounted page command arrives before the asynchronous
        // frontend panel row drains. Activation must already make it a child of the panel span.
        append_diagnostics_trace_row(
            &paths,
            "command_phase".to_string(),
            serde_json::json!({
                "cmd": "jobs_overview",
                "phase": "db_open",
                "request_id": "jobs-request-1",
                "span_id": "jobs-span-1",
            }),
            "info".to_string(),
        )
        .expect("first destination command trace");
        let rows = read_recent_diagnostics_trace_entries(&paths, 5).expect("read trace");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].incident_id.as_deref(), Some("incident-race"));
        assert_eq!(rows[0].span_id.as_deref(), Some("jobs-span-1"));
        assert_eq!(rows[0].details["parent_span_id"], "panel-41");

        let second_activation =
            activate_panel_capture_before_navigation(&paths, "media_library", 42, "panel-42", None)
                .expect("activate second panel inside incident");
        assert!(!second_activation.activated_armed_capture);
        let active = load_diagnostics_capture_state(&paths);
        assert_eq!(active.root_span_id.as_deref(), Some("panel-41"));
        assert_eq!(active.active_panel_span_id.as_deref(), Some("panel-42"));
        append_diagnostics_trace_row(
            &paths,
            "command_phase".to_string(),
            serde_json::json!({
                "cmd": "library_query",
                "phase": "db_open_prepare_step_map",
                "request_id": "library-request-1",
                "span_id": "library-span-1",
            }),
            "info".to_string(),
        )
        .expect("second panel command trace");
        let rows = read_recent_diagnostics_trace_entries(&paths, 5).expect("read trace");
        assert_eq!(
            rows.last().expect("last row").details["parent_span_id"],
            "panel-42"
        );
        let final_status = load_diagnostics_capture_state(&paths);
        let incident_dir = std::path::PathBuf::from(
            final_status
                .artifact_dir
                .as_deref()
                .expect("incident artifact directory"),
        );
        finalize_diagnostics_incident_manifest(&final_status, "completed_test")
            .expect("finalize incident manifest");
        let manifest: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(incident_dir.join("manifest.json"))
                .expect("read finalized manifest"),
        )
        .expect("parse finalized manifest");
        assert_eq!(
            manifest["incident_trace_bytes"].as_u64(),
            Some(
                std::fs::metadata(incident_dir.join("trace.jsonl"))
                    .expect("incident trace metadata")
                    .len()
            )
        );
        *diagnostics_capture_state()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = DiagnosticsCaptureStatus::default();
    }

    #[test]
    fn superseded_panel_activation_rearms_before_the_next_transition_claims_root() {
        let _capture_test_guard = DIAGNOSTICS_CAPTURE_TEST_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.ensure_dirs().expect("ensure dirs");
        let armed = DiagnosticsCaptureStatus {
            mode: "normal".to_string(),
            armed_trigger: Some("panel_switch".to_string()),
            incident_id: Some("incident-supersession".to_string()),
            armed_at_ms: Some(now_epoch_ms_i64()),
            expires_at_ms: Some(now_epoch_ms_i64() + DIAGNOSTICS_INCIDENT_DURATION_MS),
            max_trace_bytes: DIAGNOSTICS_TRACE_INCIDENT_MAX_BYTES,
            ..DiagnosticsCaptureStatus::default()
        };
        persist_diagnostics_capture_state(&paths, &armed).expect("persist armed state");
        *diagnostics_capture_state()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = armed;

        let first = activate_panel_capture_before_navigation(
            &paths,
            "jobs",
            51,
            "panel-51",
            Some("operator-click-a"),
        )
        .expect("activate superseded panel");
        assert!(first.activated_armed_capture);
        assert!(cancel_superseded_panel_capture(
            &paths,
            first.incident_id.as_deref().expect("incident"),
            &first.panel_span_id,
        )
        .expect("cancel superseded activation"));
        let rearmed = load_diagnostics_capture_state(&paths);
        assert_eq!(rearmed.mode, "normal");
        assert_eq!(rearmed.armed_trigger.as_deref(), Some("panel_switch"));
        assert!(rearmed.root_span_id.is_none());

        let second = activate_panel_capture_before_navigation(
            &paths,
            "media_library",
            52,
            "panel-52",
            Some("operator-click-b"),
        )
        .expect("activate winning panel");
        assert_eq!(second.incident_id.as_deref(), Some("incident-supersession"));
        assert!(second.activated_armed_capture);
        let active = load_diagnostics_capture_state(&paths);
        assert_eq!(active.mode, "incident");
        assert_eq!(active.root_span_id.as_deref(), Some("panel-52"));
        assert!(
            !cancel_superseded_panel_capture(&paths, "incident-supersession", "panel-51",)
                .expect("stale cancel must be refused")
        );
        assert_eq!(
            load_diagnostics_capture_state(&paths)
                .root_span_id
                .as_deref(),
            Some("panel-52")
        );
        *diagnostics_capture_state()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = DiagnosticsCaptureStatus::default();
    }

    #[test]
    fn active_or_armed_capture_pins_trace_folder_mutation() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.ensure_dirs().expect("ensure dirs");
        for (mode, trigger) in [
            ("normal", Some("job_start".to_string())),
            ("incident", None),
        ] {
            let status = DiagnosticsCaptureStatus {
                mode: mode.to_string(),
                armed_trigger: trigger,
                incident_id: Some("pin-test".to_string()),
                expires_at_ms: Some(now_epoch_ms_i64() + 60_000),
                ..DiagnosticsCaptureStatus::default()
            };
            persist_diagnostics_capture_state(&paths, &status).expect("persist capture state");
            assert!(ensure_diagnostics_trace_mutation_allowed(&paths).is_err());
        }
        let normal = DiagnosticsCaptureStatus::default();
        persist_diagnostics_capture_state(&paths, &normal).expect("persist normal state");
        assert!(ensure_diagnostics_trace_mutation_allowed(&paths).is_ok());
    }

    #[test]
    fn oversized_rows_are_replaced_and_tail_reads_stay_bounded() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.ensure_dirs().expect("ensure dirs");
        persist_diagnostics_capture_state(&paths, &DiagnosticsCaptureStatus::default())
            .expect("normal capture state");
        *diagnostics_capture_state()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = DiagnosticsCaptureStatus::default();
        append_diagnostics_trace_row(
            &paths,
            "oversized".to_string(),
            serde_json::json!({ "payload": "x".repeat(DIAGNOSTICS_TRACE_MAX_ROW_BYTES * 2) }),
            "info".to_string(),
        )
        .expect("append bounded replacement");
        let trace = diagnostics_trace_file_path(&paths).expect("trace path");
        assert!(std::fs::metadata(trace).expect("trace metadata").len() < 8 * 1024);
        let rows = read_recent_diagnostics_trace_entries(&paths, 5).expect("tail rows");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].event, "diagnostics_event_truncated");
    }

    #[test]
    fn database_locked_row_survives_cap_with_details_intact() {
        // WP-0320 MT-2: evidence showed three ~264 KB `database_locked` rows
        // dropped entirely by the generic oversized-row replacement. Build a
        // synthetic row whose process snapshot alone exceeds 300 KB and
        // assert the staged shrink keeps it under the cap without touching
        // `details`.
        let mut children = Vec::new();
        for i in 0..600u32 {
            children.push(DiagnosticsChildProcessSnapshot {
                pid: 1000 + i,
                name: format!("child_{i}.exe"),
                cmd: "x".repeat(600),
            });
        }
        let row = DiagnosticsTraceEntry {
            ts_ms: 0,
            event: "database_locked".to_string(),
            level: "warn".to_string(),
            details: serde_json::json!({
                "cmd": "jobs_overview",
                "message": "database is locked",
                "contention": { "classification": "internal_candidates" },
            }),
            process: Some(DiagnosticsProcessSnapshot {
                pid: Some(4242),
                cpu_percent: Some(1.5),
                rss_bytes: Some(123_456),
                virtual_bytes: Some(654_321),
                system_used_bytes: Some(1),
                system_total_bytes: Some(2),
                thread_count: Some(12),
                children: Some(children),
            }),
            incident_id: None,
            span_id: None,
        };
        let original_len = serde_json::to_string(&row)
            .expect("serialize original")
            .len();
        assert!(
            original_len > 300 * 1024,
            "fixture must exceed 300 KB, got {original_len}"
        );

        let (fitted, needs_generic_truncation) =
            fit_lock_row_to_cap(row, DIAGNOSTICS_TRACE_MAX_ROW_BYTES);
        assert!(
            !needs_generic_truncation,
            "capping the process snapshot must be enough to fit under the cap"
        );
        let line = serde_json::to_string(&fitted).expect("serialize fitted");
        assert!(line.len().saturating_add(1) <= DIAGNOSTICS_TRACE_MAX_ROW_BYTES);
        assert_eq!(fitted.event, "database_locked");
        assert_eq!(fitted.details["cmd"], "jobs_overview");
        assert_eq!(fitted.details["message"], "database is locked");
    }

    #[test]
    fn database_locked_details_only_history_preserves_incident_under_cap() {
        for all_historical_failed in [false, true] {
            let candidates = serde_json::json!([{"operation_id":14,"mode":"write",
                "admitted_at_ms":100,"phase_ms":{"connection_close":0,"connection_use":0,"open":15}}]);
            let history: Vec<_> = (0..512).map(|id| serde_json::json!({
                "operation_id":id,"operation":"subscriptions.rs:".to_string()+&"x".repeat(600),
                "outcome":if all_historical_failed || id == 7 {"read_admission_timeout"} else {"completed_read_context"},
                "enqueued_at_ms":100,"finished_at_ms":200,"phase_ms":{"connection_use":4000}
            })).collect();
            let row = DiagnosticsTraceEntry {
                ts_ms:200,event:"database_locked".into(),level:"warn".into(),
                details:serde_json::json!({"cmd":"jobs_track_activity","error":"database is locked",
                    "failed_operation_id":7,"contention":{"classification":"internal_candidates",
                    "active_internal_candidates":candidates.clone(),"recent_receipts":history}}),
                process:None,incident_id:None,span_id:None,
            };
            assert!(serde_json::to_string(&row).unwrap().len()>DIAGNOSTICS_TRACE_MAX_ROW_BYTES);
            let (fitted, over) = fit_lock_row_to_cap(row,DIAGNOSTICS_TRACE_MAX_ROW_BYTES);
            assert!(!over,"even512 historical failures must not overflow the bounded tail");
            assert!(serde_json::to_string(&fitted).unwrap().len()+1<=DIAGNOSTICS_TRACE_MAX_ROW_BYTES);
            assert_eq!(fitted.event,"database_locked");
            assert_eq!(fitted.details["cmd"],"jobs_track_activity");
            assert_eq!(fitted.details["error"],"database is locked");
            assert_eq!(fitted.details["contention"]["classification"],"internal_candidates");
            assert_eq!(fitted.details["contention"]["active_internal_candidates"],candidates);
            let retained=fitted.details["contention"]["recent_receipts"].as_array().unwrap();
            assert_eq!(retained.len(),34);
            assert!(retained.iter().any(|r|r["operation_id"]==7));
            assert!(retained.iter().any(|r|r["operation_id"]==14));
            assert_eq!(retained.last().unwrap()["operation_id"],511);
            assert_eq!(fitted.details["contention"]["history_compaction"]["original_count"],512);
            assert_eq!(fitted.details["contention"]["history_compaction"]["retained_count"],34);
            assert_eq!(fitted.details["contention"]["history_compaction"]["omitted_count"],478);
        }
    }

    #[test]
    fn database_locked_oversized_unicode_error_retains_prefix_and_attribution() {
        let error="database is locked: ".to_owned()+&"💥".repeat(100_000);
        let row=DiagnosticsTraceEntry {
            ts_ms:0,event:"database_locked".into(),level:"warn".into(),
            details:serde_json::json!({"cmd":"jobs_track_activity","error":error,
                "contention":{"classification":"external_or_unknown","active_internal_candidates":[],"recent_receipts":[]}}),
            process:None,incident_id:None,span_id:None,
        };
        let (fitted,over)=fit_lock_row_to_cap(row,DIAGNOSTICS_TRACE_MAX_ROW_BYTES);
        assert!(!over);
        assert_eq!(fitted.event,"database_locked");
        assert_eq!(fitted.details["cmd"],"jobs_track_activity");
        assert!(fitted.details["error"].as_str().unwrap().starts_with("database is locked: "));
        assert_eq!(fitted.details["error"].as_str().unwrap().chars().count(),8192);
        assert_eq!(fitted.details["error_truncation"]["truncated"],true);
        assert_eq!(fitted.details["error_truncation"]["original_bytes"],400020);
        assert_eq!(fitted.details["contention"]["classification"],"external_or_unknown");
    }

    #[test]
    fn diagnostics_numeric_file_bytes_read_survives_without_path_exception() {
        let redacted=redact_diagnostics_value(serde_json::json!({
            "receipts":[{"file_bytes_read":8589934592u64},{"file_bytes_read":null},
                {"file_bytes_read":"C:\\private\\database.sqlite"},
                {"file_bytes_read":true},{"file_bytes_read":{"token":"private-secret"}}],
            "file_path":"C:\\private\\database.sqlite",
            "other_file_metric":42,"FILE_BYTES_READ":42
        }));
        assert_eq!(redacted["receipts"][0]["file_bytes_read"],8589934592u64);
        assert!(redacted["receipts"][1]["file_bytes_read"].is_null());
        for index in 2..5 { assert_eq!(redacted["receipts"][index]["file_bytes_read"],"<redacted>"); }
        assert_eq!(redacted["file_path"],"<redacted>");
        assert_eq!(redacted["other_file_metric"],"<redacted>");
        assert_eq!(redacted["FILE_BYTES_READ"],"<redacted>");
        assert!(!redacted.to_string().contains("private"));
    }

    #[test]
    fn diagnostics_sink_recursively_redacts_secrets_paths_and_urls() {
        let value = redact_diagnostics_value(serde_json::json!({
            "nested": { "authorization": "Bearer abc", "error": "--password hunter2 --cookies C:\\private\\cookies.txt --proxy http://user:pass@proxy.invalid --api-key=abcdef --secret hidden --key keyvalue https://alice:pw@example.invalid/a" },
            "media_path": "Z:\\private\\video.mkv", "source_url": "https://user:pass@example.invalid/x"
        }));
        let text = value.to_string();
        assert!(!text.contains("hunter2"));
        assert!(!text.contains("Bearer abc"));
        assert!(!text.contains("Z:\\\\private"));
        assert!(!text.contains("user:pass"));
        for secret in ["cookies.txt", "abcdef", "hidden", "keyvalue", "alice:pw"] {
            assert!(!text.contains(secret), "leaked {secret}");
        }
        assert!(text.contains("<redacted>"));
    }

    #[test]
    fn diagnostics_sink_persists_redacted_bare_and_quoted_key_value_text() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.ensure_dirs().expect("ensure dirs");
        let normal = DiagnosticsCaptureStatus::default();
        persist_diagnostics_capture_state(&paths, &normal).expect("persist normal state");
        *diagnostics_capture_state()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = normal;

        append_diagnostics_trace_row(
            &paths,
            "redaction_sink_probe".to_string(),
            serde_json::json!({
                "message": "password=alpha token = \"bravo two\" apikey='charlie three' api_key delta secret = \"echo five\" key=\"foxtrot six\" \"password\" = \"golf seven\" --token 'hotel eight'",
                "nested": { "api_key": "india-nine" }
            }),
            "warn".to_string(),
        )
        .expect("persist redacted sink row");

        let trace_path = diagnostics_trace_file_path(&paths).expect("trace path");
        let persisted = std::fs::read_to_string(trace_path).expect("read persisted trace");
        for secret in [
            "alpha",
            "bravo two",
            "charlie three",
            "delta",
            "echo five",
            "foxtrot six",
            "golf seven",
            "hotel eight",
            "india-nine",
        ] {
            assert!(!persisted.contains(secret), "sink leaked {secret}");
        }
        assert!(persisted.contains("<redacted>"));
    }

    #[test]
    fn diagnostics_sink_persists_redacted_spaced_and_combined_colon_forms() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.ensure_dirs().expect("ensure dirs");
        let normal = DiagnosticsCaptureStatus::default();
        persist_diagnostics_capture_state(&paths, &normal).expect("persist normal state");
        *diagnostics_capture_state()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = normal;

        append_diagnostics_trace_row(
            &paths,
            "colon_redaction_sink_probe".to_string(),
            serde_json::json!({
                "message": "password : \"colon alpha\" token:colon-bravo api_key : 'colon charlie' apikey:colon-delta secret : colon-echo action:read"
            }),
            "warn".to_string(),
        )
        .expect("persist colon-redacted sink row");

        let trace_path = diagnostics_trace_file_path(&paths).expect("trace path");
        let persisted = std::fs::read_to_string(trace_path).expect("read persisted trace");
        for secret in [
            "colon alpha",
            "colon-bravo",
            "colon charlie",
            "colon-delta",
            "colon-echo",
        ] {
            assert!(!persisted.contains(secret), "sink leaked {secret}");
        }
        assert!(persisted.contains("action:read"));
        assert!(persisted.contains("<redacted>"));
    }

    #[test]
    fn diagnostics_sink_persists_complete_authorization_redaction() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.ensure_dirs().expect("ensure dirs");
        let normal = DiagnosticsCaptureStatus::default();
        persist_diagnostics_capture_state(&paths, &normal).expect("persist normal state");
        *diagnostics_capture_state()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = normal;

        append_diagnostics_trace_row(
            &paths,
            "authorization_redaction_sink_probe".to_string(),
            serde_json::json!({
                "messages": [
                    "Authorization: Bearer bearer-alpha action:read",
                    "authorization : basic basic-bravo action:read",
                    "AUTHORIZATION:Basic compact-charlie action:read",
                    "Authorization:Bearer adjacent-delta action:read",
                    "Authorization : bEaReR : malformed-echo action:read",
                    "Authorization :Bearer attached-foxtrot action:read",
                    "Authorization =Basic equals-golf action:read",
                    "Authorization:",
                    "authorization :",
                    "AUTHORIZATION:Bearer"
                ]
            }),
            "warn".to_string(),
        )
        .expect("persist authorization-redacted sink row");

        let trace_path = diagnostics_trace_file_path(&paths).expect("trace path");
        let persisted = std::fs::read_to_string(trace_path).expect("read persisted trace");
        for secret in [
            "bearer-alpha",
            "basic-bravo",
            "compact-charlie",
            "adjacent-delta",
            "malformed-echo",
            "attached-foxtrot",
            "equals-golf",
        ] {
            assert!(!persisted.contains(secret), "sink leaked {secret}");
        }
        assert!(!persisted.to_ascii_lowercase().contains("bearer"));
        assert!(!persisted.to_ascii_lowercase().contains("basic"));
        assert_eq!(persisted.matches("action:read").count(), 7);
        assert!(persisted.contains("<redacted>"));
    }

    #[test]
    fn diagnostics_sink_matches_shared_proxy_and_quoted_header_redaction_vectors() {
        #[derive(serde::Deserialize)]
        struct Vector {
            input: String,
            secrets: Vec<String>,
            preserve: Vec<String>,
        }
        let vectors: Vec<Vector> = serde_json::from_str(include_str!(
            "../../../diagnostics/redaction_adversarial_vectors.json"
        ))
        .expect("shared redaction vectors");
        for vector in vectors {
            let redacted = redact_diagnostics_value(serde_json::json!({ "message": vector.input }));
            let text = redacted.to_string();
            for secret in vector.secrets {
                assert!(
                    !text
                        .to_ascii_lowercase()
                        .contains(&secret.to_ascii_lowercase()),
                    "secret leaked: {text}"
                );
            }
            for context in vector.preserve {
                assert!(
                    text.to_ascii_lowercase()
                        .contains(&context.to_ascii_lowercase()),
                    "context lost: {text}"
                );
            }
            assert!(text.contains("<redacted>"));
        }
    }

    #[test]
    fn accepted_async_write_failure_is_counted_and_emitted_after_recovery() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.ensure_dirs().expect("ensure dirs");
        let normal = DiagnosticsCaptureStatus::default();
        persist_diagnostics_capture_state(&paths, &normal).expect("persist normal state");
        *diagnostics_capture_state()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = normal;
        let trace_dir = paths
            .effective_diagnostics_trace_dir()
            .expect("effective trace dir");
        if trace_dir.exists() {
            std::fs::remove_dir_all(&trace_dir).expect("remove temporary trace dir");
        }
        std::fs::write(&trace_dir, b"failure injection").expect("block trace directory");
        let failure_baseline = DIAGNOSTICS_TRACE_ASYNC_WRITE_FAILURES_TOTAL.load(Ordering::Acquire);

        let accepted = append_diagnostics_trace_row_best_effort(
            &paths,
            "accepted_before_disk_failure",
            serde_json::json!({ "probe": true }),
            "info",
        );
        assert!(
            accepted.accepted,
            "failure must occur after accepted enqueue"
        );
        for _ in 0..200 {
            if DIAGNOSTICS_TRACE_ASYNC_WRITE_FAILURES_TOTAL.load(Ordering::Acquire)
                > failure_baseline
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            DIAGNOSTICS_TRACE_ASYNC_WRITE_FAILURES_TOTAL.load(Ordering::Acquire) > failure_baseline,
            "writer failure was not counted"
        );

        std::fs::remove_file(&trace_dir).expect("remove failure injection file");
        std::fs::create_dir_all(&trace_dir).expect("recover trace directory");
        let recovery_receipt = append_diagnostics_trace_row_best_effort(
            &paths,
            "write_after_disk_recovery",
            serde_json::json!({ "probe": true }),
            "info",
        );
        assert!(recovery_receipt.accepted);
        assert!(recovery_receipt.dropped_events_total > accepted.dropped_events_total);
        assert!(recovery_receipt.async_write_failures_total > failure_baseline);
        assert!(recovery_receipt.pending_loss_events > 0);

        let rows = (0..200)
            .find_map(|_| {
                let rows = read_recent_diagnostics_trace_entries(&paths, 20).ok()?;
                let loss_visible = rows.iter().any(|row| {
                    row.event == "diagnostics_events_dropped"
                        && row
                            .details
                            .get("async_write_failures_total")
                            .and_then(|value| value.as_u64())
                            .is_some_and(|total| total > failure_baseline)
                });
                let recovery_visible = rows
                    .iter()
                    .any(|row| row.event == "write_after_disk_recovery");
                if loss_visible && recovery_visible {
                    Some(rows)
                } else {
                    std::thread::sleep(Duration::from_millis(10));
                    None
                }
            })
            .expect("bounded loss event and recovered write");
        assert_eq!(
            rows.iter()
                .filter(|row| row.event == "diagnostics_events_dropped")
                .count(),
            1,
            "recovery must coalesce pending loss into one bounded event"
        );
    }

    #[test]
    fn concurrent_same_request_phases_keep_distinct_matching_invocation_ids() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.ensure_dirs().expect("ensure dirs");
        let normal = DiagnosticsCaptureStatus::default();
        persist_diagnostics_capture_state(&paths, &normal).expect("persist normal state");
        *diagnostics_capture_state()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = normal;
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));

        let handles: Vec<_> = (0..2)
            .map(|_| {
                let paths = paths.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    let timer = InvokeTimer::start_with_context(
                        paths,
                        "concurrent_phase_probe",
                        Some("shared-request".to_string()),
                        Some("shared-span".to_string()),
                    );
                    let invocation_id = timer.invocation_id;
                    timer.phase("db_storage_observation", Duration::from_millis(1));
                    drop(timer);
                    invocation_id
                })
            })
            .collect();
        let invocation_ids: Vec<u64> = handles
            .into_iter()
            .map(|handle| handle.join().expect("phase thread"))
            .collect();
        assert_ne!(invocation_ids[0], invocation_ids[1]);

        let rows = (0..200)
            .find_map(|_| {
                let rows = read_recent_diagnostics_trace_entries(&paths, 20).ok()?;
                let matched = rows
                    .iter()
                    .filter(|row| {
                        row.details.get("cmd").and_then(|value| value.as_str())
                            == Some("concurrent_phase_probe")
                    })
                    .count();
                if matched >= 6 {
                    Some(rows)
                } else {
                    std::thread::sleep(Duration::from_millis(10));
                    None
                }
            })
            .expect("queued start, phase, and completion rows");
        for invocation_id in invocation_ids {
            let correlated: Vec<_> = rows
                .iter()
                .filter(|row| {
                    row.details
                        .get("invocation_id")
                        .and_then(|value| value.as_u64())
                        == Some(invocation_id)
                })
                .collect();
            assert_eq!(correlated.len(), 3, "one start/phase/completion chain");
            for event in ["command_started", "command_phase", "command_completed"] {
                assert!(
                    correlated.iter().any(|row| row.event == event),
                    "missing {event}"
                );
            }
            for row in correlated {
                assert_eq!(
                    row.details
                        .get("request_id")
                        .and_then(|value| value.as_str()),
                    Some("shared-request")
                );
                assert_eq!(
                    row.details.get("span_id").and_then(|value| value.as_str()),
                    Some("shared-span")
                );
            }
        }
    }

    #[test]
    fn interrupted_rotation_is_reconciled_and_tail_spans_rotated_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.ensure_dirs().expect("dirs");
        let trace = diagnostics_trace_file_path(&paths).expect("trace");
        let old = serde_json::to_string(&DiagnosticsTraceEntry {
            ts_ms: 1,
            event: "old".into(),
            level: "info".into(),
            details: serde_json::json!({}),
            process: None,
            incident_id: None,
            span_id: None,
        })
        .unwrap();
        let pending = serde_json::to_string(&DiagnosticsTraceEntry {
            ts_ms: 2,
            event: "pending".into(),
            level: "info".into(),
            details: serde_json::json!({}),
            process: None,
            incident_id: None,
            span_id: None,
        })
        .unwrap();
        let current = serde_json::to_string(&DiagnosticsTraceEntry {
            ts_ms: 3,
            event: "current".into(),
            level: "info".into(),
            details: serde_json::json!({}),
            process: None,
            incident_id: None,
            span_id: None,
        })
        .unwrap();
        std::fs::write(
            trace.with_file_name("diagnostics_trace.1.jsonl"),
            format!("{old}\n"),
        )
        .unwrap();
        std::fs::write(
            trace.with_file_name("diagnostics_trace.rotation_pending.jsonl"),
            format!("{pending}\n"),
        )
        .unwrap();
        std::fs::write(&trace, format!("{current}\n")).unwrap();
        let rows = read_recent_diagnostics_trace_entries(&paths, 10).expect("tail");
        assert_eq!(
            rows.iter().map(|r| r.event.as_str()).collect::<Vec<_>>(),
            vec!["old", "pending", "current"]
        );
        assert!(!trace
            .with_file_name("diagnostics_trace.rotation_pending.jsonl")
            .exists());
        let mut archived = trace_generation_files(&trace, "zip")
            .unwrap()
            .into_iter()
            .map(|path| {
                let file = std::fs::File::open(path).unwrap();
                let mut zip = zip::ZipArchive::new(file).unwrap();
                let mut text = String::new();
                std::io::Read::read_to_string(&mut zip.by_index(0).unwrap(), &mut text).unwrap();
                text
            })
            .collect::<Vec<_>>();
        archived.sort();
        assert_eq!(archived, vec![format!("{old}\n"), format!("{pending}\n")]);
    }

    #[test]
    fn immutable_rotation_reconciliation_is_idempotent_at_every_persistence_boundary() {
        for boundary in ["prepared", "captured", "aggregated", "compressed", "orphan"] {
            let dir = tempfile::tempdir().expect("tempdir");
            let trace = dir.path().join("diagnostics_trace.jsonl");
            let generation_id = format!("fixture-{boundary}");
            let source = trace_generation_path(&trace, &generation_id, "jsonl");
            let zip = trace_generation_path(&trace, &generation_id, "zip");
            let row = serde_json::to_string(&DiagnosticsTraceEntry {
                ts_ms: 1,
                event: format!("boundary_{boundary}"),
                level: "info".into(),
                details: serde_json::json!({}),
                process: None,
                incident_id: None,
                span_id: None,
            })
            .unwrap();
            if boundary == "prepared" {
                std::fs::write(&trace, format!("{row}\n")).unwrap();
            } else {
                std::fs::write(&source, format!("{row}\n")).unwrap();
            }
            if boundary != "orphan" {
                write_json_atomic(
                    &trace.with_file_name("diagnostics_trace.rotation_journal.json"),
                    &serde_json::json!({"schema_version":1,"generation_id":generation_id,"stage":boundary}),
                )
                .unwrap();
            }
            if matches!(boundary, "aggregated" | "compressed") {
                merge_rotated_trace_aggregate(&trace, &source, &generation_id).unwrap();
            }
            if boundary == "compressed" {
                compress_trace_jsonl(&source, &zip).unwrap();
            }

            reconcile_diagnostics_trace_rotation(&trace).expect("first recovery");
            reconcile_diagnostics_trace_rotation(&trace).expect("idempotent recovery");
            assert!(!trace
                .with_file_name("diagnostics_trace.rotation_journal.json")
                .exists());
            assert!(!source.exists());
            assert!(zip.exists());
            let aggregate: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(trace.with_file_name("diagnostics_trace.aggregate.json"))
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(
                aggregate["rows_total"].as_u64(),
                Some(1),
                "boundary {boundary}"
            );
            assert_eq!(aggregate["merged_generations"].as_array().unwrap().len(), 1);
        }
    }

    #[test]
    fn rotation_reconciliation_enforces_one_global_generation_bound_across_legacy_and_immutable() {
        let dir = tempfile::tempdir().expect("tempdir");
        let trace = dir.path().join("diagnostics_trace.jsonl");
        for index in 1..=4 {
            let source = dir.path().join(format!("legacy-source-{index}.jsonl"));
            std::fs::write(&source, format!("{{\"event\":\"legacy-{index}\"}}\n")).unwrap();
            compress_trace_jsonl(
                &source,
                &trace.with_file_name(format!("diagnostics_trace.{index}.zip")),
            )
            .unwrap();
        }
        for index in 1..=3 {
            let source = trace_generation_path(&trace, &format!("immutable-{index}"), "jsonl");
            std::fs::write(&source, format!("{{\"event\":\"immutable-{index}\"}}\n")).unwrap();
            compress_trace_jsonl(
                &source,
                &trace_generation_path(&trace, &format!("immutable-{index}"), "zip"),
            )
            .unwrap();
        }

        reconcile_diagnostics_trace_rotation(&trace).expect("reconcile mixed generations");

        assert_eq!(
            trace_generation_files(&trace, "zip").unwrap().len(),
            DIAGNOSTICS_TRACE_RETAINED_FILES
        );
        assert_eq!(
            count_compressed_trace_files(&trace),
            DIAGNOSTICS_TRACE_RETAINED_FILES
        );
        for index in 1..=DIAGNOSTICS_TRACE_RETAINED_FILES {
            assert!(!trace
                .with_file_name(format!("diagnostics_trace.{index}.zip"))
                .exists());
        }
    }

    #[test]
    fn diagnostics_trace_rotates_by_age_and_exposes_compaction_state() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.ensure_dirs().expect("dirs");
        let trace = diagnostics_trace_file_path(&paths).expect("trace");
        std::fs::write(&trace, b"{\"event\":\"aged\"}\n").unwrap();
        let state_path = trace.with_file_name("diagnostics_trace.rotation_state.json");
        write_json_atomic(
            &state_path,
            &serde_json::json!({
                "current_started_at_ms": now_epoch_ms_i64() - DIAGNOSTICS_TRACE_RETAINED_AGE_MS - 1,
                "last_rotation_at_ms": null,
                "rotation_count": 0,
                "compressed_files": 0,
                "last_rotation_reason": null
            }),
        )
        .unwrap();
        rotate_diagnostics_trace_if_needed(&trace, u64::MAX, 1).expect("age rotation");
        assert_eq!(trace_generation_files(&trace, "zip").unwrap().len(), 1);
        let status = build_diagnostics_trace_dir_status(&paths).expect("status");
        assert_eq!(status.retained_age_ms, DIAGNOSTICS_TRACE_RETAINED_AGE_MS);
        assert_eq!(status.rotation_count, 1);
        assert_eq!(status.sampling_mode, "bounded_queue_no_sampling");
        assert_eq!(status.queue_capacity, DIAGNOSTICS_TRACE_QUEUE_CAPACITY);
    }

    #[test]
    fn diagnostics_trace_does_not_rewrite_rotation_state_for_each_row() {
        let dir = tempfile::tempdir().expect("tempdir");
        let trace = dir.path().join("diagnostics_trace.jsonl");
        std::fs::write(&trace, b"{\"event\":\"current\"}\n").unwrap();
        let state_path = trace.with_file_name("diagnostics_trace.rotation_state.json");
        let persisted = serde_json::json!({
            "current_started_at_ms": now_epoch_ms_i64(),
            "last_rotation_at_ms": null,
            "rotation_count": 17,
            "compressed_files": 2,
            "last_rotation_reason": "sentinel"
        });
        write_json_atomic(&state_path, &persisted).unwrap();
        let before = std::fs::read(&state_path).unwrap();
        rotate_diagnostics_trace_if_needed(&trace, u64::MAX, 1).expect("no rotation");
        assert_eq!(
            std::fs::read(&state_path).unwrap(),
            before,
            "normal appends must not add an atomic state-file rewrite"
        );
    }

    #[test]
    fn incident_retention_is_globally_count_bounded_and_keeps_active() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        let incidents = paths
            .effective_diagnostics_trace_dir()
            .unwrap()
            .join("incidents");
        for i in 0..20 {
            std::fs::create_dir_all(incidents.join(format!("incident-{i:02}"))).unwrap();
        }
        prune_diagnostics_incidents(&paths, Some("incident-00")).expect("prune");
        assert!(incidents.join("incident-00").exists());
        assert!(
            std::fs::read_dir(incidents).unwrap().count() <= DIAGNOSTICS_INCIDENT_RETAINED_COUNT
        );
    }

    #[test]
    fn jobs_batch_operation_receipts_are_age_and_count_bounded() {
        let now_ms = 10_000_000_i64;
        let mut operations = std::collections::HashMap::new();
        operations.insert(
            "running".to_string(),
            JobsBatchOperationSnapshot {
                request_id: "running".to_string(),
                mode: "retry".to_string(),
                batch_query: "batch-running".to_string(),
                state: "running".to_string(),
                started_at_ms: 1,
                finished_at_ms: None,
                summary: None,
                error: None,
            },
        );
        operations.insert(
            "expired".to_string(),
            JobsBatchOperationSnapshot {
                request_id: "expired".to_string(),
                mode: "dry_run".to_string(),
                batch_query: "batch-expired".to_string(),
                state: "succeeded".to_string(),
                started_at_ms: 1,
                finished_at_ms: Some(now_ms - (60 * 60 * 1000) - 1),
                summary: None,
                error: None,
            },
        );
        for index in 0..140 {
            let request_id = format!("completed-{index:03}");
            operations.insert(
                request_id.clone(),
                JobsBatchOperationSnapshot {
                    request_id,
                    mode: "repair".to_string(),
                    batch_query: format!("batch-{index:03}"),
                    state: "succeeded".to_string(),
                    started_at_ms: now_ms - 1_000 + index,
                    finished_at_ms: Some(now_ms - 1_000 + index),
                    summary: None,
                    error: None,
                },
            );
        }

        prune_jobs_batch_operations(&mut operations, now_ms);

        assert!(operations.contains_key("running"));
        assert!(!operations.contains_key("expired"));
        assert!(operations.len() < 128);
    }

    #[test]
    fn artifact_info_serializes_runtime_contract_in_snake_case() {
        let artifact = ArtifactInfo {
            id: "artifact-1".to_string(),
            title: "Dub mux".to_string(),
            path: "D:\\tmp\\mux.mp4".to_string(),
            exists: true,
            group: "dub".to_string(),
            kind: ArtifactKind::DubMux,
            job_type: Some("mux_dub_preview_v1".to_string()),
            variant_label: Some("Take B".to_string()),
            track_id: Some("track-en".to_string()),
            mux_container: Some("mp4".to_string()),
            tts_backend_id: Some("openvoice_v2".to_string()),
            voice_clone_outcome: Some(jobs::VoiceCloneRunOutcome::ClonePreserved),
            voice_clone_requested_segments: Some(4),
            voice_clone_converted_segments: Some(4),
            voice_clone_fallback_segments: Some(0),
            voice_clone_standard_tts_segments: Some(0),
            rerun_kind: Some(ArtifactRerunKind::MuxDubPreviewV1),
        };

        let value = serde_json::to_value(&artifact).expect("serialize artifact");
        assert_eq!(value["kind"], "dub_mux");
        assert_eq!(value["rerun_kind"], "mux_dub_preview_v1");
        assert_eq!(value["job_type"], "mux_dub_preview_v1");
        assert_eq!(value["variant_label"], "Take B");
        assert_eq!(value["track_id"], "track-en");
        assert_eq!(value["mux_container"], "mp4");
        assert_eq!(value["tts_backend_id"], "openvoice_v2");
        assert_eq!(value["voice_clone_outcome"], "clone_preserved");
        assert_eq!(value["voice_clone_requested_segments"], 4);
        assert_eq!(value["voice_clone_converted_segments"], 4);
    }

    #[test]
    fn agent_ui_request_validation_allows_live_audit_but_gates_live_actions() {
        let missing_audit_token =
            validate_agent_ui_request("audit", false, false, Some("secret"), "{}")
                .expect_err("read-only audit still requires bridge token");
        assert_eq!(missing_audit_token.0, "403 Forbidden");
        let wrong_audit_token = validate_agent_ui_request(
            "audit",
            false,
            false,
            Some("secret"),
            r#"{"bridge_token":"wrong"}"#,
        )
        .expect_err("wrong audit token rejected");
        assert_eq!(wrong_audit_token.0, "403 Forbidden");
        let accepted_audit = validate_agent_ui_request(
            "audit",
            false,
            false,
            Some("secret"),
            r#"{"bridge_token":"secret","limit":700}"#,
        )
        .expect("read-only live audit with token accepted");
        assert_eq!(accepted_audit["limit"], 700);
        assert!(accepted_audit.get("bridge_token").is_none());
        let foreground_action =
            validate_agent_ui_request("action", false, false, Some("secret"), "{}")
            .expect_err("live action requires explicit enablement");
        assert_eq!(foreground_action.0, "403 Forbidden");
        let missing_token = validate_agent_ui_request("action", false, true, Some("secret"), "{}")
            .expect_err("action token is required");
        assert_eq!(missing_token.0, "403 Forbidden");
        let wrong_token = validate_agent_ui_request(
            "action",
            true,
            false,
            Some("secret"),
            r#"{"bridge_token":"wrong"}"#,
        )
        .expect_err("wrong action token rejected");
        assert_eq!(wrong_token.0, "403 Forbidden");
        let accepted_action = validate_agent_ui_request(
            "action",
            false,
            true,
            Some("secret"),
            r#"{"bridge_token":"secret","action":"scroll_content"}"#,
        )
        .expect("explicitly enabled live action with token accepted");
        assert_eq!(accepted_action["action"], "scroll_content");
        assert!(accepted_action.get("bridge_token").is_none());

        let invalid = validate_agent_ui_request("audit", true, false, Some("secret"), "[]")
            .expect_err("array rejected");
        assert_eq!(invalid.0, "400 Bad Request");

        let oversized = format!(r#"{{"value":"{}"}}"#, "x".repeat(17 * 1024));
        let too_large =
            validate_agent_ui_request("audit", true, false, Some("secret"), &oversized)
            .expect_err("oversized rejected");
        assert_eq!(too_large.0, "413 Payload Too Large");

        let accepted = validate_agent_ui_request(
            "audit",
            true,
            false,
            Some("secret"),
            r#"{"bridge_token":"secret","limit":700,"include_offscreen":true}"#,
        )
        .expect("headless object accepted");
        assert_eq!(accepted["limit"], 700);
        assert_eq!(accepted["include_offscreen"], true);
    }

    #[test]
    fn agent_bridge_cleanup_only_owns_its_exact_pid_marker() {
        assert!(agent_bridge_marker_owned_by_process(
            r#"{"pid":42,"port":51000}"#,
            42
        ));
        assert!(!agent_bridge_marker_owned_by_process(
            r#"{"pid":43,"port":51000}"#,
            42
        ));
        assert!(!agent_bridge_marker_owned_by_process("not json", 42));
    }

    #[test]
    fn startup_offline_skip_reason_distinguishes_headless_from_safe_mode() {
        for (input, expected) in [("skipped_headless", "skipped_headless"), ("skipped", "skipped_safe_mode")] {
            let mut tracker = StartupTracker::new();
            tracker.set_phase_state("offline_bundle", input, None);
            assert_eq!(tracker.offline_bundle_state, expected);
            let phase = tracker.phases.iter().find(|phase| phase.id == "offline_bundle").unwrap();
            assert_eq!(phase.state, "skipped");
            assert!(phase.finished_at_ms.is_some());
            tracker.set_phase_state("offline_bundle", "running", None);
            assert_eq!(tracker.offline_bundle_state, expected, "terminal skip must retain its startup reason");
        }
    }

    #[test]
    fn heartbeat_receipt_reconciles_ingress_queue_and_persistence_boundaries() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.ensure_dirs().expect("ensure dirs");
        let emitted_at_ms = now_epoch_ms_i64();
        let mut details = serde_json::json!({
            "source": "test_heartbeat_receipt",
            "sequence": 1,
            "emitted_at_ms": emitted_at_ms,
        });
        enrich_heartbeat_ingress("main_thread_alive", &mut details);
        let receipt = append_diagnostics_trace_row_with_ack(
            &paths,
            "main_thread_alive",
            details,
            "info",
            true,
        );
        assert!(receipt.accepted);
        assert_eq!(receipt.acknowledgement_stage, "persisted");
        assert_eq!(receipt.outcome, "persisted");
        assert!(!receipt.queue_overflow);
        assert!(receipt.persisted_at_ms.is_some());
        let rows = read_recent_diagnostics_trace_entries(&paths, 5).expect("trace rows");
        let row = rows
            .iter()
            .find(|row| row.event == "main_thread_alive")
            .expect("heartbeat row");
        assert_eq!(row.details["sequence"], 1);
        assert_eq!(row.details["acknowledgement_stage"], "persisted");
        assert!(row.details["received_at_ms"].as_i64().is_some());
        assert!(row.details["persistence_started_at_ms"].as_i64().is_some());
        assert!(
            receipt.persisted_at_ms.unwrap()
                >= row.details["persistence_started_at_ms"].as_i64().unwrap(),
            "persistence completion must include the actual append/rotation path"
        );
        assert!(row.details["queue_dwell_ms"].as_i64().is_some());
        assert_eq!(row.details["duplicate"], false);
    }

    #[test]
    fn heartbeat_duplicate_sequence_is_attributed_without_reordering_source_truth() {
        let source = format!("test_duplicate_{}", diagnostics_unique_id("heartbeat"));
        let emitted_at_ms = now_epoch_ms_i64();
        let mut first = serde_json::json!({
            "source": source,
            "sequence": 4,
            "emitted_at_ms": emitted_at_ms,
        });
        enrich_heartbeat_ingress("worker_alive", &mut first);
        assert_eq!(first["duplicate"], false);
        let mut duplicate = serde_json::json!({
            "source": source,
            "sequence": 4,
            "emitted_at_ms": emitted_at_ms,
        });
        enrich_heartbeat_ingress("worker_alive", &mut duplicate);
        assert_eq!(duplicate["duplicate"], true);
        assert_eq!(duplicate["sequence_gap"], 0);
    }

    #[test]
    fn heartbeat_source_instance_restart_resets_sequence_truthfully() {
        let source = format!("test_restart_{}", diagnostics_unique_id("heartbeat"));
        let emitted_at_ms = now_epoch_ms_i64();
        let mut prior_instance = serde_json::json!({
            "source": source,
            "source_instance": "webview-a",
            "sequence": 100,
            "emitted_at_ms": emitted_at_ms,
        });
        enrich_heartbeat_ingress("worker_alive", &mut prior_instance);
        let mut restarted = serde_json::json!({
            "source": source,
            "source_instance": "webview-b",
            "sequence": 1,
            "emitted_at_ms": emitted_at_ms,
        });
        enrich_heartbeat_ingress("worker_alive", &mut restarted);
        assert_eq!(restarted["duplicate"], false);
    }

    #[test]
    fn diagnostics_trace_flush_barrier_observes_every_prior_write() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.ensure_dirs().expect("ensure dirs");
        append_diagnostics_trace_row_best_effort(
            &paths,
            "before_flush_barrier",
            serde_json::json!({"sequence": 1}),
            "info",
        );
        flush_diagnostics_trace_queue(&paths, Duration::from_secs(2)).expect("flush");
        let rows = read_recent_diagnostics_trace_entries(&paths, 10).expect("trace rows");
        assert!(rows.iter().any(|row| row.event == "before_flush_barrier"));
    }

    #[test]
    fn build_download_dir_status_serializes_unknown_capacity_for_missing_roots() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.set_download_dir_override(&dir.path().join("missing-storage")).expect("set root");
        let status = build_download_dir_status(&paths).expect("status");
        assert_eq!(status.free_space_bytes, None);
        assert!(status.feature_roots.iter().all(|root| root.free_space_bytes.is_none()));
        let value = serde_json::to_value(status).expect("serialize");
        assert!(value["free_space_bytes"].is_null());
        assert!(value["feature_roots"].as_array().unwrap().iter()
            .all(|root| root.get("free_space_bytes").is_some_and(serde_json::Value::is_null)));
    }

    #[test]
    fn build_download_dir_status_includes_feature_defaults_from_base_root() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths
            .set_download_dir_override(&dir.path().join("storage"))
            .expect("set base root");

        let status = build_download_dir_status(&paths).expect("status");
        let video = status
            .feature_roots
            .iter()
            .find(|root| root.key == "video")
            .expect("video root");
        let localization = status
            .feature_roots
            .iter()
            .find(|root| root.key == "localization")
            .expect("localization root");

        assert!(
            video.current_dir.ends_with("storage\\video")
                || video.current_dir.ends_with("storage/video")
        );
        assert!(
            localization
                .current_dir
                .ends_with("storage\\localization\\en")
                || localization
                    .current_dir
                    .ends_with("storage/localization/en")
        );
    }

    #[test]
    fn build_download_dir_status_prefers_feature_overrides() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths
            .set_download_dir_override(&dir.path().join("storage"))
            .expect("set base root");
        let override_dir = dir.path().join("video_override");
        std::fs::create_dir_all(&override_dir).expect("create override");
        config::save_feature_storage_roots_config(
            &paths,
            &config::FeatureStorageRootsConfig {
                video_root: Some(override_dir.to_string_lossy().to_string()),
                instagram_root: None,
                tiktok_root: None,
                image_root: None,
                localization_root: None,
            },
        )
        .expect("save overrides");

        let status = build_download_dir_status(&paths).expect("status");
        let video = status
            .feature_roots
            .iter()
            .find(|root| root.key == "video")
            .expect("video root");
        assert_eq!(
            video.override_dir.as_deref(),
            Some(override_dir.to_string_lossy().as_ref())
        );
        assert_eq!(video.current_dir, override_dir.to_string_lossy());
    }

    #[test]
    fn shell_paths_status_reports_missing_and_existing_paths() {
        let dir = tempfile::tempdir().expect("tempdir");
        let existing = dir.path().join("exists.txt");
        std::fs::write(&existing, "ok").expect("write existing");
        let missing = dir.path().join("missing.txt");

        let rows = shell_paths_status_impl(
            None,
            vec![
                existing.to_string_lossy().to_string(),
                missing.to_string_lossy().to_string(),
            ],
        )
        .expect("status rows");

        assert_eq!(rows.len(), 2);
        assert!(rows[0].exists);
        assert!(!rows[0].is_dir);
        assert!(!rows[1].exists);
        assert!(!rows[1].is_dir);
    }

}

fn ensure_media_output_layout(root: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
    for sub in ["video", "instagram", "tiktok", "images", "localization"] {
        std::fs::create_dir_all(root.join(sub)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn feature_root_default_dir(base_root: &std::path::Path, key: &str) -> std::path::PathBuf {
    match key {
        "video" => base_root.join("video"),
        "instagram" => base_root.join("instagram"),
        "tiktok" => base_root.join("tiktok"),
        "images" => base_root.join("images"),
        "localization" => base_root.join("localization").join("en"),
        _ => base_root.to_path_buf(),
    }
}

fn feature_root_label(key: &str) -> &'static str {
    match key {
        "video" => "Video Archiver",
        "instagram" => "Instagram Archiver",
        "tiktok" => "TikTok Archiver",
        "images" => "Image Archive",
        "localization" => "Localization Studio exports",
        _ => "Feature",
    }
}

fn set_feature_root_override(
    roots: &mut config::FeatureStorageRootsConfig,
    feature: &str,
    value: Option<String>,
) -> Result<(), String> {
    match feature {
        "video" => roots.video_root = value,
        "instagram" => roots.instagram_root = value,
        "tiktok" => roots.tiktok_root = value,
        "images" => roots.image_root = value,
        "localization" => roots.localization_root = value,
        _ => return Err(format!("unknown storage feature: {feature}")),
    }
    Ok(())
}

fn mime_from_path(path: &std::path::Path) -> &'static str {
    match path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "webp" => "image/webp",
        _ => "image/jpeg",
    }
}

fn build_download_dir_status(paths: &AppPaths) -> Result<DownloadDirStatus, String> {
    let default_dir = paths.default_download_dir();
    let override_dir = paths.download_dir_override().map_err(|e| e.to_string())?;
    let current_dir = override_dir.clone().unwrap_or_else(|| default_dir.clone());
    if current_dir.exists() && current_dir.is_dir() {
        ensure_media_output_layout(&current_dir)?;
    }
    let exists = current_dir.exists() && current_dir.is_dir();
    let feature_roots_config =
        config::load_feature_storage_roots_config(paths).map_err(|e| e.to_string())?;
    let mut feature_roots = [
        ("video", feature_roots_config.video_root.clone()),
        ("instagram", feature_roots_config.instagram_root.clone()),
        ("tiktok", feature_roots_config.tiktok_root.clone()),
        ("images", feature_roots_config.image_root.clone()),
        (
            "localization",
            feature_roots_config.localization_root.clone(),
        ),
    ]
    .into_iter()
    .map(|(key, override_value)| {
        let default_feature_dir = feature_root_default_dir(&current_dir, key);
        let current_feature_dir = override_value
            .as_deref()
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| default_feature_dir.clone());
        if current_feature_dir.exists() && current_feature_dir.is_dir() {
            std::fs::create_dir_all(&current_feature_dir).map_err(|e| e.to_string())?;
        }
        Ok(FeatureStorageRootStatus {
            key: key.to_string(),
            label: feature_root_label(key).to_string(),
            current_dir: current_feature_dir.to_string_lossy().to_string(),
            default_dir: default_feature_dir.to_string_lossy().to_string(),
            override_dir: override_value,
            exists: current_feature_dir.exists() && current_feature_dir.is_dir(),
            free_space_bytes: None,
        })
    })
    .collect::<Result<Vec<_>, String>>()?;

    let roots = std::iter::once(current_dir.clone())
        .chain(feature_roots.iter().map(|root| std::path::PathBuf::from(&root.current_dir)))
        .collect::<Vec<_>>();
    let available = voxvulgi_engine::paths::free_space_available_bounded(&roots, Duration::from_millis(300));
    for (root, free_space_bytes) in feature_roots.iter_mut().zip(available.iter().skip(1)) {
        root.free_space_bytes = *free_space_bytes;
    }
    Ok(DownloadDirStatus {
        host_download_dir: paths.host_download_dir().to_string_lossy().into_owned(),
        current_dir: current_dir.to_string_lossy().to_string(),
        default_dir: default_dir.to_string_lossy().to_string(),
        exists,
        using_default: override_dir.is_none(),
        free_space_bytes: available.first().copied().flatten(),
        feature_roots,
    })
}

#[tauri::command]
async fn shell_paths_status(
    state: State<'_, AppState>,
    paths: Vec<String>,
) -> Result<Vec<ShellPathStatus>, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "shell_paths_status");
    shell_paths::statuses(state.paths.clone(), paths).await
}

#[tauri::command]
async fn shell_open_path(state: State<'_, AppState>, path: String) -> Result<ShellPathResult, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "shell_open_path");
    shell_paths::open(state.paths.clone(), path, shell_paths::ShellAction::Open).await
}

#[tauri::command]
async fn shell_reveal_path(state: State<'_, AppState>, path: String) -> Result<ShellPathResult, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "shell_reveal_path");
    shell_paths::open(state.paths.clone(), path, shell_paths::ShellAction::Reveal).await
}

#[tauri::command]
async fn shell_open_parent_dir(
    state: State<'_, AppState>,
    path: String,
) -> Result<ShellPathResult, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "shell_open_parent_dir");
    shell_paths::open(state.paths.clone(), path, shell_paths::ShellAction::OpenParent).await
}

fn build_diagnostics_trace_dir_status(
    paths: &AppPaths,
) -> Result<DiagnosticsTraceDirStatus, String> {
    let default_dir = paths.default_diagnostics_trace_dir();
    let override_dir = paths
        .diagnostics_trace_dir_override()
        .map_err(|e| e.to_string())?;
    let current_dir = override_dir.clone().unwrap_or_else(|| default_dir.clone());
    let exists = current_dir.exists() && current_dir.is_dir();
    let rotation_state =
        std::fs::read_to_string(current_dir.join("diagnostics_trace.rotation_state.json"))
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .unwrap_or_default();
    let persisted_rotation_count = rotation_state
        .get("rotation_count")
        .and_then(|value| value.as_u64())
        .unwrap_or_else(|| DIAGNOSTICS_TRACE_ROTATIONS_TOTAL.load(Ordering::Relaxed));

    Ok(DiagnosticsTraceDirStatus {
        current_dir: current_dir.to_string_lossy().to_string(),
        default_dir: default_dir.to_string_lossy().to_string(),
        exists,
        using_default: override_dir.is_none(),
        retained_age_ms: DIAGNOSTICS_TRACE_RETAINED_AGE_MS,
        rotation_count: persisted_rotation_count,
        compressed_files: count_compressed_trace_files(&current_dir.join("diagnostics_trace.jsonl"))
            as u64,
        aggregate_path: current_dir
            .join("diagnostics_trace.aggregate.json")
            .to_string_lossy()
            .to_string(),
        sampling_mode: "bounded_queue_no_sampling".to_string(),
        queue_capacity: DIAGNOSTICS_TRACE_QUEUE_CAPACITY,
        dropped_events_total: DIAGNOSTICS_TRACE_DROPPED_TOTAL.load(Ordering::Relaxed),
    })
}

fn path_size_bytes_best_effort(path: &std::path::Path) -> u64 {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.is_file() {
            return meta.len();
        }
        if !meta.is_dir() {
            return 0;
        }
    } else {
        return 0;
    }

    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(v) => v,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let p = entry.path();
            let meta = match std::fs::symlink_metadata(&p) {
                Ok(v) => v,
                Err(_) => continue,
            };
            if meta.is_file() {
                total = total.saturating_add(meta.len());
            } else if meta.is_dir() {
                stack.push(p);
            }
        }
    }
    total
}

fn clear_dir_entries_with_bytes(
    dir: &std::path::Path,
) -> Result<DiagnosticsTraceClearSummary, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let entries = std::fs::read_dir(dir).map_err(|e| e.to_string())?;

    let mut removed_entries: usize = 0;
    let mut removed_bytes: u64 = 0;

    for entry in entries.flatten() {
        let path = entry.path();
        removed_bytes = removed_bytes.saturating_add(path_size_bytes_best_effort(&path));
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if meta.is_dir() {
            std::fs::remove_dir_all(&path).map_err(|e| e.to_string())?;
        } else {
            std::fs::remove_file(&path).map_err(|e| e.to_string())?;
        }
        removed_entries += 1;
    }

    Ok(DiagnosticsTraceClearSummary {
        removed_entries,
        removed_bytes,
    })
}

fn build_feature_health_rows(
    paths: &AppPaths,
    startup: &StartupStatus,
    ffmpeg: &tools::FfmpegToolsStatus,
    ytdlp: &tools::YtDlpToolsStatus,
    js_runtime: &tools::JsRuntimeToolsStatus,
    python: &tools::PythonToolchainStatus,
    neural: &tools::TtsNeuralLocalV1PackStatus,
    voice_preserving: &tools::TtsVoicePreservingLocalV1PackStatus,
    models: &voxvulgi_engine::models::ModelInventory,
    trace_dir: &DiagnosticsTraceDirStatus,
    jobs: &DiagnosticsJobQueueSnapshot,
) -> Vec<DiagnosticsFeatureHealthRow> {
    // Track the configured/active ASR model so the health row stays truthful after an
    // operator swaps the ASR model (default large-v3 q5_0; tiny is only a fallback).
    let active_asr = paths.effective_asr_model_id();
    let whisper_ready = models
        .models
        .iter()
        .any(|model| model.id == active_asr && model.installed);
    let startup_blocked = startup
        .phases
        .iter()
        .any(|phase| matches!(phase.state.as_str(), "pending" | "running"));

    vec![
        DiagnosticsFeatureHealthRow {
            feature: "Startup hydration".to_string(),
            status: if startup_blocked {
                format!("loading {}%", (startup.progress_pct * 100.0).round())
            } else if startup.offline_bundle_state == "error" {
                "error".to_string()
            } else {
                "ready".to_string()
            },
            detail: startup
                .phases
                .iter()
                .find(|phase| phase.id == startup.active_phase_id.clone().unwrap_or_default())
                .map(|phase| phase.label.clone())
                .unwrap_or_else(|| startup.offline_bundle_state.clone()),
        },
        DiagnosticsFeatureHealthRow {
            feature: "Video/Instagram archivers".to_string(),
            status: if ffmpeg.installed && ytdlp.available && js_runtime.available {
                "ready".to_string()
            } else if startup_blocked {
                "loading".to_string()
            } else {
                "partial".to_string()
            },
            detail: format!(
                "FFmpeg={} / yt-dlp={} / JS runtime={}",
                if ffmpeg.installed { "ready" } else { "missing" },
                if ytdlp.available { "ready" } else { "missing" },
                if js_runtime.available {
                    "ready"
                } else {
                    "missing"
                }
            ),
        },
        DiagnosticsFeatureHealthRow {
            feature: "Localization core".to_string(),
            status: if ffmpeg.installed && whisper_ready {
                "ready".to_string()
            } else if startup_blocked {
                "loading".to_string()
            } else {
                "blocked".to_string()
            },
            detail: format!(
                "FFmpeg={} / Whisper.cpp={}",
                if ffmpeg.installed { "ready" } else { "missing" },
                if whisper_ready { "ready" } else { "missing" }
            ),
        },
        DiagnosticsFeatureHealthRow {
            feature: "Voice-preserving dubbing".to_string(),
            status: if python.venv_exists && neural.installed && voice_preserving.installed {
                "ready".to_string()
            } else if startup_blocked {
                "loading".to_string()
            } else {
                "partial".to_string()
            },
            detail: format!(
                "Python venv={} / neural pack={} / voice pack={}",
                if python.venv_exists {
                    "ready"
                } else {
                    "missing"
                },
                if neural.installed { "ready" } else { "missing" },
                if voice_preserving.installed {
                    "ready"
                } else {
                    "missing"
                }
            ),
        },
        DiagnosticsFeatureHealthRow {
            feature: "Diagnostics trace".to_string(),
            status: if trace_dir.exists {
                "ready".to_string()
            } else {
                "blocked".to_string()
            },
            detail: trace_dir.current_dir.clone(),
        },
        DiagnosticsFeatureHealthRow {
            feature: "Job engine".to_string(),
            status: if jobs.running > 0 {
                "busy".to_string()
            } else {
                "ready".to_string()
            },
            detail: format!(
                "{} queued / {} running / {} failed",
                jobs.queued, jobs.running, jobs.failed
            ),
        },
    ]
}

fn render_diagnostics_app_state_snapshot_markdown(
    snapshot: &DiagnosticsAppStateSnapshot,
) -> String {
    let mut md = String::new();
    md.push_str("# VoxVulgi app-state snapshot\n\n");
    md.push_str(&format!(
        "- Generated: `{}`\n- App: `{} {}`\n- Engine: `{}`\n\n",
        snapshot.generated_at_ms,
        snapshot.app.app_name,
        snapshot.app.app_version,
        snapshot.app.engine_version
    ));

    md.push_str("## Startup\n\n");
    md.push_str(&format!(
        "- Offline bundle: `{}`\n- Progress: `{:.0}%`\n- Active phase: `{}`\n\n",
        snapshot.startup.offline_bundle_state,
        snapshot.startup.progress_pct * 100.0,
        snapshot
            .startup
            .active_phase_id
            .clone()
            .unwrap_or_else(|| "-".to_string())
    ));

    md.push_str("## Feature health\n\n");
    for row in &snapshot.feature_health {
        md.push_str(&format!(
            "- **{}**: `{}` - {}\n",
            row.feature, row.status, row.detail
        ));
    }
    md.push('\n');

    md.push_str("## Roots\n\n");
    md.push_str(&format!(
        "- App data: `{}`\n- DB: `{}`\n- Runtime root: `{}`\n- Runtime mode: `{:?}`\n- Runtime generation: `{}`\n- Runtime manifest: `{}` / `{}`\n- Dependency fallback: `{}`\n- Download root: `{}`\n- Diagnostics trace: `{}`\n\n",
        snapshot.app.app_data_dir,
        snapshot.app.db_path,
        snapshot.app.runtime.runtime_root,
        snapshot.app.runtime.mode,
        snapshot
            .app
            .runtime
            .runtime_id
            .as_deref()
            .unwrap_or("legacy / none"),
        snapshot.app.runtime.manifest_status,
        snapshot
            .app
            .runtime
            .manifest_sha256
            .as_deref()
            .unwrap_or("-"),
        snapshot.app.runtime.fallback_policy,
        snapshot.download_roots.current_dir,
        snapshot.diagnostics_trace_dir.current_dir
    ));
    for root in &snapshot.download_roots.feature_roots {
        md.push_str(&format!("- {}: `{}`\n", root.label, root.current_dir));
    }
    md.push('\n');

    md.push_str("## Library and jobs\n\n");
    md.push_str(&format!(
        "- Library items: `{}`\n- Subtitle tracks: `{}` (`{}` translated/en)\n- Voice templates: `{}`\n- Cast packs: `{}`\n- Voice library profiles: `{}`\n- YouTube subscriptions: `{}`\n- Instagram subscriptions: `{}`\n- Jobs: total `{}`, queued `{}`, running `{}`, failed `{}`\n\n",
        snapshot.library.total_items,
        snapshot.library.subtitle_track_count,
        snapshot.library.translated_en_track_count,
        snapshot.library.voice_template_count,
        snapshot.library.voice_cast_pack_count,
        snapshot.library.voice_library_profile_count,
        snapshot.library.youtube_subscription_count,
        snapshot.library.instagram_subscription_count,
        snapshot.jobs.total,
        snapshot.jobs.queued,
        snapshot.jobs.running,
        snapshot.jobs.failed
    ));

    // WP-0270: export the same engine-owned canonical track snapshot that Jobs and the
    // read-only agent bridge consume. Do not derive these totals from recent_jobs.
    md.push_str("## Scheduler tracks\n\n");
    md.push_str("| Track | Configured budget | Effective budget | Paused | Queued | Running | Succeeded | Failed | Canceled | Total | Hold reason |\n");
    md.push_str("| --- | ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |\n");
    for track in &snapshot.jobs_tracks.tracks {
        let track_name = match track.track {
            jobs::JobTrack::YoutubeSingle => "youtube_single",
            jobs::JobTrack::YoutubeRecurring => "youtube_recurring",
            jobs::JobTrack::InstagramSingle => "instagram_single",
            jobs::JobTrack::InstagramRecurring => "instagram_recurring",
            jobs::JobTrack::TiktokSingle => "tiktok_single",
            jobs::JobTrack::TiktokRecurring => "tiktok_recurring",
            jobs::JobTrack::OtherVideo => "other_video",
            jobs::JobTrack::ImageArchive => "image_archive",
            jobs::JobTrack::Localization => "localization",
        };
        let hold_reason = track
            .hold_reason
            .as_deref()
            .unwrap_or("-")
            .replace('|', "\\|")
            .replace(['\r', '\n'], " ");
        md.push_str(&format!(
            "| `{}` | `{}` | `{}` | `{}` | `{}` | `{}` | `{}` | `{}` | `{}` | `{}` | {} |\n",
            track_name,
            track.configured_budget,
            track.effective_budget,
            track.paused,
            track.queued,
            track.running,
            track.succeeded,
            track.failed,
            track.canceled,
            track.total,
            hold_reason,
        ));
    }
    let unclassified = &snapshot.jobs_tracks.unclassified;
    md.push_str(&format!(
        "| `unclassified` | `-` | `-` | `-` | `{}` | `{}` | `{}` | `{}` | `{}` | `{}` | legacy rows awaiting track repair |\n\n",
        unclassified.queued,
        unclassified.running,
        unclassified.succeeded,
        unclassified.failed,
        unclassified.canceled,
        unclassified.total,
    ));
    let gate = &snapshot.jobs_tracks.youtube_gate;
    let gate_hold_reason = gate
        .hold_reason
        .as_deref()
        .unwrap_or("-")
        .replace('|', "\\|")
        .replace(['\r', '\n'], " ");
    md.push_str("### Shared YouTube start gate\n\n");
    md.push_str(&format!(
        "- State: `{}`\n- Next eligible start: `{}`\n- Hold reason: `{}`\n\n",
        gate.state,
        gate.next_eligible_at_ms
            .map(|value| value.to_string())
            .unwrap_or_else(|| "-".to_string()),
        gate_hold_reason,
    ));

    if !snapshot.jobs.recent_failures.is_empty() {
        md.push_str("## Recent failures\n\n");
        for failure in &snapshot.jobs.recent_failures {
            md.push_str(&format!(
                "- `{}` / `{}` / item `{}`\n  - {}\n",
                failure.id,
                failure.job_type,
                failure.item_id.clone().unwrap_or_else(|| "-".to_string()),
                failure.error
            ));
        }
        md.push('\n');
    }

    md
}

fn write_diagnostics_app_state_snapshot_exports(
    snapshot: &DiagnosticsAppStateSnapshot,
    out_path: &std::path::Path,
) -> Result<DiagnosticsAppStateSnapshotExport, String> {
    let mut json_path = out_path.to_path_buf();
    let has_json_extension = json_path
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.eq_ignore_ascii_case("json"))
        .unwrap_or(false);
    if !has_json_extension {
        json_path.set_extension("json");
    }
    if let Some(parent) = json_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            format!(
                "failed to create snapshot export dir {}: {e}",
                parent.to_string_lossy()
            )
        })?;
    }
    let markdown_path = json_path.with_extension("md");
    let json_bytes = serde_json::to_vec_pretty(snapshot).map_err(|e| e.to_string())?;
    let mut json_payload = json_bytes;
    json_payload.push(b'\n');
    std::fs::write(&json_path, &json_payload).map_err(|e| {
        format!(
            "failed to write snapshot json {}: {e}",
            json_path.to_string_lossy()
        )
    })?;
    let markdown = render_diagnostics_app_state_snapshot_markdown(snapshot);
    std::fs::write(&markdown_path, markdown.as_bytes()).map_err(|e| {
        format!(
            "failed to write snapshot markdown {}: {e}",
            markdown_path.to_string_lossy()
        )
    })?;
    let markdown_bytes = std::fs::metadata(&markdown_path)
        .map(|meta| meta.len())
        .unwrap_or(markdown.len() as u64);
    Ok(DiagnosticsAppStateSnapshotExport {
        generated_at_ms: snapshot.generated_at_ms,
        json_path: json_path.to_string_lossy().to_string(),
        markdown_path: markdown_path.to_string_lossy().to_string(),
        json_bytes: json_payload.len() as u64,
        markdown_bytes,
    })
}

fn startup_status_from_tracker(startup: &StartupTracker) -> StartupStatus {
    StartupStatus {
        revision: startup.revision,
        updated_at_ms: startup.updated_at_ms,
        offline_bundle_state: startup.offline_bundle_state.clone(),
        offline_bundle_started_at_ms: startup.offline_bundle_started_at_ms,
        offline_bundle_finished_at_ms: startup.offline_bundle_finished_at_ms,
        offline_bundle_error: startup.offline_bundle_error.clone(),
        progress_pct: startup.progress_pct,
        active_phase_id: startup.active_phase_id.clone(),
        phases: startup.phases.clone(),
        hydration: startup.hydration.clone(),
    }
}

fn current_startup_status(state: &AppState) -> Result<StartupStatus, String> {
    let startup = state
        .startup
        .lock()
        .map_err(|_| "startup status lock poisoned".to_string())?;
    Ok(startup_status_from_tracker(&startup))
}

#[tauri::command]
fn diagnostics_info(app: tauri::AppHandle, state: State<'_, AppState>) -> DiagnosticsInfo {
    let package = app.package_info();
    DiagnosticsInfo {
        app_data_dir: state.paths.base_dir.to_string_lossy().to_string(),
        runtime: state.paths.runtime_provenance(),
        // The database is the SurrealDB store folder.
        db_path: state.paths.base_dir.join("surrealkv").to_string_lossy().to_string(),
        app_name: package.name.to_string(),
        app_version: package.version.to_string(),
        engine_version: diagnostics::engine_version().to_string(),
    }
}

fn localization_job_type_label(job_type: &str) -> &'static str {
    match job_type {
        "import_local" => "Import local media",
        "asr_local" => "Speech recognition",
        "translate_local" => "Translate to English",
        "diarize_local_v1" => "Label speakers",
        "dub_voice_preserving_v1" => "Dub speech generation",
        "tts_preview_pyttsx3_v1" | "tts_neural_local_v1" => "TTS preview",
        "mix_dub_preview_v1" => "Mix dub",
        "mux_dub_preview_v1" => "Mux preview",
        "export_pack_v1" => "Export pack",
        "qc_report_v1" => "QC report",
        _ => "Localization job",
    }
}

fn job_status_label(status: &jobs::JobStatus) -> &'static str {
    match status {
        jobs::JobStatus::Queued => "queued",
        jobs::JobStatus::Running => "running",
        jobs::JobStatus::Succeeded => "succeeded",
        jobs::JobStatus::Failed => "failed",
        jobs::JobStatus::Canceled => "canceled",
    }
}

fn is_english_lang_tag(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "en" | "eng" | "en-us" | "en-gb"
    )
}

#[derive(Debug, Default)]
struct TrackAvailabilitySummary {
    track_count: usize,
    usable_segment_count: usize,
    speaker_count: usize,
    latest_track_path: Option<String>,
}

fn summarize_tracks_for_outputs_with(
    tracks: &[subtitle_tracks::SubtitleTrackRow],
    include: impl Fn(&subtitle_tracks::SubtitleTrackRow) -> bool,
    resolve: impl Fn(&str) -> Option<std::path::PathBuf>,
) -> TrackAvailabilitySummary {
    let mut summary = TrackAvailabilitySummary::default();
    let mut latest_version = i64::MIN;
    let mut speakers = std::collections::BTreeSet::<String>::new();

    for track in tracks.iter().filter(|track| include(track)) {
        summary.track_count += 1;
        if track.version >= latest_version {
            latest_version = track.version;
            summary.latest_track_path = Some(track.path.clone());
        }
        if let Some(doc) = resolve(&track.path)
            .and_then(|path| subtitle_tracks::load_document_from_path(&path).ok()) {
            summary.usable_segment_count += subtitles::usable_segment_count(&doc);
            for speaker in doc
                .segments
                .iter()
                .filter_map(|segment| segment.speaker.as_deref())
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                speakers.insert(speaker.to_string());
            }
        }
    }

    summary.speaker_count = speakers.len();
    summary
}

fn latest_mix_job_used_source_audio_fallback(jobs: &[jobs::JobRow]) -> bool {
    let latest_mix = jobs
        .iter()
        .filter(|job| {
            job.job_type == "mix_dub_preview_v1" && matches!(job.status, jobs::JobStatus::Succeeded)
        })
        .max_by_key(|job| job.finished_at_ms.unwrap_or(job.created_at_ms));
    let Some(job) = latest_mix else {
        return false;
    };
    let log_path = job.logs_path.trim();
    if log_path.is_empty() {
        return false;
    }
    std::fs::read_to_string(log_path)
        .map(|text| text.contains("source_audio_fallback"))
        .unwrap_or(false)
}

#[allow(clippy::too_many_arguments)]
fn localization_terminal_outcome(
    jobs: &[jobs::JobRow],
    source: &TrackAvailabilitySummary,
    translated_en: &TrackAvailabilitySummary,
    mix_exists: bool,
    source_audio_fallback_mix: bool,
    mux_mp4_path: &std::path::Path,
    mux_mp4_exists: bool,
    mux_mkv_path: &std::path::Path,
    mux_mkv_exists: bool,
    export_pack_path: &std::path::Path,
    export_pack_exists: bool,
    derived_item_dir: &std::path::Path,
) -> (
    String,
    String,
    String,
    Option<String>,
    Option<f32>,
    Option<String>,
    Option<String>,
    bool,
) {
    let active = jobs.iter().find(|job| {
        matches!(
            job.status,
            jobs::JobStatus::Running | jobs::JobStatus::Queued
        )
    });
    if let Some(job) = active {
        let label = localization_job_type_label(&job.job_type).to_string();
        let status = job_status_label(&job.status);
        return (
            "running".to_string(),
            format!(
                "{} {}%",
                label,
                ((job.progress).clamp(0.0, 1.0) * 100.0).round() as i64
            ),
            format!(
                "{label} is {status}. Working folder: {}",
                derived_item_dir.to_string_lossy()
            ),
            Some(label),
            Some(job.progress.clamp(0.0, 1.0)),
            None,
            None,
            false,
        );
    }

    if source_audio_fallback_mix && (mix_exists || mux_mp4_exists || mux_mkv_exists) {
        return (
            "dub_needs_separation".to_string(),
            "Needs clean background separation".to_string(),
            "The existing dub preview was mixed over the original source audio. Run source separation so the English dub is mixed over a clean background instead of the Korean voice track.".to_string(),
            Some("Separate background".to_string()),
            None,
            None,
            None,
            false,
        );
    }

    let deliverable = if export_pack_exists {
        Some(("Export pack ready", export_pack_path))
    } else if mux_mkv_exists {
        Some(("Preview MKV ready", mux_mkv_path))
    } else if mux_mp4_exists {
        // Historical compatibility only. New mux jobs and exports are MKV-only.
        Some(("Legacy preview MP4 ready", mux_mp4_path))
    } else {
        None
    };
    if let Some((summary, path)) = deliverable {
        return (
            if export_pack_exists {
                "export_ready"
            } else {
                "preview_ready"
            }
            .to_string(),
            summary.to_string(),
            path.to_string_lossy().to_string(),
            Some(summary.to_string()),
            Some(1.0),
            None,
            Some(path.to_string_lossy().to_string()),
            true,
        );
    }

    let failed = jobs
        .iter()
        .find(|job| matches!(job.status, jobs::JobStatus::Failed));
    if let Some(job) = failed {
        let label = localization_job_type_label(&job.job_type).to_string();
        let detail = job
            .error
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "No error detail recorded.".to_string());
        return (
            "failed".to_string(),
            format!("Failed before deliverable: {label}"),
            detail.clone(),
            Some(label),
            None,
            Some(detail),
            None,
            false,
        );
    }

    if mix_exists {
        return (
            "dub_audio_ready".to_string(),
            "Dub audio ready".to_string(),
            "Dub mix exists, but no muxed preview video or export pack exists yet.".to_string(),
            Some("Mix dub".to_string()),
            Some(1.0),
            None,
            None,
            false,
        );
    }
    if translated_en.usable_segment_count > 0 && translated_en.speaker_count > 0 {
        return (
            "speaker_labels_ready".to_string(),
            "Translation and speaker labels ready".to_string(),
            format!(
                "{} usable English segment(s), {} speaker label(s). No dub preview deliverable exists yet.",
                translated_en.usable_segment_count, translated_en.speaker_count
            ),
            Some("Label speakers".to_string()),
            Some(1.0),
            None,
            None,
            false,
        );
    }
    if translated_en.usable_segment_count > 0 {
        return (
            "translation_ready".to_string(),
            "Translation ready".to_string(),
            format!(
                "{} usable English segment(s). Speaker labeling and dub stages have not produced a preview yet.",
                translated_en.usable_segment_count
            ),
            Some("Translate to English".to_string()),
            Some(1.0),
            None,
            None,
            false,
        );
    }
    if source.usable_segment_count > 0 {
        return (
            "captions_ready".to_string(),
            "Captions ready".to_string(),
            format!(
                "{} usable source caption segment(s). Translation has not produced English deliverables yet.",
                source.usable_segment_count
            ),
            Some("Speech recognition".to_string()),
            Some(1.0),
            None,
            None,
            false,
        );
    }

    (
        "imported_only".to_string(),
        "Imported only".to_string(),
        format!(
            "The source is in the Localization workspace. No caption, translation, preview, or export artifact exists yet. Working folder: {}",
            derived_item_dir.to_string_lossy()
        ),
        Some("Ready to start".to_string()),
        None,
        None,
        None,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_localization_home_outputs_from_records(
    paths: &AppPaths,
    item_id: &str,
    tracks: &[subtitle_tracks::SubtitleTrackRow],
    item_jobs: &[jobs::JobRow],
    source_media: Option<std::path::PathBuf>,
    mux_mkv_path: std::path::PathBuf,
    native_mix: Option<&voxvulgi_engine::surreal_desktop_dub::DesktopDubMixOutput>,
    native_export: Option<&voxvulgi_engine::surreal_desktop_dub::DesktopDubExportOutput>,
    isolated: bool,
) -> ItemOutputs {
    let item_dir = paths.derived_item_dir(item_id);
    let dub_preview_dir = item_dir.join("dub_preview");
    let mix_path = match native_mix {
        Some(mix) => mix.validated_path(paths, item_id).unwrap_or_default(),
        None => dub_preview_dir.join("mix_dub_preview_v1.wav"),
    };
    let mux_mp4_path = dub_preview_dir.join("mux_dub_preview_v1.mp4");
    let export_pack_path = match native_export {
        Some(pack) => pack.validated_path(paths, item_id).unwrap_or_default(),
        None => item_dir.join("exports").join("export_pack_v1.zip"),
    };
    let resolve = |path: &str| {
        if isolated {
            voxvulgi_engine::surreal_desktop_localization::localization_profile_file(paths, path).ok()
        } else {
            Some(std::path::PathBuf::from(path))
        }
    };
    let source_summary = summarize_tracks_for_outputs_with(tracks, |track| track.kind == "source", &resolve);
    let translated_en_summary = summarize_tracks_for_outputs_with(tracks, |track| {
        track.kind == "translated" && is_english_lang_tag(&track.lang)
    }, &resolve);
    let item_jobs = item_jobs.iter().take(80).cloned().map(|mut job| {
        if isolated && resolve(&job.logs_path).is_none() {
            job.logs_path.clear();
        }
        job
    }).collect::<Vec<_>>();
    let exists = |path: &std::path::Path| {
        if isolated { resolve(&path.to_string_lossy()).is_some() } else { path.exists() }
    };
    let mix_exists = exists(&mix_path);
    let mux_mp4_exists = exists(&mux_mp4_path);
    let mux_mkv_exists = exists(&mux_mkv_path);
    let export_pack_exists = exists(&export_pack_path);
    let source_audio_fallback_mix = native_mix
        .map(|mix| mix.used_source_audio_fallback)
        .unwrap_or_else(|| latest_mix_job_used_source_audio_fallback(&item_jobs));
    let (
        terminal_state,
        terminal_summary,
        terminal_detail,
        terminal_stage_label,
        terminal_progress,
        terminal_error,
        deliverable_path,
        deliverable_exists,
    ) = localization_terminal_outcome(
        &item_jobs,
        &source_summary,
        &translated_en_summary,
        mix_exists,
        source_audio_fallback_mix,
        &mux_mp4_path,
        mux_mp4_exists,
        &mux_mkv_path,
        mux_mkv_exists,
        &export_pack_path,
        export_pack_exists,
        &item_dir,
    );

    ItemOutputs {
        item_id: item_id.to_string(),
        source_media_path: source_media
            .as_ref()
            .map(|path| path.to_string_lossy().to_string())
            .unwrap_or_default(),
        source_media_exists: source_media.as_ref().is_some_and(|path| {
            if isolated { exists(path) } else { path.is_file() }
        }),
        derived_item_dir: item_dir.to_string_lossy().to_string(),
        dub_preview_dir: dub_preview_dir.to_string_lossy().to_string(),
        source_track_count: source_summary.track_count,
        source_usable_segment_count: source_summary.usable_segment_count,
        latest_source_track_path: source_summary.latest_track_path,
        translated_en_track_count: translated_en_summary.track_count,
        translated_en_usable_segment_count: translated_en_summary.usable_segment_count,
        translated_en_speaker_count: translated_en_summary.speaker_count,
        latest_translated_en_track_path: translated_en_summary.latest_track_path,
        mix_dub_preview_v1_wav_path: mix_path.to_string_lossy().to_string(),
        mix_dub_preview_v1_wav_exists: mix_exists,
        mux_dub_preview_v1_mp4_path: mux_mp4_path.to_string_lossy().to_string(),
        mux_dub_preview_v1_mp4_exists: mux_mp4_exists,
        mux_dub_preview_v1_mkv_path: mux_mkv_path.to_string_lossy().to_string(),
        mux_dub_preview_v1_mkv_exists: mux_mkv_exists,
        export_pack_v1_zip_path: export_pack_path.to_string_lossy().to_string(),
        export_pack_v1_zip_exists: export_pack_exists,
        terminal_state,
        terminal_summary,
        terminal_detail,
        terminal_stage_label,
        terminal_progress,
        terminal_error,
        deliverable_path,
        deliverable_exists,
        recent_jobs: item_jobs.iter().take(40).cloned().collect(),
    }
}

fn validate_media_asset_candidate(
    paths: &AppPaths,
    item_id: &str,
    source_media_path: &str,
    candidate_path: &str,
) -> Result<std::path::PathBuf, String> {
    let item_id = item_id.trim();
    if item_id.is_empty()
        || !item_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("invalid localization item id for media preview".to_string());
    }
    let candidate = std::path::Path::new(candidate_path.trim());
    if candidate_path.trim().is_empty() || !candidate.is_file() {
        return Err("media preview path is not an existing file".to_string());
    }
    let canonical_candidate = std::fs::canonicalize(candidate).map_err(|error| {
        format!(
            "failed to resolve media preview path {}: {error}",
            candidate.to_string_lossy()
        )
    })?;

    let source_allowed = std::fs::canonicalize(source_media_path.trim())
        .map(|source| source == canonical_candidate)
        .unwrap_or(false);
    let derived_allowed = std::fs::canonicalize(paths.derived_item_dir(item_id))
        .map(|derived_root| canonical_candidate.starts_with(derived_root))
        .unwrap_or(false);
    if !source_allowed && !derived_allowed {
        return Err(
            "media preview path is outside the item's source and derived-output roots".to_string(),
        );
    }
    Ok(canonical_candidate)
}

fn normalize_variant_label(raw: Option<&str>) -> Option<String> {
    let value = raw?.trim();
    if value.is_empty() {
        return None;
    }
    let mut out = String::new();
    let mut prev_underscore = false;
    for ch in value.chars() {
        let mapped = if ch.is_ascii_alphanumeric() {
            ch.to_ascii_lowercase()
        } else {
            '_'
        };
        if mapped == '_' {
            if prev_underscore {
                continue;
            }
            prev_underscore = true;
        } else {
            prev_underscore = false;
        }
        out.push(mapped);
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn load_artifact_voice_clone_meta(
    kind: &ArtifactKind,
    path: &std::path::Path,
) -> Option<ArtifactVoiceCloneMeta> {
    if !matches!(kind, ArtifactKind::TtsManifest) || !path.exists() {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice::<ArtifactVoiceCloneMeta>(&bytes).ok()
}

#[tauri::command]
async fn diagnostics_storage_breakdown(
    state: State<'_, AppState>,
) -> Result<diagnostics::StorageBreakdown, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || diagnostics::storage_breakdown(&paths))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn diagnostics_clear_cache(
    state: State<'_, AppState>,
) -> Result<diagnostics::CacheClearSummary, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || diagnostics::clear_cache(&paths))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn diagnostics_thumbnail_cache_status(
    state: State<'_, AppState>,
) -> Result<library::ThumbnailCacheStatus, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || library::thumbnail_cache_status(&paths))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn diagnostics_thumbnail_cache_clear(
    state: State<'_, AppState>,
) -> Result<library::ThumbnailCacheClearSummary, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || library::clear_thumbnail_cache(&paths))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn diagnostics_generate_licensing_report(
    state: State<'_, AppState>,
) -> Result<diagnostics::LicensingReportResult, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || diagnostics::generate_licensing_report(&paths))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn jobs_log_retention_policy() -> jobs::JobLogRetentionPolicy {
    jobs::job_log_retention_policy()
}

#[tauri::command]
async fn jobs_prune_logs(state: State<'_, AppState>) -> Result<(), String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || jobs::prune_job_logs_now(&paths))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn window_minimize(window: tauri::Window) -> Result<(), String> {
    window.minimize().map_err(|e| e.to_string())
}

#[tauri::command]
fn window_toggle_maximize(window: tauri::Window) -> Result<(), String> {
    let is_maximized = window.is_maximized().map_err(|e| e.to_string())?;
    if is_maximized {
        window.unmaximize().map_err(|e| e.to_string())
    } else {
        window.maximize().map_err(|e| e.to_string())
    }
}

fn request_desktop_exit(app: &tauri::AppHandle, restart: bool) {
    static EXIT_REQUESTED: AtomicBool = AtomicBool::new(false);
    if EXIT_REQUESTED.swap(true, Ordering::AcqRel) {
        return;
    }
    if restart {
        app.request_restart();
    } else {
        app.exit(0);
    }
}

#[tauri::command]
fn window_close(app: tauri::AppHandle) {
    request_desktop_exit(&app, false);
}

#[tauri::command]
fn window_restart(app: tauri::AppHandle) {
    request_desktop_exit(&app, true);
}

#[tauri::command]
fn window_start_drag(window: tauri::Window) -> Result<(), String> {
    window.start_dragging().map_err(|e| e.to_string())
}

fn parse_window_resize_direction(direction: &str) -> Result<TauriResizeDirection, String> {
    match direction {
        "East" => Ok(TauriResizeDirection::East),
        "North" => Ok(TauriResizeDirection::North),
        "NorthEast" => Ok(TauriResizeDirection::NorthEast),
        "NorthWest" => Ok(TauriResizeDirection::NorthWest),
        "South" => Ok(TauriResizeDirection::South),
        "SouthEast" => Ok(TauriResizeDirection::SouthEast),
        "SouthWest" => Ok(TauriResizeDirection::SouthWest),
        "West" => Ok(TauriResizeDirection::West),
        _ => Err(format!("unsupported resize direction: {direction}")),
    }
}

#[tauri::command]
fn window_start_resize_drag(window: tauri::Window, direction: String) -> Result<(), String> {
    let direction = parse_window_resize_direction(&direction)?;
    window
        .start_resize_dragging(direction)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn startup_status(state: State<'_, AppState>) -> Result<StartupStatus, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "startup_status");
    current_startup_status(&state)
}

// WP-0221: expose the agent-bridge port to the frontend so the freeze-detector
// Worker can POST `/agent/freeze_event` directly (bypassing Tauri IPC, which
// routes through the WebView main thread we are trying to observe).
#[tauri::command]
fn agent_bridge_port() -> Option<u16> {
    AGENT_BRIDGE_PORT.get().copied()
}

// WP-0221: in-app trigger for the freeze-report dump (the same one
// `POST /agent/freeze_dump` produces). Useful when the app is still
// responsive enough to click; for unresponsive states use `vvfreeze.cmd`
// at the repo root, which hits the agent bridge on its own thread.
#[tauri::command]
fn agent_freeze_dump_now(note: Option<String>) -> Result<serde_json::Value, String> {
    let body = serde_json::json!({ "limit": 1000, "note": note }).to_string();
    let (status, response) = agent_handle_freeze_dump(&body);
    if !status.starts_with("200") {
        return Err(response);
    }
    serde_json::from_str(&response).map_err(|e| e.to_string())
}

#[tauri::command]
async fn downloads_dir_set(
    state: State<'_, AppState>,
    path: String,
    create_if_missing: bool,
) -> Result<DownloadDirStatus, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut dir = std::path::PathBuf::from(path.trim());
        if dir.as_os_str().is_empty() {
            return Err("folder path is empty".to_string());
        }
        if !dir.is_absolute() {
            dir = std::env::current_dir()
                .map_err(|e| e.to_string())?
                .join(dir);
        }

        if create_if_missing {
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        }
        if !dir.exists() {
            return Err(format!("folder does not exist: {}", dir.to_string_lossy()));
        }
        if !dir.is_dir() {
            return Err(format!("path is not a folder: {}", dir.to_string_lossy()));
        }

        let normalized = dir.canonicalize().unwrap_or(dir);
        ensure_media_output_layout(&normalized)?;
        paths
            .set_download_dir_override(&normalized)
            .map_err(|e| e.to_string())?;
        build_download_dir_status(&paths)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn downloads_dir_use_default(
    state: State<'_, AppState>,
    create_if_missing: bool,
) -> Result<DownloadDirStatus, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let default_dir = paths.default_download_dir();
        if create_if_missing {
            std::fs::create_dir_all(&default_dir).map_err(|e| e.to_string())?;
        }
        if !default_dir.exists() {
            return Err(format!(
                "default folder does not exist: {}",
                default_dir.to_string_lossy()
            ));
        }
        if !default_dir.is_dir() {
            return Err(format!(
                "default path is not a folder: {}",
                default_dir.to_string_lossy()
            ));
        }
        ensure_media_output_layout(&default_dir)?;

        paths
            .clear_download_dir_override()
            .map_err(|e| e.to_string())?;
        build_download_dir_status(&paths)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn downloads_feature_root_set(
    state: State<'_, AppState>,
    feature: String,
    path: String,
    create_if_missing: bool,
) -> Result<DownloadDirStatus, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let feature = feature.trim().to_string();
        if feature.is_empty() {
            return Err("feature is empty".to_string());
        }

        let mut dir = std::path::PathBuf::from(path.trim());
        if dir.as_os_str().is_empty() {
            return Err("folder path is empty".to_string());
        }
        if !dir.is_absolute() {
            dir = std::env::current_dir()
                .map_err(|e| e.to_string())?
                .join(dir);
        }

        if create_if_missing {
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        }
        if !dir.exists() {
            return Err(format!("folder does not exist: {}", dir.to_string_lossy()));
        }
        if !dir.is_dir() {
            return Err(format!("path is not a folder: {}", dir.to_string_lossy()));
        }

        let normalized = dir.canonicalize().unwrap_or(dir);
        let normalized = normalized.to_string_lossy().to_string();
        config::update_feature_storage_roots_config(&paths, |roots| {
            set_feature_root_override(roots, &feature, Some(normalized.clone()))
                .map_err(voxvulgi_engine::EngineError::InstallFailed)
        })
        .map_err(|e| e.to_string())?;
        build_download_dir_status(&paths)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn downloads_feature_root_use_default(
    state: State<'_, AppState>,
    feature: String,
    create_if_missing: bool,
) -> Result<DownloadDirStatus, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let feature = feature.trim().to_string();
        if feature.is_empty() {
            return Err("feature is empty".to_string());
        }
        config::update_feature_storage_roots_config(&paths, |roots| {
            set_feature_root_override(roots, &feature, None)
                .map_err(voxvulgi_engine::EngineError::InstallFailed)
        })
        .map_err(|e| e.to_string())?;

        if create_if_missing {
            let status = build_download_dir_status(&paths)?;
            let target = status
                .feature_roots
                .into_iter()
                .find(|root| root.key == feature)
                .ok_or_else(|| format!("unknown storage feature: {feature}"))?;
            let dir = std::path::PathBuf::from(target.current_dir);
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        }

        build_download_dir_status(&paths)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
fn diagnostics_trace_dir_status(
    state: State<'_, AppState>,
) -> Result<DiagnosticsTraceDirStatus, String> {
    build_diagnostics_trace_dir_status(&state.paths)
}

#[tauri::command]
fn diagnostics_capture_status(
    state: State<'_, AppState>,
) -> Result<DiagnosticsCaptureStatus, String> {
    let _write_guard = DIAGNOSTICS_TRACE_WRITE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| "diagnostics trace write lock is poisoned".to_string())?;
    let mut status = load_diagnostics_capture_state(&state.paths);
    let now = now_epoch_ms_i64();
    if status.expires_at_ms.is_some_and(|expires| expires <= now) {
        let _ = finalize_diagnostics_incident_manifest(&status, "completed_expired");
        status = DiagnosticsCaptureStatus::default();
        persist_diagnostics_capture_state(&state.paths, &status)?;
        *diagnostics_capture_state()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = status.clone();
    }
    status.trace_bytes = diagnostics_trace_file_path(&state.paths)
        .ok()
        .and_then(|path| std::fs::metadata(path).ok())
        .map(|meta| meta.len())
        .unwrap_or(0);
    status.dropped_events = DIAGNOSTICS_TRACE_DROPPED_TOTAL.load(Ordering::Relaxed);
    Ok(status)
}

#[tauri::command]
fn diagnostics_capture_arm(
    state: State<'_, AppState>,
    trigger: String,
) -> Result<DiagnosticsCaptureStatus, String> {
    let _write_guard = DIAGNOSTICS_TRACE_WRITE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| "diagnostics trace write lock is poisoned".to_string())?;
    let trigger = trigger.trim();
    if !matches!(trigger, "panel_switch" | "job_start") {
        return Err("capture trigger must be panel_switch or job_start".to_string());
    }
    let now = now_epoch_ms_i64();
    let incident_id = diagnostics_unique_id("incident");
    let status = DiagnosticsCaptureStatus {
        mode: "normal".to_string(),
        armed_trigger: Some(trigger.to_string()),
        incident_id: Some(incident_id),
        armed_at_ms: Some(now),
        started_at_ms: None,
        expires_at_ms: Some(now + DIAGNOSTICS_INCIDENT_DURATION_MS),
        max_trace_bytes: DIAGNOSTICS_TRACE_INCIDENT_MAX_BYTES,
        trace_bytes: diagnostics_trace_file_path(&state.paths)
            .ok()
            .and_then(|path| std::fs::metadata(path).ok())
            .map(|meta| meta.len())
            .unwrap_or(0),
        dropped_events: DIAGNOSTICS_TRACE_DROPPED_TOTAL.load(Ordering::Relaxed),
        artifact_dir: None,
        root_span_id: None,
        active_panel_span_id: None,
    };
    persist_diagnostics_capture_state(&state.paths, &status)?;
    *diagnostics_capture_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = status.clone();
    append_diagnostics_trace_row_best_effort(
        &state.paths,
        "diagnostics_capture_armed",
        serde_json::json!({
            "trigger": trigger,
            "incident_id": status.incident_id,
            "expires_at_ms": status.expires_at_ms,
        }),
        "info",
    );
    Ok(status)
}

#[tauri::command]
fn diagnostics_capture_disarm(
    state: State<'_, AppState>,
) -> Result<DiagnosticsCaptureStatus, String> {
    let _write_guard = DIAGNOSTICS_TRACE_WRITE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| "diagnostics trace write lock is poisoned".to_string())?;
    let previous = load_diagnostics_capture_state(&state.paths);
    let _ = finalize_diagnostics_incident_manifest(&previous, "completed_disarmed");
    let status = DiagnosticsCaptureStatus::default();
    persist_diagnostics_capture_state(&state.paths, &status)?;
    *diagnostics_capture_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = status.clone();
    append_diagnostics_trace_row_best_effort(
        &state.paths,
        "diagnostics_capture_disarmed",
        serde_json::json!({ "incident_id": previous.incident_id }),
        "info",
    );
    Ok(status)
}

#[tauri::command]
fn diagnostics_trace_dir_set(
    state: State<'_, AppState>,
    path: String,
    create_if_missing: bool,
) -> Result<DiagnosticsTraceDirStatus, String> {
    let _write_guard = DIAGNOSTICS_TRACE_WRITE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| "diagnostics trace write lock is poisoned".to_string())?;
    ensure_diagnostics_trace_mutation_allowed(&state.paths)?;
    let mut dir = std::path::PathBuf::from(path.trim());
    if dir.as_os_str().is_empty() {
        return Err("folder path is empty".to_string());
    }
    if !dir.is_absolute() {
        dir = std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join(dir);
    }

    if create_if_missing {
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    }
    if !dir.exists() {
        return Err(format!("folder does not exist: {}", dir.to_string_lossy()));
    }
    if !dir.is_dir() {
        return Err(format!("path is not a folder: {}", dir.to_string_lossy()));
    }

    let normalized = dir.canonicalize().unwrap_or(dir);
    state
        .paths
        .set_diagnostics_trace_dir_override(&normalized)
        .map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&normalized).map_err(|e| e.to_string())?;
    build_diagnostics_trace_dir_status(&state.paths)
}

#[tauri::command]
fn diagnostics_trace_dir_use_default(
    state: State<'_, AppState>,
    create_if_missing: bool,
) -> Result<DiagnosticsTraceDirStatus, String> {
    let _write_guard = DIAGNOSTICS_TRACE_WRITE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| "diagnostics trace write lock is poisoned".to_string())?;
    ensure_diagnostics_trace_mutation_allowed(&state.paths)?;
    let default_dir = state.paths.default_diagnostics_trace_dir();
    if create_if_missing {
        std::fs::create_dir_all(&default_dir).map_err(|e| e.to_string())?;
    }
    if !default_dir.exists() {
        return Err(format!(
            "default folder does not exist: {}",
            default_dir.to_string_lossy()
        ));
    }
    if !default_dir.is_dir() {
        return Err(format!(
            "default path is not a folder: {}",
            default_dir.to_string_lossy()
        ));
    }
    state
        .paths
        .clear_diagnostics_trace_dir_override()
        .map_err(|e| e.to_string())?;
    build_diagnostics_trace_dir_status(&state.paths)
}

#[tauri::command]
async fn diagnostics_trace_clear(
    state: State<'_, AppState>,
) -> Result<DiagnosticsTraceClearSummary, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _write_guard = DIAGNOSTICS_TRACE_WRITE_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .map_err(|_| "diagnostics trace write lock is poisoned".to_string())?;
        ensure_diagnostics_trace_mutation_allowed(&paths)?;
        let dir = paths
            .effective_diagnostics_trace_dir()
            .map_err(|e| e.to_string())?;
        // Clearing removes every entry: never let a misplaced override reach app data.
        if ["surrealkv", "sqlite_backup", "db", "config"].iter().any(|name| dir.join(name).exists()) || surreal_desktop_mode::agent_seats::holds_seat_files(&dir) {
            return Err("The diagnostics trace folder contains app data; choose a dedicated folder before clearing".to_string());
        }
        clear_dir_entries_with_bytes(&dir)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn diagnostics_trace_write_event(
    state: State<'_, AppState>,
    event: String,
    details: Option<serde_json::Value>,
    level: Option<String>,
) -> Result<DiagnosticsTraceEnqueueReceipt, String> {
    let event = event.trim().to_string();
    if event.is_empty() {
        return Err("event is empty".to_string());
    }

    let mut details = details.unwrap_or(serde_json::Value::Null);
    if event == "main_thread_alive" {
        enrich_heartbeat_ingress(&event, &mut details);
    }
    let wait_for_persistence = matches!(
        event.as_str(),
        "main_thread_alive" | "heartbeat_source_acknowledged"
    );
    Ok(append_diagnostics_trace_row_with_ack(
        &state.paths,
        &event,
        details,
        level.as_deref().unwrap_or("info"),
        wait_for_persistence,
    ))
}

#[derive(serde::Serialize)]
struct DiagnosticsFreezeSelfTestReceipt {
    skew_test_armed: bool,
    already_pending: bool,
    injected_delay_ms: u64,
}

#[tauri::command]
fn diagnostics_freeze_self_test_arm(
    state: State<'_, AppState>,
) -> DiagnosticsFreezeSelfTestReceipt {
    let _timer = InvokeTimer::start(state.paths.clone(), "diagnostics_freeze_self_test_arm");
    let already_pending = DIAGNOSTICS_SKEW_SELF_TEST_REQUESTED.swap(true, Ordering::SeqCst);
    DiagnosticsFreezeSelfTestReceipt {
        skew_test_armed: true,
        already_pending,
        injected_delay_ms: SKEW_SELF_TEST_DELAY_MS,
    }
}

#[tauri::command]
async fn diagnostics_trace_recent(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> Result<Vec<DiagnosticsTraceEntry>, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        read_recent_diagnostics_trace_entries(&paths, limit.unwrap_or(120).clamp(1, 1000))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn config_batch_on_import_set(
    state: State<'_, AppState>,
    rules: config::BatchOnImportRules,
) -> Result<config::BatchOnImportRules, String> {
    config::save_batch_on_import_rules(&state.paths, &rules).map_err(|e| e.to_string())?;
    Ok(rules)
}

#[tauri::command]
fn localization_pipeline_preset_apply(
    state: State<'_, AppState>,
    preset_id: String,
    item_id: Option<String>,
) -> Result<config::LocalizationPipelinePreset, String> {
    let preset = config::localization_pipeline_preset_by_id(&state.paths, &preset_id)
        .map_err(|e| e.to_string())?;
    if let Some(item_id) = item_id.as_deref() {
        let style = match preset.translation_style.as_str() {
            "formal" => translate::TranslationStyle::Formal,
            "informal" => translate::TranslationStyle::Informal,
            "custom" => translate::TranslationStyle::Custom,
            _ => translate::TranslationStyle::Neutral,
        };
        let honorific_mode = match preset.honorific_mode.as_str() {
            "translate" => translate::HonorificMode::Translate,
            "drop" => translate::HonorificMode::Drop,
            _ => translate::HonorificMode::Preserve,
        };
        translate::translation_style_save(
            &state.paths,
            item_id,
            translate::TranslationStyleSettings {
                schema_version: 1,
                style,
                honorific_mode,
                custom_instruction: preset.custom_translation_instruction.clone(),
            },
        )
        .map_err(|e| e.to_string())?;
        config::apply_localization_pipeline_preset_to_item(&state.paths, item_id, preset.clone())
            .map_err(|e| e.to_string())?;
    }
    config::save_batch_on_import_rules(&state.paths, &preset.batch_rules)
        .map_err(|e| e.to_string())?;
    Ok(preset)
}

#[tauri::command]
fn root_rebind_status(
    state: State<'_, AppState>,
    receipt_id: Option<String>,
) -> Result<Vec<root_rebind::RootRebindReceipt>, String> {
    if let Some(receipt_id) = receipt_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return root_rebind::root_rebind_receipt_status(&state.paths, receipt_id)
            .map(|receipt| vec![receipt])
            .map_err(|error| error.to_string());
    }
    root_rebind::list_root_rebind_receipts(&state.paths).map_err(|error| error.to_string())
}

#[tauri::command]
fn root_rebind_task_status(
    task_id: String,
    wait_timeout_ms: Option<u64>,
) -> Result<root_rebind::RootRebindTaskStatus, String> {
    root_rebind::root_rebind_task_status(task_id.trim(), wait_timeout_ms)
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn root_rebind_task_cancel(task_id: String) -> Result<root_rebind::RootRebindTaskStatus, String> {
    root_rebind::cancel_root_rebind_task(task_id.trim()).map_err(|error| error.to_string())
}

/// The YouTube sign-in status Options shows; `manual_cookie_configured` means a session from the
/// sign-in window is saved. The session itself is never returned.
#[derive(Debug, serde::Serialize)]
struct YoutubeAuthStatus {
    manual_cookie_configured: bool,
    last_verified_at_ms: Option<i64>,
    reconnect_required_at_ms: Option<i64>,
    credential_generation: u64,
    credential_fingerprint: String,
    cleanup_warning: Option<String>,
}

fn youtube_auth_status(
    paths: &AppPaths,
    config_value: &config::YoutubeAuthConfig,
) -> Result<YoutubeAuthStatus, String> {
    let revision = config::youtube_auth_revision(paths)
        .map_err(|error| jobs::redact_auth_credential_locators(&error.to_string()))?;
    Ok(YoutubeAuthStatus {
        manual_cookie_configured: config_value
            .netscape_cookie_json
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty()),
        last_verified_at_ms: config_value.last_verified_at_ms,
        reconnect_required_at_ms: config_value.reconnect_required_at_ms,
        credential_generation: revision.credential_generation,
        credential_fingerprint: revision.credential_fingerprint,
        cleanup_warning: None,
    })
}

fn save_normalized_youtube_auth_locked(
    paths: &AppPaths,
    config_value: config::YoutubeAuthConfig,
    expected_credential_generation: Option<u64>,
    expected_credential_fingerprint: Option<String>,
) -> Result<YoutubeAuthStatus, String> {
    // The engine commits the credential CAS before clearing only the previous credential's
    // circuit. A stale writer therefore has zero runtime side effects and cannot clear a hold
    // belonging to the winning credential.
    let saved = jobs::replace_youtube_auth_config_and_clear_previous_block(
        paths,
        config_value,
        expected_credential_generation,
        expected_credential_fingerprint.as_deref(),
    )
    .map_err(|e| jobs::redact_auth_credential_locators(&e.to_string()))?;
    let mut status = youtube_auth_status(paths, &saved.config)?;
    status.cleanup_warning = saved.cleanup_warning;
    Ok(status)
}

// ---- WP-0263: global Instagram auth in Options ----

/// Backend->frontend status for `config_instagram_auth_get` / `config_instagram_auth_clear` and
/// the sign-in window's save. The session itself is never returned; only whether one is saved.
#[derive(Debug, Clone, serde::Serialize)]
struct InstagramAuthConfigStatus {
    configured: bool,
    manual_cookie_configured: bool,
    credential_generation: u64,
    credential_fingerprint: String,
    cleanup_warning: Option<String>,
}

#[tauri::command]
fn config_diarization_optional_status(
    state: State<'_, AppState>,
) -> Result<config::OptionalDiarizationBackendStatus, String> {
    config::load_optional_diarization_backend_status(&state.paths).map_err(|e| e.to_string())
}

#[tauri::command]
fn config_diarization_optional_set(
    state: State<'_, AppState>,
    config_value: config::OptionalDiarizationBackendConfig,
    token: Option<String>,
) -> Result<config::OptionalDiarizationBackendStatus, String> {
    config::save_optional_diarization_backend_config(&state.paths, &config_value, token.as_deref())
        .map_err(|e| e.to_string())?;
    config::load_optional_diarization_backend_status(&state.paths).map_err(|e| e.to_string())
}

#[tauri::command]
fn config_diarization_optional_clear_token(
    state: State<'_, AppState>,
) -> Result<config::OptionalDiarizationBackendStatus, String> {
    config::clear_optional_diarization_backend_token(&state.paths).map_err(|e| e.to_string())?;
    config::load_optional_diarization_backend_status(&state.paths).map_err(|e| e.to_string())
}

#[tauri::command]
async fn models_inventory(
    state: State<'_, AppState>,
) -> Result<voxvulgi_engine::models::ModelInventory, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = ModelStore::new(paths);
        store.inventory().map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn models_install_demo(state: State<'_, AppState>) -> Result<(), String> {
    let store = ModelStore::new(state.paths.clone());
    store
        .install_model("demo-ja-asr")
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn models_install(state: State<'_, AppState>, model_id: String) -> Result<(), String> {
    let store = ModelStore::new(state.paths.clone());
    store.install_model(&model_id).map_err(|e| e.to_string())
}

#[tauri::command]
async fn tools_ffmpeg_status(
    state: State<'_, AppState>,
    force: Option<bool>,
) -> Result<tools::FfmpegToolsStatus, String> {
    let paths = state.paths.clone();
    let force = force.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        Ok(if force {
            tools::ffmpeg_tools_status_forced(&paths)
        } else {
            tools::ffmpeg_tools_status(&paths)
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn tools_ffmpeg_install(state: State<'_, AppState>) -> Result<tools::FfmpegToolsStatus, String> {
    tools::install_ffmpeg_tools(&state.paths).map_err(|e| e.to_string())
}

#[tauri::command]
async fn download_engine_status(
    state: State<'_, AppState>,
) -> Result<download_engines::DownloadEngineStatus, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || Ok(download_engines::engine_status(&paths)))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn download_engine_select(
    state: State<'_, AppState>,
    engine_id: String,
) -> Result<download_engines::DownloadEngineStatus, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        download_engines::select_engine(&paths, engine_id.trim()).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn download_engine_select_packaged(
    state: State<'_, AppState>,
) -> Result<download_engines::DownloadEngineStatus, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        download_engines::select_packaged_engine(&paths).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn download_engine_set_custom(
    state: State<'_, AppState>,
    executable_path: String,
) -> Result<download_engines::DownloadEngineStatus, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        download_engines::set_custom_engine(&paths, std::path::Path::new(executable_path.trim()))
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn download_engine_update_now(
    state: State<'_, AppState>,
) -> Result<download_engines::DownloadEngineUpdateResult, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        Ok(download_engines::check_and_update_packaged_ytdlp(&paths, true))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn download_engine_probe_selected(
    state: State<'_, AppState>,
) -> Result<download_engines::DownloadEngineCompatibilityReceipt, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        download_engines::probe_selected_engine(&paths).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn download_engine_rollback(
    state: State<'_, AppState>,
) -> Result<download_engines::DownloadEngineStatus, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        download_engines::rollback_engine(&paths).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
fn tools_ytdlp_install(state: State<'_, AppState>) -> Result<tools::YtDlpToolsStatus, String> {
    tools::install_ytdlp_tools(&state.paths).map_err(|e| e.to_string())
}

#[tauri::command]
async fn tools_js_runtime_status(
    state: State<'_, AppState>,
    force: Option<bool>,
) -> Result<tools::JsRuntimeToolsStatus, String> {
    let paths = state.paths.clone();
    let force = force.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        Ok(if force {
            tools::js_runtime_tools_status_forced(&paths)
        } else {
            tools::js_runtime_tools_status(&paths)
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn tools_js_runtime_install(
    state: State<'_, AppState>,
) -> Result<tools::JsRuntimeToolsStatus, String> {
    tools::install_js_runtime_tools(&state.paths).map_err(|e| e.to_string())
}

#[tauri::command]
async fn tools_python_status(
    state: State<'_, AppState>,
    force: Option<bool>,
) -> Result<tools::PythonToolchainStatus, String> {
    let paths = state.paths.clone();
    let force = force.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        Ok(if force {
            tools::python_toolchain_status_forced(&paths)
        } else {
            tools::python_toolchain_status(&paths)
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn tools_python_install(
    state: State<'_, AppState>,
) -> Result<tools::PythonToolchainStatus, String> {
    tools::install_python_toolchain(&state.paths).map_err(|e| e.to_string())
}

#[tauri::command]
async fn tools_python_portable_status(
    state: State<'_, AppState>,
    force: Option<bool>,
) -> Result<tools::PortablePythonStatus, String> {
    let paths = state.paths.clone();
    let force = force.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        Ok(if force {
            tools::portable_python_status_forced(&paths)
        } else {
            tools::portable_python_status(&paths)
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn tools_python_portable_install(
    state: State<'_, AppState>,
) -> Result<tools::PortablePythonStatus, String> {
    tools::install_portable_python(&state.paths).map_err(|e| e.to_string())
}

#[tauri::command]
fn tools_phase2_packs_install_plan() -> Vec<tools::Phase2PackPlanItem> {
    tools::phase2_packs_install_plan()
}

#[tauri::command]
fn tools_phase2_packs_setup_estimate() -> tools::Phase2PacksSetupEstimate {
    tools::phase2_packs_setup_estimate()
}

/// Exact canonical install + existing per-job journal; shared by original Tauri and token-authenticated read route.
// WP-0354 MT-04: no SurrealDB code calls this (its callers are the SQLite transfer-status command
// and its proof delay), so a SurrealDB build does not compile it.

fn phase2_install_latest_state_with(
    paths: &AppPaths,
    job_id: Option<&str>,
    lookup: impl FnOnce(&str) -> Result<Option<jobs::JobRow>, String>,
) -> Result<Phase2InstallLatestState, String> {
    let canonical_install = phase2_canonical_install(paths, job_id)?;
    let path = paths.install_logs_dir().join("phase2").join("latest.json");

    if !path.exists() {
        return Ok(Phase2InstallLatestState {
            exists: false,
            path: path.to_string_lossy().to_string(),
            state: None,
            active: false,
            stale: false,
            job_status: None,
            canonical_install,
        });
    }

    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    let parsed: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let (state, active, stale, job_status) = normalize_phase2_latest_state_with(parsed, lookup);
    Ok(Phase2InstallLatestState {
        exists: true,
        path: path.to_string_lossy().to_string(),
        state: Some(state),
        active,
        stale,
        job_status,
        canonical_install,
    })
}

#[tauri::command]
async fn tools_pack_integrity_manifest_status(
    state: State<'_, AppState>,
) -> Result<tools::PackIntegrityManifestStatus, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || Ok(tools::pack_integrity_manifest_status(&paths)))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn tools_pack_integrity_manifest_generate(
    state: State<'_, AppState>,
) -> Result<tools::PackIntegrityManifestResult, String> {
    tools::generate_pack_integrity_manifest(&state.paths).map_err(|e| e.to_string())
}

#[tauri::command]
async fn tools_performance_tier_status(
    state: State<'_, AppState>,
) -> Result<tools::PerformanceTierStatus, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || Ok(tools::performance_tier_status(&paths)))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn tools_spleeter_status(
    state: State<'_, AppState>,
) -> Result<tools::SpleeterPackStatus, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || Ok(tools::spleeter_pack_status(&paths)))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn tools_spleeter_install(
    state: State<'_, AppState>,
) -> Result<tools::SpleeterPackStatus, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "tools_spleeter_install");
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        tools::install_spleeter_pack(&paths).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn tools_demucs_status(
    state: State<'_, AppState>,
) -> Result<tools::DemucsPackStatus, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || Ok(tools::demucs_pack_status(&paths)))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn tools_demucs_install(
    state: State<'_, AppState>,
) -> Result<tools::DemucsPackStatus, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "tools_demucs_install");
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        tools::install_demucs_pack(&paths).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn tools_diarization_status(
    state: State<'_, AppState>,
) -> Result<tools::DiarizationPackStatus, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || Ok(tools::diarization_pack_status(&paths)))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn tools_diarization_install(
    state: State<'_, AppState>,
) -> Result<tools::DiarizationPackStatus, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "tools_diarization_install");
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        tools::install_diarization_pack(&paths).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn tools_tts_preview_status(
    state: State<'_, AppState>,
) -> Result<tools::TtsPreviewPackStatus, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || Ok(tools::tts_preview_pack_status(&paths)))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn tools_tts_preview_install(
    state: State<'_, AppState>,
) -> Result<tools::TtsPreviewPackStatus, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "tools_tts_preview_install");
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        tools::install_tts_preview_pack(&paths).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn tools_tts_voice_preserving_local_v1_install(
    state: State<'_, AppState>,
) -> Result<tools::TtsVoicePreservingLocalV1PackStatus, String> {
    let _timer = InvokeTimer::start(
        state.paths.clone(),
        "tools_tts_voice_preserving_local_v1_install",
    );
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        tools::install_tts_voice_preserving_local_v1_pack(&paths).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn voice_backends_catalog(
    state: State<'_, AppState>,
) -> Result<voice_backends::VoiceBackendCatalog, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || Ok(voice_backends::backend_catalog(&paths)))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn voice_backends_recommend(
    state: State<'_, AppState>,
    request: Option<voice_backends::VoiceBackendRecommendationRequest>,
) -> Result<voice_backends::VoiceBackendRecommendation, String> {
    let paths = state.paths.clone();
    let request = request.unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || {
        Ok(voice_backends::recommend_backend(&paths, request))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct VoiceBackendsSnapshot {
    catalog: voice_backends::VoiceBackendCatalog,
    recommendation: voice_backends::VoiceBackendRecommendation,
    performance_tier: tools::PerformanceTierStatus,
}

#[tauri::command]
async fn voice_backends_snapshot(
    state: State<'_, AppState>,
    request: Option<voice_backends::VoiceBackendRecommendationRequest>,
) -> Result<VoiceBackendsSnapshot, String> {
    let paths = state.paths.clone();
    let request = request.unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || {
        let performance = tools::performance_tier_status(&paths);
        let catalog = voice_backends::backend_catalog_with_performance(&paths, &performance);
        let recommendation = voice_backends::recommend_backend_with_catalog(&catalog, request);
        Ok(VoiceBackendsSnapshot {
            catalog,
            recommendation,
            performance_tier: performance,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
#[allow(non_snake_case)]
async fn voice_benchmark_load(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
    track_id: Option<String>,
    trackId: Option<String>,
    goal: Option<String>,
) -> Result<Option<voice_benchmarks::VoiceBenchmarkReport>, String> {
    let paths = state.paths.clone();
    let item_id = item_id
        .or(itemId)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "missing required key itemId".to_string())?;
    let track_id = track_id
        .or(trackId)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "missing required key trackId".to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        voice_benchmarks::load_voice_benchmark_report(&paths, &item_id, &track_id, goal.as_deref())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
#[allow(non_snake_case)]
async fn voice_benchmark_history_list(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
    track_id: Option<String>,
    trackId: Option<String>,
    goal: Option<String>,
) -> Result<Vec<voice_benchmarks::VoiceBenchmarkHistoryEntry>, String> {
    let paths = state.paths.clone();
    let item_id = item_id
        .or(itemId)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "missing required key itemId".to_string())?;
    let track_id = track_id
        .or(trackId)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "missing required key trackId".to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        voice_benchmarks::list_voice_benchmark_history(&paths, &item_id, &track_id, goal.as_deref())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
#[allow(non_snake_case)]
async fn voice_benchmark_leaderboard_export(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
    track_id: Option<String>,
    trackId: Option<String>,
    goal: Option<String>,
) -> Result<voice_benchmarks::VoiceBenchmarkLeaderboardExport, String> {
    let paths = state.paths.clone();
    let item_id = item_id
        .or(itemId)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "missing required key itemId".to_string())?;
    let track_id = track_id
        .or(trackId)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "missing required key trackId".to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        voice_benchmarks::export_voice_benchmark_leaderboard(
            &paths,
            &item_id,
            &track_id,
            goal.as_deref(),
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
#[allow(non_snake_case)]
async fn voice_reference_curation_load(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
    speaker_key: Option<String>,
    speakerKey: Option<String>,
) -> Result<Option<voice_reference_curation::VoiceReferenceCurationReport>, String> {
    let paths = state.paths.clone();
    let item_id = item_id
        .or(itemId)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "missing required key itemId".to_string())?;
    let speaker_key = speaker_key
        .or(speakerKey)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "missing required key speakerKey".to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        voice_reference_curation::load_reference_curation_report(&paths, &item_id, &speaker_key)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
#[allow(non_snake_case)]
async fn voice_reference_candidates_load(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
    speaker_key: Option<String>,
    speakerKey: Option<String>,
) -> Result<Option<voice_reference_candidates::VoiceReferenceCandidateReport>, String> {
    let paths = state.paths.clone();
    let item_id = item_id
        .or(itemId)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "missing required key itemId".to_string())?;
    let speaker_key = speaker_key
        .or(speakerKey)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    tauri::async_runtime::spawn_blocking(move || {
        voice_reference_candidates::load_reference_candidates(
            &paths,
            &item_id,
            speaker_key.as_deref(),
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn voice_backend_adapters_list(
    state: State<'_, AppState>,
) -> Result<Vec<voice_backend_adapters::VoiceBackendAdapterDetail>, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_backend_adapters::list_voice_backend_adapters(&paths).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn voice_backend_adapter_upsert(
    state: State<'_, AppState>,
    config: voice_backend_adapters::VoiceBackendAdapterConfig,
) -> Result<voice_backend_adapters::VoiceBackendAdapterDetail, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_backend_adapters::upsert_voice_backend_adapter(&paths, config)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn voice_backend_adapter_apply_starter_recipe(
    config: voice_backend_adapters::VoiceBackendAdapterConfig,
    recipe_id: String,
) -> Result<voice_backend_adapters::VoiceBackendAdapterConfig, String> {
    voice_backend_adapters::apply_voice_backend_starter_recipe(config, recipe_id.trim())
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn voice_backend_adapter_delete(
    state: State<'_, AppState>,
    backend_id: String,
) -> Result<(), String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_backend_adapters::delete_voice_backend_adapter(&paths, backend_id.trim())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn voice_backend_adapter_probe(
    state: State<'_, AppState>,
    backend_id: String,
) -> Result<voice_backend_adapters::VoiceBackendAdapterDetail, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_backend_adapters::probe_voice_backend_adapter(&paths, backend_id.trim())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn tools_tts_preview_pyttsx3_voices(
    state: State<'_, AppState>,
) -> Result<Vec<tools::Pyttsx3Voice>, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        tools::tts_preview_pyttsx3_list_voices(&paths).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn voice_cleanup_run_for_speaker(
    state: State<'_, AppState>,
    item_id: String,
    speaker_key: String,
    source_path: String,
    options: Option<voice_cleanup::VoiceReferenceCleanupOptions>,
) -> Result<voice_cleanup::VoiceReferenceCleanupRecord, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_cleanup::run_item_speaker_reference_cleanup(
            &paths,
            &item_id,
            &speaker_key,
            &source_path,
            options.unwrap_or_default(),
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn voice_cleanup_list_for_speaker(
    state: State<'_, AppState>,
    item_id: String,
    speaker_key: String,
) -> Result<Vec<voice_cleanup::VoiceReferenceCleanupRecord>, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_cleanup::list_item_speaker_cleanups(&paths, &item_id, &speaker_key)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

// WP-0322 A: engine-owned subscription export settings + on-demand export. Options (Video
// Archiver module) reads/writes these; the runner also calls `export_subscriptions_snapshot`
// daily on its own thread.
#[tauri::command]
fn subscriptions_export_settings_get(
    state: State<'_, AppState>,
) -> Result<subscriptions::SubscriptionsExportSettings, String> {
    subscriptions::get_subscriptions_export_settings(&state.paths).map_err(|e| e.to_string())
}

#[tauri::command]
fn subscriptions_export_settings_set(
    state: State<'_, AppState>,
    dir: Option<String>,
) -> Result<subscriptions::SubscriptionsExportSettings, String> {
    subscriptions::set_subscriptions_export_dir(&state.paths, dir).map_err(|e| e.to_string())
}

#[tauri::command]
fn download_presets_default_safety_patch(
    state: State<'_, AppState>,
    expected_default_preset_id: String,
    patch: config::DownloadPresetSafetyPatch,
) -> Result<config::DownloadPresetsConfig, String> {
    config::patch_default_download_preset_safety_fields(
        &state.paths,
        &expected_default_preset_id,
        &patch,
    )
    .map_err(|e| e.to_string())
}

fn preserve_options_owned_downloader_fields(
    current: &config::DownloadPresetsConfig,
    mut next: config::DownloadPresetsConfig,
) -> config::DownloadPresetsConfig {
    let current_default = current
        .default_preset_id
        .as_ref()
        .and_then(|id| current.presets.iter().find(|preset| &preset.id == id))
        .or_else(|| current.presets.first());
    if next.presets.is_empty() {
        next = config::DownloadPresetsConfig::default();
    }
    let next_default_id = next
        .default_preset_id
        .clone()
        .filter(|id| next.presets.iter().any(|preset| preset.id == *id))
        .or_else(|| next.presets.first().map(|preset| preset.id.clone()));
    let Some(current_default) = current_default else {
        return next;
    };
    let Some(next_default_id) = next_default_id else {
        return next;
    };
    next.default_preset_id = Some(next_default_id.clone());
    if let Some(next_default) = next
        .presets
        .iter_mut()
        .find(|preset| preset.id == next_default_id)
    {
        next_default.yt_dlp_concurrent_fragments = current_default.yt_dlp_concurrent_fragments;
        next_default.yt_dlp_limit_rate = current_default.yt_dlp_limit_rate.clone();
        next_default.yt_dlp_throttled_rate = current_default.yt_dlp_throttled_rate.clone();
        next_default.yt_dlp_file_access_retries = current_default.yt_dlp_file_access_retries;
        next_default.yt_dlp_retries = current_default.yt_dlp_retries;
        next_default.yt_dlp_fragment_retries = current_default.yt_dlp_fragment_retries;
        next_default.yt_dlp_sleep_interval = current_default.yt_dlp_sleep_interval;
        next_default.yt_dlp_sleep_requests = current_default.yt_dlp_sleep_requests;
    }
    next
}

#[tauri::command]
fn download_presets_catalog_set(
    state: State<'_, AppState>,
    config_value: config::DownloadPresetsConfig,
) -> Result<config::DownloadPresetsConfig, String> {
    config::update_download_presets_config(&state.paths, |current| {
        Ok(preserve_options_owned_downloader_fields(
            &current,
            config_value,
        ))
    })
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn download_presets_export_json(
    state: State<'_, AppState>,
    out_path: String,
) -> Result<(), String> {
    let config_value =
        config::load_download_presets_config(&state.paths).map_err(|e| e.to_string())?;
    let out_path = std::path::PathBuf::from(out_path);
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(&config_value).map_err(|e| e.to_string())?;
    std::fs::write(out_path, format!("{json}\n")).map_err(|e| e.to_string())
}

#[tauri::command]
fn download_presets_import_json(
    state: State<'_, AppState>,
    in_path: String,
) -> Result<config::DownloadPresetsConfig, String> {
    let bytes = std::fs::read(std::path::PathBuf::from(in_path)).map_err(|e| e.to_string())?;
    let parsed: config::DownloadPresetsConfig =
        serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    config::update_download_presets_config(&state.paths, |current| {
        Ok(preserve_options_owned_downloader_fields(&current, parsed))
    })
    .map_err(|e| e.to_string())
}

// Activity views can poll concurrently. Limit their database work before read admission.
static JOB_ACTIVITY_PROJECTION: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

/// A short, fail-safe lease used only to make the provider integrity scan yield more often
/// while a foreground page generation or job-start boundary needs host resources. This does not
/// change production-job admission, concurrency, or execution; only verifier checkpoint cadence.
#[tauri::command]
fn provider_verification_foreground_demand(
    state: State<'_, AppState>,
    consumer_id: String,
    generation: u64,
    active: bool,
) -> Result<tools::ProviderVerificationForegroundDemand, String> {
    if consumer_id.trim().is_empty() {
        return Err("provider verification foreground consumer_id is required".to_string());
    }
    let receipt = tools::set_youtube_po_provider_verification_foreground_demand(
        &state.paths,
        &consumer_id,
        generation,
        active,
    );
    append_diagnostics_trace_row_best_effort(
        &state.paths,
        "provider_verification_foreground_demand",
        serde_json::json!({
            "consumer_id": consumer_id,
            "generation": generation,
            "requested_active": active,
            "active": receipt.active,
            "active_consumers": receipt.active_consumers,
            "expires_at_ms": receipt.expires_at_ms,
            "held_reason": receipt.held_reason,
            "resource_policy": receipt.resource_policy,
        }),
        "info",
    );
    Ok(receipt)
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct YoutubeProtectionSnapshot {
    download: jobs::YoutubeProtectionStatus,
    enumeration: jobs::YoutubeProtectionStatus,
    download_history: voxvulgi_engine::youtube_protection::DownloaderPolicyHistory,
    enumeration_history: voxvulgi_engine::youtube_protection::DownloaderPolicyHistory,
    request_ids: std::collections::BTreeMap<String, String>,
    verified_at_ms: i64,
}

#[tauri::command]
fn jobs_item_artifact_retention_policy(
    _state: State<'_, AppState>,
) -> Result<jobs::ItemArtifactRetentionPolicy, String> {
    Ok(jobs::item_artifact_retention_policy())
}

#[tauri::command]
#[allow(non_snake_case)]
fn jobs_batch_operation_get(
    request_id: Option<String>,
    requestId: Option<String>,
) -> Result<JobsBatchOperationSnapshot, String> {
    let request_id = request_id
        .or(requestId)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "missing required key requestId".to_string())?;
    let now_ms = now_epoch_ms_i64();
    let mut operations = jobs_batch_operations()
        .lock()
        .map_err(|_| "batch operation registry is unavailable".to_string())?;
    prune_jobs_batch_operations(&mut operations, now_ms);
    operations
        .get(&request_id)
        .cloned()
        .ok_or_else(|| format!("batch operation receipt not found: {request_id}"))
}

#[tauri::command]
fn admin_save_snapshot(
    base64_data: String,
    subfolder: Option<String>,
    label: Option<String>,
) -> Result<String, String> {
    let b64 = if let Some(stripped) = base64_data.strip_prefix("data:image/png;base64,") {
        stripped
    } else {
        &base64_data
    };

    let decoded = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64)
        .map_err(|e| format!("Failed to decode base64: {}", e))?;

    let mut snapshots_dir = std::env::current_dir().unwrap_or_default();
    while !snapshots_dir.join("governance").exists() && snapshots_dir.parent().is_some() {
        snapshots_dir = snapshots_dir.parent().unwrap().to_path_buf();
    }
    let mut target_dir = snapshots_dir.join("governance").join("snapshots");
    if let Some(ref sub) = subfolder {
        let sanitized = sub.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "_");
        if !sanitized.is_empty() {
            target_dir = target_dir.join(sanitized);
        }
    }
    if !target_dir.exists() {
        std::fs::create_dir_all(&target_dir)
            .map_err(|e| format!("Failed to create snapshot dir: {}", e))?;
    }

    let label_part = label
        .map(|l| l.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|', ' '], "_"))
        .filter(|l| !l.is_empty());
    let file_name = match label_part {
        Some(l) => format!("{}_{}.png", l, now_epoch_ms_i64()),
        None => format!("snapshot_{}.png", now_epoch_ms_i64()),
    };
    let path = target_dir.join(file_name);

    std::fs::write(&path, decoded).map_err(|e| format!("Failed to write snapshot: {}", e))?;
    let abs_path = std::fs::canonicalize(&path)
        .unwrap_or(path)
        .to_string_lossy()
        .to_string();
    Ok(abs_path)
}

#[tauri::command]
fn agent_report_state(page: String, editor_item_id: Option<String>, safe_mode: bool) {
    let mut state = agent_bridge_state().lock().unwrap();
    state.current_page = page;
    state.editor_item_id = editor_item_id;
    state.safe_mode = safe_mode;
}

fn enrich_visual_debugger_dump(
    json_data: &str,
    app_version: &str,
    current_page: &str,
    editor_item_id: Option<&str>,
    safe_mode: bool,
) -> Result<String, String> {
    let mut dump = serde_json::from_str::<serde_json::Value>(json_data)
        .map_err(|error| format!("Failed to parse visual debugger dump: {error}"))?;
    let object = dump
        .as_object_mut()
        .ok_or_else(|| "Visual debugger dump must be a JSON object".to_string())?;
    object.insert(
        "app_version".to_string(),
        serde_json::Value::String(app_version.to_string()),
    );
    object.insert(
        "current_page".to_string(),
        serde_json::Value::String(current_page.to_string()),
    );
    object.insert(
        "editor_item_id".to_string(),
        editor_item_id
            .map(|value| serde_json::Value::String(value.to_string()))
            .unwrap_or(serde_json::Value::Null),
    );
    object.insert("safe_mode".to_string(), serde_json::Value::Bool(safe_mode));
    serde_json::to_string_pretty(&dump)
        .map_err(|error| format!("Failed to serialize visual debugger dump: {error}"))
}

#[tauri::command]
fn admin_save_dump(
    json_data: String,
    subfolder: Option<String>,
    label: Option<String>,
) -> Result<String, String> {
    let mut snapshots_dir = std::env::current_dir().unwrap_or_default();
    while !snapshots_dir.join("governance").exists() && snapshots_dir.parent().is_some() {
        snapshots_dir = snapshots_dir.parent().unwrap().to_path_buf();
    }
    let mut target_dir = snapshots_dir.join("governance").join("snapshots");
    if let Some(ref sub) = subfolder {
        let sanitized = sub.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "_");
        if !sanitized.is_empty() {
            target_dir = target_dir.join(sanitized);
        }
    }
    if !target_dir.exists() {
        std::fs::create_dir_all(&target_dir)
            .map_err(|e| format!("Failed to create dump dir: {}", e))?;
    }

    let label_part = label
        .map(|l| l.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|', ' '], "_"))
        .filter(|l| !l.is_empty());
    let file_name = match label_part {
        Some(l) => format!("{}_{}.dump.json", l, now_epoch_ms_i64()),
        None => format!("dump_{}.dump.json", now_epoch_ms_i64()),
    };
    let path = target_dir.join(file_name);

    let (current_page, editor_item_id, safe_mode) = {
        let state = agent_bridge_state()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (
            state.current_page.clone(),
            state.editor_item_id.clone(),
            state.safe_mode,
        )
    };
    let json_data = enrich_visual_debugger_dump(
        &json_data,
        env!("CARGO_PKG_VERSION"),
        &current_page,
        editor_item_id.as_deref(),
        safe_mode,
    )?;
    std::fs::write(&path, json_data.as_bytes())
        .map_err(|e| format!("Failed to write dump: {}", e))?;
    let abs_path = std::fs::canonicalize(&path)
        .unwrap_or(path)
        .to_string_lossy()
        .to_string();
    Ok(abs_path)
}

// ---------------------------------------------------------------------------
// Per-segment clone breakdown (WP-0186)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct TtsManifestSegmentCloneInfo {
    index: u32,
    speaker: Option<String>,
    voice_clone_intent: Option<String>,
    voice_clone_outcome: Option<String>,
    voice_clone_error: Option<String>,
}

#[tauri::command]
fn tts_manifest_clone_segments(path: String) -> Result<Vec<TtsManifestSegmentCloneInfo>, String> {
    let data = std::fs::read(&path).map_err(|e| format!("Failed to read manifest: {e}"))?;
    let parsed: serde_json::Value =
        serde_json::from_slice(&data).map_err(|e| format!("Failed to parse manifest: {e}"))?;
    let segments = parsed
        .get("segments")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let result: Vec<TtsManifestSegmentCloneInfo> = segments
        .iter()
        .map(|seg| TtsManifestSegmentCloneInfo {
            index: seg.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
            speaker: seg
                .get("speaker")
                .and_then(|v| v.as_str())
                .map(String::from),
            voice_clone_intent: seg
                .get("voice_clone_intent")
                .and_then(|v| v.as_str())
                .map(String::from),
            voice_clone_outcome: seg
                .get("voice_clone_outcome")
                .and_then(|v| v.as_str())
                .map(String::from),
            voice_clone_error: seg
                .get("voice_clone_error")
                .and_then(|v| v.as_str())
                .map(String::from),
        })
        .collect();
    Ok(result)
}

// ---------------------------------------------------------------------------
// Glossary commands (WP-0177)
// ---------------------------------------------------------------------------

#[tauri::command]
fn glossary_set(
    state: State<'_, AppState>,
    scope: String,
    item_id: Option<String>,
    entries: Vec<translate::GlossaryEntry>,
) -> Result<translate::GlossaryBundle, String> {
    translate::glossary_save_scoped(&state.paths, &scope, item_id.as_deref(), entries)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn glossary_export(
    state: State<'_, AppState>,
    scope: String,
    item_id: Option<String>,
    path: String,
) -> Result<usize, String> {
    translate::glossary_export_scoped(
        &state.paths,
        &scope,
        item_id.as_deref(),
        &std::path::PathBuf::from(path),
    )
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn glossary_import(
    state: State<'_, AppState>,
    scope: String,
    item_id: Option<String>,
    path: String,
) -> Result<usize, String> {
    translate::glossary_import_scoped(
        &state.paths,
        &scope,
        item_id.as_deref(),
        &std::path::PathBuf::from(path),
    )
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn glossary_export_csv(state: State<'_, AppState>, path: String) -> Result<usize, String> {
    translate::glossary_export_csv(&state.paths, &std::path::PathBuf::from(path))
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn glossary_import_csv(state: State<'_, AppState>, path: String) -> Result<usize, String> {
    translate::glossary_import_csv(&state.paths, &std::path::PathBuf::from(path))
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn agent_snapshot_complete(path: String) {
    let mut state = agent_bridge_state().lock().unwrap();
    if let Some(tx) = state.snapshot_tx.take() {
        let _ = tx.send(path);
    }
}

/// WP-0360 (VV-0360-TD-029): the WebView's answer to `agent-snapshot-settle`; an answer for
/// another (earlier, timed-out) request id is ignored.
#[tauri::command]
fn agent_snapshot_settled(request_id: String, settled: bool, waited_ms: u64) {
    let mut state = agent_bridge_state().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if state.snapshot_settle.as_ref().is_some_and(|(id, _)| *id == request_id) {
        if let Some((_, tx)) = state.snapshot_settle.take() {
            let _ = tx.send((settled, waited_ms));
        }
    }
}

#[cfg(test)]
mod wp0360_snapshot_settle_tests {
    use super::*;

    fn answer_after(delay_ms: u64, settled: bool) -> impl Fn(&str) {
        move |request_id: &str| {
            let request_id = request_id.to_owned();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(delay_ms));
                agent_snapshot_settled(request_id, settled, delay_ms);
            });
        }
    }

    #[test]
    fn wp0360_snapshot_settle_wait_answered_late_never() {
        // Answered: the wait ends with the WebView's answer, well before the limit.
        let (answered, settled, waited) = wait_for_snapshot_settle(&answer_after(30, true), Duration::from_millis(2_000));
        assert!(answered && settled && waited < 1_500, "{answered} {settled} {waited}");
        let (answered, settled, _) = wait_for_snapshot_settle(&answer_after(10, false), Duration::from_millis(2_000));
        assert!(answered && !settled);
        // Late: the limit passes, the capture goes on (answered false); the late answer is ignored.
        let (answered, settled, waited) = wait_for_snapshot_settle(&answer_after(400, true), Duration::from_millis(150));
        assert!(!answered && !settled && (150..1_000).contains(&waited), "{waited}");
        std::thread::sleep(Duration::from_millis(400));
        assert!(agent_bridge_state().lock().unwrap().snapshot_settle.is_none());
        // Never: a frozen WebView never answers; the wait ends at the limit.
        let (answered, _, waited) = wait_for_snapshot_settle(&|_: &str| {}, Duration::from_millis(120));
        assert!(!answered && waited >= 120);
        // An answer for another request id does not end a wait.
        let (answered, _, _) = wait_for_snapshot_settle(&|_: &str| agent_snapshot_settled("other".into(), true, 0), Duration::from_millis(100));
        assert!(!answered);
        assert_eq!(AGENT_SNAPSHOT_SETTLE_WAIT, Duration::from_millis(3_500));
    }

    fn snapshot_handler_source() -> String {
        let source = include_str!("lib.rs").replace("\r\n", "\n");
        let start = source.find("fn agent_handle_snapshot(body: &str)").expect("handler");
        let end = start + source[start..].find("\n}\n").expect("handler end");
        source[start..end].to_owned()
    }

    #[test]
    fn wp0360_snapshot_settle_before_native() {
        let handler = snapshot_handler_source();
        let settle = handler.find("agent_snapshot_settle_before_native();").expect("settle call");
        let native = handler.find("try_native_agent_snapshot(").expect("native call");
        assert!(settle < native, "the settle wait comes before the native capture");
        assert_eq!(handler.matches("agent_snapshot_settle_before_native").count(), 1);
        let source = include_str!("lib.rs").replace("\r\n", "\n");
        let helper = &source[source.find("fn agent_snapshot_settle_before_native()").unwrap()..];
        assert!(helper.contains("if !wanted {\n        return;"), "only on the Sourcebook page (reported or navigated)");
        assert!(include_str!("surreal_desktop_mode.rs").contains("super::agent_snapshot_settled,"));
    }

    #[test]
    fn wp0360_snapshot_settle_after_navigate() {
        // D3: a snapshot sent right after /agent/navigate, before the frontend reports the page.
        agent_bridge_state().lock().unwrap().current_page = "jobs".into();
        assert_eq!(agent_handle_navigate(r#"{"page":"sourcebook"}"#).0, "200 OK");
        let wanted = |state: &AgentBridgeInner| snapshot_settle_wanted(&state.current_page, state.navigate_target.as_ref());
        assert!(wanted(&agent_bridge_state().lock().unwrap()), "the navigate target decides before the page report");
        // The frontend's report alone also decides; another navigate target does not wait.
        agent_bridge_state().lock().unwrap().current_page = "sourcebook".into();
        assert!(wanted(&agent_bridge_state().lock().unwrap()));
        assert_eq!(agent_handle_navigate(r#"{"page":"jobs"}"#).0, "200 OK");
        agent_bridge_state().lock().unwrap().current_page = "jobs".into();
        assert!(!wanted(&agent_bridge_state().lock().unwrap()));
        // An old navigate target no longer counts.
        let old = Instant::now().checked_sub(AGENT_NAVIGATE_FRESH + Duration::from_secs(1)).unwrap();
        assert!(!snapshot_settle_wanted("jobs", Some(&("sourcebook".to_owned(), old))));
        assert!(snapshot_settle_wanted("jobs", Some(&("sourcebook".to_owned(), Instant::now()))));
        // The handler records the target before it emits, so the snapshot that follows sees it.
        let source = include_str!("lib.rs").replace("\r\n", "\n");
        let navigate = &source[source.find("fn agent_handle_navigate(body: &str)").unwrap()..];
        assert!(navigate.find(".navigate_target = Some(").unwrap() < navigate.find("app.emit(").unwrap());
        agent_bridge_state().lock().unwrap().navigate_target = None;
    }

    #[test]
    fn wp0360_snapshot_body_unchanged() {
        // The answer body stays {"path"} (200) or {"error"} (504), as VV-0358-POLICY-012 pins.
        let handler = snapshot_handler_source();
        assert_eq!(handler.matches(r###"format!(r#"{{"path":"{}"}}"#, path.replace('\\', "\\\\"))"###).count(), 2);
        assert!(handler.contains(r###"r#"{"error":"snapshot timed out (30s)"}"#"###));
        assert!(!handler.contains("settled\":") && !handler.contains("waited_ms"));
    }
}

#[tauri::command]
fn agent_dump_complete(path: String) {
    let mut state = agent_bridge_state().lock().unwrap();
    if let Some(tx) = state.dump_tx.take() {
        let _ = tx.send(path);
    }
}

#[tauri::command]
fn agent_ui_request_complete(payload: String) {
    let mut state = agent_bridge_state().lock().unwrap();
    if let Some(tx) = state.ui_request_tx.take() {
        let _ = tx.send(payload);
    }
}

#[tauri::command]
fn desktop_bootstrap_status(state: State<'_, Arc<desktop_bootstrap::DesktopBootstrap>>) -> desktop_bootstrap::DesktopBootstrapStatus {
    state.snapshot()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let args = std::env::args().collect::<Vec<_>>();
    #[cfg(windows)]
    if let Some(code) = voxvulgi_engine::surreal_desktop_runtime::run_surreal_shutdown_helper(&args[1..]) {
        std::process::exit(code);
    }
    if args.iter().any(|argument| argument == ui_preferences::MIGRATION_FLAG) {
        if let Err(error) = ui_preferences::run_helper(&args) {
            eprintln!("UI preference migration failed: {error}");
            std::process::exit(1);
        }
        return;
    }
    let wants_installed_proof = args.iter().any(|argument| argument == surreal_desktop_mode::INSTALLED_PROOF_FLAG);
    let startup = if wants_installed_proof {
        surreal_desktop_mode::Startup::InstalledProof
    } else if args.iter().any(|argument| argument == "--agent-headless") {
        surreal_desktop_mode::Startup::NormalCopy
    } else {
        surreal_desktop_mode::Startup::Installed
    };
    if let Err(error) = surreal_desktop_mode::run(&args, startup) {
        eprintln!("VoxVulgi SurrealDB startup failed: {error}");
        std::process::exit(1);
    }
}

