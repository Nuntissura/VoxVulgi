//! Native UI preferences. Browser storage is read only by the sequential legacy importer.
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::{Path, PathBuf}, sync::{Arc, Condvar, Mutex}, time::{Duration, Instant}};
use tauri::{Emitter, Manager, State};

pub const MIGRATION_FLAG: &str = "--ui-preferences-migrate";
pub const MAX_KEYS: usize = 2048;
pub const MAX_KEY_BYTES: usize = 512;
pub const MAX_VALUE_BYTES: usize = 1024 * 1024;
pub const MAX_DOCUMENT_BYTES: usize = 8 * 1024 * 1024;
const FILE_NAME: &str = "ui_preferences_v1.json";
const EVENT: &str = "desktop-ui-preferences-changed";
const HELPER_LABEL: &str = "ui_preferences_migrate";
const ORIGIN: &str = "http://tauri.localhost";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Migration {
    pub status: String,
    pub origin: String,
    pub legacy_key_count: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub schema_version: u32,
    pub revision: u64,
    #[serde(deserialize_with = "unique_values")]
    pub values: BTreeMap<String, String>,
    pub migration: Migration,
}
fn unique_values<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<BTreeMap<String, String>, D::Error> {
    struct Unique;
    impl<'de> serde::de::Visitor<'de> for Unique {
        type Value = BTreeMap<String, String>;
        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result { formatter.write_str("unique UI preference keys and string values") }
        fn visit_map<M: serde::de::MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
            let mut values = BTreeMap::new();
            while let Some((key, value)) = map.next_entry::<String, String>()? {
                if values.insert(key, value).is_some() { return Err(serde::de::Error::custom("Duplicate UI preference key")); }
                if values.len() > MAX_KEYS { return Err(serde::de::Error::custom("UI preference key limit exceeded")); }
            }
            Ok(values)
        }
    }
    deserializer.deserialize_map(Unique)
}
#[derive(Clone, Debug, Serialize)]
pub struct WriteReceipt {
    pub persisted: bool,
    pub notification_delivered: bool,
    pub key: String,
    pub value: Option<String>,
    pub revision: u64,
    pub snapshot: Snapshot,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
enum ExpectedData { String(String), Null(()) }
impl ExpectedData {
    fn as_option(&self) -> Option<&str> { match self { Self::String(value) => Some(value), Self::Null(()) => None } }
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectedValue {
    value: ExpectedData,
    #[serde(default, deserialize_with = "expected_revision")]
    revision: Option<u64>,
}
fn expected_revision<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<u64>, D::Error> {
    let revision = u64::deserialize(deserializer)?;
    if revision > 9_007_199_254_740_991 { return Err(serde::de::Error::custom("UI preference expectation revision invalid")); }
    Ok(Some(revision))
}

fn validate_key(key: &str) -> Result<(), String> {
    if !key.starts_with("voxvulgi.") || key.len() <= "voxvulgi.".len()
        || key.len() > MAX_KEY_BYTES || key.chars().any(char::is_control) {
        return Err("Unsupported UI preference key".into());
    }
    Ok(())
}
fn validate(snapshot: &Snapshot) -> Result<(), String> {
    let imported = snapshot.migration.status == "complete" && snapshot.migration.origin == ORIGIN;
    let isolated = snapshot.migration.status == "isolated_new" && snapshot.migration.origin == "isolated" && snapshot.migration.legacy_key_count == 0;
    if snapshot.schema_version != 1 || (!imported && !isolated)
        || snapshot.revision > 9_007_199_254_740_991 || snapshot.values.len() > MAX_KEYS
        || snapshot.migration.legacy_key_count > MAX_KEYS {
        return Err("Invalid UI preference document".into());
    }
    for (key, value) in &snapshot.values {
        validate_key(key)?;
        if value.len() > MAX_VALUE_BYTES { return Err("UI preference value exceeds limit".into()); }
    }
    if serde_json::to_vec(snapshot).map_err(|_| "UI preference encoding failed")?.len() > MAX_DOCUMENT_BYTES {
        return Err("UI preference document exceeds limit".into());
    }
    Ok(())
}
fn ordinary(path: &Path) -> Result<(), String> {
    let metadata = std::fs::symlink_metadata(path).map_err(|_| "UI preference path unavailable")?;
    #[cfg(windows)]
    { use std::os::windows::fs::MetadataExt;
      if metadata.file_attributes() & 0x400 != 0 { return Err("UI preference reparse path refused".into()); } }
    if metadata.file_type().is_symlink() { return Err("UI preference symlink refused".into()); }
    Ok(())
}

fn bounded_identity_read(path: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    ordinary(path)?;
    let mut options = std::fs::OpenOptions::new(); options.read(true);
    #[cfg(windows)]
    { use std::os::windows::fs::OpenOptionsExt; options.custom_flags(0x00200000); }
    let file = options.open(path).map_err(|_| "UI preference identity unavailable")?;
    let metadata = file.metadata().map_err(|_| "UI preference identity unavailable")?;
    #[cfg(windows)]
    { use std::os::windows::fs::MetadataExt;
      if metadata.file_attributes() & 0x400 != 0 { return Err("UI preference identity reparse file refused".into()); } }
    if !metadata.is_file() { return Err("UI preference identity is not a file".into()); }
    let mut bytes = Vec::new();
    file.take(8193).read_to_end(&mut bytes).map_err(|_| "UI preference identity read failed")?;
    if bytes.len() > 8192 { return Err("UI preference identity exceeds limit".into()); }
    Ok(bytes)
}

#[derive(Default)]
struct Lifecycle { closing: bool, active: usize }
pub struct Store {
    root: PathBuf,
    config: PathBuf,
    serial: Mutex<()>,
    lifecycle: Mutex<Lifecycle>,
    idle: Condvar,
}
struct Admission(Arc<Store>);
impl Drop for Admission {
    fn drop(&mut self) {
        let mut state = self.0.lifecycle.lock().unwrap_or_else(|p| p.into_inner());
        state.active -= 1;
        self.0.idle.notify_all();
    }
}
impl Store {
    pub fn open(base: &Path) -> Result<Arc<Self>, String> {
        std::fs::create_dir_all(base).map_err(|_| "UI preference root unavailable")?;
        ordinary(base)?;
        let root = base.canonicalize().map_err(|_| "UI preference root unavailable")?;
        let config = root.join("config");
        if !config.exists() { std::fs::create_dir(&config).map_err(|_| "UI preference config unavailable")?; }
        ordinary(&config)?;
        Ok(Arc::new(Self { root, config, serial: Mutex::new(()), lifecycle: Mutex::new(Lifecycle::default()), idle: Condvar::new() }))
    }
    fn admit(self: &Arc<Self>) -> Result<Admission, String> {
        let mut state = self.lifecycle.lock().map_err(|_| "UI preference admission unavailable")?;
        if state.closing { return Err("UI preference admission closed".into()); }
        if state.active >= 64 { return Err("UI preference admission overloaded".into()); }
        state.active += 1;
        Ok(Admission(self.clone()))
    }
    fn guarded_path(&self) -> Result<PathBuf, String> {
        ordinary(&self.root)?; ordinary(&self.config)?;
        if self.config.canonicalize().map_err(|_| "UI preference config unavailable")? != self.root.join("config") {
            return Err("UI preference root changed".into());
        }
        let path = self.config.join(FILE_NAME);
        if std::fs::symlink_metadata(&path).is_ok() { ordinary(&path)?; }
        Ok(path)
    }
    fn read(&self) -> Result<Snapshot, String> {
        use std::io::Read;
        let path = self.guarded_path()?;
        let mut options = std::fs::OpenOptions::new(); options.read(true);
        #[cfg(windows)]
        { use std::os::windows::fs::OpenOptionsExt; options.custom_flags(0x00200000); }
        let file = options.open(path).map_err(|_| "UI preference snapshot unavailable; migration required")?;
        let metadata = file.metadata().map_err(|_| "UI preference snapshot unavailable")?;
        #[cfg(windows)]
        { use std::os::windows::fs::MetadataExt;
          if metadata.file_attributes() & 0x400 != 0 { return Err("UI preference opened reparse file refused".into()); } }
        if !metadata.is_file() {
            return Err("UI preference snapshot is not a file".into());
        }
        let mut bytes = Vec::new();
        file.take(MAX_DOCUMENT_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(|_| "UI preference snapshot read failed")?;
        if bytes.len() > MAX_DOCUMENT_BYTES { return Err("UI preference document exceeds limit".into()); }
        let snapshot: Snapshot = serde_json::from_slice(&bytes).map_err(|_| "UI preference snapshot is corrupt")?;
        validate(&snapshot)?;
        Ok(snapshot)
    }
    fn write(&self, snapshot: &Snapshot) -> Result<(), String> {
        self.write_authorized(snapshot, || Ok(()))
    }
    fn write_authorized(&self, snapshot: &Snapshot, authorize: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        validate(snapshot)?;
        let path = self.guarded_path()?;
        let text = serde_json::to_string(snapshot).map_err(|_| "UI preference encoding failed")?;
        authorize()?;
        voxvulgi_engine::persistence::atomic_write_text(&path, &text).map_err(|_| "UI preference durable write failed")?;
        if self.read()? != *snapshot { return Err("UI preference durable readback mismatch".into()); }
        Ok(())
    }
    pub fn snapshot(&self) -> Result<Snapshot, String> {
        let _serial = self.serial.lock().map_err(|_| "UI preference serialization unavailable")?;
        let _process = ProcessLock::acquire(&self.root, "write", Duration::from_secs(10))?;
        self.read()
    }
    fn normal_snapshot(&self) -> Result<Snapshot, String> {
        let snapshot = self.snapshot()?;
        if snapshot.migration.status != "complete" { return Err("Isolated UI preferences cannot initialize a production profile".into()); }
        Ok(snapshot)
    }
    fn set(&self, key: String, value: Option<String>) -> Result<WriteReceipt, String> {
        self.set_expected(key, value, None)
    }
    fn set_expected(&self, key: String, value: Option<String>, expected: Option<ExpectedValue>) -> Result<WriteReceipt, String> {
        validate_key(&key)?;
        if value.as_ref().is_some_and(|v| v.len() > MAX_VALUE_BYTES) { return Err("UI preference value exceeds limit".into()); }
        if expected.as_ref().and_then(|value| value.value.as_option()).is_some_and(|value| value.len() > MAX_VALUE_BYTES) { return Err("UI preference expectation exceeds limit".into()); }
        let _serial = self.serial.lock().map_err(|_| "UI preference serialization unavailable")?;
        let _process = ProcessLock::acquire(&self.root, "write", Duration::from_secs(10))?;
        let mut snapshot = self.read()?;
        if expected.as_ref().is_some_and(|expected| (snapshot.values.get(&key).map(String::as_str) != expected.value.as_option() || expected.revision.is_some_and(|revision| revision != snapshot.revision))) { return Err("UI preference compare-and-set mismatch".into()); }
        match &value { Some(value) => { snapshot.values.insert(key.clone(), value.clone()); }, None => { snapshot.values.remove(&key); } }
        snapshot.revision = snapshot.revision.checked_add(1).ok_or("UI preference revision exhausted")?;
        self.write(&snapshot)?;
        Ok(WriteReceipt { persisted: true, notification_delivered: false, key, value, revision: snapshot.revision, snapshot })
    }
    fn import(&self, values: BTreeMap<String, String>) -> Result<Snapshot, String> {
        self.import_authorized(values, || Ok(()))
    }
    fn import_authorized(&self, values: BTreeMap<String, String>, authorize: impl FnOnce() -> Result<(), String>) -> Result<Snapshot, String> {
        let _serial = self.serial.lock().map_err(|_| "UI preference serialization unavailable")?;
        let _process = ProcessLock::acquire(&self.root, "write", Duration::from_secs(10))?;
        let path = self.guarded_path()?;
        // Existing/corrupt documents are never replaced by migration or default values.
        if path.exists() { return Err("UI preferences already exist; migration refused".into()); }
        let snapshot = Snapshot { schema_version: 1, revision: 0,
            migration: Migration { status: "complete".into(), origin: ORIGIN.into(), legacy_key_count: values.len() }, values };
        self.write_authorized(&snapshot, authorize)?;
        Ok(snapshot)
    }
    fn initialize_isolated(&self) -> Result<(), String> {
        let _serial = self.serial.lock().map_err(|_| "UI preference serialization unavailable")?;
        let _process = ProcessLock::acquire(&self.root, "write", Duration::from_secs(10))?;
        if self.guarded_path()?.exists() { self.read()?; return Ok(()); }
        self.write(&Snapshot { schema_version: 1, revision: 0, values: BTreeMap::new(),
            migration: Migration { status: "isolated_new".into(), origin: "isolated".into(), legacy_key_count: 0 } })
    }
    pub fn close_and_drain(&self, timeout: Duration) -> Result<(), String> {
        let deadline = Instant::now() + timeout;
        let mut state = self.lifecycle.lock().map_err(|_| "UI preference drain unavailable")?;
        state.closing = true;
        while state.active != 0 {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() { return Err("UI preference writes remain unjoined".into()); }
            state = self.idle.wait_timeout(state, remaining).map_err(|_| "UI preference drain unavailable")?.0;
        }
        Ok(())
    }
}

#[cfg(windows)]
struct ProcessLock(windows_sys::Win32::Foundation::HANDLE);
#[cfg(windows)]
impl ProcessLock {
    fn acquire(root: &Path, kind: &str, wait: Duration) -> Result<Self, String> {
        use sha2::{Digest, Sha256};
        use windows_sys::Win32::{Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0}, System::Threading::{CreateMutexW, WaitForSingleObject}};
        let name = format!("Local\\VoxVulgiUiPreferences_{}_{}", kind, hex::encode(Sha256::digest(root.to_string_lossy().to_lowercase().as_bytes())));
        let wide = name.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, wide.as_ptr()) };
        if handle.is_null() { return Err("UI preference ownership unavailable".into()); }
        let result = unsafe { WaitForSingleObject(handle, wait.as_millis().min(u128::from(u32::MAX)) as u32) };
        if result != WAIT_OBJECT_0 && result != WAIT_ABANDONED {
            unsafe { windows_sys::Win32::Foundation::CloseHandle(handle); }
            return Err("UI preference ownership busy".into());
        }
        Ok(Self(handle))
    }
}
#[cfg(windows)]
impl Drop for ProcessLock {
    fn drop(&mut self) { unsafe { windows_sys::Win32::System::Threading::ReleaseMutex(self.0); windows_sys::Win32::Foundation::CloseHandle(self.0); } }
}
#[cfg(not(windows))]
struct ProcessLock;
#[cfg(not(windows))]
impl ProcessLock { fn acquire(_: &Path, _: &str, _: Duration) -> Result<Self, String> { Err("UI preference cross-process ownership requires Windows".into()) } }

