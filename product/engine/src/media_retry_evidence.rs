use crate::library::canonical_media_source;
use serde_json::Value;
use std::io;
use url::Url;

pub(crate) fn exact_response_uri(requested: &str, observed: &str) -> bool {
    match (Url::parse(requested), Url::parse(observed)) {
        (Ok(requested), Ok(observed)) => requested == observed,
        _ => false,
    }
}

fn transient_transport_error(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    let forbidden = [
        "http error 401", "http error 403", "http error 404", "http error 410",
        "http error 429", "http 401", "http 403", "http 404", "http 410", "http 429",
        "status code 401", "status code 403", "status code 404", "status code 410", "status code 429",
        "status code: 401", "status code: 403", "status code: 404", "status code: 410", "status code: 429",
        "unauthorized", "forbidden", "not found", "deleted",
        "private", "video unavailable", "video is unavailable", "content unavailable",
        "media unavailable", "provider unavailable", "content is not available",
        "requested format is not available", "unsupported url", "sign in", "login",
        "captcha", "challenge", "consent", "cookies", "cooldown", "rate limit", "too many requests",
        "po token", "potoken", "permission denied", "access denied", "disk full", "no space",
        "ffmpeg", "ffprobe", "unsupported format", "malformed", "unable to write",
        "failed writing", "write error", "not writable", "input/output error",
    ];
    if forbidden.iter().any(|word| message.contains(word)) {
        return false;
    }
    [
        "connection reset", "connection aborted", "remote end closed connection",
        "connection closed", "network is unreachable", "read timed out",
        "operation timed out", "connection timed out", "incomplete read", "incompleteread",
        "unexpected eof", "http error 500", "http error 502", "http error 503",
        "http error 504", "os error 10048", "winerror 10048",
    ]
    .iter()
    .any(|word| message.contains(word))
}

pub(crate) fn transient_body_error(error: &io::Error) -> bool {
    match error.kind() {
        io::ErrorKind::ConnectionReset
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::TimedOut
        | io::ErrorKind::UnexpectedEof => true,
        io::ErrorKind::Other => transient_transport_error(&error.to_string()),
        _ => false,
    }
}

fn http_url(value: &str) -> bool {
    Url::parse(value).is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
}

pub(crate) fn ytdlp_failure_verified(expected_url: &str, stdout: &[u8], stderr: &str) -> bool {
    let mut errors = stderr.lines().filter_map(|line| line.trim_start().strip_prefix("ERROR:"));
    if !errors.next().is_some_and(transient_transport_error) || !errors.all(transient_transport_error) {
        return false;
    }
    let mut records = stdout.split(|byte| *byte == b'\n')
        .filter_map(|line| line.strip_prefix(b"VV_MEDIA_PRE:"));
    let Some(info) = records.next().and_then(|record| serde_json::from_slice::<Value>(record).ok()) else {
        return false;
    };
    if records.next().is_some() || crate::archive_quality::selection(&info).is_err() {
        return false;
    }
    let Some(expected) = canonical_media_source(expected_url) else { return false; };
    let Some(observed) = info["webpage_url"].as_str().and_then(canonical_media_source) else {
        return false;
    };
    if expected.service != observed.service || expected.media_id != observed.media_id
        || !matches!(info["_type"].as_str(), None | Some("video"))
        || !info["id"].as_str().is_some_and(|id| !id.trim().is_empty())
    {
        return false;
    }
    if (expected.service == "youtube" && info["id"].as_str() != Some(expected.media_id.as_str()))
        || (expected.service == "tiktok" && info["id"].as_str() != expected.media_id.strip_prefix("video:"))
        || (expected.service == "instagram" && !expected.media_id.starts_with("post:")
            && !expected.media_id.starts_with("story:"))
    {
        return false;
    }
    if expected.service == "web" {
        let Ok(url) = Url::parse(expected_url) else { return false; };
        let host = url.host_str().unwrap_or_default();
        let provider_host = ["youtube.com", "youtu.be", "instagram.com", "tiktok.com"].iter()
            .any(|provider| host == *provider || host.ends_with(&format!(".{provider}")));
        let known_extractor = info["extractor_key"].as_str().is_some_and(|extractor| {
            !extractor.trim().is_empty() && !extractor.eq_ignore_ascii_case("generic")
        });
        if provider_host || !known_extractor {
            return false;
        }
    }

    let playable_video = |format: &Value| {
        format["vcodec"].as_str().is_some_and(|codec| !codec.is_empty() && codec != "none")
            && format["width"].as_u64().is_some_and(|width| width > 0)
            && format["height"].as_u64().is_some_and(|height| height > 0)
            && format["url"].as_str().is_some_and(http_url)
    };
    playable_video(&info)
        || info["requested_formats"].as_array().is_some_and(|formats| formats.iter().any(playable_video))
}

pub(crate) fn partial_video_demuxer(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        return Some("matroska");
    }
    if bytes.get(4..8) == Some(b"ftyp") && bytes.get(8..12).is_some_and(|brand| {
        matches!(brand, b"isom" | b"iso2" | b"iso5" | b"iso6" | b"mp41" | b"mp42" | b"avc1" | b"dash" | b"qt  " | b"M4V ")
    }) {
        return Some("mov");
    }
    if [0, 188, 376].into_iter().all(|offset| bytes.get(offset) == Some(&0x47)) {
        return Some("mpegts");
    }
    None
}

