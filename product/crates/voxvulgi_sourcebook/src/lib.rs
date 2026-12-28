//! Sourcebook records and writes (WP-0360, plan Appendix G): the gallery's engine-free query
//! plans (moved from the host), tag and album reads, the bulk run driver (bulk link and unlink,
//! retire, respace, undo), Find over notes, the startup repair planner and the verify rows of the
//! tag kinds. No engine: everything reaches the store through `voxvulgi_kernel::StorePort` and the
//! host through `bulk::BulkHost`; only the host names the engine.

pub mod album_keys;
pub mod book_filters;
pub mod bulk;
pub mod commands;
pub mod face_review;
pub mod face_stills;
pub mod find;
pub mod gallery_plans;
pub mod input;
pub mod repair;
pub mod runs;
pub mod save;
pub mod tags;
pub mod verify;

#[cfg(test)]
pub(crate) mod test_support;

/// Typed reads over the store port (WP-0360 moved them from the host's port_ext.rs).
pub(crate) use voxvulgi_kernel::store_ext as port;

pub use gallery_plans::{plan_statements, Cursor, Filters, Picked, View, KIND_INDEX};

/// True for a hyphenated 8-4-4-4-12 lowercase hex id (the host makes tag ids as UUID v4).
pub fn is_tag_id(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => matches!(b, b'0'..=b'9' | b'a'..=b'f'),
        })
}
