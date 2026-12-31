//! Evidence about existing library videos. This relation records observations without filing media.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use voxvulgi_calendar::{is_hex64, rows::event_map, sha_hex, MAX_PLACE_CHARS};
use voxvulgi_kernel::{
    now_ms,
    store_ext::{decode, read_last},
    when::{bounds, Precision, When},
    ErrorCode, OperationId, SbError, StorePort,
};
use voxvulgi_subjects::{check_subject_id, reads::subject_row, site_key};

const ONE: &str = "SELECT body, request_hash FROM type::record('sb_video_evidence', $key);";
const INSERT: &str = "
CREATE type::record('sb_video_evidence', $key) SET
    evidence_id = string::slice($id, 1),
    subject_id = string::slice($subject, 1),
    video_id = string::slice($video, 1),
    event_id = IF $event = NULL { NONE } ELSE { string::slice($event, 1) },
    body = string::slice($body, 1), request_hash = $hash RETURN NONE;
IF $target != NULL {
    CREATE type::record('sb_video_evidence_resolution', $target)
        SET evidence_id = string::slice($id, 1) RETURN NONE;
};";

#[derive(Deserialize)]
pub struct LibraryVideo {
    pub title: Option<String>,
    pub media_path: String,
}

/// One managed video, including its canonical path for host-side access.
pub fn library_video(port: &dyn StorePort, id: &str) -> Result<Option<LibraryVideo>, SbError> {
    check_video_id(id)?;
    let rows: Vec<LibraryVideo> = read_last(
        port,
        "
        SELECT title, media_path FROM library_item
        WHERE file_status = 'available' AND <string>vv_id = string::slice($video, 1)
            AND media_path.?.lowercase().split('.').last() IN ['mp4', 'mkv']
        LIMIT 2;",
        json!({"video": format!("~{id}")}),
    )?;
    let mut rows = rows.into_iter();
    let first = rows.next();
    if rows.next().is_some() {
        return Err(SbError::invalid_input(
            "The library ID is ambiguous. Reload the library.",
        ));
    }
    Ok(first)
}

