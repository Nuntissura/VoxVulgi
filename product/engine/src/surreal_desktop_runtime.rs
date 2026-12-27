use std::{
    env, fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpStream},
    os::windows::{fs::{MetadataExt, OpenOptionsExt}, io::{AsRawHandle, OwnedHandle}},
    path::{Component, Path, PathBuf, Prefix},
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use windows_sys::Win32::Storage::FileSystem::{
    GetDriveTypeW, GetFileInformationByHandle, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE,
};

use crate::{cmd, surreal_trial::{SurrealTrial, VerifiedMigration}};
pub use crate::surreal_desktop_bootstrap::NativeProfileSeed;

mod native_profile;
mod windows;
use windows::{OwnedServer, peer_is_owned, owned_loopback_port};

const PIN_SHA256: &str = "150cf2138b0064dc85825b443e5a87d3bf9338a0e085d01fe09a00466576d595";
const HELPER_ARG: &str = "--surreal-desktop-shutdown-helper";
const START_TIMEOUT: Duration = Duration::from_secs(45);
// Creating a datastore takes far longer than opening one: 10 to 40 s were measured on a busy
// machine before the new server answered its first request.
const NEW_STORE_START_TIMEOUT: Duration = Duration::from_secs(180);
const SHUTDOWN_SIGNAL_TIMEOUT: Duration = Duration::from_secs(30);
// A verified library copy can still have compaction pending when the last window closes.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Deserialize)]
struct Credentials {
    user: String,
    password: String,
    nonce: String,
}

#[derive(Deserialize)]
struct SnapshotReceipt {
    snapshot_sha256: String,
    schema_version: u64,
    table_count: u64,
    rows: u64,
    integrity_check: String,
    foreign_key_violations: u64,
}

#[derive(Deserialize)]
struct Activation {
    format_version: u64,
    status: String,
    /// SHA-256 of the retained SQLite snapshot, or of the native bootstrap content when
    /// `origin` names the native bootstrap.
    snapshot_sha256: String,
    #[serde(default)]
    origin: Option<String>,
}

impl Activation {
    /// A profile created by the native bootstrap never held SQLite, so it has no retained
    /// backup and no snapshot receipt.
    fn native(&self) -> Result<bool, String> {
        match self.origin.as_deref() {
            None => Ok(false),
            Some(crate::surreal_desktop_bootstrap::ORIGIN) => Ok(true),
            Some(_) => Err("Copied SurrealDB activation has an unsupported origin".into()),
        }
    }
}

pub struct DesktopSurrealRuntime {
    process: OwnedServer,
    store: SurrealTrial,
    migration: VerifiedMigration,
    _profile_lock: fs::File,
}

impl DesktopSurrealRuntime {
    /// Starts an already migrated, isolated Windows profile. Drain workers before shutdown.
    pub fn start(profile: &Path, cli: &Path) -> Result<Self, String> {
        let profile = local_profile(profile)?;
        require_native_profile(&profile)?;
        let lock = lock_profile(&profile)?;
        let (cli, pinned) = pinned_cli(cli)?;
        let native = match read_activation(&profile.join("surreal_activation.json"))? {
            Some(activation) => activation.native()?,
            None => false,
        };
        Self::start_verified(&profile, &cli, pinned, lock, native)
    }

    /// Migrates an explicitly isolated copy before exposing a native store to the desktop.
    /// The migration must finish and shut down its staged server before returning.
    pub fn start_with_migration(
        profile: &Path,
        cli: &Path,
        migrate: impl FnOnce(&Path, &Path) -> Result<(), String>,
    ) -> Result<Self, String> {
        Self::start_migrating(local_profile(profile)?, cli, false, None::<fn() -> Result<NativeProfileSeed, String>>, migrate)
    }

    /// The desktop supplies its canonical AppData directory. A profile that never held a
    /// database is created natively from `native_seed` and no SQLite file is created or read.
    /// Any other profile is migrated; the SQLite file leases are retained during migration so
    /// an older writable connection cannot race the backup.
    pub fn start_installed_with_migration(
        profile: &Path,
        cli: &Path,
        native_seed: impl FnOnce() -> Result<NativeProfileSeed, String>,
        migrate: impl FnOnce(&Path, &Path) -> Result<(), String>,
    ) -> Result<Self, String> {
        Self::start_migrating(fixed_profile(profile)?, cli, true, Some(native_seed), migrate)
    }

