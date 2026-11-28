use super::{
    classify_provider_failure, direct_download_fallback_error, format_netscape_cookie_records,
    netscape_cookie_text_to_records, now_ms, parse_flat_playlist_items, playlist_index,
    redact_auth_credential_locators, resolve_tiktok_embed_video_target, run_trial_yt_dlp,
    transfer_trial_video, trial_ytdlp_video_download, AppPaths, EngineError, Path, PathBuf, Result,
    TrialYtDlpProvider, Url, YT_DLP_EXPAND_TIMEOUT_SECS,
};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};

const SESSION_FILENAME: &str = "tiktok_trial.cookies.txt";
const SESSION_MAX_BYTES: u64 = 1024 * 1024;
/// The last sign-in test, bound to the session it tested by the session's SHA-256.
const CHECK_FILENAME: &str = "tiktok_auth_check.json";
/// TikTok's own account endpoint. Signed out it answers `{"data":{"error_code":13,
/// "name":"session_expired",…},"message":"error"}` (checked 2026-11-28); signed in, `message`
/// is "success" and `data` names the account (JDownloader `TiktokCom.java`, xiadown,
/// omniget).
const ACCOUNT_INFO_URL: &str =
    "https://www.tiktok.com/passport/web/account/info/?aid=1988&app_name=tiktok_web&device_platform=web_pc";
const BROWSER_USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct TiktokAuthStatus {
    pub configured: bool,
    pub has_unexpired_session: bool,
    /// When TikTok last accepted this saved session in a sign-in test.
    pub last_verified_at_ms: Option<i64>,
    /// When TikTok last refused this saved session in a sign-in test.
    pub rejected_at_ms: Option<i64>,
}

/// The result of "Test sign-in" for TikTok. Never contains a cookie or the account name.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TiktokAuthPreflightResult {
    pub ok: bool,
    /// TikTok itself refused the saved session.
    pub session_rejected: bool,
    pub message: String,
    pub checked_at_ms: i64,
}

impl crate::surreal_trial::SurrealTrial {
    pub fn desktop_tiktok_auth_status(&self, paths: &AppPaths) -> Result<TiktokAuthStatus> {
        saved_session_status(paths)
    }

    /// Asks TikTok whether the saved session is signed in.
    pub fn desktop_tiktok_auth_preflight(&self, paths: &AppPaths) -> Result<TiktokAuthPreflightResult> {
        tiktok_auth_preflight(paths, |cookie| {
            let response = ureq::Agent::new_with_config(
                ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(20))).build(),
            )
                .get(ACCOUNT_INFO_URL)
                .header("Accept", "application/json, text/plain, */*")
                .header("Referer", "https://www.tiktok.com/")
                .header("User-Agent", BROWSER_USER_AGENT)
                .header("Cookie", cookie)
                .call()
                .map_err(|error| format!("Could not reach TikTok: {error}"))?;
            response.into_body().read_to_string().map_err(|error| format!("Could not read TikTok's answer: {error}"))
        })
    }

    pub fn desktop_replace_tiktok_auth(
        &self,
        paths: &AppPaths,
        netscape_cookie: Option<String>,
    ) -> Result<TiktokAuthStatus> {
        replace_saved_session(paths, netscape_cookie.as_deref())
    }
}

pub(crate) fn trial_tiktok_download(
    paths: &AppPaths,
    url: &str,
    id: &str,
    output: &Path,
    auth_required: bool,
    canceled: &dyn Fn() -> bool,
) -> Result<PathBuf> {
    let (url, _) = video_url(url)
        .ok_or_else(|| EngineError::InstallFailed("Invalid TikTok video URL".into()))?;
    if canceled() {
        return Err(EngineError::JobInterruptedByShutdown);
    }
    if auth_required {
        let session = TrialCookieFile::stage(paths)?;
        return trial_ytdlp_video_download(
            paths,
            url.as_str(),
            id,
            output,
            TrialYtDlpProvider::Tiktok(Some(&session.0)),
            canceled,
        );
    }
    let resolved = resolve_tiktok_embed_video_target(url.as_str(), None);
    if let Ok(resolved) = &resolved {
        resolved.persist_metadata()?;
    }
    let direct_error = match resolved {
        Ok(resolved) if is_tiktok_media_url(&resolved.target.url) => {
            match transfer_trial_video(paths, &resolved.target.url, id, output, canceled) {
                Ok(path) => return Ok(path),
                Err(
                    error @ (EngineError::JobInterruptedByShutdown
                    | EngineError::RetryableVerifiedMedia(_)),
                ) => return Err(error),
                Err(error) => error,
            }
        }
        Ok(_) => {
            EngineError::InstallFailed("TikTok embed returned an unsupported media URL".into())
        }
        Err(error) => error,
    };
    match trial_ytdlp_video_download(
        paths,
        url.as_str(),
        id,
        output,
        TrialYtDlpProvider::Tiktok(None),
        canceled,
    ) {
        Err(error @ EngineError::RetryableVerifiedMedia(_)) => Err(error),
        Err(error) => Err(direct_download_fallback_error(
            url.as_str(),
            direct_error,
            error,
        )),
        Ok(path) => Ok(path),
    }
}

