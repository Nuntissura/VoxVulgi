//! Explicit picture links use the same job, identity claims and capture port as crawling.
use super::*;

impl SurrealTrial {
    pub fn sourcebook_pictures_start(&self, run: &Value) -> std::result::Result<Value, String> {
        self.enqueue_sourcebook(run["items"][0]["page_link"].as_str().ok_or("Missing page link.")?,
            run["host_key"].as_str().ok_or("Missing site key.")?, 1, Some(run))
    }
}

pub(super) fn attach(vars: &mut Value, run: &Value, source_id: &str, job: &str) -> std::result::Result<(), String> {
    let mut request = run.clone();
    request["source_id"] = json!(source_id);
    request["job_id"] = json!(job);
    let mut params: Value = serde_json::from_str(vars["job"]["params_json"].as_str().unwrap_or_default()).map_err(|e| e.to_string())?;
    params["sb_picture_run"] = run["run_id"].clone();
    vars["job"]["params_json"] = json!(params.to_string());
    vars["picture_run"] = json!({"run_id":run["run_id"], "job_id":job, "request_json":request.to_string(),
        "items_json":run["items"].to_string(), "updated_at_ms":run["at_ms"]});
    Ok(())
}

struct Flight<'a> {
    ports: &'a SourcebookPorts,
    job: &'a str,
    stop: Option<FetchStop>,
}

impl Drop for Flight<'_> {
    fn drop(&mut self) { self.ports.fetch.job_end(self.job, self.stop.as_ref()); }
}

fn refused(item: &mut Value, reason: &str) {
    item["status"] = json!("refused");
    item["reason"] = json!(reason);
}

impl Flight<'_> {
    fn one(&mut self, a: &mut Acquisition<'_>, run: &Value, item: &mut Value, cancel: &dyn Fn() -> bool) -> Result<()> {
        let link = item["picture_link"].as_str().ok_or_else(|| failed("Missing picture link."))?.to_owned();
        let page = item["page_link"].as_str().ok_or_else(|| failed("Missing page link."))?.to_owned();
        let urls = std::slice::from_ref(&link);
        a.last_item_id = None;
        // The job source ID hashes its start URL. Each picture retains its own page separately.
        item["source_url"] = json!(a.source_url);
        item["source_id"] = run["source_id"].clone();
        match a.admit_candidate(&page, urls)? {
            ImageAdmission::Deleted => { refused(item, REMOVED); return Ok(()); }
            ImageAdmission::Existing => {
                let id = a.last_item_id.as_deref().ok_or_else(|| failed("This picture belongs to an unfinished transfer."))?;
                let rows = a.store.query("SELECT hash FROM type::record('sb_item', $item) WHERE removed != true AND hash != NONE;", json!({"item":id})).map_err(failed)?;
                let digest = rowset(&rows, 0)?.first().and_then(|v| v["hash"].as_str()).filter(|v| v.len() == 64)
                    .ok_or_else(|| failed("This library picture has no available Sourcebook hash."))?;
                let library = a.store.query("SELECT media_path FROM type::record('library_item', $item);", json!({"item":id})).map_err(failed)?;
                let path = rowset(&library, 0)?.first().and_then(|v| v["media_path"].as_str()).ok_or_else(|| failed("Picture file missing."))?;
                let path = Path::new(path).canonicalize()?;
                if a.in_store(&path) {
                    use std::io::Read;
                    let mut bytes = Vec::new();
                    std::fs::File::open(path)?.take(67_108_865).read_to_end(&mut bytes)?;
                    if bytes.len() > 67_108_864 || hex::encode(Sha256::digest(&bytes)) != digest {
                        return Err(failed("The stored picture no longer matches its capture."));
                    }
                    self.ports.capture.measure_picture(item, &bytes);
                }
                item["status"] = json!("known");
                item["scrape_id"] = json!(digest);
                item["item_id"] = json!(id);
                return Ok(());
            }
            ImageAdmission::Acquire => {}
        }
        let capture = &self.ports.capture;
        if let Err(message) = capture.picture_budget(run) { refused(item, &message); return Ok(()); }
        let (reply, requested) = self.ports.fetch.picture_get(self.job, &link, cancel);
        if requested {
            if let Err(message) = capture.picture_sent(run) {
                self.stop = Some(FetchStop { reason: StopReason::NotSaved, host: String::new(), wake_at_ms: None, rule: None, sentence: message.clone() });
                return Err(failed(message));
            }
        }
        let reply = reply.and_then(|r| self.ports.fetch.check_picture(&r).map(|_| r));
        let outcome = match reply {
            Ok(reply) => {
                let hash = hex::encode(Sha256::digest(&reply.body));
                let outcome = a.capture_picture(&page, &link, urls, &reply.body, &hash, "")?.ok_or_else(|| failed("Missing capture port."))?;
                if matches!(outcome, CaptureOutcome::Stored { .. } | CaptureOutcome::SecondFind) {
                    item["item_id"] = json!(a.last_item_id);
                    item["scrape_id"] = json!(hash);
                    capture.measure_picture(item, &reply.body);
                }
                outcome
            }
            Err(FetchFailure::Stop(s)) => CaptureOutcome::Stop(s),
            Err(FetchFailure::Skip {reason, sentence}) => CaptureOutcome::Skipped {reason, sentence},
        };
        match outcome {
            CaptureOutcome::Stored {..} => item["status"] = json!("new"),
            CaptureOutcome::SecondFind => item["status"] = json!("known"),
            CaptureOutcome::Skipped { sentence, .. } => refused(item, &sentence),
            CaptureOutcome::Stop(s) => {
                refused(item, &s.sentence);
                if matches!(s.reason, StopReason::Failed | StopReason::ShortFile | StopReason::NotSaved | StopReason::StoreConflict) {
                    item["status"] = json!("failed");
                }
                self.stop = Some(s);
            }
        }
        Ok(())
    }
}