    fn start_migrating(
        profile: PathBuf,
        cli: &Path,
        installed: bool,
        native_seed: Option<impl FnOnce() -> Result<NativeProfileSeed, String>>,
        migrate: impl FnOnce(&Path, &Path) -> Result<(), String>,
    ) -> Result<Self, String> {
        let lock = lock_profile(&profile)?;
        require_absent(
            &profile.join("surreal_trial_endpoint.json"),
            "An owned SurrealDB profile cannot use an external endpoint",
        )?;
        let marker = profile.join("surreal_activation.json");
        let initial = match fs::symlink_metadata(&marker) {
            Ok(_) => false,
            Err(error) if error.kind() == io::ErrorKind::NotFound => true,
            Err(_) => return Err("Could not inspect copied SurrealDB activation".into()),
        };
        let (cli, pinned) = pinned_cli(cli)?;
        if initial {
            match native_seed {
                Some(seed) if native_profile::pending(&profile)? => {
                    native_profile::create(&profile, &cli, &seed()?)?;
                }
                _ => {
                    let _leases = sqlite_precursor_for_migration(&profile, installed)?;
                    migrate(&profile, &cli)?;
                }
            }
        }
        require_native_profile(&profile)?;
        let activation = read_activation(&marker)?.ok_or("Missing or linked isolated SurrealDB configuration")?;
        if activation.format_version != 1 || activation.status != "ready"
            || activation.snapshot_sha256.len() != 64 || !is_hex(&activation.snapshot_sha256)
        {
            return Err("Copied SurrealDB activation is incomplete".into());
        }
        let native = activation.native()?;
        if native {
            native_profile::discard_stage(&profile);
        } else if initial {
            verify_retained_backup(&profile, &activation.snapshot_sha256)?;
        }
        let runtime = Self::start_verified(&profile, &cli, pinned, lock, native)?;
        if !runtime.migration.source_sha256.eq_ignore_ascii_case(&activation.snapshot_sha256) {
            return Err("Copied SurrealDB activation does not match the native migration".into());
        }
        let _phase = runtime.store.startup_phase("queue flags");
        let flags = runtime.store.query(
            "RETURN [meta:jobs_queue_paused.value, meta:surreal_desktop_dispatch_allowed.value,
                meta:surreal_desktop_queue_initialized.value];",
            json!({}),
        )?;
        verify_activation_queue_flags(&flags, initial)?;
        Ok(runtime)
    }

    fn start_verified(
        profile: &Path, cli: &Path, pinned: fs::File, lock: fs::File, native: bool,
    ) -> Result<Self, String> {
        let storage = require_owned_dir(&profile.join("surrealkv"))?;
        require_owned_dir(&storage.join("manifest"))?;
        verify_storage_tree(&storage).map_err(|_| "SurrealDB storage contains an unsupported link or entry")?;
        let temporary = profile.join("surreal_temporary");
        match fs::create_dir(&temporary) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err("Could not create isolated SurrealDB temporary directory".into()),
        }
        let temporary = require_owned_dir(&temporary)?;
        verify_storage_tree(&temporary).map_err(|_| "SurrealDB temporary directory contains an unsupported link or entry")?;
        let credentials = read_credentials(profile)?;
        let receipt: Option<SnapshotReceipt> = if native {
            None
        } else {
            let receipt: SnapshotReceipt = read_config(&profile.join("snapshot_receipt.json"), 65_536)?;
            if receipt.snapshot_sha256.len() != 64 || !is_hex(&receipt.snapshot_sha256)
                || receipt.schema_version == 0 || receipt.table_count == 0 || receipt.rows == 0
                || receipt.integrity_check != "ok" || receipt.foreign_key_violations != 0
            {
                return Err("Invalid isolated SQLite snapshot receipt".into());
            }
            Some(receipt)
        };
        let process = OwnedServer::start(cli, profile)
            .map_err(|error| format!("Could not start isolated SurrealDB: {error}"))?;
        drop(pinned);
        let nonce = credentials.nonce.clone();
        let authentication = sign_in_owned(&process, credentials, START_TIMEOUT)?;
        let store = SurrealTrial::connect_owned(Arc::new(authentication), nonce)?;
        let _phase = store.startup_phase("migration verification");
        let migration = store.verified_migration()?;
        match receipt {
            Some(receipt) => {
                if !migration.source_sha256.eq_ignore_ascii_case(&receipt.snapshot_sha256)
                    || migration.user_version != receipt.schema_version
                    || migration.table_count != receipt.table_count || migration.row_count != receipt.rows
                {
                    return Err("SurrealDB migration does not match the isolated snapshot receipt".into());
                }
            }
            // The store itself must agree that it never came from SQLite; otherwise a migrated
            // profile could skip receipt verification by editing the activation file.
            None => crate::surreal_desktop_bootstrap::require_native_origin(&store)?,
        }
        Ok(Self { process, store, migration, _profile_lock: lock })
    }

    pub fn store(&self) -> &SurrealTrial {
        &self.store
    }

    pub fn migration(&self) -> &VerifiedMigration {
        &self.migration
    }

    pub fn shutdown(&mut self) -> Result<(), String> {
        self.process.shutdown()
    }
}

/// Dispatch in the current executable before any normal desktop initialization.
pub fn run_surreal_shutdown_helper(args: &[String]) -> Option<i32> {
    if args.first().is_none_or(|arg| arg != HELPER_ARG) {
        return None;
    }
    let ok = args.len() == 3 && args[1].parse::<u32>().ok()
        .is_some_and(|pid| windows::signal_owned_sibling(pid, Path::new(&args[2])).is_ok());
    Some(if ok { 0 } else { 1 })
}

