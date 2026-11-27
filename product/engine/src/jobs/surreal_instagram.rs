use super::{
    instagram_asset_source_url, instagram_username_from_url,
    run_trial_provider_command, transfer_trial_provider_asset, CommandRunError,
    InstagramEnumeratedItem, InstagramProfileEnumeration, TrialAssetKind,
};
use crate::library::{canonical_media_source, CanonicalMediaSource};
use crate::paths::AppPaths;
use crate::{cmd, tools, EngineError, Result};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::Duration;
use url::Url;

type IndexedAsset = (String, Option<String>, Option<i64>);

pub(super) fn verify_saved_session(paths: &AppPaths, url: &str) -> Result<()> {
    let url = instagram_url(url)?;
    let username = instagram_username_from_url(url.as_str())
        .filter(|_| segments(&url).len() == 1)
        .ok_or_else(|| provider_error("Instagram sign-in verification requires a profile URL"))?;
    let result = enumerate(paths, 90, true, None, &|| false, |command| {
        command.arg("--profile").arg(&username);
    })?;
    if !result.profile.username.eq_ignore_ascii_case(&username) {
        return Err(provider_error("Instagram provider returned a different profile"));
    }
    Ok(())
}

pub(crate) fn trial_instagram_single_sources(
    paths: &AppPaths,
    url: &str,
    auth_required: bool,
    canceled: &dyn Fn() -> bool,
) -> Result<Vec<String>> {
    let (source, assets) = resolve_single(paths, url, auth_required, None, canceled)?;
    if source.media_id.contains(":asset:") {
        return Ok(vec![exact_asset(&source, &assets)?
            .source
            .canonical_url
            .clone()]);
    }
    Ok(assets
        .into_iter()
        .map(|asset| asset.source.canonical_url)
        .collect())
}

pub(crate) fn trial_instagram_download(
    paths: &AppPaths,
    url: &str,
    id: &str,
    output: &Path,
    auth_required: bool,
    subscription_session: Option<&str>,
    canceled: &dyn Fn() -> bool,
) -> Result<PathBuf> {
    let (source, assets) = resolve_single(paths, url, auth_required, subscription_session, canceled)?;
    let asset = exact_asset(&source, &assets)?;
    transfer_trial_provider_asset(paths, &asset.download_url, id, output, canceled, asset.kind)
}

pub(crate) fn trial_instagram_refresh_capabilities(
    paths: &AppPaths,
    url: &str,
    include_posts: bool,
    include_reels: bool,
    include_stories: bool,
    auth_required: bool,
    subscription_session: Option<&str>,
    canceled: &dyn Fn() -> bool,
) -> Result<Vec<IndexedAsset>> {
    let url = instagram_url(url)?;
    let username = instagram_username_from_url(url.as_str())
        .filter(|_| segments(&url).len() == 1)
        .ok_or_else(|| provider_error("Instagram refresh requires a profile URL"))?;
    if !(include_posts || include_reels || include_stories) {
        return Err(provider_error(
            "Instagram refresh must include posts, reels, or stories",
        ));
    }
    if include_stories && !auth_required {
        return Err(provider_error(
            "Instagram login required: select authenticated access for story refreshes",
        ));
    }
    let enumeration = enumerate(paths, 10 * 60, auth_required, subscription_session, canceled, |command| {
        command.arg("--profile").arg(&username);
        if include_posts {
            command.arg("--include-posts");
        }
        if include_reels {
            command.args(["--include-reels", "--public-reels-page"]);
        }
        if include_stories {
            command.arg("--include-stories");
        }
    })?;
    if !enumeration.profile.username.eq_ignore_ascii_case(&username) {
        return Err(provider_error(
            "Instagram provider returned a different profile",
        ));
    }
    complete_index(enumeration)
}