pub(crate) fn run_pictures(store: &SurrealTrial, job: &str, attempt: i64, output: &Path, id: &str, cancel: &dyn Fn() -> bool) -> Result<Option<String>> {
    let mut a = Acquisition::new(store, job, attempt, output, None)?;
    let ports = a.sourcebook.clone().ok_or_else(|| failed("Sourcebook picture capture is unavailable."))?;
    let rows = store.query("SELECT request_json, items_json FROM type::record('sb_picture_run', $key) WHERE job_id = $job;",
        json!({"key":id, "job":job})).map_err(failed)?;
    let row = rowset(&rows, 0)?.first().ok_or_else(|| failed("The picture run does not own this job."))?;
    let run: Value = serde_json::from_str(row["request_json"].as_str().unwrap_or_default())?;
    let mut items: Value = serde_json::from_str(row["items_json"].as_str().unwrap_or_default())?;
    let count = items.as_array().map(Vec::len).filter(|n| (1..=50).contains(n)).ok_or_else(|| failed("Invalid picture run."))?;
    if run["run_id"] != id || run["job_id"] != job || run["source_id"].as_str() != a.sb_source_id.as_deref() { return Err(failed(SOURCEBOOK_REFUSED)); }
    a.subject_id = run["subject_id"].as_str().map(str::to_owned);
    a.event_id = run["event_id"].as_str().map(str::to_owned);
    a.start_source()?;
    if let Some(stop) = a.fetch_job_start()? { return Err(failed(stop.sentence)); }
    ports.fetch.job_start(job, cancel).map_err(|e| failed(match e { FetchFailure::Stop(s) => s.sentence, FetchFailure::Skip {sentence,..} => sentence }))?;
    let mut flight = Flight { ports: &ports, job, stop: None };
    let result = (|| -> Result<()> {
        for i in 0..count {
            if items[i]["status"] != "waiting" { continue; }
            if cancel() { return Err(failed("The picture run was cancelled.")); }
            if let Some(stop) = &flight.stop {
                refused(&mut items[i], &stop.sentence);
            } else if let Err(e) = flight.one(&mut a, &run, &mut items[i], cancel) {
                items[i]["status"] = json!("failed");
                items[i]["reason"] = json!(e.to_string());
            }
            a.abort()?;
            ports.capture.picture_update(&run, &mut items, i).map_err(failed)?;
        }
        Ok(())
    })();
    a.fetch_job_end(flight.stop.as_ref())?;
    result?;
    let saved = (0..count).filter(|&i| matches!(items[i]["status"].as_str(), Some("new" | "known"))).count();
    Ok((saved < count).then(|| format!("[media-image-partial:{}:{saved}] Check the picture run for reasons.", count - saved)))
}