pub(crate) fn probed_video(stdout: &[u8]) -> bool {
    serde_json::from_slice::<Value>(stdout).ok().and_then(|info| {
        info["streams"].as_array().map(|streams| streams.iter().any(|stream| {
            stream["codec_type"].as_str() == Some("video")
                && stream["codec_name"].as_str().is_some_and(|codec| !codec.is_empty() && codec != "unknown")
                && stream["width"].as_u64().is_some_and(|width| width > 0)
                && stream["height"].as_u64().is_some_and(|height| height > 0)
                && stream["disposition"]["attached_pic"].as_u64() == Some(0)
        }))
    }).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ORIGINAL: &str = "https://www.youtube.com/watch?v=aBc123xYZ09";
    const TRANSIENT: &str = "ERROR: unable to download video data: Connection reset by peer";

    fn receipt() -> Value {
        json!({"id":"aBc123xYZ09", "webpage_url":ORIGINAL, "width":1920, "height":1080,
            "requested_formats":[{"vcodec":"avc1", "width":1920, "height":1080, "url":"https://media.example/file"}],
            "voxvulgi_archive_policy":{"schema_version":1,"best_available_short_side":1080}})
    }

    fn checked(info: &Value, failure: &str) -> bool {
        ytdlp_failure_verified(ORIGINAL, format!("VV_MEDIA_PRE:{info}\n").as_bytes(), failure)
    }

    #[test]
    fn wp0343_requires_an_exact_current_selection_and_transport_error() {
        assert!(checked(&receipt(), TRANSIENT));
        assert!(checked(&receipt(), "ERROR: unable to download video data: HTTP Error 503 Service Unavailable"));
        assert!(!ytdlp_failure_verified(ORIGINAL, b"", TRANSIENT));
        assert!(!checked(&receipt(), "WARNING: Connection reset by peer"));
        assert!(!checked(&receipt(), "ERROR: extraction failed for an unknown reason"));
        let mut wrong = receipt();
        wrong["webpage_url"] = json!("https://www.youtube.com/watch?v=zBc123xYZ09");
        assert!(!checked(&wrong, TRANSIENT));
        wrong = receipt();
        wrong["id"] = json!("zBc123xYZ09");
        assert!(!checked(&wrong, TRANSIENT));
        wrong = receipt();
        wrong["requested_formats"][0]["vcodec"] = json!("none");
        assert!(!checked(&wrong, TRANSIENT));
        wrong = receipt();
        wrong["_type"] = json!("playlist");
        assert!(!checked(&wrong, TRANSIENT));
    }

    #[test]
    fn wp0343_terminal_and_provider_errors_override_transient_words() {
        for failure in [
            "HTTP Error 404: Not Found", "HTTP Error 429: Too Many Requests", "HTTP Error 403",
            "Private video", "The video was deleted", "Sign in to confirm", "PO token unavailable",
            "ffmpeg error", "disk full", "login required", "CAPTCHA challenge",
            "failed writing destination: operation timed out",
        ] {
            assert!(!checked(&receipt(), &format!("{TRANSIENT}\nERROR: {failure}")), "{failure}");
        }
    }

    #[test]
    fn wp0343_http_retry_rejects_wrong_target_and_nonvideo_representations() {
        assert!(exact_response_uri("https://example.test/a", "https://example.test/a"));
        assert!(!exact_response_uri("https://example.test/a", "https://example.test/sign-in"));
        assert_eq!(partial_video_demuxer(b"<html>Blocked</html>"), None);
        assert_eq!(partial_video_demuxer(b"\0\0\0\x18ftypisom"), Some("mov"));
        assert!(!probed_video(br#"{"streams":[{"codec_type":"audio","codec_name":"aac"}]}"#));
        assert!(!probed_video(br#"{"streams":[{"codec_type":"video","codec_name":"mjpeg","width":16,"height":16,"disposition":{"attached_pic":1}}]}"#));
        assert!(probed_video(br#"{"streams":[{"codec_type":"video","codec_name":"h264","width":16,"height":16,"disposition":{"attached_pic":0}}]}"#));
        assert!(transient_body_error(&io::Error::from(io::ErrorKind::UnexpectedEof)));
        assert!(!transient_body_error(&io::Error::from(io::ErrorKind::PermissionDenied)));
    }

    #[test]
    fn wp0343_generic_web_extraction_needs_a_site_specific_identity() {
        let mut info = receipt();
        let page = "https://vimeo.com/468468468";
        info["webpage_url"] = json!(page);
        info["id"] = json!("468468468");
        info["extractor_key"] = json!("Generic");
        assert!(!ytdlp_failure_verified(page, format!("VV_MEDIA_PRE:{info}\n").as_bytes(), TRANSIENT));
        info["extractor_key"] = json!("Vimeo");
        assert!(ytdlp_failure_verified(page, format!("VV_MEDIA_PRE:{info}\n").as_bytes(), TRANSIENT));
    }
}
