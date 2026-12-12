//! The start command's descriptor (decision trigger) and its input check; the handler lives in the host.

use url::Url;
use voxvulgi_kernel::{CommandDescriptor, Effect, SbError};

use crate::MAX_START_URL;

/// Exactly one: `sourcebook.fetch.start`.
pub const DESCRIPTORS: &[CommandDescriptor] = &[CommandDescriptor {
    name: "sourcebook.fetch.start",
    effect: Effect::Write,
    max_input_bytes: 4_096,
    summary: "Starts one Sourcebook fetch of a source now (isolated test profiles with fixture hosts only in this version).",
}];

/// INVALID_INPUT for a start URL that is longer than 2,048 bytes, not http or https, without a host, or with user
/// info; the URL parsed by the url crate, without fragment, otherwise.
pub fn check_start_url(raw: &str) -> Result<Url, SbError> {
    if raw.len() > MAX_START_URL {
        return Err(SbError::invalid_input("The source URL is longer than 2,048 bytes; give a shorter link."));
    }
    let mut url = Url::parse(raw.trim()).map_err(|_| SbError::invalid_input("The source URL cannot be read; give a full http or https link."))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none_or(str::is_empty) {
        return Err(SbError::invalid_input("The source URL must be an http or https link with a host."));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(SbError::invalid_input("The source URL must not carry a user name or password; remove them."));
    }
    url.set_fragment(None);
    Ok(url)
}