fn check_video_id(id: &str) -> Result<(), SbError> {
    if id.trim() != id || id.is_empty() || id.len() > 128 || id.chars().any(char::is_control) {
        return Err(SbError::invalid_input("Use the existing library video ID."));
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    subject_id: String,
    video_id: String,
    event_id: Option<String>,
    offset_ms: Option<u64>,
    evidence_url: Option<String>,
    evidence_note: String,
    published_on: Option<String>,
    next_action: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resolves_evidence_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    depicted_place: Option<DepictedPlace>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DepictedPlace {
    city: Option<String>,
    venue: Option<String>,
}

impl DepictedPlace {
    fn validate(&self) -> Result<(), SbError> {
        let fields = [self.city.as_deref(), self.venue.as_deref()];
        if fields.iter().all(Option::is_none)
            || fields.into_iter().flatten().any(|field| {
                field.trim().is_empty()
                    || field.chars().count() > MAX_PLACE_CHARS
                    || field.chars().any(char::is_control)
            })
        {
            return Err(SbError::invalid_input(
                "Provide an evidenced city or venue in up to 200 characters per field.",
            ));
        }
        Ok(())
    }
}

impl Observation {
    fn validate(&self) -> Result<(), SbError> {
        check_subject_id(&self.subject_id)?;
        check_video_id(&self.video_id)?;
        if self.offset_ms.is_some_and(|ms| ms > i64::MAX as u64 / 1000) {
            return Err(SbError::invalid_input(
                "Use a playback offset in milliseconds.",
            ));
        }
        if let Some(date) = &self.published_on {
            if date.len() != 10 || bounds(&When::new(date, Precision::Date), None).is_err() {
                return Err(SbError::invalid_input(
                    "Use a real upload date in YYYY-MM-DD format.",
                ));
            }
        }
        if self.evidence_note.trim().is_empty() || self.evidence_note.len() > 2048 {
            return Err(SbError::invalid_input(
                "Describe what the evidence shows in up to 2,048 bytes.",
            ));
        }
        if self
            .next_action
            .as_ref()
            .is_some_and(|text| text.trim().is_empty() || text.len() > 512)
        {
            return Err(SbError::invalid_input(
                "Describe the next action in up to 512 bytes.",
            ));
        }
        if let Some(url) = &self.evidence_url {
            if url.trim() != url || site_key(url).is_none() {
                return Err(SbError::invalid_input(
                    "Use a public HTTP or HTTPS evidence URL without credentials.",
                ));
            }
            crate::check_link(url)?;
        }
        if let Some(event) = &self.event_id {
            if !is_hex64(event) || self.evidence_url.is_none() {
                return Err(SbError::invalid_input(
                    "Use an existing event ID and provide its evidence URL.",
                ));
            }
        } else {
            if self.resolves_evidence_id.is_some() || self.depicted_place.is_some() {
                return Err(SbError::invalid_input("Choose an event before resolving video evidence or recording its depicted place."));
            }
            if self.next_action.is_none() {
                return Err(SbError::invalid_input(
                    "Describe the next action for unresolved video evidence.",
                ));
            }
        }
        if self
            .resolves_evidence_id
            .as_deref()
            .is_some_and(|id| !is_hex64(id))
        {
            return Err(SbError::invalid_input(
                "Use the existing unresolved video evidence ID.",
            ));
        }
        if let Some(place) = &self.depicted_place {
            place.validate()?;
        }
        Ok(())
    }
}

fn depicted(port: &dyn StorePort, input: &Observation) -> Result<(Value, Value), SbError> {
    let Some(event_id) = &input.event_id else {
        return Ok((Value::Null, Value::Null));
    };
    let event = event_map(port, std::slice::from_ref(event_id))?
        .remove(event_id)
        .filter(|event| event.is_active() && event.subject_ids().contains(&input.subject_id))
        .ok_or_else(|| SbError::invalid_input("Choose an active event for this subject."))?;
    if !event.can_confirm_placement(now_ms()) {
        return Err(SbError::invalid_input(
            "Verify the event before linking a depicted appearance.",
        ));
    }
    let (start, end) = event
        .when()
        .filter(|(start, _)| start.precision != Precision::NotPublished)
        .ok_or_else(|| {
            SbError::invalid_input("Record a supported depicted date on the event first.")
        })?;
    let mut city = event
        .city
        .as_deref()
        .filter(|value| !value.trim().is_empty());
    let mut venue = event
        .venue
        .as_deref()
        .filter(|value| !value.trim().is_empty());
    if let Some(place) = &input.depicted_place {
        if city.is_some() || venue.is_some() {
            return Err(SbError::invalid_input(
                "The event already records a city or venue. Use its recorded place.",
            ));
        }
        city = place.city.as_deref();
        venue = place.venue.as_deref();
    }
    let precision = venue
        .map(|_| "venue")
        .or_else(|| city.map(|_| "city"))
        .ok_or_else(|| {
            SbError::invalid_input("Supply the evidenced city or venue for this appearance.")
        })?;
    Ok((
        json!({"start": start, "end": end}),
        json!({"city": city, "venue": venue, "precision": precision}),
    ))
}

fn check_resolution(port: &dyn StorePort, input: &Observation) -> Result<(), SbError> {
    let Some(target) = &input.resolves_evidence_id else {
        return Ok(());
    };
    let rows: Vec<EvidenceRow> = read_last(port, ONE, json!({"key": target}))?;
    let original = rows.first().map(EvidenceRow::body).transpose()?;
    if !original.is_some_and(|row| {
        row["state"] == "unresolved"
            && row["event_id"].is_null()
            && row["subject_id"].as_str() == Some(input.subject_id.as_str())
            && row["video_id"].as_str() == Some(input.video_id.as_str())
    }) {
        return Err(SbError::invalid_input(
            "Choose unresolved evidence for this exact subject and video.",
        ));
    }
    let resolved: bool = read_last(
        port,
        "RETURN record::exists(type::record('sb_video_evidence_resolution', $key));",
        json!({"key": target}),
    )?;
    if resolved {
        return Err(SbError::new(
            ErrorCode::RevConflict,
            "This video observation already has a resolution.",
        ));
    }
    Ok(())
}

pub fn save(
    port: &dyn StorePort,
    input: Value,
    actor: &str,
    verified: bool,
    operation_id: &str,
) -> Result<Value, SbError> {
    let operation = OperationId::try_from(operation_id)?;
    if actor.trim().is_empty() || actor.len() > 128 {
        return Err(SbError::invalid_input("Provide the actor."));
    }
    let input: Observation = serde_json::from_value(input).map_err(|_| {
        SbError::invalid_input("Send subject_id, video_id, evidence_note and any known provenance.")
    })?;
    input.validate()?;
    let body = json!(input);
    let hash = sha_hex(&body.to_string());
    let operation_id = operation.as_str();
    let key = sha_hex(&json!([actor, verified, operation_id]).to_string());
    let mut result = Err(SbError::new(
        ErrorCode::StoreUnavailable,
        "The library store did not save the evidence.",
    ));
    port.with_engine_write_lock(&mut || {
        result = (|| {
            let rows: Vec<EvidenceRow> = read_last(port, ONE, json!({"key": key}))?;
            if let Some(row) = rows.first() {
                if row.request_hash.as_deref() != Some(hash.as_str()) {
                    return Err(SbError::new(ErrorCode::RevConflict, "This operation ID already recorded different evidence."));
                }
                return Ok(json!({"evidence": row.body()?, "known": true}));
            }
            if !subject_row(port, &input.subject_id)?.is_some_and(|subject| subject.is_active()) {
                return Err(SbError::invalid_input("Choose an active subject."));
            }
            let video = library_video(port, &input.video_id)?
                .ok_or_else(|| SbError::invalid_input("Choose an available MKV or MP4 from the library."))?;
            check_resolution(port, &input)?;
            let (when, place) = depicted(port, &input)?;
            let mut evidence = body.clone();
            evidence["evidence_id"] = json!(key);
            evidence["video_title"] = json!(video.title);
            evidence["depicted_when"] = when;
            evidence["depicted_place"] = place;
            evidence["state"] = json!(if input.event_id.is_some() { "linked" } else { "unresolved" });
            evidence["actor"] = json!(actor);
            evidence["actor_verified"] = json!(verified);
            evidence["operation_id"] = json!(operation_id);
            port.commit(INSERT, json!({
                "key": key, "id": format!("~{key}"), "subject": format!("~{}", input.subject_id),
                "video": format!("~{}", input.video_id), "event": input.event_id.as_ref().map(|id| format!("~{id}")),
                "body": format!("~{evidence}"), "hash": hash, "target": input.resolves_evidence_id,
            }))?;
            Ok(json!({"evidence": evidence, "known": false}))
        })();
        Ok(())
    })?;
    result
}

#[derive(Deserialize)]
struct EvidenceRow {
    body: String,
    request_hash: Option<String>,
}

impl EvidenceRow {
    fn body(&self) -> Result<Value, SbError> {
        serde_json::from_str(&self.body).map_err(|_| decode("invalid local video evidence"))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EvidenceQuery {
    subject_id: String,
    video_id: Option<String>,
    event_id: Option<String>,
    after: Option<String>,
    limit: Option<usize>,
}

pub fn list(port: &dyn StorePort, input: Value) -> Result<Value, SbError> {
    let query: EvidenceQuery = serde_json::from_value(input).map_err(|_| {
        SbError::invalid_input("Send subject_id with optional video_id, event_id, after and limit.")
    })?;
    check_subject_id(&query.subject_id)?;
    if let Some(id) = &query.video_id {
        check_video_id(id)?;
    }
    let after = query.after.as_deref().unwrap_or_default();
    let limit = query.limit.unwrap_or(20);
    if !(1..=50).contains(&limit)
        || (!after.is_empty() && !is_hex64(after))
        || query.event_id.as_deref().is_some_and(|id| !is_hex64(id))
    {
        return Err(SbError::invalid_input(
            "Use an existing event ID, the previous cursor and a limit of 1 to 50.",
        ));
    }
    let rows = page(port, &query, after, limit + 1, false)?;
    let more = rows.len() > limit;
    let evidence: Vec<_> = rows.into_iter().take(limit).collect();
    let next = if more {
        evidence.last().and_then(|row| row["evidence_id"].as_str())
    } else {
        None
    };
    Ok(json!({"evidence": evidence, "next_after": next}))
}

fn page(
    port: &dyn StorePort,
    query: &EvidenceQuery,
    after: &str,
    limit: usize,
    unresolved: bool,
) -> Result<Vec<Value>, SbError> {
    let rows: Vec<EvidenceRow> = read_last(
        port,
        "
        SELECT evidence_id, body FROM sb_video_evidence
        WHERE subject_id = string::slice($subject, 1) AND evidence_id > string::slice($after, 1)
            AND ($video = NULL OR video_id = string::slice($video, 1))
            AND ($event = NULL OR event_id = string::slice($event, 1))
            AND (!$unresolved OR (event_id IS NONE AND record::exists(type::record('sb_video_evidence_resolution', evidence_id)) = false))
        ORDER BY evidence_id ASC LIMIT $amount;",
        json!({
            "subject": format!("~{}", query.subject_id), "after": format!("~{after}"),
            "video": query.video_id.as_ref().map(|id| format!("~{id}")),
            "event": query.event_id.as_ref().map(|id| format!("~{id}")),
            "unresolved": unresolved, "amount": limit
        }),
    )?;
    rows.iter().map(EvidenceRow::body).collect()
}

pub(crate) fn unresolved(
    port: &dyn StorePort,
    subject: &str,
    after: &str,
    limit: usize,
) -> Result<Vec<Value>, SbError> {
    let query = EvidenceQuery {
        subject_id: subject.to_owned(),
        video_id: None,
        event_id: None,
        after: None,
        limit: None,
    };
    page(port, &query, after, limit, true)
}

pub(crate) fn linked(
    port: &dyn StorePort,
    subject: &str,
    events: &[&String],
) -> Result<Vec<Value>, SbError> {
    if events.is_empty() {
        return Ok(Vec::new());
    }
    let groups: Vec<Vec<EvidenceRow>> = read_last(
        port,
        "
        RETURN $events.map(|$event| (SELECT evidence_id, body FROM sb_video_evidence
            WHERE subject_id = string::slice($subject, 1) AND event_id = string::slice($event, 1)
            ORDER BY evidence_id ASC LIMIT 5));",
        json!({
            "subject": format!("~{subject}"), "events": events.iter().map(|id| format!("~{id}")).collect::<Vec<_>>()
        }),
    )?;
    groups.iter().flatten().map(EvidenceRow::body).collect()
}

#[test]
fn wp0388_video_evidence_requires_a_source_or_next_action() {
    let mut input = json!({
        "subject_id": "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa", "video_id": "a-library-video", "evidence_note": "Footage label checked.",
        "published_on": "2024-02-29", "next_action": "Find the venue announcement."
    });
    let valid = |v: &Value| {
        serde_json::from_value::<Observation>(v.clone())
            .unwrap()
            .validate()
            .is_ok()
    };
    assert!(valid(&input));
    input["next_action"] = Value::Null;
    assert!(!valid(&input));
    input["event_id"] = json!("b".repeat(64));
    assert!(!valid(&input));
    input["evidence_url"] = json!("https://example.com/venue-record");
    assert!(valid(&input));
    input["published_on"] = json!("2023-02-29");
    assert!(!valid(&input));
}
