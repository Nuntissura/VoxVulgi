//! Read-only archiver reads (decision walk-measurement, routes 2 to 4): a subscription's members
//! with their first-seen and listing times, their library status, upload times, provider item
//! states, and through the host the index receipt and the operator's removals. SELECT only:
//! nothing here writes an archiver, subscription or library row (source test).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{json, Value};
use voxvulgi_kernel::{CancelFlag, ErrorCode, SbError, StorePort};

use crate::measure::{limit_proof, LimitProof, MemberFact, SubscriptionFacts};
use crate::{RefreshEvidence, WalksHost, MEMBER_READ_CHUNK};

/// The members of one subscription with their identity's library item and their membership times
/// (idx_vv_playlist_subscription; `$sid_uuid` bound as voxvulgi_subjects::archiver::members_request does).
pub const WALK_MEMBERS_SQL: &str = "SELECT VALUE [service, media_id, type::record('media_source_identity', string::concat(service, '__', media_id)).library_item_id, created_at_ms, updated_at_ms] FROM media_source_membership WHERE source_subscription_id IN [$sid, $sid_uuid];";
/// Provider item states of one subscription, one equality per id form (uuid first).
pub const ITEM_STATES_SQL: &str = "LET $sid_uuid = <uuid>$sid;\nSELECT VALUE [media_id, state] FROM provider_subscription_item WHERE service = $svc AND subscription_id = $sid_uuid;\nSELECT VALUE [media_id, state] FROM provider_subscription_item WHERE service = $svc AND subscription_id = $sid;";
/// The same for a subscription id that is not a UUID.
pub const ITEM_STATES_TEXT_SQL: &str = "SELECT VALUE [media_id, state] FROM provider_subscription_item WHERE service = $svc AND subscription_id = $sid;";
/// The file status of library rows by uuid key (`$u`) and by text key (`$t`), 400 ids a request.
pub const LIBRARY_STATUS_SQL: &str = "SELECT VALUE [vv_id, file_status] FROM $u.map(|$i| type::record('library_item', <uuid>$i)) WHERE vv_id != NONE;\nSELECT VALUE [vv_id, file_status] FROM $t.map(|$i| type::record('library_item', $i)) WHERE vv_id != NONE;";

/// The hyphenated 8-4-4-4-12 hex form, any case.
pub(crate) fn is_uuid_shape(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() == 36 && b.iter().enumerate().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { *c == b'-' } else { c.is_ascii_hexdigit() })
}

