//! Fixed API destinations only. Fixture traffic uses the same address gate without headers.
use super::*;
use ureq::{RequestBuilder, typestate::WithoutBody};

pub enum PictureApi {
    Naver(String, String),
    Brave(String),
    Fixture,
}

pub trait PictureProvider {
    fn endpoint(&self, input: &Value) -> Result<Url, SbError>;
    fn results(&self, body: &[u8]) -> Result<Vec<Value>, SbError>;
}

fn provider_error() -> SbError {
    SbError::new(ErrorCode::NotReady, "Search did not return valid results. Check the provider settings.")
}

fn dimension(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

fn link(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| s.chars().count() <= 2048 && rules::parse(s).is_some())
}

impl PictureApi {
    pub(super) fn attach(&self, req: RequestBuilder<WithoutBody>) -> RequestBuilder<WithoutBody> {
        match self {
            Self::Naver(id, secret) => req.header("X-Naver-Client-Id", id.as_str()).header("X-Naver-Client-Secret", secret.as_str()),
            Self::Brave(token) => req.header("X-Subscription-Token", token.as_str()),
            Self::Fixture => req,
        }
    }

    fn contains_key(&self, value: &str) -> bool {
        match self {
            Self::Naver(id, secret) => value.contains(id.as_str()) || value.contains(secret.as_str()),
            Self::Brave(token) => value.contains(token.as_str()),
            Self::Fixture => false,
        }
    }
}

impl PictureProvider for PictureApi {
    fn endpoint(&self, input: &Value) -> Result<Url, SbError> {
        if self.contains_key(&input.to_string()) { return Err(provider_error()); }
        let query = input["query"].as_str().ok_or_else(|| SbError::invalid_input("A search query is required."))?;
        let page = input["page"].as_u64().unwrap_or(1);
        let limit = input["limit"].as_u64().unwrap_or(20);
        if !(1..=50).contains(&page) || !(1..=20).contains(&limit) {
            return Err(SbError::invalid_input("Send page 1 to 50 and limit 1 to 20."));
        }
        let mut url = match self {
            Self::Naver(..) => rules::parse("https://openapi.naver.com/v1/search/image.json"),
            Self::Brave(_) if page != 1 => return Err(SbError::invalid_input("Brave image search has one page. Change the query to search further.")),
            Self::Brave(_) => rules::parse("https://api.search.brave.com/res/v1/images/search"),
            Self::Fixture => input["fixture_url"].as_str().and_then(rules::parse),
        }.ok_or_else(|| SbError::invalid_input("A fixture search requires its fixture URL."))?;
        match self {
            Self::Naver(..) => {
                url.query_pairs_mut().append_pair("query",query).append_pair("display",&limit.to_string()).append_pair("start",&((page - 1) * limit + 1).to_string());
            }
            _ => {
                let mut args = url.query_pairs_mut();
                args.append_pair("q",query).append_pair("count",&limit.to_string());
                if matches!(self, Self::Fixture) { args.append_pair("page",&page.to_string()); }
                for (field, param) in [("market","country"), ("locale","search_lang")] {
                    if let Some(s) = input[field].as_str() { args.append_pair(param,s); }
                }
            }
        }
        Ok(url)
    }

    fn results(&self, body: &[u8]) -> Result<Vec<Value>, SbError> {
        let reply: Value = serde_json::from_slice(body).map_err(|_| provider_error())?;
        let naver = matches!(self, Self::Naver(..));
        let list = reply[if naver { "items" } else { "results" }].as_array().ok_or_else(provider_error)?;
        let mut rows = vec![];
        for item in list.iter().take(20) {
            let (src, page, w, h) = if naver {
                (&item["link"], None, &item["sizewidth"], &item["sizeheight"])
            } else {
                let props = &item["properties"];
                (&props["url"], link(&item["url"]), &props["width"], &props["height"])
            };
            let Some(picture) = link(src) else { continue };
            let title: String = item["title"].as_str().unwrap_or_default().chars().take(400).collect();
            if [picture, page.unwrap_or_default(), &title].iter().any(|s| self.contains_key(s)) { return Err(provider_error()); }
            rows.push(json!({"picture_link":picture,"page_link":page,"width":dimension(w),"height":dimension(h),"title":title}));
        }
        if rows.is_empty() && !list.is_empty() { return Err(provider_error()); }
        Ok(rows)
    }
}

