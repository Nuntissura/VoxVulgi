//! Sourcebook hand-off (WP-0364; VV-0364-TD-021 to TD-026): the file work of the Facial folder.
//!
//! - [`sniff_type`]: a picture's type from its bytes (decision scrape-id), so `<scrape id>.<type>`
//!   is one name per picture whatever its original extension.
//! - [`sha256_file`]: the streamed SHA-256 (1 MiB buffer) that is a picture's scrape id.
//! - [`folder_id`]: the Facial folder's scrape id, the SHA-256 of its sorted unique member ids.
//! - [`Placer`]: hard link (or copy where a link is not possible) into `<scrape id>.part`, name
//!   from the placed bytes, final name only by `hard_link` (never `rename`, which replaces an
//!   existing file on Windows); never overwrites; removes only its own `.part`.
//! - [`PlacementList`]: `<folder id>.json` next to the folder, written once, scrape ids only.
//!
//! Names this crate creates, and nothing else: `<64 hex>.<type>`, `<64 hex>.part`, `<64 hex>/`,
//! `<64 hex>.json`, `<64 hex>.json.part`. No person, event, date, place, source or job appears in
//! any name (operator ruling O3). No engine, no store, no kernel.

pub mod capture;
pub mod filing;
mod hash;
mod list;
mod place;
mod sniff;

pub use hash::{folder_id, is_scrape_id, sha256_file, BUFFER_BYTES};
pub use list::{ListedPicture, PlacementList};
pub use place::{create_folder, recover_part, How, Placed, Placer, LINK_UNSUPPORTED_CODES};
pub use sniff::{sniff_type, SNIFF_BYTES};

#[cfg(test)]
pub(crate) mod test_support {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// A fresh folder inside the cargo target directory (next to the test executable). Left in
    /// place (standing rule: tests delete nothing).
    pub fn test_dir(name: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let exe = std::env::current_exe().expect("test executable path");
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = exe
            .parent()
            .expect("deps folder")
            .join("wp0364_handoff_test_dirs")
            .join(format!("{name}_{}_{nanos}_{}", std::process::id(), COUNTER.fetch_add(1, Ordering::SeqCst)));
        std::fs::create_dir_all(&dir).expect("create test dir");
        dir
    }
}