fn is_hex(value: &str) -> bool {
    value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn local_profile(profile: &Path) -> Result<PathBuf, String> {
    let profile = fixed_profile(profile)?;
    for variable in ["APPDATA", "LOCALAPPDATA"] {
        let data = env::var_os(variable).ok_or("Could not identify installed application data")?;
        let data = PathBuf::from(data).canonicalize()
            .map_err(|_| "Could not verify installed application data")?;
        let installed = data.join("com.voxvulgi.voxvulgi");
        let installed = match installed.canonicalize() {
            Ok(path) => path,
            Err(error) if error.kind() == io::ErrorKind::NotFound => installed,
            Err(_) => return Err("Could not verify installed application data".into()),
        };
        let candidate = profile.to_string_lossy().to_lowercase();
        let protected = installed.to_string_lossy().to_lowercase();
        let candidate = Path::new(&candidate);
        let protected = Path::new(&protected);
        if candidate.starts_with(protected) || protected.starts_with(candidate) {
            return Err("SurrealDB profile overlaps installed application data".into());
        }
    }
    Ok(profile)
}

fn fixed_profile(profile: &Path) -> Result<PathBuf, String> {
    if !profile.is_absolute() {
        return Err("An absolute SurrealDB profile path is required".into());
    }
    let profile = require_owned_dir(profile)?;
    let Some(Component::Prefix(prefix)) = profile.components().next() else {
        return Err("SurrealDB profile must be on a local fixed drive".into());
    };
    let drive = match prefix.kind() {
        Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => drive,
        _ => return Err("SurrealDB profile must be on a local fixed drive".into()),
    };
    let drive_root = [u16::from(drive), u16::from(b':'), u16::from(b'\\'), 0];
    // DRIVE_FIXED
    if unsafe { GetDriveTypeW(drive_root.as_ptr()) } != 3 {
        return Err("SurrealDB profile must be on a local fixed drive".into());
    }
    Ok(profile)
}

fn require_owned_dir(path: &Path) -> Result<PathBuf, String> {
    let entry = fs::symlink_metadata(path).map_err(|_| "Missing isolated SurrealDB directory")?;
    if !entry.is_dir() || entry.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err("Isolated SurrealDB directory cannot be a link".into());
    }
    path.canonicalize().map_err(|_| "Could not resolve isolated SurrealDB directory".into())
}

fn require_absent(path: &Path, reason: &str) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => Err(reason.into()),
    }
}

fn require_native_profile(profile: &Path) -> Result<(), String> {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        require_absent(&profile.join(format!("db/app.sqlite{suffix}")), "SurrealDB profile still contains active SQLite files")?;
    }
    require_absent(&profile.join("surreal_trial_endpoint.json"), "An owned SurrealDB profile cannot use an external endpoint")
}

fn lock_profile(profile: &Path) -> Result<fs::File, String> {
    let lock = fs::OpenOptions::new().read(true).write(true).create(true).truncate(false)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(profile.join("surreal_runtime.lock"))
        .map_err(|_| "Could not open isolated SurrealDB runtime lock")?;
    require_unlinked_file(&lock).map_err(|_| "Invalid isolated SurrealDB runtime lock")?;
    lock.try_lock().map_err(|_| "The copied SurrealDB profile is already owned")?;
    Ok(lock)
}

/// The SQLite schema version the one-way migrator converts (`SQLITE_SCHEMA_VERSION` in
/// `voxvulgi_surreal_full_transfer.py`). VoxVulgi 0.1.207 is the last version that brings an
/// older data folder up to it.
const MIGRATABLE_SQLITE_SCHEMA: u32 = 68;
const LAST_SQLITE_VOXVULGI_VERSION: &str = "0.1.207";

/// What the operator is told when a data folder is too old to convert (WP-0354).
pub fn older_profile_message(schema_version: u32) -> String {
    format!(
        "This VoxVulgi data folder was last used by an older VoxVulgi version (database schema \
         {schema_version}; schema {MIGRATABLE_SQLITE_SCHEMA} is needed). Open it once with VoxVulgi \
         {LAST_SQLITE_VOXVULGI_VERSION}, close it, then start this version again. No data was changed."
    )
}

/// `user_version` from the 100-byte SQLite file header (big-endian at offset 60), read without a
/// SQLite library. `None` when the file does not start with the SQLite header.
fn sqlite_header_user_version(file: &fs::File) -> io::Result<Option<u32>> {
    use std::os::windows::fs::FileExt;
    let mut header = [0u8; 100];
    let mut filled = 0;
    while filled < header.len() {
        match file.seek_read(&mut header[filled..], filled as u64)? {
            0 => return Ok(None),
            read => filled += read,
        }
    }
    if &header[..16] != b"SQLite format 3\0" {
        return Ok(None);
    }
    Ok(Some(u32::from_be_bytes([header[60], header[61], header[62], header[63]])))
}