#[tauri::command]
pub async fn desktop_ui_preferences_snapshot(store: State<'_, Arc<Store>>) -> Result<Snapshot, String> {
    let store = store.inner().clone(); let admission = store.admit()?;
    tauri::async_runtime::spawn_blocking(move || { let _admission = admission; store.snapshot() }).await.map_err(|_| "UI preference reader failed")?
}
#[tauri::command]
pub async fn desktop_ui_preferences_set(app: tauri::AppHandle, store: State<'_, Arc<Store>>, key: String, value: Option<String>, expected: Option<ExpectedValue>) -> Result<WriteReceipt, String> {
    let store = store.inner().clone(); let admission = store.admit()?;
    tauri::async_runtime::spawn_blocking(move || {
        let _admission = admission;
        let mut receipt = store.set_expected(key, value, expected)?;
        receipt.notification_delivered = app.emit(EVENT, &receipt.snapshot).is_ok();
        if !receipt.notification_delivered { eprintln!("UI preference commit verified; revision notification delivery failed"); }
        Ok(receipt)
    }).await.map_err(|_| "UI preference writer failed")?
}

fn now_ms() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis().min(u128::from(u64::MAX)) as u64 }
fn helper_caller(label: &str, actual_origin: &str, origin: &str, nonce: &str, expected: &str, alive: bool, now: u64, deadline: u64) -> Result<(), String> {
    if label != HELPER_LABEL || actual_origin != ORIGIN || origin != ORIGIN || nonce != expected || !alive || now >= deadline {
        return Err("Migration caller or ownership refused".into());
    }
    Ok(())
}
fn progress(store: &Store, phase: &str, reason: Option<&str>) -> Result<(), String> {
    store.guarded_path()?;
    voxvulgi_engine::persistence::atomic_write_text(&store.config.join("ui_preferences_migration_status.json"),
        &serde_json::json!({"phase":phase,"reason":reason,"helper_pid":std::process::id(),"at_ms":now_ms()}).to_string())
        .map_err(|_| "Migration progress write failed".into())
}