pub(crate) fn complete_index(enumeration: InstagramProfileEnumeration) -> Result<Vec<IndexedAsset>> {
    require_capabilities(&enumeration)?;
    if !enumeration.source_complete {
        return Err(provider_error(
            "Source incomplete: Instagram profile enumeration did not finish",
        ));
    }
    let mut items = enumeration.items;
    items.sort_by(|left, right| {
        right
            .published_at_ms
            .cmp(&left.published_at_ms)
            .then_with(|| left.media_id.cmp(&right.media_id))
    });
    let sink = crate::surreal_provider_metadata::metadata_sink_for_current_thread();
    let mut metadata = Vec::new();
    let mut result = Vec::new();
    for item in items {
        let assets = resolved_assets(&item)?;
        let count = assets.len();
        for (index, asset) in assets.into_iter().enumerate() {
            let title = item.title.as_ref().map(|title| {
                if count > 1 {
                    format!("{title} [{}/{count}]", index + 1)
                } else {
                    title.clone()
                }
            });
            if let Some(sink) = sink.as_deref() {
                // What the profile index reported about this asset
                // (`profile_<kind>_<media kind>_enumeration`), as the SQLite refresh stored it.
                metadata.push(crate::provider_metadata::ProviderMetadataObservation {
                    service: "instagram".to_string(),
                    media_id: asset.source.media_id.clone(),
                    raw_title: item.title.clone().or_else(|| item.description.clone()),
                    uploader_id: Some(item.creator_id.clone()),
                    uploader_name: Some(item.creator_name.clone()),
                    canonical_url: Some(asset.source.canonical_url.clone()),
                    source_url: sink.source_page_url().map(str::to_string),
                    published_at_ms: item.published_at_ms,
                    thumbnail_url: item.thumbnail_url.clone(),
                    provider_name: "instaloader".to_string(),
                    provider_version: Some(enumeration.provider_version.clone()),
                    capability_epoch: 1,
                    quality: crate::provider_metadata::ProviderMetadataQuality::RemoteCanonical,
                    source_operation: format!(
                        "profile_{}_{}_enumeration",
                        item.kind,
                        match asset.kind {
                            TrialAssetKind::Video => "video",
                            TrialAssetKind::Image => "image",
                        }
                    ),
                    source_job_id: Some(sink.job_id().to_string()),
                    source_subscription_id: sink.subscription_id().map(str::to_string),
                    observed_at_ms: crate::surreal_trial_work_store::now_ms(),
                });
            }
            result.push((asset.source.canonical_url, title, item.published_at_ms));
        }
    }
    // The whole index is verified before any of it is stored; a failed write fails the refresh.
    if let Some(sink) = sink.as_deref() {
        sink.upsert_enumeration(metadata)?;
    }
    Ok(result)
}

fn resolve_single(
    paths: &AppPaths,
    url: &str,
    auth_required: bool,
    subscription_session: Option<&str>,
    canceled: &dyn Fn() -> bool,
) -> Result<(CanonicalMediaSource, Vec<ResolvedAsset>)> {
    let url = instagram_url(url)?;
    let parts = segments(&url);
    let source = canonical_instagram_source(url.as_str())?;
    let enumeration = match parts.as_slice() {
        [kind @ ("p" | "reel" | "reels" | "tv"), shortcode] if valid_shortcode(shortcode) => {
            let kind = if matches!(*kind, "reel" | "reels") {
                "reel"
            } else {
                "post"
            };
            enumerate(paths, 180, auth_required, subscription_session, canceled, |command| {
                command
                    .arg("--post-shortcode")
                    .arg(shortcode)
                    .arg("--post-kind")
                    .arg(kind);
            })?
        }
        ["stories", username, id]
            if !id.is_empty()
                && id.bytes().all(|b| b.is_ascii_digit())
                && username.len() <= 30
                && username
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_')) =>
        {
            if !auth_required {
                return Err(provider_error(
                    "Instagram login required: select authenticated access for story downloads",
                ));
            }
            enumerate(paths, 180, auth_required, subscription_session, canceled, |command| {
                command
                    .arg("--profile")
                    .arg(username)
                    .arg("--include-stories");
            })?
        }
        _ => {
            return Err(provider_error(
                "Instagram download requires a post, reel, or individual story URL",
            ))
        }
    };
    require_capabilities(&enumeration)?;
    let parent_id = source.media_id.split(":asset:").next().unwrap_or_default();
    let mut matching = enumeration.items.iter().filter(|item| {
        canonical_media_source(&item.source_url).is_some_and(|candidate| {
            candidate.service == "instagram" && candidate.media_id == parent_id
        })
    });
    let item = matching
        .next()
        .ok_or_else(|| provider_error("Instagram provider did not return the requested media"))?;
    if matching.next().is_some() {
        return Err(provider_error(
            "Instagram provider returned duplicate requested media",
        ));
    }
    Ok((source, resolved_assets(item)?))
}