/// Refuses a database the migrator cannot convert before anything is staged or copied, so the
/// data folder stays exactly as the older VoxVulgi left it. A file without the SQLite header is
/// left to the migrator and its own checks. With an unfinished write-ahead log the header can be
/// behind the real version; opening and closing the folder in the older VoxVulgi settles that too.
fn require_migratable_sqlite_schema(source: &fs::File) -> Result<(), String> {
    match sqlite_header_user_version(source).map_err(|_| "Could not read the SQLite database header")? {
        Some(version) if version < MIGRATABLE_SQLITE_SCHEMA => Err(older_profile_message(version)),
        Some(version) if version > MIGRATABLE_SQLITE_SCHEMA => Err(format!(
            "This VoxVulgi data folder has database schema {version}, which is newer than schema \
             {MIGRATABLE_SQLITE_SCHEMA}, the only one this version can convert. No data was changed."
        )),
        _ => Ok(()),
    }
}

/// The SQLite source of a migration: leased for an installed profile, verified for a copy, and in
/// both cases checked for a schema the migrator converts.
fn sqlite_precursor_for_migration(profile: &Path, installed: bool) -> Result<Vec<fs::File>, String> {
    if installed {
        let leases = lease_sqlite_precursor(profile)?;
        // The first lease is the database file itself; its sidecars follow.
        require_migratable_sqlite_schema(&leases[0])?;
        Ok(leases)
    } else {
        verify_sqlite_precursor(profile)?;
        Ok(Vec::new())
    }
}

fn verify_sqlite_precursor(profile: &Path) -> Result<(), String> {
    let database = require_owned_dir(&profile.join("db"))?;
    for sidecar in ["app.sqlite-wal", "app.sqlite-shm", "app.sqlite-journal"] {
        require_absent(&database.join(sidecar), "The copied SQLite source has an active sidecar")?;
    }
    let source = database.join("app.sqlite");
    let file = match fs::symlink_metadata(&source) {
        Ok(_) => open_unlinked_file(&source, FILE_SHARE_READ).map_err(|_| "Invalid copied SQLite source")?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let backup = require_owned_dir(&profile.join("sqlite_backup"))?;
            open_unlinked_file(&backup.join("legacy_app.sqlite"), FILE_SHARE_READ)
                .map_err(|_| "Missing copied SQLite source and retained legacy database")?
        }
        Err(_) => return Err("Could not inspect copied SQLite source".into()),
    };
    require_migratable_sqlite_schema(&file)
}

fn lease_sqlite_precursor(profile: &Path) -> Result<Vec<fs::File>, String> {
    let active = require_owned_dir(&profile.join("db"))?.join("app.sqlite");
    let backup = profile.join("sqlite_backup");
    let archived = match fs::symlink_metadata(&backup) {
        Ok(_) => Some(require_owned_dir(&backup)?.join("legacy_app.sqlite")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(_) => return Err("Could not inspect the retained SQLite directory".into()),
    };
    let mut leases = Vec::new();
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut found = false;
        for base in std::iter::once(&active).chain(archived.as_ref()) {
            let path = base.with_file_name(format!("{}{suffix}", base.file_name().unwrap().to_string_lossy()));
            match open_unlinked_file(&path, FILE_SHARE_READ | FILE_SHARE_DELETE) {
                Ok(file) if !found => { leases.push(file); found = true; }
                Ok(_) => return Err("SQLite migration found both active and archived copies of a source file".into()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(_) => return Err("SQLite is in use or its migration files are invalid. Close the previous VoxVulgi before opening the update.".into()),
            }
        }
        if suffix.is_empty() && !found {
            return Err("Missing the SQLite database required for migration".into());
        }
    }
    Ok(leases)
}

fn verify_retained_backup(profile: &Path, expected_sha256: &str) -> Result<(), String> {
    let backup = require_owned_dir(&profile.join("sqlite_backup"))?;
    open_unlinked_file(&backup.join("legacy_app.sqlite"), FILE_SHARE_READ)
        .map_err(|_| "Missing or linked retained SQLite source")?;
    let mut snapshot = open_unlinked_file(&backup.join("app.sqlite"), FILE_SHARE_READ)
        .map_err(|_| "Missing or linked retained SQLite snapshot")?;
    let digest = sha256_file(&mut snapshot).map_err(|_| "Could not verify the retained SQLite snapshot")?;
    if !digest.eq_ignore_ascii_case(expected_sha256) {
        return Err("Retained SQLite snapshot does not match copied SurrealDB activation".into());
    }
    Ok(())
}

fn verify_activation_queue_flags(flags: &[serde_json::Value], initial: bool) -> Result<(), String> {
    let [value] = flags else { return Err("Could not read the copied SurrealDB queue state".into()); };
    let Some(flags) = value.as_array().filter(|flags| flags.len() == 3) else {
        return Err("Could not read the copied SurrealDB queue state".into());
    };
    if !flags[..2].iter().all(|flag| matches!(flag.as_str(), Some("0" | "1"))) {
        return Err("Could not read the copied SurrealDB queue state".into());
    }
    if (initial || flags[2].as_str() != Some("1"))
        && (flags[0].as_str() != Some("1") || flags[1].as_str() != Some("0"))
    {
        return Err("Copied SurrealDB queue is not held after migration".into());
    }
    Ok(())
}

fn require_unlinked_file(file: &fs::File) -> io::Result<()> {
    let mut information = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if !file.metadata()?.is_file()
        || information.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || information.nNumberOfLinks != 1
    {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "expected a regular, unlinked file"));
    }
    Ok(())
}