#[cfg(windows)]
struct Parent { handle: isize, pid: u32, created: u64 }
#[cfg(windows)]
impl Parent {
    fn open(pid: u32, expected: Option<u64>) -> Result<Self, String> {
        use windows_sys::Win32::{Foundation::{FILETIME, CloseHandle}, System::Threading::{OpenProcess, GetProcessTimes, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE}};
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, pid) };
        if handle.is_null() { return Err("Migration parent unavailable".into()); }
        let checked = (|| {
            let mut created: FILETIME = unsafe { std::mem::zeroed() };
            let mut exit = created; let mut kernel = created; let mut user = created;
            if unsafe { GetProcessTimes(handle, &mut created, &mut exit, &mut kernel, &mut user) } == 0 { return Err("Migration parent creation unavailable".to_string()); }
            let created = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
            if expected.is_some_and(|value| value != created) { return Err("Migration parent creation changed".into()); }
            let mut buffer = vec![0u16; 32768]; let mut length = buffer.len() as u32;
            if unsafe { QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut length) } == 0 { return Err("Migration parent image unavailable".into()); }
            let image = PathBuf::from(String::from_utf16(&buffer[..length as usize]).map_err(|_| "Migration parent image invalid")?).canonicalize().map_err(|_| "Migration parent image unavailable")?;
            if image != std::env::current_exe().map_err(|_| "Migration executable unavailable")?.canonicalize().map_err(|_| "Migration executable unavailable")? { return Err("Migration parent image mismatch".into()); }
            Ok(created)
        })();
        match checked { Ok(created) => Ok(Self { handle: handle as isize, pid, created }), Err(error) => { unsafe { CloseHandle(handle); } Err(error) } }
    }
    fn alive(&self) -> bool { unsafe { windows_sys::Win32::System::Threading::WaitForSingleObject(self.handle as _, 0) == windows_sys::Win32::Foundation::WAIT_TIMEOUT } }
}
#[cfg(windows)]
impl Drop for Parent { fn drop(&mut self) { unsafe { windows_sys::Win32::Foundation::CloseHandle(self.handle as _); } } }

