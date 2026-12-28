//! WP-0390's Sourcebook store port for Facial review and regenerable analysis.

use std::collections::{BTreeMap, BTreeSet};

use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};
use voxvulgi_annotations::{PlanOutcome, SaveContext};
use voxvulgi_journal::binding::STORE_READ_SQL;
use voxvulgi_kernel::{text::text, EntryKind, ErrorCode, ItemId, OperationId, SbError, StorePort};

use crate::port::read_last;
pub use voxvulgi_annotations::face_review::*;

pub fn workspace(port: &dyn StorePort) -> Result<String, SbError> {
    read_last::<Option<String>>(port, STORE_READ_SQL, json!({}))?
        .filter(|value| ItemId::is_valid(value))
        .ok_or_else(|| SbError::new(ErrorCode::NotReady, "The Sourcebook workspace is not available."))
}

pub fn source(port: &dyn StorePort, item_id: &str) -> Result<Source, SbError> {
    Ok(source_row(port, item_id)?.source)
}

pub fn source_row(port: &dyn StorePort, item_id: &str) -> Result<SourceRow, SbError> {
    let item = ItemId::try_from(item_id)?;
    let sql = format!("{SOURCE_GUARDS} RETURN IF $source_available {{ [$source.hash, $source.rev] }} ELSE {{ NULL }};");
    let current: Option<(String, u64)> = read_last(port, &sql, json!({"source_item": item}))?;
    let (content, item_revision) = current.filter(|(hash, _)| is_digest(hash)).ok_or_else(|| {
        SbError::new(ErrorCode::NotFound, "No available registered Sourcebook original matches the item.")
    })?;
    Ok(SourceRow { source: Source { workspace: workspace(port)?, asset: item.into(), content }, item_revision })
}

pub(crate) const SOURCE_GUARDS: &str = "
LET $source_name = <string>$source_item;
LET $source_string = SELECT id, hash, rev, removed FROM ONLY type::record('sb_item', $source_name);
LET $source_uuid = IF string::is_uuid($source_name) {
    LET $candidate = <uuid>$source_name;
    IF <string>$candidate = $source_name {
        (SELECT id, hash, rev, removed FROM ONLY type::record('sb_item', $candidate))
    } ELSE { NONE }
} ELSE { NONE };
LET $source = $source_string ?? $source_uuid;
LET $source_status = IF $source.id != NONE {
    (SELECT VALUE file_status FROM ONLY type::record('library_item', record::id($source.id)))
} ELSE { NONE };
LET $source_other_status = IF $source.id != NONE AND $source_status = NONE AND string::is_uuid($source_name) {
    LET $other = IF type::is_uuid(record::id($source.id)) { $source_name } ELSE { <uuid>$source_name };
    (SELECT VALUE file_status FROM ONLY type::record('library_item', $other))
} ELSE { NONE };
LET $source_hash_ok = type::is_string($source.hash)
    AND string::matches(<string>($source.hash ?? ''), '^[0-9a-f]{64}$');
LET $source_registered = IF $source_hash_ok {
    (SELECT VALUE fetch_id FROM sb_fetched WITH INDEX idx_sb_fetched_scrape
        WHERE scrape_id = $source.hash AND state = 'registered' AND how = 'stored'
        AND <string>item_id = $source_name LIMIT 1)
} ELSE { [] };
LET $source_available = ($source.id != NONE AND ($source_string.id = NONE OR $source_uuid.id = NONE)
    AND ($source.removed ?? false) = false AND $source_hash_ok AND $source.rev != NONE
    AND ($source_status ?? $source_other_status) = 'available' AND $source_registered != []) ?? false;";

#[derive(Deserialize)]
struct Stored {
    row_key: String,
    value_json: String,
}

fn decode<T: DeserializeOwned>(text: &str) -> Result<T, SbError> {
    serde_json::from_str(text)
        .map_err(|_| SbError::new(ErrorCode::StoreRefused, "A stored Facial record is unreadable."))
}

const READ_ROWS: &str = "
SELECT row_key, value_json FROM $keys.map(|$key| type::record('sb_face_review', $key))
    WHERE workspace = $workspace AND value_json != NONE;";

pub fn read_records(
    port: &dyn StorePort, workspace: &str, keys: &BTreeSet<String>,
) -> Result<BTreeMap<String, Record>, SbError> {
    check_workspace(port, workspace)?;
    read_records_inner(port, workspace, keys)
}

