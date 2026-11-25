use super::*;
use serde_json::{json, Value};
use std::io::Read;
use std::path::Path;

#[cfg(not(feature = "surreal_desktop_build"))]
const MAX_BYTES: u64 = 256 * 1024;

#[cfg(not(feature = "surreal_desktop_build"))]
fn isolated_root(headless: bool, paths: &AppPaths, granted_root: Option<&std::ffi::OsStr>) -> Result<(), String> {
    if !headless { return Err("YouTube auth import requires isolated headless mode".into()); }
    let root = granted_root.map(Path::new).filter(|p| p.is_absolute())
        .ok_or("Explicit isolated headless root required")?;
    let root = root.canonicalize().map_err(|_| "Isolated root unavailable")?;
    if paths.base_dir.canonicalize().map_err(|_| "Isolated root unavailable")? != root {
        return Err("Isolated root mismatch".into());
    }
    // Refuse a headless override pointing back at the normal production store.
    let roaming=std::env::var_os("APPDATA").ok_or("Production auth root authority unavailable")?;
    let production=Path::new(&roaming).join("com.voxvulgi.voxvulgi");
    let production=production.canonicalize().map_err(|_| "Production auth root authority unavailable")?;
    if production.to_string_lossy().eq_ignore_ascii_case(&root.to_string_lossy()) {
        return Err("Production auth root is forbidden".into());
    }
    for relative in ["config", "config/youtube_auth.json", "config/youtube_auth_block.json", "config/youtube_auth_suspect.json",
        "cache", "cache/yt_dlp_cookie_files", "diagnostics", "diagnostics/agent_operations"] {
        require_contained_plain_path(&root,Path::new(relative))?;
    }
    Ok(())
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn require_contained_plain_path(root:&Path,relative:&Path)->Result<(),String> {
    let mut cursor=root.to_path_buf();
    for part in relative.components() {
        if !matches!(part,std::path::Component::Normal(_)) {return Err("Invalid isolated target".into());}
        cursor.push(part);
        match std::fs::symlink_metadata(&cursor) {
            Ok(metadata)=>{
                #[cfg(windows)]
                {use std::os::windows::fs::MetadataExt;if metadata.file_attributes() & 0x400 != 0 {return Err("Isolated auth target contains a reparse point".into());}}
                if metadata.file_type().is_symlink() {return Err("Isolated auth target contains a symlink".into());}
                if !cursor.canonicalize().map_err(|_| "Isolated auth target unavailable")?.starts_with(root) {
                    return Err("Isolated auth target escapes root".into());
                }
            }
            Err(error) if error.kind()==std::io::ErrorKind::NotFound=>break,
            Err(_)=>return Err("Isolated auth target unavailable".into()),
        }
    }
    Ok(())
}

#[cfg(not(feature = "surreal_desktop_build"))]
pub(super) fn require_isolated(paths:&AppPaths)->Result<(),String> {
    isolated_root(agent_bridge_state().lock().unwrap().agent_headless,paths,
        std::env::var_os(AGENT_HEADLESS_BASE_DIR_ENV).as_deref())
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn read_granted_file(path: Option<&std::ffi::OsStr>, expected: Option<&str>) -> Result<String, String> {
    let path = path.map(Path::new).filter(|p| p.is_absolute()).ok_or("Absolute auth file grant required")?;
    let expected = expected.filter(|s| s.len()==64 && s.bytes().all(|b|b.is_ascii_hexdigit()))
        .ok_or("Auth file SHA256 grant required")?;
    let canonical = path.canonicalize().map_err(|_| "Granted auth file unavailable")?;
    let mut file = std::fs::File::open(&canonical).map_err(|_| "Granted auth file unavailable")?;
    let metadata = file.metadata().map_err(|_| "Granted auth file unavailable")?;
    if !metadata.is_file() || metadata.len() > MAX_BYTES { return Err("Auth file exceeds bounded input".into()); }
    let mut bytes = Vec::new();
    (&mut file).take(MAX_BYTES+1).read_to_end(&mut bytes).map_err(|_| "Auth file read failed")?;
    if bytes.len() as u64 > MAX_BYTES {return Err("Auth file exceeds bounded input".into());}
    if format!("{:x}", Sha256::digest(&bytes)) != expected.to_ascii_lowercase() {
        return Err("Auth file grant hash mismatch".into());
    }
    if path.canonicalize().ok().as_ref() != Some(&canonical) {return Err("Auth file grant changed".into());}
    String::from_utf8(bytes).map_err(|_| "Auth file must be UTF-8".into())
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn require_empty(current:&config::YoutubeAuthConfig)->Result<(),String> {
    if current.browser_cookie_source.is_some() || current.netscape_cookie_json.as_deref().is_some_and(|s|!s.trim().is_empty()) {
        return Err("Import refuses an already configured session; use a fresh isolated root".into());
    }
    Ok(())
}

#[cfg(not(feature = "surreal_desktop_build"))]
pub(super) fn status(paths: &AppPaths) -> Result<Value,String> {
    require_isolated(paths)?;
    let config = config::load_youtube_auth_config(paths).map_err(|_| "Auth status unavailable")?;
    serde_json::to_value(youtube_auth_status(paths,&config)?).map_err(|_| "Auth status unavailable".into())
}

#[cfg(not(feature = "surreal_desktop_build"))]
pub(super) fn import(paths: &AppPaths, request: &Value) -> Result<Value,String> {
    require_isolated(paths)?;
    if request["confirmation"].as_str()!=Some("YOUTUBE_AUTH_IMPORT:ISOLATED") {
        return Err("Exact isolated auth import confirmation required".into());
    }
    let safe=AGENT_APP_HANDLE.get().is_none_or(|app|app.try_state::<AppState>().is_none_or(|state|state.safe_mode_enabled.load(Ordering::SeqCst)));
    if safe {return Err("Safe Mode blocks isolated auth import".into());}
    let generation=request["expected_credential_generation"].as_u64().ok_or("Credential generation CAS required")?;
    let fingerprint=request["expected_credential_fingerprint"].as_str().filter(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_hexdigit()))
        .ok_or("Credential fingerprint CAS required")?;
    let _guard=YOUTUBE_AUTH_OPERATION_LOCK.get_or_init(||Mutex::new(())).lock()
        .map_err(|_| "Auth operation unavailable")?;
    require_isolated(paths)?;
    let current=config::load_youtube_auth_config(paths).map_err(|_| "Auth status unavailable")?;
    require_empty(&current)?;
    let raw=read_granted_file(std::env::var_os("VOXVULGI_AGENT_AUTH_IMPORT_FILE").as_deref(),
        std::env::var("VOXVULGI_AGENT_AUTH_IMPORT_SHA256").ok().as_deref())?;
    let source_sha256=format!("{:x}",Sha256::digest(raw.as_bytes()));
    let structured:Value=serde_json::from_str(&raw).map_err(|_| "Granted file must contain cookie-export JSON")?;
    if !structured.is_array() && !structured.get("cookies").is_some_and(Value::is_array) {
        return Err("Granted file must contain a cookie-export array".into());
    }
    require_isolated(paths)?;
    let saved=set_youtube_auth_config_locked(paths,config::YoutubeAuthConfig {
        netscape_cookie_json:Some(raw),browser_cookie_source:None,last_verified_at_ms:None,reconnect_required_at_ms:None,
    },Some(generation),Some(fingerprint.to_string())).map_err(|_| "Auth import rejected by normalizer or credential CAS")?;
    let result=jobs::youtube_auth_preflight(paths,None);
    // Never relay tool stderr, credential contents, or granted locators to agent receipts.
    let (ok, checked_at_ms, failure_kind)=match result {
        Ok(proof)=>(proof.ok,Some(proof.checked_at_ms),if proof.ok {None}else{Some("saved_session_preflight_rejected")}),
        Err(_)=>(false,None,Some("preflight_runtime_unavailable")),
    };
    Ok(json!({"source":"granted_imported_youtube_session","imported":true,"ok":ok,"source_sha256":source_sha256,
        "checked_at_ms":checked_at_ms,"failure_kind":failure_kind,"credential_generation":saved.credential_generation,
        "credential_fingerprint":saved.credential_fingerprint,"browser_opened":false,"anonymous_retry":false,
        "scope":"isolated_headless_only_production_credentials_untouched"}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test] fn wp0340_auth_isolation_refuses_reparse_owned_config_target() {
        let temp=tempfile::tempdir().unwrap();let root=temp.path().join("root");let other=temp.path().join("other");
        std::fs::create_dir_all(&root).unwrap();std::fs::create_dir_all(&other).unwrap();
        let root=root.canonicalize().unwrap();
        assert!(require_contained_plain_path(&root,Path::new("config/youtube_auth.json")).is_ok());
        #[cfg(windows)] {
            // Junction creation requires no symlink privilege; both targets are disposable test-owned paths.
            use std::os::windows::process::CommandExt;
            let status=std::process::Command::new("cmd.exe").creation_flags(0x08000000).args(["/d","/c","mklink","/J"])
                .arg(root.join("config")).arg(&other).output().unwrap();assert!(status.status.success());
            assert!(require_contained_plain_path(&root,Path::new("config/youtube_auth.json")).is_err());
        }
        #[cfg(unix)] {
            std::os::unix::fs::symlink(&other,root.join("config")).unwrap();
            assert!(require_contained_plain_path(&root,Path::new("config/youtube_auth.json")).is_err());
        }
    }
    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test] fn wp0340_auth_import_preserves_existing_session_and_stale_cas() {
        let temp=tempfile::tempdir().unwrap();let paths=AppPaths::new(temp.path().join("isolated"));paths.ensure_dirs().unwrap();
        let before=config::youtube_auth_revision(&paths).unwrap();
        let candidate=config::YoutubeAuthConfig {netscape_cookie_json:Some("SID=synthetic".into()),browser_cookie_source:None,last_verified_at_ms:None,reconnect_required_at_ms:None};
        assert!(set_youtube_auth_config_locked(&paths,candidate,Some(before.credential_generation+1),Some(before.credential_fingerprint.clone())).is_err());
        let after=config::youtube_auth_revision(&paths).unwrap();assert_eq!(before.credential_generation,after.credential_generation);assert_eq!(before.credential_fingerprint,after.credential_fingerprint);
        for candidate in [config::YoutubeAuthConfig {netscape_cookie_json:None,browser_cookie_source:Some("firefox".into()),last_verified_at_ms:None,reconnect_required_at_ms:None},
            config::YoutubeAuthConfig {netscape_cookie_json:Some("synthetic".into()),browser_cookie_source:None,last_verified_at_ms:None,reconnect_required_at_ms:None}] {
            assert!(require_empty(&candidate).is_err());
        }
    }
    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test] fn wp0340_auth_grant_rejects_missing_relative_hash_and_oversize() {
        let temp=tempfile::tempdir().unwrap();let path=temp.path().join("cookies.json");std::fs::write(&path,b"[]").unwrap();
        let hash=format!("{:x}",Sha256::digest(b"[]"));
        assert!(read_granted_file(None,Some(&hash)).is_err());
        assert!(read_granted_file(Some(std::ffi::OsStr::new("relative.json")),Some(&hash)).is_err());
        assert!(read_granted_file(Some(path.as_os_str()),Some(&"0".repeat(64))).is_err());
        assert_eq!(read_granted_file(Some(path.as_os_str()),Some(&hash)).unwrap(),"[]");
        std::fs::write(&path,vec![b'x';MAX_BYTES as usize+1]).unwrap();
        assert!(read_granted_file(Some(path.as_os_str()),Some(&hash)).is_err());
        let paths=AppPaths::new(temp.path().to_path_buf());
        assert!(isolated_root(false,&paths,Some(temp.path().as_os_str())).is_err());
        assert!(isolated_root(true,&paths,None).is_err());
    }
}