fn open_unlinked_file(path: &Path, share_mode: u32) -> io::Result<fs::File> {
    let file = fs::OpenOptions::new().read(true).share_mode(share_mode)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path)?;
    require_unlinked_file(&file)?;
    Ok(file)
}

fn verify_storage_tree(root: &Path) -> io::Result<()> {
    let mut directories = vec![root.to_path_buf()];
    while let Some(directory) = directories.pop() {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let metadata = entry.metadata()?;
            if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "linked storage entry"));
            }
            if metadata.is_dir() {
                directories.push(entry.path());
            } else {
                let file = fs::OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(entry.path())?;
                require_unlinked_file(&file)?;
            }
        }
    }
    Ok(())
}

fn read_config<T: serde::de::DeserializeOwned>(path: &Path, max: u64) -> Result<T, String> {
    let file = open_unlinked_file(path, FILE_SHARE_READ).map_err(|_| "Missing or linked isolated SurrealDB configuration")?;
    let mut data = Vec::new();
    file.take(max + 1).read_to_end(&mut data).map_err(|_| "Could not read isolated SurrealDB configuration")?;
    if data.len() as u64 > max {
        return Err("Isolated SurrealDB configuration exceeds its size limit".into());
    }
    serde_json::from_slice(&data).map_err(|_| "Invalid isolated SurrealDB configuration".into())
}

fn read_activation(marker: &Path) -> Result<Option<Activation>, String> {
    match fs::symlink_metadata(marker) {
        Ok(_) => read_config(marker, 2_048).map(Some),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("Could not inspect copied SurrealDB activation".into()),
    }
}

fn read_credentials(profile: &Path) -> Result<Credentials, String> {
    let credentials: Credentials = read_config(&profile.join("surreal_credentials.json"), 2_048)?;
    let user_id = credentials.user.strip_prefix("trial_").unwrap_or("");
    if !(16..=64).contains(&user_id.len()) || !is_hex(user_id)
        || !(32..=128).contains(&credentials.password.len()) || !is_hex(&credentials.password)
        || credentials.nonce.len() != 32 || !is_hex(&credentials.nonce)
    {
        return Err("Invalid isolated SurrealDB credentials".into());
    }
    Ok(credentials)
}

fn pinned_cli(path: &Path) -> Result<(PathBuf, fs::File), String> {
    let path = path.canonicalize().map_err(|_| "Missing pinned SurrealDB 4.0.1 executable")?;
    let mut file = open_unlinked_file(&path, FILE_SHARE_READ)
        .map_err(|_| "Could not open the pinned SurrealDB executable")?;
    let digest = sha256_file(&mut file).map_err(|_| "Could not hash the pinned SurrealDB executable")?;
    if digest != PIN_SHA256 {
        return Err("SurrealDB executable does not match the pinned Windows x64 release".into());
    }
    Ok((path, file))
}

fn sha256_file(file: &mut fs::File) -> io::Result<String> {
    let mut digest = Sha256::new();
    io::copy(file, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()))
}

pub(crate) struct OwnedAuthentication {
    port: u16,
    pid: u32,
    process: OwnedHandle,
    credentials: Credentials,
    token: Mutex<Arc<str>>,
}

impl OwnedAuthentication {
    pub(crate) fn port(&self) -> u16 {
        self.port
    }

    pub(crate) fn token(&self) -> Result<Arc<str>, String> {
        if windows::process_has_exited(&self.process).map_err(|_| "Could not check the owned SurrealDB process")? {
            return Err("The owned SurrealDB process has stopped".into());
        }
        self.token.lock().map(|token| token.clone()).map_err(|_| "SurrealDB sign-in is unavailable".into())
    }

    pub(crate) fn renew_rejected(&self, rejected: &str) -> Result<Arc<str>, String> {
        let mut current = self.token.lock().map_err(|_| "SurrealDB sign-in is unavailable")?;
        if current.as_ref() == rejected {
            let stream = connect_owned_socket(self.pid, self.port)?
                .ok_or("Could not reconnect to the owned SurrealDB process")?;
            let replacement = read_sign_in(stream, self.port, &self.credentials)?
                .ok_or("The owned SurrealDB process is not ready to sign in")?;
            if replacement == rejected {
                return Err("SurrealDB sign-in did not return a replacement token".into());
            }
            *current = Arc::from(replacement);
        }
        Ok(current.clone())
    }
}