pub(crate) fn trial_tiktok_refresh(
    paths: &AppPaths,
    url: &str,
    auth_required: bool,
    canceled: &dyn Fn() -> bool,
) -> Result<Vec<(String, Option<String>, Option<i64>)>> {
    let url = source_url(url)
        .filter(|url| valid_handle(url.path().trim_matches('/')))
        .ok_or_else(|| EngineError::InstallFailed("Invalid TikTok profile URL".into()))?;
    if canceled() {
        return Err(EngineError::JobInterruptedByShutdown);
    }

    let mut args = playlist_index::flat_metadata_args(url.as_str(), None);
    args.retain(|arg| arg != "--ignore-errors" && arg != "--no-warnings");
    args.extend(["--abort-on-error", "--sleep-requests", "2"].map(str::to_owned));
    let session = auth_required.then(|| TrialCookieFile::stage(paths)).transpose()?;
    if let Some(session) = &session {
        args.extend(["--cookies".to_owned(), session.0.to_string_lossy().into_owned()]);
    }
    let output = run_trial_yt_dlp(
        paths,
        &args,
        None,
        YT_DLP_EXPAND_TIMEOUT_SECS,
        None,
        canceled,
    )?;
    if canceled() {
        return Err(EngineError::JobInterruptedByShutdown);
    }
    parse_refresh_items(&output.stdout, &output.stderr)
}

