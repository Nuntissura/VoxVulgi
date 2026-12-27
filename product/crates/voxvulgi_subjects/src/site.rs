//! Historical leads and untrusted site observations. Neither initiates a request.
use serde_json::{json, Value};
use voxvulgi_kernel::{domains::{provider_sentence, refused_domain}, SbError};

/// Observations from the older jobs tool census. Verify against the current public page.
pub const HINTS: &[(&str, &str)] = &[
    ("www.xportsnews.com", "Job 0006 found article photos on image.xportsnews.com under contents/images/upload/article. Names starting with thm_ marked thumbnails."),
    ("www.starnewskorea.com", "Job 0006 found numbered article photos on thumb.mtstarnews.com under 06/year/month. A cdn-cgi/image path indicated a resized version."),
    ("i.pinimg.com", "Jobs 0005 and 0006 found full-size files under originals and in the pin's orig metadata. Numeric size folders held smaller variants."),
    ("kpopping.com", "Job 0006 found gallery URLs in albumImages src entries. Different gallery slugs often shared identical images. Check hashes before counting them."),
    ("search.pstatic.net", "Job 0005 found the source URL in the src parameter of Naver sunny links. Verify the destination and original dimensions on the source page."),
];

fn text<'a>(value: &'a Value, key: &str, max: usize) -> Result<&'a str, SbError> {
    value.as_str().map(str::trim).filter(|s| !s.is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control))
        .ok_or_else(|| SbError::invalid_input(format!("Use 1 to {max} characters on one line for {key}.")))
}

fn evidence_url(input: &Value) -> Result<String, SbError> {
    let url = text(&input["evidence_url"], "evidence_url", 2048)?;
    let site = crate::site_key(url).ok_or_else(|| SbError::invalid_input("Use a public HTTP or HTTPS URL without credentials."))?;
    if input["site_key"].as_str() != Some(site.as_str()) {
        return Err(SbError::invalid_input("The evidence URL must belong to site_key."));
    }
    let host = site.split(':').next().unwrap_or_default();
    if !host.contains('.') || host.parse::<std::net::IpAddr>().is_ok()
        || matches!(host.rsplit('.').next(), Some("local" | "localhost" | "internal" | "lan" | "home" | "onion")) {
        return Err(SbError::invalid_input("Use a public site name for the evidence URL."));
    }
    if let Some(pointer) = refused_domain(host) {
        return Err(SbError::invalid_input(provider_sentence(host, pointer)));
    }
    crate::added_link("page", url).and_then(|p| p.link.strip_prefix("page:").map(str::to_owned))
        .ok_or_else(|| SbError::invalid_input("Use a valid public page URL."))
}

/// Keep only observation data. The command owns the site, revision, author and timestamp.
pub fn finding(input: &Value) -> Result<Value, SbError> {
    let locale = text(&input["locale"], "locale", 35)?;
    let mut result = json!({"evidence_url":evidence_url(input)?, "locale":locale});
    for key in ["original_rule", "pagination", "dead_end"] {
        if !input[key].is_null() {
            result[key] = json!(text(&input[key], key, 512)?);
        }
    }
    if result["original_rule"].is_null() && result["pagination"].is_null() && result["dead_end"].is_null() {
        return Err(SbError::invalid_input("Describe an original_rule, pagination or dead_end."));
    }
    if !input["account"].is_null() {
        result["account"] = json!(text(&input["account"], "account", 128)?);
    }
    for key in ["aliases", "tags"] {
        if input[key].is_null() {
            continue;
        }
        let entries = input[key].as_array().filter(|a| a.len() <= 16)
            .ok_or_else(|| SbError::invalid_input(format!("Send {key} as a list of up to 16 strings.")))?;
        let mut values = Vec::new();
        for entry in entries {
            let value = text(entry, key, 80)?;
            if !values.contains(&value) {
                values.push(value);
            }
        }
        result[key] = json!(values);
    }
    Ok(result)
}