fn read_records_inner(
    port: &dyn StorePort, workspace: &str, keys: &BTreeSet<String>,
) -> Result<BTreeMap<String, Record>, SbError> {
    if keys.len() > MAX_MUTATIONS * 10 {
        return Err(SbError::invalid_input("Narrow the Facial review selection."));
    }
    let rows: Vec<Stored> = read_last(port, READ_ROWS, json!({"workspace":workspace,"keys":keys}))?;
    rows.into_iter().map(|row| Ok((row.row_key, decode(&row.value_json)?))).collect()
}

pub enum ListScope<'a> {
    Source(&'a Source),
    Asset(&'a str),
    Person(&'a str),
    PersonFacts(&'a str),
    People,
    Looks,
    Trusted,
    TrustedLook(&'a str),
}

pub type Page = (Vec<Record>, Option<String>);

pub fn list(
    port: &dyn StorePort, workspace: &str, scope: ListScope<'_>, after: &str, limit: u32,
) -> Result<Page, SbError> {
    check_workspace(port, workspace)?;
    if !(1..=200).contains(&limit) || after.len() > 400 {
        return Err(SbError::invalid_input("Request 1 to 200 Facial records after a valid cursor."));
    }
    let (filter, mut params) = match scope {
        ListScope::Source(source) => {
            source.validate()?;
            if source.workspace != workspace { return Err(conflict()); }
            ("asset = $asset AND content = $content", json!({"asset":source.asset,"content":source.content}))
        }
        ListScope::Asset(asset) => {
            ItemId::try_from(asset)?;
            ("asset = $asset", json!({"asset":asset}))
        }
        ListScope::Person(person) => {
            ItemId::try_from(person)?;
            ("person = $person AND fact_kind = 'placement' AND active = true", json!({"person":person}))
        }
        ListScope::PersonFacts(person) => {
            ItemId::try_from(person)?;
            ("person = $person AND fact_kind IN ['look','placement','negative'] AND active = true", json!({"person":person}))
        }
        ListScope::People => ("fact_kind = 'person' AND active = true", json!({})),
        ListScope::Looks => ("fact_kind = 'look' AND active = true", json!({})),
        ListScope::Trusted => ("fact_kind = 'trusted' AND active = true", json!({})),
        ListScope::TrustedLook(look) => {
            ItemId::try_from(look)?;
            ("look = $look AND fact_kind = 'trusted' AND active = true", json!({"look":look}))
        }
    };
    params["workspace"] = json!(workspace);
    params["after"] = json!(after);
    params["limit"] = json!(limit + 1);
    let sql = format!("SELECT row_key, value_json FROM sb_face_review WHERE workspace = $workspace
        AND fact_kind != 'receipt' AND {filter} AND row_key > $after ORDER BY row_key LIMIT $limit;");
    let rows: Vec<Stored> = read_last(port, &sql, params)?;
    let next = (rows.len() > limit as usize).then(|| rows[limit as usize - 1].row_key.clone());
    let records = rows.into_iter().take(limit as usize).map(|row| decode(&row.value_json)).collect::<Result<_, _>>()?;
    Ok((records, next))
}

pub fn face_facts(port: &dyn StorePort, source: &Source, face_id: &str) -> Result<Vec<Record>, SbError> {
    source.validate()?;
    check_workspace(port, &source.workspace)?;
    ItemId::try_from(face_id)?;
    let rows: Vec<Stored> = read_last(port, "
SELECT row_key, value_json FROM sb_face_review WHERE workspace = $workspace AND face = $face
    AND asset = $asset AND content = $content ORDER BY row_key LIMIT 201;",
        json!({"workspace":source.workspace,"face":face_id,"asset":source.asset,"content":source.content}))?;
    if rows.len() > 200 { return Err(SbError::new(ErrorCode::TooLarge, "Too many Facial facts for one review.")); }
    rows.into_iter().map(|row| decode(&row.value_json)).collect()
}

pub fn gallery_revision(port: &dyn StorePort, expected_workspace: &str) -> Result<u64, SbError> {
    check_workspace(port, expected_workspace)?;
    read_last(port, "RETURN (SELECT VALUE rev FROM ONLY type::record('sb_face_review', $key)) ?? 0;",
        json!({"key":gallery_key(expected_workspace)}))
}

pub fn check_person_subject(port: &dyn StorePort, id: &str) -> Result<(), SbError> {
    let subject = ItemId::try_from(id)?;
    let state: Option<String> = read_last(port, "
SELECT VALUE sb_state FROM ONLY type::record('sb_subject', $id) WHERE kind = 'person';", json!({"id":subject}))?;
    if state.as_deref() != Some("active") { return Err(SbError::invalid_input("Choose an existing active Person subject.")); }
    Ok(())
}

pub fn read_receipt(port: &dyn StorePort, workspace: &str, operation_id: &str) -> Result<Option<Receipt>, SbError> {
    check_workspace(port, workspace)?;
    Ok(read_operation(port, workspace, operation_id)?.map(|record| record.receipt))
}

pub fn actor_receipts(port: &dyn StorePort, workspace: &str, actor: &str, after: &str, limit: u32) -> Result<(Vec<Receipt>, Option<String>), SbError> {
    check_workspace(port, workspace)?;
    if !(1..=50).contains(&limit) || actor.is_empty() || actor.len() > 80 || after.len() > 64 {
        return Err(SbError::invalid_input("Request at most 50 Facial receipts for one actor."));
    }
    let rows: Vec<Stored> = read_last(port, "
SELECT row_key, value_json FROM sb_face_review WHERE workspace = $workspace AND fact_kind = 'receipt'
    AND actor_key = $actor AND row_key > $after ORDER BY row_key LIMIT $limit;",
        json!({"workspace":workspace,"actor":text(actor),"after":after,"limit":limit + 1}))?;
    let next = (rows.len() > limit as usize).then(|| rows[limit as usize - 1].row_key.clone());
    let receipts = rows.into_iter().take(limit as usize).map(|row| decode::<StoredOperation>(&row.value_json).map(|op| op.receipt))
        .collect::<Result<_, _>>()?;
    Ok((receipts, next))
}

pub fn asset_receipts(port: &dyn StorePort, workspace: &str, asset: &str, actor: &str, limit: u32) -> Result<Vec<Receipt>, SbError> {
    check_workspace(port, workspace)?;
    ItemId::try_from(asset)?;
    if !(1..=50).contains(&limit) || actor.is_empty() || actor.len() > 80 {
        return Err(SbError::invalid_input("Request at most 50 Facial receipts for one actor and item."));
    }
    let rows: Vec<Stored> = read_last(port, "
SELECT row_key, value_json, applied_at_ms FROM sb_face_review WHERE workspace = $workspace AND asset = $asset
    AND fact_kind = 'receipt' AND actor_key = $actor ORDER BY applied_at_ms DESC, row_key LIMIT $limit;",
        json!({"workspace":workspace,"asset":asset,"actor":text(actor),"limit":limit}))?;
    rows.into_iter().map(|row| decode::<StoredOperation>(&row.value_json).map(|op| op.receipt)).collect()
}

pub fn reconcile(port: &dyn StorePort, workspace: &str, ctx: &SaveContext) -> Result<Option<Receipt>, SbError> {
    check_workspace(port, workspace)?;
    read_operation(port, workspace, &ctx.op_id)?.map(|prior| prior.replay(workspace, ctx)).transpose()
}

pub fn save_context(request: &impl serde::Serialize, op: &OperationId, actor: &str, actor_verified: bool, save_id: String) -> SaveContext {
    let op_hash = voxvulgi_journal::canonical_sha256(&json!(request));
    SaveContext { save_id, op_id: op.as_str().into(), op_hash, actor: actor.into(), actor_verified, at_ms: voxvulgi_kernel::now_ms() }
}

fn read_operation(port: &dyn StorePort, workspace: &str, operation_id: &str) -> Result<Option<StoredOperation>, SbError> {
    let id = OperationId::try_from(operation_id)?;
    let rows: Vec<Stored> = read_last(port, READ_ROWS, json!({"workspace":workspace,"keys":[receipt_key(id.as_str())]}))?;
    rows.first().map(|row| decode(&row.value_json)).transpose()
}

pub fn plan(port: &dyn StorePort, request: &ReviewRequest, ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    let workspace = request.workspace();
    check_workspace(port, workspace)?;
    if !(1..=MAX_MUTATIONS).contains(&request.cost()) {
        return Err(SbError::invalid_input("Send 1 to 50 Facial changes."));
    }
    if let Some(prior) = read_operation(port, workspace, &ctx.op_id)? {
        return Ok(PlanOutcome::AlreadyApplied(json!(prior.replay(workspace, ctx)?)));
    }
    let apply = |changes: &[Change], undo, analysis, fence| {
        check_trust(port, changes, fence)?;
        let current = read_records_inner(port, workspace, &wanted_keys(changes))?;
        plan_review(workspace, changes, &current, undo, analysis, fence, ctx)
    };
    match request {
        ReviewRequest::Apply { changes, .. } => apply(changes, None, None, None),
        ReviewRequest::ApplyFenced { changes, fence, .. } => apply(changes, None, Some(fence), None),
        ReviewRequest::ApplyChecked { changes, fence, .. } => apply(changes, None, None, Some(fence)),
        ReviewRequest::Undo { prior_operation_id, facts, .. } => apply(
            &undo_preview(port, workspace, prior_operation_id, facts)?, Some(prior_operation_id), None, None),
        ReviewRequest::UndoChecked { prior_operation_id, facts, fence, .. } => apply(
            &undo_preview(port, workspace, prior_operation_id, facts)?, Some(prior_operation_id), None, Some(fence)),
    }
}

fn check_trust(port: &dyn StorePort, changes: &[Change], fence: Option<&ReviewFence>) -> Result<(), SbError> {
    let active = changes.iter().filter(|change| change.active && matches!(change.fact, Fact::Trusted { .. }));
    let mut stamp = None;
    for change in active {
        let Fact::Trusted { face_id, generation, authorization: Some(auth), .. } = &change.fact else { return Err(conflict()); };
        let fence = fence.ok_or_else(conflict)?;
        let source = &fence.source_row.as_ref().ok_or_else(conflict)?.source;
        if stamp.is_none() { stamp = read_analysis(port, source)?; }
        let row = stamp.as_ref().filter(|row| Some(row.rev) == fence.analysis_revision
            && Some(row.analysis.gallery_revision) == fence.gallery_revision && row.analysis.model_generation == *generation).ok_or_else(conflict)?;
        if !row.analysis.faces.iter().any(|obs|
            obs.face_id.as_ref().unwrap_or(&obs.observation_id) == face_id
            && obs.trust_evidence.as_ref().is_some_and(|evidence|
                evidence.capture_families == auth.capture_families && evidence.pose == auth.pose && evidence.quality == auth.quality))
        { return Err(conflict()); }
    }
    Ok(())
}

pub fn undo_preview(port: &dyn StorePort, workspace: &str, prior_operation_id: &str, facts: &[String]) -> Result<Vec<Change>, SbError> {
    check_workspace(port, workspace)?;
    if !(1..=MAX_MUTATIONS).contains(&facts.len()) { return Err(SbError::invalid_input("Choose 1 to 50 Facial facts to undo.")); }
    let prior = read_operation(port, workspace, prior_operation_id)?
        .ok_or_else(|| SbError::new(ErrorCode::NotFound, "No such Facial review operation."))?;
    let current = read_records_inner(port, workspace, &facts.iter().cloned().collect())?;
    undo_changes(workspace, &prior, facts, &current)
}

fn check_workspace(port: &dyn StorePort, expected: &str) -> Result<(), SbError> {
    if workspace(port)? != expected { return Err(conflict()); }
    Ok(())
}

#[derive(Deserialize)]
struct StoredAnalysis {
    rev: u64,
    analysis_json: String,
}

pub fn read_analysis(port: &dyn StorePort, source: &Source) -> Result<Option<AnalysisRow>, SbError> {
    source.validate()?;
    check_workspace(port, &source.workspace)?;
    let rows: Vec<StoredAnalysis> = read_last(port, "
SELECT rev, analysis_json FROM type::record('sb_face_analysis', $key) WHERE analysis_json != NONE;",
        json!({"key":analysis_key(source)}))?;
    rows.first().map(|row| Ok(AnalysisRow { rev: row.rev, analysis: decode(&row.analysis_json)? })).transpose()
}

pub fn save_analysis(port: &dyn StorePort, analysis: &Analysis, expected_rev: u64) -> Result<AnalysisRow, SbError> {
    let prepared = prepare_analysis(port, analysis, expected_rev)?;
    let sql = format!("{SOURCE_GUARDS} {ANALYSIS_CAS_GUARDS} IF $matches {{ {ANALYSIS_CAS_WRITE} }}; RETURN $matches;");
    let answers = port.commit(&sql, prepared.params)?;
    if answers.last().and_then(Value::as_bool) != Some(true) { return Err(conflict()); }
    Ok(AnalysisRow { rev: prepared.revision, analysis: analysis.clone() })
}

pub(crate) struct PreparedAnalysis {
    pub(crate) params: Value,
    pub(crate) revision: u64,
}

pub(crate) fn prepare_analysis(
    port: &dyn StorePort, analysis: &Analysis, expected_rev: u64,
) -> Result<PreparedAnalysis, SbError> {
    analysis.validate()?;
    let current_source = source_row(port, &analysis.source.asset)?;
    if current_source.source != analysis.source || current_source.item_revision != analysis.scope_revision { return Err(conflict()); }
    let rev = expected_rev.checked_add(1).ok_or_else(conflict)?;
    let refs = analysis.faces.iter().filter_map(|obs| obs.face_id.as_ref()).chain(&analysis.held_face_ids)
        .map(|id| format!("face.{id}")).collect();
    let linked = read_records_inner(port, &analysis.source.workspace, &refs)?;
    if refs.len() != linked.len() || linked.values().any(|row| !row.active
        || !matches!(&row.fact, Fact::Face { face } if face.source == analysis.source))
    { return Err(conflict()); }
    let guards: Vec<_> = linked.into_iter().map(|(key, row)| json!({"key":key, "rev":row.rev})).collect();
    let params = json!({
        "key":analysis_key(&analysis.source), "s":analysis.source, "source_item":analysis.source.asset,
        "rev":rev, "expected":expected_rev,
        "analysis":text(&json!(analysis).to_string()), "guards":guards,
        "gallery_key":gallery_key(&analysis.source.workspace),"gallery_rev":analysis.gallery_revision,
        "source_rev":analysis.scope_revision,
    });
    Ok(PreparedAnalysis { params, revision: rev })
}

pub(crate) const ANALYSIS_CAS_GUARDS: &str = "
LET $workspace = SELECT VALUE <string>store_id FROM ONLY type::record('sb_meta', 'store');
LET $current = (SELECT VALUE rev FROM ONLY type::record('sb_face_analysis', $key)) ?? 0;
LET $gallery = (SELECT VALUE rev FROM ONLY type::record('sb_face_review', $gallery_key)) ?? 0;
LET $still_linked = $guards.map(|$g| (
    (SELECT VALUE rev FROM ONLY type::record('sb_face_review', $g.key)) = $g.rev
));
LET $matches = $workspace = <string>$s.workspace AND $source_available
    AND $source_name = <string>$s.asset AND $source.hash = $s.content AND $source.rev = $source_rev
    AND $current = $expected AND $gallery = $gallery_rev
    AND !($still_linked CONTAINS false);";

pub(crate) const ANALYSIS_CAS_WRITE: &str = "
UPSERT type::record('sb_face_analysis', $key) SET analysis_json = string::slice($analysis, 1),
    rev = $rev RETURN NONE;";

pub(crate) fn read_repair_rows(
    port: &dyn StorePort, keys: &BTreeSet<(EntryKind, String)>,
) -> Result<voxvulgi_subjects::rows::RepairRows, SbError> {
    #[derive(Deserialize)]
    struct RepairRow { row_key: String, rev: u64, value_json: String, field_save: BTreeMap<String, String> }
    let mut repaired = BTreeMap::new();
    let ids: Vec<_> = keys.iter().map(|(_, key)| key).collect();
    for batch in ids.chunks(100) {
        let rows: Vec<RepairRow> = read_last(port, "
SELECT row_key, rev, value_json, field_save FROM $keys.map(|$key| type::record('sb_face_review', $key))
    WHERE value_json != NONE;", json!({"keys":batch}))?;
        for row in rows {
            repaired.insert((EntryKind::FaceReview, row.row_key, "face_review".into()),
                (row.field_save.get("face_review").cloned(), decode(&row.value_json)?, row.rev));
        }
    }
    Ok(repaired)
}
