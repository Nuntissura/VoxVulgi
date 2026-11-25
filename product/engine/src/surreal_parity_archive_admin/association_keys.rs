//! Origin associations of archive members already in the SurrealDB store.

use std::collections::HashSet;

use serde_json::json;

use crate::surreal_trial::SurrealTrial;

use super::rows;

const ASSOCIATION_KEY_PAGE: usize = 10_000;

/// Origin associations already in the store, keyed like the SQLite unique index
/// `(service, media_id, origin_kind, COALESCE(source_subscription_id, ''))`.
const ASSOCIATION_KEYS: &str = "SELECT id AS cursor, service, media_id, origin_kind,
    IF source_subscription_id = NONE OR source_subscription_id = NULL { '' } ELSE { <string> source_subscription_id } AS subscription
    FROM media_source_association WHERE $cursor = NULL OR id > $cursor LIMIT $limit;";

#[derive(serde::Deserialize)]
struct AssociationKeyRow {
    cursor: String,
    #[serde(default)]
    service: Option<String>,
    #[serde(default)]
    media_id: Option<String>,
    #[serde(default)]
    origin_kind: Option<String>,
    subscription: String,
}

pub(super) type AssociationKey = (String, String, String, String);

impl SurrealTrial {
    pub(super) fn archive_admin_association_keys(&self) -> Result<HashSet<AssociationKey>, String> {
        let mut keys = HashSet::new();
        let mut cursor: Option<String> = None;
        loop {
            let page: Vec<AssociationKeyRow> = rows(self.query(
                ASSOCIATION_KEYS, json!({"cursor": cursor, "limit": ASSOCIATION_KEY_PAGE}),
            )?)?;
            let complete = page.len() < ASSOCIATION_KEY_PAGE;
            cursor = page.last().map(|row| row.cursor.clone());
            keys.extend(page.into_iter().map(|row| (
                row.service.unwrap_or_default(), row.media_id.unwrap_or_default(),
                row.origin_kind.unwrap_or_default(), row.subscription,
            )));
            if complete || cursor.is_none() {
                return Ok(keys);
            }
        }
    }

}