pub(crate) struct ResolvedAsset {
    pub(crate) source: CanonicalMediaSource,
    pub(crate) download_url: String,
    pub(crate) kind: TrialAssetKind,
}

pub(crate) fn resolved_assets(item: &InstagramEnumeratedItem) -> Result<Vec<ResolvedAsset>> {
    if item.assets.is_empty() {
        return Err(provider_error(
            "Instagram provider returned no downloadable assets",
        ));
    }
    let mut assets = item.assets.iter().collect::<Vec<_>>();
    assets.sort_by_key(|asset| asset.asset_index);
    assets
        .into_iter()
        .enumerate()
        .map(|(index, asset)| {
            if asset.asset_index != index {
                return Err(provider_error(
                    "Instagram provider returned missing or duplicate carousel positions",
                ));
            }
            let kind = match asset.media_kind.as_str() {
                "video" => TrialAssetKind::Video,
                "image" => TrialAssetKind::Image,
                _ => {
                    return Err(provider_error(
                        "Instagram provider returned an unsupported asset kind",
                    ))
                }
            };
            let source = instagram_asset_source_url(&item.source_url, index, item.assets.len())?;
            Ok(ResolvedAsset {
                source: canonical_instagram_source(&source)?,
                download_url: trusted_cdn_url(&asset.download_url)?,
                kind,
            })
        })
        .collect()
}

pub(crate) fn exact_asset<'a>(
    source: &CanonicalMediaSource,
    assets: &'a [ResolvedAsset],
) -> Result<&'a ResolvedAsset> {
    assets
        .iter()
        .find(|asset| asset.source.media_id == source.media_id)
        .ok_or_else(|| {
            provider_error("Instagram provider did not return the exact requested asset")
        })
}

pub(crate) fn canonical_instagram_source(raw: &str) -> Result<CanonicalMediaSource> {
    let url = instagram_url(raw)?;
    let mut requested_assets = url.query_pairs().filter(|(key, _)| key == "vv_asset");
    if let Some((_, value)) = requested_assets.next() {
        if value.parse::<usize>().is_err() || requested_assets.next().is_some() {
            return Err(provider_error("Invalid Instagram carousel position"));
        }
    }
    canonical_media_source(url.as_str())
        .filter(|source| source.service == "instagram")
        .ok_or_else(|| provider_error("Invalid Instagram source"))
}

pub(crate) fn instagram_url(raw: &str) -> Result<Url> {
    Url::parse(raw)
        .ok()
        .filter(|url| {
            url.scheme() == "https"
                && url.port().is_none()
                && url.username().is_empty()
                && url.password().is_none()
                && matches!(
                    url.host_str(),
                    Some("instagram.com" | "www.instagram.com" | "m.instagram.com")
                )
        })
        .ok_or_else(|| provider_error("Invalid Instagram HTTPS URL"))
}

pub(crate) fn segments(url: &Url) -> Vec<&str> {
    url.path()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect()
}

pub(crate) fn valid_shortcode(shortcode: &str) -> bool {
    !shortcode.is_empty()
        && shortcode.len() <= 32
        && shortcode
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn trusted_cdn_url(raw: &str) -> Result<String> {
    Url::parse(raw)
        .ok()
        .filter(|url| {
            url.scheme() == "https"
                && url.port().is_none()
                && url.username().is_empty()
                && url.password().is_none()
                && url.host_str().is_some_and(|host| {
                    host.ends_with(".cdninstagram.com") || host.ends_with(".fbcdn.net")
                })
        })
        .map(|url| url.to_string())
        .ok_or_else(|| provider_error("Instagram provider returned an asset outside its media CDN"))
}

pub(crate) fn require_capabilities(enumeration: &InstagramProfileEnumeration) -> Result<()> {
    if enumeration.capability_errors.is_empty() {
        return Ok(());
    }
    let mut errors = enumeration
        .capability_errors
        .iter()
        .map(|(kind, error)| format!("{kind}: {error}"))
        .collect::<Vec<_>>();
    errors.sort();
    Err(provider_error(format!(
        "Source incomplete: Instagram capability enumeration failed: {}",
        errors.join("; ").chars().take(1500).collect::<String>()
    )))
}

fn provider_slot(canceled: &dyn Fn() -> bool) -> Result<MutexGuard<'static, ()>> {
    static SLOT: Mutex<()> = Mutex::new(());
    loop {
        if canceled() {
            return Err(EngineError::JobInterruptedByShutdown);
        }
        match SLOT.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(100)),
            Err(TryLockError::Poisoned(_)) => {
                return Err(provider_error("Instagram provider lock was poisoned"));
            }
        }
    }
}