pub(crate) fn parse_refresh_items(
    stdout: &[u8],
    stderr: &[u8],
) -> Result<Vec<(String, Option<String>, Option<i64>)>> {
    let index_error = |reason: String| {
        let detail = redact_auth_credential_locators(&reason);
        let class = classify_provider_failure("tiktok", &detail).class;
        if matches!(class, "session" | "private_content") {
            EngineError::InstallFailed(detail)
        } else {
            EngineError::InstallFailed(format!("Source incomplete: TikTok {detail}"))
        }
    };
    if let Some(error) = playlist_index::check_source_index_output(stdout, stderr)
        .map_err(|error| index_error(error.to_string()))?
    {
        return Err(index_error(error));
    }
    let items = parse_flat_playlist_items(stdout);
    if items.is_empty() {
        return Err(index_error(
            "provider returned no verified video entries".into(),
        ));
    }
    let sink = crate::surreal_provider_metadata::metadata_sink_for_current_thread();
    let mut metadata = Vec::new();
    let entries = items
        .into_iter()
        .map(|item| {
            let (url, id) = video_url(&item.source_url)
                .filter(|(_, id)| item.media_id.as_deref() == Some(id.as_str()))
                .ok_or_else(|| {
                    index_error("provider returned a video with an unverified identity".into())
                })?;
            let url: String = url.into();
            if let Some(sink) = sink.as_deref() {
                metadata.push(profile_metadata_observation(sink, &url, &id, &item));
            }
            Ok((
                url,
                item.title,
                item.published_at_ms.filter(|timestamp| *timestamp > 0),
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    // The whole index is verified before any of it is stored; a failed write fails the refresh.
    if let Some(sink) = sink.as_deref() {
        sink.upsert_enumeration(metadata)?;
    }
    Ok(entries)
}

/// What a TikTok profile index reported about one video (`tiktok_profile_enumeration`).
fn profile_metadata_observation(
    sink: &crate::surreal_provider_metadata::JobMetadataSink,
    url: &str,
    video_id: &str,
    item: &super::FlatPlaylistItem,
) -> crate::provider_metadata::ProviderMetadataObservation {
    crate::provider_metadata::ProviderMetadataObservation {
        service: "tiktok".to_string(),
        media_id: format!("video:{video_id}"),
        raw_title: item.title.clone(),
        uploader_id: item.uploader_id.clone(),
        uploader_name: item.uploader_name.clone(),
        canonical_url: Some(url.to_string()),
        source_url: sink.source_page_url().map(str::to_string),
        published_at_ms: item.published_at_ms,
        thumbnail_url: item.thumbnail_url.clone(),
        provider_name: "yt-dlp".to_string(),
        provider_version: Some(
            crate::pinned_dependency_manifest::manifest().yt_dlp_windows.version.clone(),
        ),
        capability_epoch: 1,
        quality: crate::provider_metadata::ProviderMetadataQuality::RemoteCanonical,
        source_operation: "tiktok_profile_enumeration".to_string(),
        source_job_id: Some(sink.job_id().to_string()),
        source_subscription_id: sink.subscription_id().map(str::to_string),
        observed_at_ms: crate::surreal_trial_work_store::now_ms(),
    }
}

pub(crate) struct TrialCookieFile(pub(crate) PathBuf);

impl TrialCookieFile {
    pub(crate) fn stage(paths: &AppPaths) -> Result<Self> {
        let secrets = secret_directory(paths, false).map_err(|_| missing_session())?
            .ok_or_else(missing_session)?;
        let SavedSession::Ready(scoped) = read_saved_session(&secrets).map_err(|_| missing_session())? else {
            return Err(missing_session());
        };
        let path = secrets.join(format!("tiktok_attempt_{}.cookies.txt", uuid::Uuid::new_v4()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&path)?;
        let session = Self(path);
        file.write_all(scoped.as_bytes())?;
        Ok(session)
    }
}

impl Drop for TrialCookieFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn missing_session() -> EngineError {
    EngineError::InstallFailed("TikTok login required for isolated trial: provide a valid TikTok cookie file in this trial profile".into())
}

enum SavedSession {
    Missing,
    Unusable,
    Ready(String),
}

impl SavedSession {
    fn status(&self) -> TiktokAuthStatus {
        TiktokAuthStatus {
            configured: !matches!(self, Self::Missing),
            has_unexpired_session: matches!(self, Self::Ready(_)),
            last_verified_at_ms: None,
            rejected_at_ms: None,
        }
    }
}

fn saved_session_status(paths: &AppPaths) -> Result<TiktokAuthStatus> {
    let session = match secret_directory(paths, false)? {
        Some(secrets) => read_saved_session(&secrets)?,
        None => SavedSession::Missing,
    };
    let mut status = session.status();
    if let SavedSession::Ready(scoped) = &session {
        if let Some(check) = read_check(paths).filter(|check| check.session_sha256 == session_sha256(scoped)) {
            if check.accepted {
                status.last_verified_at_ms = Some(check.checked_at_ms);
            } else {
                status.rejected_at_ms = Some(check.checked_at_ms);
            }
        }
    }
    Ok(status)
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SessionCheck {
    session_sha256: String,
    checked_at_ms: i64,
    accepted: bool,
}

fn session_sha256(scoped: &str) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(scoped.as_bytes()))
}

fn read_check(paths: &AppPaths) -> Option<SessionCheck> {
    serde_json::from_slice(&fs::read(paths.config_dir().join(CHECK_FILENAME)).ok()?).ok()
}

fn write_check(paths: &AppPaths, check: &SessionCheck) -> Result<()> {
    fs::create_dir_all(paths.config_dir())?;
    crate::persistence::atomic_write_text(&paths.config_dir().join(CHECK_FILENAME), &serde_json::to_string(check)?)?;
    Ok(())
}

/// What TikTok's account endpoint said about the session.
#[derive(Debug, PartialEq, Eq)]
enum AccountAnswer {
    SignedIn,
    SignedOut,
    Unclear(String),
}

fn account_answer(body: &str) -> AccountAnswer {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
        return AccountAnswer::Unclear("TikTok's answer was not the account information".into());
    };
    let data = &value["data"];
    let names_account = ["username", "user_id_str", "user_id"].iter().any(|key| match &data[*key] {
        serde_json::Value::String(text) => !text.trim().is_empty(),
        serde_json::Value::Number(_) => true,
        _ => false,
    });
    if value["message"] == "success" && names_account {
        return AccountAnswer::SignedIn;
    }
    let text = |key: &str| data[key].as_str().unwrap_or_default().to_ascii_lowercase();
    if data["error_code"] == 13 || text("name") == "session_expired"
        || text("description").contains("session expired") || text("description").contains("log in")
    {
        return AccountAnswer::SignedOut;
    }
    AccountAnswer::Unclear(format!(
        "TikTok answered the sign-in check without an account (message \"{}\")",
        value["message"].as_str().unwrap_or("none").chars().take(60).collect::<String>(),
    ))
}

/// The TikTok sign-in test. `fetch` sends the Cookie header to TikTok's account endpoint and
/// returns the answer's body, or the reason it could not.
fn tiktok_auth_preflight(
    paths: &AppPaths,
    fetch: impl FnOnce(&str) -> std::result::Result<String, String>,
) -> Result<TiktokAuthPreflightResult> {
    let checked_at_ms = now_ms();
    let not_saved = |message: &str| TiktokAuthPreflightResult {
        ok: false, session_rejected: false, message: message.into(), checked_at_ms,
    };
    let Some(secrets) = secret_directory(paths, false)? else {
        return Ok(not_saved("No TikTok sign-in is saved. Sign in to TikTok in Options first."));
    };
    let SavedSession::Ready(scoped) = read_saved_session(&secrets)? else {
        return Ok(not_saved("The saved TikTok sign-in has expired. Sign in to TikTok again."));
    };
    let cookie = netscape_cookie_text_to_records(&scoped).into_iter()
        .filter(|record| record.path == "/" || "/passport/web/account/info/".starts_with(record.path.as_str()))
        .map(|record| format!("{}={}", record.name, record.value))
        .collect::<Vec<_>>().join("; ");
    let answer = match fetch(&cookie) {
        Ok(body) => account_answer(&body),
        Err(reason) => AccountAnswer::Unclear(reason),
    };
    let (ok, session_rejected, message) = match answer {
        AccountAnswer::SignedIn => (true, false, "TikTok accepted the saved sign-in.".to_owned()),
        AccountAnswer::SignedOut => (false, true, "TikTok does not accept the saved sign-in (session expired). Sign in to TikTok again.".to_owned()),
        AccountAnswer::Unclear(reason) => (false, false, redact_auth_credential_locators(&reason)),
    };
    if ok || session_rejected {
        write_check(paths, &SessionCheck { session_sha256: session_sha256(&scoped), checked_at_ms, accepted: ok })?;
    }
    Ok(TiktokAuthPreflightResult { ok, session_rejected, message, checked_at_ms })
}

fn replace_saved_session(paths: &AppPaths, input: Option<&str>) -> Result<TiktokAuthStatus> {
    let replacement = input.map(import_session).transpose()?;
    let Some(secrets) = secret_directory(paths, replacement.is_some())? else {
        return Ok(SavedSession::Missing.status());
    };
    let source = secrets.join(SESSION_FILENAME);
    let exists = open_saved_session(&source)?.is_some();
    if let Some(scoped) = replacement {
        crate::persistence::atomic_write_private_text(&source, &scoped)
            .map_err(|_| session_storage_error())?;
        return Ok(SavedSession::Ready(scoped).status());
    }
    if exists {
        match fs::remove_file(source) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err(session_storage_error()),
        }
    }
    Ok(SavedSession::Missing.status())
}

fn secret_directory(paths: &AppPaths, create: bool) -> Result<Option<PathBuf>> {
    if !paths.base_dir.is_absolute() {
        return Err(session_storage_error());
    }
    let profile = paths.base_dir.canonicalize().map_err(|_| session_storage_error())?;
    if !matches!(fs::symlink_metadata(profile.join("db/app.sqlite")), Err(error) if error.kind() == io::ErrorKind::NotFound) {
        return Err(session_storage_error());
    }
    let secrets = profile.join("secrets");
    if create {
        #[cfg(unix)]
        let creation = {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(&secrets)
        };
        #[cfg(not(unix))]
        let creation = fs::create_dir(&secrets);
        match creation {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(session_storage_error()),
        }
    }
    match fs::symlink_metadata(&secrets) {
        Ok(metadata) if metadata.is_dir() && !is_reparse_entry(&metadata)
            && secrets.canonicalize().ok().as_ref() == Some(&secrets) => Ok(Some(secrets)),
        Err(error) if error.kind() == io::ErrorKind::NotFound && !create => Ok(None),
        _ => Err(session_storage_error()),
    }
}

fn open_saved_session(source: &Path) -> Result<Option<File>> {
    match fs::symlink_metadata(source) {
        Ok(metadata) if metadata.is_file() && !is_reparse_entry(&metadata) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        _ => return Err(session_storage_error()),
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = match options.open(source) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(session_storage_error()),
    };
    let metadata = file.metadata().map_err(|_| session_storage_error())?;
    if !metadata.is_file() || is_reparse_entry(&metadata)
        || source.canonicalize().ok().as_deref() != Some(source)
        || !is_single_link(&file, &metadata)
    {
        return Err(session_storage_error());
    }
    Ok(Some(file))
}

fn is_reparse_entry(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    metadata.file_type().is_symlink()
}

fn is_single_link(_file: &File, _metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::GetFileInformationByHandle;
        let mut information = unsafe { std::mem::zeroed() };
        (unsafe { GetFileInformationByHandle(_file.as_raw_handle(), &mut information) } != 0)
            && information.nNumberOfLinks == 1
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        _metadata.nlink() == 1
    }
    #[cfg(not(any(windows, unix)))]
    true
}

fn session_storage_error() -> EngineError {
    EngineError::InstallFailed("TikTok saved session storage is unavailable in this isolated profile".into())
}

fn read_saved_session(secrets: &Path) -> Result<SavedSession> {
    let Some(file) = open_saved_session(&secrets.join(SESSION_FILENAME))? else {
        return Ok(SavedSession::Missing);
    };
    let mut raw = Vec::new();
    file.take(SESSION_MAX_BYTES + 1).read_to_end(&mut raw).map_err(|_| session_storage_error())?;
    if raw.len() as u64 > SESSION_MAX_BYTES {
        return Ok(SavedSession::Unusable);
    }
    Ok(std::str::from_utf8(&raw).ok().and_then(scoped_session)
        .map_or(SavedSession::Unusable, SavedSession::Ready))
}

pub(super) fn import_session(raw: &str) -> Result<String> {
    let invalid = || EngineError::InstallFailed(
        "Use a Netscape cookie export containing only TikTok cookies and at least one unexpired row.".into(),
    );
    if raw.len() as u64 > SESSION_MAX_BYTES || !has_netscape_header(raw) {
        return Err(invalid());
    }
    let mut row_count = 0;
    for line in raw.lines().skip(1) {
        let line = line.trim();
        let payload = if let Some(cookie) = line.strip_prefix("#HttpOnly_") {
            cookie
        } else if line.is_empty() || line.starts_with('#') {
            continue;
        } else {
            line
        };
        let fields: Vec<_> = payload.split('\t').collect();
        let [domain, subdomains, path, secure, expires, _, _] = fields.as_slice() else {
            return Err(invalid());
        };
        let domain = domain.trim().to_ascii_lowercase();
        let hostname = domain.strip_prefix('.').unwrap_or(&domain);
        let valid_label = |label: &str| !label.is_empty() && !label.starts_with('-')
            && !label.ends_with('-') && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
        let valid_bool = |value: &str| value.eq_ignore_ascii_case("TRUE") || value.eq_ignore_ascii_case("FALSE");
        if !is_tiktok_cookie_domain(hostname) || !hostname.split('.').all(valid_label)
            || !valid_bool(subdomains) || subdomains.eq_ignore_ascii_case("TRUE") != domain.starts_with('.')
            || !path.starts_with('/') || !valid_bool(secure)
            || !expires.parse::<i64>().is_ok_and(|timestamp| timestamp >= 0)
            || payload.chars().any(|ch| ch != '\t' && ch.is_control())
        {
            return Err(invalid());
        }
        row_count += 1;
    }
    let records = netscape_cookie_text_to_records(raw);
    if row_count != records.len() {
        return Err(invalid());
    }
    format_netscape_cookie_records(&unexpired_tiktok_records(records))
        .filter(|scoped| scoped.len() as u64 <= SESSION_MAX_BYTES).ok_or_else(invalid)
}

fn has_netscape_header(raw: &str) -> bool {
    matches!(raw.lines().next(), Some("# Netscape HTTP Cookie File" | "# HTTP Cookie File"))
}

fn is_tiktok_cookie_domain(domain: &str) -> bool {
    let domain = domain.trim_start_matches('.');
    domain == "tiktok.com" || domain.ends_with(".tiktok.com")
}

fn unexpired_tiktok_records(records: Vec<super::NetscapeCookieRecord>) -> Vec<super::NetscapeCookieRecord> {
    let now = now_ms() / 1000;
    records.into_iter().filter(|record| {
        is_tiktok_cookie_domain(&record.domain) && (record.expires == 0 || record.expires > now)
    }).collect()
}

fn scoped_session(raw: &str) -> Option<String> {
    if !has_netscape_header(raw) {
        return None;
    }
    let records = netscape_cookie_text_to_records(raw);
    format_netscape_cookie_records(&unexpired_tiktok_records(records))
}

pub(crate) fn source_url(url: &str) -> Option<Url> {
    let mut url = Url::parse(url).ok()?;
    if !matches!(url.scheme(), "https" | "http")
        || !matches!(url.host_str(), Some("www.tiktok.com" | "tiktok.com"))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return None;
    }
    url.set_scheme("https").ok()?;
    url.set_host(Some("www.tiktok.com")).ok()?;
    url.set_query(None);
    url.set_fragment(None);
    Some(url)
}

