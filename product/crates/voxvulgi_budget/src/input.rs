//! Input rules and sentences every toolbox command shares: the length of a link, the refusal of a
//! link VoxVulgi cannot read, an unknown subject, and the record key of a site.

use sha2::{Digest, Sha256};
use voxvulgi_kernel::{ErrorCode, SbError};

pub const MAX_LINK_CHARS: usize = 2_048;
pub const BAD_LINK: &str = "Give a full http or https link with a plain host name and no user name or password.";
pub const LONG_LINK: &str = "The link is longer than 2,048 characters; give a shorter link.";
pub const NO_SUBJECT: &str = "No such subject exists; reload the list.";

pub fn no_subject() -> SbError {
    SbError::new(ErrorCode::NotFound, NO_SUBJECT)
}

/// Lowercase hex SHA-256 of a text: the record key of a site's `sb_site` row and of the host
/// gate's `sb_host` row (`voxvulgi_gates::pace::host_record_key`), from its site key.
pub fn site_record_key(site_key: &str) -> String {
    hex::encode(Sha256::digest(site_key.as_bytes()))
}
