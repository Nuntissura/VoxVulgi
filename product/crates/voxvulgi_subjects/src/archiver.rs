//! Read-only archiver reads (lead decisions archiver-reads and spike8; VV-0361-TD-012, TD-017,
//! TD-046): the member items of a subscription, their upload dates and the library rows of items.
//!
//! Only SELECT statements: nothing here creates, changes or deletes a subscription, membership,
//! provider, archiver or library row (source test `no_archiver_writes`). Binding read rules of
//! spike 8: provider metadata by record key (the engine's `typed_text_key`), IN lists of at most
//! 32 ids, provider items by one equality per id form (uuid first), library keys cast to `<uuid>`.

use crate::is_uuid_shape;
use crate::schema::READ_CHUNK;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use voxvulgi_kernel::store_ext::decode;
use voxvulgi_kernel::{SbError, StorePort};

/// The member items of one subscription (decision archiver-reads), through
/// idx_vv_playlist_subscription; `$sid` is the subscription id text and `$sid_uuid` its uuid value
/// when it parses as a UUID (else the text again), so both stored forms are found.
pub const MEMBERS_SQL: &str = "SELECT VALUE [service, media_id, type::record('media_source_identity', string::concat(service, '__', media_id)).library_item_id] FROM media_source_membership WHERE source_subscription_id IN [$sid, $sid_uuid];";
/// Upload dates from provider metadata by record key (`$keys`, at most 400).
pub const METADATA_BY_KEY_SQL: &str = "SELECT VALUE [service, media_id, published_at_ms] FROM $keys.map(|$k| type::record('media_provider_metadata', $k)) WHERE media_id != NONE;";
/// Upload dates from provider items of one subscription, one equality per id form (uuid first).
pub const PROVIDER_ITEMS_SQL: &str = "LET $sid_uuid = <uuid>$sid;\n\
SELECT VALUE [media_id, published_at_ms] FROM provider_subscription_item WHERE service = $svc AND subscription_id = $sid_uuid;\n\
SELECT VALUE [media_id, published_at_ms] FROM provider_subscription_item WHERE service = $svc AND subscription_id = $sid;";
/// The same for a subscription id that is not a UUID.
pub const PROVIDER_ITEMS_TEXT_SQL: &str = "SELECT VALUE [media_id, published_at_ms] FROM provider_subscription_item WHERE service = $svc AND subscription_id = $sid;";
/// Available library rows by uuid key (`$u`) and by text key (`$t`).
pub const LIBRARY_ROWS_SQL: &str = "SELECT VALUE [vv_id, created_at_ms] FROM $u.map(|$i| type::record('library_item', <uuid>$i)) WHERE vv_id != NONE AND file_status = 'available';\n\
SELECT VALUE [vv_id, created_at_ms] FROM $t.map(|$i| type::record('library_item', $i)) WHERE vv_id != NONE AND file_status = 'available';";

/// One member of a subscription: its identity and the library item it was downloaded as (None:
/// not downloaded yet).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct Member {
    pub service: String,
    pub media_id: String,
    pub library_item_id: Option<String>,
}

/// The request of [`members`]: SQL and params.
pub fn members_request(subscription_id: &str) -> (String, Value) {
    if is_uuid_shape(subscription_id) {
        (format!("LET $sid_uuid = <uuid>$sid;\n{MEMBERS_SQL}"), json!({"sid": subscription_id}))
    } else {
        (MEMBERS_SQL.to_owned(), json!({"sid": subscription_id, "sid_uuid": subscription_id}))
    }
}