pub(crate) fn valid_handle(value: &str) -> bool {
    value.strip_prefix('@').is_some_and(|handle| {
        !handle.is_empty()
            && handle
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
    })
}

pub(crate) fn video_url(url: &str) -> Option<(Url, String)> {
    let url = source_url(url)?;
    let mut path = url.path().trim_matches('/').split('/');
    if !valid_handle(path.next()?) || path.next()? != "video" {
        return None;
    }
    let id = path.next()?;
    if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) || path.next().is_some() {
        return None;
    }
    let id = id.to_string();
    Some((url, id))
}

pub(crate) fn is_tiktok_media_url(value: &str) -> bool {
    Url::parse(value).is_ok_and(|url| {
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none()
            && url.host_str().is_some_and(|host| {
                [
                    "tiktok.com",
                    "tiktokcdn.com",
                    "tiktokcdn-us.com",
                    "tiktokcdn-eu.com",
                    "tiktokv.com",
                ]
                .iter()
                .any(|domain| {
                    host == *domain
                        || host
                            .strip_suffix(*domain)
                            .is_some_and(|prefix| prefix.ends_with('.'))
                })
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAVED_TIKTOK_FIXTURE: &str = concat!(
        "# Netscape HTTP Cookie File\n",
        "#HttpOnly_.tiktok.com\tTRUE\t/\tTRUE\t0\tsessionid\tsynthetic-fixture\n",
    );

    #[test]
    fn surreal_tiktok_saved_session_reopens_and_rejects_bad_replacements() {
        let profile = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(profile.path().to_path_buf());
        let status = |configured, has_unexpired_session| TiktokAuthStatus {
            configured, has_unexpired_session, last_verified_at_ms: None, rejected_at_ms: None,
        };
        let missing = status(false, false);
        assert_eq!(saved_session_status(&paths).unwrap(), missing);
        assert!(!paths.secrets_dir().exists());
        let saved = status(true, true);
        assert_eq!(replace_saved_session(&paths, Some(SAVED_TIKTOK_FIXTURE)).unwrap(), saved);
        let restarted = AppPaths::new(profile.path().to_path_buf());
        assert_eq!(saved_session_status(&restarted).unwrap(), saved);
        let source = restarted.secrets_dir().join(SESSION_FILENAME);
        assert_eq!(fs::read_to_string(&source).unwrap(), SAVED_TIKTOK_FIXTURE);
        for bad in [
            format!("{SAVED_TIKTOK_FIXTURE}.tiktok.com.example\tTRUE\t/\tTRUE\t0\tforeign\tfixture\n"),
            SAVED_TIKTOK_FIXTURE.replace("\t0\t", "\tnot-a-timestamp\t"),
            SAVED_TIKTOK_FIXTURE.replace("\t0\t", "\t1\t"),
            SAVED_TIKTOK_FIXTURE.replace(".tiktok.com\tTRUE", "tiktok.com\tTRUE"),
            "sessionid=raw-header".to_owned(),
        ] {
            assert!(replace_saved_session(&restarted, Some(&bad)).is_err());
            assert_eq!(fs::read_to_string(&source).unwrap(), SAVED_TIKTOK_FIXTURE);
        }
        let staged = TrialCookieFile::stage(&restarted).unwrap();
        assert_eq!(fs::read_to_string(&staged.0).unwrap(), SAVED_TIKTOK_FIXTURE);
        drop(staged);
        fs::write(&source, SAVED_TIKTOK_FIXTURE.replace("\t0\t", "\t1\t")).unwrap();
        assert_eq!(saved_session_status(&restarted).unwrap(), status(true, false));
        assert!(TrialCookieFile::stage(&restarted).is_err());
        assert_eq!(replace_saved_session(&restarted, None).unwrap(), missing);
        assert_eq!(saved_session_status(&restarted).unwrap(), missing);
    }

    #[test]
    fn tiktok_account_answer_accepts_only_a_named_account() {
        // TikTok's signed-out answer, word for word (2026-11-28).
        let signed_out = r#"{"data":{"description":"session expired, please sign in again","error_code":13,"name":"session_expired"},"message":"error"}"#;
        assert_eq!(account_answer(signed_out), AccountAnswer::SignedOut);
        assert_eq!(account_answer(r#"{"data":{"username":"fixture","user_id_str":"1"},"message":"success"}"#), AccountAnswer::SignedIn);
        assert_eq!(account_answer(r#"{"data":{"user_id":7},"message":"success"}"#), AccountAnswer::SignedIn);
        // "success" without an account is not a sign-in.
        assert!(matches!(account_answer(r#"{"data":{},"message":"success"}"#), AccountAnswer::Unclear(_)));
        assert!(matches!(account_answer("<html>blocked</html>"), AccountAnswer::Unclear(_)));
    }

    #[test]
    fn tiktok_sign_in_test_sends_the_saved_cookies_and_remembers_its_result_per_session() {
        let profile = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(profile.path().to_path_buf());
        let not_saved = tiktok_auth_preflight(&paths, |_| unreachable!("no request without a session")).unwrap();
        assert!(!not_saved.ok && !not_saved.session_rejected);
        replace_saved_session(&paths, Some(SAVED_TIKTOK_FIXTURE)).unwrap();
        let accepted = tiktok_auth_preflight(&paths, |cookie| {
            assert_eq!(cookie, "sessionid=synthetic-fixture");
            Ok(r#"{"data":{"username":"fixture-account"},"message":"success"}"#.into())
        }).unwrap();
        assert!(accepted.ok && !accepted.message.contains("fixture-account"));
        let status = saved_session_status(&paths).unwrap();
        assert_eq!((status.last_verified_at_ms, status.rejected_at_ms), (Some(accepted.checked_at_ms), None));
        let rejected = tiktok_auth_preflight(&paths, |_| Ok(
            r#"{"data":{"error_code":13,"name":"session_expired"},"message":"error"}"#.into(),
        )).unwrap();
        assert!(!rejected.ok && rejected.session_rejected);
        let status = saved_session_status(&paths).unwrap();
        assert_eq!((status.last_verified_at_ms, status.rejected_at_ms), (None, Some(rejected.checked_at_ms)));
        // A network failure decides nothing and leaves the last result.
        let offline = tiktok_auth_preflight(&paths, |_| Err("Could not reach TikTok: timeout".into())).unwrap();
        assert!(!offline.ok && !offline.session_rejected);
        assert_eq!(saved_session_status(&paths).unwrap().rejected_at_ms, Some(rejected.checked_at_ms));
        // A new sign-in starts untested.
        replace_saved_session(&paths, Some(&SAVED_TIKTOK_FIXTURE.replace("synthetic-fixture", "other"))).unwrap();
        let status = saved_session_status(&paths).unwrap();
        assert_eq!((status.last_verified_at_ms, status.rejected_at_ms), (None, None));
    }

    #[test]
    fn surreal_tiktok_saved_session_rejects_linked_files_and_sqlite_profiles() {
        let profile = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(profile.path().to_path_buf());
        let elsewhere = tempfile::tempdir().unwrap();
        let other = elsewhere.path().join("fixture.txt");
        fs::write(&other, SAVED_TIKTOK_FIXTURE).unwrap();
        fs::create_dir(paths.secrets_dir()).unwrap();
        let source = paths.secrets_dir().join(SESSION_FILENAME);
        fs::hard_link(&other, &source).unwrap();
        assert!(saved_session_status(&paths).is_err());
        assert!(replace_saved_session(&paths, Some(SAVED_TIKTOK_FIXTURE)).is_err());
        assert!(replace_saved_session(&paths, None).is_err());
        assert_eq!(fs::read_to_string(&other).unwrap(), SAVED_TIKTOK_FIXTURE);
        fs::remove_file(source).unwrap();
        fs::create_dir(profile.path().join("db")).unwrap();
        fs::write(profile.path().join("db/app.sqlite"), b"sqlite fixture").unwrap();
        assert!(replace_saved_session(&paths, Some(SAVED_TIKTOK_FIXTURE)).is_err());
    }

    #[test]
    fn surreal_tiktok_refresh_rejects_partial_or_mismatched_video_index() {
        let video = br#"{"id":"123","webpage_url":"https://www.tiktok.com/@artist/video/123?tracking=1","title":"Clip","timestamp":1720000000}"#;
        let entries = parse_refresh_items(video, b"").unwrap();
        assert_eq!(
            entries,
            vec![(
                "https://www.tiktok.com/@artist/video/123".into(),
                Some("Clip".into()),
                Some(1720000000000),
            )]
        );

        let mixed = [video.as_slice(), b"\n{malformed}"].concat();
        assert!(parse_refresh_items(&mixed, b"").is_err());
        let error =
            parse_refresh_items(video, b"ERROR: TikTok page 2 could not be read").unwrap_err();
        assert_eq!(
            super::super::classify_provider_failure("tiktok", &error.to_string()).class,
            "index_incomplete",
        );

        let mismatched =
            br#"{"id":"124","webpage_url":"https://www.tiktok.com/@artist/video/123"}"#;
        assert!(parse_refresh_items(mismatched, b"").is_err());

        let login = parse_refresh_items(video, b"ERROR: TikTok is requiring login for access to this content")
            .unwrap_err();
        assert_eq!(classify_provider_failure("tiktok", &login.to_string()).class, "post_sign_in");
    }

    #[test]
    fn surreal_tiktok_trial_cookies_are_scoped_and_temporary() {
        let profile = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(profile.path().to_path_buf());
        fs::create_dir(paths.secrets_dir()).unwrap();
        let source = paths.secrets_dir().join(SESSION_FILENAME);
        let input = concat!(
            "# Netscape HTTP Cookie File\n",
            "#HttpOnly_.tiktok.com\tTRUE\t/\tTRUE\t0\tsessionid\tfixture\n",
            "www.tiktok.com\tFALSE\t/other\tTRUE\t0\tpreference\tallowed\n",
            ".tiktok.com\tTRUE\t/\tTRUE\t1\texpired\tdenied\n",
            ".nottiktok.com\tTRUE\t/\tTRUE\t0\tunrelated\tdenied\n",
            ".tiktok.com.example.com\tTRUE\t/\tTRUE\t0\tlookalike\tdenied\n",
        );
        fs::write(&source, input).unwrap();

        let session = TrialCookieFile::stage(&paths).unwrap();
        let staged_path = session.0.clone();
        let staged = fs::read_to_string(&staged_path).unwrap();
        assert_eq!(staged, concat!(
            "# Netscape HTTP Cookie File\n",
            "#HttpOnly_.tiktok.com\tTRUE\t/\tTRUE\t0\tsessionid\tfixture\n",
            "www.tiktok.com\tFALSE\t/other\tTRUE\t0\tpreference\tallowed\n",
        ));

        fs::write(&staged_path, "fixture rewrite by downloader").unwrap();
        drop(session);
        assert!(!staged_path.exists());
        assert_eq!(fs::read_to_string(source).unwrap(), input);
    }

    #[test]
    fn surreal_tiktok_auth_required_jobs_reject_missing_session_before_network() {
        let profile = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(profile.path().to_path_buf());
        let download = trial_tiktok_download(
            &paths, "https://www.tiktok.com/@artist/video/123", "job-id",
            profile.path(), true, &|| false,
        ).unwrap_err();
        let refresh = trial_tiktok_refresh(
            &paths, "https://www.tiktok.com/@artist", true, &|| false,
        ).unwrap_err();
        for error in [download, refresh] {
            assert_eq!(classify_provider_failure("tiktok", &error.to_string()).class, "session");
        }
    }
}