fn sign_in_owned(
    process: &OwnedServer, credentials: Credentials, timeout: Duration,
) -> Result<OwnedAuthentication, String> {
    let until = Instant::now() + timeout;
    while Instant::now() < until {
        if process.has_exited().map_err(|_| "Could not check the isolated SurrealDB process")? {
            return Err("Isolated SurrealDB exited before readiness".into());
        }
        let port = owned_loopback_port(process.id()).map_err(|_| "Could not verify the owned SurrealDB listener")?;
        if let Some(port) = port {
            // The server listens before it can serve; `None` means it is still starting.
            let token = match connect_owned_socket(process.id(), port)? {
                Some(stream) => read_sign_in(stream, port, &credentials)?,
                None => None,
            };
            if let Some(token) = token {
                let token = Arc::from(token);
                let identity = process.duplicate_process_handle().map_err(|_| "Could not retain the SurrealDB process identity")?;
                return Ok(OwnedAuthentication { port, pid: process.id(), process: identity, credentials, token: Mutex::new(token) });
            }
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    Err("Isolated SurrealDB did not become ready in time".into())
}

fn connect_owned_socket(pid: u32, port: u16) -> Result<Option<TcpStream>, String> {
    let timeout = Duration::from_secs(2);
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    let Ok(stream) = TcpStream::connect_timeout(&address.into(), timeout) else {
        return Ok(None);
    };
    let peer_port = stream.local_addr().map_err(|_| "Could not verify the SurrealDB connection")?.port();
    if !peer_is_owned(pid, port, peer_port).map_err(|_| "Could not verify the SurrealDB connection")? {
        return Ok(None);
    }
    stream.set_read_timeout(Some(timeout)).map_err(|_| "Could not set the SurrealDB read timeout")?;
    stream.set_write_timeout(Some(timeout)).map_err(|_| "Could not set the SurrealDB write timeout")?;
    Ok(Some(stream))
}

/// `Ok(None)` when the server answers 503: SurrealDB opens its listener first and replies
/// "still starting up" until the datastore is ready, which is not a refusal.
fn read_sign_in(mut stream: TcpStream, port: u16, credentials: &Credentials) -> Result<Option<String>, String> {
    // Pin to HTTP/1.0 so the verified TCP connection receives an unchunked, bounded reply.
    let request = serde_json::to_vec(&json!({"id": 1, "method": "signin",
        "params": [{"user": credentials.user, "pass": credentials.password}]}))
        .map_err(|_| "Could not encode the SurrealDB sign-in request")?;
    let transport_error = "Isolated SurrealDB sign-in transport failed";
    write!(stream, "POST /rpc HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", request.len())
        .and_then(|_| stream.write_all(&request)).map_err(|_| transport_error)?;
    let mut stream = BufReader::new(stream.take(16_385));
    let mut line = String::new();
    stream.read_line(&mut line).map_err(|_| transport_error)?;
    match line.split_whitespace().nth(1) {
        Some("200") => {}
        Some("503") => return Ok(None),
        _ => return Err("Isolated SurrealDB refused sign-in".into()),
    }
    let mut length = None;
    loop {
        line.clear();
        if stream.read_line(&mut line).map_err(|_| transport_error)? == 0 {
            return Err(transport_error.into());
        }
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                if length.is_some() {
                    return Err(transport_error.into());
                }
                length = value.trim().parse::<usize>().ok();
            }
        }
    }
    let mut body = vec![0; length.filter(|size| (1..=8_192).contains(size)).ok_or(transport_error)?];
    stream.read_exact(&mut body).map_err(|_| transport_error)?;
    let response: serde_json::Value = serde_json::from_slice(&body).map_err(|_| transport_error)?;
    response["result"].as_str().filter(|token| {
        !token.is_empty() && token.bytes().all(|byte| byte.is_ascii_alphanumeric() || b".-_".contains(&byte))
    }).map(|token| Some(token.to_owned())).ok_or_else(|| "Isolated SurrealDB refused sign-in".into())
}

#[cfg(not(test))]
fn shutdown_helper(pid: u32, cli: &Path) -> Result<std::process::Command, String> {
    let executable = env::current_exe().map_err(|_| "Could not find the shutdown helper executable")?;
    let mut helper = cmd::command(executable);
    helper.arg(HELPER_ARG).arg(pid.to_string()).arg(cli);
    Ok(helper)
}