fn text_of(value: &Value) -> Option<String> {
    match value {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// The member items of one subscription (both id forms), each member once.
pub fn members(port: &dyn StorePort, subscription_id: &str) -> Result<Vec<Member>, SbError> {
    let (sql, params) = members_request(subscription_id);
    let mut results = port.read(&sql, params)?;
    let last = results.pop().ok_or_else(|| decode("no statement result"))?;
    let rows = last.as_array().cloned().unwrap_or_default();
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let (Some(service), Some(media_id)) = (text_of(&row[0]), text_of(&row[1])) else { continue };
        if seen.insert((service.clone(), media_id.clone())) {
            out.push(Member { service, media_id, library_item_id: text_of(&row[2]) });
        }
    }
    Ok(out)
}

/// The engine's `typed_text_key` of (service, media id): the SHA-256 of the compact JSON
/// `[["str", service], ["str", media_id]]`, the record key of `media_provider_metadata`.
pub fn metadata_key(service: &str, media_id: &str) -> String {
    let typed = json!([["str", service], ["str", media_id]]);
    hex::encode(Sha256::digest(typed.to_string()))
}

/// Upload dates (VV-0361-TD-017): `media_provider_metadata.published_at_ms` by record key, else the
/// smallest `provider_subscription_item.published_at_ms` among `subscription_ids` that list the
/// member, else none (absent).
pub fn upload_dates(port: &dyn StorePort, members: &[(String, String)], subscription_ids: &[String]) -> Result<HashMap<(String, String), i64>, SbError> {
    let wanted: BTreeSet<(String, String)> = members.iter().cloned().collect();
    let mut out: HashMap<(String, String), i64> = HashMap::new();
    let keyed: Vec<(String, &(String, String))> = wanted.iter().map(|m| (metadata_key(&m.0, &m.1), m)).collect();
    for chunk in keyed.chunks(READ_CHUNK) {
        let keys: Vec<&String> = chunk.iter().map(|(k, _)| k).collect();
        let mut results = port.read(METADATA_BY_KEY_SQL, json!({ "keys": keys }))?;
        let rows = results.pop().and_then(|v| v.as_array().cloned()).unwrap_or_default();
        for row in rows {
            if let (Some(service), Some(media_id), Some(at)) = (text_of(&row[0]), text_of(&row[1]), row[2].as_i64()) {
                if wanted.contains(&(service.clone(), media_id.clone())) {
                    out.insert((service, media_id), at);
                }
            }
        }
    }
    let undated: Vec<&(String, String)> = wanted.iter().filter(|m| !out.contains_key(*m)).collect();
    if undated.is_empty() {
        return Ok(out);
    }
    let services: BTreeSet<&String> = undated.iter().map(|m| &m.0).collect();
    let undated: BTreeSet<&(String, String)> = undated.into_iter().collect();
    let mut provider: HashMap<(String, String), i64> = HashMap::new();
    for sid in subscription_ids.iter().collect::<BTreeSet<_>>() {
        for service in &services {
            let (sql, params) = if is_uuid_shape(sid) {
                (PROVIDER_ITEMS_SQL, json!({"sid": sid, "svc": service}))
            } else {
                (PROVIDER_ITEMS_TEXT_SQL, json!({"sid": sid, "svc": service}))
            };
            for result in port.read(sql, params)? {
                for row in result.as_array().cloned().unwrap_or_default() {
                    let (Some(media_id), Some(at)) = (text_of(&row[0]), row[1].as_i64()) else { continue };
                    let key = ((*service).clone(), media_id);
                    if undated.contains(&key) {
                        let slot = provider.entry(key).or_insert(at);
                        *slot = (*slot).min(at);
                    }
                }
            }
        }
    }
    out.extend(provider);
    Ok(out)
}

/// The available library items among `item_ids` with their `created_at_ms` (the download time),
/// by point reads in chunks of 400 (uuid keys cast to `<uuid>`).
pub fn available(port: &dyn StorePort, item_ids: &[String]) -> Result<HashMap<String, i64>, SbError> {
    let ids: Vec<&String> = item_ids.iter().collect::<BTreeSet<_>>().into_iter().collect();
    let mut out = HashMap::new();
    for chunk in ids.chunks(READ_CHUNK) {
        let (u, t): (Vec<&String>, Vec<&String>) = chunk.iter().partition(|id| is_uuid_shape(id));
        let results = port.read(LIBRARY_ROWS_SQL, json!({"u": u, "t": t}))?;
        for result in results {
            for row in result.as_array().cloned().unwrap_or_default() {
                if let (Some(id), Some(created)) = (text_of(&row[0]), row[1].as_i64()) {
                    out.insert(id, created);
                }
            }
        }
    }
    Ok(out)
}