impl Fetcher {
    /// One packaged yt-dlp flat search holds the YouTube page permit until its process exits.
    pub fn video_search(&self, cancel: &dyn Fn() -> bool,
        launch: impl FnOnce() -> (u32, Option<u16>, Result<Vec<Value>, SbError>)) -> (u32, Result<Vec<Value>, SbError>) {
        const SITE: &str = "www.youtube.com";
        let mut sent = 0;
        let run = || {
            if !self.precheck.policy().public {
                return Err(SbError::new(ErrorCode::NotPermitted, "Video search needs a live profile."));
            }
            let check = || {
                self.live_allowed()?;
                if fetch_paused(self.store.as_ref())? || cancel() {
                    return Err(SbError::new(ErrorCode::Cancelled, "Search interrupted or paused."));
                }
                Ok(())
            };
            check()?;
            self.free().map_err(|_| SbError::new(ErrorCode::NotReady, "Too little space for a search."))?;
            self.catch_up(SITE).map_err(|e| SbError::new(ErrorCode::StoreRefused, e))?;
            let start = Instant::now();
            let permit = self.gate.acquire(SITE, PAGE, &|| cancel() || start.elapsed() >= Duration::from_secs(5));
            self.flush_changes();
            let _permit = permit.map_err(|refusal| match self.gate_refused(SITE, refusal) {
                FetchFailure::Stop(stop) => SbError::new(ErrorCode::Busy, stop.sentence)
                    .with_retry_after(stop.wake_at_ms.map_or(3000, |wake| (wake - self.clock.wall_ms()).max(1) as u64)),
                _ => provider_error(),
            })?;
            check()?;
            let (count, status, result) = launch();
            sent = count;
            if let Some(code @ (403 | 429 | 503)) = status {
                let until = self.refused(SITE, code, None, code == 403).map_err(|_| provider_error())?;
                return Err(SbError::new(ErrorCode::Busy, format!("YouTube refused the search. Wait until {}.", utc_text(until)))
                    .with_retry_after((until - self.clock.wall_ms()).max(1) as u64));
            }
            if sent > 0 && result.is_ok() { self.succeeded(SITE).map_err(|_| provider_error())?; }
            result
        };
        let result = run();
        (sent, result)
    }

    pub fn picture_search(&self, api: &PictureApi, input: &Value, cancel: &dyn Fn() -> bool) -> (u32, Result<Vec<Value>, SbError>) {
        let flight = Single { sent: Cell::new(0), waited_out: Cell::new(false), turn_wait: Duration::from_secs(5) };
        let run = || {
            if matches!(api, PictureApi::Fixture) == self.precheck.policy().public {
                return Err(SbError::new(ErrorCode::NotPermitted, "This provider is unavailable on this profile."));
            }
            let url = api.endpoint(input)?;
            self.free().map_err(|_| SbError::new(ErrorCode::NotReady, "Too little space for a search."))?;
            let reply = self.fetch_with(url.as_str(), RequestKind::Page, cancel, Some(&flight), Some(api))
                .map_err(|(failure, _)| match failure {
                    FetchFailure::Stop(stop) => {
                        let error = SbError::new(if stop.wake_at_ms.is_some() || flight.waited_out.get() { ErrorCode::Busy } else { ErrorCode::NotReady }, stop.sentence);
                        if let Some(wake) = stop.wake_at_ms { error.with_retry_after((wake - voxvulgi_kernel::now_ms()).max(1) as u64) } else { error }
                    }
                    FetchFailure::Skip { .. } => provider_error(),
                })?;
            let mut rows = api.results(&reply.body)?;
            rows.truncate(input["limit"].as_u64().unwrap_or(20) as usize);
            Ok(rows)
        };
        let result = run();
        (flight.sent.get(), result)
    }
}