/// A test binary cannot dispatch `HELPER_ARG`, so tests that own a server signal it through
/// the migration program's console helper, which applies the same two-process console check.
#[cfg(test)]
fn shutdown_helper(pid: u32, _cli: &Path) -> Result<std::process::Command, String> {
    let mut helper = cmd::command(native_profile::tests::python());
    helper.args(["-I", "-B"])
        .arg(native_profile::tests::tooling().join("voxvulgi_surreal_migration_server.py"))
        .arg(pid.to_string());
    Ok(helper)
}

fn signal_through_helper(pid: u32, cli: &Path) -> Result<(), String> {
    let mut helper = shutdown_helper(pid, cli)?
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
        .map_err(|_| "Could not start the private SurrealDB shutdown helper")?;
    let until = Instant::now() + SHUTDOWN_SIGNAL_TIMEOUT;
    loop {
        match helper.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err("The private SurrealDB shutdown helper refused to signal".into()),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(30)),
            _ => {
                let _ = helper.kill();
                let _ = helper.wait();
                return Err("The private SurrealDB shutdown helper did not finish".into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers one sign-in the way the pinned server does for the given status line.
    fn sign_in_reply(status: &str, body: &str) -> Result<Option<String>, String> {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let reply = format!(
            "HTTP/1.0 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            body.len(),
        );
        let server = std::thread::spawn(move || {
            let (mut peer, _) = listener.accept().unwrap();
            let mut request = BufReader::new(peer.try_clone().unwrap());
            let mut line = String::new();
            let mut length = 0;
            while request.read_line(&mut line).unwrap() > 2 {
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                line.clear();
            }
            request.read_exact(&mut vec![0; length]).unwrap();
            peer.write_all(reply.as_bytes()).unwrap();
            // Close like a server does: finish sending, then wait for the client to hang up.
            // The client hangs up without reading the rest of a 503 or a refusal, which can
            // reset the connection before this point, so neither step may fail the test.
            let _ = peer.shutdown(std::net::Shutdown::Write);
            let _ = request.read_to_end(&mut Vec::new());
        });
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        let credentials = Credentials { user: "trial_user".into(), password: "secret".into(), nonce: String::new() };
        let result = read_sign_in(stream, port, &credentials);
        server.join().unwrap();
        result
    }

    #[test]
    fn a_server_that_is_still_starting_is_retried_and_only_a_refusal_fails() {
        // Exact reply of SurrealDB 4.0.1 while a new datastore is being created.
        let starting = r#"{"code":503,"details":"Service unavailable","description":"The server is still starting up and cannot serve this request yet. Retry once the instance is ready.","information":"The server is still starting up and is not ready to serve requests"}"#;
        assert_eq!(sign_in_reply("503 Service Unavailable", starting), Ok(None));
        assert_eq!(sign_in_reply("200 OK", r#"{"id":1,"result":"header.payload.signature-_"}"#),
            Ok(Some("header.payload.signature-_".into())));
        assert_eq!(sign_in_reply("401 Unauthorized", r#"{"code":401}"#),
            Err("Isolated SurrealDB refused sign-in".into()));
        assert_eq!(sign_in_reply("200 OK", r#"{"id":1,"error":{"code":-32000}}"#),
            Err("Isolated SurrealDB refused sign-in".into()));
    }

    #[test]
    fn activation_requires_held_queue_until_initialized() {
        assert!(verify_activation_queue_flags(&[json!(["1", "0", "0"])], true).is_ok());
        assert!(verify_activation_queue_flags(&[json!(["0", "1", "1"])], true).is_err());
        assert!(verify_activation_queue_flags(&[json!(["0", "1", "0"])], false).is_err());
        assert!(verify_activation_queue_flags(&[json!(["0", "1", "1"])], false).is_ok());
        assert!(verify_activation_queue_flags(&[json!([null, "1", "1"])], false).is_err());
    }

    #[test]
    fn copied_sqlite_precursor_rejects_sidecars_and_accepts_interrupted_archive() {
        let profile = tempfile::tempdir().unwrap();
        let database = profile.path().join("db");
        let backup = profile.path().join("sqlite_backup");
        fs::create_dir(&database).unwrap();
        fs::create_dir(&backup).unwrap();
        let source = database.join("app.sqlite");
        fs::write(&source, b"copied source").unwrap();
        assert!(verify_sqlite_precursor(profile.path()).is_ok());
        assert!(require_native_profile(profile.path()).is_err());
        let sidecar = database.join("app.sqlite-wal");
        fs::write(&sidecar, b"copied WAL").unwrap();
        assert!(verify_sqlite_precursor(profile.path()).is_err());
        fs::remove_file(&sidecar).unwrap();
        fs::rename(&source, backup.join("legacy_app.sqlite")).unwrap();
        assert!(verify_sqlite_precursor(profile.path()).is_ok());
        assert!(require_native_profile(profile.path()).is_ok());
    }

    #[test]
    fn installed_sqlite_precursor_leases_stopped_sidecars_and_blocks_writers() {
        let profile = tempfile::tempdir().unwrap();
        let database = profile.path().join("db");
        let backup = profile.path().join("sqlite_backup");
        fs::create_dir(&database).unwrap();
        fs::create_dir(&backup).unwrap();
        let source = database.join("app.sqlite");
        let wal = database.join("app.sqlite-wal");
        fs::write(&source, b"stopped SQLite source").unwrap();
        fs::write(&wal, b"stopped SQLite WAL").unwrap();

        let writer = fs::OpenOptions::new().write(true).open(&source).unwrap();
        assert!(lease_sqlite_precursor(profile.path()).is_err());
        drop(writer);
        let leases = lease_sqlite_precursor(profile.path()).unwrap();
        assert_eq!(leases.len(), 2);
        assert!(fs::OpenOptions::new().write(true).open(&source).is_err());
        assert!(fs::OpenOptions::new().write(true).open(&wal).is_err());
        let archived_wal = backup.join("legacy_app.sqlite-wal");
        fs::rename(&wal, &archived_wal).unwrap();
        assert!(require_native_profile(profile.path()).is_err());
        drop(leases);
        assert_eq!(lease_sqlite_precursor(profile.path()).unwrap().len(), 2);
        fs::rename(&source, backup.join("legacy_app.sqlite")).unwrap();
        assert_eq!(fs::read(archived_wal).unwrap(), b"stopped SQLite WAL");
        assert!(require_native_profile(profile.path()).is_ok());
    }

    /// A file that starts like a SQLite database of the given schema version.
    fn sqlite_header(user_version: u32) -> Vec<u8> {
        let mut bytes = vec![0u8; 4096];
        bytes[..16].copy_from_slice(b"SQLite format 3\0");
        bytes[60..64].copy_from_slice(&user_version.to_be_bytes());
        bytes
    }

    #[test]
    fn wp0354_an_older_sqlite_profile_is_refused_before_anything_is_staged() {
        for installed in [true, false] {
            let profile = tempfile::tempdir().unwrap();
            let database = profile.path().join("db");
            fs::create_dir(&database).unwrap();
            let source = database.join("app.sqlite");

            fs::write(&source, sqlite_header(67)).unwrap();
            let before = fs::read(&source).unwrap();
            let refused = sqlite_precursor_for_migration(profile.path(), installed).unwrap_err();
            assert_eq!(refused, older_profile_message(67));
            assert!(refused.contains("older VoxVulgi version"), "{refused}");
            assert!(refused.contains("Open it once with VoxVulgi 0.1.207"), "{refused}");
            assert!(refused.contains("then start this version again"), "{refused}");
            // Nothing was staged, copied, moved or rewritten: the folder holds only its database.
            assert_eq!(fs::read(&source).unwrap(), before);
            let entries: Vec<_> = fs::read_dir(profile.path()).unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
            assert_eq!(entries, ["db"], "installed={installed}");
            assert_eq!(fs::read_dir(&database).unwrap().count(), 1);

            fs::write(&source, sqlite_header(69)).unwrap();
            let newer = sqlite_precursor_for_migration(profile.path(), installed).unwrap_err();
            assert!(newer.contains("schema 69") && newer.contains("newer"), "{newer}");

            // The supported schema passes, and so does a file the header check cannot read:
            // that one is left to the migrator and its own verification.
            fs::write(&source, sqlite_header(68)).unwrap();
            assert_eq!(sqlite_precursor_for_migration(profile.path(), installed).unwrap().len(), usize::from(installed));
            fs::write(&source, b"short").unwrap();
            assert!(sqlite_precursor_for_migration(profile.path(), installed).is_ok());
        }
        // A database that was already archived is checked in its archived place.
        let profile = tempfile::tempdir().unwrap();
        fs::create_dir(profile.path().join("db")).unwrap();
        fs::create_dir(profile.path().join("sqlite_backup")).unwrap();
        fs::write(profile.path().join("sqlite_backup/legacy_app.sqlite"), sqlite_header(40)).unwrap();
        for installed in [true, false] {
            assert_eq!(sqlite_precursor_for_migration(profile.path(), installed).unwrap_err(), older_profile_message(40));
        }
    }

    #[test]
    fn activation_checks_backup_bytes_and_refuses_hard_links() {
        let profile = tempfile::tempdir().unwrap();
        let backup = profile.path().join("sqlite_backup");
        fs::create_dir(&backup).unwrap();
        let source = backup.join("legacy_app.sqlite");
        fs::write(&source, b"copied source").unwrap();
        let snapshot = backup.join("app.sqlite");
        let content = b"copied snapshot";
        fs::write(&snapshot, content).unwrap();
        let digest = format!("{:x}", Sha256::digest(content));
        assert!(verify_retained_backup(profile.path(), &digest).is_ok());
        assert!(verify_retained_backup(profile.path(), PIN_SHA256).is_err());
        fs::hard_link(&snapshot, profile.path().join("linked_snapshot.sqlite")).unwrap();
        assert!(verify_retained_backup(profile.path(), &digest).is_err());
    }
}
