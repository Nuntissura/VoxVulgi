// WP-0354 MT-04: imports that only the gated SQLite commands use are unused in a SurrealDB build
// (37 when first measured). They leave with that code in MT-05; the default flavour is unaffected.
#![cfg_attr(feature = "surreal_desktop_build", allow(unused_imports))]
mod agent_control;
mod agent_library;
mod library_query_rows;
mod shell_paths;
mod subscription_thumbnails;
mod localization_workspace_query;
#[cfg(test)]
use shell_paths::{shell_paths_status_impl, windows_reveal_status_is_success};
mod desktop_bootstrap;
mod ui_preferences;
mod agent_viewport;
mod agent_snapshot;
mod chrome_connector;
mod youtube_auth_import;
mod install_proof;
mod phase2_transfer_delay;
mod surreal_desktop_mode;
use base64::Engine as _;
#[cfg(target_os = "windows")]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use sha2::{Digest, Sha256};
#[cfg(target_os = "windows")]
use std::os::windows::ffi::OsStrExt;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc::{sync_channel, SyncSender, TrySendError},
    Arc, Mutex, OnceLock,
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use sysinfo::{ProcessesToUpdate, System};
use tauri::{Emitter, Manager, State};
use tauri_runtime::ResizeDirection as TauriResizeDirection;
#[cfg(target_os = "windows")]
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, HWND, INVALID_HANDLE_VALUE, RECT, WAIT_ABANDONED, WAIT_FAILED, WAIT_OBJECT_0,
        WAIT_TIMEOUT,
    },
    Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits,
        GetWindowDC, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        HGDIOBJ, RGBQUAD, SRCCOPY,
    },
    Storage::FileSystem::{
        CreateFileW, FileIdInfo, GetFileInformationByHandleEx, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    },
    System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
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
#[cfg(not(feature = "surreal_desktop_build"))]
const OFFLINE_LOCALIZATION_PROOF_FLAG: &str = "--offline-localization-proof";
#[cfg(not(feature = "surreal_desktop_build"))]
const OFFLINE_LOCALIZATION_PROOF_MEDIA_ARG: &str = "--proof-media";
#[cfg(not(feature = "surreal_desktop_build"))]
const OFFLINE_LOCALIZATION_PROOF_ROOT_ARG: &str = "--proof-root";
#[cfg(not(feature = "surreal_desktop_build"))]
const OFFLINE_LOCALIZATION_PROOF_ASR_LANG_ARG: &str = "--proof-asr-lang";
#[cfg(not(feature = "surreal_desktop_build"))]
const OFFLINE_LOCALIZATION_PROOF_EXIT_FAILED: i32 = 30;
#[cfg(not(feature = "surreal_desktop_build"))]
const OFFLINE_LOCALIZATION_PROOF_EXIT_RECEIPT_FAILED: i32 = 31;
#[cfg(not(feature = "surreal_desktop_build"))]
const OFFLINE_LOCALIZATION_PROOF_EXIT_CONCURRENT: i32 = 32;
#[cfg(not(feature = "surreal_desktop_build"))]
const OFFLINE_UPDATE_PRESERVATION_SEED_FLAG: &str = "--offline-update-preservation-seed";
#[cfg(not(feature = "surreal_desktop_build"))]
const OFFLINE_UPDATE_PRESERVATION_SEED_ROOT_ARG: &str = "--seed-root";
#[cfg(not(feature = "surreal_desktop_build"))]
const OFFLINE_UPDATE_PRESERVATION_SEED_MEDIA_ARG: &str = "--seed-media";
#[cfg(not(feature = "surreal_desktop_build"))]
const OFFLINE_UPDATE_PRESERVATION_SEED_EXIT_FAILED: i32 = 33;
#[cfg(not(feature = "surreal_desktop_build"))]
const OFFLINE_UPDATE_PRESERVATION_SEED_EXIT_RECEIPT_FAILED: i32 = 34;
const STARTUP_STATUS_EVENT: &str = "voxvulgi://startup-status";

#[cfg(not(feature = "surreal_desktop_build"))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct OfflineLocalizationProofCli {
    media_path: std::path::PathBuf,
    proof_root: std::path::PathBuf,
    asr_lang: String,
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct OfflineUpdatePreservationSeedCli {
    seed_root: std::path::PathBuf,
    media_path: std::path::PathBuf,
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[derive(Debug, Clone, serde::Serialize)]
struct OfflineLocalizationProofTerminalStatus {
    schema_version: u32,
    kind: &'static str,
    outcome: String,
    exit_code: Option<i32>,
    proof_root: String,
    proof_media_path: String,
    proof_media_sha256: String,
    proof_summary_path: String,
    proof_summary_sha256: Option<String>,
    app_version: String,
    engine_version: String,
    started_at_ms: i64,
    finished_at_ms: Option<i64>,
    error: Option<String>,
    proof_run_id: String,
    owner_pid: u32,
    proof_root_canonical_path: String,
    proof_root_volume_serial: String,
    proof_root_file_id: String,
    proof_output_dir_canonical_path: String,
    proof_output_dir_volume_serial: String,
    proof_output_dir_file_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct OfflineProofDirectoryIdentity {
    canonical_path: std::path::PathBuf,
    volume_serial: String,
    file_id: String,
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[cfg(target_os = "windows")]
struct OfflineProofDirectoryHandle {
    handle: windows_sys::Win32::Foundation::HANDLE,
    identity: OfflineProofDirectoryIdentity,
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[cfg(target_os = "windows")]
impl Drop for OfflineProofDirectoryHandle {
    fn drop(&mut self) {
        if self.handle != INVALID_HANDLE_VALUE && !self.handle.is_null() {
            unsafe {
                CloseHandle(self.handle);
            }
            self.handle = std::ptr::null_mut();
        }
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[cfg(target_os = "windows")]
struct OfflineProofRootOwnership {
    root: OfflineProofDirectoryHandle,
    mutex: windows_sys::Win32::Foundation::HANDLE,
    abandoned: bool,
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[cfg(target_os = "windows")]
impl Drop for OfflineProofRootOwnership {
    fn drop(&mut self) {
        if !self.mutex.is_null() {
            unsafe {
                let _ = ReleaseMutex(self.mutex);
                CloseHandle(self.mutex);
            }
            self.mutex = std::ptr::null_mut();
        }
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[cfg(target_os = "windows")]
struct OfflineProofOutputOwnership {
    diagnostics: OfflineProofDirectoryHandle,
    output: OfflineProofDirectoryHandle,
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[cfg(target_os = "windows")]
enum OfflineProofRootAcquire {
    Acquired(OfflineProofRootOwnership),
    Concurrent,
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[cfg(target_os = "windows")]
fn windows_wide_null(value: &std::ffi::OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[cfg(target_os = "windows")]
fn assert_existing_path_chain_has_no_reparse_points(path: &std::path::Path) -> Result<(), String> {
    use std::os::windows::fs::MetadataExt;
    if !path.is_absolute() {
        return Err(format!(
            "owned proof path must be absolute: {}",
            path.display()
        ));
    }
    let mut chain = path.ancestors().collect::<Vec<_>>();
    chain.reverse();
    for component in chain {
        if component.as_os_str().is_empty() {
            continue;
        }
        let metadata = std::fs::symlink_metadata(component).map_err(|error| {
            format!(
                "owned proof path component cannot be opened ({}): {error}",
                component.display()
            )
        })?;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(format!(
                "owned proof path contains a reparse point: {}",
                component.display()
            ));
        }
        if !metadata.is_dir() {
            return Err(format!(
                "owned proof path component is not a directory: {}",
                component.display()
            ));
        }
    }
    Ok(())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[cfg(target_os = "windows")]
fn directory_identity_from_handle(
    handle: windows_sys::Win32::Foundation::HANDLE,
    canonical_path: std::path::PathBuf,
) -> Result<OfflineProofDirectoryIdentity, String> {
    let mut info = unsafe { std::mem::zeroed::<FILE_ID_INFO>() };
    let observed = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileIdInfo,
            (&mut info as *mut FILE_ID_INFO).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if observed == 0 {
        return Err(format!(
            "failed to query FILE_ID_INFO for {}: {}",
            canonical_path.display(),
            std::io::Error::last_os_error()
        ));
    }
    Ok(OfflineProofDirectoryIdentity {
        canonical_path,
        volume_serial: format!("{:08X}", info.VolumeSerialNumber as u32),
        file_id: hex::encode_upper(info.FileId.Identifier),
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[cfg(target_os = "windows")]
fn open_owned_proof_directory(
    path: &std::path::Path,
) -> Result<OfflineProofDirectoryHandle, String> {
    assert_existing_path_chain_has_no_reparse_points(path)?;
    let canonical_path = std::fs::canonicalize(path).map_err(|error| {
        format!(
            "failed to canonicalize owned proof directory {}: {error}",
            path.display()
        )
    })?;
    assert_existing_path_chain_has_no_reparse_points(&canonical_path)?;
    let wide = windows_wide_null(canonical_path.as_os_str());
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(format!(
            "failed to open owned proof directory {}: {}",
            canonical_path.display(),
            std::io::Error::last_os_error()
        ));
    }
    let identity = match directory_identity_from_handle(handle, canonical_path) {
        Ok(value) => value,
        Err(error) => {
            unsafe {
                CloseHandle(handle);
            }
            return Err(error);
        }
    };
    Ok(OfflineProofDirectoryHandle { handle, identity })
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[cfg(target_os = "windows")]
fn revalidate_owned_proof_directory(directory: &OfflineProofDirectoryHandle) -> Result<(), String> {
    assert_existing_path_chain_has_no_reparse_points(&directory.identity.canonical_path)?;
    let held = directory_identity_from_handle(
        directory.handle,
        directory.identity.canonical_path.clone(),
    )?;
    if held != directory.identity {
        return Err(format!(
            "held proof directory identity changed: {}",
            directory.identity.canonical_path.display()
        ));
    }
    let reopened = open_owned_proof_directory(&directory.identity.canonical_path)?;
    if reopened.identity != directory.identity {
        return Err(format!(
            "proof directory path was replaced: {}",
            directory.identity.canonical_path.display()
        ));
    }
    Ok(())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[cfg(target_os = "windows")]
fn offline_proof_root_mutex_name(root: &OfflineProofDirectoryIdentity) -> String {
    format!(
        "Local\\VoxVulgi_OfflineProofRoot_{}_{}",
        root.volume_serial, root.file_id
    )
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[cfg(target_os = "windows")]
fn acquire_offline_proof_root(root: &std::path::Path) -> Result<OfflineProofRootAcquire, String> {
    let root = open_owned_proof_directory(root)?;
    let mutex_name = offline_proof_root_mutex_name(&root.identity);
    let mutex_name = windows_wide_null(std::ffi::OsStr::new(&mutex_name));
    let mutex = unsafe { CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr()) };
    if mutex.is_null() {
        return Err(format!(
            "failed to create offline proof-root mutex: {}",
            std::io::Error::last_os_error()
        ));
    }
    let wait = unsafe { WaitForSingleObject(mutex, 0) };
    match wait {
        WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(OfflineProofRootAcquire::Acquired(
            OfflineProofRootOwnership {
                root,
                mutex,
                abandoned: wait == WAIT_ABANDONED,
            },
        )),
        WAIT_TIMEOUT => {
            unsafe {
                CloseHandle(mutex);
            }
            Ok(OfflineProofRootAcquire::Concurrent)
        }
        WAIT_FAILED => {
            let error = std::io::Error::last_os_error();
            unsafe {
                CloseHandle(mutex);
            }
            Err(format!("offline proof-root mutex wait failed: {error}"))
        }
        other => {
            unsafe {
                CloseHandle(mutex);
            }
            Err(format!(
                "offline proof-root mutex returned unexpected wait state {other}"
            ))
        }
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[cfg(target_os = "windows")]
fn create_or_open_empty_owned_directory(
    path: &std::path::Path,
    label: &str,
) -> Result<OfflineProofDirectoryHandle, String> {
    if path.exists() {
        let metadata = std::fs::symlink_metadata(path)
            .map_err(|error| format!("failed to inspect {label} {}: {error}", path.display()))?;
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || !metadata.is_dir() {
            return Err(format!(
                "{label} is not an owned regular directory: {}",
                path.display()
            ));
        }
        if std::fs::read_dir(path)
            .map_err(|error| format!("failed to enumerate {label} {}: {error}", path.display()))?
            .next()
            .is_some()
        {
            return Err(format!(
                "{label} must be empty before launch: {}",
                path.display()
            ));
        }
    } else {
        std::fs::create_dir(path)
            .map_err(|error| format!("failed to create {label} {}: {error}", path.display()))?;
    }
    open_owned_proof_directory(path)
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[cfg(target_os = "windows")]
fn prepare_offline_localization_output(
    ownership: &OfflineProofRootOwnership,
) -> Result<OfflineProofOutputOwnership, String> {
    revalidate_owned_proof_directory(&ownership.root)?;
    let diagnostics_path = ownership.root.identity.canonical_path.join("diagnostics");
    let diagnostics = if diagnostics_path.exists() {
        open_owned_proof_directory(&diagnostics_path)?
    } else {
        std::fs::create_dir(&diagnostics_path)
            .map_err(|error| format!("failed to create proof diagnostics directory: {error}"))?;
        open_owned_proof_directory(&diagnostics_path)?
    };
    let output_path = diagnostics_path.join("offline_localization_proof");
    let output = create_or_open_empty_owned_directory(
        &output_path,
        "offline localization proof output directory",
    )?;
    revalidate_owned_proof_directory(&ownership.root)?;
    revalidate_owned_proof_directory(&diagnostics)?;
    revalidate_owned_proof_directory(&output)?;
    Ok(OfflineProofOutputOwnership {
        diagnostics,
        output,
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[cfg(target_os = "windows")]
fn prepare_offline_update_seed_output(
    ownership: &OfflineProofRootOwnership,
) -> Result<OfflineProofOutputOwnership, String> {
    revalidate_owned_proof_directory(&ownership.root)?;
    let diagnostics_path = ownership.root.identity.canonical_path.join("diagnostics");
    if !diagnostics_path.exists() {
        std::fs::create_dir(&diagnostics_path)
            .map_err(|error| format!("failed to create seed diagnostics directory: {error}"))?;
    }
    let diagnostics = open_owned_proof_directory(&diagnostics_path)?;
    let output_path = diagnostics_path.join("offline_update_preservation_seed");
    if !output_path.exists() {
        std::fs::create_dir(&output_path)
            .map_err(|error| format!("failed to create update-seed output directory: {error}"))?;
    }
    let output = open_owned_proof_directory(&output_path)?;
    revalidate_owned_proof_directory(&ownership.root)?;
    revalidate_owned_proof_directory(&diagnostics)?;
    revalidate_owned_proof_directory(&output)?;
    Ok(OfflineProofOutputOwnership {
        diagnostics,
        output,
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[cfg(target_os = "windows")]
fn revalidate_offline_localization_ownership(
    root: &OfflineProofRootOwnership,
    output: &OfflineProofOutputOwnership,
) -> Result<(), String> {
    revalidate_owned_proof_directory(&root.root)?;
    revalidate_owned_proof_directory(&output.diagnostics)?;
    revalidate_owned_proof_directory(&output.output)
}

#[cfg(not(feature = "surreal_desktop_build"))]
static OFFLINE_PROOF_RUN_SEQUENCE: AtomicU64 = AtomicU64::new(1);

#[cfg(not(feature = "surreal_desktop_build"))]
fn new_offline_proof_run_id(root: &OfflineProofDirectoryIdentity, started_at_ms: i64) -> String {
    let sequence = OFFLINE_PROOF_RUN_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let mut hash = Sha256::new();
    hash.update(root.volume_serial.as_bytes());
    hash.update(root.file_id.as_bytes());
    hash.update(std::process::id().to_le_bytes());
    hash.update(started_at_ms.to_le_bytes());
    hash.update(sequence.to_le_bytes());
    hash.update(nonce.to_le_bytes());
    hex::encode(&hash.finalize()[..16])
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn cli_arg_value(args: &[String], name: &str) -> Result<String, String> {
    let positions = args
        .iter()
        .enumerate()
        .filter_map(|(index, value)| (value == name).then_some(index))
        .collect::<Vec<_>>();
    if positions.len() != 1 {
        return Err(format!("{name} must be provided exactly once"));
    }
    let value = args
        .get(positions[0] + 1)
        .map(|value| value.trim())
        .filter(|value| !value.is_empty() && !value.starts_with("--"))
        .ok_or_else(|| format!("{name} requires a non-empty value"))?;
    Ok(value.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn parse_offline_localization_proof_cli(
    args: &[String],
) -> Result<Option<OfflineLocalizationProofCli>, String> {
    if !args
        .iter()
        .any(|value| value == OFFLINE_LOCALIZATION_PROOF_FLAG)
    {
        return Ok(None);
    }
    if args
        .iter()
        .any(|value| value == OFFLINE_UPDATE_PRESERVATION_SEED_FLAG)
    {
        return Err(format!(
            "{OFFLINE_LOCALIZATION_PROOF_FLAG} and {OFFLINE_UPDATE_PRESERVATION_SEED_FLAG} are mutually exclusive"
        ));
    }
    if args
        .iter()
        .filter(|value| *value == OFFLINE_LOCALIZATION_PROOF_FLAG)
        .count()
        != 1
    {
        return Err(format!(
            "{OFFLINE_LOCALIZATION_PROOF_FLAG} must be provided exactly once"
        ));
    }
    if !args.iter().any(|value| value == "--agent-headless") {
        return Err(format!(
            "{OFFLINE_LOCALIZATION_PROOF_FLAG} requires --agent-headless"
        ));
    }
    let media_path =
        std::path::PathBuf::from(cli_arg_value(args, OFFLINE_LOCALIZATION_PROOF_MEDIA_ARG)?);
    let proof_root =
        std::path::PathBuf::from(cli_arg_value(args, OFFLINE_LOCALIZATION_PROOF_ROOT_ARG)?);
    let asr_lang = cli_arg_value(args, OFFLINE_LOCALIZATION_PROOF_ASR_LANG_ARG)?;
    if !media_path.is_absolute() {
        return Err(format!(
            "{OFFLINE_LOCALIZATION_PROOF_MEDIA_ARG} must be an absolute path"
        ));
    }
    if !proof_root.is_absolute() {
        return Err(format!(
            "{OFFLINE_LOCALIZATION_PROOF_ROOT_ARG} must be an absolute path"
        ));
    }
    if asr_lang.len() > 16
        || !asr_lang
            .chars()
            .all(|value| value.is_ascii_alphanumeric() || value == '-' || value == '_')
    {
        return Err(format!(
            "{OFFLINE_LOCALIZATION_PROOF_ASR_LANG_ARG} contains unsupported characters"
        ));
    }
    let env_root = std::env::var_os(AGENT_HEADLESS_BASE_DIR_ENV).ok_or_else(|| {
        format!("{AGENT_HEADLESS_BASE_DIR_ENV} is required for {OFFLINE_LOCALIZATION_PROOF_FLAG}")
    })?;
    let env_root = std::path::PathBuf::from(env_root);
    if !env_root.is_absolute()
        || AppPaths::normalize_base_dir(&env_root) != AppPaths::normalize_base_dir(&proof_root)
    {
        return Err(format!(
            "{AGENT_HEADLESS_BASE_DIR_ENV} must exactly match {OFFLINE_LOCALIZATION_PROOF_ROOT_ARG}"
        ));
    }
    Ok(Some(OfflineLocalizationProofCli {
        media_path,
        proof_root,
        asr_lang,
    }))
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn parse_offline_update_preservation_seed_cli(
    args: &[String],
) -> Result<Option<OfflineUpdatePreservationSeedCli>, String> {
    if !args
        .iter()
        .any(|value| value == OFFLINE_UPDATE_PRESERVATION_SEED_FLAG)
    {
        return Ok(None);
    }
    if args
        .iter()
        .filter(|value| *value == OFFLINE_UPDATE_PRESERVATION_SEED_FLAG)
        .count()
        != 1
    {
        return Err(format!(
            "{OFFLINE_UPDATE_PRESERVATION_SEED_FLAG} must be provided exactly once"
        ));
    }
    if args
        .iter()
        .any(|value| value == OFFLINE_LOCALIZATION_PROOF_FLAG)
    {
        return Err(format!(
            "{OFFLINE_UPDATE_PRESERVATION_SEED_FLAG} and {OFFLINE_LOCALIZATION_PROOF_FLAG} are mutually exclusive"
        ));
    }
    if !args.iter().any(|value| value == "--agent-headless") {
        return Err(format!(
            "{OFFLINE_UPDATE_PRESERVATION_SEED_FLAG} requires --agent-headless"
        ));
    }
    let seed_root = std::path::PathBuf::from(cli_arg_value(
        args,
        OFFLINE_UPDATE_PRESERVATION_SEED_ROOT_ARG,
    )?);
    let media_path = std::path::PathBuf::from(cli_arg_value(
        args,
        OFFLINE_UPDATE_PRESERVATION_SEED_MEDIA_ARG,
    )?);
    if !seed_root.is_absolute() {
        return Err(format!(
            "{OFFLINE_UPDATE_PRESERVATION_SEED_ROOT_ARG} must be an absolute path"
        ));
    }
    if !media_path.is_absolute() {
        return Err(format!(
            "{OFFLINE_UPDATE_PRESERVATION_SEED_MEDIA_ARG} must be an absolute path"
        ));
    }
    let env_root = std::env::var_os(AGENT_HEADLESS_BASE_DIR_ENV).ok_or_else(|| {
        format!(
            "{AGENT_HEADLESS_BASE_DIR_ENV} is required for {OFFLINE_UPDATE_PRESERVATION_SEED_FLAG}"
        )
    })?;
    let env_root = std::path::PathBuf::from(env_root);
    if !env_root.is_absolute()
        || AppPaths::normalize_base_dir(&env_root) != AppPaths::normalize_base_dir(&seed_root)
    {
        return Err(format!(
            "{AGENT_HEADLESS_BASE_DIR_ENV} must exactly match {OFFLINE_UPDATE_PRESERVATION_SEED_ROOT_ARG}"
        ));
    }
    Ok(Some(OfflineUpdatePreservationSeedCli {
        seed_root,
        media_path,
    }))
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn offline_update_preservation_seed_receipt_path(root: &std::path::Path) -> std::path::PathBuf {
    root.join("diagnostics")
        .join("offline_update_preservation_seed")
        .join("seed_receipt.json")
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[cfg(target_os = "windows")]
fn run_offline_update_preservation_seed_one_shot(
    paths: &AppPaths,
    database: &db::AppDatabase,
    cli: OfflineUpdatePreservationSeedCli,
    root: &OfflineProofRootOwnership,
    output: OfflineProofOutputOwnership,
) -> i32 {
    let receipt_path = offline_update_preservation_seed_receipt_path(&cli.seed_root);
    if let Err(error) = revalidate_offline_localization_ownership(root, &output) {
        eprintln!("update-preservation seed ownership changed before receipt cleanup: {error}");
        return OFFLINE_UPDATE_PRESERVATION_SEED_EXIT_RECEIPT_FAILED;
    }
    if receipt_path.is_file() {
        if let Err(error) = std::fs::remove_file(&receipt_path) {
            eprintln!("failed to remove stale update-preservation receipt: {error}");
            return OFFLINE_UPDATE_PRESERVATION_SEED_EXIT_RECEIPT_FAILED;
        }
    }
    let seed_result =
        voxvulgi_engine::offline_update_preservation_seed::seed_offline_update_preservation_state(
            paths,
            &cli.media_path,
            &receipt_path,
        );
    let drain_result = database.shutdown_and_drain(db::SHUTDOWN_DRAIN_TIMEOUT);
    match (seed_result, drain_result) {
        (Ok(_), Ok(_)) => {
            match revalidate_offline_localization_ownership(root, &output) {
                Ok(()) => 0,
                Err(error) => {
                    eprintln!("update-preservation seed ownership changed before receipt acceptance: {error}");
                    OFFLINE_UPDATE_PRESERVATION_SEED_EXIT_RECEIPT_FAILED
                }
            }
        }
        (seed, drain) => {
            let _ = std::fs::remove_file(&receipt_path);
            if let Err(error) = seed {
                eprintln!("offline update-preservation seed failed: {error}");
            }
            if let Err(error) = drain {
                eprintln!("offline update-preservation database drain failed: {error}");
            }
            OFFLINE_UPDATE_PRESERVATION_SEED_EXIT_FAILED
        }
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[cfg(target_os = "windows")]
fn assert_offline_localization_prelaunch_state(
    ownership: &OfflineProofRootOwnership,
) -> Result<(), String> {
    revalidate_owned_proof_directory(&ownership.root)?;
    let db_dir = ownership.root.identity.canonical_path.join("db");
    if db_dir.exists() {
        let db = open_owned_proof_directory(&db_dir)?;
        if std::fs::read_dir(&db_dir)
            .map_err(|error| format!("failed to enumerate proof database directory: {error}"))?
            .next()
            .is_some()
        {
            return Err(format!(
                "offline localization proof requires a new empty database directory; {} already contains state",
                db_dir.display()
            ));
        }
        revalidate_owned_proof_directory(&db)?;
    }
    let diagnostics = ownership.root.identity.canonical_path.join("diagnostics");
    if !diagnostics.exists() {
        return Ok(());
    }
    let diagnostics_handle = open_owned_proof_directory(&diagnostics)?;
    let output = diagnostics.join("offline_localization_proof");
    if output.exists() {
        let output_handle = open_owned_proof_directory(&output)?;
        if std::fs::read_dir(&output)
            .map_err(|error| format!("failed to enumerate proof output directory: {error}"))?
            .next()
            .is_some()
        {
            return Err(format!(
                "offline localization proof output must be empty before launch: {}",
                output.display()
            ));
        }
        revalidate_owned_proof_directory(&output_handle)?;
    }
    revalidate_owned_proof_directory(&diagnostics_handle)
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[cfg(target_os = "windows")]
fn assert_exact_offline_localization_output_membership(
    ownership: &OfflineProofOutputOwnership,
) -> Result<(), String> {
    revalidate_owned_proof_directory(&ownership.output)?;
    let expected = std::collections::BTreeSet::from([
        "localization_export.zip".to_string(),
        "localized_dub.mkv".to_string(),
        "localized_dub.wav".to_string(),
        "proof_summary.json".to_string(),
        "terminal_status.json".to_string(),
        "voice_report.json".to_string(),
    ]);
    let mut observed = std::collections::BTreeSet::new();
    for entry in std::fs::read_dir(&ownership.output.identity.canonical_path)
        .map_err(|error| format!("failed to enumerate final proof outputs: {error}"))?
    {
        let entry = entry.map_err(|error| format!("failed to read final proof output: {error}"))?;
        use std::os::windows::fs::MetadataExt;
        let metadata = std::fs::symlink_metadata(entry.path())
            .map_err(|error| format!("failed to inspect final proof output: {error}"))?;
        if !metadata.is_file()
            || metadata.len() == 0
            || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || entry
                .file_type()
                .map_err(|error| error.to_string())?
                .is_symlink()
        {
            return Err(format!(
                "final proof output is not a nonempty regular file: {}",
                entry.path().display()
            ));
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "final proof output name is not Unicode".to_string())?;
        observed.insert(name);
    }
    if observed != expected {
        return Err(format!(
            "final proof output membership mismatch: expected {:?}, observed {:?}",
            expected, observed
        ));
    }
    revalidate_owned_proof_directory(&ownership.output)
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn write_offline_localization_terminal_status(
    path: &std::path::Path,
    status: &OfflineLocalizationProofTerminalStatus,
) -> Result<(), String> {
    let body = serde_json::to_string_pretty(status).map_err(|error| error.to_string())?;
    voxvulgi_engine::persistence::atomic_write_text(path, &format!("{body}\n"))
        .map_err(|error| error.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[cfg(target_os = "windows")]
fn prepare_offline_localization_proof_one_shot(
    cli: &OfflineLocalizationProofCli,
    root: &OfflineProofRootOwnership,
) -> Result<
    (
        OfflineProofOutputOwnership,
        OfflineLocalizationProofTerminalStatus,
        std::path::PathBuf,
    ),
    String,
> {
    let started_at_ms = now_epoch_ms_i64();
    assert_offline_localization_prelaunch_state(root)?;
    let media_path = std::fs::canonicalize(&cli.media_path)
        .map_err(|error| format!("proof media cannot be opened: {error}"))?;
    if !media_path.is_file() {
        return Err(format!(
            "proof media is not a local file: {}",
            media_path.display()
        ));
    }
    let media_sha256 = sha256_hex_file(&media_path)
        .map_err(|error| format!("proof media hashing failed: {error}"))?;
    let output = prepare_offline_localization_output(root)?;
    let output_dir = output.output.identity.canonical_path.clone();
    let summary_path = output_dir.join("proof_summary.json");
    let terminal_path = output_dir.join("terminal_status.json");
    let proof_run_id = new_offline_proof_run_id(&root.root.identity, started_at_ms);
    let base_status = OfflineLocalizationProofTerminalStatus {
        schema_version: 2,
        kind: "voxvulgi_offline_localization_proof_terminal",
        outcome: "running".to_string(),
        exit_code: None,
        proof_root: root
            .root
            .identity
            .canonical_path
            .to_string_lossy()
            .to_string(),
        proof_media_path: media_path.to_string_lossy().to_string(),
        proof_media_sha256: media_sha256,
        proof_summary_path: summary_path.to_string_lossy().to_string(),
        proof_summary_sha256: None,
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        engine_version: voxvulgi_engine::diagnostics::engine_version().to_string(),
        started_at_ms,
        finished_at_ms: None,
        error: None,
        proof_run_id,
        owner_pid: std::process::id(),
        proof_root_canonical_path: root
            .root
            .identity
            .canonical_path
            .to_string_lossy()
            .to_string(),
        proof_root_volume_serial: root.root.identity.volume_serial.clone(),
        proof_root_file_id: root.root.identity.file_id.clone(),
        proof_output_dir_canonical_path: output_dir.to_string_lossy().to_string(),
        proof_output_dir_volume_serial: output.output.identity.volume_serial.clone(),
        proof_output_dir_file_id: output.output.identity.file_id.clone(),
    };
    revalidate_offline_localization_ownership(root, &output)?;
    write_offline_localization_terminal_status(&terminal_path, &base_status)
        .map_err(|error| format!("failed to write running proof status: {error}"))?;
    revalidate_offline_localization_ownership(root, &output)?;
    Ok((output, base_status, media_path))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[cfg(target_os = "windows")]
fn run_offline_localization_proof_one_shot(
    paths: &AppPaths,
    database: &db::AppDatabase,
    cli: OfflineLocalizationProofCli,
    root: &OfflineProofRootOwnership,
    output: OfflineProofOutputOwnership,
    base_status: OfflineLocalizationProofTerminalStatus,
    media_path: std::path::PathBuf,
) -> i32 {
    let output_dir = output.output.identity.canonical_path.clone();
    let summary_path = output_dir.join("proof_summary.json");
    let terminal_path = output_dir.join("terminal_status.json");
    let media_sha256 = base_status.proof_media_sha256.clone();
    if let Err(error) = revalidate_offline_localization_ownership(root, &output) {
        eprintln!("offline proof ownership changed before execution: {error}");
        return OFFLINE_LOCALIZATION_PROOF_EXIT_FAILED;
    }

    let proof_result =
        voxvulgi_engine::localization_offline_proof::run_offline_localization_proof_at(
            paths,
            voxvulgi_engine::localization_offline_proof::OfflineLocalizationProofRequest {
                media_path: media_path.to_string_lossy().to_string(),
                asr_lang: Some(cli.asr_lang),
                proof_run_id: base_status.proof_run_id.clone(),
                proof_started_at_ms: base_status.started_at_ms,
            },
            output_dir.clone(),
        );
    let drain_result = database.shutdown_and_drain(db::SHUTDOWN_DRAIN_TIMEOUT);
    let outcome = match (proof_result, drain_result) {
        (Ok(summary), Ok(())) => {
            if let Err(error) = revalidate_offline_localization_ownership(root, &output) {
                Err(format!(
                    "proof ownership changed before final validation: {error}"
                ))
            } else if summary.proof_summary_path != summary_path.to_string_lossy().as_ref()
                || !summary_path.is_file()
                || summary.media_path != media_path.to_string_lossy().as_ref()
                || !summary.media_sha256.eq_ignore_ascii_case(&media_sha256)
                || summary.outcome != "succeeded"
            {
                Err("proof summary postconditions did not match the one-shot request".to_string())
            } else {
                assert_exact_offline_localization_output_membership(&output).and_then(|()| {
                    sha256_hex_file(&summary_path).map(|summary_sha256| (summary, summary_sha256))
                })
            }
        }
        (Err(error), Ok(())) => Err(error.to_string()),
        (Ok(_), Err(error)) => Err(format!("database drain failed after proof: {error}")),
        (Err(proof_error), Err(drain_error)) => Err(format!(
            "{proof_error}; database drain also failed: {drain_error}"
        )),
    };

    match outcome {
        Ok((summary, summary_sha256)) => {
            let success = OfflineLocalizationProofTerminalStatus {
                outcome: "succeeded".to_string(),
                exit_code: Some(0),
                proof_summary_sha256: Some(summary_sha256),
                finished_at_ms: Some(now_epoch_ms_i64()),
                engine_version: summary.engine_version,
                ..base_status
            };
            if let Err(error) = revalidate_offline_localization_ownership(root, &output) {
                eprintln!("proof ownership changed before success publication: {error}");
                return OFFLINE_LOCALIZATION_PROOF_EXIT_RECEIPT_FAILED;
            }
            match write_offline_localization_terminal_status(&terminal_path, &success) {
                Ok(()) => match revalidate_offline_localization_ownership(root, &output) {
                    Ok(()) => 0,
                    Err(error) => {
                        eprintln!("proof ownership changed after success publication: {error}");
                        OFFLINE_LOCALIZATION_PROOF_EXIT_RECEIPT_FAILED
                    }
                },
                Err(error) => {
                    eprintln!("failed to write terminal success status: {error}");
                    OFFLINE_LOCALIZATION_PROOF_EXIT_RECEIPT_FAILED
                }
            }
        }
        Err(error) => {
            let failed = OfflineLocalizationProofTerminalStatus {
                outcome: "failed".to_string(),
                exit_code: Some(OFFLINE_LOCALIZATION_PROOF_EXIT_FAILED),
                finished_at_ms: Some(now_epoch_ms_i64()),
                error: Some(error.clone()),
                ..base_status
            };
            if let Err(ownership_error) = revalidate_offline_localization_ownership(root, &output) {
                eprintln!("{error}; proof ownership changed before failure publication: {ownership_error}");
                OFFLINE_LOCALIZATION_PROOF_EXIT_RECEIPT_FAILED
            } else if let Err(receipt_error) =
                write_offline_localization_terminal_status(&terminal_path, &failed)
            {
                eprintln!("{error}; failed to write terminal failure status: {receipt_error}");
                OFFLINE_LOCALIZATION_PROOF_EXIT_RECEIPT_FAILED
            } else {
                eprintln!("{error}");
                OFFLINE_LOCALIZATION_PROOF_EXIT_FAILED
            }
        }
    }
}

#[cfg(test)]
mod offline_localization_proof_cli_tests {
    use super::*;

    static ENV_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

    #[cfg(target_os = "windows")]
    fn wait_for_file(path: &std::path::Path, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while !path.is_file() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(path.is_file(), "timed out waiting for {}", path.display());
    }

    #[cfg(target_os = "windows")]
    fn create_junction(link: &std::path::Path, target: &std::path::Path) {
        use std::os::windows::process::CommandExt;
        let status = std::process::Command::new("cmd.exe")
            .args([
                "/d",
                "/c",
                "mklink",
                "/J",
                link.to_string_lossy().as_ref(),
                target.to_string_lossy().as_ref(),
            ])
            .creation_flags(0x08000000)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .expect("launch mklink");
        assert!(status.success(), "mklink /J failed with {status}");
    }

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[cfg(target_os = "windows")]
    #[test]
    fn offline_proof_root_owner_child_process_probe() {
        let Some(root) = std::env::var_os("VOXVULGI_OFFLINE_PROOF_TEST_CHILD_ROOT") else {
            return;
        };
        let marker = std::path::PathBuf::from(
            std::env::var_os("VOXVULGI_OFFLINE_PROOF_TEST_CHILD_MARKER").expect("child marker"),
        );
        let mode = std::env::var("VOXVULGI_OFFLINE_PROOF_TEST_CHILD_MODE")
            .unwrap_or_else(|_| "hold".to_string());
        let ownership =
            match acquire_offline_proof_root(std::path::Path::new(&root)).expect("child acquire") {
                OfflineProofRootAcquire::Acquired(value) => value,
                OfflineProofRootAcquire::Concurrent => panic!("child unexpectedly contended"),
            };
        std::fs::write(&marker, b"owned").expect("write child marker");
        if mode == "abandon" {
            std::thread::sleep(Duration::from_secs(2));
            std::mem::forget(ownership);
            std::process::exit(0);
        }
        std::thread::sleep(Duration::from_secs(3));
        drop(ownership);
    }

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[cfg(target_os = "windows")]
    #[test]
    fn root_wide_mutex_rejects_contender_and_accepts_clean_abandoned_owner() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("root");
        std::fs::create_dir(&root).expect("root");
        let test_exe = std::env::current_exe().expect("test exe");
        let test_name =
            "offline_localization_proof_cli_tests::offline_proof_root_owner_child_process_probe";

        let marker = dir.path().join("owner_ready");
        let mut owner = voxvulgi_engine::cmd::command(&test_exe)
            .args([test_name, "--exact", "--nocapture"])
            .env("VOXVULGI_OFFLINE_PROOF_TEST_CHILD_ROOT", &root)
            .env("VOXVULGI_OFFLINE_PROOF_TEST_CHILD_MARKER", &marker)
            .env("VOXVULGI_OFFLINE_PROOF_TEST_CHILD_MODE", "hold")
            .spawn()
            .expect("spawn owner");
        wait_for_file(&marker, Duration::from_secs(10));
        assert!(matches!(
            acquire_offline_proof_root(&root).expect("contender acquire"),
            OfflineProofRootAcquire::Concurrent
        ));
        assert_eq!(std::fs::read_dir(&root).expect("root entries").count(), 0);
        assert!(owner.wait().expect("owner exit").success());

        let abandoned_marker = dir.path().join("abandoned_ready");
        let mut abandoned_owner = voxvulgi_engine::cmd::command(&test_exe)
            .args([test_name, "--exact", "--nocapture"])
            .env("VOXVULGI_OFFLINE_PROOF_TEST_CHILD_ROOT", &root)
            .env(
                "VOXVULGI_OFFLINE_PROOF_TEST_CHILD_MARKER",
                &abandoned_marker,
            )
            .env("VOXVULGI_OFFLINE_PROOF_TEST_CHILD_MODE", "abandon")
            .spawn()
            .expect("spawn abandoned owner");
        wait_for_file(&abandoned_marker, Duration::from_secs(2));
        let identity = open_owned_proof_directory(&root).expect("root identity");
        let mutex_name = windows_wide_null(std::ffi::OsStr::new(&offline_proof_root_mutex_name(
            &identity.identity,
        )));
        let waiting_successor = unsafe { CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr()) };
        assert!(!waiting_successor.is_null());
        assert_eq!(
            unsafe { WaitForSingleObject(waiting_successor, 0) },
            WAIT_TIMEOUT
        );
        assert!(abandoned_owner
            .wait()
            .expect("abandoned owner exit")
            .success());
        assert_eq!(
            unsafe { WaitForSingleObject(waiting_successor, 5_000) },
            WAIT_ABANDONED
        );
        unsafe {
            let _ = ReleaseMutex(waiting_successor);
            CloseHandle(waiting_successor);
        }
        drop(identity);
        let successor = match acquire_offline_proof_root(&root).expect("fresh successor acquire") {
            OfflineProofRootAcquire::Acquired(value) => value,
            OfflineProofRootAcquire::Concurrent => panic!("fresh successor remained contended"),
        };
        assert!(!successor.abandoned);
        assert_eq!(std::fs::read_dir(&root).expect("root entries").count(), 0);
    }

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[cfg(target_os = "windows")]
    #[test]
    fn dirty_database_and_output_are_rejected_without_mutation() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("root");
        let db = root.join("db").join("app.sqlite");
        std::fs::create_dir_all(db.parent().expect("db parent")).expect("db dir");
        std::fs::write(&db, b"historical-proof-database").expect("db bytes");
        let ownership = match acquire_offline_proof_root(&root).expect("ownership") {
            OfflineProofRootAcquire::Acquired(value) => value,
            OfflineProofRootAcquire::Concurrent => panic!("unexpected contention"),
        };
        let before = std::fs::read(&db).expect("db before");
        assert!(assert_offline_localization_prelaunch_state(&ownership).is_err());
        assert_eq!(std::fs::read(&db).expect("db after"), before);

        std::fs::remove_file(&db).expect("remove db");
        let output = root.join("diagnostics").join("offline_localization_proof");
        std::fs::create_dir_all(&output).expect("output");
        let sentinel = output.join("stale.bin");
        std::fs::write(&sentinel, b"stale-proof-output").expect("sentinel");
        let before = std::fs::read(&sentinel).expect("sentinel before");
        assert!(assert_offline_localization_prelaunch_state(&ownership).is_err());
        assert_eq!(std::fs::read(&sentinel).expect("sentinel after"), before);
    }

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[cfg(target_os = "windows")]
    #[test]
    fn junction_matrix_and_post_validation_swap_are_rejected_without_outside_mutation() {
        let dir = tempfile::tempdir().expect("tempdir");
        let outside = dir.path().join("outside");
        std::fs::create_dir(&outside).expect("outside");
        let sentinel = outside.join("sentinel.bin");
        std::fs::write(&sentinel, b"outside-sentinel").expect("sentinel");
        let expected = std::fs::read(&sentinel).expect("sentinel before");

        let root_link = dir.path().join("root_link");
        create_junction(&root_link, &outside);
        assert!(open_owned_proof_directory(&root_link).is_err());
        assert_eq!(
            std::fs::read(&sentinel).expect("root link sentinel"),
            expected
        );

        let root = dir.path().join("root");
        std::fs::create_dir(&root).expect("root");
        let diagnostics = root.join("diagnostics");
        create_junction(&diagnostics, &outside);
        let ownership = match acquire_offline_proof_root(&root).expect("root ownership") {
            OfflineProofRootAcquire::Acquired(value) => value,
            OfflineProofRootAcquire::Concurrent => panic!("unexpected contention"),
        };
        assert!(prepare_offline_localization_output(&ownership).is_err());
        assert_eq!(
            std::fs::read(&sentinel).expect("diagnostics sentinel"),
            expected
        );
        std::fs::remove_dir(&diagnostics).expect("remove diagnostics junction");

        std::fs::create_dir(&diagnostics).expect("diagnostics dir");
        let output = diagnostics.join("offline_localization_proof");
        create_junction(&output, &outside);
        assert!(prepare_offline_localization_output(&ownership).is_err());
        assert_eq!(std::fs::read(&sentinel).expect("output sentinel"), expected);
        std::fs::remove_dir(&output).expect("remove output junction");

        let prepared = prepare_offline_localization_output(&ownership).expect("prepared output");
        assert!(std::fs::rename(&diagnostics, root.join("diagnostics_replaced")).is_err());
        revalidate_offline_localization_ownership(&ownership, &prepared)
            .expect("held identities remain valid");
        assert_eq!(std::fs::read(&sentinel).expect("swap sentinel"), expected);
    }

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test]
    fn parser_requires_headless_and_exact_explicit_root() {
        let _guard = ENV_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let previous = std::env::var_os(AGENT_HEADLESS_BASE_DIR_ENV);
        let proof_root = if cfg!(windows) {
            r"C:\proof-root"
        } else {
            "/proof-root"
        };
        let other_root = if cfg!(windows) {
            r"C:\other-root"
        } else {
            "/other-root"
        };
        let media_path = if cfg!(windows) {
            r"C:\media\sample.mkv"
        } else {
            "/media/sample.mkv"
        };
        std::env::set_var(AGENT_HEADLESS_BASE_DIR_ENV, proof_root);
        let args = [
            "VoxVulgi.exe",
            "--agent-headless",
            OFFLINE_LOCALIZATION_PROOF_FLAG,
            OFFLINE_LOCALIZATION_PROOF_MEDIA_ARG,
            media_path,
            OFFLINE_LOCALIZATION_PROOF_ROOT_ARG,
            proof_root,
            OFFLINE_LOCALIZATION_PROOF_ASR_LANG_ARG,
            "ko",
        ]
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
        let parsed = parse_offline_localization_proof_cli(&args)
            .expect("valid args")
            .expect("proof args");
        assert_eq!(parsed.proof_root, std::path::PathBuf::from(proof_root));
        let without_headless = args
            .iter()
            .filter(|value| value.as_str() != "--agent-headless")
            .cloned()
            .collect::<Vec<_>>();
        assert!(parse_offline_localization_proof_cli(&without_headless).is_err());
        let wrong_root = args
            .iter()
            .map(|value| {
                if value == proof_root {
                    other_root.to_string()
                } else {
                    value.clone()
                }
            })
            .collect::<Vec<_>>();
        assert!(parse_offline_localization_proof_cli(&wrong_root).is_err());
        match previous {
            Some(value) => std::env::set_var(AGENT_HEADLESS_BASE_DIR_ENV, value),
            None => std::env::remove_var(AGENT_HEADLESS_BASE_DIR_ENV),
        }
    }

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test]
    fn update_seed_parser_requires_headless_exact_root_and_exclusive_mode() {
        let _guard = ENV_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let previous = std::env::var_os(AGENT_HEADLESS_BASE_DIR_ENV);
        let seed_root = if cfg!(windows) {
            r"C:\proof\update_seed"
        } else {
            "/proof/update_seed"
        };
        let media_path = if cfg!(windows) {
            r"C:\media\sample.mkv"
        } else {
            "/media/sample.mkv"
        };
        std::env::set_var(AGENT_HEADLESS_BASE_DIR_ENV, seed_root);
        let args = [
            "VoxVulgi.exe",
            "--agent-headless",
            OFFLINE_UPDATE_PRESERVATION_SEED_FLAG,
            OFFLINE_UPDATE_PRESERVATION_SEED_ROOT_ARG,
            seed_root,
            OFFLINE_UPDATE_PRESERVATION_SEED_MEDIA_ARG,
            media_path,
        ]
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
        let parsed = parse_offline_update_preservation_seed_cli(&args)
            .expect("valid seed args")
            .expect("seed mode");
        assert_eq!(parsed.seed_root, std::path::PathBuf::from(seed_root));
        let without_headless = args
            .iter()
            .filter(|value| value.as_str() != "--agent-headless")
            .cloned()
            .collect::<Vec<_>>();
        assert!(parse_offline_update_preservation_seed_cli(&without_headless).is_err());
        let mut mixed = args.clone();
        mixed.push(OFFLINE_LOCALIZATION_PROOF_FLAG.to_string());
        assert!(parse_offline_update_preservation_seed_cli(&mixed).is_err());
        match previous {
            Some(value) => std::env::set_var(AGENT_HEADLESS_BASE_DIR_ENV, value),
            None => std::env::remove_var(AGENT_HEADLESS_BASE_DIR_ENV),
        }
    }

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test]
    fn terminal_receipt_is_atomic_utf8_without_bom() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("terminal_status.json");
        let status = OfflineLocalizationProofTerminalStatus {
            schema_version: 2,
            kind: "voxvulgi_offline_localization_proof_terminal",
            outcome: "succeeded".to_string(),
            exit_code: Some(0),
            proof_root: dir.path().to_string_lossy().to_string(),
            proof_media_path: r"C:\media\sample.mkv".to_string(),
            proof_media_sha256: "A".repeat(64),
            proof_summary_path: dir
                .path()
                .join("proof_summary.json")
                .to_string_lossy()
                .to_string(),
            proof_summary_sha256: Some("B".repeat(64)),
            app_version: "1.2.3".to_string(),
            engine_version: "1.2.3".to_string(),
            started_at_ms: 10,
            finished_at_ms: Some(20),
            error: None,
            proof_run_id: "c".repeat(32),
            owner_pid: std::process::id(),
            proof_root_canonical_path: dir.path().to_string_lossy().to_string(),
            proof_root_volume_serial: "1234ABCD".to_string(),
            proof_root_file_id: "D".repeat(32),
            proof_output_dir_canonical_path: dir.path().to_string_lossy().to_string(),
            proof_output_dir_volume_serial: "1234ABCD".to_string(),
            proof_output_dir_file_id: "E".repeat(32),
        };
        write_offline_localization_terminal_status(&path, &status).expect("write status");
        let bytes = std::fs::read(&path).expect("read status");
        assert!(!bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).expect("parse status");
        assert_eq!(parsed["outcome"], "succeeded");
        assert_eq!(parsed["proof_media_sha256"], "A".repeat(64));
        assert_eq!(parsed["proof_summary_sha256"], "B".repeat(64));
        let siblings = std::fs::read_dir(dir.path())
            .expect("read dir")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .collect::<Vec<_>>();
        assert_eq!(siblings, vec!["terminal_status.json"]);
    }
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
#[cfg(not(feature = "surreal_desktop_build"))]
static YOUTUBE_RETENTION_WORKER_RUNNING: AtomicBool = AtomicBool::new(false);
#[cfg(not(feature = "surreal_desktop_build"))]
static YOUTUBE_RETENTION_WORKER_CANCELLED: AtomicBool = AtomicBool::new(false);
#[cfg(not(feature = "surreal_desktop_build"))]
static YOUTUBE_RETENTION_WORKER_WAKE: OnceLock<(Mutex<()>, std::sync::Condvar)> = OnceLock::new();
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

        for stream in listener.incoming() {
            match stream {
                Ok(mut stream) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                    std::thread::spawn(move || {
                        handle_agent_request(&mut stream);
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

#[cfg(not(feature = "surreal_desktop_build"))]
/// WP-0252 Item 2a: write the stop sentinel the watcher supervisor polls, so it exits
/// promptly on graceful app shutdown (the PID-liveness gate is the freeze-proof backstop).
fn signal_watcher_stop() {
    if let Some(dir) = AGENT_BRIDGE_FILES_DIR.get() {
        let watch_root = dir.join("diagnostics").join("external_watch");
        let _ = std::fs::create_dir_all(&watch_root);
        let _ = std::fs::write(watch_root.join("stop.flag"), "stop\n");
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
/// WP-0252 Item 2a: launch the bundled external-watcher supervisor detached (no window,
/// not in the app's console/job group) so it survives a WebView freeze, relaunches the
/// watcher if it crashes while the app PID is alive, and exits when the app exits. Lives
/// next to `desktop.exe` under `resource_dir/watcher/`.
#[cfg(windows)]
fn spawn_watcher_supervisor(resource_dir: &std::path::Path, app_data_dir: &std::path::Path) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    let watcher_dir = resource_dir.join("watcher");
    let supervisor = watcher_dir.join("vv_watch_supervisor.ps1");
    if !supervisor.is_file() {
        return;
    }
    let _ = std::process::Command::new("powershell.exe")
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            &supervisor.to_string_lossy(),
            "-AppPid",
            &std::process::id().to_string(),
            "-AppDataDir",
            &app_data_dir.to_string_lossy(),
            "-WatcherDir",
            &watcher_dir.to_string_lossy(),
        ])
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .spawn();
}

#[cfg(not(windows))]
fn spawn_watcher_supervisor(_resource_dir: &std::path::Path, _app_data_dir: &std::path::Path) {}

#[cfg(not(feature = "surreal_desktop_build"))]
/// Default ON; operator can disable without a rebuild via `config/watcher_enabled.txt`
/// containing `0`/`false`/`off`/`no`.
fn watcher_enabled(paths: &AppPaths) -> bool {
    match std::fs::read_to_string(paths.config_dir().join("watcher_enabled.txt")) {
        Ok(value) => {
            let t = value.trim().to_ascii_lowercase();
            !(t == "0" || t == "false" || t == "off" || t == "no")
        }
        Err(_) => true,
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn copy_dir_recursive(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

#[cfg(not(feature = "surreal_desktop_build"))]
/// WP-0252 Item 1 (self-contained CosyVoice): seed the ~3 MB CosyVoice runtime code
/// (the `cosyvoice` package + Matcha-TTS + prompt assets, pinned commit) from the bundled
/// resource into app-data on first run, so the engine install fn (which downloads the venv
/// + model on demand) has the code it needs. Never clobbers an existing checkout/install.
fn seed_cosyvoice_backend_if_missing(
    resource_dir: &std::path::Path,
    app_data_dir: &std::path::Path,
) {
    let src = resource_dir.join("voice_backends_seed").join("cosyvoice");
    let dst = app_data_dir.join("voice_backends").join("cosyvoice");
    let marker = |root: &std::path::Path| root.join("cosyvoice").join("cli").join("cosyvoice.py");
    if marker(&dst).is_file() {
        return; // already present (full checkout or prior seed) — do not overwrite
    }
    if !marker(&src).is_file() {
        return; // seed resource absent (e.g. a dev build without the resource)
    }
    let _ = copy_dir_recursive(&src, &dst);
}

fn handle_agent_request(stream: &mut std::net::TcpStream) {
    use std::io::{BufRead, BufReader, Read, Write};

    let mut reader = BufReader::new(stream.try_clone().unwrap_or_else(|_| return_dummy_stream()));
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }
    let parts: Vec<&str> = request_line.trim().split_whitespace().collect();
    if parts.len() < 2 {
        return;
    }
    let method = parts[0];
    let path = parts[1];

    // Read headers to find Content-Length
    let mut content_length: usize = 0;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).is_err() || header.trim().is_empty() {
            break;
        }
        let lower = header.to_ascii_lowercase();
        if lower.starts_with("content-length:") {
            content_length = lower
                .trim_start_matches("content-length:")
                .trim()
                .parse()
                .unwrap_or(0);
        }
    }

    // WP-0354 MT-04: a SurrealDB build has only the SurrealDB bridge, whatever the startup state.
    let surreal_bridge = cfg!(feature = "surreal_desktop_build") || surreal_desktop_mode::active();
    let agent_body_limit = if (surreal_trial_mode::active() || surreal_bridge) && path == "/agent/command" {
        128 * 1024
    } else {
        16 * 1024
    };
    if matches!(path, "/agent/command" | "/agent/ui_audit" | "/agent/ui_action") && content_length > agent_body_limit {
        let _ = stream.write_all(b"HTTP/1.1 413 Payload Too Large\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }
    // Read body
    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        let _ = reader.read_exact(&mut body);
    }
    let body_str = String::from_utf8_lossy(&body);

    // WP-0224: handle CORS preflight (OPTIONS) for every route — Workers in
    // the WebView post `Content-Type: application/json` which triggers a
    // browser preflight. Returning 404 here was silently blocking the
    // follow-up POST and producing the v0.1.18-v0.1.22 "Worker alive but
    // never reaches the bridge" pattern.
    let (status, response_body) = if method == "OPTIONS" {
        ("204 No Content", String::new())
    } else if surreal_bridge {
        surreal_desktop_mode::bridge_route(method, path, &body_str)
    } else {
        #[cfg(feature = "surreal_desktop_build")]
        unreachable!("the SurrealDB desktop routes every bridge request");
        #[cfg(not(feature = "surreal_desktop_build"))]
        match (method, path) {
            ("GET", "/agent/health") => ("200 OK", r#"{"status":"ok"}"#.to_string()),
            ("GET", "/agent/capabilities" | "/agent/manual") if surreal_trial_mode::active() =>
                ("200 OK", surreal_trial_mode::catalog().to_string()),
            ("POST", "/agent/command") if surreal_trial_mode::active() =>
                surreal_trial_mode::handle_command(&body_str),
            ("GET", "/agent/manual") => ("200 OK", agent_control::catalog().to_string()),
            ("GET", "/agent/capabilities") => ("200 OK", agent_control::capabilities().to_string()),
            ("POST", "/agent/command") => agent_control::handle(&body_str),
            ("GET", "/agent/state") => ("200 OK", agent_handle_state()),
            // WP-0261: read-only per-subscription activity so an external monitor can see
            // subscription refresh + fan-out progress without stealing focus.
            ("GET", "/agent/subscriptions_activity") => agent_handle_subscriptions_activity(),
            // WP-0270: canonical scheduler-track state. This deliberately shares the engine
            // producer used by the Jobs controls and diagnostics instead of grouping rendered
            // rows or duplicating gate calculations on the bridge thread.
            ("GET", "/agent/jobs_tracks") => agent_handle_jobs_tracks(),
            ("GET", "/agent/provider_verify") => agent_handle_provider_verify_status(),
            ("GET", "/agent/localization_offline_proof") => {
                agent_handle_localization_offline_proof_status()
            }
            ("POST", "/agent/navigate") => agent_handle_navigate(&body_str),
            ("POST", "/agent/snapshot") => agent_handle_snapshot(&body_str),
            ("POST", "/agent/dump") => agent_handle_dump(&body_str),
            ("POST", "/agent/ui_audit") => agent_handle_ui_request("audit", &body_str),
            ("POST", "/agent/ui_action") => agent_handle_ui_request("action", &body_str),
            ("POST", "/agent/subscription_status") => agent_handle_subscription_status(&body_str),
            ("POST", "/agent/freeze_event") => agent_handle_freeze_event(&body_str),
            ("POST", "/agent/freeze_dump") => agent_handle_freeze_dump(&body_str),
            ("POST", "/agent/provider_verify") => agent_handle_provider_verify_start(),
            ("POST", "/agent/localization_offline_proof") => {
                agent_handle_localization_offline_proof_start(&body_str)
            }
            _ => ("404 Not Found", r#"{"error":"not found"}"#.to_string()),
        }
    };

    // WP-0224: add CORS headers to every response so the freeze-detector
    // Worker (origin `http://tauri.localhost`) can POST to the bridge on
    // `127.0.0.1:<port>`. Localhost-only listener means `*` is safe.
    let response = format!(
        "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\nAccess-Control-Max-Age: 86400\r\nConnection: close\r\n\r\n{}",
        status,
        response_body.len(),
        response_body
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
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

#[cfg(not(feature = "surreal_desktop_build"))]
fn agent_headless_isolated_app_paths() -> Result<AppPaths, (&'static str, String)> {
    let paths = agent_headless_app_paths()?;
    let configured = std::env::var_os(AGENT_HEADLESS_BASE_DIR_ENV).ok_or_else(|| {
        (
            "409 Conflict",
            serde_json::json!({
                "error": format!(
                    "{} is required for installed-app localization proof; refusing the operator profile",
                    AGENT_HEADLESS_BASE_DIR_ENV
                )
            })
            .to_string(),
        )
    })?;
    let configured = std::path::PathBuf::from(configured);
    if !configured.is_absolute()
        || AppPaths::normalize_base_dir(&configured)
            != AppPaths::normalize_base_dir(&paths.base_dir)
    {
        return Err((
            "409 Conflict",
            serde_json::json!({
                "error": format!(
                    "{} does not match the active isolated app-data root",
                    AGENT_HEADLESS_BASE_DIR_ENV
                )
            })
            .to_string(),
        ));
    }
    Ok(paths)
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

#[cfg(not(feature = "surreal_desktop_build"))]
fn agent_handle_localization_offline_proof_status() -> (&'static str, String) {
    if let Err(response) = agent_headless_isolated_app_paths() {
        return response;
    }
    let status = agent_localization_offline_proof_status()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    match serde_json::to_string(&status) {
        Ok(body) => ("200 OK", body),
        Err(error) => (
            "500 Internal Server Error",
            serde_json::json!({ "error": error.to_string() }).to_string(),
        ),
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn agent_handle_localization_offline_proof_start(body: &str) -> (&'static str, String) {
    let paths = match agent_headless_isolated_app_paths() {
        Ok(paths) => paths,
        Err(response) => return response,
    };
    let request = match serde_json::from_str::<
        voxvulgi_engine::localization_offline_proof::OfflineLocalizationProofRequest,
    >(body)
    {
        Ok(request) => request,
        Err(error) => {
            return (
                "400 Bad Request",
                serde_json::json!({ "error": format!("invalid proof request: {error}") })
                    .to_string(),
            )
        }
    };
    let media_path = match std::fs::canonicalize(request.media_path.trim()) {
        Ok(path) if path.is_file() => path,
        Ok(path) => {
            return (
                "400 Bad Request",
                serde_json::json!({
                    "error": format!("media_path is not a local file: {}", path.display())
                })
                .to_string(),
            )
        }
        Err(error) => {
            return (
                "400 Bad Request",
                serde_json::json!({ "error": format!("media_path cannot be opened: {error}") })
                    .to_string(),
            )
        }
    };

    let run_id = format!("{}-{}", std::process::id(), now_epoch_ms_i64());
    {
        let mut status = agent_localization_offline_proof_status()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if status.state == "running" {
            return (
                "409 Conflict",
                serde_json::json!({
                    "error": "an installed-app localization proof is already running",
                    "run_id": status.run_id,
                })
                .to_string(),
            );
        }
        *status = AgentLocalizationOfflineProofStatus {
            state: "running".to_string(),
            run_id: Some(run_id.clone()),
            started_at_ms: Some(now_epoch_ms_i64()),
            finished_at_ms: None,
            media_path: Some(media_path.to_string_lossy().to_string()),
            error: None,
            summary: None,
        };
    }

    let mut owned_request = request;
    owned_request.media_path = media_path.to_string_lossy().to_string();
    let worker_run_id = run_id.clone();
    match std::thread::Builder::new()
        .name("voxvulgi-agent-localization-offline-proof".to_string())
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                voxvulgi_engine::localization_offline_proof::run_offline_localization_proof(
                    &paths,
                    owned_request,
                )
            }));
            let mut status = agent_localization_offline_proof_status()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            status.finished_at_ms = Some(now_epoch_ms_i64());
            match result {
                Ok(Ok(summary)) => {
                    status.state = "succeeded".to_string();
                    status.summary = Some(summary);
                    status.error = None;
                }
                Ok(Err(error)) => {
                    status.state = "failed".to_string();
                    status.error = Some(error.to_string());
                }
                Err(_) => {
                    status.state = "failed".to_string();
                    status.error = Some("localization proof worker panicked".to_string());
                }
            }
        }) {
        Ok(_) => (
            "202 Accepted",
            serde_json::json!({
                "state": "running",
                "run_id": run_id,
                "status_path": "/agent/localization_offline_proof",
            })
            .to_string(),
        ),
        Err(error) => {
            let mut status = agent_localization_offline_proof_status()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if status.run_id.as_deref() == Some(worker_run_id.as_str()) {
                status.state = "failed".to_string();
                status.finished_at_ms = Some(now_epoch_ms_i64());
                status.error = Some(format!("proof worker failed to start: {error}"));
            }
            (
                "500 Internal Server Error",
                serde_json::json!({ "error": error.to_string(), "run_id": run_id }).to_string(),
            )
        }
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
static AGENT_PROVIDER_VERIFY_WORKER_ACTIVE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
#[cfg(not(feature = "surreal_desktop_build"))]
static AGENT_PROVIDER_VERIFY_FLIGHT_ID: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
#[cfg(not(feature = "surreal_desktop_build"))]
static AGENT_PROVIDER_VERIFY_REQUEST_COUNT: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
#[cfg(not(feature = "surreal_desktop_build"))]
static AGENT_PROVIDER_VERIFY_ADMISSION_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

#[cfg(not(feature = "surreal_desktop_build"))]
struct AgentProviderVerifyFlightGuard {
    flight_id: u64,
}

#[cfg(not(feature = "surreal_desktop_build"))]
impl Drop for AgentProviderVerifyFlightGuard {
    fn drop(&mut self) {
        AGENT_PROVIDER_VERIFY_WORKER_ACTIVE.store(false, std::sync::atomic::Ordering::Release);
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
enum AgentProviderVerifyAdmission {
    Owner {
        guard: AgentProviderVerifyFlightGuard,
        request_count: u64,
    },
    Joined {
        flight_id: u64,
        request_count: u64,
    },
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn admit_agent_provider_verify_flight() -> AgentProviderVerifyAdmission {
    let _admission = AGENT_PROVIDER_VERIFY_ADMISSION_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let request_count = AGENT_PROVIDER_VERIFY_REQUEST_COUNT
        .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
        .saturating_add(1);
    if AGENT_PROVIDER_VERIFY_WORKER_ACTIVE
        .compare_exchange(
            false,
            true,
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
        )
        .is_ok()
    {
        let flight_id = AGENT_PROVIDER_VERIFY_FLIGHT_ID
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
            .saturating_add(1);
        AgentProviderVerifyAdmission::Owner {
            guard: AgentProviderVerifyFlightGuard { flight_id },
            request_count,
        }
    } else {
        AgentProviderVerifyAdmission::Joined {
            flight_id: AGENT_PROVIDER_VERIFY_FLIGHT_ID.load(std::sync::atomic::Ordering::Acquire),
            request_count,
        }
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn agent_handle_provider_verify_start() -> (&'static str, String) {
    let paths = match agent_headless_app_paths() {
        Ok(paths) => paths,
        Err(response) => return response,
    };
    match admit_agent_provider_verify_flight() {
        AgentProviderVerifyAdmission::Joined {
            flight_id,
            request_count,
        } => (
            "202 Accepted",
            serde_json::json!({
                "status":"joined_flight",
                "flight_id": flight_id,
                "request_count": request_count,
                "worker_active": true,
            })
            .to_string(),
        ),
        AgentProviderVerifyAdmission::Owner {
            guard,
            request_count,
        } => {
            let flight_id = guard.flight_id;
            std::thread::Builder::new()
                .name("voxvulgi-agent-provider-verify".to_string())
                .spawn(move || {
                    let _guard = guard;
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        tools::verify_youtube_po_provider_node_modules(&paths)
                    }));
                })
                .map(|_| {
                    (
                        "202 Accepted",
                        serde_json::json!({
                            "status":"verification_requested",
                            "flight_id": flight_id,
                            "request_count": request_count,
                            "worker_active": true,
                        })
                        .to_string(),
                    )
                })
                .unwrap_or_else(|error| {
                    (
                        "500 Internal Server Error",
                        serde_json::json!({
                            "error":error.to_string(),
                            "flight_id": flight_id,
                            "request_count": request_count,
                            "worker_active": false,
                        })
                        .to_string(),
                    )
                })
        }
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn agent_handle_provider_verify_status() -> (&'static str, String) {
    let paths = match agent_headless_app_paths() {
        Ok(paths) => paths,
        Err(response) => return response,
    };
    (
        "200 OK",
        serde_json::json!({
            "progress": tools::youtube_po_provider_verification_progress(&paths),
            "status": tools::youtube_po_provider_install_status(&paths),
            "bridge_flight": {
                "worker_active": AGENT_PROVIDER_VERIFY_WORKER_ACTIVE.load(std::sync::atomic::Ordering::Acquire),
                "flight_id": AGENT_PROVIDER_VERIFY_FLIGHT_ID.load(std::sync::atomic::Ordering::Acquire),
                "request_count": AGENT_PROVIDER_VERIFY_REQUEST_COUNT.load(std::sync::atomic::Ordering::Acquire),
            },
        })
        .to_string(),
    )
}

fn return_dummy_stream() -> std::net::TcpStream {
    // This should never actually be called — it exists to satisfy the type system
    std::net::TcpStream::connect("127.0.0.1:1").unwrap()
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

#[cfg(not(feature = "surreal_desktop_build"))]
// WP-0261: bridge handler for GET /agent/subscriptions_activity. Returns the same read-only
// per-subscription activity rows the UI polls (subscriptions::youtube_subscriptions_activity), so
// an external monitor can watch subscription refresh + child-download fan-out. Runs on the bridge
// thread and reads the DB read-only, so it stays off the writer path and works even under load.
fn agent_handle_subscriptions_activity() -> (&'static str, String) {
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
    match subscriptions::youtube_subscriptions_activity(&state.paths) {
        Ok(rows) => match serde_json::to_string(&rows) {
            Ok(body) => ("200 OK", body),
            Err(e) => (
                "500 Internal Server Error",
                format!(r#"{{"error":"serialize: {}"}}"#, e),
            ),
        },
        Err(e) => (
            "500 Internal Server Error",
            format!(r#"{{"error":"{}"}}"#, e.to_string().replace('"', "'")),
        ),
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
// WP-0270: bridge handler for GET /agent/jobs_tracks. The producer opens the job DB read-only
// and executes one bounded grouped aggregate plus a tiny in-process runner gate-state read, so
// the endpoint remains useful to agents while the WebView is unavailable and never changes queue
// truth, settings, or scheduler state.
fn agent_handle_jobs_tracks() -> (&'static str, String) {
    let app = match AGENT_APP_HANDLE.get() {
        Some(app) => app,
        None => {
            return (
                "503 Service Unavailable",
                r#"{"error":"app handle unavailable"}"#.to_string(),
            )
        }
    };
    let state = match app.try_state::<AppState>() {
        Some(state) => state,
        None => {
            return (
                "503 Service Unavailable",
                r#"{"error":"app state unavailable"}"#.to_string(),
            )
        }
    };
    jobs_tracks_bridge_response(&state.paths)
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn jobs_tracks_bridge_response(paths: &AppPaths) -> (&'static str, String) {
    match jobs::get_job_tracks_runtime_snapshot(paths) {
        Ok(snapshot) => match serde_json::to_string(&snapshot) {
            Ok(body) => ("200 OK", body),
            Err(error) => (
                "500 Internal Server Error",
                format!(r#"{{"error":"serialize: {}"}}"#, error),
            ),
        },
        Err(error) => (
            "503 Service Unavailable",
            format!(r#"{{"error":"{}"}}"#, error.to_string().replace('"', "'")),
        ),
    }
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
            if serde_json::from_str::<serde_json::Value>(&payload).is_err() {
                return (
                    "502 Bad Gateway",
                    r#"{"error":"frontend returned invalid UI audit JSON"}"#.to_string(),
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

#[cfg(not(feature = "surreal_desktop_build"))]
fn agent_handle_subscription_status(body: &str) -> (&'static str, String) {
    if !agent_bridge_state().lock().unwrap().agent_headless {
        return (
            "403 Forbidden",
            r#"{"error":"subscription status changes require --agent-headless"}"#.to_string(),
        );
    }
    if body.len() > 16 * 1024 {
        return (
            "413 Payload Too Large",
            r#"{"error":"request exceeds 16 KiB"}"#.to_string(),
        );
    }
    let parsed: serde_json::Value = match serde_json::from_str::<serde_json::Value>(body) {
        Ok(value) if value.is_object() => value,
        _ => return ("400 Bad Request", r#"{"error":"invalid json"}"#.to_string()),
    };
    let id = parsed
        .get("id")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or_default();
    let status = parsed
        .get("status")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or_default();
    if id.is_empty() || status.is_empty() {
        return (
            "400 Bad Request",
            r#"{"error":"id and status are required"}"#.to_string(),
        );
    }

    let app = match AGENT_APP_HANDLE.get() {
        Some(app) => app,
        None => {
            return (
                "503 Service Unavailable",
                r#"{"error":"app handle unavailable"}"#.to_string(),
            )
        }
    };
    let state = match app.try_state::<AppState>() {
        Some(state) => state,
        None => {
            return (
                "503 Service Unavailable",
                r#"{"error":"app state unavailable"}"#.to_string(),
            )
        }
    };
    match subscriptions::set_youtube_subscription_manual_status(
        &state.paths,
        id,
        status,
        subscriptions::YOUTUBE_SUBSCRIPTION_STATUS_ACTOR_ASSISTANT,
    ) {
        Ok(receipt) => {
            append_diagnostics_trace_row_best_effort(
                &state.paths,
                "subscription_manual_status_changed",
                serde_json::json!({
                    "actor": subscriptions::YOUTUBE_SUBSCRIPTION_STATUS_ACTOR_ASSISTANT,
                    "subscription_id": receipt.subscription.id,
                    "source_status": receipt.subscription.source_status,
                    "canceled_refresh_jobs": receipt.canceled_refresh_jobs,
                }),
                "info",
            );
            match serde_json::to_string(&receipt) {
                Ok(body) => ("200 OK", body),
                Err(error) => (
                    "500 Internal Server Error",
                    serde_json::json!({ "error": error.to_string() }).to_string(),
                ),
            }
        }
        Err(error) => (
            "400 Bad Request",
            serde_json::json!({ "error": error.to_string() }).to_string(),
        ),
    }
}

// WP-0221: Freeze-event ingress for the Worker-driven freeze detector.
// The freeze-detector Worker runs on its own browser thread and POSTs here
// when the WebView main thread stops answering pings, so the report path
// must not depend on Tauri IPC (which routes through the very thread we are
// trying to observe).
fn agent_handle_freeze_event(body: &str) -> (&'static str, String) {
    let parsed: serde_json::Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(_) => return ("400 Bad Request", r#"{"error":"invalid json"}"#.to_string()),
    };

    let event = parsed
        .get("event")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("freeze_detected")
        .to_string();
    if event != "freeze_detected"
        && event != "freeze_recovered"
        && event != "worker_alive"
        && event != "heartbeat_source_acknowledged"
    {
        return (
            "400 Bad Request",
            r#"{"error":"unsupported freeze/heartbeat event"}"#.to_string(),
        );
    }

    let mut details = parsed
        .get("details")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    if event == "freeze_detected" || event == "freeze_recovered" {
        enrich_freeze_event_invoke_context(&mut details);
    }
    if event == "worker_alive" {
        enrich_heartbeat_ingress(&event, &mut details);
    }
    let level = parsed
        .get("level")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("warn")
        .to_string();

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
#[cfg(not(feature = "surreal_desktop_build"))]
use voxvulgi_engine::db;
use voxvulgi_engine::{
    config, diagnostics, download_engines, instagram_subscriptions, jobs, library, media_cleanup,
    provider_metadata, root_rebind, speakers, subscriptions, subtitle_tracks, subtitles,
    tiktok_subscriptions, tools, translate, video_libraries, voice_backend_adapters,
    voice_backends, voice_benchmarks, voice_cast_packs, voice_cleanup, voice_library, voice_plans,
    voice_reference_candidates, voice_reference_curation, voice_templates,
};

#[cfg(not(feature = "surreal_desktop_build"))]
#[derive(Debug, Clone, serde::Deserialize)]
struct OfflineBundleManifest {
    schema_version: u32,
    bundle_id: String,
    #[serde(default)]
    payload_zip: Option<String>,
    #[serde(default)]
    payload_bytes: Option<u64>,
    #[serde(default)]
    payload_sha256: Option<String>,
    #[serde(default)]
    payload_sha256_algorithm: Option<String>,
}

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
    // WP-0354 MT-04: the SQLite database handle, its maintenance owners and the SQLite job runner
    // exist only without `surreal_desktop_build`; the SurrealDB desktop state has none of them.
    #[cfg(not(feature = "surreal_desktop_build"))]
    database: db::AppDatabase,
    #[cfg(not(feature = "surreal_desktop_build"))]
    checkpoint_maintenance: Mutex<Option<db::CheckpointMaintenanceGuard>>,
    #[cfg(not(feature = "surreal_desktop_build"))]
    connection_reuse: Mutex<Option<db::ConnectionReuseGuard>>,
    #[cfg(not(feature = "surreal_desktop_build"))]
    runner: Option<jobs::JobRunnerHandle>,
    safe_mode_enabled: Arc<AtomicBool>,
    safe_mode_cli: bool,
    startup: Arc<Mutex<StartupTracker>>,
}

impl Drop for AppState {
    fn drop(&mut self) {
        phase2_transfer_delay::close(&self.paths);
        #[cfg(not(feature = "surreal_desktop_build"))]
        if let Some(runner) = &self.runner {
            runner.stop();
        }
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn runtime_background_work_enabled(safe_mode_enabled: bool, agent_headless: bool) -> bool {
    !safe_mode_enabled && !agent_headless
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn minimize_agent_background_window(window: &tauri::WebviewWindow) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWMINNOACTIVE;
        let handle = window.window_handle().map_err(|e| e.to_string())?;
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return Err("background launch requires a Win32 window".into());
        };
        if unsafe { ShowWindowAsync(handle.hwnd.get() as HWND, SW_SHOWMINNOACTIVE) } == 0 {
            return Err("background window minimization failed".into());
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    window.minimize().map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn agent_background_requested(args: &[String]) -> Result<bool, String> {
    let background = args.iter().any(|s| s.trim() == "--agent-background");
    if background && args.iter().any(|s| s.trim() == "--agent-headless") {
        return Err("--agent-background uses production state and cannot be combined with isolated --agent-headless".into());
    }
    Ok(background)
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

#[derive(Debug, Clone, serde::Serialize)]
struct DatabaseRuntimeContract {
    writer_queue_capacity: usize,
    writer_admission_timeout_ms: u64,
    writer_fairness_policy: &'static str,
    writer_batch_max_operations: usize,
    read_executor_limit: usize,
    read_admission_capacity: usize,
    read_admission_timeout_ms: u64,
    long_reader_warning_ms: u64,
    shutdown_drain_timeout_ms: u64,
    checkpoint_policy: &'static str,
    cancellation_policy: &'static str,
    idempotent_retry_limit: u32,
    operation_receipt_capacity: usize,
}

#[derive(Debug, Clone, serde::Serialize)]
struct DatabaseRuntimeStatus {
    snapshot: voxvulgi_engine::database_status::DatabaseRuntimeSnapshot,
    wal_health: voxvulgi_engine::database_status::WalHealth,
    contract: DatabaseRuntimeContract,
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

    #[cfg(not(feature = "surreal_desktop_build"))]
    fn set_hydration_progress(
        &mut self,
        phase_id: &str,
        state: &str,
        files_planned: Option<u64>,
        files_completed: Option<u64>,
        bytes_planned: Option<u64>,
        bytes_completed: Option<u64>,
        error: Option<String>,
    ) {
        if self.hydration.terminal_outcome.is_some() {
            return;
        }
        let now = now_epoch_ms_i64();
        self.revision = self.revision.saturating_add(1);
        self.updated_at_ms = now;
        self.hydration.revision = self.revision;
        self.hydration.phase_id = phase_id.to_string();
        self.hydration.phase_label = hydration_phase_label(phase_id).to_string();
        self.hydration.state = state.to_string();
        self.hydration.files_planned = files_planned;
        self.hydration.files_completed = files_completed;
        self.hydration.bytes_planned = bytes_planned;
        self.hydration.bytes_completed = bytes_completed;
        self.hydration.updated_at_ms = now;
        self.hydration.error = error;
        self.hydration.admission_state = if matches!(phase_id, "ready" | "error" | "skipped") {
            "terminal"
        } else if state == "running" {
            "checkpointed_active"
        } else {
            state
        }
        .to_string();
        self.hydration.held_reason = None;
        if matches!(phase_id, "ready" | "error" | "skipped") {
            self.hydration.terminal_outcome = Some(phase_id.to_string());
        } else {
            self.hydration.terminal_outcome = None;
        }
    }

    #[cfg(not(feature = "surreal_desktop_build"))]
    fn apply_provider_progress(&mut self, progress: &tools::ProviderVerificationProgress) {
        if self.hydration.terminal_outcome.is_some() {
            return;
        }
        let now = now_epoch_ms_i64();
        self.revision = self.revision.saturating_add(1);
        self.updated_at_ms = now;
        self.hydration.revision = self.revision;
        self.hydration.phase_id = progress.phase.clone();
        self.hydration.phase_label = hydration_phase_label(&progress.phase).to_string();
        self.hydration.state = progress.state.clone();
        self.hydration.files_completed = Some(progress.files_completed);
        self.hydration.files_planned = progress.files_planned;
        self.hydration.bytes_completed = Some(progress.bytes_completed);
        self.hydration.bytes_planned = progress.bytes_planned;
        self.hydration.provider_scan_count = Some(progress.scan_count);
        self.hydration.updated_at_ms = now;
        self.hydration.error = progress.error.clone();
        self.hydration.provider_revision = Some(progress.revision);
        self.hydration.provider_source_identity = Some(progress.source_identity.clone());
        self.hydration.provider_updated_at_ms = Some(progress.updated_at_ms);
        self.hydration.provider_progress_fresh = now
            .saturating_sub(progress.updated_at_ms)
            .clamp(0, i64::MAX)
            <= 5_000;
        self.hydration.admission_state = if progress.foreground_pressure_active {
            "foreground_yielding"
        } else if progress.state == "running" {
            "checkpointed_active"
        } else {
            progress.state.as_str()
        }
        .to_string();
        self.hydration.held_reason = progress.held_reason.clone();
        self.hydration.resource_policy = progress.resource_policy.clone();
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

#[cfg(not(feature = "surreal_desktop_build"))]
#[derive(Debug, Default, Clone)]
struct CopySummary {
    copied_files: u64,
    skipped_files: u64,
    copied_bytes: u64,
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[derive(Debug, Default, Clone)]
struct ZipExtractSummary {
    extracted_files: u64,
    skipped_files: u64,
    extracted_bytes: u64,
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
#[cfg(feature = "surreal_desktop_build")]
fn phase2_canonical_install(_paths: &AppPaths, job_id: Option<&str>) -> Result<Option<Phase2CanonicalInstall>, String> {
    phase2_canonical_install_surreal(job_id)
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn phase2_canonical_install(paths: &AppPaths, job_id: Option<&str>) -> Result<Option<Phase2CanonicalInstall>, String> {
    use rusqlite::OptionalExtension;
    if db::application_sqlite_retired() {
        return phase2_canonical_install_surreal(job_id);
    }
    // Canonical type/identity selection, never the visible/paginated Jobs list.
    let conn=db::open_readonly(paths).map_err(|e|e.to_string())?;
    let tx=conn.unchecked_transaction().map_err(|e|e.to_string())?;
    let selected:Option<(String,u32,String,String)>=tx.query_row(
        "SELECT id,attempt_no,status,params_json FROM job WHERE type='install_phase2_packs_v1' AND ((?1 IS NOT NULL AND id=?1) OR (?1 IS NULL AND status IN ('queued','running'))) ORDER BY CASE status WHEN 'running' THEN 0 ELSE 1 END,created_at_ms DESC,id DESC LIMIT 1",
        [job_id], |row|Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?)),
    ).optional().map_err(|e|e.to_string())?;
    let paused:Option<String>=tx.query_row("SELECT value FROM meta WHERE key='jobs_queue_paused'",[],|row|row.get(0)).optional().map_err(|e|e.to_string())?;
    let paused=paused.is_some_and(|v|v.trim()=="1" || v.trim().eq_ignore_ascii_case("true"));
    let receipt:Result<Option<Phase2CanonicalInstall>,String>=selected.map(|(id,attempt_no,status,params)| {
        let params:serde_json::Value=serde_json::from_str(&params).map_err(|e|e.to_string())?;
        Ok(Phase2CanonicalInstall {id,attempt_no,held:status=="queued" && paused,status,force:params.get("force").and_then(|v|v.as_bool()).unwrap_or(false)})
    }).transpose();
    tx.commit().map_err(|e|e.to_string())?;
    receipt
    // All read-slot/transaction handles drop before the caller performs journal filesystem I/O.
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[cfg(test)]
fn normalize_phase2_latest_state(
    paths: &AppPaths,
    state: serde_json::Value,
) -> (serde_json::Value, bool, bool, Option<String>) {
    normalize_phase2_latest_state_with(state, |job_id| jobs::get_job(paths, job_id).map_err(|e| e.to_string()))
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

#[cfg(not(feature = "surreal_desktop_build"))]
fn trace_database_command_error(
    paths: &AppPaths,
    command: &'static str,
    message: String,
) -> String {
    let lower = message.to_ascii_lowercase();
    let event = if lower.contains("database is locked")
        || lower.contains("database table is locked")
        || lower.contains("sqlite_locked")
    {
        Some("database_locked")
    } else if lower.contains("database is busy")
        || lower.contains("database busy")
        || lower.contains("sqlite_busy")
    {
        Some("database_busy")
    } else {
        None
    };

    if let Some(event) = event {
        let contention = db::AppDatabase::for_paths(paths)
            .ok()
            .map(|database| database.contention_snapshot());
        append_diagnostics_trace_row_best_effort(
            paths,
            event,
            serde_json::json!({
                "cmd": command,
                "error": message,
                "contention": contention,
            }),
            "warn",
        );
    }

    message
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

#[cfg(not(feature = "surreal_desktop_build"))]
#[allow(clippy::too_many_arguments)]
fn set_startup_hydration_progress(
    startup: &Arc<Mutex<StartupTracker>>,
    paths: &AppPaths,
    phase_id: &str,
    state: &str,
    files_planned: Option<u64>,
    files_completed: Option<u64>,
    bytes_planned: Option<u64>,
    bytes_completed: Option<u64>,
    error: Option<String>,
) {
    let snapshot = if let Ok(mut tracker) = startup.lock() {
        tracker.set_hydration_progress(
            phase_id,
            state,
            files_planned,
            files_completed,
            bytes_planned,
            bytes_completed,
            error.clone(),
        );
        Some(startup_status_from_tracker(&tracker))
    } else {
        None
    };
    append_diagnostics_trace_row_best_effort(
        paths,
        "startup_hydration_progress",
        serde_json::json!({
            "phase_id": phase_id,
            "label": hydration_phase_label(phase_id),
            "state": state,
            "files_planned": files_planned,
            "files_completed": files_completed,
            "bytes_planned": bytes_planned,
            "bytes_completed": bytes_completed,
            "error": error,
            "revision": snapshot.as_ref().map(|status| status.revision),
        }),
        if state == "error" { "error" } else { "info" },
    );
    if let (Some(app), Some(snapshot)) = (AGENT_APP_HANDLE.get(), snapshot) {
        let _ = app.emit(STARTUP_STATUS_EVENT, snapshot);
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn publish_provider_verification_progress(
    startup: &Arc<Mutex<StartupTracker>>,
    paths: &AppPaths,
    progress: &tools::ProviderVerificationProgress,
) {
    let snapshot = if let Ok(mut tracker) = startup.lock() {
        tracker.apply_provider_progress(progress);
        Some(startup_status_from_tracker(&tracker))
    } else {
        None
    };
    append_diagnostics_trace_row_best_effort(
        paths,
        "startup_hydration_progress",
        serde_json::json!({
            "phase_id": progress.phase,
            "label": hydration_phase_label(&progress.phase),
            "state": progress.state,
            "files_completed": progress.files_completed,
            "bytes_completed": progress.bytes_completed,
            "provider_revision": progress.revision,
            "provider_source_identity": progress.source_identity,
            "provider_updated_at_ms": progress.updated_at_ms,
            "provider_progress_fresh": now_epoch_ms_i64().saturating_sub(progress.updated_at_ms) <= 5_000,
            "admission_state": if progress.foreground_pressure_active { "foreground_yielding" } else { "checkpointed_active" },
            "foreground_pressure_active": progress.foreground_pressure_active,
            "held_reason": progress.held_reason,
            "resource_policy": progress.resource_policy,
            "error": progress.error,
            "revision": snapshot.as_ref().map(|status| status.revision),
        }),
        if progress.state == "error" {
            "error"
        } else {
            "info"
        },
    );
    if let (Some(app), Some(snapshot)) = (AGENT_APP_HANDLE.get(), snapshot) {
        let _ = app.emit(STARTUP_STATUS_EVENT, snapshot);
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[derive(Debug)]
struct StartupDatabaseReady;

#[cfg(not(feature = "surreal_desktop_build"))]
fn ensure_startup_database_ready(
    paths: &AppPaths,
    startup: &Arc<Mutex<StartupTracker>>,
) -> voxvulgi_engine::Result<StartupDatabaseReady> {
    set_startup_phase(startup, paths, "db_schema", "running", None);
    let result = (|| -> voxvulgi_engine::Result<()> {
        db::ensure_schema(paths)?;
        video_libraries::ensure_default_video_library(paths)?;
        Ok(())
    })();
    match result {
        Ok(()) => {
            set_startup_phase(startup, paths, "db_schema", "ready", None);
            Ok(StartupDatabaseReady)
        }
        Err(error) => {
            set_startup_phase(
                startup,
                paths,
                "db_schema",
                "error",
                Some(error.to_string()),
            );
            Err(error)
        }
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn spawn_download_engine_startup_update(paths: AppPaths) {
    std::thread::spawn(move || {
        let started = Instant::now();
        let result = download_engines::check_and_update_packaged_ytdlp(&paths, false);
        let update_ok = result.error.is_none();
        append_diagnostics_trace_row_best_effort(
            &paths,
            "download_engine_startup_update",
            serde_json::json!({
                "outcome": if update_ok { "checked" } else { "unavailable" },
                "elapsed_ms": started.elapsed().as_millis() as u64,
                "status": result.status,
                "latest_version": result.latest_version,
                "updated": result.updated,
                "error": result.error,
            }),
            if update_ok { "info" } else { "warn" },
        );
    });
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn is_safe_relative_path(path: &std::path::Path) -> bool {
    !path.components().any(|c| {
        matches!(
            c,
            std::path::Component::ParentDir
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_)
        )
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn extract_payload_zip_best_effort(
    zip_path: &std::path::Path,
    paths: &AppPaths,
) -> Result<ZipExtractSummary, String> {
    use zip::result::ZipError;

    let file = std::fs::File::open(zip_path).map_err(|e| {
        format!(
            "failed to open payload zip {}: {e}",
            zip_path.to_string_lossy()
        )
    })?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| {
        format!(
            "failed to read payload zip {}: {e}",
            zip_path.to_string_lossy()
        )
    })?;

    let mut summary = ZipExtractSummary::default();

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| match e {
            ZipError::FileNotFound => "payload zip entry missing".to_string(),
            other => format!("payload zip read failed: {other}"),
        })?;

        let name = entry.name().replace('\\', "/");

        let (dst_root, rel) = if let Some(rest) = name.strip_prefix("tools/") {
            (paths.tools_dir(), rest)
        } else if let Some(rest) = name.strip_prefix("models/") {
            (paths.models_dir(), rest)
        } else if let Some(rest) = name.strip_prefix("cache/huggingface/") {
            (paths.huggingface_cache_dir(), rest)
        } else {
            continue;
        };

        let rel = rel.trim_start_matches('/');
        if rel.is_empty() {
            continue;
        }

        let rel_path = std::path::Path::new(rel);
        if !is_safe_relative_path(rel_path) {
            return Err(format!("unsafe payload zip path: {name}"));
        }

        let out_path = dst_root.join(rel_path);
        if entry.is_dir() {
            std::fs::create_dir_all(&out_path)
                .map_err(|e| format!("failed to create dir {}: {e}", out_path.to_string_lossy()))?;
            continue;
        }

        if let Ok(meta) = std::fs::metadata(&out_path) {
            let expected = entry.size();
            if expected > 0 && meta.is_file() && meta.len() == expected {
                summary.skipped_files += 1;
                continue;
            }
        }

        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create dir {}: {e}", parent.to_string_lossy()))?;
        }

        let tmp = out_path.with_extension("extracting");
        let _ = std::fs::remove_file(&tmp);

        {
            let mut out_file = std::fs::File::create(&tmp)
                .map_err(|e| format!("failed to create file {}: {e}", tmp.to_string_lossy()))?;
            std::io::copy(&mut entry, &mut out_file)
                .map_err(|e| format!("failed to extract {}: {e}", name))?;
        }

        if out_path.exists() {
            let _ = std::fs::remove_file(&out_path);
        }
        if std::fs::rename(&tmp, &out_path).is_err() {
            std::fs::copy(&tmp, &out_path).map_err(|e| {
                format!(
                    "failed to finalize extract {} -> {}: {e}",
                    tmp.to_string_lossy(),
                    out_path.to_string_lossy()
                )
            })?;
            let _ = std::fs::remove_file(&tmp);
        }

        summary.extracted_files += 1;
        summary.extracted_bytes += entry.size();
    }

    Ok(summary)
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn find_offline_bundle_root(resource_dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let candidates = [
        resource_dir.join("offline"),
        resource_dir.join("resources").join("offline"),
        resource_dir.join("offline_bundle"),
        resource_dir.join("resources").join("offline_bundle"),
    ];

    for candidate in candidates {
        let manifest_path = candidate.join("manifest.json");
        if manifest_path.is_file() {
            return Some(candidate);
        }
    }

    None
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn read_offline_bundle_manifest(
    bundle_root: &std::path::Path,
) -> Result<OfflineBundleManifest, String> {
    let manifest_path = bundle_root.join("manifest.json");
    let bytes = std::fs::read(&manifest_path).map_err(|e| {
        format!(
            "failed to read offline bundle manifest {}: {e}",
            manifest_path.to_string_lossy()
        )
    })?;
    serde_json::from_slice::<OfflineBundleManifest>(&bytes).map_err(|e| {
        format!(
            "offline bundle manifest is invalid JSON ({}): {e}",
            manifest_path.to_string_lossy()
        )
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn sha256_hex_file(path: &std::path::Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|e| {
        format!(
            "failed to open file {} for hashing: {e}",
            path.to_string_lossy()
        )
    })?;
    let mut hasher = Sha256::new();
    let mut buf = [0_u8; 1024 * 1024];
    loop {
        use std::io::Read as _;
        let read = file.read(&mut buf).map_err(|e| {
            format!(
                "failed to read file {} for hashing: {e}",
                path.to_string_lossy()
            )
        })?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(hex::encode_upper(hasher.finalize()))
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn verify_offline_payload_integrity(
    manifest: &OfflineBundleManifest,
    payload_zip_path: &std::path::Path,
) -> Result<(), String> {
    if let Some(expected_bytes) = manifest.payload_bytes {
        let actual_bytes = std::fs::metadata(payload_zip_path)
            .map_err(|e| {
                format!(
                    "failed to stat payload zip {}: {e}",
                    payload_zip_path.to_string_lossy()
                )
            })?
            .len();
        if actual_bytes != expected_bytes {
            return Err(format!(
                "offline bundle payload byte mismatch for {}: expected={} actual={}",
                payload_zip_path.to_string_lossy(),
                expected_bytes,
                actual_bytes
            ));
        }
    }

    if let Some(expected_sha256) = manifest
        .payload_sha256
        .as_ref()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
    {
        let algorithm = manifest
            .payload_sha256_algorithm
            .as_deref()
            .unwrap_or("sha256")
            .trim()
            .to_ascii_lowercase();
        if algorithm != "sha256" {
            return Err(format!(
                "unsupported offline payload hash algorithm: {}",
                manifest
                    .payload_sha256_algorithm
                    .as_deref()
                    .unwrap_or("sha256")
            ));
        }
        let actual = sha256_hex_file(payload_zip_path)?;
        if !actual.eq_ignore_ascii_case(expected_sha256) {
            return Err(format!(
                "offline bundle payload sha256 mismatch for {}: expected={} actual={}",
                payload_zip_path.to_string_lossy(),
                expected_sha256,
                actual
            ));
        }
    }

    Ok(())
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn offline_bundle_marker_path(paths: &AppPaths) -> std::path::PathBuf {
    paths.config_dir().join("offline_bundle_applied_v1.json")
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn offline_bundle_already_applied(paths: &AppPaths, bundle_id: &str) -> bool {
    let marker = offline_bundle_marker_path(paths);
    let Ok(bytes) = std::fs::read(marker) else {
        return false;
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return false;
    };
    v.get("bundle_id")
        .and_then(|s| s.as_str())
        .map(|s| s == bundle_id)
        .unwrap_or(false)
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn write_offline_bundle_marker(
    paths: &AppPaths,
    bundle_root: &std::path::Path,
    bundle_id: &str,
) -> Result<(), String> {
    let marker = offline_bundle_marker_path(paths);
    if let Some(parent) = marker.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    let record = serde_json::json!({
        "schema_version": 1,
        "bundle_id": bundle_id,
        "bundle_root": bundle_root.to_string_lossy(),
        "applied_at_ms": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64,
    });

    std::fs::write(
        &marker,
        format!(
            "{}\n",
            serde_json::to_string_pretty(&record).unwrap_or_else(|_| "{}".to_string())
        ),
    )
    .map_err(|e| {
        format!(
            "failed to write offline bundle marker {}: {e}",
            marker.to_string_lossy()
        )
    })?;
    Ok(())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OfflineBundleRuntimeReadyFlags {
    ffmpeg_installed: bool,
    ytdlp_available: bool,
    js_runtime_available: bool,
    node_installed: bool,
    youtube_po_provider_installed: bool,
    portable_python_installed: bool,
    venv_ready: bool,
    diarization_installed: bool,
    neural_tts_installed: bool,
    voice_preserving_installed: bool,
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn offline_bundle_runtime_ready_from_flags(flags: OfflineBundleRuntimeReadyFlags) -> bool {
    flags.ffmpeg_installed
        && flags.ytdlp_available
        && flags.js_runtime_available
        && flags.node_installed
        && flags.youtube_po_provider_installed
        && flags.portable_python_installed
        && flags.venv_ready
        && flags.diarization_installed
        && flags.neural_tts_installed
        && flags.voice_preserving_installed
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn offline_bundle_runtime_already_ready(paths: &AppPaths) -> bool {
    let ffmpeg = tools::ffmpeg_tools_status(paths);
    let ytdlp = tools::ytdlp_tools_status(paths);
    let js_runtime = tools::js_runtime_tools_status(paths);
    let python = tools::python_toolchain_status(paths);
    let portable_python = tools::portable_python_status(paths);
    let diarization = tools::diarization_pack_status(paths);
    let neural_tts = tools::tts_neural_local_v1_pack_status(paths);
    let voice_preserving = tools::tts_voice_preserving_local_v1_pack_status(paths);

    offline_bundle_runtime_ready_from_flags(OfflineBundleRuntimeReadyFlags {
        ffmpeg_installed: ffmpeg.installed,
        ytdlp_available: ytdlp.available,
        js_runtime_available: js_runtime.available,
        node_installed: paths.node_exe().exists() && paths.node_npm_cmd().exists(),
        youtube_po_provider_installed: paths.youtube_po_provider_entrypoint().exists(),
        portable_python_installed: portable_python.installed,
        venv_ready: python.venv_exists && python.venv_python_version.is_some(),
        diarization_installed: diarization.installed,
        neural_tts_installed: neural_tts.installed,
        voice_preserving_installed: voice_preserving.installed,
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn copy_tree_best_effort(
    src_root: &std::path::Path,
    dst_root: &std::path::Path,
) -> Result<CopySummary, String> {
    if !src_root.exists() {
        return Ok(CopySummary::default());
    }

    let mut summary = CopySummary::default();
    let mut stack: Vec<std::path::PathBuf> = vec![src_root.to_path_buf()];

    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir)
            .map_err(|e| format!("failed to read dir {}: {e}", dir.to_string_lossy()))?;

        for entry in entries.flatten() {
            let path = entry.path();
            let file_type = match entry.file_type() {
                Ok(v) => v,
                Err(_) => continue,
            };

            let rel = match path.strip_prefix(src_root) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let dst = dst_root.join(rel);

            if file_type.is_dir() {
                std::fs::create_dir_all(&dst)
                    .map_err(|e| format!("failed to create dir {}: {e}", dst.to_string_lossy()))?;
                stack.push(path);
                continue;
            }

            if !file_type.is_file() {
                continue;
            }

            let src_meta = match std::fs::metadata(&path) {
                Ok(v) => v,
                Err(_) => continue,
            };

            if let Ok(dst_meta) = std::fs::metadata(&dst) {
                if dst_meta.len() == src_meta.len() && src_meta.len() > 0 {
                    summary.skipped_files += 1;
                    continue;
                }
            }

            if let Some(parent) = dst.parent() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    format!("failed to create dir {}: {e}", parent.to_string_lossy())
                })?;
            }

            let tmp = dst.with_extension("copying");
            let _ = std::fs::remove_file(&tmp);

            std::fs::copy(&path, &tmp).map_err(|e| {
                format!(
                    "failed to copy {} -> {}: {e}",
                    path.to_string_lossy(),
                    tmp.to_string_lossy()
                )
            })?;

            if dst.exists() {
                let _ = std::fs::remove_file(&dst);
            }
            if std::fs::rename(&tmp, &dst).is_err() {
                std::fs::copy(&tmp, &dst).map_err(|e| {
                    format!(
                        "failed to finalize copy {} -> {}: {e}",
                        tmp.to_string_lossy(),
                        dst.to_string_lossy()
                    )
                })?;
                let _ = std::fs::remove_file(&tmp);
            }

            summary.copied_files += 1;
            summary.copied_bytes += src_meta.len();
        }
    }

    Ok(summary)
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn patch_venv_pyvenv_cfg_best_effort(paths: &AppPaths) -> Result<(), String> {
    let venv_dir = paths.python_venv_dir();
    let cfg_path = venv_dir.join("pyvenv.cfg");
    if !cfg_path.is_file() {
        return Ok(());
    }

    let portable_dir = paths.python_portable_dir();
    let portable_python = paths.python_portable_python_exe();
    if !portable_python.is_file() {
        return Ok(());
    }

    let raw = std::fs::read_to_string(&cfg_path)
        .map_err(|e| format!("failed to read {}: {e}", cfg_path.to_string_lossy()))?;

    let mut out: Vec<String> = Vec::new();
    let mut wrote_home = false;
    let mut wrote_executable = false;
    let mut wrote_command = false;

    for line in raw.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("home =") {
            out.push(format!("home = {}", portable_dir.to_string_lossy()));
            wrote_home = true;
            continue;
        }
        if trimmed.starts_with("executable =") {
            out.push(format!(
                "executable = {}",
                portable_python.to_string_lossy()
            ));
            wrote_executable = true;
            continue;
        }
        if trimmed.starts_with("command =") {
            out.push(format!(
                "command = {} -m venv {}",
                portable_python.to_string_lossy(),
                venv_dir.to_string_lossy()
            ));
            wrote_command = true;
            continue;
        }
        out.push(line.to_string());
    }

    if !wrote_home {
        out.push(format!("home = {}", portable_dir.to_string_lossy()));
    }
    if !wrote_executable {
        out.push(format!(
            "executable = {}",
            portable_python.to_string_lossy()
        ));
    }
    if !wrote_command {
        out.push(format!(
            "command = {} -m venv {}",
            portable_python.to_string_lossy(),
            venv_dir.to_string_lossy()
        ));
    }

    std::fs::write(&cfg_path, format!("{}\n", out.join("\n")))
        .map_err(|e| format!("failed to write {}: {e}", cfg_path.to_string_lossy()))?;
    Ok(())
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn apply_offline_bundle_if_present(
    paths: &AppPaths,
    resource_dir: &std::path::Path,
) -> Result<(), String> {
    if paths.managed_offline() {
        return Ok(());
    }
    let Some(bundle_root) = find_offline_bundle_root(resource_dir) else {
        return Ok(());
    };

    let manifest = read_offline_bundle_manifest(&bundle_root)?;
    if manifest.schema_version != 1 {
        return Err(format!(
            "unsupported offline bundle schema_version: {}",
            manifest.schema_version
        ));
    }

    patch_venv_pyvenv_cfg_best_effort(paths)?;

    if offline_bundle_already_applied(paths, &manifest.bundle_id) {
        return Ok(());
    }

    if offline_bundle_runtime_already_ready(paths) {
        write_offline_bundle_marker(paths, &bundle_root, &manifest.bundle_id)?;
        eprintln!(
            "offline bundle: runtime already ready; recorded bundle_id={} without rehydrating payload",
            manifest.bundle_id,
        );
        return Ok(());
    }

    eprintln!(
        "offline bundle: applying bundle_id={} from {} into {}",
        manifest.bundle_id,
        bundle_root.to_string_lossy(),
        paths.base_dir.to_string_lossy()
    );

    let payload_zip_name = manifest
        .payload_zip
        .clone()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "payload.zip".to_string());
    let payload_zip_path = bundle_root.join(&payload_zip_name);

    if payload_zip_path.is_file() {
        verify_offline_payload_integrity(&manifest, &payload_zip_path)?;
        let sum = extract_payload_zip_best_effort(&payload_zip_path, paths)?;
        patch_venv_pyvenv_cfg_best_effort(paths)?;
        write_offline_bundle_marker(paths, &bundle_root, &manifest.bundle_id)?;

        eprintln!(
            "offline bundle: extracted payload zip {} (files={} bytes={} skipped={})",
            payload_zip_name, sum.extracted_files, sum.extracted_bytes, sum.skipped_files,
        );

        return Ok(());
    }

    // Back-compat: directory-based bundle format.
    let tools_src = bundle_root.join("tools");
    let models_src = bundle_root.join("models");
    let hf_cache_src = bundle_root.join("cache").join("huggingface");

    if !tools_src.exists() && !models_src.exists() && !hf_cache_src.exists() {
        return Err(format!(
            "offline bundle is missing payload.zip and has no legacy directories (bundle_root={})",
            bundle_root.to_string_lossy()
        ));
    }

    let tools_sum = copy_tree_best_effort(&tools_src, &paths.tools_dir())?;
    let models_sum = copy_tree_best_effort(&models_src, &paths.models_dir())?;
    let hf_sum = copy_tree_best_effort(&hf_cache_src, &paths.huggingface_cache_dir())?;

    patch_venv_pyvenv_cfg_best_effort(paths)?;
    write_offline_bundle_marker(paths, &bundle_root, &manifest.bundle_id)?;

    eprintln!(
        "offline bundle: copied tools(files={} bytes={} skipped={}), models(files={} bytes={} skipped={}), hf_cache(files={} bytes={} skipped={})",
        tools_sum.copied_files,
        tools_sum.copied_bytes,
        tools_sum.skipped_files,
        models_sum.copied_files,
        models_sum.copied_bytes,
        models_sum.skipped_files,
        hf_sum.copied_files,
        hf_sum.copied_bytes,
        hf_sum.skipped_files,
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;
    #[cfg(not(feature = "surreal_desktop_build"))]
    use voxvulgi_engine::db;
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

    fn retention_receipt(
        has_more: bool,
    ) -> voxvulgi_engine::youtube_protection::DownloaderRetentionDrainReceipt {
        voxvulgi_engine::youtube_protection::DownloaderRetentionDrainReceipt {
            batches: 1,
            deleted: 100,
            complete: !has_more,
            has_more,
            cutoff_ms: 1,
            elapsed_ms: 1,
            budget_exhausted: has_more,
        }
    }

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test]
    fn retention_worker_reschedules_finite_rounds_until_durable_completion() {
        let mut drains = 0_u64;
        let mut persistence = Vec::new();
        let mut waits = Vec::new();
        let complete = run_youtube_retention_worker_loop(
            || {
                drains = drains.saturating_add(1);
                Ok(retention_receipt(drains <= 5))
            },
            |pending, failures| {
                persistence.push((pending, failures));
                true
            },
            || false,
            |duration| {
                waits.push(duration);
                false
            },
            YoutubeRetentionWorkerPolicy {
                max_cycles_per_round: 2,
                max_failures_per_round: 2,
                inter_batch_delay: Duration::from_millis(1),
                failure_retry_delay: Duration::from_millis(2),
                round_backoff: Duration::from_millis(3),
            },
        );
        assert!(complete);
        assert_eq!(drains, 6, "backlog must continue beyond one finite round");
        assert_eq!(persistence.last(), Some(&(false, 0)));
        assert!(
            waits
                .iter()
                .filter(|duration| **duration == Duration::from_millis(3))
                .count()
                >= 2,
            "each exhausted finite round must yield before rescheduling"
        );
    }

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test]
    fn retention_worker_cancellation_preserves_pending_continuation() {
        let mut drains = 0_u64;
        let mut persistence = Vec::new();
        let cancelled = run_youtube_retention_worker_loop(
            || {
                drains = drains.saturating_add(1);
                Ok(retention_receipt(true))
            },
            |pending, failures| {
                persistence.push((pending, failures));
                true
            },
            || false,
            |_| true,
            YoutubeRetentionWorkerPolicy {
                max_cycles_per_round: 16,
                max_failures_per_round: 3,
                inter_batch_delay: Duration::from_millis(1),
                failure_retry_delay: Duration::from_millis(1),
                round_backoff: Duration::from_millis(1),
            },
        );
        assert!(!cancelled);
        assert_eq!(drains, 1, "cancellation must bound work immediately");
        assert_eq!(persistence.last(), Some(&(true, 0)));
        assert!(!persistence.iter().any(|(pending, _)| !pending));
    }

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test]
    fn offline_startup_ready_requires_verified_provider_and_redacts_failure() {
        assert_eq!(
            offline_provider_verification_startup_outcome(Ok(())),
            ("ready", None)
        );
        let (phase, error) = offline_provider_verification_startup_outcome(Err(
            "provider verification failed Authorization: Bearer fake-secret token=also-secret"
                .to_string(),
        ));
        let error = error.expect("redacted startup error");
        assert_eq!(phase, "error");
        assert!(!error.contains("fake-secret"));
        assert!(!error.contains("also-secret"));
        assert!(error.contains("provider verification failed"));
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

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test]
    fn verify_offline_payload_integrity_accepts_matching_bytes_and_hash() {
        let dir = tempfile::tempdir().expect("tempdir");
        let payload = dir.path().join("payload.zip");
        std::fs::write(&payload, b"payload-bytes").expect("write");

        let manifest = OfflineBundleManifest {
            schema_version: 1,
            bundle_id: "bundle".to_string(),
            payload_zip: Some("payload.zip".to_string()),
            payload_bytes: Some(13),
            payload_sha256: Some(
                "808B59664B6ADB9274E3BBD0766E7AEC9659786C22FDB825C49CA7FDA1C6236E".to_string(),
            ),
            payload_sha256_algorithm: Some("sha256".to_string()),
        };

        verify_offline_payload_integrity(&manifest, &payload).expect("verify");
    }

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test]
    fn verify_offline_payload_integrity_rejects_hash_mismatch() {
        let dir = tempfile::tempdir().expect("tempdir");
        let payload = dir.path().join("payload.zip");
        std::fs::write(&payload, b"payload-bytes").expect("write");

        let manifest = OfflineBundleManifest {
            schema_version: 1,
            bundle_id: "bundle".to_string(),
            payload_zip: Some("payload.zip".to_string()),
            payload_bytes: Some(13),
            payload_sha256: Some("DEADBEEF".to_string()),
            payload_sha256_algorithm: Some("sha256".to_string()),
        };

        let err = verify_offline_payload_integrity(&manifest, &payload).expect_err("mismatch");
        assert!(err.contains("sha256 mismatch"));
    }

    #[cfg(windows)]
    #[test]
    fn youtube_sign_in_browser_candidates_are_source_specific() {
        let firefox = youtube_browser_windows_candidates("firefox");
        let chrome = youtube_browser_windows_candidates("chrome");
        let edge = youtube_browser_windows_candidates("edge");
        let opera = youtube_browser_windows_candidates("opera");

        assert!(firefox.iter().any(|path| path.ends_with("firefox.exe")));
        assert!(chrome.iter().any(|path| path.ends_with("chrome.exe")));
        assert!(edge.iter().any(|path| path.ends_with("msedge.exe")));
        assert!(opera.iter().any(|path| path.ends_with("opera.exe")));
        assert!(youtube_browser_windows_candidates("unsupported").is_empty());
    }

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test]
    fn offline_bundle_runtime_ready_requires_localization_voice_runtime() {
        let ready = OfflineBundleRuntimeReadyFlags {
            ffmpeg_installed: true,
            ytdlp_available: true,
            js_runtime_available: true,
            node_installed: true,
            youtube_po_provider_installed: true,
            portable_python_installed: true,
            venv_ready: true,
            diarization_installed: true,
            neural_tts_installed: true,
            voice_preserving_installed: true,
        };

        assert!(offline_bundle_runtime_ready_from_flags(ready));

        let mut missing_voice = ready;
        missing_voice.voice_preserving_installed = false;
        assert!(!offline_bundle_runtime_ready_from_flags(missing_voice));

        let mut missing_diarization = ready;
        missing_diarization.diarization_installed = false;
        assert!(!offline_bundle_runtime_ready_from_flags(
            missing_diarization
        ));

        let mut missing_python = ready;
        missing_python.venv_ready = false;
        assert!(!offline_bundle_runtime_ready_from_flags(missing_python));

        let mut missing_node = ready;
        missing_node.node_installed = false;
        assert!(!offline_bundle_runtime_ready_from_flags(missing_node));

        let mut missing_provider = ready;
        missing_provider.youtube_po_provider_installed = false;
        assert!(!offline_bundle_runtime_ready_from_flags(missing_provider));
    }

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test]
    fn wp0230_canonical_install_discovers_held_remount_before_new_journal() {
        let dir=tempfile::tempdir().unwrap(); let paths=AppPaths::new(dir.path().join("app")); db::ensure_schema(&paths).unwrap();
        let old=jobs::enqueue_install_phase2_packs_v1_with_options(&paths,false).unwrap();
        { let conn=db::write_context(&paths).unwrap(); conn.execute("UPDATE job SET status='succeeded' WHERE id=?1",[&old.id]).unwrap(); }
        let new=jobs::enqueue_install_phase2_packs_v1_with_options(&paths,true).unwrap(); jobs::set_queue_paused(&paths,true).unwrap();
        { let conn=db::write_context(&paths).unwrap();
          for n in 0..201 { conn.execute("INSERT INTO job(id,type,status,progress,params_json,created_at_ms,logs_path) VALUES(?1,'dummy_sleep','queued',0,'{}',9999999999999,'owned')",[format!("other-{n}")]).unwrap(); }
        }
        assert!(!paths.install_logs_dir().join("phase2/latest.json").exists());
        let found=phase2_canonical_install(&paths,None).unwrap().unwrap();
        assert_eq!(found.id,new.id); assert_eq!(found.attempt_no,new.attempt_no); assert_eq!(found.status,"queued"); assert!(found.held && found.force);
        let previous=phase2_canonical_install(&paths,Some(&old.id)).unwrap().unwrap(); assert_eq!(previous.status,"succeeded"); assert!(!previous.held);
        assert!(phase2_canonical_install(&paths,Some("other-0")).unwrap().is_none());
        assert_eq!(jobs::get_job(&paths,&new.id).unwrap().unwrap().params_json,new.params_json);
    }

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test]
    fn phase2_latest_state_marks_interrupted_steps_when_job_failed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.ensure_dirs().expect("profile dirs");
        db::ensure_schema(&paths).expect("schema ready before enqueue");
        let job = jobs::enqueue_dummy_sleep(&paths, 1).expect("enqueue");
        let finished_at_ms = now_epoch_ms_i64();
        let conn = db::open(&paths).expect("db");
        db::migrate(&conn).expect("migrate");
        conn.execute(
            "UPDATE job SET status='failed', error='interrupted by app shutdown', finished_at_ms=?1 WHERE id=?2",
            (finished_at_ms, &job.id),
        )
        .expect("mark failed");

        let state = serde_json::json!({
            "schema_version": 1,
            "job_id": job.id,
            "steps": [
                { "id": "portable_python_win64", "status": "done", "error": null },
                { "id": "python_toolchain", "status": "running", "error": null },
                { "id": "tts_voice_preserving_local_v1", "status": "queued", "error": null }
            ]
        });

        let (normalized, active, stale, job_status) = normalize_phase2_latest_state(&paths, state);
        assert!(!active);
        assert!(stale);
        assert_eq!(job_status.as_deref(), Some("failed"));

        let statuses = normalized
            .get("steps")
            .and_then(|value| value.as_array())
            .expect("steps")
            .iter()
            .map(|step| {
                step.get("status")
                    .and_then(|value| value.as_str())
                    .unwrap_or("")
            })
            .collect::<Vec<_>>();
        assert_eq!(statuses, vec!["done", "interrupted", "interrupted"]);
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

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test]
    fn agent_provider_verify_endpoint_admits_one_worker_and_joins_all_other_requests() {
        AGENT_PROVIDER_VERIFY_WORKER_ACTIVE.store(false, std::sync::atomic::Ordering::Release);
        AGENT_PROVIDER_VERIFY_FLIGHT_ID.store(0, std::sync::atomic::Ordering::Release);
        AGENT_PROVIDER_VERIFY_REQUEST_COUNT.store(0, std::sync::atomic::Ordering::Release);

        let owner = match admit_agent_provider_verify_flight() {
            AgentProviderVerifyAdmission::Owner {
                guard,
                request_count,
            } => {
                assert_eq!(request_count, 1);
                guard
            }
            AgentProviderVerifyAdmission::Joined { .. } => panic!("first request must own worker"),
        };
        let joins = (0..32)
            .map(|_| {
                std::thread::spawn(|| match admit_agent_provider_verify_flight() {
                    AgentProviderVerifyAdmission::Joined { flight_id, .. } => flight_id,
                    AgentProviderVerifyAdmission::Owner { .. } => {
                        panic!("only one request may own the active worker")
                    }
                })
            })
            .collect::<Vec<_>>();
        for join in joins {
            assert_eq!(join.join().expect("join admission probe"), owner.flight_id);
        }
        assert_eq!(
            AGENT_PROVIDER_VERIFY_REQUEST_COUNT.load(std::sync::atomic::Ordering::Acquire),
            33
        );
        drop(owner);
        assert!(!AGENT_PROVIDER_VERIFY_WORKER_ACTIVE.load(std::sync::atomic::Ordering::Acquire));

        match admit_agent_provider_verify_flight() {
            AgentProviderVerifyAdmission::Owner { guard, .. } => {
                assert_eq!(guard.flight_id, 2);
                drop(guard);
            }
            AgentProviderVerifyAdmission::Joined { .. } => {
                panic!("a terminal worker must release endpoint admission")
            }
        }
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

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test]
    fn headless_audit_disables_runtime_background_work() {
        assert!(runtime_background_work_enabled(false, false));
        assert!(!runtime_background_work_enabled(true, false));
        assert!(!runtime_background_work_enabled(false, true));
        assert!(!runtime_background_work_enabled(true, true));
    }

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test]
    fn background_launch_retains_production_runtime_without_weakening_headless_isolation() {
        assert!(!agent_background_requested(&[]).unwrap());
        assert!(agent_background_requested(&["--agent-background".into()]).unwrap());
        assert!(agent_background_requested(&["--agent-background".into(), "--agent-headless".into()]).is_err());
        assert!(runtime_background_work_enabled(false, false));
        assert!(!runtime_background_work_enabled(false, true));
    }

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test]
    fn startup_database_gate_initializes_schema_and_reports_ready() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.ensure_dirs().expect("app dirs");
        let startup = Arc::new(Mutex::new(StartupTracker::new()));

        let _ready = ensure_startup_database_ready(&paths, &startup).expect("database ready");

        assert!(paths.db_dir().join("app.sqlite").is_file());
        let tracker = startup.lock().expect("startup tracker");
        let schema = tracker
            .phases
            .iter()
            .find(|phase| phase.id == "db_schema")
            .expect("db_schema phase");
        assert_eq!(schema.state, "ready");
        assert!(schema.error.is_none());
    }

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test]
    fn startup_hydration_revisions_are_monotonic_and_terminal_is_stable() {
        let mut tracker = StartupTracker::new();
        tracker.set_hydration_progress(
            "bundle_discovery",
            "running",
            Some(10),
            Some(1),
            Some(100),
            Some(10),
            None,
        );
        let discovery_revision = tracker.revision;
        tracker.set_hydration_progress(
            "provider_tree_verify",
            "running",
            Some(10),
            Some(8),
            Some(100),
            Some(80),
            None,
        );
        assert!(tracker.revision > discovery_revision);
        tracker.set_hydration_progress(
            "ready",
            "ready",
            Some(10),
            Some(10),
            Some(100),
            Some(100),
            None,
        );
        let terminal_revision = tracker.revision;
        assert_eq!(tracker.hydration.terminal_outcome.as_deref(), Some("ready"));
        tracker.set_hydration_progress(
            "error",
            "error",
            None,
            None,
            None,
            None,
            Some("late error".to_string()),
        );
        assert_eq!(tracker.revision, terminal_revision);
        assert_eq!(tracker.hydration.terminal_outcome.as_deref(), Some("ready"));
        assert!(tracker.hydration.error.is_none());
    }

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test]
    fn startup_hydration_maps_foreground_provider_admission_and_resource_policy() {
        let mut tracker = StartupTracker::new();
        tracker.apply_provider_progress(&tools::ProviderVerificationProgress {
            schema_version: 1,
            semantic_key: "youtube_po_provider_tree_verify".to_string(),
            source_identity: "fixture-generation".to_string(),
            phase: "provider_tree_verify".to_string(),
            state: "running".to_string(),
            revision: 8,
            files_completed: 32,
            files_planned: None,
            bytes_completed: 8192,
            bytes_planned: None,
            scan_count: 1,
            started_at_ms: now_epoch_ms_i64(),
            updated_at_ms: now_epoch_ms_i64(),
            finished_at_ms: None,
            error: None,
            foreground_pressure_active: true,
            held_reason: Some("foreground_navigation_job_or_probe_demand".to_string()),
            resource_policy: "foreground_checkpoint_4_file_yield_16_file_2ms_sleep".to_string(),
        });

        assert_eq!(tracker.hydration.admission_state, "foreground_yielding");
        assert_eq!(
            tracker.hydration.held_reason.as_deref(),
            Some("foreground_navigation_job_or_probe_demand")
        );
        assert_eq!(
            tracker.hydration.resource_policy,
            "foreground_checkpoint_4_file_yield_16_file_2ms_sleep"
        );
        assert_eq!(tracker.hydration.provider_revision, Some(8));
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
    fn desktop_bootstrap_partial_initialization_failure_exits_after_error_receipt() {
        let run = include_str!("lib.rs").split_once("\npub fn run() {").unwrap().1;
        let error = run.split_once("match initialized {").unwrap().1;
        let failed = error.find("continuation_bootstrap.fail(error.clone())").unwrap();
        let receipt = error.find("\"startup_initialization_failed\"").unwrap();
        let exit = error.find("app.exit(1)").unwrap();
        assert!(failed < receipt && receipt < exit);
        let verification = run.split_once("let (paths, base_dir, install_proof) = match resolved {").unwrap().1;
        let worker_failure = verification.split_once("if !worker_bootstrap.may_continue()").unwrap().0;
        assert!(worker_failure.contains("worker_bootstrap.fail"));
        assert!(!worker_failure.contains("app.exit("));
    }

    #[test]
    fn desktop_setup_owns_install_proof_root_before_preferences() {
        let run = include_str!("lib.rs").split_once("\npub fn run() {").unwrap().1;
        let ownership = run.find("install_proof::prepare(").unwrap();
        let preferences = run.find("ui_preferences::prepare(app, &base_dir, cli_agent_headless)").unwrap();
        let window = run.find("tauri::WebviewWindowBuilder::from_config(app, &main_window)").unwrap();
        let worker = run.find(".name(\"desktop-runtime-verification\"").unwrap();
        let managed_runtime = run.find("AppPaths::installed(").unwrap();
        assert!(ownership < preferences && preferences < window && window < worker && worker < managed_runtime);
    }

    #[test]
    fn desktop_setup_keeps_database_gate_before_background_surfaces() {
        let source = include_str!("lib.rs");
        let run_source = source
            .split_once("\npub fn run() {")
            .expect("desktop run source")
            .1;
        let database_gate = run_source
            .find("let _database_ready = ensure_startup_database_ready")
            .expect("database-ready gate");
        for marker in [
            "let checkpoint_maintenance = database.start_checkpoint_maintenance()?;",
            "spawn_agent_bridge(&AppPaths::normalize_base_dir(&base_dir))",
            "set_startup_phase(&startup, &paths, \"offline_bundle\", \"pending\"",
            "spawn_watcher_supervisor(&resource_dir, &base_dir)",
            "jobs::start_runner(paths.clone())",
        ] {
            let background_surface = run_source
                .find(marker)
                .unwrap_or_else(|| panic!("missing startup background marker: {marker}"));
            assert!(
                database_gate < background_surface,
                "database-ready gate must precede {marker}"
            );
        }
    }

    #[test]
    fn desktop_checkpoint_owner_starts_before_bridge_for_headless_and_safe_mode() {
        let run = include_str!("lib.rs").split_once("\npub fn run() {").unwrap().1;
        let owner = run.find("let checkpoint_maintenance = database.start_checkpoint_maintenance()?;").unwrap();
        let reuse = run.find("let connection_reuse = database.start_connection_reuse()?;").unwrap();
        let offline_exit = run.find("run_offline_update_preservation_seed_one_shot(").unwrap();
        let bridge = run.find("spawn_agent_bridge(&AppPaths::normalize_base_dir(&base_dir))").unwrap();
        let background_gate = run.find("let runtime_background_work =").unwrap();
        assert!(offline_exit < owner && owner < reuse && reuse < bridge && bridge < background_gate);
        assert!(run.contains("checkpoint_maintenance: Mutex::new(Some(checkpoint_maintenance))"));
        assert!(run.contains("connection_reuse: Mutex::new(Some(connection_reuse))"));
    }

    #[test]
    fn desktop_checkpoint_owner_joins_after_runners_before_shared_deadline_drain() {
        let run = include_str!("lib.rs").split_once("\npub fn run() {").unwrap().1;
        let shutdown = run.split_once("if let tauri::RunEvent::Exit = event").unwrap().1;
        let reuse_explicit = shutdown.find("owner.begin_explicit_shutdown()").unwrap();
        let explicit = shutdown.find("agent_control::stop_explicit_runner()").unwrap();
        let runner = shutdown.find("runner.stop_and_join(jobs::JOB_RUNNER_SHUTDOWN_TIMEOUT)").unwrap();
        let deadline = shutdown.find("let database_shutdown_deadline =").unwrap();
        let maintenance = shutdown.find("owner.stop_and_join(database_shutdown_deadline.saturating_duration_since").unwrap();
        let gate = shutdown.find("if runner_join_succeeded && maintenance_join_succeeded").unwrap();
        let drain = shutdown.find(".shutdown_and_drain(database_shutdown_deadline.saturating_duration_since").unwrap();
        let release_guard = shutdown.find("drop(reuse_guard)").unwrap();
        assert!(reuse_explicit < explicit && explicit < runner && runner < deadline && deadline < maintenance && maintenance < gate && gate < drain && drain < release_guard);
        assert!(shutdown.contains("skipped_maintenance_not_joined"));
        assert!(shutdown.contains("poisoned.into_inner().take(), true"));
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

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test]
    fn jobs_tracks_bridge_response_serializes_the_canonical_engine_snapshot_shape() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        db::ensure_schema(&paths).expect("ensure schema");
        jobs::enqueue_dummy_sleep(&paths, 1).expect("enqueue other-video job");

        let expected = serde_json::to_value(
            jobs::get_job_tracks_runtime_snapshot(&paths).expect("engine snapshot"),
        )
        .expect("serialize engine snapshot");
        let (status, body) = jobs_tracks_bridge_response(&paths);
        assert_eq!(status, "200 OK");
        let bridge: serde_json::Value = serde_json::from_str(&body).expect("bridge json");
        assert_eq!(
            bridge, expected,
            "bridge must not project a different truth"
        );
        assert_eq!(bridge["tracks"].as_array().map(Vec::len), Some(9));
        assert_eq!(bridge["tracks"][0]["track"], "youtube_single");
        assert!(bridge["tracks"][0].get("configured_budget").is_some());
        assert!(bridge["tracks"][0].get("total").is_some());
        assert!(bridge["unclassified"].is_object());
        assert!(bridge["youtube_gate"].is_object());
    }

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test]
    fn diagnostics_app_state_snapshot_export_writes_json_and_markdown() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.ensure_dirs().expect("ensure dirs");
        db::ensure_schema(&paths).expect("ensure schema");

        let startup = StartupStatus {
            revision: 7,
            updated_at_ms: 2,
            offline_bundle_state: "ready".to_string(),
            offline_bundle_started_at_ms: Some(1),
            offline_bundle_finished_at_ms: Some(2),
            offline_bundle_error: None,
            progress_pct: 1.0,
            active_phase_id: None,
            phases: vec![
                StartupPhase {
                    id: "app_dirs".to_string(),
                    label: "App data + output layout".to_string(),
                    state: "ready".to_string(),
                    started_at_ms: Some(1),
                    finished_at_ms: Some(2),
                    error: None,
                },
                StartupPhase {
                    id: "offline_bundle".to_string(),
                    label: "Offline bundle hydration".to_string(),
                    state: "ready".to_string(),
                    started_at_ms: Some(1),
                    finished_at_ms: Some(2),
                    error: None,
                },
            ],
            hydration: OfflineHydrationProgress {
                revision: 7,
                phase_id: "ready".to_string(),
                phase_label: "Hydration ready".to_string(),
                state: "ready".to_string(),
                files_planned: None,
                files_completed: None,
                bytes_planned: None,
                bytes_completed: None,
                provider_scan_count: Some(1),
                updated_at_ms: 2,
                terminal_outcome: Some("ready".to_string()),
                error: None,
                provider_revision: Some(3),
                provider_source_identity: Some("fixture-generation".to_string()),
                provider_updated_at_ms: Some(2),
                provider_progress_fresh: true,
                admission_state: "terminal".to_string(),
                held_reason: None,
                resource_policy: "single_flight_32_file_yield_256_file_1ms_checkpoint".to_string(),
            },
        };

        let snapshot = build_diagnostics_app_state_snapshot(
            &paths,
            "VoxVulgi".to_string(),
            "0.1.5".to_string(),
            startup,
        )
        .expect("snapshot");
        let export = write_diagnostics_app_state_snapshot_exports(
            &snapshot,
            &dir.path().join("support").join("app-state"),
        )
        .expect("export");

        let json_text = std::fs::read_to_string(&export.json_path).expect("json");
        let markdown_text = std::fs::read_to_string(&export.markdown_path).expect("markdown");
        assert!(json_text.contains("\"feature_health\""));
        assert!(json_text.contains("\"jobs_tracks\""));
        assert_eq!(snapshot.jobs_tracks.tracks.len(), 9);
        assert!(markdown_text.contains("# VoxVulgi app-state snapshot"));
        assert!(markdown_text.contains("## Feature health"));
        assert!(markdown_text.contains("## Scheduler tracks"));
        for track in [
            "youtube_single",
            "youtube_recurring",
            "instagram_single",
            "instagram_recurring",
            "tiktok_single",
            "tiktok_recurring",
            "other_video",
            "image_archive",
            "localization",
        ] {
            assert!(markdown_text.contains(&format!("| `{track}` |")));
        }
        assert!(markdown_text.contains("| `unclassified` |"));
        assert!(markdown_text.contains("### Shared YouTube start gate"));
        assert!(markdown_text.contains("Next eligible start:"));
        assert!(markdown_text.contains("Hold reason:"));

        if let Ok(proof_dir) = std::env::var("VOXVULGI_WP0135_PROOF_DIR") {
            let proof_dir = std::path::PathBuf::from(proof_dir);
            std::fs::create_dir_all(&proof_dir).expect("create proof dir");
            std::fs::copy(
                &export.json_path,
                proof_dir.join("sample_app_state_snapshot.json"),
            )
            .expect("copy json proof");
            std::fs::copy(
                &export.markdown_path,
                proof_dir.join("sample_app_state_snapshot.md"),
            )
            .expect("copy markdown proof");
        }
    }

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test]
    fn localization_consumer_falls_back_only_for_canonical_absence_not_lineage_failure() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().join("app"));
        paths.ensure_dirs().expect("dirs");
        db::ensure_schema(&paths).expect("schema");
        let item_id = "consumer-lineage-item";
        let generation_id = format!("localization-preview-{}", "a".repeat(64));
        let dub_dir = paths.derived_item_dir(item_id).join("dub_preview");
        std::fs::create_dir_all(&dub_dir).expect("dub dir");
        let legacy_fixed = dub_dir.join("mux_dub_preview_v1.mkv");
        std::fs::write(&legacy_fixed, b"unverified-fixed-path-bytes").expect("legacy fixed");
        let immutable_path = dub_dir.join(format!("mux_dub_preview_v1.gen-{}.mkv", "a".repeat(64)));
        let conn = db::open(&paths).expect("db");
        conn.execute(
            "INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path) VALUES(?1,1,'local_file','file://source','Source','source.mp4')",
            [item_id],
        )
        .expect("item");
        conn.execute(
            "INSERT INTO job(id,item_id,type,status,progress,params_json,created_at_ms,logs_path) VALUES('mux-consumer',?1,'mux_dub_preview_v1','succeeded',1,'{}',1,'mux.log')",
            [item_id],
        )
        .expect("job");
        conn.execute(
            "INSERT INTO localization_preview_publication(generation_id,item_id,variant_key,input_fingerprint_sha256,input_fingerprint_json,artifact_path,artifact_bytes,artifact_sha256,staging_path,source_job_id,phase,created_at_ms,updated_at_ms) VALUES(?1,?2,'','fingerprint','{}',?3,1,'deadbeef',?4,'mux-consumer','committed',1,1)",
            rusqlite::params![
                generation_id,
                item_id,
                immutable_path.to_string_lossy(),
                dub_dir.join("missing-staging.mkv").to_string_lossy()
            ],
        )
        .expect("publication");
        conn.execute(
            "INSERT INTO localization_preview_active(item_id,variant_key,generation_id,source_job_created_at_ms,source_job_id,updated_at_ms) VALUES(?1,'',?2,1,'mux-consumer',1)",
            rusqlite::params![item_id, generation_id],
        )
        .expect("active");
        drop(conn);

        let error = localization_preview_consumer_path(&paths, item_id, None, legacy_fixed.clone())
            .expect_err("missing committed immutable bytes must not fall back");
        assert!(error.contains("immutable-lineage verification"), "{error}");

        let absent_fixed = dub_dir.join("legacy-without-active.mkv");
        assert_eq!(
            localization_preview_consumer_path(
                &paths,
                "item-with-no-active-publication",
                None,
                absent_fixed.clone(),
            )
            .expect("canonical absence permits legacy routing"),
            absent_fixed
        );

        let published_item = "consumer-published-item";
        let published_generation = format!("localization-preview-{}", "c".repeat(64));
        let published_dir = paths.derived_item_dir(published_item).join("dub_preview");
        std::fs::create_dir_all(&published_dir).expect("published dir");
        let published_fixed = published_dir.join("mux_dub_preview_v1.mkv");
        std::fs::write(&published_fixed, b"legacy-must-not-mask-published-active")
            .expect("published fixed fallback");
        let conn = db::open(&paths).expect("published db");
        conn.execute(
            "INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path)
             VALUES(?1,1,'local_file','file://published','Published','source.mp4')",
            [published_item],
        )
        .expect("published item");
        conn.execute(
            "INSERT INTO job(id,item_id,type,status,progress,params_json,created_at_ms,logs_path)
             VALUES('mux-published-consumer',?1,'mux_dub_preview_v1','succeeded',1,'{}',1,'mux.log')",
            [published_item],
        )
        .expect("published job");
        conn.execute(
            "INSERT INTO localization_preview_publication(
               generation_id,item_id,variant_key,input_fingerprint_sha256,input_fingerprint_json,
               artifact_path,artifact_bytes,artifact_sha256,staging_path,source_job_id,phase,
               created_at_ms,updated_at_ms
             ) VALUES(?1,?2,'','published-fingerprint','{}',?3,1,'published-hash',?4,
                      'mux-published-consumer','published',1,1)",
            rusqlite::params![
                published_generation,
                published_item,
                published_dir
                    .join(format!("mux_dub_preview_v1.gen-{}.mkv", "c".repeat(64)))
                    .to_string_lossy(),
                published_dir.join("published-stage.mkv").to_string_lossy(),
            ],
        )
        .expect("published publication");
        conn.execute_batch(
            "DROP TRIGGER trg_localization_preview_active_committed_insert;
             DROP TRIGGER trg_localization_preview_active_committed_update;",
        )
        .expect("simulate upgraded pre-v44 active pointer");
        conn.execute(
            "INSERT INTO localization_preview_active(
               item_id,variant_key,generation_id,source_job_created_at_ms,source_job_id,updated_at_ms
             ) VALUES(?1,'',?2,1,'mux-published-consumer',1)",
            rusqlite::params![published_item, published_generation],
        )
        .expect("published active pointer");
        drop(conn);
        let error =
            localization_preview_consumer_path(&paths, published_item, None, published_fixed)
                .expect_err("published active lineage must not route to fixed legacy bytes");
        assert!(
            error.contains("non-committed publication phase published"),
            "{error}"
        );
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

#[cfg(not(feature = "surreal_desktop_build"))]
fn diagnostics_count_value(conn: &rusqlite::Connection, sql: &str) -> Result<u64, String> {
    conn.query_row(sql, [], |row| row.get::<_, i64>(0))
        .map(|value| value.max(0) as u64)
        .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn diagnostics_key_counts(
    conn: &rusqlite::Connection,
    sql: &str,
) -> Result<Vec<DiagnosticsKeyCount>, String> {
    let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            let key: Option<String> = row.get(0)?;
            let count: i64 = row.get(1)?;
            Ok(DiagnosticsKeyCount {
                key: key
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| "(unknown)".to_string()),
                count: count.max(0) as u64,
            })
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn build_job_queue_snapshot(paths: &AppPaths) -> Result<DiagnosticsJobQueueSnapshot, String> {
    let conn = db::open_readonly(paths).map_err(|e| e.to_string())?;
    let total = diagnostics_count_value(&conn, "SELECT COUNT(*) FROM job")?;
    let queued = diagnostics_count_value(&conn, "SELECT COUNT(*) FROM job WHERE status='queued'")?;
    let running =
        diagnostics_count_value(&conn, "SELECT COUNT(*) FROM job WHERE status='running'")?;
    let succeeded =
        diagnostics_count_value(&conn, "SELECT COUNT(*) FROM job WHERE status='succeeded'")?;
    let failed = diagnostics_count_value(&conn, "SELECT COUNT(*) FROM job WHERE status='failed'")?;
    let canceled =
        diagnostics_count_value(&conn, "SELECT COUNT(*) FROM job WHERE status='canceled'")?;
    let active_batch_count = diagnostics_count_value(
        &conn,
        "SELECT COUNT(DISTINCT batch_id) FROM job WHERE batch_id IS NOT NULL AND TRIM(batch_id) <> '' AND status IN ('queued','running')",
    )?;

    let mut stmt = conn
        .prepare(
            "SELECT id, type, item_id, created_at_ms, COALESCE(error, '') \
             FROM job WHERE status='failed' ORDER BY created_at_ms DESC LIMIT 10",
        )
        .map_err(|e| e.to_string())?;
    let failures = stmt
        .query_map([], |row| {
            Ok(DiagnosticsRecentJobFailure {
                id: row.get(0)?,
                job_type: row.get(1)?,
                item_id: row.get(2)?,
                created_at_ms: row.get::<_, i64>(3)?,
                error: row.get::<_, String>(4)?,
            })
        })
        .map_err(|e| e.to_string())?;
    let mut recent_failures = Vec::new();
    for row in failures {
        recent_failures.push(row.map_err(|e| e.to_string())?);
    }

    Ok(DiagnosticsJobQueueSnapshot {
        total,
        queued,
        running,
        succeeded,
        failed,
        canceled,
        active_batch_count,
        recent_failures,
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn build_library_snapshot(paths: &AppPaths) -> Result<DiagnosticsLibrarySnapshot, String> {
    let (
        total_items,
        by_source_type,
        by_provider,
        subtitle_track_count,
        translated_en_track_count,
        item_speaker_count,
        item_voice_plan_count,
        voice_template_count,
        voice_cast_pack_count,
    ) = {
        let conn = db::open_readonly(paths).map_err(|e| e.to_string())?;
        (
            diagnostics_count_value(&conn, "SELECT COUNT(*) FROM library_item")?,
            diagnostics_key_counts(
                &conn,
                "SELECT source_type, COUNT(*) FROM library_item GROUP BY source_type ORDER BY COUNT(*) DESC, source_type ASC",
            )?,
            diagnostics_key_counts(
                &conn,
                "SELECT provider, COUNT(*) FROM ingest_provenance GROUP BY provider ORDER BY COUNT(*) DESC, provider ASC",
            )?,
            diagnostics_count_value(&conn, "SELECT COUNT(*) FROM subtitle_track")?,
            diagnostics_count_value(
                &conn,
                "SELECT COUNT(*) FROM subtitle_track WHERE kind='translated' AND lang='en'",
            )?,
            diagnostics_count_value(&conn, "SELECT COUNT(*) FROM item_speaker")?,
            diagnostics_count_value(&conn, "SELECT COUNT(*) FROM item_voice_plan")?,
            diagnostics_count_value(&conn, "SELECT COUNT(*) FROM voice_template")?,
            diagnostics_count_value(&conn, "SELECT COUNT(*) FROM voice_cast_pack")?,
        )
    };

    Ok(DiagnosticsLibrarySnapshot {
        total_items,
        by_source_type,
        by_provider,
        subtitle_track_count,
        translated_en_track_count,
        item_speaker_count,
        item_voice_plan_count,
        voice_template_count,
        voice_cast_pack_count,
        voice_library_profile_count: voice_library::list_voice_library_profiles(paths, None)
            .map(|rows| rows.len() as u64)
            .map_err(|e| e.to_string())?,
        youtube_subscription_count: subscriptions::list_youtube_subscriptions(paths)
            .map(|rows| rows.len() as u64)
            .map_err(|e| e.to_string())?,
        instagram_subscription_count: instagram_subscriptions::list_instagram_subscriptions(paths)
            .map(|rows| rows.len() as u64)
            .map_err(|e| e.to_string())?,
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

#[cfg(not(feature = "surreal_desktop_build"))]
fn build_diagnostics_app_state_snapshot(
    paths: &AppPaths,
    app_name: String,
    app_version: String,
    startup: StartupStatus,
) -> Result<DiagnosticsAppStateSnapshot, String> {
    let app = DiagnosticsInfo {
        app_data_dir: paths.base_dir.to_string_lossy().to_string(),
        runtime: paths.runtime_provenance(),
        db_path: paths
            .db_dir()
            .join("app.sqlite")
            .to_string_lossy()
            .to_string(),
        app_name,
        app_version,
        engine_version: diagnostics::engine_version().to_string(),
    };
    let download_roots = build_download_dir_status(paths)?;
    let diagnostics_trace_dir = build_diagnostics_trace_dir_status(paths)?;
    let ffmpeg = tools::ffmpeg_tools_status(paths);
    let ytdlp = tools::ytdlp_tools_status(paths);
    let js_runtime = tools::js_runtime_tools_status(paths);
    let python = tools::python_toolchain_status(paths);
    let portable_python = tools::portable_python_status(paths);
    let spleeter = tools::spleeter_pack_status(paths);
    let demucs = tools::demucs_pack_status(paths);
    let diarization = tools::diarization_pack_status(paths);
    let tts_preview = tools::tts_preview_pack_status(paths);
    let tts_neural_local_v1 = tools::tts_neural_local_v1_pack_status(paths);
    let tts_voice_preserving_local_v1 = tools::tts_voice_preserving_local_v1_pack_status(paths);
    let voice_backend_catalog = voice_backends::backend_catalog(paths);
    let voice_backend_recommendation = voice_backends::recommend_backend(paths, Default::default());
    let voice_backend_adapter_count = voice_backend_adapters::list_voice_backend_adapters(paths)
        .map(|rows| rows.len())
        .unwrap_or(0);
    let models = ModelStore::new(paths.clone())
        .inventory()
        .map_err(|e| e.to_string())?;
    let performance_tier = tools::performance_tier_status(paths);
    let batch_on_import_rules =
        config::load_batch_on_import_rules(paths).map_err(|e| e.to_string())?;
    let optional_diarization_backend =
        config::load_optional_diarization_backend_status(paths).map_err(|e| e.to_string())?;
    let storage = diagnostics::storage_breakdown(paths).map_err(|e| e.to_string())?;
    let thumbnail_cache = library::thumbnail_cache_status(paths).map_err(|e| e.to_string())?;
    let jobs = build_job_queue_snapshot(paths)?;
    let jobs_tracks = jobs::get_job_tracks_runtime_snapshot(paths).map_err(|e| e.to_string())?;
    let library = build_library_snapshot(paths)?;
    let recent_trace = read_recent_diagnostics_trace_entries(paths, 40)?;
    let feature_health = build_feature_health_rows(
        paths,
        &startup,
        &ffmpeg,
        &ytdlp,
        &js_runtime,
        &python,
        &tts_neural_local_v1,
        &tts_voice_preserving_local_v1,
        &models,
        &diagnostics_trace_dir,
        &jobs,
    );

    Ok(DiagnosticsAppStateSnapshot {
        generated_at_ms: now_epoch_ms_i64(),
        app,
        startup,
        download_roots,
        diagnostics_trace_dir,
        ffmpeg,
        ytdlp,
        js_runtime,
        python,
        portable_python,
        spleeter,
        demucs,
        diarization,
        tts_preview,
        tts_neural_local_v1,
        tts_voice_preserving_local_v1,
        voice_backend_catalog,
        voice_backend_recommendation,
        voice_backend_adapter_count,
        models,
        performance_tier,
        batch_on_import_rules,
        optional_diarization_backend,
        storage,
        thumbnail_cache,
        jobs,
        jobs_tracks,
        library,
        recent_trace,
        feature_health,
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
        // WP-0353: a SurrealDB profile has no `db/app.sqlite`; report its store folder.
        db_path: if {
            // WP-0354 MT-04: decided at compile time in a SurrealDB build.
            #[cfg(not(feature = "surreal_desktop_build"))]
            let sqlite_retired = db::application_sqlite_retired();
            #[cfg(feature = "surreal_desktop_build")]
            let sqlite_retired = true;
            sqlite_retired
        } {
            state.paths.base_dir.join("surrealkv")
        } else {
            state.paths.db_dir().join("app.sqlite")
        }
        .to_string_lossy()
        .to_string(),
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

#[cfg(not(feature = "surreal_desktop_build"))]
fn summarize_tracks_for_outputs(
    _paths: &AppPaths,
    tracks: &[subtitle_tracks::SubtitleTrackRow],
    include: impl Fn(&subtitle_tracks::SubtitleTrackRow) -> bool,
) -> TrackAvailabilitySummary {
    summarize_tracks_for_outputs_with(tracks, include, |path| Some(std::path::PathBuf::from(path)))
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

#[cfg(not(feature = "surreal_desktop_build"))]
fn localization_preview_consumer_path(
    paths: &AppPaths,
    item_id: &str,
    variant_label: Option<&str>,
    legacy_fixed_path: std::path::PathBuf,
) -> Result<std::path::PathBuf, String> {
    match jobs::localization_preview_consumer_outcome(paths, item_id, variant_label) {
        jobs::LocalizationPreviewConsumerOutcome::Active(path) => Ok(path),
        // Only the canonical absence of an active publication authorizes compatibility with
        // fixed-path MKVs produced by older builds. Integrity/path/hash failures are not absence.
        jobs::LocalizationPreviewConsumerOutcome::CanonicalAbsence => Ok(legacy_fixed_path),
        jobs::LocalizationPreviewConsumerOutcome::LineageFailure(error) => Err(format!(
            "Active localization preview failed immutable-lineage verification: {error}"
        )),
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn build_item_outputs(paths: &AppPaths, item_id: &str) -> Result<ItemOutputs, String> {
    let item_id = item_id.trim().to_string();
    if item_id.is_empty() {
        return Err("missing required key itemId".to_string());
    }

    let item = library::get_item_by_id(paths, &item_id).map_err(|e| e.to_string())?;
    let item_dir = paths.derived_item_dir(&item_id);
    let dub_preview_dir = item_dir.join("dub_preview");
    let mix_path = dub_preview_dir.join("mix_dub_preview_v1.wav");
    let mux_mp4_path = dub_preview_dir.join("mux_dub_preview_v1.mp4");
    let mux_mkv_path = localization_preview_consumer_path(
        paths,
        &item_id,
        None,
        dub_preview_dir.join("mux_dub_preview_v1.mkv"),
    )?;
    let export_pack_path = item_dir.join("exports").join("export_pack_v1.zip");
    let tracks = subtitle_tracks::list_tracks(paths, &item_id).unwrap_or_default();
    let source_summary =
        summarize_tracks_for_outputs(paths, &tracks, |track| track.kind == "source");
    let translated_en_summary = summarize_tracks_for_outputs(paths, &tracks, |track| {
        track.kind == "translated" && is_english_lang_tag(&track.lang)
    });
    let item_jobs = jobs::list_jobs_for_item(paths, &item_id, 80, 0).unwrap_or_default();
    let mix_exists = mix_path.exists();
    let mux_mp4_exists = mux_mp4_path.exists();
    let mux_mkv_exists = mux_mkv_path.exists();
    let export_pack_exists = export_pack_path.exists();
    let source_audio_fallback_mix = latest_mix_job_used_source_audio_fallback(&item_jobs);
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
    let recent_jobs = item_jobs.iter().take(40).cloned().collect();

    let resolved_source_media = library::resolve_media_path(paths, &item.media_path)
        .unwrap_or_else(|_| std::path::PathBuf::from(&item.media_path));
    Ok(ItemOutputs {
        item_id,
        source_media_path: resolved_source_media.to_string_lossy().to_string(),
        source_media_exists: resolved_source_media.is_file(),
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
        recent_jobs,
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn job_status_from_db(value: &str) -> jobs::JobStatus {
    match value {
        "queued" => jobs::JobStatus::Queued,
        "running" => jobs::JobStatus::Running,
        "succeeded" => jobs::JobStatus::Succeeded,
        "canceled" => jobs::JobStatus::Canceled,
        _ => jobs::JobStatus::Failed,
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn query_localization_home_jobs_by_item(
    conn: &rusqlite::Connection,
    item_ids: &[String],
) -> Result<std::collections::BTreeMap<String, Vec<jobs::JobRow>>, String> {
    if item_ids.is_empty() {
        return Ok(std::collections::BTreeMap::new());
    }
    let placeholders = std::iter::repeat("?")
        .take(item_ids.len())
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!(
        r#"
SELECT
  id,
  item_id,
  batch_id,
  type,
  status,
  progress,
  error,
  created_at_ms,
  started_at_ms,
  finished_at_ms,
  logs_path,
  params_json,
  track
FROM job
WHERE item_id IN ({placeholders})
ORDER BY item_id ASC, created_at_ms DESC
"#
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(
            rusqlite::params_from_iter(item_ids.iter().map(String::as_str)),
            |row| {
                let status_str: String = row.get(4)?;
                let persisted_track: Option<String> = row.get(12)?;
                Ok(jobs::JobRow {
                    id: row.get(0)?,
                    item_id: row.get(1)?,
                    batch_id: row.get(2)?,
                    job_type: row.get(3)?,
                    status: job_status_from_db(&status_str),
                    progress: row.get(5)?,
                    error: row.get(6)?,
                    created_at_ms: row.get(7)?,
                    started_at_ms: row.get(8)?,
                    finished_at_ms: row.get(9)?,
                    logs_path: row.get(10)?,
                    params_json: row.get(11)?,
                    target_title: None,
                    target_title_provenance: None,
                    target_title_problem: None,
                    retry_of_job_id: None,
                    retry_replacement_job_id: None,
                    track: jobs::durable_job_track_label(persisted_track.as_deref()),
                    attempt_no: 1,
                })
            },
        )
        .map_err(|e| e.to_string())?;

    let mut by_item = std::collections::BTreeMap::<String, Vec<jobs::JobRow>>::new();
    for row in rows {
        let job = row.map_err(|e| e.to_string())?;
        let Some(item_id) = job.item_id.clone() else {
            continue;
        };
        let entry = by_item.entry(item_id).or_default();
        if entry.len() < 80 {
            entry.push(job);
        }
    }
    Ok(by_item)
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn query_localization_home_tracks_by_item(
    conn: &rusqlite::Connection,
    item_ids: &[String],
) -> Result<std::collections::BTreeMap<String, Vec<subtitle_tracks::SubtitleTrackRow>>, String> {
    if item_ids.is_empty() {
        return Ok(std::collections::BTreeMap::new());
    }
    let placeholders = std::iter::repeat("?")
        .take(item_ids.len())
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!(
        r#"
SELECT
  id,
  item_id,
  kind,
  lang,
  format,
  path,
  created_by,
  version
FROM subtitle_track
WHERE item_id IN ({placeholders})
ORDER BY item_id ASC, kind ASC, lang ASC, version DESC
"#
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(
            rusqlite::params_from_iter(item_ids.iter().map(String::as_str)),
            |row| {
                Ok(subtitle_tracks::SubtitleTrackRow {
                    id: row.get(0)?,
                    item_id: row.get(1)?,
                    kind: row.get(2)?,
                    lang: row.get(3)?,
                    format: row.get(4)?,
                    path: row.get(5)?,
                    created_by: row.get(6)?,
                    version: row.get(7)?,
                })
            },
        )
        .map_err(|e| e.to_string())?;

    let mut by_item =
        std::collections::BTreeMap::<String, Vec<subtitle_tracks::SubtitleTrackRow>>::new();
    for row in rows {
        let track = row.map_err(|e| e.to_string())?;
        by_item
            .entry(track.item_id.clone())
            .or_default()
            .push(track);
    }
    Ok(by_item)
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn build_localization_home_item_outputs(
    paths: &AppPaths,
    item_id: &str,
    tracks: &[subtitle_tracks::SubtitleTrackRow],
    item_jobs: &[jobs::JobRow],
) -> Result<ItemOutputs, String> {
    let source_media = library::get_item_by_id(paths, item_id)
        .ok()
        .and_then(|item| library::resolve_media_path(paths, &item.media_path).ok());
    let mux_mkv_path = localization_preview_consumer_path(
        paths,
        item_id,
        None,
        paths.derived_item_dir(item_id).join("dub_preview/mux_dub_preview_v1.mkv"),
    )?;
    Ok(build_localization_home_outputs_from_records(
        paths, item_id, tracks, item_jobs, source_media, mux_mkv_path, None, None, false,
    ))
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

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
async fn media_asset_allow(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    item_id: Option<String>,
    itemId: Option<String>,
    path: String,
) -> Result<String, String> {
    let item_id = item_id
        .or(itemId)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "missing required key itemId".to_string())?;
    let paths = state.paths.clone();
    let candidate_path = path.trim().to_string();
    let canonical = tauri::async_runtime::spawn_blocking(move || {
        let item = library::get_item_by_id(&paths, &item_id).map_err(|error| error.to_string())?;
        validate_media_asset_candidate(&paths, &item_id, &item.media_path, &candidate_path)
    })
    .await
    .map_err(|error| error.to_string())??;
    app.asset_protocol_scope()
        .allow_file(&canonical)
        .map_err(|error| format!("failed to allow media preview path: {error}"))?;
    Ok(canonical.to_string_lossy().to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
async fn item_outputs(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
) -> Result<ItemOutputs, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "item_outputs");
    let item_id = item_id
        .or(itemId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key itemId".to_string())?;
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || build_item_outputs(&paths, &item_id))
        .await
        .map_err(|e| e.to_string())?;
    result.map_err(|e| trace_database_command_error(&trace_paths, "item_outputs", e))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
async fn localization_home_item_outputs(
    state: State<'_, AppState>,
    item_ids: Option<Vec<String>>,
    itemIds: Option<Vec<String>>,
) -> Result<Vec<ItemOutputs>, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "localization_home_item_outputs");
    let item_ids: Vec<String> = item_ids
        .or(itemIds)
        .unwrap_or_default()
        .into_iter()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .take(40)
        .collect();
    if item_ids.is_empty() {
        return Ok(Vec::new());
    }
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || build_localization_home_outputs(&paths, &item_ids))
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| {
        trace_database_command_error(&trace_paths, "localization_home_item_outputs", e)
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn build_localization_home_outputs(paths: &AppPaths, item_ids: &[String]) -> Result<Vec<ItemOutputs>, String> {
    let conn = db::open_readonly(paths).map_err(|e| e.to_string())?;
    let jobs_by_item = query_localization_home_jobs_by_item(&conn, item_ids)?;
    let tracks_by_item = query_localization_home_tracks_by_item(&conn, item_ids)?;
    drop(conn);
    item_ids.iter().map(|item_id| {
        let jobs = jobs_by_item.get(item_id).map(Vec::as_slice).unwrap_or(&[]);
        let tracks = tracks_by_item.get(item_id).map(Vec::as_slice).unwrap_or(&[]);
        build_localization_home_item_outputs(paths, item_id, tracks, jobs)
    }).collect()
}

#[cfg(test)]
mod wp0338_home_reader_tests {
    use super::*;

    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test]
    fn wp0338_home_outputs_release_reader_before_nested_item_and_file_work() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("app"));
        db::ensure_schema(&paths).unwrap();
        let media = dir.path().join("source.mkv");
        std::fs::write(&media, b"reader-scope-fixture").unwrap();
        {
            let conn = db::write_context(&paths).unwrap();
            conn.execute("INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path) VALUES('home-reader',1,'local',?1,'Reader title',?1)", [media.to_string_lossy().to_string()]).unwrap();
        }
        let database = db::AppDatabase::for_paths(&paths).unwrap();
        let held = (0..3).map(|i| database.read_context(db::DatabaseOperationContext::new("wp0338", format!("held-{i}"))).unwrap()).collect::<Vec<_>>();
        let outputs = build_localization_home_outputs(&paths, &["home-reader".into()]).unwrap();
        assert_eq!(outputs.len(), 1);
        assert!(outputs[0].source_media_exists);
        assert!(!outputs[0].source_media_path.is_empty());
        assert_eq!(database.snapshot().active_readers, 3);
        drop(held);
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
// WP-0245: batched read for the Jobs page and other panels that previously
// fanned out per-item `library_get` invokes from a `Promise.all`. One Tauri
// dispatch, one read-only connection, one `SELECT … WHERE id IN (...)`.
// Missing ids are silently skipped; order is not guaranteed to match input
// (callers index by `LibraryItem.id`).
#[tauri::command]
#[allow(non_snake_case)]
async fn library_get_many(
    state: State<'_, AppState>,
    item_ids: Option<Vec<String>>,
    itemIds: Option<Vec<String>>,
) -> Result<Vec<library::LibraryItem>, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "library_get_many");
    let ids: Vec<String> = item_ids
        .or(itemIds)
        .unwrap_or_default()
        .into_iter()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .take(200)
        .collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let id_refs: Vec<&str> = ids.iter().map(String::as_str).collect();
        library::list_items_by_ids(&paths, &id_refs).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| trace_database_command_error(&trace_paths, "library_get_many", e))
}

#[cfg(not(feature = "surreal_desktop_build"))]
// WP-0245: batched equivalent of `item_outputs` for panels (Jobs, Library)
// that previously fanned out one Tauri dispatch per visible item. Uses one
// read-only SQLite connection and bounded batch queries for the whole request.
// Order of returned vec matches input order.
#[tauri::command]
#[allow(non_snake_case)]
async fn item_outputs_many(
    state: State<'_, AppState>,
    item_ids: Option<Vec<String>>,
    itemIds: Option<Vec<String>>,
) -> Result<Vec<ItemOutputs>, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "item_outputs_many");
    let ids: Vec<String> = item_ids
        .or(itemIds)
        .unwrap_or_default()
        .into_iter()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .take(200)
        .collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || build_localization_home_outputs(&paths, &ids))
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| trace_database_command_error(&trace_paths, "item_outputs_many", e))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn library_thumbnail_data_url(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
) -> Result<Option<String>, String> {
    let paths = state.paths.clone();
    let item_id = item_id
        .or(itemId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key itemId".to_string())?;

    tauri::async_runtime::spawn_blocking(move || {
        let Some(path) =
            library::ensure_thumbnail_path(&paths, &item_id).map_err(|e| e.to_string())?
        else {
            return Ok(None);
        };
        let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
        let mime = mime_from_path(&path);
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        Ok(Some(format!("data:{mime};base64,{encoded}")))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
fn item_qc_report_v1_load(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
    track_id: Option<String>,
    trackId: Option<String>,
    variant_label: Option<String>,
    variantLabel: Option<String>,
) -> Result<Option<serde_json::Value>, String> {
    let item_id = item_id
        .or(itemId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key itemId".to_string())?;
    let track_id = track_id
        .or(trackId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key trackId".to_string())?;

    let variant_label = variant_label
        .or(variantLabel)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let file_name = match variant_label.as_deref() {
        Some(label) => format!("qc_report_v1_{track_id}_{label}.json"),
        None => format!("qc_report_v1_{track_id}.json"),
    };
    let path = state
        .paths
        .derived_item_dir(&item_id)
        .join("qc")
        .join(file_name);
    if !path.exists() {
        return Ok(None);
    }

    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    let parsed: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    Ok(Some(parsed))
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

#[cfg(not(feature = "surreal_desktop_build"))]
fn qc_report_identity(file_name: &str) -> (Option<String>, Option<String>) {
    let Some(stem) = file_name.strip_suffix(".json") else {
        return (None, None);
    };
    let Some(rest) = stem.strip_prefix("qc_report_v1_") else {
        return (None, None);
    };
    let mut parts = rest.splitn(2, '_');
    let track_id = parts.next().map(|value| value.trim().to_string());
    let variant_label = normalize_variant_label(parts.next());
    (track_id.filter(|value| !value.is_empty()), variant_label)
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
fn item_artifacts_list_v1(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
) -> Result<Vec<ArtifactInfo>, String> {
    let item_id = item_id
        .or(itemId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key itemId".to_string())?;

    let item_dir = state.paths.derived_item_dir(&item_id);
    let mut out: Vec<ArtifactInfo> = Vec::new();

    let mut push = |id: &str,
                    title: &str,
                    group: &str,
                    kind: ArtifactKind,
                    job_type: Option<&str>,
                    variant_label: Option<String>,
                    track_id: Option<String>,
                    mux_container: Option<&str>,
                    tts_backend_id: Option<&str>,
                    rerun_kind: Option<ArtifactRerunKind>,
                    path: std::path::PathBuf| {
        let voice_clone_meta = load_artifact_voice_clone_meta(&kind, &path);
        out.push(ArtifactInfo {
            id: id.to_string(),
            title: title.to_string(),
            path: path.to_string_lossy().to_string(),
            exists: path.exists(),
            group: group.to_string(),
            kind,
            job_type: job_type.map(|value| value.to_string()),
            variant_label,
            track_id,
            mux_container: mux_container.map(|value| value.to_string()),
            tts_backend_id: tts_backend_id.map(|value| value.to_string()),
            voice_clone_outcome: voice_clone_meta
                .as_ref()
                .and_then(|value| value.voice_clone_outcome.clone()),
            voice_clone_requested_segments: voice_clone_meta
                .as_ref()
                .and_then(|value| value.voice_clone_requested_segments),
            voice_clone_converted_segments: voice_clone_meta
                .as_ref()
                .and_then(|value| value.voice_clone_converted_segments),
            voice_clone_fallback_segments: voice_clone_meta
                .as_ref()
                .and_then(|value| value.voice_clone_fallback_segments),
            voice_clone_standard_tts_segments: voice_clone_meta
                .as_ref()
                .and_then(|value| value.voice_clone_standard_tts_segments),
            rerun_kind,
        });
    };

    // Separation
    push(
        "sep_spleeter_vocals",
        "Vocals (Spleeter)",
        "Separation",
        ArtifactKind::SeparationStem,
        Some("separate_audio_spleeter"),
        None,
        None,
        None,
        None,
        Some(ArtifactRerunKind::SeparateSpleeter),
        item_dir
            .join("separation")
            .join("spleeter_2stems")
            .join("vocals.wav"),
    );
    push(
        "sep_spleeter_background",
        "Background (Spleeter)",
        "Separation",
        ArtifactKind::SeparationStem,
        Some("separate_audio_spleeter"),
        None,
        None,
        None,
        None,
        Some(ArtifactRerunKind::SeparateSpleeter),
        item_dir
            .join("separation")
            .join("spleeter_2stems")
            .join("background.wav"),
    );
    push(
        "sep_demucs_vocals",
        "Vocals (Demucs)",
        "Separation",
        ArtifactKind::SeparationStem,
        Some("separate_audio_demucs_v1"),
        None,
        None,
        None,
        None,
        Some(ArtifactRerunKind::SeparateDemucs),
        item_dir
            .join("separation")
            .join("demucs_two_stems_v1")
            .join("vocals.wav"),
    );
    push(
        "sep_demucs_background",
        "Background (Demucs)",
        "Separation",
        ArtifactKind::SeparationStem,
        Some("separate_audio_demucs_v1"),
        None,
        None,
        None,
        None,
        Some(ArtifactRerunKind::SeparateDemucs),
        item_dir
            .join("separation")
            .join("demucs_two_stems_v1")
            .join("background.wav"),
    );

    // Vocals cleanup
    push(
        "cleanup_vocals",
        "Vocals cleaned",
        "Cleanup",
        ArtifactKind::CleanupAudio,
        Some("clean_vocals_v1"),
        None,
        None,
        None,
        None,
        Some(ArtifactRerunKind::CleanVocals),
        item_dir.join("cleanup").join("vocals_clean_v1.wav"),
    );

    // TTS manifests
    push(
        "tts_pyttsx3_manifest",
        "TTS manifest (pyttsx3)",
        "TTS",
        ArtifactKind::TtsManifest,
        Some("tts_preview_pyttsx3_v1"),
        None,
        None,
        None,
        Some("pyttsx3_v1"),
        Some(ArtifactRerunKind::TtsPyttsx3),
        item_dir
            .join("tts_preview")
            .join("pyttsx3_v1")
            .join("manifest.json"),
    );
    push(
        "tts_neural_manifest",
        "TTS manifest (neural local v1)",
        "TTS",
        ArtifactKind::TtsManifest,
        Some("tts_neural_local_v1"),
        None,
        None,
        None,
        Some("tts_neural_local_v1"),
        Some(ArtifactRerunKind::TtsNeuralLocalV1),
        item_dir
            .join("tts_preview")
            .join("tts_neural_local_v1")
            .join("manifest.json"),
    );
    push(
        "tts_voice_preserving_manifest",
        "TTS manifest (voice-preserving)",
        "TTS",
        ArtifactKind::TtsManifest,
        Some("dub_voice_preserving_v1"),
        None,
        None,
        None,
        Some("openvoice_v2"),
        Some(ArtifactRerunKind::DubVoicePreservingV1),
        item_dir
            .join("tts_preview")
            .join("dub_voice_preserving_v1")
            .join("manifest.json"),
    );
    let voice_preserving_variants_dir = item_dir
        .join("tts_preview")
        .join("dub_voice_preserving_v1")
        .join("variants");
    if let Ok(entries) = std::fs::read_dir(&voice_preserving_variants_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(label) = path.file_name().and_then(|value| value.to_str()) else {
                continue;
            };
            push(
                &format!("tts_voice_preserving_manifest_variant_{label}"),
                &format!("TTS manifest (voice-preserving {label})"),
                "TTS alternates",
                ArtifactKind::TtsManifest,
                Some("dub_voice_preserving_v1"),
                normalize_variant_label(Some(label)),
                None,
                None,
                Some("openvoice_v2"),
                Some(ArtifactRerunKind::DubVoicePreservingV1),
                path.join("manifest.json"),
            );
        }
    }
    push(
        "tts_cosyvoice_manifest",
        "TTS manifest (CosyVoice 2)",
        "TTS",
        ArtifactKind::TtsManifest,
        Some("dub_voice_preserving_v1"),
        None,
        None,
        None,
        Some("cosyvoice"),
        Some(ArtifactRerunKind::DubVoicePreservingV1),
        item_dir
            .join("tts_preview")
            .join("cosyvoice")
            .join("manifest.json"),
    );
    let cosyvoice_variants_dir = item_dir
        .join("tts_preview")
        .join("cosyvoice")
        .join("variants");
    if let Ok(entries) = std::fs::read_dir(&cosyvoice_variants_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(label) = path.file_name().and_then(|value| value.to_str()) else {
                continue;
            };
            push(
                &format!("tts_cosyvoice_manifest_variant_{label}"),
                &format!("TTS manifest (CosyVoice 2 {label})"),
                "TTS alternates",
                ArtifactKind::TtsManifest,
                Some("dub_voice_preserving_v1"),
                normalize_variant_label(Some(label)),
                None,
                None,
                Some("cosyvoice"),
                Some(ArtifactRerunKind::DubVoicePreservingV1),
                path.join("manifest.json"),
            );
        }
    }
    let tts_root = item_dir.join("tts_preview");
    if let Ok(entries) = std::fs::read_dir(&tts_root) {
        for entry in entries.flatten() {
            let backend_dir = entry.path();
            if !backend_dir.is_dir() {
                continue;
            }
            let Some(backend_id) = backend_dir.file_name().and_then(|value| value.to_str()) else {
                continue;
            };
            if matches!(
                backend_id,
                "pyttsx3_v1" | "tts_neural_local_v1" | "dub_voice_preserving_v1" | "cosyvoice"
            ) {
                continue;
            }

            push(
                &format!("tts_manifest_backend_{backend_id}"),
                &format!("TTS manifest ({backend_id})"),
                "TTS experiments",
                ArtifactKind::TtsManifest,
                Some("experimental_voice_backend_render_v1"),
                None,
                None,
                None,
                Some(backend_id),
                Some(ArtifactRerunKind::ExperimentalVoiceBackendRenderV1),
                backend_dir.join("manifest.json"),
            );
            push(
                &format!("tts_request_backend_{backend_id}"),
                &format!("TTS request ({backend_id})"),
                "TTS experiments",
                ArtifactKind::TtsRequest,
                Some("experimental_voice_backend_render_v1"),
                None,
                None,
                None,
                Some(backend_id),
                Some(ArtifactRerunKind::ExperimentalVoiceBackendRenderV1),
                backend_dir.join("request.json"),
            );
            push(
                &format!("tts_report_backend_{backend_id}"),
                &format!("TTS report ({backend_id})"),
                "TTS experiments",
                ArtifactKind::TtsReport,
                Some("experimental_voice_backend_render_v1"),
                None,
                None,
                None,
                Some(backend_id),
                Some(ArtifactRerunKind::ExperimentalVoiceBackendRenderV1),
                backend_dir.join("report.json"),
            );

            let variants_dir = backend_dir.join("variants");
            let Ok(variant_entries) = std::fs::read_dir(&variants_dir) else {
                continue;
            };
            for variant_entry in variant_entries.flatten() {
                let variant_path = variant_entry.path();
                if !variant_path.is_dir() {
                    continue;
                }
                let Some(label) = variant_path.file_name().and_then(|value| value.to_str()) else {
                    continue;
                };
                push(
                    &format!("tts_manifest_backend_{backend_id}_variant_{label}"),
                    &format!("TTS manifest ({backend_id} {label})"),
                    "TTS experiment alternates",
                    ArtifactKind::TtsManifest,
                    Some("experimental_voice_backend_render_v1"),
                    normalize_variant_label(Some(label)),
                    None,
                    None,
                    Some(backend_id),
                    Some(ArtifactRerunKind::ExperimentalVoiceBackendRenderV1),
                    variant_path.join("manifest.json"),
                );
                push(
                    &format!("tts_request_backend_{backend_id}_variant_{label}"),
                    &format!("TTS request ({backend_id} {label})"),
                    "TTS experiment alternates",
                    ArtifactKind::TtsRequest,
                    Some("experimental_voice_backend_render_v1"),
                    normalize_variant_label(Some(label)),
                    None,
                    None,
                    Some(backend_id),
                    Some(ArtifactRerunKind::ExperimentalVoiceBackendRenderV1),
                    variant_path.join("request.json"),
                );
                push(
                    &format!("tts_report_backend_{backend_id}_variant_{label}"),
                    &format!("TTS report ({backend_id} {label})"),
                    "TTS experiment alternates",
                    ArtifactKind::TtsReport,
                    Some("experimental_voice_backend_render_v1"),
                    normalize_variant_label(Some(label)),
                    None,
                    None,
                    Some(backend_id),
                    Some(ArtifactRerunKind::ExperimentalVoiceBackendRenderV1),
                    variant_path.join("report.json"),
                );
            }
        }
    }

    // Dub preview
    push(
        "dub_mix",
        "Mix dub preview (WAV)",
        "Dub preview",
        ArtifactKind::DubMix,
        Some("mix_dub_preview_v1"),
        None,
        None,
        None,
        None,
        Some(ArtifactRerunKind::MixDubPreviewV1),
        item_dir.join("dub_preview").join("mix_dub_preview_v1.wav"),
    );
    push(
        "dub_speech_stem",
        "Speech stem (WAV)",
        "Dub preview",
        ArtifactKind::DubSpeechStem,
        Some("mix_dub_preview_v1"),
        None,
        None,
        None,
        None,
        Some(ArtifactRerunKind::MixDubPreviewV1),
        item_dir
            .join("dub_preview")
            .join("speech_dub_preview_v1.wav"),
    );
    push(
        "dub_mux_mp4",
        "Legacy mux dub preview (MP4)",
        "Dub preview",
        ArtifactKind::DubMux,
        Some("mux_dub_preview_v1"),
        None,
        None,
        Some("mp4"),
        None,
        Some(ArtifactRerunKind::MuxDubPreviewV1),
        item_dir.join("dub_preview").join("mux_dub_preview_v1.mp4"),
    );
    push(
        "dub_mux_mkv",
        "Mux dub preview (MKV)",
        "Dub preview",
        ArtifactKind::DubMux,
        Some("mux_dub_preview_v1"),
        None,
        None,
        Some("mkv"),
        None,
        Some(ArtifactRerunKind::MuxDubPreviewV1),
        localization_preview_consumer_path(
            &state.paths,
            &item_id,
            None,
            item_dir.join("dub_preview").join("mux_dub_preview_v1.mkv"),
        )?,
    );
    let alternate_dir = item_dir.join("dub_preview").join("alternates");
    if let Ok(entries) = std::fs::read_dir(&alternate_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(label) = path.file_name().and_then(|value| value.to_str()) else {
                continue;
            };
            push(
                &format!("dub_mix_variant_{label}"),
                &format!("Mix dub preview ({label})"),
                "Dub alternates",
                ArtifactKind::DubMix,
                Some("mix_dub_preview_v1"),
                normalize_variant_label(Some(label)),
                None,
                None,
                None,
                Some(ArtifactRerunKind::MixDubPreviewV1),
                path.join("mix_dub_preview_v1.wav"),
            );
            push(
                &format!("dub_speech_stem_variant_{label}"),
                &format!("Speech stem ({label})"),
                "Dub alternates",
                ArtifactKind::DubSpeechStem,
                Some("mix_dub_preview_v1"),
                normalize_variant_label(Some(label)),
                None,
                None,
                None,
                Some(ArtifactRerunKind::MixDubPreviewV1),
                path.join("speech_dub_preview_v1.wav"),
            );
            push(
                &format!("dub_mux_mp4_variant_{label}"),
                &format!("Legacy mux dub preview MP4 ({label})"),
                "Dub alternates",
                ArtifactKind::DubMux,
                Some("mux_dub_preview_v1"),
                normalize_variant_label(Some(label)),
                None,
                Some("mp4"),
                None,
                Some(ArtifactRerunKind::MuxDubPreviewV1),
                path.join("mux_dub_preview_v1.mp4"),
            );
            push(
                &format!("dub_mux_mkv_variant_{label}"),
                &format!("Mux dub preview MKV ({label})"),
                "Dub alternates",
                ArtifactKind::DubMux,
                Some("mux_dub_preview_v1"),
                normalize_variant_label(Some(label)),
                None,
                Some("mkv"),
                None,
                Some(ArtifactRerunKind::MuxDubPreviewV1),
                localization_preview_consumer_path(
                    &state.paths,
                    &item_id,
                    Some(label),
                    path.join("mux_dub_preview_v1.mkv"),
                )?,
            );
        }
    }

    // Export
    push(
        "export_pack",
        "Export pack (zip)",
        "Export",
        ArtifactKind::ExportPack,
        Some("export_pack_v1"),
        None,
        None,
        None,
        None,
        Some(ArtifactRerunKind::ExportPackV1),
        item_dir.join("exports").join("export_pack_v1.zip"),
    );
    let export_dir = item_dir.join("exports");
    if let Ok(entries) = std::fs::read_dir(&export_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
                continue;
            };
            if name == "export_pack_v1.zip" || !name.to_ascii_lowercase().ends_with(".zip") {
                continue;
            }
            push(
                &format!("export_{}", name.replace('.', "_")),
                &format!("Export pack ({name})"),
                "Export alternates",
                ArtifactKind::ExportPack,
                Some("export_pack_v1"),
                normalize_variant_label(Some(
                    name.strip_prefix("export_pack_v1_")
                        .and_then(|value| value.strip_suffix(".zip"))
                        .unwrap_or(""),
                )),
                None,
                None,
                None,
                Some(ArtifactRerunKind::ExportPackV1),
                path,
            );
        }
    }

    let voice_cleanup_dir = item_dir.join("voice").join("cleanup");
    if let Ok(speaker_dirs) = std::fs::read_dir(&voice_cleanup_dir) {
        for speaker_dir in speaker_dirs.flatten() {
            let speaker_path = speaker_dir.path();
            if !speaker_path.is_dir() {
                continue;
            }
            let speaker_label = speaker_path
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or("speaker");
            if let Ok(cleanups) = std::fs::read_dir(&speaker_path) {
                for cleanup in cleanups.flatten() {
                    let cleanup_path = cleanup.path();
                    if !cleanup_path.is_dir() {
                        continue;
                    }
                    let cleanup_id = cleanup_path
                        .file_name()
                        .and_then(|value| value.to_str())
                        .unwrap_or("cleanup");
                    let manifest_path = cleanup_path.join("manifest.json");
                    let speaker_title = if manifest_path.exists() {
                        std::fs::read(&manifest_path)
                            .ok()
                            .and_then(|bytes| {
                                serde_json::from_slice::<voice_cleanup::VoiceReferenceCleanupRecord>(
                                    &bytes,
                                )
                                .ok()
                            })
                            .map(|manifest| {
                                let label = manifest.speaker_key.trim();
                                if label.is_empty() {
                                    speaker_label.to_string()
                                } else {
                                    label.to_string()
                                }
                            })
                            .unwrap_or_else(|| speaker_label.to_string())
                    } else {
                        speaker_label.to_string()
                    };
                    push(
                        &format!("voice_cleanup_{speaker_label}_{cleanup_id}"),
                        &format!("Voice cleanup {speaker_title} ({cleanup_id})"),
                        "Voice cleanup",
                        ArtifactKind::CleanupAudio,
                        None,
                        None,
                        None,
                        None,
                        None,
                        None,
                        cleanup_path.join("cleaned_ref.wav"),
                    );
                    push(
                        &format!("voice_cleanup_manifest_{speaker_label}_{cleanup_id}"),
                        &format!("Voice cleanup manifest {speaker_title} ({cleanup_id})"),
                        "Voice cleanup",
                        ArtifactKind::CleanupManifest,
                        None,
                        None,
                        None,
                        None,
                        None,
                        None,
                        manifest_path,
                    );
                }
            }
        }
    }

    // QC reports
    let qc_dir = item_dir.join("qc");
    if qc_dir.exists() {
        if let Ok(entries) = std::fs::read_dir(&qc_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if name.to_lowercase().ends_with(".json") {
                    push(
                        &format!("qc_{name}"),
                        &format!("QC report ({name})"),
                        "QC",
                        ArtifactKind::QcReport,
                        Some("qc_report_v1"),
                        qc_report_identity(name).1,
                        qc_report_identity(name).0,
                        None,
                        None,
                        None,
                        path,
                    );
                }
            }
        }
    }

    let benchmark_dir = item_dir.join("voice_benchmark");
    if benchmark_dir.exists() {
        if let Ok(entries) = std::fs::read_dir(&benchmark_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
                    continue;
                };
                let lower = name.to_ascii_lowercase();
                if !(lower.ends_with(".json") || lower.ends_with(".md")) {
                    continue;
                }
                push(
                    &format!("benchmark_{}", name.replace('.', "_")),
                    &format!("Voice benchmark ({name})"),
                    "Benchmark",
                    ArtifactKind::BenchmarkReport,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    path,
                );
            }
        }
    }

    let curation_dir = item_dir.join("voice_reference_curation");
    if curation_dir.exists() {
        if let Ok(entries) = std::fs::read_dir(&curation_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
                    continue;
                };
                let lower = name.to_ascii_lowercase();
                if !(lower.ends_with(".json") || lower.ends_with(".md")) {
                    continue;
                }
                push(
                    &format!("reference_curation_{}", name.replace('.', "_")),
                    &format!("Reference curation ({name})"),
                    "Reference curation",
                    ArtifactKind::ReferenceCurationReport,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    path,
                );
            }
        }
    }

    out.sort_by(|a, b| {
        a.group
            .cmp(&b.group)
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.id.cmp(&b.id))
    });

    Ok(out)
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn item_export_mux_preview_mp4(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
    out_path: Option<String>,
    outPath: Option<String>,
) -> Result<ExportedFile, String> {
    let paths = state.paths.clone();
    let item_id = item_id
        .or(itemId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key itemId".to_string())?;
    let out_path = out_path
        .or(outPath)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key outPath".to_string())?;

    tauri::async_runtime::spawn_blocking(move || {
        let dub_dir = paths.derived_item_dir(&item_id).join("dub_preview");
        let src_mkv = localization_preview_consumer_path(
            &paths,
            &item_id,
            None,
            dub_dir.join("mux_dub_preview_v1.mkv"),
        )?;
        let out_ext = std::path::Path::new(&out_path)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();

        if out_ext != "mkv" {
            return Err("managed video exports must use an .mkv destination".to_string());
        }
        let legacy_mp4 = dub_dir.join("mux_dub_preview_v1.mp4");
        let src = if src_mkv.is_file() {
            src_mkv
        } else if legacy_mp4.is_file() {
            legacy_mp4
        } else {
            return Err("No playable muxed preview source was found".to_string());
        };

        let dst = std::path::PathBuf::from(&out_path);
        if let Some(parent) = dst.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        jobs::export_managed_video_as_mkv(&paths, &src, &dst).map_err(|e| e.to_string())?;
        let bytes = std::fs::metadata(&dst).map(|m| m.len()).unwrap_or(0);
        Ok(ExportedFile {
            out_path: dst.to_string_lossy().to_string(),
            file_bytes: bytes,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn item_export_source_media(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
    out_path: Option<String>,
    outPath: Option<String>,
) -> Result<ExportedFile, String> {
    let paths = state.paths.clone();
    let item_id = item_id
        .or(itemId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key itemId".to_string())?;
    let out_path = out_path
        .or(outPath)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key outPath".to_string())?;

    tauri::async_runtime::spawn_blocking(move || {
        let item = library::get_item_by_id(&paths, &item_id).map_err(|e| e.to_string())?;
        let src =
            library::resolve_media_path(&paths, &item.media_path).map_err(|e| e.to_string())?;
        if !src.is_file() {
            return Err(format!("source media not found: {}", item.media_path));
        }
        let dst = std::path::PathBuf::from(&out_path);
        let out_ext = dst
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("");
        if !out_ext.eq_ignore_ascii_case("mkv") {
            return Err("managed source-video exports must use an .mkv destination".to_string());
        }
        if let Some(parent) = dst.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        jobs::export_managed_video_as_mkv(&paths, &src, &dst).map_err(|e| e.to_string())?;
        let bytes = std::fs::metadata(&dst).map(|m| m.len()).unwrap_or(0);
        Ok(ExportedFile {
            out_path: dst.to_string_lossy().to_string(),
            file_bytes: bytes,
        })
    })
    .await
    .map_err(|e| e.to_string())?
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

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn database_runtime_status(
    state: State<'_, AppState>,
) -> Result<DatabaseRuntimeStatus, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "database_runtime_status");
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || DatabaseRuntimeStatus {
        snapshot: database.snapshot(),
        wal_health: database.wal_health(),
        contract: DatabaseRuntimeContract {
            writer_queue_capacity: db::WRITER_QUEUE_CAPACITY,
            writer_admission_timeout_ms: db::WRITER_ADMISSION_TIMEOUT
                .as_millis()
                .min(u64::MAX as u128) as u64,
            writer_fairness_policy: db::WRITER_FAIRNESS_POLICY,
            writer_batch_max_operations: db::WRITER_BATCH_MAX_OPERATIONS,
            read_executor_limit: db::READ_EXECUTOR_LIMIT,
            read_admission_capacity: db::READ_ADMISSION_CAPACITY,
            read_admission_timeout_ms: db::READ_ADMISSION_TIMEOUT.as_millis().min(u64::MAX as u128)
                as u64,
            long_reader_warning_ms: db::LONG_READER_WARNING_MS,
            shutdown_drain_timeout_ms: db::SHUTDOWN_DRAIN_TIMEOUT.as_millis().min(u64::MAX as u128)
                as u64,
            checkpoint_policy: db::CHECKPOINT_POLICY,
            cancellation_policy: db::CANCELLATION_POLICY,
            idempotent_retry_limit: db::IDEMPOTENT_RETRY_LIMIT,
            operation_receipt_capacity: db::OPERATION_RECEIPT_CAPACITY,
        },
    })
    .await
    .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn database_checkpoint_passive(
    state: State<'_, AppState>,
) -> Result<db::WalCheckpointReceipt, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "database_checkpoint_passive");
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || database.checkpoint_passive())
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

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn diagnostics_export_bundle(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    out_path: String,
) -> Result<diagnostics::DiagnosticsBundleResult, String> {
    let out_path = out_path.trim().to_string();
    if out_path.is_empty() {
        return Err("out_path is empty".to_string());
    }

    let package = app.package_info();
    let app_name = package.name.to_string();
    let app_version = package.version.to_string();
    let paths = state.paths.clone();

    tauri::async_runtime::spawn_blocking(move || {
        diagnostics::export_diagnostics_bundle(
            &paths,
            std::path::PathBuf::from(out_path),
            &app_name,
            &app_version,
        )
    })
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

#[cfg(not(feature = "surreal_desktop_build"))]
fn build_safe_mode_status(state: &AppState) -> Result<SafeModeStatus, String> {
    let persisted_enabled = config::load_safe_mode_config(&state.paths)
        .map(|value| value.enabled)
        .unwrap_or(false);
    let queue_paused = jobs::get_queue_control(&state.paths)
        .map(|value| value.paused)
        .unwrap_or(false);

    Ok(SafeModeStatus {
        enabled: state.safe_mode_enabled.load(Ordering::SeqCst),
        persisted_enabled,
        cli_enabled: state.safe_mode_cli,
        queue_paused,
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn safe_mode_status(state: State<'_, AppState>) -> Result<SafeModeStatus, String> {
    build_safe_mode_status(&state)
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

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn diagnostics_app_state_snapshot(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<DiagnosticsAppStateSnapshot, String> {
    let package = app.package_info();
    let app_name = package.name.to_string();
    let app_version = package.version.to_string();
    let paths = state.paths.clone();
    let startup = current_startup_status(&state)?;

    tauri::async_runtime::spawn_blocking(move || {
        build_diagnostics_app_state_snapshot(&paths, app_name, app_version, startup)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn diagnostics_export_app_state_snapshot(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    out_path: String,
) -> Result<DiagnosticsAppStateSnapshotExport, String> {
    let out_path = out_path.trim().to_string();
    if out_path.is_empty() {
        return Err("out_path is empty".to_string());
    }

    let package = app.package_info();
    let app_name = package.name.to_string();
    let app_version = package.version.to_string();
    let paths = state.paths.clone();
    let startup = current_startup_status(&state)?;

    tauri::async_runtime::spawn_blocking(move || {
        let snapshot =
            build_diagnostics_app_state_snapshot(&paths, app_name, app_version, startup)?;
        write_diagnostics_app_state_snapshot_exports(&snapshot, &std::path::PathBuf::from(out_path))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn safe_mode_set(state: State<'_, AppState>, enabled: bool) -> Result<SafeModeStatus, String> {
    config::save_safe_mode_config(&state.paths, &config::SafeModeConfig { enabled })
        .map_err(|e| e.to_string())?;
    state.safe_mode_enabled.store(enabled, Ordering::SeqCst);
    jobs::set_runner_safe_mode(enabled);

    let _ = jobs::set_queue_paused(&state.paths, enabled);
    build_safe_mode_status(&state)
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn downloads_dir_status(state: State<'_, AppState>) -> Result<DownloadDirStatus, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        build_download_dir_status(&paths)
    })
    .await
    .map_err(|error| error.to_string())?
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

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn diagnostics_capture_panel_transition(
    state: State<'_, AppState>,
    page: String,
    transition_id: u64,
    span_id: String,
    parent_span_id: Option<String>,
) -> Result<DiagnosticsPanelTransitionReceipt, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        activate_panel_capture_before_navigation(
            &paths,
            &page,
            transition_id,
            &span_id,
            parent_span_id.as_deref(),
        )
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn diagnostics_capture_panel_transition_cancel(
    state: State<'_, AppState>,
    incident_id: String,
    span_id: String,
) -> Result<bool, String> {
    cancel_superseded_panel_capture(&state.paths, incident_id.trim(), span_id.trim())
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
        if ["surrealkv", "sqlite_backup", "db", "config"].iter().any(|name| dir.join(name).exists()) {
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

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn config_batch_on_import_get(
    state: State<'_, AppState>,
) -> Result<config::BatchOnImportRules, String> {
    config::load_batch_on_import_rules(&state.paths).map_err(|e| e.to_string())
}

#[tauri::command]
fn config_batch_on_import_set(
    state: State<'_, AppState>,
    rules: config::BatchOnImportRules,
) -> Result<config::BatchOnImportRules, String> {
    config::save_batch_on_import_rules(&state.paths, &rules).map_err(|e| e.to_string())?;
    Ok(rules)
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn localization_pipeline_presets_get(
    state: State<'_, AppState>,
) -> Result<config::LocalizationPipelinePresetCatalog, String> {
    config::load_localization_pipeline_presets(&state.paths).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn localization_pipeline_presets_save(
    state: State<'_, AppState>,
    preset: config::LocalizationPipelinePreset,
) -> Result<config::LocalizationPipelinePresetCatalog, String> {
    config::save_localization_pipeline_preset(&state.paths, preset).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn localization_pipeline_presets_delete(
    state: State<'_, AppState>,
    preset_id: String,
) -> Result<config::LocalizationPipelinePresetCatalog, String> {
    config::delete_localization_pipeline_preset(&state.paths, &preset_id).map_err(|e| e.to_string())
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

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn root_rebind_dry_run(
    state: State<'_, AppState>,
    from_root: String,
) -> Result<root_rebind::RootRebindTaskStatus, String> {
    let paths = state.paths.clone();
    let from_root = from_root.trim().to_string();
    root_rebind::submit_root_rebind_task("dry_run", move || {
        root_rebind::root_rebind_dry_run(&paths, &from_root)
    })
    .map_err(|error| error.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn root_rebind_prepare(
    state: State<'_, AppState>,
    from_root: String,
    to_root: String,
    evidence: Vec<root_rebind::RootIdentityEvidence>,
) -> Result<root_rebind::RootRebindTaskStatus, String> {
    let paths = state.paths.clone();
    let from_root = from_root.trim().to_string();
    let to_root = to_root.trim().to_string();
    root_rebind::submit_root_rebind_task_cancellable("prepare", move |cancellation| {
        root_rebind::prepare_root_rebind_cancellable(
            &paths,
            &from_root,
            std::path::Path::new(&to_root),
            &evidence,
            &cancellation,
        )
    })
    .map_err(|error| error.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn root_rebind_apply(
    state: State<'_, AppState>,
    receipt_id: String,
    confirmation: String,
) -> Result<root_rebind::RootRebindTaskStatus, String> {
    let receipt_id = receipt_id.trim().to_string();
    if confirmation.trim() != format!("APPLY:{receipt_id}") {
        return Err(format!(
            "root rebind apply requires confirmation APPLY:{receipt_id}"
        ));
    }
    let paths = state.paths.clone();
    root_rebind::submit_root_rebind_task_cancellable("apply", move |cancellation| {
        root_rebind::apply_prepared_root_rebind_cancellable(
            &paths,
            &receipt_id,
            None,
            &cancellation,
        )
    })
    .map_err(|error| error.to_string())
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

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn root_rebind_rollback(
    state: State<'_, AppState>,
    receipt_id: String,
    confirmation: String,
) -> Result<root_rebind::RootRebindTaskStatus, String> {
    let receipt_id = receipt_id.trim().to_string();
    if confirmation.trim() != format!("ROLLBACK:{receipt_id}") {
        return Err(format!(
            "root rebind rollback requires confirmation ROLLBACK:{receipt_id}"
        ));
    }
    let paths = state.paths.clone();
    root_rebind::submit_root_rebind_task("rollback", move || {
        root_rebind::rollback_root_rebind(&paths, &receipt_id)
    })
    .map_err(|error| error.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn root_rebind_recover(
    state: State<'_, AppState>,
) -> Result<root_rebind::RootRebindTaskStatus, String> {
    let paths = state.paths.clone();
    root_rebind::submit_root_rebind_task("recover", move || {
        root_rebind::reconcile_incomplete_root_rebinds(&paths)
    })
    .map_err(|error| error.to_string())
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

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn provider_metadata_repair_page(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> Result<provider_metadata::ProviderTitleRepairPageReceipt, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        provider_metadata::repair_provider_titles_page(&paths, limit.unwrap_or(200))
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn provider_metadata_repair_status(
    state: State<'_, AppState>,
) -> Result<provider_metadata::ProviderTitleRepairStatus, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        provider_metadata::provider_title_repair_status(&paths)
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn provider_metadata_repair_reset(
    state: State<'_, AppState>,
    confirmation: String,
) -> Result<(), String> {
    if confirmation.trim() != "RESET_PROVIDER_TITLE_REPAIR_CHECKPOINT" {
        return Err(
            "provider metadata repair reset requires RESET_PROVIDER_TITLE_REPAIR_CHECKPOINT"
                .to_string(),
        );
    }
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        provider_metadata::reset_provider_title_repair_checkpoint(
            &paths,
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
                .min(i64::MAX as u128) as i64,
        )
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())
}

#[derive(Debug, serde::Serialize)]
struct YoutubeAuthStatus {
    manual_cookie_configured: bool,
    browser_cookie_source: Option<String>,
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
        browser_cookie_source: config_value.browser_cookie_source.clone(),
        last_verified_at_ms: config_value.last_verified_at_ms,
        reconnect_required_at_ms: config_value.reconnect_required_at_ms,
        credential_generation: revision.credential_generation,
        credential_fingerprint: revision.credential_fingerprint,
        cleanup_warning: None,
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn youtube_chrome_connector_export(
    parent_dir: String,
) -> Result<chrome_connector::ExportReceipt, String> {
    tauri::async_runtime::spawn_blocking(move || chrome_connector::export(&parent_dir))
        .await
        .map_err(|_| "Chrome connector export worker failed.".to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn config_youtube_auth_get(state: State<'_, AppState>) -> Result<YoutubeAuthStatus, String> {
    let config_value = config::load_youtube_auth_config(&state.paths)
        .map_err(|e| jobs::redact_auth_credential_locators(&e.to_string()))?;
    youtube_auth_status(&state.paths, &config_value)
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn config_youtube_auth_set(
    state: State<'_, AppState>,
    config_value: config::YoutubeAuthConfig,
    expected_credential_generation: Option<u64>,
    expected_credential_fingerprint: Option<String>,
) -> Result<YoutubeAuthStatus, String> {
    let _operation_guard = YOUTUBE_AUTH_OPERATION_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| "youtube auth operation lock is poisoned".to_string())?;
    set_youtube_auth_config_locked(&state.paths, config_value,
        expected_credential_generation, expected_credential_fingerprint)
}

#[cfg(not(feature = "surreal_desktop_build"))]
// Callers must hold YOUTUBE_AUTH_OPERATION_LOCK through save and any source-bound test.
fn set_youtube_auth_config_locked(
    paths: &AppPaths,
    config_value: config::YoutubeAuthConfig,
    expected_credential_generation: Option<u64>,
    expected_credential_fingerprint: Option<String>,
) -> Result<YoutubeAuthStatus, String> {
    let config_value = config::YoutubeAuthConfig {
        netscape_cookie_json: jobs::normalize_youtube_auth_cookie_for_storage(
            config_value.netscape_cookie_json,
        )
        .map_err(|e| jobs::redact_auth_credential_locators(&e.to_string()))?,
        browser_cookie_source: jobs::normalize_browser_cookie_source(
            config_value.browser_cookie_source.as_deref(),
        )
        .map_err(|e| jobs::redact_auth_credential_locators(&e.to_string()))?,
        last_verified_at_ms: None,
        reconnect_required_at_ms: None,
    };
    save_normalized_youtube_auth_locked(
        paths, config_value, expected_credential_generation, expected_credential_fingerprint,
    )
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

const YOUTUBE_SIGN_IN_URL: &str = "https://www.youtube.com/";

#[derive(Debug, serde::Serialize)]
struct YoutubeSignInLaunchResult {
    browser_source: String,
    url: String,
}

#[cfg(windows)]
fn youtube_browser_windows_candidates(browser_source: &str) -> Vec<std::path::PathBuf> {
    let program_files = std::env::var_os("ProgramFiles").map(std::path::PathBuf::from);
    let program_files_x86 = std::env::var_os("ProgramFiles(x86)").map(std::path::PathBuf::from);
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from);
    let mut candidates = Vec::new();
    let mut push_under = |root: &Option<std::path::PathBuf>, relative: &str| {
        if let Some(root) = root {
            candidates.push(root.join(relative));
        }
    };
    match browser_source {
        "firefox" => {
            push_under(&program_files, "Mozilla Firefox/firefox.exe");
            push_under(&program_files_x86, "Mozilla Firefox/firefox.exe");
        }
        "chrome" => {
            push_under(&program_files, "Google/Chrome/Application/chrome.exe");
            push_under(&program_files_x86, "Google/Chrome/Application/chrome.exe");
            push_under(&local_app_data, "Google/Chrome/Application/chrome.exe");
        }
        "edge" => {
            push_under(&program_files, "Microsoft/Edge/Application/msedge.exe");
            push_under(&program_files_x86, "Microsoft/Edge/Application/msedge.exe");
            push_under(&local_app_data, "Microsoft/Edge/Application/msedge.exe");
        }
        "opera" => {
            push_under(&local_app_data, "Programs/Opera/opera.exe");
            push_under(&program_files, "Opera/opera.exe");
            push_under(&program_files_x86, "Opera/opera.exe");
        }
        _ => {}
    }
    candidates
}

const INSTAGRAM_SIGN_IN_URL: &str = "https://www.instagram.com/";

#[derive(Debug, serde::Serialize)]
struct InstagramSignInLaunchResult {
    browser_source: String,
    url: String,
}

#[cfg(windows)]
fn launch_sign_in_in_browser(browser_source: &str, url: &str) -> Result<(), String> {
    let executable = youtube_browser_windows_candidates(browser_source)
        .into_iter()
        .find(|path| path.is_file())
        .ok_or_else(|| {
            format!(
                "Could not find {browser_source} on this computer. Open {url} in that browser yourself, sign in, then return here."
            )
        })?;
    std::process::Command::new(&executable)
        .arg(url)
        .spawn()
        .map_err(|err| format!("Could not open {}: {err}", executable.display()))?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn launch_sign_in_in_browser(browser_source: &str, url: &str) -> Result<(), String> {
    let app = match browser_source {
        "firefox" => "Firefox",
        "chrome" => "Google Chrome",
        "edge" => "Microsoft Edge",
        "opera" => "Opera",
        _ => return Err(format!("Unsupported browser: {browser_source}")),
    };
    std::process::Command::new("open")
        .args(["-a", app, url])
        .spawn()
        .map_err(|err| format!("Could not open {app}: {err}"))?;
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn launch_sign_in_in_browser(browser_source: &str, url: &str) -> Result<(), String> {
    let executable = match browser_source {
        "firefox" => "firefox",
        "chrome" => "google-chrome",
        "edge" => "microsoft-edge",
        "opera" => "opera",
        _ => return Err(format!("Unsupported browser: {browser_source}")),
    };
    std::process::Command::new(executable)
        .arg(url)
        .spawn()
        .map_err(|err| format!("Could not open {executable}: {err}"))?;
    Ok(())
}

#[cfg(windows)]
fn launch_youtube_sign_in_in_browser(browser_source: &str) -> Result<(), String> {
    launch_sign_in_in_browser(browser_source, YOUTUBE_SIGN_IN_URL)
}

#[cfg(target_os = "macos")]
fn launch_youtube_sign_in_in_browser(browser_source: &str) -> Result<(), String> {
    launch_sign_in_in_browser(browser_source, YOUTUBE_SIGN_IN_URL)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn launch_youtube_sign_in_in_browser(browser_source: &str) -> Result<(), String> {
    launch_sign_in_in_browser(browser_source, YOUTUBE_SIGN_IN_URL)
}

#[tauri::command]
fn youtube_auth_open_sign_in(browser_source: String) -> Result<YoutubeSignInLaunchResult, String> {
    let browser_source = jobs::normalize_browser_cookie_source(Some(&browser_source))
        .map_err(|err| err.to_string())?
        .ok_or_else(|| "Choose a supported browser first.".to_string())?;
    launch_youtube_sign_in_in_browser(&browser_source)?;
    Ok(YoutubeSignInLaunchResult {
        browser_source,
        url: YOUTUBE_SIGN_IN_URL.to_string(),
    })
}

#[tauri::command]
fn instagram_auth_open_sign_in(
    browser_source: String,
) -> Result<InstagramSignInLaunchResult, String> {
    let browser_source = jobs::normalize_browser_cookie_source(Some(&browser_source))
        .map_err(|err| err.to_string())?
        .ok_or_else(|| "Choose a supported browser first.".to_string())?;
    launch_sign_in_in_browser(&browser_source, INSTAGRAM_SIGN_IN_URL)?;
    Ok(InstagramSignInLaunchResult {
        browser_source,
        url: INSTAGRAM_SIGN_IN_URL.to_string(),
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn config_youtube_auth_preflight(
    state: State<'_, AppState>,
    url: Option<String>,
) -> Result<jobs::YoutubeAuthPreflightResult, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "config_youtube_auth_preflight");
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation_guard = YOUTUBE_AUTH_OPERATION_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .map_err(|_| "youtube auth operation lock is poisoned".to_string())?;
        jobs::youtube_auth_preflight(&paths, url)
            .map_err(|e| jobs::redact_auth_credential_locators(&e.to_string()))
    })
    .await
    .map_err(|error| error.to_string())?
}

// ---- WP-0263: global Instagram auth in Options (mirrors config_youtube_auth_*) ----

/// Frontend->backend payload for `config_instagram_auth_set`. `cookie` is the pasted Instagram
/// session cookie (a `Cookie:` header string, or a browser-extension cookie JSON array — the
/// engine normalizes both). `browser_cookie_source` is the browser to read session cookies from.
#[derive(Debug, Clone, serde::Deserialize)]
struct InstagramAuthConfigInput {
    #[serde(default)]
    cookie: Option<String>,
    #[serde(default)]
    browser_cookie_source: Option<String>,
}

/// Backend->frontend status for `config_instagram_auth_get` / `config_instagram_auth_set`.
/// The secret itself is never returned; only whether a global Instagram cookie or browser session is configured.
#[derive(Debug, Clone, serde::Serialize)]
struct InstagramAuthConfigStatus {
    configured: bool,
    manual_cookie_configured: bool,
    browser_cookie_source: Option<String>,
    credential_generation: u64,
    credential_fingerprint: String,
    cleanup_warning: Option<String>,
}

#[cfg(not(feature = "surreal_desktop_build"))]
/// Whether a global Instagram cookie or browser session is configured. Mirrors `config_youtube_auth_get`.
#[tauri::command]
fn config_instagram_auth_get(
    state: State<'_, AppState>,
) -> Result<InstagramAuthConfigStatus, String> {
    let revision = jobs::instagram_auth_revision(&state.paths)
        .map_err(|e| jobs::redact_auth_credential_locators(&e.to_string()))?;
    Ok(InstagramAuthConfigStatus {
        configured: revision.configured,
        manual_cookie_configured: revision.manual_cookie_configured,
        browser_cookie_source: revision.browser_cookie_source,
        credential_generation: revision.credential_generation,
        credential_fingerprint: revision.credential_fingerprint,
        cleanup_warning: revision.cleanup_warning,
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
/// Save (or clear) the global Instagram session.
#[tauri::command]
fn config_instagram_auth_set(
    state: State<'_, AppState>,
    config_value: InstagramAuthConfigInput,
    expected_credential_generation: Option<u64>,
    expected_credential_fingerprint: Option<String>,
) -> Result<InstagramAuthConfigStatus, String> {
    let revision = jobs::replace_global_instagram_auth_cookie(
        &state.paths,
        config_value.cookie,
        config_value.browser_cookie_source,
        expected_credential_generation,
        expected_credential_fingerprint.as_deref(),
    )
    .map_err(|e| jobs::redact_auth_credential_locators(&e.to_string()))?;
    Ok(InstagramAuthConfigStatus {
        configured: revision.configured,
        manual_cookie_configured: revision.manual_cookie_configured,
        browser_cookie_source: revision.browser_cookie_source,
        credential_generation: revision.credential_generation,
        credential_fingerprint: revision.credential_fingerprint,
        cleanup_warning: revision.cleanup_warning,
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
/// "Test saved Instagram session" — mirrors `config_youtube_auth_preflight`.
#[tauri::command]
async fn config_instagram_auth_preflight(
    state: State<'_, AppState>,
    url: Option<String>,
) -> Result<jobs::InstagramAuthPreflightResult, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "config_instagram_auth_preflight");
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        jobs::instagram_auth_preflight(&paths, url)
            .map_err(|e| jobs::redact_auth_credential_locators(&e.to_string()))
    })
    .await
    .map_err(|error| error.to_string())?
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

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn tools_ytdlp_status(
    state: State<'_, AppState>,
    force: Option<bool>,
) -> Result<tools::YtDlpToolsStatus, String> {
    let paths = state.paths.clone();
    let force = force.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        Ok(if force {
            tools::ytdlp_tools_status_forced(&paths)
        } else {
            tools::ytdlp_tools_status(&paths)
        })
    })
    .await
    .map_err(|e| e.to_string())?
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
#[cfg(not(feature = "surreal_desktop_build"))]
pub(crate) fn phase2_transfer_status_readback(paths: &AppPaths, job_id: &str) -> Result<serde_json::Value, String> {
        uuid::Uuid::parse_str(&job_id).map_err(|_| "invalid exact install job ID".to_string())?;
        // WP-0353: the SurrealDB desktop has no pack-install job type, so no install owns a transfer.
        if db::application_sqlite_retired() {
            return Ok(serde_json::json!({"canonical_install":null,"owner":null,"transfer":null}));
        }
        let canonical=jobs::get_job(&paths,&job_id).map_err(|e|e.to_string())?
            .filter(|job|job.job_type=="install_phase2_packs_v1");
        let Some(job)=canonical else {return Ok(serde_json::json!({"canonical_install":null,"owner":null,"transfer":null}));};
        let receipt=serde_json::json!({"id":job.id,"job_type":job.job_type,"attempt_no":job.attempt_no,"status":job.status,"progress":job.progress,"error":job.error});
        if job.status!=jobs::JobStatus::Running {return Ok(serde_json::json!({"canonical_install":receipt,"owner":null,"transfer":null}));}
        let path=paths.install_logs_dir().join("phase2").join(&job_id).join("state.json");
        let journal=std::fs::File::open(&path).ok().and_then(|file| {
            use std::io::Read;
            let mut bytes=Vec::new();file.take(1_048_577).read_to_end(&mut bytes).ok()?;
            if bytes.len()>1_048_576{return None;}serde_json::from_slice::<serde_json::Value>(&bytes).ok()
        });
        let step=journal.as_ref().filter(|state|state["job_id"].as_str()==Some(job_id))
            .and_then(|state|state["steps"].as_array()).and_then(|steps|steps.iter().find(|s|s["status"]=="running"))
            .and_then(|s|s["id"].as_str());
        let owner=step.map(|step|serde_json::json!({"job_id":job_id,"attempt_no":job.attempt_no,"job_type":"install_phase2_packs_v1","job_status":"running","step_id":step,"step_status":"running"}));
        let transfer=step.and_then(|step|voxvulgi_engine::phase2_transfer_live::snapshot(&paths,&job_id,job.attempt_no,step));
        Ok(serde_json::json!({"canonical_install":receipt,"owner":owner,"transfer":transfer}))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn tools_phase2_transfer_status(state: State<'_, AppState>, job_id: String) -> Result<serde_json::Value, String> {
    let paths=state.paths.clone();
    let authentic=tauri::async_runtime::spawn_blocking(move || phase2_transfer_status_readback(&paths,&job_id)).await.map_err(|e|e.to_string())??;
    phase2_transfer_delay::delay(&state,&authentic).await;
    Ok(authentic)
}
#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn tools_phase2_packs_install_latest_state(
    state: State<'_, AppState>,
    job_id: Option<String>,
) -> Result<Phase2InstallLatestState, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        phase2_install_latest_state_with(&paths, job_id.as_deref(), |id| {
            jobs::get_job(&paths, id).map_err(|e| e.to_string())
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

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

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn tools_tts_neural_local_v1_status(
    state: State<'_, AppState>,
) -> Result<tools::TtsNeuralLocalV1PackStatus, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || Ok(tools::tts_neural_local_v1_pack_status(&paths)))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn tools_tts_neural_local_v1_install(
    state: State<'_, AppState>,
) -> Result<tools::TtsNeuralLocalV1PackStatus, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "tools_tts_neural_local_v1_install");
    let paths = state.paths.clone();
    let owner = if agent_bridge_state().lock().unwrap().agent_headless {
        if state.safe_mode_enabled.load(Ordering::SeqCst) { return Err("Safe Mode blocks private installer actions".into()); }
        Some(state.install_proof.as_ref().ok_or("Explicit private installer owner required")?.clone())
    } else { None };
    let private_safe_mode=state.safe_mode_enabled.clone();
    // Acquire and retain the original physical-root lease inside the actual worker.
    tauri::async_runtime::spawn_blocking(move || {
        let _install_permit = if let Some(owner)=owner {
            if private_safe_mode.load(Ordering::SeqCst) { return Err("Safe Mode blocks private installer actions".into()); }
            let _submission=owner.acquire_phase2_submission(&paths,None)?;
            let permit=owner.acquire(&paths, &owner.nonce_for_internal_admission())?;
            if private_safe_mode.load(Ordering::SeqCst) { return Err("Safe Mode blocks private installer actions".into()); }
            Some(permit)
        } else { None };
        tools::install_tts_neural_local_v1_pack(&paths).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn tools_tts_voice_preserving_local_v1_status(
    state: State<'_, AppState>,
) -> Result<tools::TtsVoicePreservingLocalV1PackStatus, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        Ok(tools::tts_voice_preserving_local_v1_pack_status(&paths))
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

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
async fn voice_benchmark_generate(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
    track_id: Option<String>,
    trackId: Option<String>,
    goal: Option<String>,
) -> Result<voice_benchmarks::VoiceBenchmarkReport, String> {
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
        voice_benchmarks::generate_voice_benchmark_report(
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

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
async fn voice_reference_curation_generate(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
    speaker_key: Option<String>,
    speakerKey: Option<String>,
) -> Result<voice_reference_curation::VoiceReferenceCurationReport, String> {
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
        voice_reference_curation::generate_reference_curation_report(&paths, &item_id, &speaker_key)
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

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
async fn voice_reference_curation_apply(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
    speaker_key: Option<String>,
    speakerKey: Option<String>,
    mode: Option<String>,
) -> Result<speakers::ItemSpeakerSetting, String> {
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
    let mode = mode.unwrap_or_else(|| "ranked".to_string());
    tauri::async_runtime::spawn_blocking(move || {
        voice_reference_curation::apply_reference_curation(&paths, &item_id, &speaker_key, &mode)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
async fn voice_reference_candidates_generate(
    state: State<'_, AppState>,
    request: voice_reference_candidates::VoiceReferenceCandidateGenerationRequest,
) -> Result<voice_reference_candidates::VoiceReferenceCandidateReport, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_reference_candidates::generate_reference_candidates(&paths, request)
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

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
async fn voice_reference_candidates_apply(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
    speaker_key: Option<String>,
    speakerKey: Option<String>,
    mode: Option<String>,
) -> Result<speakers::ItemSpeakerSetting, String> {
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
    let mode = mode.unwrap_or_else(|| "append".to_string());
    tauri::async_runtime::spawn_blocking(move || {
        voice_reference_candidates::apply_reference_candidate(&paths, &item_id, &speaker_key, &mode)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
async fn item_voice_plan_get(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
) -> Result<Option<voice_plans::ItemVoicePlan>, String> {
    let paths = state.paths.clone();
    let item_id = item_id
        .or(itemId)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "missing required key itemId".to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        voice_plans::get_item_voice_plan(&paths, &item_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
async fn item_voice_plan_upsert(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
    plan: voice_plans::ItemVoicePlanUpsert,
) -> Result<voice_plans::ItemVoicePlan, String> {
    let paths = state.paths.clone();
    let item_id = item_id
        .or(itemId)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "missing required key itemId".to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        voice_plans::upsert_item_voice_plan(&paths, &item_id, plan).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
async fn item_voice_plan_delete(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
) -> Result<(), String> {
    let paths = state.paths.clone();
    let item_id = item_id
        .or(itemId)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "missing required key itemId".to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        voice_plans::delete_item_voice_plan(&paths, &item_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
async fn item_voice_plan_promote_recommendation(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
    recommendation: voice_backends::VoiceBackendRecommendation,
) -> Result<voice_plans::ItemVoicePlan, String> {
    let paths = state.paths.clone();
    let item_id = item_id
        .or(itemId)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "missing required key itemId".to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        voice_plans::promote_recommendation_to_item_voice_plan(&paths, &item_id, recommendation)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
async fn item_voice_plan_promote_benchmark_candidate(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
    track_id: Option<String>,
    trackId: Option<String>,
    goal: Option<String>,
    candidate_id: Option<String>,
    candidateId: Option<String>,
) -> Result<voice_plans::ItemVoicePlan, String> {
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
    let candidate_id = candidate_id
        .or(candidateId)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "missing required key candidateId".to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        voice_plans::promote_benchmark_candidate_to_item_voice_plan(
            &paths,
            &item_id,
            &track_id,
            goal.as_deref(),
            &candidate_id,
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

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn speakers_list(
    state: State<'_, AppState>,
    item_id: String,
) -> Result<Vec<speakers::ItemSpeakerSetting>, String> {
    speakers::list_item_speaker_settings(&state.paths, &item_id).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn speakers_upsert(
    state: State<'_, AppState>,
    item_id: String,
    speaker_key: String,
    display_name: Option<String>,
    voice_profile_id: Option<String>,
    tts_voice_id: Option<String>,
    tts_voice_profile_path: Option<String>,
    tts_voice_profile_paths: Option<Vec<String>>,
    style_preset: Option<String>,
    prosody_preset: Option<String>,
    pronunciation_overrides: Option<String>,
    render_mode: Option<String>,
    subtitle_prosody_mode: Option<String>,
) -> Result<speakers::ItemSpeakerSetting, String> {
    speakers::upsert_item_speaker_setting(
        &state.paths,
        &item_id,
        &speaker_key,
        display_name,
        voice_profile_id,
        tts_voice_id,
        tts_voice_profile_path,
        tts_voice_profile_paths,
        style_preset,
        prosody_preset,
        pronunciation_overrides,
        render_mode,
        subtitle_prosody_mode,
    )
    .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_templates_list(
    state: State<'_, AppState>,
) -> Result<Vec<voice_templates::VoiceTemplate>, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_templates::list_voice_templates(&paths).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_templates_get(
    state: State<'_, AppState>,
    template_id: String,
) -> Result<voice_templates::VoiceTemplateDetail, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_templates::get_voice_template(&paths, &template_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_templates_create_from_item(
    state: State<'_, AppState>,
    item_id: String,
    name: String,
) -> Result<voice_templates::VoiceTemplateDetail, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_templates::create_voice_template_from_item(&paths, &item_id, &name)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_templates_delete(
    state: State<'_, AppState>,
    template_id: String,
) -> Result<(), String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_templates::delete_voice_template(&paths, &template_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_templates_update_speaker(
    state: State<'_, AppState>,
    template_id: String,
    speaker_key: String,
    update: voice_templates::VoiceTemplateSpeakerUpdate,
) -> Result<voice_templates::VoiceTemplateDetail, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_templates::update_voice_template_speaker(&paths, &template_id, &speaker_key, update)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_templates_add_reference(
    state: State<'_, AppState>,
    template_id: String,
    speaker_key: String,
    source_path: String,
    label: Option<String>,
) -> Result<voice_templates::VoiceTemplateDetail, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_templates::add_voice_template_reference(
            &paths,
            &template_id,
            &speaker_key,
            &source_path,
            label,
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_templates_remove_reference(
    state: State<'_, AppState>,
    template_id: String,
    speaker_key: String,
    reference_id: String,
) -> Result<voice_templates::VoiceTemplateDetail, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_templates::remove_voice_template_reference(
            &paths,
            &template_id,
            &speaker_key,
            &reference_id,
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_templates_apply_to_item(
    state: State<'_, AppState>,
    item_id: String,
    template_id: String,
    mappings: Vec<voice_templates::VoiceTemplateApplyMapping>,
    seed_voice_plan: bool,
) -> Result<Vec<speakers::ItemSpeakerSetting>, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_templates::apply_voice_template_to_item(
            &paths,
            &item_id,
            &template_id,
            &mappings,
            seed_voice_plan,
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_templates_clear_voice_plan_default(
    state: State<'_, AppState>,
    template_id: String,
) -> Result<voice_templates::VoiceTemplateDetail, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_templates::clear_voice_template_voice_plan_default(&paths, &template_id)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_templates_promote_benchmark_candidate_default(
    state: State<'_, AppState>,
    template_id: String,
    item_id: String,
    track_id: String,
    goal: Option<String>,
    candidate_id: String,
) -> Result<voice_templates::VoiceTemplateDetail, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_templates::promote_benchmark_candidate_to_voice_template_voice_plan_default(
            &paths,
            &template_id,
            &item_id,
            &track_id,
            goal.as_deref(),
            &candidate_id,
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_cast_packs_list(
    state: State<'_, AppState>,
) -> Result<Vec<voice_cast_packs::VoiceCastPack>, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_cast_packs::list_voice_cast_packs(&paths).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_cast_packs_get(
    state: State<'_, AppState>,
    pack_id: String,
) -> Result<voice_cast_packs::VoiceCastPackDetail, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_cast_packs::get_voice_cast_pack(&paths, &pack_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_cast_packs_create_from_template(
    state: State<'_, AppState>,
    template_id: String,
    name: String,
) -> Result<voice_cast_packs::VoiceCastPackDetail, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_cast_packs::create_voice_cast_pack_from_template(&paths, &template_id, &name)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_cast_packs_update(
    state: State<'_, AppState>,
    pack_id: String,
    name: String,
) -> Result<voice_cast_packs::VoiceCastPackDetail, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_cast_packs::update_voice_cast_pack(&paths, &pack_id, &name).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_cast_packs_delete(
    state: State<'_, AppState>,
    pack_id: String,
) -> Result<(), String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_cast_packs::delete_voice_cast_pack(&paths, &pack_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_cast_packs_apply_to_item(
    state: State<'_, AppState>,
    item_id: String,
    pack_id: String,
    mappings: Vec<voice_cast_packs::VoiceCastPackApplyMapping>,
    seed_voice_plan: bool,
) -> Result<Vec<speakers::ItemSpeakerSetting>, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_cast_packs::apply_voice_cast_pack_to_item(
            &paths,
            &item_id,
            &pack_id,
            &mappings,
            seed_voice_plan,
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_cast_packs_clear_voice_plan_default(
    state: State<'_, AppState>,
    pack_id: String,
) -> Result<voice_cast_packs::VoiceCastPackDetail, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_cast_packs::clear_voice_cast_pack_voice_plan_default(&paths, &pack_id)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_cast_packs_promote_benchmark_candidate_default(
    state: State<'_, AppState>,
    pack_id: String,
    item_id: String,
    track_id: String,
    goal: Option<String>,
    candidate_id: String,
) -> Result<voice_cast_packs::VoiceCastPackDetail, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_cast_packs::promote_benchmark_candidate_to_voice_cast_pack_voice_plan_default(
            &paths,
            &pack_id,
            &item_id,
            &track_id,
            goal.as_deref(),
            &candidate_id,
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_library_list(
    state: State<'_, AppState>,
    kind: Option<String>,
) -> Result<Vec<voice_library::VoiceLibraryProfile>, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_library::list_voice_library_profiles(&paths, kind.as_deref())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_library_get(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<voice_library::VoiceLibraryProfileDetail, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_library::get_voice_library_profile(&paths, &profile_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_library_create(
    state: State<'_, AppState>,
    kind: String,
    name: String,
    description: Option<String>,
) -> Result<voice_library::VoiceLibraryProfileDetail, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_library::create_voice_library_profile(&paths, &kind, &name, description)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_library_create_from_item_speaker(
    state: State<'_, AppState>,
    item_id: String,
    speaker_key: String,
    kind: String,
    name: String,
    description: Option<String>,
) -> Result<voice_library::VoiceLibraryProfileDetail, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_library::create_voice_library_profile_from_item_speaker(
            &paths,
            &item_id,
            &speaker_key,
            &kind,
            &name,
            description,
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_library_update(
    state: State<'_, AppState>,
    profile_id: String,
    update: voice_library::VoiceLibraryProfileUpdate,
) -> Result<voice_library::VoiceLibraryProfileDetail, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_library::update_voice_library_profile(&paths, &profile_id, update)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_library_add_reference(
    state: State<'_, AppState>,
    profile_id: String,
    source_path: String,
    label: Option<String>,
) -> Result<voice_library::VoiceLibraryProfileDetail, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_library::add_voice_library_reference(&paths, &profile_id, &source_path, label)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_library_remove_reference(
    state: State<'_, AppState>,
    profile_id: String,
    reference_id: String,
) -> Result<voice_library::VoiceLibraryProfileDetail, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_library::remove_voice_library_reference(&paths, &profile_id, &reference_id)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_library_apply_to_item(
    state: State<'_, AppState>,
    item_id: String,
    speaker_key: String,
    profile_id: String,
) -> Result<speakers::ItemSpeakerSetting, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_library::apply_voice_library_profile_to_item(
            &paths,
            &item_id,
            &speaker_key,
            &profile_id,
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_library_fork(
    state: State<'_, AppState>,
    profile_id: String,
    name: String,
) -> Result<voice_library::VoiceLibraryProfileDetail, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_library::fork_voice_library_profile(&paths, &profile_id, &name)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_library_delete(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<(), String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_library::delete_voice_library_profile(&paths, &profile_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn voice_library_suggest_for_item(
    state: State<'_, AppState>,
    item_id: String,
    kind: Option<String>,
) -> Result<Vec<voice_library::VoiceLibrarySuggestion>, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voice_library::suggest_voice_library_profiles_for_item(&paths, &item_id, kind.as_deref())
            .map_err(|e| e.to_string())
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

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn library_list(
    state: State<'_, AppState>,
    limit: usize,
    offset: usize,
    file_status: Option<String>,
) -> Result<Vec<library::LibraryItem>, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "library_list");
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        library::list_items_by_file_status(&paths, limit, offset, file_status.as_deref())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| trace_database_command_error(&trace_paths, "library_list", e))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn library_query(
    state: State<'_, AppState>,
    limit: usize,
    offset: usize,
    file_status: Option<String>,
    query: Option<String>,
    media_type: Option<String>,
    source: Option<String>,
    single_video_only: Option<bool>,
    sort_by: Option<String>,
    direction: Option<String>,
    favorite_item_ids: Option<Vec<String>>,
    source_subscription_id: Option<String>,
    request_id: Option<String>,
    span_id: Option<String>,
) -> Result<library::LibraryPage, String> {
    let timer = InvokeTimer::start_with_context(
        state.paths.clone(),
        "library_query",
        request_id.clone(),
        span_id.clone(),
    );
    let phase_recorder = timer.phase_recorder();
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let queued_at = Instant::now();
    let result = tauri::async_runtime::spawn_blocking(move || {
        phase_recorder.phase("dispatch_queue_wait", queued_at.elapsed());
        let db_started = Instant::now();
        let result = library::query_items_page_with_options(
            &paths,
            limit,
            offset,
            &library::LibraryQueryOptions {
                file_status,
                query,
                media_type,
                source,
                single_video_only: single_video_only.unwrap_or(false),
                sort_by,
                direction,
                favorite_item_ids,
                source_subscription_id,
                ..Default::default()
            },
        )
        .map_err(|e| e.to_string());
        phase_recorder.phase("db_open_prepare_step_map", db_started.elapsed());
        result
    })
    .await
    .map_err(|e| e.to_string())?;
    let serialization_started = Instant::now();
    let _ = serde_json::to_vec(&result);
    timer.phase("serialization", serialization_started.elapsed());
    result.map_err(|e| trace_database_command_error(&trace_paths, "library_query", e))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn library_selection_snapshot(
    state: State<'_, AppState>,
    file_status: Option<String>,
    query: Option<String>,
    media_type: Option<String>,
    source: Option<String>,
    single_video_only: Option<bool>,
    sort_by: Option<String>,
    direction: Option<String>,
    favorite_item_ids: Option<Vec<String>>,
    source_subscription_id: Option<String>,
) -> Result<library::LibrarySelectionSnapshot, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        library::query_item_ids_snapshot(&paths, &library::LibraryQueryOptions {
            file_status, query, media_type, source,
            single_video_only: single_video_only.unwrap_or(false),
            sort_by, direction, favorite_item_ids, source_subscription_id, ..Default::default()
        }).map_err(|error| error.to_string())
    }).await.map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn playlist_exclusion_page(
    state: State<'_, AppState>,
    subscription_id: String,
    query: String,
    excluded: bool,
    offset: u32,
    limit: u32,
) -> Result<voxvulgi_engine::playlist_exclusions::PlaylistExclusionPage, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voxvulgi_engine::playlist_exclusions::page(&paths, &subscription_id, &query, excluded, offset, limit)
            .map_err(|error| error.to_string())
    }).await.map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn playlist_exclusion_matching_ids(
    state: State<'_, AppState>,
    subscription_id: String,
    query: String,
) -> Result<Vec<String>, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voxvulgi_engine::playlist_exclusions::matching_media_ids(&paths, &subscription_id, &query, false)
            .map_err(|error| error.to_string())
    }).await.map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn playlist_exclude_selected(
    state: State<'_, AppState>,
    subscription_id: String,
    media_ids: Vec<String>,
) -> Result<voxvulgi_engine::playlist_exclusions::PlaylistExclusionReceipt, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        voxvulgi_engine::playlist_exclusions::exclude_selected(&paths, &subscription_id, &media_ids)
            .map_err(|error| error.to_string())
    }).await.map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn playlist_restore_selected(
    state: State<'_, AppState>,
    subscription_id: String,
    selections: Vec<jobs::PlaylistRestoreSelection>,
) -> Result<jobs::PlaylistRestoreReceipt, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        jobs::enqueue_playlist_restores(&paths, &subscription_id, selections)
            .map_err(|error| error.to_string())
    }).await.map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn library_subscription_removal_history(
    state: State<'_, AppState>,
    subscription_id: String,
    query: String,
    offset: u32,
    limit: u32,
) -> Result<library::LibraryRemovalPage, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        library::subscription_removal_history(&paths, &subscription_id, &query, offset, limit)
            .map_err(|error| error.to_string())
    }).await.map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn library_file_delete(
    state: State<'_, AppState>,
    item_ids: Vec<String>,
    mode: String,
) -> Result<library::LibraryFileDeleteReceipt, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "library_file_delete");
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        library::delete_library_item_files(&paths, &item_ids, &mode, "operator")
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn image_subscriptions_list(state: State<'_, AppState>) -> Result<Vec<voxvulgi_engine::image_subscriptions::ImageSubscriptionRow>, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || voxvulgi_engine::image_subscriptions::list_image_subscriptions(&paths).map_err(|error| error.to_string()))
        .await.map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn image_subscriptions_upsert(
    state: State<'_, AppState>,
    subscription: voxvulgi_engine::image_subscriptions::ImageSubscriptionUpsert,
) -> Result<voxvulgi_engine::image_subscriptions::ImageSubscriptionRow, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || voxvulgi_engine::image_subscriptions::upsert_image_subscription(&paths, subscription).map_err(|error| error.to_string()))
        .await.map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn image_subscriptions_queue_one(state: State<'_, AppState>, id: String) -> Result<Vec<jobs::JobRow>, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || voxvulgi_engine::image_subscriptions::queue_image_subscription(&paths, &id).map_err(|error| error.to_string()))
        .await.map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn image_subscriptions_queue_due(state: State<'_, AppState>) -> Result<Vec<jobs::JobRow>, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || voxvulgi_engine::image_subscriptions::queue_due_image_subscriptions(&paths).map_err(|error| error.to_string()))
        .await.map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn image_subscriptions_archive(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || voxvulgi_engine::image_subscriptions::archive_image_subscription(&paths, &id).map_err(|error| error.to_string()))
        .await.map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn library_operator_deleted_redownload(
    state: State<'_, AppState>,
    item_ids: Vec<String>,
    subscription_id: Option<String>,
) -> Result<jobs::ManualDeletedRedownloadReceipt, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "library_operator_deleted_redownload");
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        jobs::enqueue_manual_deleted_redownload(&paths, item_ids, subscription_id)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn library_list_youtube_video_candidates(
    state: State<'_, AppState>,
    limit: usize,
    offset: usize,
) -> Result<Vec<library::LibraryItem>, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "library_list_youtube_video_candidates");
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        library::list_youtube_video_candidates(&paths, limit, offset).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| {
        trace_database_command_error(&trace_paths, "library_list_youtube_video_candidates", e)
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
/// WP-0268 canonical single-video history. This intentionally has a new command name rather
/// than reusing the legacy broad-candidate command so consumers cannot mistake a heuristic list
/// for durable provenance.
#[tauri::command]
async fn library_youtube_single_history(
    state: State<'_, AppState>,
    limit: usize,
    offset: usize,
    query: Option<String>,
    direction: Option<String>,
) -> Result<library::YoutubeSingleHistoryPage, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "library_youtube_single_history");
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let permit = library_query_rows::LIBRARY_PROJECTION.acquire().await.map_err(|error| error.to_string())?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        library::list_youtube_single_history(
            &paths,
            limit,
            offset,
            query.as_deref(),
            direction.as_deref(),
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| {
        trace_database_command_error(&trace_paths, "library_youtube_single_history", e)
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
/// Secondary diagnostic count for the Single videos workspace. Kept separate from the canonical
/// page so a cold full-library legacy scan cannot delay navigation or history rendering.
#[tauri::command]
async fn library_youtube_single_unclassified_total(
    state: State<'_, AppState>,
) -> Result<usize, String> {
    let _timer = InvokeTimer::start(
        state.paths.clone(),
        "library_youtube_single_unclassified_total",
    );
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        library::count_youtube_single_unclassified(&paths).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?;
    result.map_err(|error| {
        trace_database_command_error(
            &trace_paths,
            "library_youtube_single_unclassified_total",
            error,
        )
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
/// Run one bounded legacy-provenance backfill step. Callers can repeat while `has_more` is true;
/// no schema migration or output-path inference occurs on the UI thread.
#[tauri::command]
async fn library_download_lineage_backfill_step(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> Result<library::DownloadLineageBackfillState, String> {
    let _timer = InvokeTimer::start(
        state.paths.clone(),
        "library_download_lineage_backfill_step",
    );
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        library::backfill_download_lineage_batch(&paths, limit.unwrap_or(200))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| {
        trace_database_command_error(&trace_paths, "library_download_lineage_backfill_step", e)
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn library_resync_local_fallback(
    state: State<'_, AppState>,
) -> Result<library::FallbackResyncReport, String> {
    // WP-0253 Item 2d: move items saved to the local fallback during a NAS outage back
    // onto the configured root (copy -> verify -> relink -> delete-after-verify). No-op
    // when the root is unreachable or nothing fell back.
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        library::resync_local_fallback_downloads(&paths).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn localization_workspace_list(
    state: State<'_, AppState>,
    limit: usize,
    offset: usize,
) -> Result<Vec<library::LibraryItem>, String> {
    library::list_localization_workspace_items(&state.paths, limit, offset)
        .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn library_get(
    state: State<'_, AppState>,
    item_id: String,
) -> Result<library::LibraryItem, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "library_get");
    library::get_item_by_id(&state.paths, &item_id)
        .map_err(|e| trace_database_command_error(&state.paths, "library_get", e.to_string()))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn youtube_subscriptions_list(
    state: State<'_, AppState>,
) -> Result<Vec<subscriptions::YoutubeSubscriptionRow>, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "youtube_subscriptions_list");
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        subscriptions::list_youtube_subscriptions(&paths).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| trace_database_command_error(&trace_paths, "youtube_subscriptions_list", e))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn youtube_subscriptions_output_dir(
    state: State<'_, AppState>,
    id: String,
) -> Result<String, String> {
    shell_paths::subscription_folder(state.paths.clone(), id, shell_paths::SubscriptionKind::Youtube).await
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn youtube_subscriptions_preview_output_dir(
    state: State<'_, AppState>,
    request: subscriptions::YoutubeSubscriptionOutputPreviewRequest,
) -> Result<subscriptions::YoutubeSubscriptionOutputPreview, String> {
    subscriptions::preview_youtube_subscription_output_dir(&state.paths, request)
        .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn youtube_subscriptions_upsert(
    state: State<'_, AppState>,
    subscription: subscriptions::YoutubeSubscriptionUpsert,
) -> Result<subscriptions::YoutubeSubscriptionRow, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || subscriptions::upsert_youtube_subscription(&paths, subscription).map_err(|error| error.to_string()))
        .await.map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn youtube_subscriptions_find_known_source(
    state: State<'_, AppState>,
    source_url: String,
) -> Result<Option<subscriptions::YoutubeSubscriptionRow>, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        subscriptions::find_known_youtube_subscription_source(&paths, &source_url)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn youtube_subscriptions_subscribe(
    state: State<'_, AppState>,
    subscription: subscriptions::YoutubeSubscriptionUpsert,
) -> Result<subscriptions::YoutubeSubscriptionSubscribeResult, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        subscriptions::subscribe_youtube_subscription_with_outcome(&paths, subscription)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn youtube_subscriptions_set_library(
    state: State<'_, AppState>,
    id: String,
    library_id: Option<String>,
) -> Result<subscriptions::YoutubeSubscriptionRow, String> {
    subscriptions::set_youtube_subscription_library(&state.paths, &id, library_id.as_deref())
        .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn youtube_subscriptions_set_manual_status(
    state: State<'_, AppState>,
    id: String,
    status: String,
) -> Result<subscriptions::YoutubeSubscriptionStatusChangeReceipt, String> {
    let receipt = subscriptions::set_youtube_subscription_manual_status(
        &state.paths,
        &id,
        &status,
        subscriptions::YOUTUBE_SUBSCRIPTION_STATUS_ACTOR_OPERATOR,
    )
    .map_err(|error| error.to_string())?;
    append_diagnostics_trace_row_best_effort(
        &state.paths,
        "subscription_manual_status_changed",
        serde_json::json!({
            "actor": subscriptions::YOUTUBE_SUBSCRIPTION_STATUS_ACTOR_OPERATOR,
            "subscription_id": receipt.subscription.id,
            "source_status": receipt.subscription.source_status,
            "canceled_refresh_jobs": receipt.canceled_refresh_jobs,
        }),
        "info",
    );
    Ok(receipt)
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn youtube_subscriptions_delete(state: State<'_, AppState>, id: String) -> Result<(), String> {
    subscriptions::delete_youtube_subscription(&state.paths, &id).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn video_libraries_list(
    state: State<'_, AppState>,
) -> Result<Vec<video_libraries::VideoLibraryRow>, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "video_libraries_list");
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        video_libraries::list_video_libraries(&paths).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| trace_database_command_error(&trace_paths, "video_libraries_list", e))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn video_libraries_upsert(
    state: State<'_, AppState>,
    library: video_libraries::VideoLibraryUpsert,
) -> Result<video_libraries::VideoLibraryRow, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "video_libraries_upsert");
    video_libraries::upsert_video_library(&state.paths, library).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn video_libraries_set_active(
    state: State<'_, AppState>,
    id: String,
) -> Result<video_libraries::VideoLibraryRow, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "video_libraries_set_active");
    video_libraries::set_active_video_library(&state.paths, &id).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn video_libraries_remove(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<video_libraries::VideoLibraryRow>, String> {
    video_libraries::remove_video_library(&state.paths, &id).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn video_library_bundle_export(
    state: State<'_, AppState>,
    out_path: String,
) -> Result<video_libraries::VideoLibraryBundleSummary, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "video_library_bundle_export");
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        video_libraries::export_video_library_bundle(&paths, &std::path::PathBuf::from(out_path))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn video_library_bundle_import(
    state: State<'_, AppState>,
    in_path: String,
) -> Result<video_libraries::VideoLibraryBundleSummary, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "video_library_bundle_import");
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        video_libraries::import_video_library_bundle(&paths, &std::path::PathBuf::from(in_path))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn video_library_metadata_transfer(
    state: State<'_, AppState>,
    request: video_libraries::VideoLibraryMetadataTransferRequest,
) -> Result<video_libraries::VideoLibraryMetadataTransferSummary, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "video_library_metadata_transfer");
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        video_libraries::transfer_video_library_metadata(&paths, request).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn youtube_subscriptions_queue_one(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<jobs::JobRow>, String> {
    subscriptions::queue_youtube_subscription(&state.paths, &id).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
// FREEZE FIX (2026-06-16): same as update_all — enqueuing the due subscriptions resolves
// each one's output dir (can stat a NAS path), so do it on a background thread instead of
// the UI thread. Returns immediately; jobs appear in the recurring lane as they are created.
#[tauri::command]
fn youtube_subscriptions_queue_all_active(state: State<'_, AppState>) -> Result<(), String> {
    let paths = state.paths.clone();
    std::thread::spawn(move || {
        if let Err(e) = subscriptions::queue_all_active_youtube_subscriptions(&paths) {
            append_diagnostics_trace_row_best_effort(
                &paths,
                "subscription_queue_due_error",
                serde_json::json!({ "error": e.to_string() }),
                "warn",
            );
        }
    });
    Ok(())
}

#[cfg(not(feature = "surreal_desktop_build"))]
// WP-0254/WP-0255: "Update all subscriptions" button — clears any recurring "Stop" and
// refreshes every active subscription now (ignores the due gate). Feeds the conservative
// recurring lane so it cannot starve single one-off downloads.
//
// FREEZE FIX (2026-06-16): enqueuing 255 subscriptions resolves each one's output dir,
// which can stat a NAS path; doing that on the UI thread froze the app (badly during a NAS
// hiccup, where every stat hits the SMB timeout). Return immediately and do the enqueue on
// a background thread — jobs appear in the recurring lane (limit 1) as they are created.
#[tauri::command]
fn youtube_subscriptions_update_all(state: State<'_, AppState>) -> Result<(), String> {
    jobs::set_recurring_paused(&state.paths, false).map_err(|e| e.to_string())?;
    let paths = state.paths.clone();
    std::thread::spawn(move || {
        if let Err(e) = subscriptions::queue_all_active_youtube_subscriptions_now(&paths) {
            append_diagnostics_trace_row_best_effort(
                &paths,
                "subscription_update_all_error",
                serde_json::json!({ "error": e.to_string() }),
                "warn",
            );
        }
    });
    Ok(())
}

#[cfg(not(feature = "surreal_desktop_build"))]
// WP-0254: "Stop" button — pauses only the recurring lane (playlist/channel/subscription
// syncing). Single one-off downloads and localization keep running. Queued recurring work
// is remembered and resumes on next startup or "Update all".
#[tauri::command]
fn youtube_subscriptions_stop_recurring(state: State<'_, AppState>) -> Result<bool, String> {
    jobs::set_recurring_paused(&state.paths, true).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn youtube_subscriptions_recurring_paused(state: State<'_, AppState>) -> Result<bool, String> {
    jobs::is_recurring_paused(&state.paths).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn youtube_subscriptions_export_json(
    state: State<'_, AppState>,
    out_path: String,
) -> Result<subscriptions::YoutubeSubscriptionsExportSummary, String> {
    subscriptions::export_youtube_subscriptions_json(
        &state.paths,
        &std::path::PathBuf::from(out_path),
    )
    .map_err(|e| e.to_string())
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

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn subscriptions_export_now(
    state: State<'_, AppState>,
) -> Result<subscriptions::SubscriptionsExportReceipt, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        subscriptions::export_subscriptions_snapshot(&paths).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn youtube_subscriptions_import_json(
    state: State<'_, AppState>,
    in_path: String,
) -> Result<subscriptions::YoutubeSubscriptionsImportSummary, String> {
    subscriptions::import_youtube_subscriptions_json(
        &state.paths,
        &std::path::PathBuf::from(in_path),
    )
    .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn youtube_subscriptions_import_4kvdp_dir(
    state: State<'_, AppState>,
    dir_path: String,
) -> Result<subscriptions::YoutubeSubscriptionsImport4kvdpSummary, String> {
    subscriptions::import_youtube_subscriptions_4kvdp_dir(
        &state.paths,
        &std::path::PathBuf::from(dir_path),
    )
    .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn youtube_subscriptions_import_4kvdp_state(
    state: State<'_, AppState>,
    root_path: String,
    sqlite_path: Option<String>,
) -> Result<subscriptions::YoutubeSubscriptionsImport4kvdpStateSummary, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let sqlite_path = sqlite_path
            .as_deref()
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        subscriptions::import_youtube_subscriptions_4kvdp_state(
            &paths,
            &std::path::PathBuf::from(root_path),
            if sqlite_path.as_os_str().is_empty() {
                None
            } else {
                Some(sqlite_path.as_path())
            },
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn youtube_imported_identity_enrich_4kvdp(
    state: State<'_, AppState>,
    sqlite_path: Option<String>,
    dry_run: Option<bool>,
    max_items: Option<usize>,
) -> Result<subscriptions::YoutubeImportedIdentityEnrichmentSummary, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let sqlite_path = sqlite_path
            .as_deref()
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        subscriptions::enrich_imported_youtube_identity_4kvdp(
            &paths,
            if sqlite_path.as_os_str().is_empty() {
                None
            } else {
                Some(sqlite_path.as_path())
            },
            dry_run.unwrap_or(true),
            max_items,
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn youtube_subscription_groups_list(
    state: State<'_, AppState>,
) -> Result<Vec<subscriptions::YoutubeSubscriptionGroupRow>, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "youtube_subscription_groups_list");
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        subscriptions::list_youtube_subscription_groups(&paths).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| {
        trace_database_command_error(&trace_paths, "youtube_subscription_groups_list", e)
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn youtube_subscription_groups_upsert(
    state: State<'_, AppState>,
    group: subscriptions::YoutubeSubscriptionGroupUpsert,
) -> Result<subscriptions::YoutubeSubscriptionGroupRow, String> {
    subscriptions::upsert_youtube_subscription_group(&state.paths, group).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn youtube_subscription_groups_delete(
    state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    subscriptions::delete_youtube_subscription_group(&state.paths, &id).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn youtube_subscription_groups_set_for_subscription(
    state: State<'_, AppState>,
    subscription_id: String,
    group_ids: Vec<String>,
) -> Result<Vec<String>, String> {
    subscriptions::set_youtube_subscription_groups(&state.paths, &subscription_id, group_ids)
        .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn youtube_subscription_groups_clear_memberships(
    state: State<'_, AppState>,
) -> Result<usize, String> {
    subscriptions::clear_youtube_subscription_group_memberships(&state.paths)
        .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn youtube_subscriptions_queue_group(
    state: State<'_, AppState>,
    group_id: String,
) -> Result<Vec<jobs::JobRow>, String> {
    subscriptions::queue_youtube_subscription_group(&state.paths, &group_id)
        .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn youtube_subscriptions_seed_archive_scan(
    state: State<'_, AppState>,
    scan_dir: String,
    subscription_id: Option<String>,
) -> Result<subscriptions::YoutubeSubscriptionArchiveSeedSummary, String> {
    subscriptions::seed_archive_from_scan(
        &state.paths,
        &std::path::PathBuf::from(scan_dir),
        subscription_id,
    )
    .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn youtube_subscriptions_archive_stats(
    state: State<'_, AppState>,
    request_id: Option<String>,
    span_id: Option<String>,
) -> Result<std::collections::HashMap<String, usize>, String> {
    let timer = InvokeTimer::start_with_context(
        state.paths.clone(),
        "youtube_subscriptions_archive_stats",
        request_id,
        span_id,
    );
    let phase_recorder = timer.phase_recorder();
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let queued_at = Instant::now();
    let result = tauri::async_runtime::spawn_blocking(move || {
        phase_recorder.phase("dispatch_queue_wait", queued_at.elapsed());
        let storage_started = Instant::now();
        let result =
            subscriptions::youtube_subscriptions_archive_stats(&paths).map_err(|e| e.to_string());
        phase_recorder.phase("db_storage", storage_started.elapsed());
        result
    })
    .await
    .map_err(|e| e.to_string())?;
    let serialization_started = Instant::now();
    let _ = serde_json::to_vec(&result);
    timer.phase("serialization", serialization_started.elapsed());
    result.map_err(|e| {
        trace_database_command_error(&trace_paths, "youtube_subscriptions_archive_stats", e)
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn youtube_subscriptions_active_refresh_ids(
    state: State<'_, AppState>,
) -> Result<Vec<String>, String> {
    let _timer = InvokeTimer::start(
        state.paths.clone(),
        "youtube_subscriptions_active_refresh_ids",
    );
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        jobs::active_youtube_subscription_refresh_ids(&paths).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map(|s| s.into_iter().collect()).map_err(|e| {
        trace_database_command_error(&trace_paths, "youtube_subscriptions_active_refresh_ids", e)
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
// WP-0261: live per-subscription activity for the consumer "Processing now" signal.
#[tauri::command]
async fn youtube_subscriptions_activity(
    state: State<'_, AppState>,
) -> Result<Vec<subscriptions::SubscriptionActivityRow>, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "youtube_subscriptions_activity");
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        subscriptions::youtube_subscriptions_activity(&paths).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| {
        trace_database_command_error(&trace_paths, "youtube_subscriptions_activity", e)
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
// WP-0257 pacing follow-up: live per-subscription DOWNLOAD activity (queued + running child
// downloads and the current running title). Unlike youtube_subscriptions_activity, this keeps
// reporting a subscription's downloads after its refresh finished enumerating, so the UI can show
// downloads still draining. Read-only + bounded (aggregated in SQL, title query LIMIT-capped), so
// it never contends with the runner's writer path and cannot lock the DB.
#[tauri::command]
async fn subscription_download_activity(
    state: State<'_, AppState>,
    request_id: Option<String>,
    span_id: Option<String>,
) -> Result<Vec<subscriptions::SubscriptionDownloadActivityRow>, String> {
    let timer = InvokeTimer::start_with_context(
        state.paths.clone(),
        "subscription_download_activity",
        request_id,
        span_id,
    );
    let phase_recorder = timer.phase_recorder();
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let queued_at = Instant::now();
    let result = tauri::async_runtime::spawn_blocking(move || {
        phase_recorder.phase("dispatch_queue_wait", queued_at.elapsed());
        let db_started = Instant::now();
        let result =
            subscriptions::subscription_download_activity(&paths).map_err(|e| e.to_string());
        phase_recorder.phase("db_open_prepare_step_map", db_started.elapsed());
        result
    })
    .await
    .map_err(|e| e.to_string())?;
    let serialization_started = Instant::now();
    let _ = serde_json::to_vec(&result);
    timer.phase("serialization", serialization_started.elapsed());
    result.map_err(|e| {
        trace_database_command_error(&trace_paths, "subscription_download_activity", e)
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn subscription_projections_rebuild(
    state: State<'_, AppState>,
) -> Result<serde_json::Value, String> {
    let timer = InvokeTimer::start(state.paths.clone(), "subscription_projections_rebuild");
    let phase_recorder = timer.phase_recorder();
    let paths = state.paths.clone();
    let queued_at = Instant::now();
    let result = tauri::async_runtime::spawn_blocking(move || {
        phase_recorder.phase("dispatch_queue_wait", queued_at.elapsed());
        let archive = subscriptions::rebuild_youtube_subscription_archive_rollups(&paths)
            .map_err(|error| error.to_string())?;
        let activity = subscriptions::rebuild_subscription_activity_rollup(&paths)
            .map_err(|error| error.to_string())?;
        Ok::<_, String>(serde_json::json!({
            "archive_subscription_count": archive.len(),
            "activity_subscription_count": activity.len(),
            "reconciled_at_ms": now_epoch_ms_i64(),
        }))
    })
    .await
    .map_err(|error| error.to_string())?;
    timer.phase("rebuild_reconciliation", timer.started.elapsed());
    result
}

#[cfg(not(feature = "surreal_desktop_build"))]
// WP-0257/WP-0284: READ-ONLY per-subscription detail projections. Available and
// operator-deleted items come from canonical source membership; pending items come from queued
// download jobs. Runs on the blocking pool over bounded read-only queries, so it never locks the
// DB.
#[tauri::command]
async fn youtube_subscription_videos(
    state: State<'_, AppState>,
    subscription_id: String,
    limit: usize,
) -> Result<subscriptions::YoutubeSubscriptionVideos, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "youtube_subscription_videos");
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        subscriptions::youtube_subscription_videos(&paths, &subscription_id, limit)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| trace_database_command_error(&trace_paths, "youtube_subscription_videos", e))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn youtube_subscriptions_import_existing_downloads(
    state: State<'_, AppState>,
    scan_dir: String,
    max_depth: Option<usize>,
    max_files: Option<usize>,
) -> Result<subscriptions::ExistingDownloadsImportSummary, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        subscriptions::import_existing_downloads_index_only_with_limits(
            &paths,
            &std::path::PathBuf::from(scan_dir),
            max_depth,
            max_files,
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn legacy_archive_analyze(
    state: State<'_, AppState>,
    root_path: String,
    install_path: Option<String>,
    max_depth: Option<usize>,
    max_files: Option<usize>,
) -> Result<subscriptions::LegacyArchiveAnalysisSummary, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let install_path = install_path
            .as_deref()
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        subscriptions::analyze_legacy_archive_root(
            &paths,
            &std::path::PathBuf::from(root_path),
            if install_path.as_os_str().is_empty() {
                None
            } else {
                Some(install_path.as_path())
            },
            max_depth,
            max_files,
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn instagram_subscriptions_list(
    state: State<'_, AppState>,
) -> Result<Vec<instagram_subscriptions::InstagramSubscriptionRow>, String> {
    instagram_subscriptions::list_instagram_subscriptions(&state.paths).map_err(|e| {
        trace_database_command_error(&state.paths, "instagram_subscriptions_list", e.to_string())
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn instagram_subscriptions_upsert(
    state: State<'_, AppState>,
    subscription: instagram_subscriptions::InstagramSubscriptionUpsert,
) -> Result<instagram_subscriptions::InstagramSubscriptionRow, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || instagram_subscriptions::upsert_instagram_subscription(&paths, subscription).map_err(|error| error.to_string()))
        .await.map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn instagram_subscriptions_subscribe(
    state: State<'_, AppState>,
    subscription: instagram_subscriptions::InstagramSubscriptionUpsert,
) -> Result<instagram_subscriptions::InstagramSubscriptionRow, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || instagram_subscriptions::subscribe_instagram_subscription(&paths, subscription).map_err(|error| error.to_string()))
        .await.map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn instagram_subscriptions_delete(state: State<'_, AppState>, id: String) -> Result<(), String> {
    instagram_subscriptions::delete_instagram_subscription(&state.paths, &id)
        .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn instagram_subscriptions_queue_one(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<jobs::JobRow>, String> {
    instagram_subscriptions::queue_instagram_subscription(&state.paths, &id)
        .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn instagram_subscriptions_queue_all_active(
    state: State<'_, AppState>,
) -> Result<Vec<jobs::JobRow>, String> {
    let _timer = InvokeTimer::start(
        state.paths.clone(),
        "instagram_subscriptions_queue_all_active",
    );
    instagram_subscriptions::queue_all_active_instagram_subscriptions(&state.paths).map_err(|e| {
        trace_database_command_error(
            &state.paths,
            "instagram_subscriptions_queue_all_active",
            e.to_string(),
        )
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn instagram_subscriptions_output_dir(
    state: State<'_, AppState>,
    id: String,
) -> Result<String, String> {
    shell_paths::subscription_folder(state.paths.clone(), id, shell_paths::SubscriptionKind::Instagram).await
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn tools_instagram_profile_provider_status(
    state: State<'_, AppState>,
) -> Result<tools::InstagramProfileProviderStatus, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        Ok(tools::instagram_profile_provider_status(&paths))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn tiktok_subscriptions_list(
    state: State<'_, AppState>,
) -> Result<Vec<tiktok_subscriptions::TiktokSubscriptionRow>, String> {
    tiktok_subscriptions::list_tiktok_subscriptions(&state.paths).map_err(|e| {
        trace_database_command_error(&state.paths, "tiktok_subscriptions_list", e.to_string())
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn tiktok_subscriptions_upsert(
    state: State<'_, AppState>,
    subscription: tiktok_subscriptions::TiktokSubscriptionUpsert,
) -> Result<tiktok_subscriptions::TiktokSubscriptionRow, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || tiktok_subscriptions::upsert_tiktok_subscription(&paths, subscription).map_err(|error| error.to_string()))
        .await.map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn tiktok_subscriptions_subscribe(
    state: State<'_, AppState>,
    subscription: tiktok_subscriptions::TiktokSubscriptionUpsert,
) -> Result<tiktok_subscriptions::TiktokSubscriptionRow, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || tiktok_subscriptions::subscribe_tiktok_subscription(&paths, subscription).map_err(|error| error.to_string()))
        .await.map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn tiktok_subscriptions_delete(state: State<'_, AppState>, id: String) -> Result<(), String> {
    tiktok_subscriptions::delete_tiktok_subscription(&state.paths, &id).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn tiktok_subscriptions_queue_one(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<jobs::JobRow>, String> {
    tiktok_subscriptions::queue_tiktok_subscription(&state.paths, &id).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn tiktok_subscriptions_queue_all_active(
    state: State<'_, AppState>,
) -> Result<Vec<jobs::JobRow>, String> {
    tiktok_subscriptions::queue_all_active_tiktok_subscriptions(&state.paths)
        .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn download_presets_get(
    state: State<'_, AppState>,
) -> Result<config::DownloadPresetsConfig, String> {
    config::load_download_presets_config(&state.paths).map_err(|e| e.to_string())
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

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn subtitles_list_tracks(
    state: State<'_, AppState>,
    item_id: String,
) -> Result<Vec<subtitle_tracks::SubtitleTrackRow>, String> {
    subtitle_tracks::list_tracks(&state.paths, &item_id).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn subtitles_load_track(
    state: State<'_, AppState>,
    track_id: String,
) -> Result<subtitles::SubtitleDocument, String> {
    subtitle_tracks::load_document(&state.paths, &track_id).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn subtitles_save_new_version(
    state: State<'_, AppState>,
    track_id: String,
    doc: subtitles::SubtitleDocument,
) -> Result<subtitle_tracks::SubtitleTrackRow, String> {
    subtitle_tracks::save_new_version(&state.paths, &track_id, doc).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn subtitles_export_doc_srt(
    doc: subtitles::SubtitleDocument,
    out_path: String,
) -> Result<(), String> {
    let out_path = std::path::PathBuf::from(out_path);
    subtitle_tracks::export_document_srt(&doc, &out_path).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn subtitles_export_doc_vtt(
    doc: subtitles::SubtitleDocument,
    out_path: String,
) -> Result<(), String> {
    let out_path = std::path::PathBuf::from(out_path);
    subtitle_tracks::export_document_vtt(&doc, &out_path).map_err(|e| e.to_string())
}

// Activity views can poll concurrently. Limit their database work before read admission.
static JOB_ACTIVITY_PROJECTION: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn jobs_activity_page(state: State<'_, AppState>, source: String, view: String, offset: usize, limit: usize) -> Result<serde_json::Value, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "jobs_activity_page");
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let permit = JOB_ACTIVITY_PROJECTION.acquire().await.map_err(|error| error.to_string())?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        jobs::operator_activity_page(&paths, &source, &view, offset, limit).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| trace_database_command_error(&trace_paths, "jobs_activity_page", e))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn jobs_list(
    state: State<'_, AppState>,
    limit: usize,
    offset: usize,
) -> Result<Vec<jobs::JobRow>, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "jobs_list");
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        jobs::list_jobs(&paths, limit, offset).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| trace_database_command_error(&trace_paths, "jobs_list", e))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn jobs_list_live(state: State<'_, AppState>) -> Result<Vec<jobs::JobRow>, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "jobs_list_live");
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        jobs::list_jobs_live_snapshot(&paths, 2_000, 2_000, 1_000).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| trace_database_command_error(&trace_paths, "jobs_list_live", e))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn jobs_overview(
    state: State<'_, AppState>,
    view: Option<String>,
    track: Option<String>,
    request_id: Option<String>,
    span_id: Option<String>,
) -> Result<jobs::JobsOverviewSnapshot, String> {
    let timer =
        InvokeTimer::start_with_context(state.paths.clone(), "jobs_overview", request_id, span_id);
    let phase_recorder = timer.phase_recorder();
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let queued_at = Instant::now();
    let result = tauri::async_runtime::spawn_blocking(move || {
        phase_recorder.phase("dispatch_queue_wait", queued_at.elapsed());
        let db_started = Instant::now();
        let result = jobs::jobs_overview_snapshot(&paths, view.as_deref(), track.as_deref())
            .map_err(|e| e.to_string());
        phase_recorder.phase("db_open_prepare_step_map", db_started.elapsed());
        result
    })
    .await
    .map_err(|e| e.to_string())?;
    let serialization_started = Instant::now();
    let _ = serde_json::to_vec(&result);
    timer.phase("serialization", serialization_started.elapsed());
    result.map_err(|e| trace_database_command_error(&trace_paths, "jobs_overview", e))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn jobs_track_activity(
    state: State<'_, AppState>,
    track: String,
    limit: usize,
    offset: usize,
) -> Result<jobs::JobsTrackActivityPage, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "jobs_track_activity");
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let permit = JOB_ACTIVITY_PROJECTION.acquire().await.map_err(|error| error.to_string())?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        jobs::jobs_track_activity_page(&paths, &track, limit, offset).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| trace_database_command_error(&trace_paths, "jobs_track_activity", e))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn jobs_progress_many(
    state: State<'_, AppState>,
    job_ids: Vec<String>,
) -> Result<Vec<jobs::JobRow>, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "jobs_progress_many");
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        jobs::jobs_progress_many(&paths, &job_ids).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| trace_database_command_error(&trace_paths, "jobs_progress_many", e))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn jobs_search(
    state: State<'_, AppState>,
    query: String,
    limit: usize,
    track: Option<String>,
) -> Result<Vec<jobs::JobRow>, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "jobs_search");
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        jobs::search_jobs_for_track(&paths, &query, limit, track.as_deref())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| trace_database_command_error(&trace_paths, "jobs_search", e))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn jobs_search_page(
    state: State<'_, AppState>,
    query: String,
    limit: usize,
    offset: usize,
    track: Option<String>,
    subscription_id: Option<String>,
    status: Option<String>,
    group_key: Option<String>,
    extra_filter: Option<String>,
) -> Result<jobs::JobSearchPage, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        jobs::search_jobs_page_with_filters(&paths, &query, limit, offset, track.as_deref(), subscription_id.as_deref(), status.as_deref(), group_key.as_deref(), extra_filter.as_deref())
            .map_err(|error| error.to_string())
    }).await.map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn jobs_group_members(
    state: State<'_, AppState>, query: String, group_key: String,
    track: Option<String>, subscription_id: Option<String>, status: Option<String>, extra_filter: Option<String>,
) -> Result<Vec<jobs::JobGroupMember>, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || jobs::search_job_group_members(&paths, &query, track.as_deref(), subscription_id.as_deref(), status.as_deref(), extra_filter.as_deref(), &group_key).map_err(|error| error.to_string()))
        .await.map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn jobs_groups_page(
    state: State<'_, AppState>, query: String, limit: usize, offset: usize,
    track: Option<String>, subscription_id: Option<String>, status: Option<String>, extra_filter: Option<String>,
) -> Result<jobs::JobGroupPage, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || jobs::search_job_groups_page(&paths, &query, limit, offset, track.as_deref(), subscription_id.as_deref(), status.as_deref(), extra_filter.as_deref()).map_err(|error| error.to_string()))
        .await.map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn jobs_subscription_index_status(
    state: State<'_, AppState>,
    job_id: Option<String>,
    subscription_id: Option<String>,
) -> Result<Option<jobs::SubscriptionIndexReceipt>, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || match job_id {
        Some(id) => jobs::subscription_index_status(&paths, &id).map_err(|error| error.to_string()),
        None => jobs::latest_subscription_index_status(&paths, subscription_id.as_deref().ok_or("subscription_id is required without job_id")?).map_err(|error| error.to_string()),
    })
        .await.map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn jobs_list_for_item(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
    limit: usize,
    offset: usize,
) -> Result<Vec<jobs::JobRow>, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "jobs_list_for_item");
    let item_id = item_id
        .or(itemId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key itemId".to_string())?;
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        jobs::list_jobs_for_item(&paths, &item_id, limit, offset).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| trace_database_command_error(&trace_paths, "jobs_list_for_item", e))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_enqueue_import_local(
    state: State<'_, AppState>,
    path: String,
    add_to_localization_workspace: Option<bool>,
    apply_batch_on_import: Option<bool>,
) -> Result<jobs::JobRow, String> {
    jobs::enqueue_import_local(
        &state.paths,
        path,
        add_to_localization_workspace.unwrap_or(false),
        apply_batch_on_import.unwrap_or(true),
    )
    .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_enqueue_install_phase2_packs_v1(
    state: State<'_, AppState>,
    force: Option<bool>,
) -> Result<serde_json::Value, String> {
    let (row, dispatch)=agent_control::admit_original_phase2_install(&state,force.unwrap_or(false),None)?;
    let mut value=serde_json::to_value(row).map_err(|e|e.to_string())?;
    if let Some(dispatch)=dispatch { value["install_dispatch"]=dispatch; }
    Ok(value)
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn jobs_enqueue_download_batch(
    state: State<'_, AppState>,
    urls: Vec<String>,
    auth_cookie: Option<String>,
    output_dir: Option<String>,
    use_browser_cookies: Option<bool>,
    browser_cookie_source: Option<String>,
    preset_id: Option<String>,
    approved_missing_item_ids: Option<Vec<String>>,
) -> Result<Vec<jobs::JobRow>, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "jobs_enqueue_download_batch");
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || jobs::enqueue_download_direct_url_batch_with_repairs(
        &paths,
        urls,
        auth_cookie,
        output_dir,
        use_browser_cookies,
        browser_cookie_source,
        preset_id,
        approved_missing_item_ids.unwrap_or_default(),
    )
    .map_err(|e| e.to_string())).await.map_err(|e| e.to_string())?;
    result.map_err(|e| trace_database_command_error(&trace_paths, "jobs_enqueue_download_batch", e))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn jobs_start_selected_downloads(state: State<'_, AppState>, job_ids: Vec<String>, mode: String) -> Result<jobs::SelectedDownloadStartReceipt, String> {
    let paths = state.paths.clone();
    let mut receipt = tauri::async_runtime::spawn_blocking(move || jobs::start_selected_downloads(&paths, &job_ids, &mode).map_err(|e| e.to_string())).await.map_err(|e| e.to_string())??;
    agent_control::reconcile_selected_runner_start(&state.paths, &mut receipt);
    Ok(receipt)
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn jobs_enqueue_selected_download_batch(
    state: State<'_, AppState>, urls: Vec<String>, auth_cookie: Option<String>,
    output_dir: Option<String>, use_browser_cookies: Option<bool>, browser_cookie_source: Option<String>,
    preset_id: Option<String>, approved_missing_item_ids: Option<Vec<String>>, mode: String,
) -> Result<jobs::SelectedDownloadSubmissionReceipt, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "jobs_enqueue_selected_download_batch");
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || jobs::enqueue_selected_download_batch(
        &paths, urls, auth_cookie, output_dir, use_browser_cookies, browser_cookie_source,
        preset_id, approved_missing_item_ids.unwrap_or_default(), &mode,
    ).map_err(|e|e.to_string())).await.map_err(|e|e.to_string())?;
    let mut receipt = result.map_err(|e| trace_database_command_error(&trace_paths, "jobs_enqueue_selected_download_batch", e))?;
    if let Some(start) = receipt.start.as_mut() { agent_control::reconcile_selected_runner_start(&state.paths, start); }
    Ok(receipt)
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn jobs_queued_download_batch_ids(state: State<'_, AppState>, batch_id: String) -> Result<Vec<String>, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || jobs::queued_foreground_download_batch_ids(&paths, &batch_id).map_err(|e| e.to_string())).await.map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn library_download_preflight(
    state: State<'_, AppState>,
    urls: Vec<String>,
    request_id: Option<String>,
    span_id: Option<String>,
) -> Result<Vec<library::DownloadPreflightRow>, String> {
    let causal_request_id = request_id.clone();
    let causal_span_id = span_id.clone();
    let (causal_incident_id, _, _, _) = diagnostics_capture_envelope(
        &state.paths,
        "media_path_probe_context",
        &serde_json::json!({
            "request_id": causal_request_id.clone(),
            "span_id": causal_span_id.clone(),
        }),
    );
    let timer = InvokeTimer::start_with_context(
        state.paths.clone(),
        "library_download_preflight",
        request_id,
        span_id,
    );
    let phase_recorder = timer.phase_recorder();
    let paths = state.paths.clone();
    let queued_at = Instant::now();
    let result = tauri::async_runtime::spawn_blocking(move || {
        phase_recorder.phase("dispatch_queue_wait", queued_at.elapsed());
        let db_storage_started = Instant::now();
        let causal = library::MediaProbeCausalEnvelope {
            request_id: causal_request_id,
            span_id: causal_span_id,
            incident_id: causal_incident_id,
        };
        let result = library::preflight_download_urls_with_causal(&paths, &urls, Some(&causal))
            .map_err(|e| e.to_string());
        phase_recorder.phase("db_storage_observation", db_storage_started.elapsed());
        result
    })
    .await
    .map_err(|e| e.to_string())?;
    let serialization_started = Instant::now();
    let _ = serde_json::to_vec(&result);
    timer.phase("serialization", serialization_started.elapsed());
    result
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn library_canonical_media_relocate(
    state: State<'_, AppState>,
    item_id: String,
    new_path: String,
) -> Result<library::LibraryItem, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        library::relocate_canonical_media(&paths, &item_id, std::path::Path::new(&new_path))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn library_canonical_source_replace(
    state: State<'_, AppState>,
    service: String,
    media_id: String,
    new_url: String,
) -> Result<(), String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        library::replace_canonical_source_url(&paths, &service, &media_id, &new_url)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn library_canonical_record_remove(
    state: State<'_, AppState>,
    item_id: String,
) -> Result<bool, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        library::remove_canonical_library_record(&paths, &item_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_enqueue_instagram_batch(
    state: State<'_, AppState>,
    urls: Vec<String>,
    auth_cookie: Option<String>,
    output_dir: Option<String>,
    use_browser_cookies: Option<bool>,
    browser_cookie_source: Option<String>,
) -> Result<Vec<jobs::JobRow>, String> {
    jobs::enqueue_download_instagram_batch(
        &state.paths,
        urls,
        auth_cookie,
        output_dir,
        use_browser_cookies,
        browser_cookie_source,
    )
    .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn provider_transfer_settings_get(
    state: State<'_, AppState>,
) -> Result<config::ProviderTransferSettings, String> {
    config::load_provider_transfer_settings(&state.paths).map_err(|error| error.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn provider_transfer_settings_set(
    state: State<'_, AppState>,
    settings: config::ProviderTransferSettings,
) -> Result<config::ProviderTransferSettings, String> {
    config::save_provider_transfer_settings(&state.paths, &settings)
        .map_err(|error| error.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_enqueue_tiktok_batch(
    state: State<'_, AppState>,
    urls: Vec<String>,
    auth_cookie: Option<String>,
    output_dir: Option<String>,
    use_browser_cookies: Option<bool>,
    browser_cookie_source: Option<String>,
) -> Result<Vec<jobs::JobRow>, String> {
    jobs::enqueue_download_tiktok_batch(
        &state.paths,
        urls,
        auth_cookie,
        output_dir,
        use_browser_cookies,
        browser_cookie_source,
    )
    .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_enqueue_image_batch(
    state: State<'_, AppState>,
    start_urls: Vec<String>,
    max_pages: Option<usize>,
    delay_ms: Option<u64>,
    allow_cross_domain: Option<bool>,
    follow_content_links: Option<bool>,
    skip_url_keywords: Option<Vec<String>>,
    output_subdir: Option<String>,
    output_dir: Option<String>,
    auth_cookie: Option<String>,
) -> Result<jobs::JobRow, String> {
    jobs::enqueue_download_image_batch(
        &state.paths,
        start_urls,
        max_pages,
        delay_ms,
        allow_cross_domain,
        follow_content_links,
        skip_url_keywords.unwrap_or_default(),
        output_subdir,
        output_dir,
        auth_cookie,
    )
    .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_enqueue_dummy(state: State<'_, AppState>, seconds: u64) -> Result<jobs::JobRow, String> {
    jobs::enqueue_dummy_sleep(&state.paths, seconds).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_enqueue_asr_local(
    state: State<'_, AppState>,
    item_id: String,
    lang: Option<String>,
) -> Result<jobs::JobRow, String> {
    jobs::enqueue_asr_local(&state.paths, item_id, lang).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_enqueue_translate_local(
    state: State<'_, AppState>,
    item_id: String,
    source_track_id: String,
) -> Result<jobs::JobRow, String> {
    jobs::enqueue_translate_local(&state.paths, item_id, source_track_id).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_enqueue_diarize_local_v1(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
    source_track_id: Option<String>,
    sourceTrackId: Option<String>,
    backend: Option<String>,
    speaker_count: Option<jobs::DiarizationSpeakerCountRequest>,
    speakerCount: Option<jobs::DiarizationSpeakerCountRequest>,
) -> Result<jobs::JobRow, String> {
    let item_id = item_id
        .or(itemId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key itemId".to_string())?;
    let source_track_id = source_track_id
        .or(sourceTrackId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key sourceTrackId".to_string())?;

    jobs::enqueue_diarize_local_v1_with_backend_and_speaker_count(
        &state.paths,
        item_id,
        source_track_id,
        backend,
        speaker_count.or(speakerCount).unwrap_or_default(),
    )
    .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_enqueue_tts_preview_pyttsx3_v1(
    state: State<'_, AppState>,
    item_id: String,
    source_track_id: String,
) -> Result<jobs::JobRow, String> {
    jobs::enqueue_tts_preview_pyttsx3_v1(&state.paths, item_id, source_track_id)
        .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_enqueue_tts_neural_local_v1(
    state: State<'_, AppState>,
    item_id: String,
    source_track_id: String,
) -> Result<jobs::JobRow, String> {
    jobs::enqueue_tts_neural_local_v1(&state.paths, item_id, source_track_id)
        .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn quiet_dub_admission<T>(
    quiet_agent: bool,
    safe_mode: &AtomicBool,
    admit: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    // Fresh check at the original IPC admission boundary, after asynchronous UI preflight.
    if quiet_agent && safe_mode.load(Ordering::SeqCst) {
        return Err("Safe Mode blocks quiet voice-preserving dub admission".into());
    }
    admit()
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_enqueue_dub_voice_preserving_v1(
    state: State<'_, AppState>,
    item_id: String,
    source_track_id: String,
    quiet_agent: Option<bool>,
) -> Result<jobs::JobRow, String> {
    quiet_dub_admission(quiet_agent.unwrap_or(false), &state.safe_mode_enabled, || {
        jobs::enqueue_dub_voice_preserving_v1(&state.paths, item_id, source_track_id)
            .map_err(|e| e.to_string())
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_enqueue_experimental_voice_backend_render_v1(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
    source_track_id: Option<String>,
    sourceTrackId: Option<String>,
    backend_id: Option<String>,
    backendId: Option<String>,
    variant_label: Option<String>,
    variantLabel: Option<String>,
    auto_pipeline: Option<bool>,
    autoPipeline: Option<bool>,
    separation_backend: Option<String>,
    separationBackend: Option<String>,
    queue_qc: Option<bool>,
    queueQc: Option<bool>,
    queue_export_pack: Option<bool>,
    queueExportPack: Option<bool>,
) -> Result<jobs::JobRow, String> {
    let item_id = item_id
        .or(itemId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key itemId".to_string())?;
    let source_track_id = source_track_id
        .or(sourceTrackId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key sourceTrackId".to_string())?;
    let backend_id = backend_id
        .or(backendId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key backendId".to_string())?;

    jobs::enqueue_experimental_voice_backend_render_v1(
        &state.paths,
        item_id,
        source_track_id,
        backend_id,
        variant_label.or(variantLabel),
        auto_pipeline.or(autoPipeline).unwrap_or(true),
        separation_backend.or(separationBackend),
        queue_qc.or(queueQc).unwrap_or(true),
        queue_export_pack.or(queueExportPack).unwrap_or(false),
    )
    .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_enqueue_experimental_backend_batch_v1(
    state: State<'_, AppState>,
    request: jobs::ExperimentalBackendBatchRequest,
) -> Result<jobs::ExperimentalBackendBatchQueueSummary, String> {
    jobs::enqueue_experimental_backend_batch_v1(&state.paths, request).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_enqueue_mix_dub_preview_v1(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
    ducking_strength: Option<f32>,
    duckingStrength: Option<f32>,
    loudness_target_lufs: Option<f32>,
    loudnessTargetLufs: Option<f32>,
    timing_fit_enabled: Option<bool>,
    timingFitEnabled: Option<bool>,
    timing_fit_min_factor: Option<f32>,
    timingFitMinFactor: Option<f32>,
    timing_fit_max_factor: Option<f32>,
    timingFitMaxFactor: Option<f32>,
) -> Result<jobs::JobRow, String> {
    let item_id = item_id
        .or(itemId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key itemId".to_string())?;

    jobs::enqueue_mix_dub_preview_v1_with_options(
        &state.paths,
        item_id,
        ducking_strength.or(duckingStrength),
        loudness_target_lufs.or(loudnessTargetLufs),
        timing_fit_enabled.or(timingFitEnabled),
        timing_fit_min_factor.or(timingFitMinFactor),
        timing_fit_max_factor.or(timingFitMaxFactor),
    )
    .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_enqueue_mux_dub_preview_v1(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
    output_container: Option<String>,
    outputContainer: Option<String>,
    keep_original_audio: Option<bool>,
    keepOriginalAudio: Option<bool>,
    dubbed_audio_lang: Option<String>,
    dubbedAudioLang: Option<String>,
    original_audio_lang: Option<String>,
    originalAudioLang: Option<String>,
) -> Result<jobs::JobRow, String> {
    let item_id = item_id
        .or(itemId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key itemId".to_string())?;

    jobs::enqueue_mux_dub_preview_v1_with_options(
        &state.paths,
        item_id,
        output_container.or(outputContainer),
        keep_original_audio.or(keepOriginalAudio),
        dubbed_audio_lang.or(dubbedAudioLang),
        original_audio_lang.or(originalAudioLang),
    )
    .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_enqueue_separate_audio_spleeter(
    state: State<'_, AppState>,
    item_id: String,
) -> Result<jobs::JobRow, String> {
    jobs::enqueue_separate_audio_spleeter(&state.paths, item_id).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_enqueue_separate_audio_demucs_v1(
    state: State<'_, AppState>,
    item_id: String,
) -> Result<jobs::JobRow, String> {
    jobs::enqueue_separate_audio_demucs_v1(&state.paths, item_id).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_enqueue_clean_vocals_v1(
    state: State<'_, AppState>,
    item_id: String,
) -> Result<jobs::JobRow, String> {
    jobs::enqueue_clean_vocals_v1(&state.paths, item_id).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_enqueue_qc_report_v1(
    state: State<'_, AppState>,
    item_id: String,
    track_id: String,
    variant_label: Option<String>,
    variantLabel: Option<String>,
) -> Result<jobs::JobRow, String> {
    let variant_label = variant_label.or(variantLabel);
    if variant_label
        .as_deref()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .is_some()
    {
        jobs::enqueue_qc_report_v1_with_variant(&state.paths, item_id, track_id, variant_label)
            .map_err(|e| e.to_string())
    } else {
        jobs::enqueue_qc_report_v1(&state.paths, item_id, track_id).map_err(|e| e.to_string())
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_enqueue_export_pack_v1(
    state: State<'_, AppState>,
    item_id: String,
) -> Result<jobs::JobRow, String> {
    jobs::enqueue_export_pack_v1(&state.paths, item_id).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_enqueue_localization_batch_v1(
    state: State<'_, AppState>,
    request: jobs::LocalizationBatchRequest,
) -> Result<jobs::LocalizationBatchQueueSummary, String> {
    jobs::enqueue_localization_batch_v1(&state.paths, request).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_enqueue_localization_run_v1(
    state: State<'_, AppState>,
    request: jobs::LocalizationRunRequest,
) -> Result<jobs::LocalizationRunQueueSummary, String> {
    jobs::enqueue_localization_run_v1(&state.paths, request).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_enqueue_voice_ab_preview_v1(
    state: State<'_, AppState>,
    request: jobs::VoiceAbPreviewRequest,
) -> Result<jobs::VoiceAbPreviewQueueSummary, String> {
    jobs::enqueue_voice_ab_preview_v1(&state.paths, request).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
fn jobs_cancel(
    state: State<'_, AppState>,
    job_id: Option<String>,
    jobId: Option<String>,
) -> Result<(), String> {
    let job_id = job_id
        .or(jobId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key jobId".to_string())?;
    jobs::cancel_job(&state.paths, &job_id).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_cancel_all(state: State<'_, AppState>) -> Result<usize, String> {
    jobs::cancel_all_jobs(&state.paths).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
fn jobs_delete_terminal(
    state: State<'_, AppState>,
    job_id: Option<String>,
    jobId: Option<String>,
) -> Result<bool, String> {
    let job_id = job_id
        .or(jobId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key jobId".to_string())?;
    jobs::delete_terminal_job(&state.paths, &job_id).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_delete_terminal_matching_search(
    state: State<'_, AppState>,
    query: String,
    limit: usize,
) -> Result<jobs::ClearTerminalJobsSearchSummary, String> {
    jobs::delete_terminal_jobs_matching_search(&state.paths, &query, limit)
        .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn jobs_queue_control_get(
    state: State<'_, AppState>,
) -> Result<jobs::JobQueueControlState, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "jobs_queue_control_get");
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        jobs::get_queue_control(&paths).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| trace_database_command_error(&trace_paths, "jobs_queue_control_get", e))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn jobs_queue_control_set(
    state: State<'_, AppState>,
    paused: bool,
) -> Result<jobs::JobQueueControlState, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "jobs_queue_control_set");
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        jobs::set_queue_paused(&paths, paused).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn jobs_recover_orphaned_running(
    state: State<'_, AppState>,
    expected_job_ids: Vec<String>,
    confirmation: String,
) -> Result<jobs::OrphanedRunningJobRecoveryReceipt, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "jobs_recover_orphaned_running");
    if !agent_bridge_state().lock().unwrap().agent_headless {
        return Err("orphaned running-job recovery requires --agent-headless".to_string());
    }
    let mut normalized_ids = expected_job_ids
        .iter()
        .map(|value| value.trim().to_string())
        .collect::<Vec<_>>();
    if normalized_ids.is_empty() || normalized_ids.iter().any(|value| value.is_empty()) {
        return Err(
            "orphaned running-job recovery requires a non-empty exact job-id set".to_string(),
        );
    }
    normalized_ids.sort();
    let input_count = normalized_ids.len();
    normalized_ids.dedup();
    if normalized_ids.len() != input_count {
        return Err("orphaned running-job recovery refuses duplicate job IDs".to_string());
    }
    let mut hasher = Sha256::new();
    for id in &normalized_ids {
        hasher.update(id.as_bytes());
        hasher.update([0]);
    }
    let expected_confirmation = format!("RECOVER_ORPHANED_RUNNING:{:x}", hasher.finalize());
    if confirmation.trim() != expected_confirmation {
        return Err(format!(
            "orphaned running-job recovery requires confirmation {expected_confirmation}"
        ));
    }
    let paths = state.paths.clone();
    let receipt = tauri::async_runtime::spawn_blocking(move || {
        jobs::recover_orphaned_running_jobs_exact(&paths, &normalized_ids)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())??;
    append_diagnostics_trace_row_best_effort(
        &state.paths,
        "jobs_orphaned_running_recovered",
        serde_json::json!({
            "recovered_count": receipt.rows.len(),
            "recovered_job_ids": receipt.rows.iter().map(|row| row.id.clone()).collect::<Vec<_>>(),
            "queue_paused": receipt.queue_paused,
        }),
        "warn",
    );
    Ok(receipt)
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn youtube_queue_identity_reconcile(
    state: State<'_, AppState>,
    dry_run: Option<bool>,
    after_job_id: Option<String>,
    limit: Option<usize>,
) -> Result<jobs::YoutubeQueueIdentityReconcileSummary, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        jobs::youtube_queue_identity_reconcile(
            &paths,
            dry_run.unwrap_or(true),
            after_job_id.as_deref(),
            limit,
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn media_cleanup_get(
    state: State<'_, AppState>,
    run_id: String,
) -> Result<Option<media_cleanup::MediaCleanupRun>, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "media_cleanup_get");
    media_cleanup::get_run(&state.paths, &run_id).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn media_cleanup_latest(
    state: State<'_, AppState>,
) -> Result<Option<media_cleanup::MediaCleanupRun>, String> {
    media_cleanup::latest_run(&state.paths).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn media_cleanup_create(
    state: State<'_, AppState>,
    roots: Vec<String>,
    quarantine_root: Option<String>,
) -> Result<media_cleanup::MediaCleanupRun, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "media_cleanup_create");
    media_cleanup::create_inventory_run(&state.paths, roots, quarantine_root)
        .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn media_cleanup_inventory_advance(
    state: State<'_, AppState>,
    run_id: String,
    max_files: Option<usize>,
) -> Result<media_cleanup::MediaCleanupAdvanceSummary, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "media_cleanup_inventory_advance");
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        media_cleanup::advance_inventory(&paths, &run_id, max_files).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn media_cleanup_hash_advance(
    state: State<'_, AppState>,
    run_id: String,
    max_files: Option<usize>,
) -> Result<media_cleanup::MediaCleanupAdvanceSummary, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "media_cleanup_hash_advance");
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        media_cleanup::advance_hashing(&paths, &run_id, max_files).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn media_cleanup_reconciliation_preview(
    state: State<'_, AppState>,
    run_id: String,
) -> Result<media_cleanup::MediaCleanupReconciliationSummary, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "media_cleanup_reconciliation_preview");
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        media_cleanup::reconciliation_preview(&paths, &run_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn media_cleanup_reconciliation_apply(
    state: State<'_, AppState>,
    run_id: String,
) -> Result<media_cleanup::MediaCleanupReconciliationSummary, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "media_cleanup_reconciliation_apply");
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        media_cleanup::apply_reconciliation(&paths, &run_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn media_cleanup_groups(
    state: State<'_, AppState>,
    run_id: String,
) -> Result<Vec<media_cleanup::MediaCleanupGroup>, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "media_cleanup_groups");
    media_cleanup::list_groups(&state.paths, &run_id).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn media_cleanup_variants(
    state: State<'_, AppState>,
    run_id: String,
) -> Result<Vec<media_cleanup::MediaCleanupVariant>, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "media_cleanup_variants");
    media_cleanup::list_variants(&state.paths, &run_id).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn media_cleanup_group_decide(
    state: State<'_, AppState>,
    run_id: String,
    group_id: String,
    decision: String,
    keeper_path: Option<String>,
) -> Result<media_cleanup::MediaCleanupGroup, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "media_cleanup_group_decide");
    media_cleanup::set_group_decision(
        &state.paths,
        &run_id,
        &group_id,
        &decision,
        keeper_path.as_deref(),
    )
    .map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn media_cleanup_apply(
    state: State<'_, AppState>,
    run_id: String,
) -> Result<media_cleanup::MediaCleanupApplySummary, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "media_cleanup_apply");
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        media_cleanup::apply_approved_groups(&paths, &run_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn media_cleanup_rollback(
    state: State<'_, AppState>,
    run_id: String,
) -> Result<media_cleanup::MediaCleanupApplySummary, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "media_cleanup_rollback");
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        media_cleanup::rollback_run(&paths, &run_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_runtime_settings_get(
    state: State<'_, AppState>,
) -> Result<jobs::JobRuntimeSettings, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "jobs_runtime_settings_get");
    jobs::get_runtime_settings(&state.paths).map_err(|e| {
        trace_database_command_error(&state.paths, "jobs_runtime_settings_get", e.to_string())
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_runtime_settings_set(
    state: State<'_, AppState>,
    max_concurrency: usize,
) -> Result<jobs::JobRuntimeSettings, String> {
    // Compatibility-only: WP-0269's scheduler does not read this global setting. New product
    // controls must use `jobs_track_runtime_get/set` below.
    jobs::set_runtime_max_concurrency(&state.paths, max_concurrency).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
/// WP-0270 canonical controls/snapshot getter. The response is intentionally identical to
/// GET /agent/jobs_tracks and the `jobs_tracks` diagnostics-app-state field.
#[tauri::command]
async fn jobs_track_runtime_get(
    state: State<'_, AppState>,
) -> Result<jobs::JobTracksRuntimeSnapshot, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "jobs_track_runtime_get");
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let permit = JOB_ACTIVITY_PROJECTION.acquire().await.map_err(|error| error.to_string())?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        jobs::get_job_tracks_runtime_snapshot(&paths).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| trace_database_command_error(&trace_paths, "jobs_track_runtime_get", e))
}

#[cfg(not(feature = "surreal_desktop_build"))]
/// WP-0270 atomic six-track setting update. Engine validation happens before the transaction;
/// after commit this returns the same canonical snapshot a fresh runner/bridge read observes.
#[tauri::command]
fn jobs_track_runtime_set(
    state: State<'_, AppState>,
    settings: jobs::JobTrackRuntimeSettings,
) -> Result<jobs::JobTracksRuntimeSnapshot, String> {
    jobs::set_job_track_runtime_settings(&state.paths, settings)
        .map_err(|error| error.to_string())?;
    jobs::get_job_tracks_runtime_snapshot(&state.paths).map_err(|error| error.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
// WP-0257 (#3/#4): operator-tunable anti-bot pacing (Options -> Anti-bot pacing).
#[tauri::command]
fn antibot_pacing_get(state: State<'_, AppState>) -> Result<jobs::AntiBotPacingSettings, String> {
    jobs::get_antibot_pacing(&state.paths).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn antibot_pacing_set(
    state: State<'_, AppState>,
    settings: jobs::AntiBotPacingSettings,
    mutation_generation: u64,
) -> Result<jobs::AntiBotPacingSettings, String> {
    run_youtube_protection_mutation("pacing", mutation_generation, || {
        jobs::set_antibot_pacing_with_generation(&state.paths, settings, mutation_generation)
            .map_err(|e| e.to_string())
    })
}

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

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn youtube_protection_status_get(
    state: State<'_, AppState>,
    operation: Option<String>,
    request_id: Option<String>,
    span_id: Option<String>,
) -> Result<jobs::YoutubeProtectionStatus, String> {
    let timer = InvokeTimer::start_with_context(
        state.paths.clone(),
        "youtube_protection_status_get",
        request_id,
        span_id,
    );
    timer.phase("blocking_dispatch", Duration::ZERO);
    let recorder = timer.phase_recorder();
    let paths = state.paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let started = std::time::Instant::now();
        let result = jobs::get_youtube_protection_status(&paths, operation.as_deref())
            .map_err(|error| error.to_string());
        recorder.phase("policy_db_and_provider_health", started.elapsed());
        result
    })
    .await
    .map_err(|error| error.to_string())?;
    result
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn youtube_controlled_probe(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        serde_json::to_value(jobs::request_youtube_controlled_probe(&paths).map_err(|e|e.to_string())?).map_err(|e|e.to_string())
    }).await.map_err(|e|e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn youtube_protection_return_to_baseline(
    state: State<'_, AppState>,
    operation: Option<String>,
    request_id: Option<String>,
    span_id: Option<String>,
) -> Result<jobs::YoutubeProtectionStatus, String> {
    let timer = InvokeTimer::start_with_context(
        state.paths.clone(),
        "youtube_protection_return_to_baseline",
        request_id,
        span_id,
    );
    let recorder = timer.phase_recorder();
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let started = std::time::Instant::now();
        let result = jobs::return_youtube_protection_to_baseline(&paths, operation.as_deref())
            .map_err(|error| error.to_string());
        recorder.phase("policy_mutation", started.elapsed());
        result
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn youtube_protection_history_get(
    state: State<'_, AppState>,
    operation: Option<String>,
    limit: Option<usize>,
    request_id: Option<String>,
    span_id: Option<String>,
) -> Result<voxvulgi_engine::youtube_protection::DownloaderPolicyHistory, String> {
    let timer = InvokeTimer::start_with_context(
        state.paths.clone(),
        "youtube_protection_history_get",
        request_id,
        span_id,
    );
    let recorder = timer.phase_recorder();
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let started = std::time::Instant::now();
        let result = jobs::get_youtube_protection_history(
            &paths,
            operation.as_deref(),
            limit.unwrap_or(100),
        )
        .map_err(|error| error.to_string());
        recorder.phase("policy_history_page", started.elapsed());
        result
    })
    .await
    .map_err(|error| error.to_string())?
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

#[cfg(not(feature = "surreal_desktop_build"))]
/// One bounded ordinary-page projection for both YouTube protection lanes.
///
/// The reads remain sequential, read-only, and operation-attributed. Full history replay is
/// deliberately excluded; replay remains an explicit incident/operator action.
#[tauri::command]
async fn youtube_protection_snapshot_get(
    state: State<'_, AppState>,
    history_limit: Option<usize>,
    download_request_id: String,
    enumeration_request_id: String,
    download_span_id: Option<String>,
    enumeration_span_id: Option<String>,
) -> Result<YoutubeProtectionSnapshot, String> {
    let paths = state.paths.clone();
    let history_limit = history_limit.unwrap_or(100).clamp(1, 500);
    tauri::async_runtime::spawn_blocking(move || {
        let download_timer = InvokeTimer::start_with_context(
            paths.clone(),
            "youtube_protection_snapshot_download",
            Some(download_request_id.clone()),
            download_span_id,
        );
        let enumeration_timer = InvokeTimer::start_with_context(
            paths.clone(),
            "youtube_protection_snapshot_enumeration",
            Some(enumeration_request_id.clone()),
            enumeration_span_id,
        );
        let snapshot_started = std::time::Instant::now();
        let snapshot = jobs::get_youtube_protection_snapshot(&paths, history_limit)
            .map_err(|error| error.to_string())?;
        let elapsed = snapshot_started.elapsed();
        download_timer.phase("shared_read_transaction", elapsed);
        enumeration_timer.phase("shared_read_transaction", elapsed);
        drop(download_timer);
        drop(enumeration_timer);

        Ok(YoutubeProtectionSnapshot {
            download: snapshot.download,
            enumeration: snapshot.enumeration,
            download_history: snapshot.download_history,
            enumeration_history: snapshot.enumeration_history,
            request_ids: std::collections::BTreeMap::from([
                ("download".to_string(), download_request_id),
                ("enumeration".to_string(), enumeration_request_id),
            ]),
            verified_at_ms: snapshot.verified_at_ms,
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn youtube_protection_history_replay(
    state: State<'_, AppState>,
    operation: Option<String>,
    limit: Option<usize>,
    request_id: Option<String>,
    span_id: Option<String>,
) -> Result<voxvulgi_engine::youtube_protection::DownloaderPolicyReplayReceipt, String> {
    let timer = InvokeTimer::start_with_context(
        state.paths.clone(),
        "youtube_protection_history_replay",
        request_id,
        span_id,
    );
    let recorder = timer.phase_recorder();
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let started = std::time::Instant::now();
        let result = jobs::replay_youtube_protection_history(
            &paths,
            operation.as_deref(),
            limit.unwrap_or(500),
        )
        .map_err(|error| error.to_string());
        recorder.phase("policy_replay", started.elapsed());
        result
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn youtube_protection_tuning_get(
    state: State<'_, AppState>,
    request_id: Option<String>,
    span_id: Option<String>,
) -> Result<voxvulgi_engine::youtube_protection::YoutubeCooldownSettings, String> {
    let _timer = InvokeTimer::start_with_context(
        state.paths.clone(),
        "youtube_protection_tuning_get",
        request_id,
        span_id,
    );
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        jobs::get_youtube_protection_tuning(&paths).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn youtube_protection_tuning_set(
    state: State<'_, AppState>,
    settings: voxvulgi_engine::youtube_protection::YoutubeCooldownSettings,
    mutation_generation: u64,
    request_id: Option<String>,
    span_id: Option<String>,
) -> Result<voxvulgi_engine::youtube_protection::YoutubeCooldownSettings, String> {
    let _timer = InvokeTimer::start_with_context(
        state.paths.clone(),
        "youtube_protection_tuning_set",
        request_id,
        span_id,
    );
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        run_youtube_protection_mutation("tuning", mutation_generation, || {
            jobs::set_youtube_protection_tuning_with_generation(&paths, settings, mutation_generation)
                .map_err(|e| e.to_string())
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn youtube_protection_tuning_reset(
    state: State<'_, AppState>,
    mutation_generation: u64,
    request_id: Option<String>,
    span_id: Option<String>,
) -> Result<voxvulgi_engine::youtube_protection::YoutubeCooldownSettings, String> {
    let _timer = InvokeTimer::start_with_context(
        state.paths.clone(),
        "youtube_protection_tuning_reset",
        request_id,
        span_id,
    );
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        run_youtube_protection_mutation("tuning", mutation_generation, || {
            jobs::reset_youtube_protection_tuning_with_generation(&paths, mutation_generation)
                .map_err(|e| e.to_string())
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn youtube_protection_history_export(
    state: State<'_, AppState>,
    operation: Option<String>,
    request_id: Option<String>,
    span_id: Option<String>,
) -> Result<jobs::YoutubeProtectionHistoryExportReceipt, String> {
    let timer = InvokeTimer::start_with_context(
        state.paths.clone(),
        "youtube_protection_history_export",
        request_id,
        span_id,
    );
    let recorder = timer.phase_recorder();
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let started = std::time::Instant::now();
        let result = jobs::export_youtube_protection_history(&paths, operation.as_deref())
            .map_err(|e| e.to_string());
        recorder.phase("policy_export_stream", started.elapsed());
        result
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn youtube_protection_history_reset(
    state: State<'_, AppState>,
    operation: Option<String>,
    mutation_generation: u64,
    request_id: Option<String>,
    span_id: Option<String>,
) -> Result<voxvulgi_engine::youtube_protection::DownloaderHistoryResetReceipt, String> {
    let timer = InvokeTimer::start_with_context(
        state.paths.clone(),
        "youtube_protection_history_reset",
        request_id,
        span_id,
    );
    let recorder = timer.phase_recorder();
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let started = std::time::Instant::now();
        // Download and enumeration batches are one operator reset intent. A newer first batch
        // invalidates every older continuation, including the other policy sub-operation.
        let result = run_youtube_protection_mutation("history_reset", mutation_generation, || {
            jobs::reset_youtube_protection_history_with_generation(
                &paths,
                operation.as_deref(),
                mutation_generation,
            )
            .map_err(|e| e.to_string())
        });
        recorder.phase("policy_reset_batch", started.elapsed());
        result
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_cleanup_preview(state: State<'_, AppState>) -> Result<jobs::JobCleanupPreview, String> {
    jobs::preview_jobs_cleanup(&state.paths).map_err(|e| e.to_string())
}

#[tauri::command]
fn jobs_item_artifact_retention_policy(
    _state: State<'_, AppState>,
) -> Result<jobs::ItemArtifactRetentionPolicy, String> {
    Ok(jobs::item_artifact_retention_policy())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_flush_cache(
    state: State<'_, AppState>,
    options: Option<jobs::JobCleanupOptions>,
) -> Result<jobs::JobCleanupSummary, String> {
    jobs::flush_jobs_cache(&state.paths, options).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
/// WP-0320: backup-first terminal job-history purge. Dry-run reports the exact selection without
/// writing; execute backs up via `VACUUM INTO` before the first delete. Runs on a blocking
/// worker because a real execute run does a full-database `VACUUM INTO` copy.
#[tauri::command]
async fn jobs_purge_terminal_history(
    state: State<'_, AppState>,
    older_than_days: u32,
    include_succeeded: bool,
    dry_run: bool,
) -> Result<jobs::PurgeTerminalHistoryReceipt, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "jobs_purge_terminal_history");
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        jobs::purge_terminal_job_history(&paths, older_than_days, include_succeeded, dry_run)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| trace_database_command_error(&trace_paths, "jobs_purge_terminal_history", e))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_terminal_retention_get(state: State<'_, AppState>) -> Result<u32, String> {
    jobs::get_terminal_job_retention_days(&state.paths).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn jobs_terminal_retention_set(state: State<'_, AppState>, days: u32) -> Result<u32, String> {
    jobs::set_terminal_job_retention_days(&state.paths, days).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
fn jobs_clear_failed_for_item(
    state: State<'_, AppState>,
    item_id: Option<String>,
    itemId: Option<String>,
    options: Option<jobs::ClearFailedJobsForItemOptions>,
) -> Result<jobs::ClearFailedJobsForItemSummary, String> {
    let item_id = item_id
        .or(itemId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key itemId".to_string())?;
    jobs::clear_failed_jobs_for_item(&state.paths, &item_id, options).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
fn jobs_retry(
    state: State<'_, AppState>,
    job_id: Option<String>,
    jobId: Option<String>,
) -> Result<jobs::JobRow, String> {
    let job_id = job_id
        .or(jobId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key jobId".to_string())?;
    jobs::retry_job(&state.paths, &job_id).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
async fn jobs_retry_batch_failed(
    state: State<'_, AppState>,
    batch_id: Option<String>,
    batchId: Option<String>,
) -> Result<jobs::RetryBatchFailedSummary, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "jobs_retry_batch_failed");
    let batch_id = batch_id
        .or(batchId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key batchId".to_string())?;
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        jobs::retry_failed_jobs_for_batch(&paths, &batch_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| trace_database_command_error(&trace_paths, "jobs_retry_batch_failed", e))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
async fn jobs_retry_batch_failed_dry_run(
    state: State<'_, AppState>,
    batch_id: Option<String>,
    batchId: Option<String>,
) -> Result<jobs::RetryBatchFailedSummary, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "jobs_retry_batch_failed_dry_run");
    let batch_id = batch_id
        .or(batchId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key batchId".to_string())?;
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        jobs::retry_failed_jobs_for_batch_dry_run(&paths, &batch_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| {
        trace_database_command_error(&trace_paths, "jobs_retry_batch_failed_dry_run", e)
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
async fn jobs_repair_batch(
    state: State<'_, AppState>,
    batch_id: Option<String>,
    batchId: Option<String>,
) -> Result<jobs::RetryBatchFailedSummary, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "jobs_repair_batch");
    let batch_id = batch_id
        .or(batchId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key batchId".to_string())?;
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        jobs::repair_batch(&paths, &batch_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| trace_database_command_error(&trace_paths, "jobs_repair_batch", e))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
fn jobs_batch_operation_start(
    state: State<'_, AppState>,
    mode: String,
    batch_id: Option<String>,
    batchId: Option<String>,
) -> Result<JobsBatchOperationSnapshot, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "jobs_batch_operation_start");
    let mode = mode.trim().to_ascii_lowercase();
    if !matches!(mode.as_str(), "dry_run" | "retry" | "repair") {
        return Err("mode must be dry_run, retry, or repair".to_string());
    }
    let batch_query = batch_id
        .or(batchId)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "missing required key batchId".to_string())?;
    let started_at_ms = now_epoch_ms_i64();
    let request_id = {
        let mut operations = jobs_batch_operations()
            .lock()
            .map_err(|_| "batch operation registry is unavailable".to_string())?;
        prune_jobs_batch_operations(&mut operations, started_at_ms);
        if let Some(existing) = operations.values().find(|operation| {
            operation.state == "running"
                && operation.mode == mode
                && operation.batch_query == batch_query
        }) {
            return Ok(existing.clone());
        }
        if operations.len() >= 128 {
            return Err(
                "too many batch operations are still running; wait for one to finish".to_string(),
            );
        }
        let sequence = JOBS_BATCH_OPERATION_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let request_id = format!("jobs-batch-{started_at_ms}-{sequence}");
        operations.insert(
            request_id.clone(),
            JobsBatchOperationSnapshot {
                request_id: request_id.clone(),
                mode: mode.clone(),
                batch_query: batch_query.clone(),
                state: "running".to_string(),
                started_at_ms,
                finished_at_ms: None,
                summary: None,
                error: None,
            },
        );
        request_id
    };

    let paths = state.paths.clone();
    let operation_request_id = request_id.clone();
    let operation_mode = mode.clone();
    let operation_batch_query = batch_query.clone();
    append_diagnostics_trace_row_best_effort(
        &paths,
        "jobs_batch_operation_started",
        serde_json::json!({
            "request_id": request_id.clone(),
            "mode": mode.clone(),
            "batch_query": batch_query.clone(),
        }),
        "info",
    );
    tauri::async_runtime::spawn(async move {
        let worker_paths = paths.clone();
        let worker_mode = operation_mode.clone();
        let worker_batch_query = operation_batch_query.clone();
        let result = tauri::async_runtime::spawn_blocking(move || match worker_mode.as_str() {
            "dry_run" => {
                jobs::retry_failed_jobs_for_batch_dry_run(&worker_paths, &worker_batch_query)
            }
            "retry" => jobs::retry_failed_jobs_for_batch(&worker_paths, &worker_batch_query),
            "repair" => jobs::repair_batch(&worker_paths, &worker_batch_query),
            _ => unreachable!("validated batch operation mode"),
        })
        .await
        .map_err(|error| format!("batch operation worker failed: {error}"))
        .and_then(|result| result.map_err(|error| error.to_string()));
        let finished_at_ms = now_epoch_ms_i64();
        let elapsed_ms = finished_at_ms.saturating_sub(started_at_ms);
        let (event, level, trace_error) = match &result {
            Ok(_) => ("jobs_batch_operation_completed", "info", None),
            Err(error) => ("jobs_batch_operation_failed", "error", Some(error.clone())),
        };
        if let Ok(mut operations) = jobs_batch_operations().lock() {
            if let Some(operation) = operations.get_mut(&operation_request_id) {
                operation.state = if result.is_ok() {
                    "succeeded".to_string()
                } else {
                    "failed".to_string()
                };
                operation.finished_at_ms = Some(finished_at_ms);
                match result {
                    Ok(summary) => operation.summary = Some(summary),
                    Err(error) => operation.error = Some(error),
                }
            }
        }
        append_diagnostics_trace_row_best_effort(
            &paths,
            event,
            serde_json::json!({
                "request_id": operation_request_id,
                "mode": operation_mode,
                "batch_query": operation_batch_query,
                "started_at_ms": started_at_ms,
                "finished_at_ms": finished_at_ms,
                "elapsed_ms": elapsed_ms,
                "error": trace_error,
            }),
            level,
        );
    });

    jobs_batch_operations()
        .lock()
        .map_err(|_| "batch operation registry is unavailable".to_string())?
        .get(&request_id)
        .cloned()
        .ok_or_else(|| "batch operation receipt disappeared".to_string())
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

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
async fn jobs_batch_detail(
    state: State<'_, AppState>,
    batch_id: Option<String>,
    batchId: Option<String>,
) -> Result<jobs::JobBatchDetail, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "jobs_batch_detail");
    let batch_id = batch_id
        .or(batchId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key batchId".to_string())?;
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        jobs::get_batch_detail(&paths, &batch_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| trace_database_command_error(&trace_paths, "jobs_batch_detail", e))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
async fn jobs_detail(
    state: State<'_, AppState>,
    job_id: Option<String>,
    jobId: Option<String>,
) -> Result<jobs::JobDetail, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "jobs_detail");
    let job_id = job_id
        .or(jobId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key jobId".to_string())?;
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        jobs::get_job_detail(&paths, &job_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| trace_database_command_error(&trace_paths, "jobs_detail", e))
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
async fn jobs_backfill_titles_for_batch(
    state: State<'_, AppState>,
    batch_id: Option<String>,
    batchId: Option<String>,
    limit: Option<usize>,
) -> Result<jobs::JobTitleBackfillSummary, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "jobs_backfill_titles_for_batch");
    let batch_id = batch_id
        .or(batchId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key batchId".to_string())?;
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        jobs::backfill_job_titles_for_batch(&paths, &batch_id, limit.unwrap_or(500))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|e| {
        trace_database_command_error(&trace_paths, "jobs_backfill_titles_for_batch", e)
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
#[allow(non_snake_case)]
async fn jobs_export_unresolved_batch(
    state: State<'_, AppState>,
    batch_id: Option<String>,
    batchId: Option<String>,
    format: Option<String>,
) -> Result<jobs::JobExportPayload, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "jobs_export_unresolved_batch");
    let batch_id = batch_id
        .or(batchId)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing required key batchId".to_string())?;
    let format = format.unwrap_or_else(|| "csv".to_string());
    let paths = state.paths.clone();
    let trace_paths = paths.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        jobs::export_unresolved_jobs_for_batch(&paths, &batch_id, &format)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    result
        .map_err(|e| trace_database_command_error(&trace_paths, "jobs_export_unresolved_batch", e))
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

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn glossary_get(
    state: State<'_, AppState>,
    item_id: Option<String>,
) -> Result<translate::GlossaryBundle, String> {
    translate::glossary_bundle(&state.paths, item_id.as_deref()).map_err(|e| e.to_string())
}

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

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn translation_style_get(
    state: State<'_, AppState>,
    item_id: String,
) -> Result<Option<translate::TranslationStyleSettings>, String> {
    translate::translation_style_load(&state.paths, &item_id).map_err(|e| e.to_string())
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
fn translation_style_set(
    state: State<'_, AppState>,
    item_id: String,
    settings: translate::TranslationStyleSettings,
) -> Result<translate::TranslationStyleSettings, String> {
    translate::translation_style_save(&state.paths, &item_id, settings).map_err(|e| e.to_string())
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

#[cfg(not(feature = "surreal_desktop_build"))]
#[derive(Clone, Copy)]
struct YoutubeRetentionWorkerPolicy {
    max_cycles_per_round: u64,
    max_failures_per_round: u32,
    inter_batch_delay: Duration,
    failure_retry_delay: Duration,
    round_backoff: Duration,
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn run_youtube_retention_worker_loop<D, P, C, W>(
    mut drain: D,
    mut persist: P,
    mut is_cancelled: C,
    mut wait: W,
    policy: YoutubeRetentionWorkerPolicy,
) -> bool
where
    D: FnMut() -> Result<
        voxvulgi_engine::youtube_protection::DownloaderRetentionDrainReceipt,
        String,
    >,
    P: FnMut(bool, u32) -> bool,
    C: FnMut() -> bool,
    W: FnMut(Duration) -> bool,
{
    let mut consecutive_failures = 0_u32;
    loop {
        if is_cancelled() {
            let _persisted = persist(true, consecutive_failures);
            return false;
        }
        let mut cycles_this_round = 0_u64;
        while cycles_this_round < policy.max_cycles_per_round {
            if is_cancelled() {
                let _persisted = persist(true, consecutive_failures);
                return false;
            }
            cycles_this_round = cycles_this_round.saturating_add(1);
            match drain() {
                Ok(receipt) if receipt.has_more => {
                    consecutive_failures = 0;
                    let _persisted = persist(true, 0);
                    if cycles_this_round < policy.max_cycles_per_round
                        && wait(policy.inter_batch_delay)
                    {
                        let _persisted = persist(true, 0);
                        return false;
                    }
                }
                Ok(_) => {
                    if persist(false, 0) {
                        return true;
                    }
                    // A completed delete pass is not durable completion until the continuation
                    // row is cleared. Back off and retry the projection instead of silently
                    // abandoning a pending startup continuation.
                    break;
                }
                Err(_) => {
                    consecutive_failures = consecutive_failures.saturating_add(1);
                    let _persisted = persist(true, consecutive_failures);
                    if consecutive_failures >= policy.max_failures_per_round {
                        break;
                    }
                    if wait(policy.failure_retry_delay) {
                        let _persisted = persist(true, consecutive_failures);
                        return false;
                    }
                }
            }
        }
        // Each finite round yields before rescheduling itself. This keeps the singleton worker
        // live until durable completion without a startup hot loop or unbounded thread spawn.
        let _persisted = persist(true, consecutive_failures);
        if wait(policy.round_backoff) {
            let _persisted = persist(true, consecutive_failures);
            return false;
        }
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn spawn_youtube_retention_worker(paths: AppPaths) {
    if YOUTUBE_RETENTION_WORKER_RUNNING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    YOUTUBE_RETENTION_WORKER_CANCELLED.store(false, Ordering::Release);
    let spawn = std::thread::Builder::new()
        .name("youtube-retention-worker".to_string())
        .spawn(move || {
            struct RunningGuard;
            impl Drop for RunningGuard {
                fn drop(&mut self) {
                    YOUTUBE_RETENTION_WORKER_RUNNING.store(false, Ordering::Release);
                }
            }
            let _running = RunningGuard;
            let mut cycle = 0_u64;
            let _completed = run_youtube_retention_worker_loop(
                || {
                    cycle = cycle.saturating_add(1);
                    let receipt = voxvulgi_engine::youtube_protection::drain_expired_outcomes(
                        &paths,
                        now_epoch_ms_i64(),
                        100,
                        8,
                        2_000,
                    )
                    .map_err(|error| error.to_string());
                    append_diagnostics_trace_row_best_effort(
                        &paths,
                        "youtube_protection_retention_drain",
                        match &receipt {
                            Ok(receipt) => serde_json::json!({
                                "cycle": cycle,
                                "batches": receipt.batches,
                                "deleted": receipt.deleted,
                                "complete": receipt.complete,
                                "has_more": receipt.has_more,
                                "elapsed_ms": receipt.elapsed_ms,
                                "budget_exhausted": receipt.budget_exhausted,
                            }),
                            Err(error) => serde_json::json!({ "cycle": cycle, "error": error }),
                        },
                        if receipt.is_ok() { "info" } else { "warn" },
                    );
                    receipt
                },
                |pending, failures| {
                    match voxvulgi_engine::youtube_protection::persist_retention_continuation(
                        &paths, pending, failures,
                    ) {
                        Ok(_) => true,
                        Err(error) => {
                            append_diagnostics_trace_row_best_effort(
                                &paths,
                                "youtube_protection_retention_continuation_failed",
                                serde_json::json!({
                                    "pending": pending,
                                    "consecutive_failures": failures,
                                    "error": error.to_string(),
                                }),
                                "warn",
                            );
                            false
                        }
                    }
                },
                || YOUTUBE_RETENTION_WORKER_CANCELLED.load(Ordering::Acquire),
                wait_for_youtube_retention_cancel,
                YoutubeRetentionWorkerPolicy {
                    max_cycles_per_round: 16,
                    max_failures_per_round: 3,
                    inter_batch_delay: Duration::from_secs(2),
                    failure_retry_delay: Duration::from_secs(30),
                    round_backoff: Duration::from_secs(30),
                },
            );
        });
    if spawn.is_err() {
        YOUTUBE_RETENTION_WORKER_RUNNING.store(false, Ordering::Release);
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn wait_for_youtube_retention_cancel(timeout: Duration) -> bool {
    if YOUTUBE_RETENTION_WORKER_CANCELLED.load(Ordering::Acquire) {
        return true;
    }
    let (lock, wake) =
        YOUTUBE_RETENTION_WORKER_WAKE.get_or_init(|| (Mutex::new(()), std::sync::Condvar::new()));
    let guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _ = wake.wait_timeout_while(guard, timeout, |_| {
        !YOUTUBE_RETENTION_WORKER_CANCELLED.load(Ordering::Acquire)
    });
    YOUTUBE_RETENTION_WORKER_CANCELLED.load(Ordering::Acquire)
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn cancel_youtube_retention_worker() {
    YOUTUBE_RETENTION_WORKER_CANCELLED.store(true, Ordering::Release);
    if let Some((_, wake)) = YOUTUBE_RETENTION_WORKER_WAKE.get() {
        wake.notify_all();
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn offline_provider_verification_startup_outcome(
    verification: Result<(), String>,
) -> (&'static str, Option<String>) {
    match verification {
        Ok(()) => ("ready", None),
        Err(error) => {
            let redacted = redact_diagnostics_value(serde_json::Value::String(error))
                .as_str()
                .unwrap_or("provider integrity verification failed")
                .to_string();
            ("error", Some(redacted))
        }
    }
}

#[tauri::command]
fn desktop_bootstrap_status(state: State<'_, Arc<desktop_bootstrap::DesktopBootstrap>>) -> desktop_bootstrap::DesktopBootstrapStatus {
    state.snapshot()
}

mod surreal_trial_mode;

#[cfg(all(feature = "surreal_trial_build", feature = "surreal_desktop_build"))]
compile_error!("Choose either the SurrealDB rehearsal build or the normal-start candidate");

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let args = std::env::args().collect::<Vec<_>>();
    #[cfg(windows)]
    if cfg!(any(feature = "surreal_trial_build", feature = "surreal_desktop_build")) {
        if let Some(code) = voxvulgi_engine::surreal_desktop_runtime::run_surreal_shutdown_helper(&args[1..]) {
            std::process::exit(code);
        }
    }
    if args.iter().any(|argument| argument == ui_preferences::MIGRATION_FLAG) {
        if let Err(error) = ui_preferences::run_helper(&args) {
            eprintln!("UI preference migration failed: {error}");
            std::process::exit(1);
        }
        return;
    }
    let wants_trial = args.iter().any(|argument| argument == "--surreal-trial");
    let wants_rehearsal = args.iter().any(|argument| argument == "--surreal-rehearsal");
    let wants_installed_proof = args.iter().any(|argument| argument == surreal_desktop_mode::INSTALLED_PROOF_FLAG);
    // WP-0354 MT-04: chosen at compile time. The SurrealDB flavour contains no SQLite startup:
    // everything after this block is compiled only without `surreal_desktop_build`.
    #[cfg(feature = "surreal_desktop_build")]
    {
        if wants_trial || wants_rehearsal {
            eprintln!("This VoxVulgi build uses the normal SurrealDB startup path");
            std::process::exit(1);
        }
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
    #[cfg(not(feature = "surreal_desktop_build"))]
    {
    if wants_installed_proof {
        eprintln!("Installed SurrealDB proof requires a SurrealDB desktop build");
        std::process::exit(1);
    }
    if cfg!(feature = "surreal_trial_build") != (wants_trial || wants_rehearsal)
        || wants_trial && wants_rehearsal {
        eprintln!("VoxVulgi SurrealDB trial requires the dedicated build and an isolated profile");
        std::process::exit(1);
    }
    if wants_rehearsal {
        if let Err(error) = surreal_desktop_mode::run(&args, surreal_desktop_mode::Startup::Rehearsal) {
            eprintln!("VoxVulgi SurrealDB migration rehearsal startup failed: {error}");
            std::process::exit(1);
        }
        return;
    }
    if wants_trial {
        if let Err(error) = surreal_trial_mode::run(&args) {
            eprintln!("VoxVulgi SurrealDB trial startup failed: {error}");
            std::process::exit(1);
        }
        return;
    }
    // Tauri creates configured windows before user setup. Keep the parent windowless
    // until the sequential legacy import has published its verified native snapshot.
    let mut context = tauri::generate_context!();
    let main_window = context.config().app.windows.first().expect("main window configuration").clone();
    for window in &mut context.config_mut().app.windows { window.create = false; }
    tauri::Builder::default()
        .on_window_event(|window, event| {
            if window.label() == "main" {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    request_desktop_exit(window.app_handle(), false);
                }
            }
        })
        .setup(move |app| {
            let cli_args = std::env::args().collect::<Vec<_>>();
            let cli_offline_localization_proof =
                parse_offline_localization_proof_cli(&cli_args).map_err(std::io::Error::other)?;
            let cli_offline_update_preservation_seed =
                parse_offline_update_preservation_seed_cli(&cli_args)
                    .map_err(std::io::Error::other)?;
            let cli_agent_headless = cli_args
                .iter()
                .any(|value| value.trim() == "--agent-headless");
            let cli_agent_background = agent_background_requested(&cli_args).map_err(std::io::Error::other)?;
            let app_data_dir = app.path().app_data_dir()?;
            let base_dir = resolve_agent_headless_base_dir(app_data_dir.clone(), cli_agent_headless)?;
            let install_proof = if cli_args.iter().any(|argument| matches!(argument.as_str(),
                install_proof::FLAG | install_proof::REATTACH_SHA_FLAG | install_proof::WORKFLOW_FLAG
            )) {
                let app_local_data_dir = app.path().app_local_data_dir()?;
                let runtime_root = app_local_data_dir.join("runtime");
                install_proof::prepare(
                    &cli_args, cli_agent_headless, &base_dir,
                    &[app_data_dir, app_local_data_dir, runtime_root],
                ).map_err(std::io::Error::other)?
            } else {
                None
            };
            let preference_startup = ui_preferences::prepare(app, &base_dir, cli_agent_headless)
                .map_err(std::io::Error::other)?;
            tauri::WebviewWindowBuilder::from_config(app, &main_window)?.build()?;
            drop(preference_startup);
            if cli_agent_headless {
                if let Some(window) = app.get_webview_window("main") {
                    hide_agent_headless_window(&window).map_err(std::io::Error::other)?;
                }
            }
            if cli_agent_background {
                if let Some(window) = app.get_webview_window("main") {
                    minimize_agent_background_window(&window).map_err(std::io::Error::other)?;
                }
            }
            if !cli_agent_headless && !cli_agent_background {
                if let Some(window) = app.get_webview_window("main") {
                    window.show().map_err(std::io::Error::other)?;
                    window.set_focus().map_err(std::io::Error::other)?;
                }
            }
            let bootstrap = Arc::new(desktop_bootstrap::DesktopBootstrap::new());
            app.manage(Arc::clone(&bootstrap));
            let app = app.handle().clone();
            let worker_app = app.clone();
            let worker_bootstrap = Arc::clone(&bootstrap);
            let spawn = std::thread::Builder::new()
                .name("desktop-runtime-verification".to_string())
                .spawn(move || {
                    let app = worker_app;
                    let resolved = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<_, Box<dyn std::error::Error + Send + Sync>> {
            let normalized_base = AppPaths::normalize_base_dir(&base_dir);
            // Headless isolation redirects mutable user state only. The managed runtime is an
            // immutable installed input, so exact-installer proof must select the same
            // LocalAppData generation as a normal launch instead of an empty synthetic tree.
            let paths = if install_proof.is_some() {
                AppPaths::new(normalized_base)
            } else {
                let runtime_root = app.path().app_local_data_dir()?.join("runtime");
                AppPaths::installed(
                    normalized_base,
                    AppPaths::normalize_base_dir(&runtime_root),
                    &app.package_info().version.to_string(),
                ).map_err(std::io::Error::other)?
            };
                        Ok((paths, base_dir, install_proof))
                    }));
                    let (paths, base_dir, install_proof) = match resolved {
                        Ok(Ok(resolved)) => resolved,
                        Ok(Err(error)) => { worker_bootstrap.fail(error.to_string()); return; }
                        Err(_) => { worker_bootstrap.fail("Runtime verification worker failed".to_string()); return; }
                    };
                    if !worker_bootstrap.may_continue() { return; }
                    let continuation_app = app.clone();
                    let continuation_bootstrap = Arc::clone(&worker_bootstrap);
                    let dispatched = app.run_on_main_thread(move || {
                        if !continuation_bootstrap.begin_database_initialization() { return; }
                        let app = continuation_app;
                        let failure_paths = paths.clone();
                        let initialized = (|| -> Result<(), Box<dyn std::error::Error>> {
            #[cfg(not(target_os = "windows"))]
            if cli_offline_localization_proof.is_some()
                || cli_offline_update_preservation_seed.is_some()
            {
                return Err(std::io::Error::other(
                    "offline proof one-shot ownership requires Windows FILE_ID_INFO and named mutexes",
                )
                .into());
            }
            #[cfg(target_os = "windows")]
            let offline_proof_root = cli_offline_localization_proof
                .as_ref()
                .map(|cli| cli.proof_root.as_path())
                .or_else(|| {
                    cli_offline_update_preservation_seed
                        .as_ref()
                        .map(|cli| cli.seed_root.as_path())
                });
            #[cfg(target_os = "windows")]
            let offline_proof_ownership = match offline_proof_root {
                Some(root) => match acquire_offline_proof_root(root)
                    .map_err(std::io::Error::other)?
                {
                    OfflineProofRootAcquire::Acquired(ownership) => Some(ownership),
                    OfflineProofRootAcquire::Concurrent => {
                        eprintln!("offline proof root is already owned by another process");
                        std::process::exit(OFFLINE_LOCALIZATION_PROOF_EXIT_CONCURRENT);
                    }
                },
                None => None,
            };
            #[cfg(target_os = "windows")]
            let mut prepared_offline_localization_proof = match (
                cli_offline_localization_proof.as_ref(),
                offline_proof_ownership.as_ref(),
            ) {
                (Some(cli), Some(ownership)) => Some(
                    prepare_offline_localization_proof_one_shot(cli, ownership)
                        .map_err(std::io::Error::other)?,
                ),
                (None, _) => None,
                (Some(_), None) => {
                    return Err(std::io::Error::other(
                        "offline localization proof root ownership is missing",
                    )
                    .into())
                }
            };
            #[cfg(target_os = "windows")]
            let mut prepared_offline_update_seed = match (
                cli_offline_update_preservation_seed.as_ref(),
                offline_proof_ownership.as_ref(),
            ) {
                (Some(_), Some(ownership)) => Some(
                    prepare_offline_update_seed_output(ownership)
                        .map_err(std::io::Error::other)?,
                ),
                (None, _) => None,
                (Some(_), None) => {
                    return Err(std::io::Error::other(
                        "offline update-preservation seed root ownership is missing",
                    )
                    .into())
                }
            };
            let _ = voxvulgi_engine::diagnostics::install_trace_sink(Arc::new(
                |paths, event, level, details| {
                    let _ = append_diagnostics_trace_row_best_effort(paths, event, details, level);
                },
            ));
            let startup = Arc::new(Mutex::new(StartupTracker::new()));
            let _ = AGENT_APP_HANDLE.set(app.clone());
            set_startup_phase(&startup, &paths, "app_dirs", "running", None);
            paths.ensure_dirs()?;
            // WP-0298: restore an armed/active bounded incident capture before any
            // panel or job event can arrive. Expired state is normalized lazily by
            // diagnostics_capture_status/the trace envelope.
            let _ = load_diagnostics_capture_state(&paths);
            set_startup_phase(&startup, &paths, "app_dirs", "ready", None);

            // WP-0310: schema migration is the hard predecessor for every background
            // surface. Do not expose the bridge or start hydration/supervision until
            // this gate succeeds; those components can otherwise contend for SQLite
            // during first launch after an update.
            let _database_ready = ensure_startup_database_ready(&paths, &startup)?;
            let database = db::AppDatabase::for_paths(&paths)?;
            #[cfg(target_os = "windows")]
            if let Some(cli) = cli_offline_localization_proof {
                let ownership = offline_proof_ownership
                    .as_ref()
                    .expect("offline localization proof ownership was prepared");
                let (output, status, media_path) = prepared_offline_localization_proof
                    .take()
                    .expect("offline localization proof running status was prepared");
                let exit_code = run_offline_localization_proof_one_shot(
                    &paths,
                    &database,
                    cli,
                    ownership,
                    output,
                    status,
                    media_path,
                );
                std::process::exit(exit_code);
            }
            #[cfg(target_os = "windows")]
            if let Some(cli) = cli_offline_update_preservation_seed {
                let ownership = offline_proof_ownership
                    .as_ref()
                    .expect("offline update-preservation ownership was prepared");
                let output = prepared_offline_update_seed
                    .take()
                    .expect("offline update-preservation output ownership was prepared");
                let exit_code = run_offline_update_preservation_seed_one_shot(
                    &paths,
                    &database,
                    cli,
                    ownership,
                    output,
                );
                std::process::exit(exit_code);
            }
            let checkpoint_maintenance = database.start_checkpoint_maintenance()?;
            let connection_reuse = database.start_connection_reuse()?;
            spawn_agent_bridge(&AppPaths::normalize_base_dir(&base_dir));

            let cli_safe_mode = cli_args.iter().any(|value| value.trim() == "--safe-mode");
            let persisted_safe_mode = config::load_safe_mode_config(&paths)
                .map(|value| value.enabled)
                .unwrap_or(false);
            let safe_mode_enabled = cli_safe_mode || persisted_safe_mode;
            {
                let mut bridge_state = agent_bridge_state().lock().unwrap();
                bridge_state.agent_headless = cli_agent_headless;
                bridge_state.agent_background = cli_agent_background;
                bridge_state.safe_mode = safe_mode_enabled;
                bridge_state.runtime = Some(paths.runtime_provenance());
            }
            let runtime_background_work =
                runtime_background_work_enabled(safe_mode_enabled, cli_agent_headless);
            if runtime_background_work {
                // This is deliberately detached and failure-tolerant: database readiness remains
                // the startup predecessor, while an offline network or rejected candidate must
                // never hold the UI or change startup success.
                spawn_download_engine_startup_update(paths.clone());
            }
            if !runtime_background_work {
                set_startup_hydration_progress(
                    &startup,
                    &paths,
                    "skipped",
                    "skipped",
                    None,
                    None,
                    None,
                    None,
                    None,
                );
                // Headless inspection suppresses hydration independently of Safe Mode.
                let skip_state = if cli_agent_headless { "skipped_headless" } else { "skipped" };
                set_startup_phase(&startup, &paths, "offline_bundle", skip_state, None);
            } else if let Ok(resource_dir) = app.path().resource_dir() {
                set_startup_hydration_progress(
                    &startup,
                    &paths,
                    "bundle_discovery",
                    "pending",
                    None,
                    None,
                    None,
                    None,
                    None,
                );
                set_startup_phase(&startup, &paths, "offline_bundle", "pending", None);
                let startup_for_thread = Arc::clone(&startup);
                let paths_for_bundle = paths.clone();
                std::thread::spawn(move || {
                    set_startup_hydration_progress(
                        &startup_for_thread,
                        &paths_for_bundle,
                        "bundle_discovery",
                        "running",
                        None,
                        None,
                        None,
                        None,
                        None,
                    );
                    set_startup_phase(
                        &startup_for_thread,
                        &paths_for_bundle,
                        "offline_bundle",
                        "running",
                        None,
                    );
                    set_startup_hydration_progress(
                        &startup_for_thread,
                        &paths_for_bundle,
                        "bundle_application",
                        "running",
                        None,
                        None,
                        None,
                        None,
                        None,
                    );
                    let result = apply_offline_bundle_if_present(&paths_for_bundle, &resource_dir);
                    match result {
                        Ok(()) => {
                            set_startup_hydration_progress(
                                &startup_for_thread,
                                &paths_for_bundle,
                                "provider_manifest_load",
                                "running",
                                None,
                                None,
                                None,
                                None,
                                None,
                            );
                            // Full production dependency-tree authentication is intentionally
                            // performed only on this background hydration boundary. Hot Options
                            // status polling reads the current-process attestation and never
                            // treats a persisted receipt as executable trust.
                            set_startup_hydration_progress(
                                &startup_for_thread,
                                &paths_for_bundle,
                                "provider_tree_verify",
                                "running",
                                None,
                                None,
                                None,
                                None,
                                None,
                            );
                            let verification_paths = paths_for_bundle.clone();
                            let verification_thread = std::thread::Builder::new()
                                .name("provider-integrity-single-flight".to_string())
                                .spawn(move || {
                                    voxvulgi_engine::tools::verify_youtube_po_provider_node_modules(
                                        &verification_paths,
                                    )
                                });
                            let verification_thread = match verification_thread {
                                Ok(thread) => thread,
                                Err(error) => {
                                    let error = format!(
                                        "provider integrity verification thread failed to start: {error}"
                                    );
                                    set_startup_hydration_progress(
                                        &startup_for_thread,
                                        &paths_for_bundle,
                                        "error",
                                        "error",
                                        None,
                                        None,
                                        None,
                                        None,
                                        Some(error.clone()),
                                    );
                                    set_startup_phase(
                                        &startup_for_thread,
                                        &paths_for_bundle,
                                        "offline_bundle",
                                        "error",
                                        Some(error),
                                    );
                                    return;
                                }
                            };
                            let mut last_provider_revision = None;
                            while !verification_thread.is_finished() {
                                if let Some(progress) =
                                    tools::youtube_po_provider_verification_progress(
                                        &paths_for_bundle,
                                    )
                                {
                                    if last_provider_revision != Some(progress.revision) {
                                        last_provider_revision = Some(progress.revision);
                                        publish_provider_verification_progress(
                                            &startup_for_thread,
                                            &paths_for_bundle,
                                            &progress,
                                        );
                                    }
                                }
                                std::thread::sleep(Duration::from_millis(100));
                            }
                            let provider_integrity = match verification_thread.join() {
                                Ok(result) => result,
                                Err(_) => {
                                    let error =
                                        "provider integrity verification thread panicked".to_string();
                                    set_startup_hydration_progress(
                                        &startup_for_thread,
                                        &paths_for_bundle,
                                        "error",
                                        "error",
                                        None,
                                        None,
                                        None,
                                        None,
                                        Some(error.clone()),
                                    );
                                    set_startup_phase(
                                        &startup_for_thread,
                                        &paths_for_bundle,
                                        "offline_bundle",
                                        "error",
                                        Some(error),
                                    );
                                    return;
                                }
                            };
                            if let Some(progress) =
                                tools::youtube_po_provider_verification_progress(&paths_for_bundle)
                            {
                                if last_provider_revision != Some(progress.revision) {
                                    publish_provider_verification_progress(
                                        &startup_for_thread,
                                        &paths_for_bundle,
                                        &progress,
                                    );
                                }
                            }
                            let provider_integrity_ready = matches!(
                                &provider_integrity,
                                Ok(status) if status.installed
                            );
                            append_diagnostics_trace_row_best_effort(
                                &paths_for_bundle,
                                "youtube_provider_integrity_verified",
                                match &provider_integrity {
                                    Ok(status) => serde_json::json!({
                                        "installed": status.installed,
                                        "tree_sha256_hex": status.node_modules_tree_sha256_hex,
                                        "verified_at_ms": status.node_modules_verified_at_ms,
                                    }),
                                    Err(error) => serde_json::json!({
                                        "installed": false,
                                        "error": error.to_string(),
                                    }),
                                },
                                if provider_integrity_ready { "info" } else { "warn" },
                            );
                            let verification = match &provider_integrity {
                                Ok(status) if status.installed => Ok(()),
                                Ok(status) => Err(status.readiness_error.clone().unwrap_or_else(|| {
                                    "provider integrity verification did not establish executable readiness"
                                        .to_string()
                                })),
                                Err(error) => Err(error.to_string()),
                            };
                            set_startup_hydration_progress(
                                &startup_for_thread,
                                &paths_for_bundle,
                                "provider_attestation_publish",
                                if verification.is_ok() { "ready" } else { "error" },
                                None,
                                None,
                                None,
                                None,
                                verification.as_ref().err().cloned(),
                            );
                            let (phase, error) =
                                offline_provider_verification_startup_outcome(verification);
                            set_startup_hydration_progress(
                                &startup_for_thread,
                                &paths_for_bundle,
                                phase,
                                phase,
                                None,
                                None,
                                None,
                                None,
                                error.clone(),
                            );
                            set_startup_phase(
                                &startup_for_thread,
                                &paths_for_bundle,
                                "offline_bundle",
                                phase,
                                error,
                            );
                        }
                        Err(error) => {
                            set_startup_hydration_progress(
                                &startup_for_thread,
                                &paths_for_bundle,
                                "error",
                                "error",
                                None,
                                None,
                                None,
                                None,
                                Some(error.clone()),
                            );
                            set_startup_phase(
                                &startup_for_thread,
                                &paths_for_bundle,
                                "offline_bundle",
                                "error",
                                Some(error),
                            );
                        }
                    }
                });
            } else {
                set_startup_hydration_progress(
                    &startup,
                    &paths,
                    "error",
                    "error",
                    None,
                    None,
                    None,
                    None,
                    Some("resource directory unavailable".to_string()),
                );
                set_startup_phase(
                    &startup,
                    &paths,
                    "offline_bundle",
                    "error",
                    Some("resource directory unavailable".to_string()),
                );
            }
            // WP-0252: seed the bundled CosyVoice runtime code on first run, and start the
            // detached external-watcher supervisor (skipped in safe mode / when disabled).
            if runtime_background_work {
                if let Ok(resource_dir) = app.path().resource_dir() {
                    seed_cosyvoice_backend_if_missing(&resource_dir, &base_dir);
                    if watcher_enabled(&paths) {
                        spawn_watcher_supervisor(&resource_dir, &base_dir);
                    }
                }
            }
            if runtime_background_work {
                let archive_reconcile_paths = paths.clone();
                std::thread::Builder::new()
                    .name("youtube-archive-reconcile".to_string())
                    .spawn(move || {
                        let outcome = subscriptions::reconcile_youtube_archive_merge_journals(
                            &archive_reconcile_paths,
                        );
                        append_diagnostics_trace_row_best_effort(
                            &archive_reconcile_paths,
                            "youtube_archive_startup_reconcile",
                            match &outcome {
                                Ok(recovered) => serde_json::json!({ "recovered": recovered }),
                                Err(error) => serde_json::json!({ "error": error.to_string() }),
                            },
                            if outcome.is_ok() { "info" } else { "warn" },
                        );
                    })
                    .map_err(std::io::Error::other)?;
                spawn_youtube_retention_worker(paths.clone());
            }
            // Root rebind recovery can canonicalize and hash files on disconnected storage.
            // Queue it only after schema readiness on the same fixed bounded executor used by
            // the command surface; startup never waits on a NAS probe and headless mode remains
            // mutation-free.
            if runtime_background_work {
                let reconcile_paths = paths.clone();
                match root_rebind::submit_root_rebind_task("startup_recover", move || {
                    let outcome = root_rebind::reconcile_incomplete_root_rebinds(&reconcile_paths);
                    match &outcome {
                        Ok(receipts) if !receipts.is_empty() => {
                            append_diagnostics_trace_row_best_effort(
                                &reconcile_paths,
                                "root_rebind_startup_reconciled",
                                serde_json::json!({
                                    "receipt_ids": receipts.iter().map(|receipt| receipt.id.clone()).collect::<Vec<_>>(),
                                    "receipt_count": receipts.len(),
                                }),
                                "info",
                            );
                        }
                        Ok(_) => {}
                        Err(error) => {
                            append_diagnostics_trace_row_best_effort(
                                &reconcile_paths,
                                "root_rebind_startup_reconcile_failed",
                                serde_json::json!({ "error": error.to_string() }),
                                "warn",
                            );
                        }
                    }
                    outcome
                }) {
                    Ok(ticket) => append_diagnostics_trace_row_best_effort(
                        &paths,
                        "root_rebind_startup_reconcile_queued",
                        serde_json::json!({ "task_id": ticket.task_id, "state": ticket.state }),
                        "info",
                    ),
                    Err(error) => append_diagnostics_trace_row_best_effort(
                        &paths,
                        "root_rebind_startup_reconcile_queue_failed",
                        serde_json::json!({ "error": error.to_string() }),
                        "warn",
                    ),
                };
            }
            // WP-0253 Item 2d: if the configured download root (e.g. a NAS share) is
            // reachable again, move any local-fallback downloads back onto it (copy ->
            // verify -> relink -> delete-after-verify). Background thread; no-op when the
            // root is unreachable or nothing fell back, so it never blocks startup.
            if runtime_background_work {
                let resync_paths = paths.clone();
                std::thread::spawn(move || {
                    // Run once at startup, then poll every 5 min so a mid-session NAS
                    // reconnect also triggers the move-back. Cheap no-op when the root is
                    // unreachable or nothing fell back; serialized (single loop thread) so
                    // resyncs never overlap.
                    loop {
                        let _ = library::resync_local_fallback_downloads(&resync_paths);
                        std::thread::sleep(std::time::Duration::from_secs(300));
                    }
                });
            }
            jobs::set_runner_safe_mode(safe_mode_enabled);
            if safe_mode_enabled && !cli_agent_headless {
                let _ = jobs::set_queue_paused(&paths, true);
            }
            let runner = if runtime_background_work {
                set_startup_phase(&startup, &paths, "job_runner", "running", None);
                let runner = jobs::start_runner(paths.clone())?;
                set_startup_phase(&startup, &paths, "job_runner", "ready", None);
                Some(runner)
            } else {
                set_startup_phase(&startup, &paths, "job_runner", "skipped", None);
                None
            };
            // WP-0254: 4KVDP-style startup auto-check + auto-download. After a short delay
            // (so it never competes with first-paint startup work), enqueue DUE active
            // subscriptions into the conservative recurring lane (limit 1, one channel at a
            // time). Background + best-effort; gated by safe-mode + config flag. Unlike the
            // WP-0227/WP-0228 pack-install regression, this is light (due-only refreshes,
            // paced by the recurring lane) so it cannot swamp the app.
            if runtime_background_work && voxvulgi_engine::config::subscription_auto_sync_enabled(&paths) {
                let auto_sync_paths = paths.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(20));
                    match subscriptions::queue_all_active_youtube_subscriptions(&auto_sync_paths) {
                        Ok(jobs) => append_diagnostics_trace_row_best_effort(
                            &auto_sync_paths,
                            "subscription_auto_sync",
                            serde_json::json!({ "queued_refresh_jobs": jobs.len() }),
                            "info",
                        ),
                        Err(e) => append_diagnostics_trace_row_best_effort(
                            &auto_sync_paths,
                            "subscription_auto_sync_error",
                            serde_json::json!({ "error": e.to_string() }),
                            "warn",
                        ),
                    }
                });
                // WP-0263: Instagram passive startup auto-check. Gated by the same
                // safe-mode + auto-sync config as YouTube. Enqueues only DUE Instagram
                // subscriptions, one profile at a time, honoring the conservative Instagram
                // enumeration cooldown (Meta anti-bot is stricter). Runs on its own delayed
                // thread so it never competes with first-paint or the YouTube auto-sync.
                let ig_auto_sync_paths = paths.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(45));
                    match instagram_subscriptions::queue_all_active_instagram_subscriptions(
                        &ig_auto_sync_paths,
                    ) {
                        Ok(jobs) => append_diagnostics_trace_row_best_effort(
                            &ig_auto_sync_paths,
                            "instagram_subscription_auto_sync",
                            serde_json::json!({ "queued_download_jobs": jobs.len() }),
                            "info",
                        ),
                        Err(e) => append_diagnostics_trace_row_best_effort(
                            &ig_auto_sync_paths,
                            "instagram_subscription_auto_sync_error",
                            serde_json::json!({ "error": e.to_string() }),
                            "warn",
                        ),
                    }
                });
            }
            let trace_paths = paths.clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_secs(30));
                append_diagnostics_trace_row_best_effort(
                    &trace_paths,
                    "runtime_sample",
                    serde_json::json!({
                        "source": "background_sampler",
                    }),
                    "info",
                );
            });
            // WP-0221: process-scheduling skew heartbeat for freeze diagnosis.
            spawn_event_loop_skew_heartbeat(paths.clone());
            // WP-0228 (v0.1.26): WP-0227's auto-enqueue of the Phase2
            // voice-pack install on startup was a net regression for this
            // operator. The install's disk + subprocess load made the rest
            // of the app unusable while it ran ("freezes all the time, have
            // not touched it once because nothing happens because of
            // freeze"). The auto-enqueue is removed; voice-pack install
            // returns to being explicitly operator-triggered from the
            // Diagnostics page. The WP-0227 resume logic in the install
            // job handler is kept — when the operator does click Install,
            // it correctly carries forward any previously-completed steps
            // rather than restarting from scratch.
            let published = app.manage(AppState {
                install_proof,
                paths,
                database,
                checkpoint_maintenance: Mutex::new(Some(checkpoint_maintenance)),
                connection_reuse: Mutex::new(Some(connection_reuse)),
                runner,
                safe_mode_enabled: Arc::new(AtomicBool::new(safe_mode_enabled)),
                safe_mode_cli: cli_safe_mode,
                startup,
            });
            if !published { return Err(std::io::Error::other("Application state was already published").into()); }
                            Ok(())
                        })();
                        match initialized {
                            Ok(()) => { continuation_bootstrap.mark_ready(); }
                            Err(error) => {
                                let error = error.to_string();
                                continuation_bootstrap.fail(error.clone());
                                let _ = append_diagnostics_trace_row_with_ack(
                                    &failure_paths,
                                    "startup_initialization_failed",
                                    serde_json::json!({"error": error, "fatal": true}),
                                    "error",
                                    true,
                                );
                                // Partial startup can already own detached services. Preserve the
                                // original setup-error exit instead of leaving them unowned.
                                app.exit(1);
                            }
                        }
                    });
                    if let Err(error) = dispatched { worker_bootstrap.fail(error.to_string()); }
                });
            if let Err(error) = spawn { bootstrap.fail(error.to_string()); }
            Ok(())
        })
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            ui_preferences::desktop_ui_preferences_snapshot,
            ui_preferences::desktop_ui_preferences_set,
            desktop_bootstrap_status,
            diagnostics_info,
            database_runtime_status,
            database_checkpoint_passive,
            diagnostics_clear_cache,
            diagnostics_thumbnail_cache_clear,
            diagnostics_thumbnail_cache_status,
            diagnostics_export_bundle,
            diagnostics_app_state_snapshot,
            diagnostics_export_app_state_snapshot,
            diagnostics_generate_licensing_report,
            diagnostics_storage_breakdown,
            media_asset_allow,
            item_outputs,
            item_outputs_many,
            localization_home_item_outputs,
            library_get_many,
            library_thumbnail_data_url,
            subscription_thumbnails::youtube_subscriptions_thumbnail_batch,
            item_artifacts_list_v1,
            item_export_mux_preview_mp4,
            item_qc_report_v1_load,
            diagnostics_trace_clear,
            diagnostics_capture_status,
            diagnostics_capture_panel_transition,
            diagnostics_capture_panel_transition_cancel,
            diagnostics_capture_arm,
            diagnostics_capture_disarm,
            diagnostics_trace_dir_set,
            diagnostics_trace_dir_status,
            diagnostics_trace_dir_use_default,
            diagnostics_trace_recent,
            diagnostics_trace_write_event,
            diagnostics_freeze_self_test_arm,
            agent_bridge_port,
            agent_freeze_dump_now,
            safe_mode_set,
            safe_mode_status,
            startup_status,
            downloads_dir_set,
            downloads_dir_status,
            downloads_dir_use_default,
            downloads_feature_root_set,
            downloads_feature_root_use_default,
            config_batch_on_import_get,
            config_batch_on_import_set,
            localization_pipeline_presets_get,
            localization_pipeline_presets_save,
            localization_pipeline_presets_delete,
            localization_pipeline_preset_apply,
            root_rebind_dry_run,
            root_rebind_prepare,
            root_rebind_apply,
            root_rebind_status,
            root_rebind_rollback,
            root_rebind_recover,
            root_rebind_task_status,
            root_rebind_task_cancel,
            provider_metadata_repair_page,
            provider_metadata_repair_status,
            provider_metadata_repair_reset,
            config_youtube_auth_get,
            youtube_auth_open_sign_in,
            config_youtube_auth_preflight,
            config_youtube_auth_set,
            youtube_chrome_connector_export,
            config_instagram_auth_get,
            instagram_auth_open_sign_in,
            config_instagram_auth_preflight,
            config_instagram_auth_set,
            config_diarization_optional_clear_token,
            config_diarization_optional_set,
            config_diarization_optional_status,
            download_presets_export_json,
            download_presets_get,
            download_presets_import_json,
            download_presets_catalog_set,
            download_presets_default_safety_patch,
            provider_transfer_settings_get,
            provider_transfer_settings_set,
            library_get,
            library_list,
            library_query,
            library_selection_snapshot,
            library_query_rows::library_query_rows,
            library_query_rows::library_collection_snapshot,
            library_file_delete,
            library_subscription_removal_history,
            playlist_exclusion_page,
            playlist_exclusion_matching_ids,
            playlist_exclude_selected,
            playlist_restore_selected,
            image_subscriptions_list,
            image_subscriptions_upsert,
            image_subscriptions_queue_one,
            image_subscriptions_queue_due,
            image_subscriptions_archive,
            library_operator_deleted_redownload,
            library_list_youtube_video_candidates,
            library_youtube_single_history,
            library_youtube_single_unclassified_total,
            library_download_lineage_backfill_step,
            library_resync_local_fallback,
            localization_workspace_list,
            localization_workspace_query::localization_workspace_query,
            youtube_subscription_groups_delete,
            youtube_subscription_groups_clear_memberships,
            youtube_subscription_groups_list,
            youtube_subscription_groups_set_for_subscription,
            youtube_subscription_groups_upsert,
            youtube_subscriptions_list,
            youtube_subscriptions_output_dir,
            youtube_subscriptions_preview_output_dir,
            youtube_subscriptions_find_known_source,
            youtube_subscriptions_upsert,
            youtube_subscriptions_subscribe,
            youtube_subscriptions_set_library,
            youtube_subscriptions_set_manual_status,
            youtube_subscriptions_delete,
            video_libraries_list,
            video_libraries_upsert,
            video_libraries_set_active,
            video_libraries_remove,
            video_library_bundle_export,
            video_library_bundle_import,
            video_library_metadata_transfer,
            youtube_subscriptions_import_existing_downloads,
            legacy_archive_analyze,
            youtube_subscriptions_queue_one,
            youtube_subscriptions_queue_all_active,
            youtube_subscriptions_update_all,
            youtube_subscriptions_stop_recurring,
            youtube_subscriptions_recurring_paused,
            youtube_subscriptions_queue_group,
            youtube_subscriptions_export_json,
            subscriptions_export_settings_get,
            subscriptions_export_settings_set,
            subscriptions_export_now,
            youtube_subscriptions_import_json,
            youtube_subscriptions_import_4kvdp_dir,
            youtube_subscriptions_import_4kvdp_state,
            youtube_imported_identity_enrich_4kvdp,
            youtube_subscriptions_seed_archive_scan,
            youtube_subscriptions_archive_stats,
            youtube_subscriptions_active_refresh_ids,
            youtube_subscriptions_activity,
            subscription_download_activity,
            subscription_projections_rebuild,
            youtube_subscription_videos,
            instagram_subscriptions_list,
            instagram_subscriptions_upsert,
            instagram_subscriptions_subscribe,
            instagram_subscriptions_delete,
            instagram_subscriptions_queue_one,
            instagram_subscriptions_queue_all_active,
            instagram_subscriptions_output_dir,
            tiktok_subscriptions_list,
            tiktok_subscriptions_upsert,
            tiktok_subscriptions_subscribe,
            tiktok_subscriptions_delete,
            tiktok_subscriptions_queue_one,
            tiktok_subscriptions_queue_all_active,
            jobs_cancel,
            jobs_cancel_all,
            jobs_backfill_titles_for_batch,
            jobs_batch_detail,
            jobs_delete_terminal,
            jobs_delete_terminal_matching_search,
            jobs_detail,
            jobs_enqueue_dummy,
            jobs_enqueue_asr_local,
            jobs_enqueue_download_batch,
            jobs_start_selected_downloads,
            jobs_enqueue_selected_download_batch,
            jobs_queued_download_batch_ids,
            library_download_preflight,
            library_canonical_media_relocate,
            library_canonical_source_replace,
            library_canonical_record_remove,
            jobs_enqueue_instagram_batch,
            jobs_enqueue_tiktok_batch,
            jobs_enqueue_image_batch,
            jobs_enqueue_import_local,
            jobs_enqueue_install_phase2_packs_v1,
            jobs_enqueue_diarize_local_v1,
            jobs_enqueue_tts_preview_pyttsx3_v1,
            jobs_enqueue_tts_neural_local_v1,
            jobs_enqueue_dub_voice_preserving_v1,
            jobs_enqueue_experimental_voice_backend_render_v1,
            jobs_enqueue_experimental_backend_batch_v1,
            jobs_enqueue_mix_dub_preview_v1,
            jobs_enqueue_mux_dub_preview_v1,
            jobs_enqueue_separate_audio_spleeter,
            jobs_enqueue_separate_audio_demucs_v1,
            jobs_enqueue_clean_vocals_v1,
            jobs_enqueue_qc_report_v1,
            jobs_enqueue_export_pack_v1,
            jobs_enqueue_localization_batch_v1,
            jobs_enqueue_localization_run_v1,
            jobs_enqueue_voice_ab_preview_v1,
            jobs_enqueue_translate_local,
            jobs_cleanup_preview,
            jobs_flush_cache,
            jobs_purge_terminal_history,
            jobs_terminal_retention_get,
            jobs_terminal_retention_set,
            jobs_clear_failed_for_item,
            jobs_list,
            jobs_activity_page,
            jobs_list_for_item,
            jobs_search,
            jobs_search_page,
            jobs_groups_page,
            jobs_group_members,
            jobs_subscription_index_status,
            jobs_list_live,
            jobs_overview,
            jobs_track_activity,
            jobs_progress_many,
            jobs_queue_control_get,
            jobs_queue_control_set,
            jobs_recover_orphaned_running,
            youtube_queue_identity_reconcile,
            media_cleanup_get,
            media_cleanup_latest,
            media_cleanup_create,
            media_cleanup_inventory_advance,
            media_cleanup_reconciliation_preview,
            media_cleanup_reconciliation_apply,
            media_cleanup_hash_advance,
            media_cleanup_groups,
            media_cleanup_variants,
            media_cleanup_group_decide,
            media_cleanup_apply,
            media_cleanup_rollback,
            jobs_item_artifact_retention_policy,
            jobs_log_retention_policy,
            jobs_prune_logs,
            jobs_runtime_settings_get,
            jobs_runtime_settings_set,
            jobs_track_runtime_get,
            jobs_track_runtime_set,
            antibot_pacing_get,
            antibot_pacing_set,
            provider_verification_foreground_demand,
            youtube_protection_status_get,
            youtube_protection_return_to_baseline,
            youtube_controlled_probe,
            youtube_protection_history_get,
            youtube_protection_snapshot_get,
            youtube_protection_history_replay,
            youtube_protection_tuning_get,
            youtube_protection_tuning_set,
            youtube_protection_tuning_reset,
            youtube_protection_history_export,
            youtube_protection_history_reset,
            jobs_export_unresolved_batch,
            jobs_repair_batch,
            jobs_retry,
            jobs_retry_batch_failed,
            jobs_retry_batch_failed_dry_run,
            jobs_batch_operation_start,
            jobs_batch_operation_get,
            models_inventory,
            models_install,
            models_install_demo,
            speakers_list,
            speakers_upsert,
            voice_library_add_reference,
            voice_library_apply_to_item,
            voice_library_create,
            voice_library_create_from_item_speaker,
            voice_library_delete,
            voice_library_fork,
            voice_library_get,
            voice_library_list,
            voice_library_remove_reference,
            voice_library_suggest_for_item,
            voice_library_update,
            voice_backends_catalog,
            voice_backends_recommend,
            voice_backends_snapshot,
            voice_benchmark_generate,
            voice_benchmark_history_list,
            voice_benchmark_leaderboard_export,
            voice_benchmark_load,
            voice_reference_curation_generate,
            voice_reference_curation_load,
            voice_reference_curation_apply,
            voice_reference_candidates_generate,
            voice_reference_candidates_load,
            voice_reference_candidates_apply,
            item_voice_plan_get,
            item_voice_plan_upsert,
            item_voice_plan_delete,
            item_voice_plan_promote_recommendation,
            item_voice_plan_promote_benchmark_candidate,
            voice_backend_adapters_list,
            voice_backend_adapter_apply_starter_recipe,
            voice_backend_adapter_upsert,
            voice_backend_adapter_delete,
            voice_backend_adapter_probe,
            voice_cleanup_list_for_speaker,
            voice_cleanup_run_for_speaker,
            voice_templates_apply_to_item,
            voice_templates_add_reference,
            voice_templates_clear_voice_plan_default,
            voice_templates_create_from_item,
            voice_templates_delete,
            voice_templates_get,
            voice_templates_list,
            voice_templates_promote_benchmark_candidate_default,
            voice_templates_remove_reference,
            voice_templates_update_speaker,
            voice_cast_packs_apply_to_item,
            voice_cast_packs_clear_voice_plan_default,
            voice_cast_packs_create_from_template,
            voice_cast_packs_delete,
            voice_cast_packs_get,
            voice_cast_packs_list,
            voice_cast_packs_promote_benchmark_candidate_default,
            voice_cast_packs_update,
            item_export_source_media,
            subtitles_export_doc_srt,
            subtitles_export_doc_vtt,
            subtitles_list_tracks,
            subtitles_load_track,
            subtitles_save_new_version,
            shell_paths_status,
            shell_open_parent_dir,
            shell_open_path,
            shell_reveal_path,
            tools_ffmpeg_install,
            tools_ffmpeg_status,
            download_engine_status,
            download_engine_select,
            download_engine_select_packaged,
            download_engine_set_custom,
            download_engine_update_now,
            download_engine_probe_selected,
            download_engine_rollback,
            tools_js_runtime_install,
            tools_js_runtime_status,
            tools_python_install,
            tools_python_status,
            tools_python_portable_install,
            tools_python_portable_status,
            tools_phase2_packs_install_plan,
            tools_phase2_packs_setup_estimate,
            tools_phase2_packs_install_latest_state,
            tools_phase2_transfer_status,
            tools_pack_integrity_manifest_generate,
            tools_pack_integrity_manifest_status,
            tools_performance_tier_status,
            tools_diarization_install,
            tools_diarization_status,
            tools_spleeter_install,
            tools_spleeter_status,
            tools_demucs_install,
            tools_demucs_status,
            tools_tts_preview_install,
            tools_tts_preview_status,
            tools_tts_preview_pyttsx3_voices,
            tools_tts_neural_local_v1_install,
            tools_tts_neural_local_v1_status,
            tools_tts_voice_preserving_local_v1_install,
            tools_tts_voice_preserving_local_v1_status,
            tools_ytdlp_install,
            tools_ytdlp_status,
            tools_instagram_profile_provider_status,
            window_close,
            window_restart,
            window_minimize,
            window_start_drag,
            window_start_resize_drag,
            window_toggle_maximize,
            admin_save_snapshot,
            admin_save_dump,
            tts_manifest_clone_segments,
            glossary_get,
            glossary_set,
            translation_style_get,
            translation_style_set,
            glossary_export,
            glossary_import,
            glossary_export_csv,
            glossary_import_csv,
            agent_report_state,
            agent_snapshot_complete,
            agent_dump_complete,
            agent_ui_request_complete
        ])
        .build(context)
        .expect("error while building tauri application")
        .run(|app_handle, event| {
            if matches!(&event, tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit) {
                voxvulgi_engine::jobs::request_job_runner_shutdown();
                if let Some(state) = app_handle.try_state::<AppState>() {
                    if let Some(runner) = &state.runner {
                        runner.stop();
                    }
                }
                if let Some(bootstrap) = app_handle.try_state::<Arc<desktop_bootstrap::DesktopBootstrap>>() {
                    bootstrap.cancel();
                }
            }
            if let tauri::RunEvent::Exit = event {
                if let Some(store) = app_handle.try_state::<Arc<ui_preferences::Store>>() {
                    if let Err(error) = store.close_and_drain(Duration::from_secs(30)) {
                        eprintln!("UI preference shutdown incomplete: {error}");
                    }
                }
                if let Some(state) = app_handle.try_state::<AppState>() {
                    let mut guard = state.connection_reuse.lock().unwrap_or_else(|p| p.into_inner());
                    if let Some(owner) = guard.as_mut() {
                        owner.begin_explicit_shutdown();
                    }
                }
                voxvulgi_engine::jobs::request_job_runner_shutdown();
                if let Some(state) = app_handle.try_state::<AppState>() {
                    if let Some(runner) = &state.runner {
                        runner.stop();
                    }
                }
                let _ = voxvulgi_engine::cmd::shutdown_yt_dlp_children();
                cancel_youtube_retention_worker();
                signal_watcher_stop();
                cleanup_agent_bridge_files();
                if let Some(state) = app_handle.try_state::<AppState>() {
                    let mut runner_join_succeeded = agent_control::stop_explicit_runner();
                    if let Some(runner) = &state.runner {
                        let runner_join_started = std::time::Instant::now();
                        let runner_join =
                            runner.stop_and_join(jobs::JOB_RUNNER_SHUTDOWN_TIMEOUT);
                        runner_join_succeeded &= runner_join.is_ok();
                        let runner_panic_count = runner_join
                            .as_ref()
                            .ok()
                            .map(jobs::JobRunnerShutdownReport::panic_count)
                            .unwrap_or(0);
                        append_diagnostics_trace_row_with_ack(
                            &state.paths,
                            "job_runner_shutdown",
                            serde_json::json!({
                                "outcome": if runner_join.is_err() {
                                    "join_failed"
                                } else if runner_panic_count > 0 {
                                    "joined_with_panics"
                                } else {
                                    "joined"
                                },
                                "elapsed_ms": runner_join_started.elapsed().as_millis() as u64,
                                "error": runner_join.as_ref().err().map(ToString::to_string),
                                "scheduler_panics": runner_join.as_ref().ok().map(|report| report.scheduler_panics),
                                "worker_panics": runner_join.as_ref().ok().map(|report| report.worker_panics),
                            }),
                            if runner_join.is_ok() && runner_panic_count == 0 { "info" } else { "error" },
                            true,
                        );
                    }
                    let database_shutdown_deadline = std::time::Instant::now() + db::SHUTDOWN_DRAIN_TIMEOUT;
                    let (mut maintenance_guard, maintenance_lock_poisoned) = match state.checkpoint_maintenance.lock() {
                        Ok(mut guard) => (guard.take(), false),
                        Err(poisoned) => (poisoned.into_inner().take(), true),
                    };
                    let maintenance_join = maintenance_guard.as_mut().map(|owner| {
                        owner.stop_and_join(database_shutdown_deadline.saturating_duration_since(std::time::Instant::now()))
                    });
                    let maintenance_join_succeeded = !maintenance_lock_poisoned && maintenance_join.as_ref()
                        .is_some_and(|result| result.as_ref().is_ok_and(|receipt| receipt.stop_requested && receipt.joined && receipt.owner_close_error.is_none()));
                    append_diagnostics_trace_row_with_ack(
                        &state.paths,
                        "database_maintenance_shutdown",
                        serde_json::json!({
                            "outcome": if maintenance_join_succeeded { "joined" } else { "join_failed" },
                            "runner_join_succeeded": runner_join_succeeded,
                            "owner_lock_poisoned": maintenance_lock_poisoned,
                            "receipt": maintenance_join.as_ref().and_then(|result| result.as_ref().ok()),
                            "error": maintenance_join.as_ref().and_then(|result| result.as_ref().err()).map(ToString::to_string),
                        }),
                        if maintenance_join_succeeded { "info" } else { "error" },
                        true,
                    );
                    drop(maintenance_guard);
                    if runner_join_succeeded && maintenance_join_succeeded {
                        let reuse_guard = state.connection_reuse.lock()
                            .unwrap_or_else(|p| p.into_inner()).take();
                        let before = state.database.snapshot();
                        let started = std::time::Instant::now();
                        let drain = state
                            .database
                            .shutdown_and_drain(database_shutdown_deadline.saturating_duration_since(std::time::Instant::now()));
                        append_diagnostics_trace_row_with_ack(
                            &state.paths,
                            "database_runtime_shutdown",
                            serde_json::json!({
                                "outcome": if drain.is_ok() { "drained" } else { "drain_failed" },
                                "elapsed_ms": started.elapsed().as_millis() as u64,
                                "writer_active_before": before.writer_active,
                                "waiting_writers_before": before.waiting_writers,
                                "active_readers_before": before.active_readers,
                                "connection_reuse": state.database.connection_reuse_proof(),
                                "error": drain.as_ref().err().map(ToString::to_string),
                            }),
                            if drain.is_ok() { "info" } else { "error" },
                            true,
                        );
                        drop(reuse_guard);
                    } else {
                        // A timed-out runner may still own or request database work. Do not drain
                        // underneath it; record the bounded failure while process exit remains the
                        // final containment boundary.
                        let snapshot = state.database.snapshot();
                        append_diagnostics_trace_row_with_ack(
                            &state.paths,
                            "database_runtime_shutdown",
                            serde_json::json!({
                                "outcome": if !runner_join_succeeded { "skipped_runner_not_joined" } else { "skipped_maintenance_not_joined" },
                                "elapsed_ms": 0,
                                "writer_active_before": snapshot.writer_active,
                                "waiting_writers_before": snapshot.waiting_writers,
                                "active_readers_before": snapshot.active_readers,
                                "connection_reuse": state.database.connection_reuse_proof(),
                                "error": "owned runner or maintenance owner did not join before the bounded shutdown deadline",
                            }),
                            "error",
                            true,
                        );
                    }
                    let _ = flush_diagnostics_trace_queue(&state.paths, Duration::from_secs(5));
                }
            }
        });
    }
}


#[cfg(test)]
mod wp0330_quiet_dub_admission_tests {
    use super::*;
    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test]
    fn fresh_safe_mode_refuses_quiet_admission_without_calling_original_enqueue() {
        let safe_mode = AtomicBool::new(false);
        let admitted = AtomicBool::new(false);
        safe_mode.store(true, Ordering::SeqCst); // Mode changed after earlier UI preflight.
        let result = quiet_dub_admission(true, &safe_mode, || {
            admitted.store(true, Ordering::SeqCst);
            Ok(())
        });
        assert!(result.unwrap_err().contains("Safe Mode"));
        assert!(!admitted.load(Ordering::SeqCst));
    }
    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test]
    fn original_operator_admission_and_quiet_allowed_mode_keep_original_result() {
        let safe_mode = AtomicBool::new(true);
        assert_eq!(quiet_dub_admission(false, &safe_mode, || Ok(23)), Ok(23));
        safe_mode.store(false, Ordering::SeqCst);
        assert_eq!(quiet_dub_admission(true, &safe_mode, || Ok(29)), Ok(29));
        assert_eq!(quiet_dub_admission(true, &safe_mode, || Err::<(), _>("original enqueue error".into())), Err("original enqueue error".into()));
    }
}