fn text_of(value: &Value) -> Option<String> {
    match value {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn positive(value: &Value) -> Option<i64> {
    value.as_i64().filter(|t| *t > 0)
}

/// Every row of every statement result.
fn rows(results: Vec<Value>) -> Vec<Value> {
    results.into_iter().flat_map(|r| r.as_array().cloned().unwrap_or_default()).collect()
}

fn cancelled(cancel: &CancelFlag) -> Result<(), SbError> {
    if cancel.is_cancelled() {
        return Err(SbError::new(ErrorCode::Cancelled, "Measuring the colours was cancelled; check again to finish."));
    }
    Ok(())
}

/// One member as read: (service, library item, first seen, listed).
type MemberRead = (String, Option<String>, Option<i64>, Option<i64>);

/// The facts of one subscription: members, library status, upload times, item states and removals;
/// the limit proof of its success time from `stored_limit` when it holds that time, else from the
/// host's receipt. `cancel` is looked at before each engine read.
pub fn subscription_facts(port: &dyn StorePort, host: &dyn WalksHost, evidence: &RefreshEvidence, stored_limit: Option<(i64, LimitProof)>, cancel: &CancelFlag) -> Result<SubscriptionFacts, SbError> {
    cancelled(cancel)?;
    let sid = evidence.subscription_id.as_str();
    let (sql, params) = if is_uuid_shape(sid) {
        (format!("LET $sid_uuid = <uuid>$sid;\n{WALK_MEMBERS_SQL}"), json!({"sid": sid}))
    } else {
        (WALK_MEMBERS_SQL.to_owned(), json!({"sid": sid, "sid_uuid": sid}))
    };
    let mut members: BTreeMap<String, MemberRead> = BTreeMap::new();
    for row in rows(port.read(&sql, params)?) {
        let Some(media_id) = text_of(&row[1]) else { continue };
        let service = text_of(&row[0]).unwrap_or_else(|| evidence.service.clone());
        let entry = members.entry(media_id).or_insert((service, None, None, None));
        if entry.1.is_none() {
            entry.1 = text_of(&row[2]).map(|i| voxvulgi_calendar::rows::normal_id(&i));
        }
        if let Some(t) = positive(&row[3]) {
            entry.2 = Some(entry.2.map_or(t, |f| f.min(t)));
        }
        if let Some(t) = positive(&row[4]) {
            entry.3 = Some(entry.3.map_or(t, |l| l.max(t)));
        }
    }
    let status = library_status(port, members.values().filter_map(|m| m.1.clone()).collect())?;
    let keys: Vec<(String, String)> = members.iter().map(|(m, r)| (r.0.clone(), m.clone())).collect();
    let uploads: HashMap<(String, String), i64> = if keys.is_empty() { HashMap::new() } else { voxvulgi_subjects::archiver::upload_dates(port, &keys, &[sid.to_owned()])? };
    let (sql, params) = if is_uuid_shape(sid) { (ITEM_STATES_SQL, json!({"sid": sid, "svc": evidence.service})) } else { (ITEM_STATES_TEXT_SQL, json!({"sid": sid, "svc": evidence.service})) };
    let mut deleted: BTreeSet<String> = rows(port.read(sql, params)?)
        .iter()
        .filter(|r| matches!(r[1].as_str(), Some("excluded" | "operator_deleted")))
        .filter_map(|r| text_of(&r[0]))
        .collect();
    if evidence.service != "image" {
        cancelled(cancel)?;
        deleted.extend(host.removed(&evidence.service, sid)?);
    }
    let success = evidence.success_ms.filter(|t| *t > 0);
    let limit = match (success, stored_limit) {
        (None, _) => LimitProof::Unproven,
        (Some(s), Some((at, proof))) if at == s => proof,
        (Some(s), _) => {
            cancelled(cancel)?;
            limit_proof(s, host.receipt(sid)?.as_ref())
        }
    };
    let members = members
        .into_iter()
        .map(|(media_id, (service, item, first_seen_ms, listed_ms))| {
            let file = item.as_ref().and_then(|i| status.get(i)).map(String::as_str);
            MemberFact {
                upload_ms: uploads.get(&(service, media_id.clone())).copied().filter(|t| *t > 0),
                operator_deleted: deleted.contains(&media_id) || file == Some("operator_deleted"),
                downloaded: file == Some("available"),
                first_seen_ms,
                listed_ms,
                media_id,
            }
        })
        .collect();
    Ok(SubscriptionFacts { evidence: evidence.clone(), limit, members })
}

/// `file_status` by library id (uuid ids cast to `<uuid>`), MEMBER_READ_CHUNK ids a request.
fn library_status(port: &dyn StorePort, ids: BTreeSet<String>) -> Result<HashMap<String, String>, SbError> {
    let ids: Vec<String> = ids.into_iter().collect();
    let mut out = HashMap::new();
    for chunk in ids.chunks(MEMBER_READ_CHUNK) {
        let (u, t): (Vec<&String>, Vec<&String>) = chunk.iter().partition(|id| is_uuid_shape(id));
        for row in rows(port.read(LIBRARY_STATUS_SQL, json!({"u": u, "t": t}))?) {
            if let (Some(id), Some(status)) = (text_of(&row[0]), row[1].as_str()) {
                out.insert(voxvulgi_calendar::rows::normal_id(&id), status.to_owned());
            }
        }
    }
    Ok(out)
}
