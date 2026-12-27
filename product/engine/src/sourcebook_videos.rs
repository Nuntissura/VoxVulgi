//! Public video search uses the Video Archiver's flat metadata and library preflight.
use crate::{jobs, paths::AppPaths, jobs::playlist_index, surreal_trial::SurrealTrial};
use serde_json::{json, Value};
use std::collections::HashSet;

const WATCH: &str = "https://www.youtube.com/watch?v=";

fn valid_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

pub fn valid_url(url: &str) -> bool {
    url.strip_prefix(WATCH).is_some_and(valid_id)
}

pub struct VideoRequest {
    pub actor: String,
    pub verified: bool,
    pub day_key: Option<String>,
    pub day: u32,
    pub limit_count: u64,
    pub subject_id: String,
    pub url: String,
    pub operation_id: String,
}

impl VideoRequest {
    pub(crate) fn attribution(&self, job_id: &str) -> Value {
        json!({"actor": format!("~{}", self.actor), "verified": self.verified,
            "day_key": self.day_key, "day": self.day, "limit_count": self.limit_count,
            "subject_id": self.subject_id, "url": self.url, "job_id": job_id,
            "record_key": format!("toolbox_video.{}", self.operation_id)})
    }
}

fn flat_results(entries: impl Iterator<Item = Value>, limit: usize) -> Vec<Value> {
    let mut ids = HashSet::new();
    let mut rows = Vec::new();
    for entry in entries {
        let Some(id) = entry["id"].as_str().or_else(|| entry["url"].as_str()?.strip_prefix(WATCH)) else { continue };
        if !valid_id(id) || !ids.insert(id.to_owned()) { continue; }
        let label = |field: &str| entry[field].as_str().map(|s| s.chars().take(400).collect::<String>());
        let duration = entry["duration"].as_f64().or_else(|| entry["duration_s"].as_f64()).filter(|d| *d >= 0.);
        rows.push(json!({"url": format!("{WATCH}{id}"), "title": label("title"),
            "channel": label("channel").or_else(|| label("uploader")), "duration_s": duration}));
        if rows.len() == limit { break; }
    }
    rows
}

pub fn fixture(body: &[u8], limit: usize) -> Result<Vec<Value>, String> {
    let response: Value = serde_json::from_slice(body).map_err(|_| "Invalid video fixture.")?;
    let entries = response["results"].as_array().ok_or("Missing video fixture results.")?;
    Ok(flat_results(entries.iter().cloned(), limit))
}

pub fn search(paths: &AppPaths, query: &str, limit: usize, cancel: &dyn Fn() -> bool) -> (u32, Option<u16>, Result<Vec<Value>, String>) {
    if !(1..=20).contains(&limit) || query.trim().is_empty() || query.contains('\0') {
        return (0, None, Err("Supply a query and a limit between 1 and 20.".into()));
    }
    let Ok(engine) = crate::download_engines::verify_packaged(paths) else {
        return (0, None, Err("The packaged yt-dlp is missing or failed verification.".into()));
    };
    if cancel() { return (0, None, Err("Video search canceled.".into())); }
    let args = playlist_index::flat_metadata_args(&format!("ytsearch{limit}:{query}"), Some(limit));
    let mut command = crate::cmd::command(engine.program);
    command.args(["--ignore-config", "--no-cache-dir", "--no-plugin-dirs", "--retries", "0", "--extractor-retries", "0"]).args(args);
    let out = match jobs::run_trial_provider_command(paths, &mut command, 30, cancel) {
        Ok(out) => out,
        Err(jobs::CommandRunError::Spawn(_)) => return (0, None, Err("The packaged video search could not start.".into())),
        _ => return (1, None, Err("YouTube search failed or was interrupted. Check the YouTube provider.".into())),
    };
    if let Some(status) = refusal(&out.stderr) {
        return (1, Some(status), Err("YouTube refused the search.".into()));
    }
    if !out.status.success() { return (1, None, Err("YouTube search failed.".into())); }
    (1, None, parse_output(&out.stdout, limit))
}

fn refusal(stderr: &[u8]) -> Option<u16> {
    use crate::youtube_protection::{classify_youtube_outcome, DownloaderOutcomeClass};
    let text = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    if text.contains("http error 403") || (text.contains("sign in to confirm") && text.contains("not a bot")) {
        Some(403)
    } else if text.contains("http error 503") {
        Some(503)
    } else if classify_youtube_outcome(Some(&text)) == DownloaderOutcomeClass::RateLimited {
        Some(429)
    } else {
        None
    }
}

fn parse_output(stdout: &[u8], limit: usize) -> Result<Vec<Value>, String> {
    let entries = stdout.split(|b| *b == b'\n').filter(|s| !s.iter().all(u8::is_ascii_whitespace))
        .map(serde_json::from_slice::<Value>).collect::<Result<Vec<_>, _>>()
        .map_err(|_| "The video provider returned unreadable search data.")?;
    Ok(flat_results(entries.into_iter(), limit))
}

pub fn mark_held(store: &SurrealTrial, paths: &AppPaths, rows: &mut [Value]) -> Result<(), String> {
    if rows.is_empty() { return Ok(()); }
    let urls = rows.iter().map(|row| row["url"].as_str().filter(|url| valid_url(url))
        .map(str::to_owned).ok_or("Invalid video search cache URL.")).collect::<Result<Vec<_>,_>>()?;
    let states = store.desktop_download_preflight(paths, &urls)?;
    if states.len() != rows.len() { return Err("Incomplete video library preflight.".into()); }
    for (row, state) in rows.iter_mut().zip(states) {
        row["held"] = json!(state.status == "present");
        row["library_status"] = json!(state.status);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wp0373_flat_results_use_only_canonical_videos_and_never_repeat() {
        assert_eq!(refusal(b"ERROR: HTTP Error 403: Forbidden"), Some(403));
        assert_eq!(refusal(b"ERROR: HTTP Error 429: Too Many Requests"), Some(429));
        assert_eq!(refusal(b"ERROR: HTTP Error 503: Unavailable"), Some(503));
        assert_eq!(refusal(b"ERROR: search failed"), None);
        let entries = vec![json!({"id":"bad#id"}), json!({"id":"VVfixture01","url":"https://other.invalid",
            "title":"한글","uploader":"A","duration":12}), json!({"id":"VVfixture01"}), json!({"id":"VVfixture02"})];
        let rows = flat_results(entries.into_iter(), 2);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["url"], "https://www.youtube.com/watch?v=VVfixture01");
        assert_eq!(rows[0]["channel"], "A");
        assert_eq!(rows[0]["title"], "한글");
        assert_eq!(rows[1]["url"], "https://www.youtube.com/watch?v=VVfixture02");
        assert!(!valid_url("https://www.youtube.com/watch?v=VVfixture01&list=a"));
        assert!(!valid_url("https://foo.invalid/?v=VVfixture01"));
        let fixture_rows = fixture(&serde_json::to_vec(&json!({"results":rows})).unwrap(), 1).unwrap();
        assert_eq!(fixture_rows, rows[..1]);
    }
}