#[cfg(windows)]
fn profile_inventory(local_data: &Path, allowed: &[u32], root: &Path, known: &mut BTreeMap<u32, u64>) -> Result<Vec<u32>, String> {
    let mut system = sysinfo::System::new();
    system.refresh_processes_specifics(sysinfo::ProcessesToUpdate::All, true,
        sysinfo::ProcessRefreshKind::nothing().with_cmd(sysinfo::UpdateKind::Always));
    if system.process(sysinfo::Pid::from_u32(std::process::id())).is_none() { return Err("Profile ownership inventory unavailable".into()); }
    let mut owned = allowed.iter().copied().collect::<std::collections::BTreeSet<_>>();
    for (&pid, &created) in known.iter() {
        if system.process(sysinfo::Pid::from_u32(pid)).is_some_and(|process| process.start_time() == created) { owned.insert(pid); }
    }
    loop {
        let previous = owned.len();
        for process in system.processes().values() {
            if process.parent().is_some_and(|pid| owned.contains(&pid.as_u32())) { owned.insert(process.pid().as_u32()); }
        }
        if owned.len() == previous { break; }
    }
    // A PID-bound bridge identifies old app versions as well as this executable.
    let sidecar = root.join("agent_bridge.json");
    if sidecar.exists() {
        let bytes = bounded_identity_read(&sidecar)?;
        let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| "Existing bridge identity invalid")?;
        let pid = value["pid"].as_u64().and_then(|v| u32::try_from(v).ok()).filter(|pid| *pid != 0).ok_or("Existing bridge PID invalid")?;
        if value["started_at_ms"].as_u64().is_none_or(|value| value == 0) { return Err("Existing bridge creation invalid".into()); }
        if !allowed.contains(&pid) && system.process(sysinfo::Pid::from_u32(pid)).is_some() { return Err("Another live profile app prevents UI preference migration".into()); }
    }
    let profile_dir = std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").map(PathBuf::from).unwrap_or_else(|| local_data.join("EBWebView"));
    if !profile_dir.is_absolute() { return Err("UI preference profile path is not absolute".into()); }
    let profile = profile_dir.to_string_lossy().replace('/', "\\").to_lowercase();
    for process in system.processes().values() {
        if owned.contains(&process.pid().as_u32()) { continue; }
        let same_profile = process.cmd().iter().any(|argument| {
            let argument = argument.to_string_lossy().replace('/', "\\").to_lowercase();
            argument.strip_prefix("--user-data-dir=").is_some_and(|value| value.trim_matches('"').trim_end_matches('\\') == profile.trim_end_matches('\\'))
        });
        if same_profile { return Err("Another live profile WebView prevents UI preference migration".into()); }
    }
    let mut remaining = Vec::new();
    for process in system.processes().values() {
        let pid = process.pid().as_u32();
        if owned.contains(&pid) && !allowed.contains(&pid) {
            known.insert(pid, process.start_time()); remaining.push(pid);
        }
    }
    remaining.sort_unstable();
    Ok(remaining)
}
#[cfg(windows)]
fn refuse_other_profile_app(local_data: &Path, allowed: &[u32], root: &Path) -> Result<(), String> {
    profile_inventory(local_data, allowed, root, &mut BTreeMap::new()).map(|_| ())
}

/// Keeps cross-process startup ownership on the setup thread until main creation completes.
pub struct MainWindowLease(Option<ProcessLock>);