pub(crate) fn enumerate(
    paths: &AppPaths,
    timeout_secs: u64,
    auth_required: bool,
    subscription_session: Option<&str>,
    canceled: &dyn Fn() -> bool,
    configure: impl FnOnce(&mut Command),
) -> Result<InstagramProfileEnumeration> {
    let subscription_cookie = subscription_session.map(|id| stage_subscription_cookie(paths, id)).transpose()?;
    let global_cookie = (auth_required && subscription_cookie.is_none())
        .then(|| trial_cookie_config_path(paths)).transpose()?;
    let _slot = provider_slot(canceled)?;
    let provider = tools::ensure_instagram_provider(paths)?;
    let mut command = cmd::command(tools::python_venv_python_path(paths)?);
    command
        .arg(tools::stage_instagram_profile_enumerator(paths)?)
        .env("PYTHONNOUSERSITE", "1");
    if let Some(module_path) = provider.module_path {
        command.env(tools::INSTALOADER_MODULE_ENV, module_path);
    }
    configure(&mut command);
    if let Some(auth_config) = subscription_cookie.as_ref().map(|cookie| &cookie.0).or(global_cookie.as_ref()) {
        command.arg("--verified-auth-cookie-config").arg(auth_config);
    }
    let output = run_trial_provider_command(paths, &mut command, timeout_secs, canceled).map_err(
        |error| match error {
            CommandRunError::Canceled => EngineError::JobInterruptedByShutdown,
            other => provider_error(format!(
                "Instagram profile provider process failed: {other:?}"
            )),
        },
    )?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        return Err(provider_error(format!(
            "Instagram provider failed: {}",
            detail.trim().chars().take(1500).collect::<String>()
        )));
    }
    let line = output
        .stdout
        .split(|byte| *byte == b'\n')
        .rev()
        .find(|line| !line.iter().all(u8::is_ascii_whitespace))
        .ok_or_else(|| provider_error("Instagram provider returned no structured output"))?;
    let enumeration: InstagramProfileEnumeration = serde_json::from_slice(line)
        .map_err(|_| provider_error("Instagram provider returned invalid structured output"))?;
    let expected = &crate::pinned_dependency_manifest::manifest()
        .instagram_profile_enumerator
        .version;
    if enumeration.provider_version != *expected {
        return Err(provider_error("Instagram profile provider version drift"));
    }
    Ok(enumeration)
}

fn trial_cookie_config_path(paths: &AppPaths) -> Result<PathBuf> {
    let error = || provider_error(
        "Instagram login required: provide a cookie header inside the isolated trial profile",
    );
    let profile = paths.base_dir.canonicalize().map_err(|_| error())?;
    let auth_config = paths.instagram_global_auth_cookie_secret_path().canonicalize().map_err(|_| error())?;
    if !auth_config.starts_with(profile) || !auth_config.is_file() {
        return Err(error());
    }
    Ok(auth_config)
}

struct SubscriptionCookie(PathBuf);

