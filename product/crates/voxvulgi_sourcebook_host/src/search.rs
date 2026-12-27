use crate::{CommandRequest, ErrorCode, Host, ProfileKind, SbError};
use serde_json::{json, Value};
use voxvulgi_gates::fetcher::search::{PictureApi, PictureProvider};

fn valid(value: &str) -> bool {
    !value.is_empty() && value.len() <= 1024 && value.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\'))
}

impl Host {
    fn picture_api(&self, name: &str) -> Option<PictureApi> {
        if self.profile.isolated() {
            return (name == "fixture" && self.profile == ProfileKind::Headless).then_some(PictureApi::Fixture);
        }
        if !matches!(name, "brave" | "naver") { return None; }
        let bytes = std::fs::read(self.paths.config_dir().join(format!("sourcebook_{name}.json"))).ok()?;
        let (id, secret): (String, String) = serde_json::from_slice(&bytes).ok()?;
        if !valid(&secret) { return None; }
        match name {
            "naver" if valid(&id) => Some(PictureApi::Naver(id, secret)),
            "brave" => Some(PictureApi::Brave(secret)),
            _ => None,
        }
    }

    pub fn search_providers(&self) -> Vec<String> {
        ["naver", "brave", "fixture"].into_iter().filter(|name| self.picture_api(name).is_some()).map(String::from).collect()
    }

    pub fn set_search_key(&self, name: &str, client_id: &str, key: &str) -> Result<(), SbError> {
        let (id, secret) = (client_id.trim(), key.trim());
        let clear = id.is_empty() && secret.is_empty();
        if self.profile.isolated() || !matches!(name, "naver" | "brave") || (!clear && (!valid(secret) || (name == "naver" && !valid(id)))) {
            return Err(SbError::invalid_input("Check the provider and its credentials."));
        }
        let path = self.paths.config_dir().join(format!("sourcebook_{name}.json"));
        let value = if clear { Value::Null } else { json!([if name=="naver" {id} else {""}, secret]) };
        voxvulgi_engine::persistence::atomic_write_private_text(&path, &value.to_string())
            .map_err(|_| SbError::new(ErrorCode::NotReady, "Could not save search settings."))
    }
}

pub(crate) fn pictures(host: &Host, request: &CommandRequest, input: &Value, actor: &str, window: bool) -> Result<Value, SbError> {
    let name = input["provider"].as_str().ok_or_else(|| SbError::invalid_input("Choose an available search provider."))?;
    let api = host.picture_api(name).ok_or_else(|| SbError::new(ErrorCode::NotReady, "Search provider unavailable. Check Options."))?;
    if name != "fixture" && input.get("fixture_url").is_some() { return Err(SbError::invalid_input("Provider addresses are fixed.")); }
    let endpoint = api.endpoint(input)?;
    let site = voxvulgi_gates::host_key(&endpoint).ok_or_else(|| SbError::invalid_input("Invalid search host."))?;
    let fetcher = host.fetch.fetcher.lock().unwrap_or_else(|p| p.into_inner()).clone()
        .ok_or_else(|| SbError::new(ErrorCode::NotReady, "Sourcebook fetching is unavailable."))?;
    voxvulgi_toolbox::search::run(host.port(), input, actor, request.actor_verified, window, name, &site, &crate::new_uuid(), || {
        if let Err(e) = crate::fetch::read_ready(host) { return (0, Err(e)); }
        fetcher.picture_search(&api, input, &|| request.cancel.is_cancelled())
    })
}