#[cfg(windows)]
fn wait_helper_webviews(store: &Store, local_data: &Path, helper: &Parent, known: &mut BTreeMap<u32, u64>) -> Result<(), String> {
    let started = Instant::now(); let mut previous = None;
    loop {
        if helper.alive() { return Err("Migration helper host still running".into()); }
        // The held native process handle keeps the exited helper PID reserved.
        let remaining = profile_inventory(local_data, &[std::process::id(), helper.pid], &store.root, known)?;
        if remaining.is_empty() { return Ok(()); }
        if previous.as_ref() != Some(&remaining) {
            store.guarded_path()?;
            let status = serde_json::json!({"phase":"waiting_helper_webview_shutdown","helper_pid":helper.pid,"owned_remaining_pids":remaining,"at_ms":now_ms(),"wait_limit_ms":30000});
            voxvulgi_engine::persistence::atomic_write_text(&store.config.join("ui_preferences_migration_status.json"), &status.to_string()).map_err(|_| "Migration shutdown progress unavailable")?;
            previous = Some(remaining);
        }
        if started.elapsed() >= Duration::from_secs(30) { return Err("Migration helper WebView shutdown deadline exceeded; inspect waiting status".into()); }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Called while the parent has no WebView. No database/runtime initialization occurs here.
pub fn prepare(app: &tauri::App, base: &Path, headless: bool) -> Result<MainWindowLease, String> {
    let store = Store::open(base)?;
    if headless { store.initialize_isolated()?; app.manage(store); return Ok(MainWindowLease(None)); }
    #[cfg(not(windows))]
    { return Err("Legacy UI preference migration currently requires Windows".into()); }
    #[cfg(windows)]
    {
        let owner = ProcessLock::acquire(&store.root, "migration", Duration::ZERO)?;
        let path = store.guarded_path()?;
        let local_data = app.path().app_local_data_dir().map_err(|_| "UI preference profile unavailable")?;
        refuse_other_profile_app(&local_data, &[std::process::id()], &store.root)?;
        if path.exists() { store.normal_snapshot()?; app.manage(store); return Ok(MainWindowLease(Some(owner))); }
        let parent = Parent::open(std::process::id(), None)?;
        let nonce = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        let deadline = now_ms().checked_add(120_000).ok_or("Migration deadline invalid")?;
        use std::os::windows::process::CommandExt;
        let mut child = std::process::Command::new(std::env::current_exe().map_err(|_| "Migration executable unavailable")?)
            .args([MIGRATION_FLAG, &parent.pid.to_string(), &parent.created.to_string(), &nonce, &deadline.to_string()])
            .env_remove("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS")
            .env_remove("WEBVIEW2_WAIT_FOR_SCRIPT_DEBUGGER")
            .env_remove("WEBVIEW2_PIPE_FOR_SCRIPT_DEBUGGER")
            .creation_flags(0x08000000).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
            .spawn().map_err(|_| "UI preference migration helper failed to launch")?;
        let helper = Parent::open(child.id(), None)?;
        let mut known = BTreeMap::new();
        let status_path = store.config.join("ui_preferences_migration_status.json");
        let status = serde_json::json!({"phase":"exporting_legacy", "parent_pid":parent.pid,"helper_pid":child.id(),"started_at_ms":now_ms(),"deadline_ms":deadline});
        voxvulgi_engine::persistence::atomic_write_text(&status_path, &status.to_string()).map_err(|_| "Migration progress unavailable")?;
        loop {
            profile_inventory(&local_data, &[parent.pid, helper.pid], &store.root, &mut known)?;
            if let Some(status) = child.try_wait().map_err(|_| "Migration helper status unavailable")? {
                if !status.success() {
                    let details = serde_json::json!({"phase":"failed","reason":"helper_exit_nonzero","helper_pid":child.id(),"exit_code":status.code(),"finished_at_ms":now_ms()});
                    let existing = bounded_identity_read(&status_path).ok()
                        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
                    if existing.as_ref().is_none_or(|value| value["phase"] != "failed") {
                        let _ = voxvulgi_engine::persistence::atomic_write_text(&status_path, &details.to_string());
                    }
                    return Err("UI preference legacy export failed; original browser preferences retained; inspect migration status".into());
                }
                wait_helper_webviews(&store, &local_data, &helper, &mut known)?;
                store.normal_snapshot()?;
                voxvulgi_engine::persistence::atomic_write_text(&status_path, &serde_json::json!({"phase":"complete","helper_pid":child.id(),"finished_at_ms":now_ms()}).to_string()).map_err(|_| "Migration completion receipt unavailable")?;
                app.manage(store); return Ok(MainWindowLease(Some(owner)));
            }
            if now_ms() > deadline + 15_000 { return Err("UI preference migration deadline exceeded; helper shutdown requires inspection".into()); }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, Arc<Store>) {
        let dir = tempfile::tempdir().unwrap(); let store = Store::open(dir.path()).unwrap();
        (dir, store)
    }
    #[test]
    fn wp0340_ui_preferences_revision_guard_refuses_same_value_aba_without_write() {
        let (_dir, store) = fixture(); store.import(BTreeMap::new()).unwrap();
        let reset = store.set("voxvulgi.target".into(), Some("reset".into())).unwrap();
        store.set("voxvulgi.target".into(), Some("other".into())).unwrap();
        store.set("voxvulgi.target".into(), Some("reset".into())).unwrap();
        let before = store.snapshot().unwrap();
        let expected = serde_json::from_value::<ExpectedValue>(serde_json::json!({"value":"reset","revision":reset.revision})).unwrap();
        assert!(store.set_expected("voxvulgi.target".into(), None, Some(expected)).is_err());
        assert_eq!(store.snapshot().unwrap(), before);
        let expected = serde_json::from_value::<ExpectedValue>(serde_json::json!({"value":"reset","revision":before.revision})).unwrap();
        assert!(store.set_expected("voxvulgi.target".into(), None, Some(expected)).is_ok());
    }
    #[test]
    fn wp0340_ui_preferences_revision_wire_refuses_null_fraction_and_overflow() {
        for revision in [serde_json::Value::Null, serde_json::json!(true), serde_json::json!(-1), serde_json::json!(1.5), serde_json::json!(9007199254740992u64), serde_json::json!("1")] {
            assert!(serde_json::from_value::<ExpectedValue>(serde_json::json!({"value":null,"revision":revision})).is_err());
        }
        assert_eq!(serde_json::from_str::<ExpectedValue>(r#"{"value":null}"#).unwrap().revision, None);
        assert_eq!(serde_json::from_str::<ExpectedValue>(r#"{"value":null,"revision":0}"#).unwrap().revision, Some(0));
    }
    #[test]
    fn wp0340_ui_preferences_identity_reader_bounds_before_json_decode() {
        let (dir, _store) = fixture(); let path = dir.path().join("identity.json");
        std::fs::write(&path, vec![b' ';8192]).unwrap(); assert_eq!(bounded_identity_read(&path).unwrap().len(),8192);
        std::fs::write(&path, vec![b' ';8193]).unwrap(); assert!(bounded_identity_read(&path).is_err());
        assert!(bounded_identity_read(dir.path()).is_err());
    }
    #[test]
    fn wp0340_ui_preferences_preserve_unknown_empty_and_absent_values() {
        let (_dir, store) = fixture();
        let values = BTreeMap::from([("voxvulgi.unknown.raw".into(), "\u{0}[]💠".into()), ("voxvulgi.empty".into(), String::new())]);
        let imported = store.import(values.clone()).unwrap();
        assert_eq!(imported.values, values); assert_eq!(imported.revision, 0);
        assert_eq!(store.set("voxvulgi.new".into(), Some("1".into())).unwrap().revision, 1);
        let receipt = store.set("voxvulgi.new".into(), None).unwrap();
        assert_eq!(receipt.revision, 2); assert!(receipt.persisted); assert_eq!(receipt.snapshot.values, values);
    }
    #[test]
    fn wp0340_ui_preferences_concurrent_per_key_updates_merge() {
        let (_dir, store) = fixture(); store.import(BTreeMap::new()).unwrap();
        let workers = (0..12).map(|i| { let root = store.root.clone(); std::thread::spawn(move || Store::open(&root).unwrap().set(format!("voxvulgi.key{i}"), Some(i.to_string())).unwrap()) }).collect::<Vec<_>>();
        for worker in workers { worker.join().unwrap(); }
        let snapshot = store.snapshot().unwrap(); assert_eq!(snapshot.revision, 12); assert_eq!(snapshot.values.len(), 12);
        for i in 0..12 { assert_eq!(snapshot.values[&format!("voxvulgi.key{i}")], i.to_string()); }
    }
    #[test]
    fn wp0340_ui_preferences_invalid_mutations_leave_exact_document() {
        let (_dir, store) = fixture(); store.import(BTreeMap::new()).unwrap();
        let path = store.guarded_path().unwrap(); let before = std::fs::read(&path).unwrap();
        for (key, value) in [("other.key".into(), "x".into()), ("voxvulgi.".into(), "x".into()), ("voxvulgi.large".into(), "x".repeat(MAX_VALUE_BYTES + 1))] {
            assert!(store.set(key, Some(value)).is_err()); assert_eq!(std::fs::read(&path).unwrap(), before);
        }
    }
    #[test]
    fn wp0340_ui_preferences_corrupt_duplicate_and_unknown_schema_never_default() {
        let (_dir, store) = fixture();
        for text in ["not json", r#"{"schema_version":2,"revision":0,"values":{},"migration":{"status":"complete","origin":"http://tauri.localhost","legacy_key_count":0}}"#,
            r#"{"schema_version":1,"revision":0,"values":{"voxvulgi.x":"a","voxvulgi.x":"b"},"migration":{"status":"complete","origin":"http://tauri.localhost","legacy_key_count":1}}"#] {
            let path = store.guarded_path().unwrap(); std::fs::write(&path, text).unwrap();
            assert!(store.snapshot().is_err()); assert!(store.import(BTreeMap::new()).is_err()); assert_eq!(std::fs::read_to_string(path).unwrap(), text);
        }
    }
    #[test]
    fn wp0340_ui_preferences_migration_and_marker_are_one_commit() {
        let (_dir, store) = fixture(); assert!(store.snapshot().is_err()); assert!(!store.guarded_path().unwrap().exists());
        assert!(store.import(BTreeMap::from([("foreign".into(), String::new())])).is_err());
        assert!(!store.guarded_path().unwrap().exists());
        assert!(store.import_authorized(BTreeMap::new(), || Err("expired parent".into())).is_err());
        assert!(!store.guarded_path().unwrap().exists());
        let first = store.import(BTreeMap::from([("voxvulgi.original".into(), "kept".into())])).unwrap();
        assert!(store.import(BTreeMap::new()).is_err()); assert_eq!(store.snapshot().unwrap(), first);
    }
    #[test]
    fn wp0340_ui_preferences_isolated_initialization_is_not_legacy_import() {
        let (_dir, store) = fixture(); store.initialize_isolated().unwrap();
        let first = store.snapshot().unwrap(); assert_eq!(first.migration.status, "isolated_new"); assert_eq!(first.migration.origin, "isolated");
        store.set("voxvulgi.keep".into(), Some(String::new())).unwrap(); store.initialize_isolated().unwrap();
        assert_eq!(store.snapshot().unwrap().values["voxvulgi.keep"], "");
        assert!(store.normal_snapshot().is_err());
    }
    #[test]
    fn wp0340_ui_preferences_shutdown_rejects_new_and_joins_admitted_work() {
        let (_dir, store) = fixture(); store.import(BTreeMap::new()).unwrap();
        let admission = store.admit().unwrap();
        assert!(store.close_and_drain(Duration::ZERO).is_err()); assert!(store.admit().is_err());
        store.set("voxvulgi.admitted".into(), Some("retained".into())).unwrap(); drop(admission);
        store.close_and_drain(Duration::from_secs(1)).unwrap(); assert_eq!(store.snapshot().unwrap().values["voxvulgi.admitted"], "retained");
    }
    #[test]
    fn wp0340_ui_preferences_helper_identity_and_deadline_are_required() {
        assert!(helper_caller(HELPER_LABEL, ORIGIN, ORIGIN, "token", "token", true, 10, 11).is_ok());
        for (label, actual, origin, nonce, alive, now) in [
            ("main", ORIGIN, ORIGIN, "token", true, 10),
            (HELPER_LABEL, "http://foreign", ORIGIN, "token", true, 10),
            (HELPER_LABEL, ORIGIN, "http://foreign", "token", true, 10),
            (HELPER_LABEL, ORIGIN, ORIGIN, "other", true, 10),
            (HELPER_LABEL, ORIGIN, ORIGIN, "token", false, 10),
            (HELPER_LABEL, ORIGIN, ORIGIN, "token", true, 11),
        ] { assert!(helper_caller(label, actual, origin, nonce, "token", alive, now, 11).is_err()); }
    }
    #[test]
    fn wp0340_ui_preferences_total_bytes_and_revision_are_checked_before_write() {
        let (_dir, store) = fixture();
        assert!(store.import((0..9).map(|i| (format!("voxvulgi.large{i}"), "x".repeat(MAX_VALUE_BYTES))).collect()).is_err());
        assert!(!store.guarded_path().unwrap().exists());
        let mut snapshot = store.import(BTreeMap::new()).unwrap(); snapshot.revision = 9_007_199_254_740_991;
        store.write(&snapshot).unwrap(); assert!(store.set("voxvulgi.new".into(), Some("x".into())).is_err());
        assert_eq!(store.snapshot().unwrap(), snapshot);
    }
    #[test]
    fn wp0340_ui_preferences_malformed_bridge_never_proves_profile_unowned() {
        let (dir, _store) = fixture();
        std::fs::write(dir.path().join("agent_bridge.json"), r#"{"pid":"invalid"}"#).unwrap();
        assert_eq!(refuse_other_profile_app(dir.path(), &[std::process::id()], dir.path()).unwrap_err(), "Existing bridge PID invalid");
    }
    #[test]
    fn wp0340_ui_preferences_cas_distinguishes_absent_empty_and_concurrent_winner() {
        let (_dir, store) = fixture(); store.import(BTreeMap::new()).unwrap();
        let expected = |value: serde_json::Value| Some(serde_json::from_value::<ExpectedValue>(serde_json::json!({"value":value})).unwrap());
        let empty = store.set_expected("voxvulgi.target".into(), Some(String::new()), expected(serde_json::Value::Null)).unwrap();
        assert_eq!(empty.snapshot.values["voxvulgi.target"], "");
        let before = std::fs::read(store.guarded_path().unwrap()).unwrap();
        assert!(store.set_expected("voxvulgi.target".into(), Some("wrong".into()), expected(serde_json::Value::Null)).is_err());
        assert_eq!(std::fs::read(store.guarded_path().unwrap()).unwrap(), before);
        store.set_expected("voxvulgi.target".into(), Some("reset".into()), expected(serde_json::json!(""))).unwrap();
        store.set("voxvulgi.target".into(), Some("concurrent winner".into())).unwrap();
        let winner = store.snapshot().unwrap();
        assert!(store.set_expected("voxvulgi.target".into(), Some("prior".into()), expected(serde_json::json!("reset"))).is_err());
        assert_eq!(store.snapshot().unwrap(), winner);
        let removed = store.set_expected("voxvulgi.target".into(), None, expected(serde_json::json!("concurrent winner"))).unwrap();
        assert!(!removed.snapshot.values.contains_key("voxvulgi.target"));
    }
    #[test]
    fn wp0340_ui_preferences_cas_malformed_expectation_never_becomes_absence() {
        for text in [r#"{}"#,r#"{"value":false}"#,r#"{"value":0}"#,r#"{"value":[]}"#,r#"{"value":null,"extra":1}"#] {
            assert!(serde_json::from_str::<ExpectedValue>(text).is_err(), "{text}");
        }
        assert!(serde_json::from_str::<ExpectedValue>(r#"{"value":null}"#).unwrap().value.as_option().is_none());
        assert_eq!(serde_json::from_str::<ExpectedValue>(r#"{"value":""}"#).unwrap().value.as_option(), Some(""));
    }
}

#[cfg(windows)]
struct HelperState { store: Arc<Store>, parent: Parent, local_data: PathBuf, nonce: String, deadline: u64, consumed: Mutex<bool> }
#[cfg(windows)]
#[tauri::command]
async fn desktop_ui_preferences_migration_commit(app: tauri::AppHandle, window: tauri::WebviewWindow, gate: State<'_, Arc<HelperState>>, nonce: String, origin: String, values: BTreeMap<String, String>) -> Result<Snapshot, String> {
    let gate = gate.inner().clone();
    helper_caller(window.label(), &window.url().map_err(|_| "Migration origin unavailable")?.origin().ascii_serialization(), &origin, &nonce, &gate.nonce, gate.parent.alive(), now_ms(), gate.deadline)?;
    let admission = gate.store.admit()?;
    {
        let mut consumed = gate.consumed.lock().map_err(|_| "Migration admission unavailable")?;
        if *consumed { return Err("Migration operation already admitted".into()); }
        *consumed = true;
    }
    let result = tauri::async_runtime::spawn_blocking(move || {
        let _admission = admission;
        let result = gate.store.import_authorized(values, || {
            refuse_other_profile_app(&gate.local_data, &[gate.parent.pid, std::process::id()], &gate.store.root)?;
            if !gate.parent.alive() || now_ms() >= gate.deadline { return Err("Migration ownership expired before commit".into()); }
            Ok(())
        });
        let _ = progress(&gate.store, if result.is_ok() { "complete" } else { "failed" }, if result.is_ok() { None } else { Some("commit_failed") });
        result
    }).await.map_err(|_| "Migration worker failed")?;
    // Exit only after a durable, independently reopened snapshot; the helper has no normal shutdown callback.
    app.exit(if result.is_ok() { 0 } else { 1 });
    result
}

#[cfg(windows)]
#[tauri::command]
async fn desktop_ui_preferences_migration_failed(app: tauri::AppHandle, window: tauri::WebviewWindow, gate: State<'_, Arc<HelperState>>, nonce: String, reason: String) -> Result<(), String> {
    let gate = gate.inner().clone();
    helper_caller(window.label(), &window.url().map_err(|_| "Migration origin unavailable")?.origin().ascii_serialization(), ORIGIN, &nonce, &gate.nonce, gate.parent.alive(), now_ms(), gate.deadline)?;
    if !["storage_unavailable", "unstable_snapshot", "bounds_exceeded", "unexpected_origin", "export_failed"].contains(&reason.as_str()) { return Err("Unsupported migration failure category".into()); }
    tauri::async_runtime::spawn_blocking(move || {
        let mut consumed = gate.consumed.lock().map_err(|_| "Migration admission unavailable")?;
        if *consumed || !gate.parent.alive() || now_ms() >= gate.deadline { return Err("Migration ownership expired".into()); }
        *consumed = true; progress(&gate.store, "failed", Some(&reason))
    }).await.map_err(|_| "Migration failure receipt worker failed")??;
    app.exit(1); Ok(())
}

pub fn run_helper(args: &[String]) -> Result<(), String> {
    #[cfg(not(windows))]
    { let _ = args; Err("UI preference migration helper requires Windows".into()) }
    #[cfg(windows)]
    {
        if args.len() != 6 || args[1] != MIGRATION_FLAG { return Err("Invalid migration-only arguments".into()); }
        let pid = args[2].parse::<u32>().map_err(|_| "Invalid migration parent")?;
        let created = args[3].parse::<u64>().map_err(|_| "Invalid migration parent creation")?;
        let nonce = args[4].clone(); let deadline = args[5].parse::<u64>().map_err(|_| "Invalid migration deadline")?;
        if nonce.len() != 64 || !nonce.bytes().all(|v| v.is_ascii_hexdigit()) || deadline <= now_ms() || deadline > now_ms() + 120_000 { return Err("Invalid migration ownership".into()); }
        let parent = Parent::open(pid, Some(created))?;
        if !parent.alive() { return Err("Migration parent exited".into()); }
        let mut processes = sysinfo::System::new();
        let own_pid = sysinfo::Pid::from_u32(std::process::id());
        processes.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[own_pid]), true);
        if processes.process(own_pid).and_then(|process| process.parent()) != Some(sysinfo::Pid::from_u32(pid)) {
            return Err("Migration native parent mismatch".into());
        }
        let mut context = tauri::generate_context!();
        let mut original = context.config().app.windows.first().cloned().ok_or("Migration window configuration missing")?;
        for window in &mut context.config_mut().app.windows { window.create = false; }
        original.label = HELPER_LABEL.into(); original.visible = false; original.focus = false; original.create = false;
        tauri::Builder::default().setup(move |app| {
            let store = Store::open(&app.path().app_data_dir()?).map_err(std::io::Error::other)?;
            refuse_other_profile_app(&app.path().app_local_data_dir()?, &[pid, std::process::id()], &store.root).map_err(std::io::Error::other)?;
            let state = Arc::new(HelperState { store, parent, local_data: app.path().app_local_data_dir()?, nonce, deadline, consumed: Mutex::new(false) });
            app.manage(state.clone());
            let injected = format!("Object.defineProperty(window,'__VOXVULGI_UI_PREFERENCES_MIGRATION__',{{value:{},writable:false,configurable:false}});", serde_json::json!({"nonce":state.nonce,"origin":ORIGIN}));
            tauri::WebviewWindowBuilder::from_config(app, &original)?.initialization_script(injected).on_navigation(|url| url.origin().ascii_serialization() == ORIGIN).build()?;
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                while state.parent.alive() && now_ms() < state.deadline { std::thread::sleep(Duration::from_millis(100)); }
                let _ = progress(&state.store, "failed", Some("parent_exited_or_deadline"));
                let _ = state.store.close_and_drain(Duration::from_secs(10));
                handle.exit(1);
            });
            Ok(())
        }).invoke_handler(tauri::generate_handler![desktop_ui_preferences_migration_commit, desktop_ui_preferences_migration_failed])
            .build(context).map_err(|_| "Migration helper construction failed")?.run(|app, event| {
                if matches!(event, tauri::RunEvent::Exit) {
                    if let Some(gate) = app.try_state::<Arc<HelperState>>() {
                        if let Err(error) = gate.store.close_and_drain(Duration::from_secs(30)) {
                            eprintln!("Migration preference work remains unjoined: {error}");
                        }
                    }
                }
            });
        Ok(())
    }
}