impl Drop for SubscriptionCookie {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn stage_subscription_cookie(paths: &AppPaths, id: &str) -> Result<SubscriptionCookie> {
    let cookie = super::surreal_subscription_cookie(paths, "instagram", id)
        .map_err(|_| provider_error("Could not read the isolated Instagram subscription session"))?
        .ok_or_else(|| provider_error("Instagram login required: reconnect this subscription in the isolated profile"))?;
    let parent = paths.base_dir.canonicalize()?;
    let directory = crate::surreal_copy_destination::isolated_child_directory(&parent, "secrets")?;
    let path = directory.join(format!("instagram_subscription_{}.cookie.txt", uuid::Uuid::new_v4()));
    crate::persistence::atomic_write_private_text(&path, &cookie)?;
    Ok(SubscriptionCookie(path))
}

fn provider_error(message: impl Into<String>) -> EngineError {
    EngineError::InstallFailed(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn carousel() -> Value {
        json!({
            "media_id": "1",
            "kind": "reel",
            "source_url": "https://www.instagram.com/reel/Example/",
            "title": "Example title",
            "creator_id": "2",
            "creator_name": "fixture",
            "published_at_ms": 200,
            "assets": [
                {"asset_index": 1, "media_kind": "video", "download_url": "https://scontent.cdninstagram.com/media.mp4"},
                {"asset_index": 0, "media_kind": "image", "download_url": "https://scontent.cdninstagram.com/image.jpg"}
            ]
        })
    }

    #[test]
    fn instagram_trial_refresh_requires_complete_coverage_and_keeps_exact_carousel_identity() {
        let mut enumeration: InstagramProfileEnumeration = serde_json::from_value(json!({
            "provider_version": "4.15.3",
            "profile": {"id": "2", "username": "fixture", "source_url": "https://www.instagram.com/fixture/"},
            "items": [carousel()],
            "source_complete": true
        })).unwrap();
        assert_eq!(
            complete_index(enumeration.clone()).unwrap(),
            vec![
                (
                    "https://www.instagram.com/p/Example/?vv_asset=0".into(),
                    Some("Example title [1/2]".into()),
                    Some(200)
                ),
                (
                    "https://www.instagram.com/p/Example/?vv_asset=1".into(),
                    Some("Example title [2/2]".into()),
                    Some(200)
                ),
            ]
        );
        enumeration
            .capability_errors
            .insert("reels".into(), "login required".into());
        assert!(complete_index(enumeration.clone())
            .unwrap_err()
            .to_string()
            .contains("login required"));
        enumeration.capability_errors.clear();
        enumeration.source_complete = false;
        assert!(complete_index(enumeration).is_err());
    }

    #[test]
    fn instagram_trial_rejects_nonmatching_carousel_and_nonprovider_cdn() {
        let mut item: InstagramEnumeratedItem = serde_json::from_value(carousel()).unwrap();
        let assets = resolved_assets(&item).unwrap();
        let post = canonical_instagram_source("https://www.instagram.com/reel/Example/").unwrap();
        let video =
            canonical_instagram_source("https://www.instagram.com/reel/Example/?vv_asset=1")
                .unwrap();
        assert!(exact_asset(&post, &assets).is_err());
        assert!(matches!(
            exact_asset(&video, &assets).unwrap().kind,
            TrialAssetKind::Video
        ));
        item.assets[0].download_url = "https://cdninstagram.com.example.com/media.mp4".into();
        assert!(resolved_assets(&item).is_err());
        item.assets[0].asset_index = 3;
        assert!(resolved_assets(&item).is_err());
    }

    #[test]
    fn instagram_trial_image_requires_a_decodable_exact_media_response() {
        let fixture = hex::decode("89504e470d0a1a0a0000000d4948445200000001000000010804000000b51c0c020000000b4944415478da6364f80f00010501012718e3660000000049454e44ae426082").unwrap();
        let root = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(root.path().join("state"));
        let output = root.path().join("output");
        for (payload, expected_kind, expected_success) in [
            (fixture.clone(), TrialAssetKind::Image, true),
            (fixture[..8].to_vec(), TrialAssetKind::Image, false),
            (fixture.clone(), TrialAssetKind::Video, false),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let server = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                socket.read(&mut [0; 4096]).unwrap();
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", payload.len()).unwrap();
                socket.write_all(&payload).unwrap();
            });
            let url = format!("http://{address}/fixture.png");
            let result = transfer_trial_provider_asset(
                &paths,
                &url,
                "asset",
                &output,
                &|| false,
                expected_kind,
            );
            server.join().unwrap();
            if expected_success {
                let path = result.unwrap();
                assert_eq!(path.extension().and_then(|ext| ext.to_str()), Some("png"));
                assert_eq!(std::fs::read(path).unwrap(), fixture);
            } else {
                assert!(result.is_err());
            }
        }
        assert_eq!(std::fs::read_dir(output).unwrap().count(), 1);
        assert!(!paths.base_dir.join("db/app.sqlite").exists());
    }
}
