//! Checked Sourcebook tag writes for an explicitly confirmed Facial selection.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use voxvulgi_kernel::{store_ext::read_last, ErrorCode, SbError, StorePort};

use crate::{
    face_review::{conflict, gallery_key, SourceRow},
    tags::{check_tag_id, link_key, plan_tag_links, LinkRow, TagKind, TagRow, READ_LINKS_SQL, READ_TAGS_SQL},
    ItemIdentity, PlanOutcome, SaveContext,
};

pub const SCHEMA: &[&str] = &[
    "DEFINE TABLE IF NOT EXISTS sb_face_batch TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_face_batch_selection ON TABLE sb_face_batch FIELDS selection, row_index;",
];

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub tag_id: String,
    pub revision: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct LinkStamp {
    pub revision: u64,
    pub linked: bool,
    pub save_id: Option<String>,
}

impl From<Option<&LinkRow>> for LinkStamp {
    fn from(row: Option<&LinkRow>) -> Self {
        row.map_or_else(Self::default, |row| Self {
            revision: row.rev,
            linked: row.linked,
            save_id: row.field_save.get("linked").cloned(),
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub source: SourceRow,
    pub target: Target,
    pub gallery_revision: u64,
    pub before: LinkStamp,
    pub linked: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Receipt {
    pub operation_id: String,
    pub actor: String,
    pub actor_verified: bool,
    op_hash: String,
    pub item_id: String,
    pub target: Target,
    pub before: LinkStamp,
    pub after: LinkStamp,
}

fn active_tag(port: &dyn StorePort, tag_id: &str) -> Result<TagRow, SbError> {
    check_tag_id(tag_id)?;
    let rows: Vec<TagRow> = read_last(port, READ_TAGS_SQL, json!({"tag_ids":[tag_id]}))?;
    rows.into_iter()
        .find(|row| row.kind == TagKind::Tag && row.is_active())
        .ok_or_else(|| SbError::new(ErrorCode::NotFound, "Choose an existing active Gallery tag."))
}

pub fn target(port: &dyn StorePort, tag_id: &str) -> Result<Target, SbError> {
    let tag = active_tag(port, tag_id)?;
    Ok(Target { tag_id: tag.tag_id, revision: tag.rev })
}

pub fn link(port: &dyn StorePort, tag: &Target, item_id: &str) -> Result<LinkStamp, SbError> {
    let rows: Vec<LinkRow> = read_last(port, READ_LINKS_SQL, json!({"keys":[link_key(&tag.tag_id,item_id)]}))?;
    Ok(LinkStamp::from(rows.first()))
}

pub fn decode_receipt(value: Value) -> Result<Receipt, SbError> {
    serde_json::from_value(value)
        .map_err(|_| SbError::new(ErrorCode::StoreRefused, "A stored Gallery tag receipt is unreadable."))
}

fn receipt_key(operation: &str) -> String {
    format!("tag.{operation}")
}

pub fn read_receipt(port: &dyn StorePort, operation: &str, actor: &str) -> Result<Option<Receipt>, SbError> {
    let stored: Option<String> = read_last(
        port,
        "RETURN (SELECT VALUE body FROM ONLY type::record('sb_face_batch', $key)) ?? NULL;",
        json!({"key":receipt_key(operation)}),
    )?;
    stored
        .map(|body| {
            let receipt: Receipt = serde_json::from_str(&body)
                .map_err(|_| SbError::new(ErrorCode::StoreRefused, "A stored Gallery tag receipt is unreadable."))?;
            if receipt.actor == actor && receipt.operation_id == operation {
                Ok(receipt)
            } else {
                Err(operation_reused())
            }
        })
        .transpose()
}

fn operation_reused() -> SbError {
    SbError::new(ErrorCode::OperationReused, "This operation ID already belongs to a different tag change.")
}

pub fn plan(
    port: &dyn StorePort,
    change: &Change,
    ctx: &SaveContext,
    items: impl FnOnce(&TagRow) -> Result<Vec<(ItemIdentity, Option<LinkRow>, Option<String>)>, SbError>,
) -> Result<PlanOutcome, SbError> {
    if let Some(prior) = read_receipt(port, &ctx.op_id, &ctx.actor)? {
        if prior.op_hash != ctx.op_hash || prior.actor_verified != ctx.actor_verified {
            return Err(operation_reused());
        }
        return Ok(PlanOutcome::AlreadyApplied(json!(prior)));
    }
    let tag = active_tag(port, &change.target.tag_id)?;
    let items = items(&tag)?;
    let [(identity, row, _)] = items.as_slice() else {
        return Err(conflict());
    };
    if tag.rev != change.target.revision
        || identity.item_id != change.source.source.asset
        || identity.hash.as_ref() != Some(&change.source.source.content)
        || LinkStamp::from(row.as_ref()) != change.before
    {
        return Err(conflict());
    }
    let mut receipt = Receipt {
        operation_id: ctx.op_id.clone(),
        actor: ctx.actor.clone(),
        actor_verified: ctx.actor_verified,
        op_hash: ctx.op_hash.clone(),
        item_id: identity.item_id.clone(),
        target: change.target.clone(),
        before: change.before.clone(),
        after: change.before.clone(),
    };
    if receipt.before.linked == change.linked {
        return Ok(PlanOutcome::NothingToDo(json!(receipt)));
    }
    let PlanOutcome::Planned(mut write) = plan_tag_links(&items, &tag, change.linked, ctx)? else {
        return Err(operation_reused());
    };
    receipt.after = LinkStamp {
        linked: change.linked,
        save_id: Some(ctx.save_id.clone()),
        revision: change.before.revision.checked_add(1).ok_or_else(conflict)?,
    };
    let source = &change.source.source;
    for (key, value) in json!({
        "asset":source.asset, "content":source.content, "workspace":source.workspace,
        "asset_rev":change.source.item_revision, "gallery":gallery_key(&source.workspace),
        "gallery_rev":change.gallery_revision, "tag_id":tag.tag_id, "tag_rev":tag.rev,
        "receipt_key":receipt_key(&ctx.op_id), "receipt_body":json!(receipt).to_string(),
    })
    .as_object()
    .into_iter()
    .flatten()
    {
        write.params[key] = value.clone();
    }
    write.commit_sql = CHECKED_COMMIT;
    Ok(PlanOutcome::Planned(write))
}

// Keep the same link row merge and stale-revision result consumed by the ordinary save.
const CHECKED_COMMIT: &str = crate::plan::commit_sql!(
    "library_item_tag",
    "LET $item = type::record('sb_item', $asset); \
     LET $tag = type::record('tag', $tag_id); \
     LET $registered = SELECT VALUE fetch_id FROM sb_fetched WHERE scrape_id = $content \
         AND state = 'registered' AND how = 'stored' AND <string>item_id = <string>$asset LIMIT 1; \
     LET $eligible = type::record('sb_meta', 'store').store_id = $workspace \
         AND ($item.removed ?? false) = false AND $item.hash = $content AND $item.rev = $asset_rev \
         AND type::record('library_item', $asset).file_status = 'available' AND $registered != [] \
         AND (type::record('sb_face_review', $gallery).rev ?? 0) = $gallery_rev \
         AND $tag.kind = 'tag' AND $tag.sb_state = 'active' AND $tag.rev = $tag_rev \
         AND (SELECT VALUE body FROM ONLY type::record('sb_face_batch', $receipt_key)) = NONE; ",
    "IF $eligible { (SELECT VALUE rev FROM ONLY type::record('library_item_tag', $r.key)) ?? 0 } ELSE { 9007199254740991 }",
    "CREATE type::record('sb_face_batch', $receipt_key) SET body = $receipt_body RETURN NONE; "
);
