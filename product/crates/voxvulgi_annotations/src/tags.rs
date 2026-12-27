//! Tags and albums (WP-0360, VV-0360-TD-004 to TD-010): names and their fold, the `tag` and
//! `library_item_tag` rows Sourcebook writes in the engine's existing tables, the indexes, and the
//! pure write plans (define, state, links, album moves, restore's fill rule).
//!
//! A tag record (key `<tag_id>`) holds `vv_id` (= tag_id, as the engine reads it), `name`,
//! `name_fold`, `kind` (`tag` or `album`), `sb_state` (`active`, `deleted`, `merged`),
//! `merged_into`, `rev`, `field_save {tag_name, tag_state}`, `last_op_id`, `last_op_hash`, `actor`,
//! `created_at_ms`, `updated_at_ms`. A link record (key `<tag_id>.<item_id>`) holds `item_id`,
//! `tag_id` (the tag id while linked, null while not), `sb_tag_id`, `linked`, `pos`,
//! `item_created_at_ms`, `actor`, `at_ms`, `rev`, `field_save {linked, tag_pos}`, `last_op_id`,
//! `last_op_hash`, `created_at_ms`. An untag detaches the row (linked false, tag_id and pos null);
//! nothing is deleted. JSON parameters cannot carry NONE, so detached values are stored as NULL
//! (decision D-2026-12-04-wp0360-mt01-gaps); every engine reader joins on `tag_id` and matches
//! neither NONE nor NULL.

use crate::order_key;
use crate::plan::{check_chunk_bytes, commit_sql, draft, identity_key, replay, rows_param, ItemIdentity, PlanOutcome, Replay, SaveContext, WritePlan};
use crate::restore::{check_count, outcome as restore_outcome, RestoreTally};
use crate::schema::{MAX_CHUNK_BYTES, MAX_ITEMS_PER_CHUNK};
use icu_normalizer::ComposingNormalizerBorrowed;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use voxvulgi_kernel::{EntryDraft, EntryKind, ErrorCode, ItemId, SbError};

/// Characters of a tag or album name after normalising.
pub const MAX_TAG_CHARS: usize = 64;
/// Active tags (kind tag) per library (start value).
pub const MAX_ACTIVE_TAGS: usize = 5_000;
/// Active albums per library (start value).
pub const MAX_ACTIVE_ALBUMS: usize = 1_000;
/// Linked tags of kind tag on one item.
pub const MAX_TAGS_PER_ITEM: usize = 64;
/// Members of one album.
pub const MAX_ALBUM_ITEMS: usize = 20_000;

/// Defined by the schema step after `annotations::SCHEMA` and the gallery's KIND_INDEX.
pub const TAG_SCHEMA: &[&str] = &["DEFINE INDEX IF NOT EXISTS idx_sb_tag_name ON TABLE tag FIELDS kind, name_fold;"];
/// The (tag, item) index of E17, ordered by the gallery's sort key (decision index).
pub const TAG_ITEM_INDEX: &str = "DEFINE INDEX IF NOT EXISTS idx_sb_tag_item ON TABLE library_item_tag FIELDS tag_id, item_created_at_ms;";
/// Album order.
pub const TAG_POS_INDEX: &str = "DEFINE INDEX IF NOT EXISTS idx_sb_tag_pos ON TABLE library_item_tag FIELDS tag_id, pos;";

/// Sourcebook tag rows for `$tag_ids` (strings). Missing records and tags without `sb_state`
/// (written by the old SQLite app) are absent.
pub const READ_TAGS_SQL: &str = "SELECT vv_id AS tag_id, name, name_fold, kind, sb_state, merged_into, rev, field_save, last_op_id, last_op_hash FROM $tag_ids.map(|$i| type::record('tag', $i)) WHERE sb_state != NONE;";
/// Sourcebook link rows for `$keys` (see [`link_key`]). Missing records and rows not written by
/// Sourcebook (no `sb_tag_id`) are absent.
pub const READ_LINKS_SQL: &str = "SELECT item_id, sb_tag_id, linked, pos, item_created_at_ms, rev, field_save, last_op_id, last_op_hash FROM $keys.map(|$k| type::record('library_item_tag', $k)) WHERE sb_tag_id != NONE;";

/// The rev the tag commit answers for a row whose name another active tag of its kind holds: it
/// never equals an expected rev, so the outcome is Stale and the save plans again from fresh reads.
pub const FOLD_HELD_REV: u64 = 9_007_199_254_740_991;

/// The conditional commit over `tag` rows (VV-0359-TD-017) plus the fold check of VV-0360-TD-006:
/// every row whose fields set `sb_state` 'active' and `name_fold` (with `kind`) answers
/// [`FOLD_HELD_REV`] when another active tag of that kind holds the fold, so nothing is applied.
/// WP-0372 (VV-0372-TD-005): the fold to check arrives guarded (`$r.fold`) and unguarded
/// (`$r.fold_raw`, see `rows_param`); a row stored as text matches the first arm, a row stored
/// typed before WP-0372 the second.
pub const TAG_COMMIT_SQL: &str = concat!(
    "LET $current = $rows.map(|$r| IF $r.fields.sb_state == 'active' AND $r.fold != NONE AND array::len((SELECT VALUE vv_id FROM tag WHERE kind = $r.fields.kind AND (name_fold = string::slice($r.fold, 1) OR name_fold = $r.fold_raw) AND sb_state = 'active' AND vv_id != $r.key LIMIT 1)) > 0 { 9007199254740991 } ELSE { (SELECT VALUE rev FROM ONLY type::record('tag', $r.key)) ?? 0 }); IF $current == $rows.map(|$r| $r.expected_rev) { FOR $r IN $rows { UPSERT type::record('tag', $r.key) MERGE ",
    voxvulgi_kernel::text_merge!(),
    " RETURN NONE; }; }; RETURN $current;"
);

/// The conditional commit for `library_item_tag` rows.
pub const LINK_COMMIT_SQL: &str = commit_sql!("library_item_tag");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TagKind {
    Tag,
    Album,
}

impl TagKind {
    pub fn as_str(self) -> &'static str {
        match self {
            TagKind::Tag => "tag",
            TagKind::Album => "album",
        }
    }

    fn noun(self) -> &'static str {
        match self {
            TagKind::Tag => "tag",
            TagKind::Album => "album",
        }
    }
}

/// A field the store answers as null reads as its default.
fn null_as_default<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(deserializer: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Clone, Deserialize)]
pub struct TagRow {
    pub tag_id: String,
    pub name: String,
    pub name_fold: String,
    pub kind: TagKind,
    /// `active`, `deleted` or `merged`.
    pub sb_state: String,
    pub merged_into: Option<String>,
    pub rev: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub field_save: BTreeMap<String, String>,
    pub last_op_id: Option<String>,
    pub last_op_hash: Option<String>,
}

impl TagRow {
    /// The state as journal lines carry it: `active`, `deleted` or `merged:<tag_id>`.
    pub fn state_text(&self) -> String {
        match (self.sb_state.as_str(), &self.merged_into) {
            ("merged", Some(into)) => format!("merged:{into}"),
            (state, _) => state.to_owned(),
        }
    }

    pub fn is_active(&self) -> bool {
        self.sb_state == "active"
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct LinkRow {
    pub item_id: String,
    pub sb_tag_id: String,
    pub linked: bool,
    pub pos: Option<String>,
    pub item_created_at_ms: i64,
    pub rev: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub field_save: BTreeMap<String, String>,
    pub last_op_id: Option<String>,
    pub last_op_hash: Option<String>,
}

/// The record key of the link of `item_id` to `tag_id`: `<tag_id>.<item_id>`.
pub fn link_key(tag_id: &str, item_id: &str) -> String {
    format!("{tag_id}.{item_id}")
}

/// Tag ids are caller-made UUIDs (lowercase, hyphenated).
pub fn check_tag_id(text: &str) -> Result<(), SbError> {
    let bytes = text.as_bytes();
    let ok = bytes.len() == 36
        && bytes.iter().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => matches!(b, b'0'..=b'9' | b'a'..=b'f'),
        });
    if ok {
        Ok(())
    } else {
        Err(SbError::invalid_input("Use a tag id that is a lowercase UUID; reload the tags and try again."))
    }
}

fn nfc() -> ComposingNormalizerBorrowed<'static> {
    ComposingNormalizerBorrowed::new_nfc()
}

/// The display name (decision tag-names): refuses a control character (Cc), U+2028, U+2029 and
/// U+FFFD; then NFC, trimmed, every run of Unicode white space as one U+0020; refuses an empty
/// result (INVALID_INPUT) and more than [`MAX_TAG_CHARS`] characters (TOO_LARGE). ZWJ and ZWNJ stay.
/// Calls [`normalise_display_name`] (WP-0361), so tag behaviour and its sentences are unchanged.
pub fn normalise_tag_name(text: &str) -> Result<String, SbError> {
    normalise_display_name(text)
}

/// A display name of a tag, album or subject (WP-0361, VV-0361-TD-006): the rule of
/// [`normalise_tag_name`] with sentences that say "name": refuses Cc, U+2028, U+2029 and U+FFFD;
/// NFC, trimmed, white space collapsed to one U+0020; 1 to [`MAX_TAG_CHARS`] (64) characters.
pub fn normalise_display_name(text: &str) -> Result<String, SbError> {
    if let Some(c) = text.chars().find(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{FFFD}')) {
        return Err(SbError::invalid_input(format!(
            "Remove the control or line-break character U+{:04X} from the name and save again.",
            c as u32
        )));
    }
    let composed = nfc().normalize(text);
    let collapsed = composed.split_whitespace().collect::<Vec<_>>().join(" ");
    let name = nfc().normalize(&collapsed).into_owned();
    let chars = name.chars().count();
    if chars == 0 {
        return Err(SbError::invalid_input("Type a name of at least one character."));
    }
    if chars > MAX_TAG_CHARS {
        return Err(SbError::new(
            ErrorCode::TooLarge,
            format!("The name has {chars} characters; shorten it to {MAX_TAG_CHARS} or fewer."),
        ));
    }
    Ok(name)
}

/// Unicode NFC of `text`, nothing else (WP-0361: YouTube handles in profile links).
pub fn nfc_text(text: &str) -> String {
    nfc().normalize(text).into_owned()
}

/// The comparison key `name_fold`: NFC(to_lowercase(NFC(name))), a canonical caseless match
/// without compatibility folding (decision tag-names).
pub fn fold_tag_name(name: &str) -> String {
    let n = nfc();
    n.normalize(&n.normalize(name).to_lowercase()).into_owned()
}

/// Refuse linking another tag of kind tag to an item that already has [`MAX_TAGS_PER_ITEM`]
/// (decision D-2026-12-04-wp0360-mt01-gaps): `items` pairs each item id with its linked tags of
/// kind tag other than the one being added. Callers check before planning a link of a kind-tag tag.
pub fn check_tags_per_item(items: &[(String, usize)]) -> Result<(), SbError> {
    match items.iter().find(|(_, linked)| *linked >= MAX_TAGS_PER_ITEM) {
        Some((item_id, _)) => Err(SbError::new(
            ErrorCode::TooLarge,
            format!("Item {item_id} already has {MAX_TAGS_PER_ITEM} tags; remove one before adding another."),
        )),
        None => Ok(()),
    }
}

fn tag_key(tag_id: &str, kind: TagKind) -> Map<String, Value> {
    let mut key = Map::new();
    key.insert("tag_id".into(), json!(tag_id));
    key.insert("tag_kind".into(), json!(kind.as_str()));
    key
}

/// The journal key of a link line: the item identity of `identity_key` plus `tag_id`, `tag_kind`.
fn link_entry_key(identity: &ItemIdentity, tag_id: &str, kind: TagKind) -> Map<String, Value> {
    let mut key = identity_key(identity, None);
    key.extend(tag_key(tag_id, kind));
    key
}

enum TagState {
    Active,
    Deleted,
    Merged(String),
}

fn parse_state(state: &str, own_id: &str) -> Result<TagState, SbError> {
    match state {
        "active" => Ok(TagState::Active),
        "deleted" => Ok(TagState::Deleted),
        _ => match state.strip_prefix("merged:") {
            Some(into) if check_tag_id(into).is_ok() && into != own_id => Ok(TagState::Merged(into.to_owned())),
            _ => Err(SbError::invalid_input(format!(
                "'{state}' is not a tag state; use active, deleted or merged:<another tag id>."
            ))),
        },
    }
}

fn state_fields(fields: &mut Value, state: &TagState) {
    let (sb_state, into) = match state {
        TagState::Active => ("active", Value::Null),
        TagState::Deleted => ("deleted", Value::Null),
        TagState::Merged(into) => ("merged", json!(into)),
    };
    fields["sb_state"] = json!(sb_state);
    fields["merged_into"] = into;
}

fn tag_value(tag_id: &str, kind: TagKind, name: &str, rev: u64, created: bool) -> Value {
    json!({"tag_id": tag_id, "kind": kind.as_str(), "name": name, "rev": rev, "created": created})
}

fn plan_of(entries: Vec<EntryDraft>, commit_sql: &'static str, rows: Vec<(String, u64, Value)>) -> Result<PlanOutcome, SbError> {
    check_chunk_bytes(&entries)?;
    let (params, expected) = rows_param(rows);
    Ok(PlanOutcome::Planned(WritePlan { entries, commit_sql, params, expected }))
}

/// The fields of a new active tag row (create and restore).
fn new_tag_fields(tag_id: &str, kind: TagKind, name: &str, state: &TagState, ctx: &SaveContext) -> Value {
    let mut fields = json!({
        "vv_id": tag_id,
        "name": name,
        "name_fold": fold_tag_name(name),
        "kind": kind.as_str(),
        "rev": 1,
        "field_save": {"tag_name": ctx.save_id, "tag_state": ctx.save_id},
        "last_op_id": ctx.op_id,
        "last_op_hash": ctx.op_hash,
        "actor": ctx.actor,
        "created_at_ms": ctx.at_ms,
        "updated_at_ms": ctx.at_ms,
    });
    state_fields(&mut fields, state);
    fields
}

/// Plan `sourcebook.tag.define` (VV-0360-TD-022). `existing` None creates a tag `new_tag_id` of
/// `kind`; Some renames it (kind and `new_tag_id` ignored). `holder_of_fold` is an active tag of
/// the kind whose `name_fold` equals the new name's fold: a create answers NothingToDo with it
/// (`created` false); a rename to it is INVALID_INPUT ("A tag named X exists; merge into it
/// instead"). A create writes `tag.name` and `tag.state`, a rename one `tag.name`.
pub fn plan_tag_define(
    new_tag_id: &str,
    kind: TagKind,
    existing: Option<&TagRow>,
    holder_of_fold: Option<&TagRow>,
    name: &str,
    expected_rev: u64,
    ctx: &SaveContext,
) -> Result<PlanOutcome, SbError> {
    let name = normalise_tag_name(name)?;
    let fold = fold_tag_name(&name);
    let Some(tag) = existing else {
        check_tag_id(new_tag_id)?;
        if let Some(holder) = holder_of_fold.filter(|h| h.kind == kind && h.is_active() && h.name_fold == fold) {
            let value = |created| tag_value(&holder.tag_id, holder.kind, &holder.name, holder.rev, created);
            if replay(holder.last_op_id.as_deref(), holder.last_op_hash.as_deref(), ctx)? == Replay::Same {
                return Ok(PlanOutcome::AlreadyApplied(value(holder.rev == 1)));
            }
            return Ok(PlanOutcome::NothingToDo(value(false)));
        }
        if expected_rev != 0 {
            return Err(SbError::new(
                ErrorCode::RevConflict,
                format!("No {} {new_tag_id} exists yet; send expected_rev 0 to create it.", kind.noun()),
            ));
        }
        let fields = new_tag_fields(new_tag_id, kind, &name, &TagState::Active, ctx);
        let key = tag_key(new_tag_id, kind);
        let entries = vec![
            draft(EntryKind::TagName, key.clone(), 1, json!(name), ctx),
            draft(EntryKind::TagState, key, 1, json!("active"), ctx),
        ];
        return plan_of(entries, TAG_COMMIT_SQL, vec![(new_tag_id.to_owned(), 0, fields)]);
    };
    check_tag_id(&tag.tag_id)?;
    if replay(tag.last_op_id.as_deref(), tag.last_op_hash.as_deref(), ctx)? == Replay::Same {
        return Ok(PlanOutcome::AlreadyApplied(tag_value(&tag.tag_id, tag.kind, &tag.name, tag.rev, tag.rev == 1)));
    }
    if !tag.is_active() {
        return Err(SbError::invalid_input(format!(
            "The {} {} was removed; bring it back with Undo before renaming it.",
            tag.kind.noun(),
            tag.name
        )));
    }
    if tag.rev != expected_rev {
        return Err(SbError::new(
            ErrorCode::RevConflict,
            format!("The {} changed elsewhere (current rev {}); reload it before renaming.", tag.kind.noun(), tag.rev),
        ));
    }
    if tag.name == name {
        return Ok(PlanOutcome::NothingToDo(tag_value(&tag.tag_id, tag.kind, &tag.name, tag.rev, false)));
    }
    if let Some(holder) = holder_of_fold.filter(|h| h.tag_id != tag.tag_id && h.kind == tag.kind && h.is_active() && h.name_fold == fold) {
        let sentence = match tag.kind {
            TagKind::Tag => format!("A tag named {} exists; merge into it instead.", holder.name),
            TagKind::Album => format!("An album named {} exists; merge into it instead.", holder.name),
        };
        return Err(SbError::invalid_input(sentence));
    }
    let rev = tag.rev + 1;
    let fields = json!({
        "name": name,
        "name_fold": fold,
        "kind": tag.kind.as_str(),
        "sb_state": "active",
        "rev": rev,
        "field_save": {"tag_name": ctx.save_id},
        "last_op_id": ctx.op_id,
        "last_op_hash": ctx.op_hash,
        "actor": ctx.actor,
        "updated_at_ms": ctx.at_ms,
    });
    let entries = vec![draft(EntryKind::TagName, tag_key(&tag.tag_id, tag.kind), rev, json!(name), ctx)];
    plan_of(entries, TAG_COMMIT_SQL, vec![(tag.tag_id.clone(), tag.rev, fields)])
}

/// Plan a tag's state (`active`, `deleted` or `merged:<tag_id>`; the end of a retire run and its
/// undo). One `tag.state` line. Back to `active` carries kind and fold, so the commit refuses it
/// while another active tag of the kind holds the name.
pub fn plan_tag_state(tag: &TagRow, state: &str, ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    check_tag_id(&tag.tag_id)?;
    let parsed = parse_state(state, &tag.tag_id)?;
    let value = |rev: u64, now: &str| json!({"tag_id": tag.tag_id, "kind": tag.kind.as_str(), "state": now, "rev": rev});
    if replay(tag.last_op_id.as_deref(), tag.last_op_hash.as_deref(), ctx)? == Replay::Same {
        return Ok(PlanOutcome::AlreadyApplied(value(tag.rev, &tag.state_text())));
    }
    if tag.state_text() == state {
        return Ok(PlanOutcome::NothingToDo(value(tag.rev, state)));
    }
    let rev = tag.rev + 1;
    let mut fields = json!({
        "rev": rev,
        "field_save": {"tag_state": ctx.save_id},
        "last_op_id": ctx.op_id,
        "last_op_hash": ctx.op_hash,
        "actor": ctx.actor,
        "updated_at_ms": ctx.at_ms,
    });
    state_fields(&mut fields, &parsed);
    if matches!(parsed, TagState::Active) {
        fields["kind"] = json!(tag.kind.as_str());
        // Checked, not written: the stored fold stays as it is (a fold stored typed before WP-0372
        // is not rewritten from its read-back form).
        fields["fold_check"] = json!(tag.name_fold);
    }
    let entries = vec![draft(EntryKind::TagState, tag_key(&tag.tag_id, tag.kind), rev, json!(state), ctx)];
    plan_of(entries, TAG_COMMIT_SQL, vec![(tag.tag_id.clone(), tag.rev, fields)])
}

fn check_link_items<A, B>(items: &[(ItemIdentity, A, B)], tag_id: &str, what: &str) -> Result<Vec<ItemId>, SbError> {
    check_count_items(items.len(), what)?;
    let mut seen = BTreeSet::new();
    let mut ids = Vec::with_capacity(items.len());
    for (identity, _, _) in items {
        let id = ItemId::try_from(identity.item_id.as_str())?;
        if !seen.insert(id.clone()) {
            return Err(SbError::invalid_input(format!("Item {id} is listed twice for tag {tag_id}; send each item once.")));
        }
        ids.push(id);
    }
    Ok(ids)
}

fn check_count_items(n: usize, what: &str) -> Result<(), SbError> {
    if n == 0 {
        return Err(SbError::invalid_input(format!("Choose at least one item to {what}.")));
    }
    if n > MAX_ITEMS_PER_CHUNK {
        return Err(SbError::new(
            ErrorCode::TooLarge,
            format!("Send at most {MAX_ITEMS_PER_CHUNK} items to {what} at once ({n} were sent)."),
        ));
    }
    Ok(())
}

fn check_pos(pos: &str) -> Result<(), SbError> {
    if pos.len() > order_key::MAX_KEY_LEN {
        return Err(SbError::new(
            ErrorCode::TooLarge,
            format!("The album order key is longer than {} characters; respace the album first.", order_key::MAX_KEY_LEN),
        ));
    }
    if !order_key::is_key(pos) {
        return Err(SbError::invalid_input(format!("'{pos}' is not an album order key; reload the album and try again.")));
    }
    Ok(())
}

/// Plan `sourcebook.tags.set` and one chunk of a bulk, retire or undo run: link or unlink 1 to 200
/// items to one active tag. Per item `(identity, current link row, wanted pos)`: for an album a
/// link needs the wanted order key (a linked member with another wanted key moves; None keeps its
/// key); for a tag of kind tag no key is allowed. Items already in the wanted state are left out;
/// one `tag.link` line per link change and, for albums, one `tag.pos` line per position change.
/// An unlink detaches: linked false, tag_id and pos null; the row stays. The 64-tag limit per item
/// is checked by the caller with [`check_tags_per_item`].
pub fn plan_tag_links(items: &[(ItemIdentity, Option<LinkRow>, Option<String>)], tag: &TagRow, linked: bool, ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    check_tag_id(&tag.tag_id)?;
    let ids = check_link_items(items, &tag.tag_id, if linked { "tag" } else { "untag" })?;
    if !tag.is_active() {
        return Err(SbError::invalid_input(format!(
            "The {} {} was removed; reload the tags and choose another.",
            tag.kind.noun(),
            tag.name
        )));
    }
    let album = tag.kind == TagKind::Album;
    let (mut applied, mut unchanged, mut rows, mut entries) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for ((identity, current, wanted_pos), id) in items.iter().zip(ids) {
        if let Some(row) = current {
            if row.sb_tag_id != tag.tag_id || row.item_id != id.as_str() {
                return Err(SbError::invalid_input(format!("The link row of item {id} belongs to another tag or item; reload and try again.")));
            }
            if replay(row.last_op_id.as_deref(), row.last_op_hash.as_deref(), ctx)? == Replay::Same {
                applied.push(id.to_string());
                continue;
            }
        }
        if let Some(pos) = wanted_pos {
            if !album {
                return Err(SbError::invalid_input("A tag has no order; send no position for a tag of kind tag."));
            }
            check_pos(pos)?;
        }
        let now_linked = current.as_ref().is_some_and(|r| r.linked);
        let now_pos = current.as_ref().and_then(|r| r.pos.clone());
        let (link_change, new_pos): (bool, Option<Option<String>>) = if linked {
            if now_linked {
                let moved = album && wanted_pos.as_ref().is_some_and(|p| Some(p) != now_pos.as_ref());
                (false, moved.then(|| wanted_pos.clone()))
            } else {
                if album && wanted_pos.is_none() {
                    return Err(SbError::invalid_input(format!("Item {id} needs a place in the album; send a position.")));
                }
                (true, if album { Some(wanted_pos.clone()) } else { None })
            }
        } else if now_linked {
            (true, if album && now_pos.is_some() { Some(None) } else { None })
        } else {
            (false, None)
        };
        if !link_change && new_pos.is_none() {
            unchanged.push(id.to_string());
            continue;
        }
        let expected = current.as_ref().map(|r| r.rev).unwrap_or(0);
        let rev = expected + 1;
        let mut field_save = Map::new();
        let mut fields = json!({
            "item_id": id.as_str(),
            "sb_tag_id": tag.tag_id,
            "actor": ctx.actor,
            "at_ms": ctx.at_ms,
            "rev": rev,
            "last_op_id": ctx.op_id,
            "last_op_hash": ctx.op_hash,
        });
        let key = link_entry_key(identity, &tag.tag_id, tag.kind);
        if link_change {
            fields["linked"] = json!(linked);
            fields["tag_id"] = if linked { json!(tag.tag_id) } else { Value::Null };
            field_save.insert("linked".into(), json!(ctx.save_id));
            entries.push(draft(EntryKind::TagLink, key.clone(), rev, json!(linked), ctx));
        }
        match &new_pos {
            Some(pos) => {
                fields["pos"] = json!(pos);
                field_save.insert("tag_pos".into(), json!(ctx.save_id));
                entries.push(draft(EntryKind::TagPos, key, rev, json!(pos), ctx));
            }
            None if link_change && !linked => fields["pos"] = Value::Null,
            None => {}
        }
        fields["field_save"] = Value::Object(field_save);
        if current.is_none() {
            fields["item_created_at_ms"] = json!(identity.created_at_ms);
            fields["created_at_ms"] = json!(ctx.at_ms);
            if fields.get("pos").is_none() {
                fields["pos"] = Value::Null;
            }
        }
        rows.push((link_key(&tag.tag_id, id.as_str()), expected, fields));
    }
    if rows.is_empty() {
        let value = json!({"changed": applied, "unchanged": unchanged, "journal_seqs": null, "retries": 0});
        return Ok(if applied.is_empty() { PlanOutcome::NothingToDo(value) } else { PlanOutcome::AlreadyApplied(value) });
    }
    plan_of(entries, LINK_COMMIT_SQL, rows)
}

/// Plan `sourcebook.tag.move`: one album member's new order key (one `tag.pos` line). Refused on a
/// tag of kind tag, on a member that is not linked and on a stale `expected_rev`.
pub fn plan_tag_move(item: &ItemIdentity, row: &LinkRow, tag: &TagRow, pos: &str, expected_rev: u64, ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    check_tag_id(&tag.tag_id)?;
    let id = ItemId::try_from(item.item_id.as_str())?;
    if tag.kind != TagKind::Album {
        return Err(SbError::invalid_input("Move works only in an album; a tag has no order."));
    }
    if row.sb_tag_id != tag.tag_id || row.item_id != id.as_str() {
        return Err(SbError::invalid_input(format!("The link row of item {id} belongs to another album or item; reload and try again.")));
    }
    let value = |rev: u64, now: Option<&str>, previous: Option<&str>| json!({"item_id": id.as_str(), "pos": now, "previous_pos": previous, "rev": rev});
    if replay(row.last_op_id.as_deref(), row.last_op_hash.as_deref(), ctx)? == Replay::Same {
        return Ok(PlanOutcome::AlreadyApplied(value(row.rev, row.pos.as_deref(), None)));
    }
    if !tag.is_active() {
        return Err(SbError::invalid_input(format!("The album {} was removed; reload the albums.", tag.name)));
    }
    if !row.linked {
        return Err(SbError::invalid_input(format!("Item {id} is not in the album {}; reload the album.", tag.name)));
    }
    if row.rev != expected_rev {
        return Err(SbError::new(
            ErrorCode::RevConflict,
            format!("The album changed elsewhere (current rev {}); reload it before moving.", row.rev),
        ));
    }
    check_pos(pos)?;
    if row.pos.as_deref() == Some(pos) {
        return Ok(PlanOutcome::NothingToDo(value(row.rev, Some(pos), Some(pos))));
    }
    let rev = row.rev + 1;
    let fields = json!({
        "pos": pos,
        "rev": rev,
        "field_save": {"tag_pos": ctx.save_id},
        "actor": ctx.actor,
        "at_ms": ctx.at_ms,
        "last_op_id": ctx.op_id,
        "last_op_hash": ctx.op_hash,
    });
    let entries = vec![draft(EntryKind::TagPos, link_entry_key(item, &tag.tag_id, tag.kind), rev, json!(pos), ctx)];
    plan_of(entries, LINK_COMMIT_SQL, vec![(link_key(&tag.tag_id, id.as_str()), row.rev, fields)])
}

/// The folded definition of one source tag to restore (its id, kind, latest name and state).
#[derive(Debug, Clone)]
pub struct RestoreTagFields {
    pub tag_id: String,
    pub kind: TagKind,
    pub name: Option<String>,
    /// `active`, `deleted` or `merged:<tag_id of this profile>` (the caller maps the target).
    pub state: Option<String>,
}

fn check_restore_entries(entries: &[EntryDraft]) -> Result<(), SbError> {
    if entries.len() > MAX_ITEMS_PER_CHUNK {
        return Err(SbError::new(
            ErrorCode::TooLarge,
            format!(
                "This restore chunk would write {} safety-copy lines; send fewer tags or links so a save holds at most {MAX_ITEMS_PER_CHUNK} lines and {MAX_CHUNK_BYTES} bytes.",
                entries.len()
            ),
        ));
    }
    Ok(())
}

/// Plan restore's tag definitions (decision restore, fill rule VV-0364-TD-014) for 1 to 200 source
/// tags, each `(this profile's mapped tag row, the source facts)`. A mapped tag keeps its name and
/// state (equal counts `already`, other `kept`); a source tag with no mapped row is made with the
/// source id, name and state (`tag.name` and `tag.state` lines, `written`); a state None is made
/// active. A source tag without a name fact and without a row is not made. Two new active tags of
/// one kind and fold in one chunk: the second is `kept` (not made). At most 100 new tags per chunk
/// (two lines each).
pub fn plan_restore_tag_defs(defs: &[(Option<TagRow>, RestoreTagFields)], ctx: &SaveContext) -> Result<(PlanOutcome, RestoreTally), SbError> {
    check_count(defs.len(), "tag")?;
    let mut seen = BTreeSet::new();
    let mut new_folds = BTreeSet::new();
    let mut tally = RestoreTally::default();
    let (mut rows, mut entries) = (Vec::new(), Vec::new());
    for (current, wanted) in defs {
        let target = current.as_ref().map(|r| r.tag_id.as_str()).unwrap_or(wanted.tag_id.as_str());
        check_tag_id(target)?;
        if !seen.insert(target.to_owned()) {
            return Err(SbError::invalid_input(format!("Tag {target} is listed twice; send each tag once.")));
        }
        let name = wanted.name.as_deref().map(normalise_tag_name).transpose()?;
        if let Some(row) = current {
            let same_op = replay(row.last_op_id.as_deref(), row.last_op_hash.as_deref(), ctx)? == Replay::Same;
            if let Some(name) = &name {
                count_fill(&mut tally, EntryKind::TagName, same_op || &row.name == name);
            }
            if let Some(state) = &wanted.state {
                count_fill(&mut tally, EntryKind::TagState, same_op || &row.state_text() == state);
            }
            continue;
        }
        let Some(name) = name else { continue };
        let state_text = wanted.state.clone().unwrap_or_else(|| "active".to_owned());
        let state = parse_state(&state_text, &wanted.tag_id)?;
        if matches!(state, TagState::Active) && !new_folds.insert((wanted.kind.as_str(), fold_tag_name(&name))) {
            RestoreTally::count(&mut tally.kept, EntryKind::TagName);
            RestoreTally::count(&mut tally.kept, EntryKind::TagState);
            continue;
        }
        RestoreTally::count(&mut tally.written, EntryKind::TagName);
        RestoreTally::count(&mut tally.written, EntryKind::TagState);
        let key = tag_key(&wanted.tag_id, wanted.kind);
        entries.push(draft(EntryKind::TagName, key.clone(), 1, json!(name), ctx));
        entries.push(draft(EntryKind::TagState, key, 1, json!(state_text), ctx));
        rows.push((wanted.tag_id.clone(), 0, new_tag_fields(&wanted.tag_id, wanted.kind, &name, &state, ctx)));
    }
    check_restore_entries(&entries)?;
    restore_outcome(rows, entries, TAG_COMMIT_SQL, tally)
}

/// Fill rule for a value this profile already has: equal counts `already`, another `kept`.
fn count_fill(tally: &mut RestoreTally, kind: EntryKind, already: bool) {
    RestoreTally::count(if already { &mut tally.already } else { &mut tally.kept }, kind);
}

/// Plan restore's links (decision restore) for 1 to 200 mapped (item, tag) pairs: `(this item's
/// identity, the current link row of (mapped tag, mapped item), the mapped tag row, the folded
/// `linked`, the folded `pos` (Some(None) = a null position))`. Fill rule: a link is written only
/// where no link row exists and the source says linked true (to an active tag; to a tag this
/// profile removed it counts `kept`), with the source's position for an album; a source "not
/// linked" with no row writes nothing and counts `already`; an existing row counts `already` when
/// equal, else `kept`.
#[allow(clippy::type_complexity)]
pub fn plan_restore_tag_links(items: &[(ItemIdentity, Option<LinkRow>, TagRow, Option<bool>, Option<Option<String>>)], ctx: &SaveContext) -> Result<(PlanOutcome, RestoreTally), SbError> {
    check_count(items.len(), "link")?;
    let mut seen = BTreeSet::new();
    let mut tally = RestoreTally::default();
    let (mut rows, mut entries) = (Vec::new(), Vec::new());
    for (identity, current, tag, linked, pos) in items {
        let id = ItemId::try_from(identity.item_id.as_str())?;
        check_tag_id(&tag.tag_id)?;
        let key = link_key(&tag.tag_id, id.as_str());
        if !seen.insert(key.clone()) {
            return Err(SbError::invalid_input(format!("Item {id} is listed twice for tag {}; send each link once.", tag.tag_id)));
        }
        if let Some(Some(p)) = pos {
            check_pos(p)?;
        }
        if let Some(row) = current {
            let same_op = replay(row.last_op_id.as_deref(), row.last_op_hash.as_deref(), ctx)? == Replay::Same;
            if let Some(linked) = linked {
                count_fill(&mut tally, EntryKind::TagLink, same_op || row.linked == *linked);
            }
            if let Some(pos) = pos {
                count_fill(&mut tally, EntryKind::TagPos, same_op || row.pos == *pos);
            }
            continue;
        }
        if *linked != Some(true) {
            for (kind, present) in [(EntryKind::TagLink, linked.is_some()), (EntryKind::TagPos, pos.is_some())] {
                if present {
                    RestoreTally::count(&mut tally.already, kind);
                }
            }
            continue;
        }
        if !tag.is_active() {
            RestoreTally::count(&mut tally.kept, EntryKind::TagLink);
            if pos.is_some() {
                RestoreTally::count(&mut tally.kept, EntryKind::TagPos);
            }
            continue;
        }
        let entry_key = link_entry_key(identity, &tag.tag_id, tag.kind);
        RestoreTally::count(&mut tally.written, EntryKind::TagLink);
        entries.push(draft(EntryKind::TagLink, entry_key.clone(), 1, json!(true), ctx));
        let mut field_save = Map::new();
        field_save.insert("linked".into(), json!(ctx.save_id));
        let new_pos = match pos {
            Some(Some(p)) => {
                RestoreTally::count(&mut tally.written, EntryKind::TagPos);
                entries.push(draft(EntryKind::TagPos, entry_key, 1, json!(p), ctx));
                field_save.insert("tag_pos".into(), json!(ctx.save_id));
                json!(p)
            }
            Some(None) => {
                RestoreTally::count(&mut tally.already, EntryKind::TagPos);
                Value::Null
            }
            None => Value::Null,
        };
        let fields = json!({
            "item_id": id.as_str(),
            "tag_id": tag.tag_id,
            "sb_tag_id": tag.tag_id,
            "linked": true,
            "pos": new_pos,
            "item_created_at_ms": identity.created_at_ms,
            "actor": ctx.actor,
            "at_ms": ctx.at_ms,
            "rev": 1,
            "field_save": field_save,
            "last_op_id": ctx.op_id,
            "last_op_hash": ctx.op_hash,
            "created_at_ms": ctx.at_ms,
        });
        rows.push((key, 0, fields));
    }
    check_restore_entries(&entries)?;
    restore_outcome(rows, entries, LINK_COMMIT_SQL, tally)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::test_support::{ctx, identity, stored};

    const OP: &str = "0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4";
    const OTHER: &str = "11111111-2222-4333-8444-555555555555";
    const T1: &str = "7a4f2c1e-9b3d-4e5f-8a6b-0c1d2e3f4a5b";
    const T2: &str = "0f1e2d3c-4b5a-4968-8776-655443322110";
    const A1: &str = "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d";

    fn tag(id: &str, kind: TagKind, name: &str, rev: u64) -> TagRow {
        TagRow {
            tag_id: id.into(),
            name: name.into(),
            name_fold: fold_tag_name(name),
            kind,
            sb_state: "active".into(),
            merged_into: None,
            rev,
            field_save: BTreeMap::from([("tag_name".into(), "s-old".into()), ("tag_state".into(), "s-old".into())]),
            last_op_id: Some(OTHER.into()),
            last_op_hash: Some("b".repeat(64)),
        }
    }

    fn link(tag_id: &str, item: &str, linked: bool, pos: Option<&str>, rev: u64) -> LinkRow {
        LinkRow {
            item_id: item.into(),
            sb_tag_id: tag_id.into(),
            linked,
            pos: pos.map(str::to_owned),
            item_created_at_ms: 1_700_000_000_000,
            rev,
            field_save: BTreeMap::new(),
            last_op_id: Some(OTHER.into()),
            last_op_hash: Some("b".repeat(64)),
        }
    }

    fn planned(outcome: PlanOutcome) -> WritePlan {
        match outcome {
            PlanOutcome::Planned(plan) => plan,
            other => panic!("expected a plan, got {other:?}"),
        }
    }

    fn n(map: &BTreeMap<String, u64>, kind: &str) -> u64 {
        map.get(kind).copied().unwrap_or(0)
    }

    #[test]
    fn wp0360_tag_name_normalisation_table() {
        let ok: [(&str, &str); 12] = [
            ("red gown", "red gown"),
            ("  red   gown  ", "red gown"),
            ("red\u{00A0}gown", "red gown"),        // no-break space is white space
            ("red\u{3000}\u{2003}gown", "red gown"), // ideographic and em space collapse to one
            ("cafe\u{301}", "caf\u{e9}"),            // decomposed é composes (NFC)
            ("caf\u{e9}", "caf\u{e9}"),
            ("\u{1112}\u{1161}\u{11AB}", "\u{D55C}"), // Hangul typed decomposed (NFD) composes
            ("outfit: red gown", "outfit: red gown"), // ': ' is plain text
            ("\u{928}\u{94D}\u{200D}", "\u{928}\u{94D}\u{200D}"), // ZWJ kept
            ("\u{6A9}\u{200C}\u{647}", "\u{6A9}\u{200C}\u{647}"), // ZWNJ kept
            ("\u{FF21}", "\u{FF21}"),                // fullwidth A stays fullwidth (no NFKC)
            ("Stage", "Stage"),                      // display name keeps its case
        ];
        for (input, want) in ok {
            assert_eq!(normalise_tag_name(input).unwrap(), want, "{input:?}");
        }
        assert_eq!(normalise_tag_name(&"x".repeat(MAX_TAG_CHARS)).unwrap().chars().count(), MAX_TAG_CHARS);
        assert_eq!(normalise_tag_name(&"\u{e9}".repeat(MAX_TAG_CHARS)).unwrap().chars().count(), MAX_TAG_CHARS, "characters, not bytes");
        assert_eq!(normalise_tag_name(&format!("  {}  ", "x".repeat(MAX_TAG_CHARS))).unwrap().len(), MAX_TAG_CHARS, "counted after trimming");
        // NFC first: 64 decomposed é (128 code points) are 64 characters
        assert!(normalise_tag_name(&"e\u{301}".repeat(MAX_TAG_CHARS)).is_ok());
        for (bad, code) in [
            ("", ErrorCode::InvalidInput),
            ("   ", ErrorCode::InvalidInput),
            ("\u{3000}", ErrorCode::InvalidInput),
            ("red\u{0}gown", ErrorCode::InvalidInput),
            ("red\tgown", ErrorCode::InvalidInput),  // Cc
            ("red gown\n", ErrorCode::InvalidInput), // Cc
            ("red\u{1B}gown", ErrorCode::InvalidInput),
            ("red\u{85}gown", ErrorCode::InvalidInput), // C1 control
            ("red\u{2028}gown", ErrorCode::InvalidInput),
            ("red\u{2029}gown", ErrorCode::InvalidInput),
            ("red\u{FFFD}gown", ErrorCode::InvalidInput),
        ] {
            assert_eq!(normalise_tag_name(bad).unwrap_err().code, code, "{bad:?}");
        }
        let long = normalise_tag_name(&"x".repeat(MAX_TAG_CHARS + 1)).unwrap_err();
        assert_eq!(long.code, ErrorCode::TooLarge);
        assert!(long.message.contains("65 characters"), "{}", long.message);
        for error in [normalise_tag_name("").unwrap_err(), normalise_tag_name("a\u{2028}").unwrap_err(), long] {
            assert!(error.message.ends_with('.'), "{}", error.message);
        }
    }

    #[test]
    fn wp0361_display_name_neutral_sentences() {
        // normalise_display_name holds the rule; normalise_tag_name gives exactly its answers
        let inputs = [
            "Summer", "  Summer   ODD  ", "\u{1109}\u{1165}\u{11BC}\u{1106}\u{1165}", "\u{C368}\u{BA38}", "Lee\u{00A0}Eunseo", "",
            "   ", "a\tb", "a\u{2028}b", "a\u{FFFD}", "\u{928}\u{94D}\u{200D}",
        ];
        let long = "x".repeat(MAX_TAG_CHARS + 1);
        for input in inputs.iter().copied().chain([long.as_str()]) {
            let display = normalise_display_name(input);
            let tag = normalise_tag_name(input);
            match (&display, &tag) {
                (Ok(a), Ok(b)) => assert_eq!(a, b, "{input:?}"),
                (Err(a), Err(b)) => assert_eq!((a.code, &a.message), (b.code, &b.message), "{input:?}"),
                _ => panic!("{input:?}: {display:?} vs {tag:?}"),
            }
        }
        assert_eq!(normalise_display_name("  Summer   ODD  ").unwrap(), "Summer ODD");
        // decomposed and composed Hangul are one name
        assert_eq!(normalise_display_name("\u{110A}\u{1165}\u{1106}\u{1165}").unwrap(), normalise_display_name("\u{C368}\u{BA38}").unwrap());
        // the sentences say "name", never "tag" or "album"
        let errors = [
            normalise_display_name("").unwrap_err(),
            normalise_display_name("a\u{2028}").unwrap_err(),
            normalise_display_name(&long).unwrap_err(),
        ];
        assert_eq!(errors[0].code, ErrorCode::InvalidInput);
        assert_eq!(errors[1].code, ErrorCode::InvalidInput);
        assert_eq!(errors[2].code, ErrorCode::TooLarge);
        for error in errors {
            assert!(error.message.contains("name"), "{}", error.message);
            assert!(!error.message.to_lowercase().contains("tag") && !error.message.to_lowercase().contains("album"), "{}", error.message);
            assert!(error.message.ends_with('.'), "{}", error.message);
        }
    }

    #[test]
    fn wp0360_fold_table_documented_cases() {
        let same: [(&str, &str); 7] = [
            ("Red Gown", "red gown"),
            ("RED GOWN", "red gown"),
            ("CAF\u{c9}", "cafe\u{301}"),                     // composed and decomposed, any case
            ("Cafe\u{301}", "caf\u{e9}"),
            ("\u{1112}\u{1161}\u{11AB}", "\u{D55C}"),           // Hangul NFD and NFC: one fold
            ("\u{391}\u{3A3}\u{3A4}\u{3A1}\u{39F}", "\u{3B1}\u{3C3}\u{3C4}\u{3C1}\u{3BF}"), // Greek case
            ("\u{FF21}", "\u{FF41}"),                           // fullwidth A and fullwidth a: case folds
        ];
        for (a, b) in same {
            assert_eq!(fold_tag_name(&normalise_tag_name(a).unwrap()), fold_tag_name(&normalise_tag_name(b).unwrap()), "{a:?} {b:?}");
        }
        let apart: [(&str, &str); 6] = [
            ("\u{FF21}", "A"),   // fullwidth stays apart from ASCII (no compatibility folding)
            ("\u{FF21}", "a"),
            ("\u{2460}", "1"),   // circled one
            ("8\u{BD}", "81/2"), // vulgar fraction one half
            ("\u{DF}", "SS"),    // ß and SS: to_lowercase is not full case folding
            ("stage", "stage!"),
        ];
        for (a, b) in apart {
            assert_ne!(fold_tag_name(a), fold_tag_name(b), "{a:?} {b:?}");
        }
        // documented results
        assert_eq!(fold_tag_name("\u{DF}"), "\u{DF}");
        assert_eq!(fold_tag_name("SS"), "ss");
        assert_eq!(fold_tag_name("STRASSE"), "strasse");
        assert_eq!(fold_tag_name("\u{130}"), "i\u{307}", "Turkish dotted capital I lowercases by the default rule");
        assert_eq!(fold_tag_name("I"), "i", "dotless I is not produced");
        assert_eq!(fold_tag_name("\u{D55C}"), "\u{D55C}");
        assert_eq!(fold_tag_name("Caf\u{e9}"), "caf\u{e9}", "the fold is composed");
        assert_eq!(fold_tag_name("CAFE\u{301}"), "caf\u{e9}");
        // the fold is idempotent and equals the engine's lowercase for ASCII
        for name in ["Red Gown", "\u{130}stanbul", "\u{1112}\u{1161}\u{11AB}", "\u{FF21}BC"] {
            let once = fold_tag_name(name);
            assert_eq!(fold_tag_name(&once), once);
        }
    }

    #[test]
    fn wp0360_tag_schema_is_additive() {
        assert_eq!(TAG_SCHEMA, ["DEFINE INDEX IF NOT EXISTS idx_sb_tag_name ON TABLE tag FIELDS kind, name_fold;"]);
        for statement in TAG_SCHEMA.iter().chain([&TAG_ITEM_INDEX, &TAG_POS_INDEX]) {
            assert!(voxvulgi_kernel::schema::is_additive(statement), "{statement}");
            assert!(!statement.to_ascii_uppercase().contains("CONCURRENTLY"));
        }
        assert!(TAG_ITEM_INDEX.contains("idx_sb_tag_item ON TABLE library_item_tag FIELDS tag_id, item_created_at_ms;"));
        assert!(TAG_POS_INDEX.contains("idx_sb_tag_pos ON TABLE library_item_tag FIELDS tag_id, pos;"));
        // SCHEMA is unchanged by this packet
        assert_eq!(crate::schema::SCHEMA.len(), 6);
        // the read SQL selects exactly the row fields
        for field in ["tag_id", "name", "name_fold", "kind", "sb_state", "merged_into", "rev", "field_save", "last_op_id", "last_op_hash"] {
            assert!(READ_TAGS_SQL.contains(field), "{field}");
        }
        assert!(READ_TAGS_SQL.contains("vv_id AS tag_id") && READ_TAGS_SQL.contains("WHERE sb_state != NONE"));
        for field in ["item_id", "sb_tag_id", "linked", "pos", "item_created_at_ms", "rev", "field_save", "last_op_id", "last_op_hash"] {
            assert!(READ_LINKS_SQL.contains(field), "{field}");
        }
        assert!(READ_LINKS_SQL.contains("type::record('library_item_tag', $k)") && READ_LINKS_SQL.contains("WHERE sb_tag_id != NONE"));
        assert_eq!(link_key(T1, "item9"), format!("{T1}.item9"));
        // no Sourcebook statement here deletes or removes anything
        for sql in [READ_TAGS_SQL, READ_LINKS_SQL, TAG_COMMIT_SQL, LINK_COMMIT_SQL] {
            let upper = sql.to_ascii_uppercase();
            assert!(!upper.contains("DELETE") && !upper.contains("REMOVE "), "{sql}");
        }
        // rows deserialize with null or missing optional fields
        let row: TagRow = serde_json::from_value(json!({"tag_id": T1, "name": "x", "name_fold": "x", "kind": "album", "sb_state": "merged",
            "merged_into": T2, "rev": 3, "field_save": null, "last_op_id": null, "last_op_hash": null})).unwrap();
        assert_eq!((row.kind, row.state_text(), row.field_save.is_empty()), (TagKind::Album, format!("merged:{T2}"), true));
        let row: LinkRow = serde_json::from_value(json!({"item_id": "i1", "sb_tag_id": T1, "linked": false, "pos": null,
            "item_created_at_ms": 5, "rev": 2, "last_op_id": null, "last_op_hash": null})).unwrap();
        assert!(!row.linked && row.pos.is_none() && row.field_save.is_empty());
        assert_eq!(serde_json::to_value(TagKind::Tag).unwrap(), json!("tag"));
        assert_eq!(serde_json::from_value::<TagKind>(json!("album")).unwrap(), TagKind::Album);
    }

    #[test]
    fn wp0360_tag_commit_sql_checks_fold() {
        let sql = TAG_COMMIT_SQL;
        assert!(sql.starts_with("LET $current = $rows.map(|$r| IF $r.fields.sb_state == 'active' AND $r.fold != NONE"));
        assert!(sql.contains("FROM tag WHERE kind = $r.fields.kind AND (name_fold = string::slice($r.fold, 1) OR name_fold = $r.fold_raw) AND sb_state = 'active' AND vv_id != $r.key"));
        assert!(sql.contains(&FOLD_HELD_REV.to_string()));
        assert!(sql.contains("(SELECT VALUE rev FROM ONLY type::record('tag', $r.key)) ?? 0"));
        assert!(sql.contains("IF $current == $rows.map(|$r| $r.expected_rev) { FOR $r IN $rows { UPSERT type::record('tag', $r.key) MERGE object::extend($r.fields, "));
        assert!(sql.contains(voxvulgi_kernel::text::TEXT_MERGE));
        assert!(sql.ends_with("RETURN $current;"));
        assert!(!sql.contains("BEGIN") && !sql.contains("COMMIT") && !sql.contains("THROW"));
        assert_eq!(FOLD_HELD_REV, voxvulgi_kernel::MAX_EXACT_INTEGER, "a whole number the commit answer can carry");
        assert_eq!(LINK_COMMIT_SQL, crate::items::ITEM_COMMIT_SQL.replace("sb_item", "library_item_tag"));
        // a held fold reads as Stale, so the save plans again
        let plan = planned(plan_tag_define(T1, TagKind::Tag, None, None, "red gown", 0, &ctx(OP)).unwrap());
        assert_eq!(
            crate::plan::commit_outcome(&plan, &[json!(null), json!(null), json!([FOLD_HELD_REV])]).unwrap(),
            crate::plan::CommitOutcome::Stale { current: vec![(T1.to_string(), FOLD_HELD_REV)] }
        );
        assert_eq!(crate::plan::commit_outcome(&plan, &[json!([0])]).unwrap(), crate::plan::CommitOutcome::Applied);
        // every plan that makes a row active carries kind and fold for the check
        let rows = |plan: &WritePlan| stored(&plan.params["rows"][0]);
        let create = rows(&plan);
        assert_eq!((create["sb_state"].clone(), create["kind"].clone(), create["name_fold"].clone()), (json!("active"), json!("tag"), json!("red gown")));
        let rename = planned(plan_tag_define(T1, TagKind::Tag, Some(&tag(T1, TagKind::Tag, "red gown", 2)), None, "Blue Gown", 2, &ctx(OP)).unwrap());
        let fields = rows(&rename);
        assert_eq!((fields["sb_state"].clone(), fields["kind"].clone(), fields["name_fold"].clone()), (json!("active"), json!("tag"), json!("blue gown")));
        let mut deleted = tag(A1, TagKind::Album, "Best", 4);
        deleted.sb_state = "deleted".into();
        let back = planned(plan_tag_state(&deleted, "active", &ctx(OP)).unwrap());
        let fields = rows(&back);
        assert_eq!((fields["sb_state"].clone(), fields["kind"].clone()), (json!("active"), json!("album")));
        // WP-0372: the fold is checked guarded and raw; a state change does not write it
        assert!(fields.get("name_fold").is_none() && fields.get("fold_check").is_none());
        assert_eq!((back.params["rows"][0]["fold"].clone(), back.params["rows"][0]["fold_raw"].clone()), (json!("~best"), json!("best")));
        assert_eq!((plan.params["rows"][0]["fold"].clone(), plan.params["rows"][0]["fold_raw"].clone()), (json!("~red gown"), json!("red gown")));
        // a delete carries no fold, so it is never refused by the check
        let gone = planned(plan_tag_state(&tag(T1, TagKind::Tag, "x", 1), "deleted", &ctx(OP)).unwrap());
        assert!(rows(&gone).get("name_fold").is_none() && gone.params["rows"][0].get("fold").is_none());
    }

    #[test]
    fn wp0360_plan_tag_define_create_rename_and_fold() {
        // create: tag.name and tag.state lines, rev 1, the row's fields
        let plan = planned(plan_tag_define(T1, TagKind::Tag, None, None, "  Red  Gown ", 0, &ctx(OP)).unwrap());
        assert_eq!(plan.commit_sql, TAG_COMMIT_SQL);
        assert_eq!(plan.expected, vec![(T1.to_string(), 0)]);
        let fields = &stored(&plan.params["rows"][0]);
        assert_eq!(fields["vv_id"], json!(T1));
        assert_eq!(fields["name"], json!("Red Gown"));
        assert_eq!(fields["name_fold"], json!("red gown"));
        assert_eq!(fields["kind"], json!("tag"));
        assert_eq!(fields["merged_into"], Value::Null);
        assert_eq!(fields["rev"], 1);
        assert_eq!(fields["field_save"], json!({"tag_name": ctx(OP).save_id, "tag_state": ctx(OP).save_id}));
        assert_eq!((fields["created_at_ms"].clone(), fields["updated_at_ms"].clone()), (json!(1_764_000_000_000i64), json!(1_764_000_000_000i64)));
        assert_eq!(fields["actor"], json!("operator"));
        assert_eq!(plan.params["rows"][0]["text"], json!({"name": "~Red Gown", "name_fold": "~red gown", "actor": "~operator"}), "free text guarded (WP-0372)");
        let kinds: Vec<(EntryKind, String, Value)> = plan.entries.iter().map(|e| (e.kind, e.field.clone(), e.after.clone())).collect();
        assert_eq!(kinds, vec![(EntryKind::TagName, "tag_name".into(), json!("Red Gown")), (EntryKind::TagState, "tag_state".into(), json!("active"))]);
        for entry in &plan.entries {
            assert_eq!(Value::Object(entry.key.clone()), json!({"tag_id": T1, "tag_kind": "tag"}));
            assert_eq!(entry.rev, 1);
        }
        // create of a held name returns the holder; a tag and an album may share a name
        let holder = tag(T2, TagKind::Tag, "red gown", 3);
        match plan_tag_define(T1, TagKind::Tag, None, Some(&holder), "RED GOWN", 0, &ctx(OP)).unwrap() {
            PlanOutcome::NothingToDo(v) => assert_eq!(v, json!({"tag_id": T2, "kind": "tag", "name": "red gown", "rev": 3, "created": false})),
            other => panic!("{other:?}"),
        }
        let album_holder = tag(A1, TagKind::Album, "red gown", 1);
        assert!(matches!(plan_tag_define(T1, TagKind::Tag, None, Some(&album_holder), "red gown", 0, &ctx(OP)).unwrap(), PlanOutcome::Planned(_)), "an album holds no tag name");
        let plan = planned(plan_tag_define(A1, TagKind::Album, None, Some(&holder), "Red Gown", 0, &ctx(OP)).unwrap());
        assert_eq!(plan.entries[0].key["tag_kind"], json!("album"));
        // a deleted holder holds nothing
        let mut retired = holder.clone();
        retired.sb_state = "deleted".into();
        assert!(matches!(plan_tag_define(T1, TagKind::Tag, None, Some(&retired), "red gown", 0, &ctx(OP)).unwrap(), PlanOutcome::Planned(_)));
        // create replay (the holder carries this operation): stored, created
        let mut made = tag(T1, TagKind::Tag, "red gown", 1);
        made.last_op_id = Some(OP.into());
        made.last_op_hash = Some("a".repeat(64));
        assert!(matches!(plan_tag_define(T2, TagKind::Tag, None, Some(&made), "red gown", 0, &ctx(OP)).unwrap(), PlanOutcome::AlreadyApplied(v) if v["created"] == json!(true)));
        assert_eq!(plan_tag_define(T1, TagKind::Tag, None, None, "x", 3, &ctx(OP)).unwrap_err().code, ErrorCode::RevConflict);
        assert_eq!(plan_tag_define("not-a-uuid", TagKind::Tag, None, None, "x", 0, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput);
        assert_eq!(plan_tag_define(&T1.to_uppercase(), TagKind::Tag, None, None, "x", 0, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput);
        assert_eq!(plan_tag_define(T1, TagKind::Tag, None, None, " ", 0, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput);
        assert_eq!(plan_tag_define(T1, TagKind::Tag, None, None, &"y".repeat(65), 0, &ctx(OP)).unwrap_err().code, ErrorCode::TooLarge);

        // rename: one tag.name line, rev + 1, field_save of tag_name only
        let current = tag(T1, TagKind::Tag, "red gown", 2);
        let plan = planned(plan_tag_define(T2, TagKind::Album, Some(&current), None, "Scarlet Gown", 2, &ctx(OP)).unwrap());
        assert_eq!(plan.expected, vec![(T1.to_string(), 2)]);
        assert_eq!(plan.entries.len(), 1);
        assert_eq!((plan.entries[0].kind, plan.entries[0].rev, plan.entries[0].after.clone()), (EntryKind::TagName, 3, json!("Scarlet Gown")));
        assert_eq!(Value::Object(plan.entries[0].key.clone()), json!({"tag_id": T1, "tag_kind": "tag"}), "kind of the row, not the request");
        let fields = &stored(&plan.params["rows"][0]);
        assert_eq!(fields["field_save"], json!({"tag_name": ctx(OP).save_id}));
        assert!(fields.get("vv_id").is_none() && fields.get("created_at_ms").is_none());
        // a case-only rename of the same tag is allowed (its own fold)
        let plan = planned(plan_tag_define(T1, TagKind::Tag, Some(&current), Some(&current), "Red Gown", 2, &ctx(OP)).unwrap());
        assert_eq!(plan.params["rows"][0]["text"]["name"], json!("~Red Gown"));
        // the same name: nothing to do
        assert!(matches!(plan_tag_define(T1, TagKind::Tag, Some(&current), None, " red  gown", 2, &ctx(OP)).unwrap(), PlanOutcome::NothingToDo(_)));
        // a rename to a held fold is refused with the sentence
        let other = tag(T2, TagKind::Tag, "Stage", 1);
        let refused = plan_tag_define(T1, TagKind::Tag, Some(&current), Some(&other), "STAGE", 2, &ctx(OP)).unwrap_err();
        assert_eq!(refused.code, ErrorCode::InvalidInput);
        assert_eq!(refused.message, "A tag named Stage exists; merge into it instead.");
        let album = tag(A1, TagKind::Album, "best", 1);
        let other_album = tag(T2, TagKind::Album, "Best Of", 1);
        assert_eq!(plan_tag_define(A1, TagKind::Album, Some(&album), Some(&other_album), "best of", 1, &ctx(OP)).unwrap_err().message, "An album named Best Of exists; merge into it instead.");
        // stale rev, removed tag, replay, reused operation
        assert_eq!(plan_tag_define(T1, TagKind::Tag, Some(&current), None, "new", 1, &ctx(OP)).unwrap_err().code, ErrorCode::RevConflict);
        let mut removed = current.clone();
        removed.sb_state = "deleted".into();
        assert_eq!(plan_tag_define(T1, TagKind::Tag, Some(&removed), None, "new", 2, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput);
        let mut done = current.clone();
        done.last_op_id = Some(OP.into());
        done.last_op_hash = Some("a".repeat(64));
        assert!(matches!(plan_tag_define(T1, TagKind::Tag, Some(&done), None, "new", 1, &ctx(OP)).unwrap(), PlanOutcome::AlreadyApplied(_)));
        done.last_op_hash = Some("c".repeat(64));
        assert_eq!(plan_tag_define(T1, TagKind::Tag, Some(&done), None, "new", 2, &ctx(OP)).unwrap_err().code, ErrorCode::OperationReused);
    }

    #[test]
    fn wp0360_plan_tag_state() {
        let t = tag(T1, TagKind::Tag, "red", 4);
        let plan = planned(plan_tag_state(&t, "deleted", &ctx(OP)).unwrap());
        assert_eq!(plan.expected, vec![(T1.to_string(), 4)]);
        assert_eq!((plan.entries[0].kind, plan.entries[0].field.as_str(), plan.entries[0].after.clone(), plan.entries[0].rev), (EntryKind::TagState, "tag_state", json!("deleted"), 5));
        let fields = &stored(&plan.params["rows"][0]);
        assert_eq!((fields["sb_state"].clone(), fields["merged_into"].clone()), (json!("deleted"), Value::Null));
        assert_eq!(fields["field_save"], json!({"tag_state": ctx(OP).save_id}));
        let merged = planned(plan_tag_state(&t, &format!("merged:{T2}"), &ctx(OP)).unwrap());
        let fields = &merged.params["rows"][0]["fields"];
        assert_eq!((fields["sb_state"].clone(), fields["merged_into"].clone()), (json!("merged"), json!(T2)));
        assert_eq!(merged.entries[0].after, json!(format!("merged:{T2}")));
        assert!(matches!(plan_tag_state(&t, "active", &ctx(OP)).unwrap(), PlanOutcome::NothingToDo(_)));
        let own = format!("merged:{T1}");
        for bad in ["gone", "merged:", own.as_str(), "merged:xyz", "Active"] {
            assert_eq!(plan_tag_state(&t, bad, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput, "{bad}");
        }
        let mut m = t.clone();
        m.sb_state = "merged".into();
        m.merged_into = Some(T2.into());
        assert!(matches!(plan_tag_state(&m, &format!("merged:{T2}"), &ctx(OP)).unwrap(), PlanOutcome::NothingToDo(_)));
    }

    #[test]
    fn wp0360_plan_tag_links_unchanged_left_out_and_limits() {
        let t = tag(T1, TagKind::Tag, "red", 1);
        let items = vec![
            (identity("a"), None, None),                                      // new row: links
            (identity("b"), Some(link(T1, "b", true, None, 3)), None),        // already linked
            (identity("c"), Some(link(T1, "c", false, None, 2)), None),       // detached: links again
        ];
        let plan = planned(plan_tag_links(&items, &t, true, &ctx(OP)).unwrap());
        assert_eq!(plan.commit_sql, LINK_COMMIT_SQL);
        assert_eq!(plan.expected, vec![(format!("{T1}.a"), 0), (format!("{T1}.c"), 2)]);
        assert_eq!(plan.entries.len(), 2, "one tag.link line per change, no tag.pos for a tag");
        assert!(plan.entries.iter().all(|e| e.kind == EntryKind::TagLink && e.field == "linked" && e.after == json!(true)));
        let a = &stored(&plan.params["rows"][0]);
        // exactly the link-row fields of decision link-rows on a new row
        let mut names: Vec<&str> = a.as_object().unwrap().keys().map(String::as_str).collect();
        names.sort();
        assert_eq!(names, ["actor", "at_ms", "created_at_ms", "field_save", "item_created_at_ms", "item_id", "last_op_hash", "last_op_id", "linked", "pos", "rev", "sb_tag_id", "tag_id"]);
        assert_eq!((a["tag_id"].clone(), a["sb_tag_id"].clone(), a["linked"].clone(), a["pos"].clone()), (json!(T1), json!(T1), json!(true), Value::Null));
        assert_eq!(a["item_created_at_ms"], json!(1_700_000_000_000i64), "copied from the library row");
        assert_eq!(a["field_save"], json!({"linked": ctx(OP).save_id}));
        assert_eq!(a["rev"], 1);
        let c = &stored(&plan.params["rows"][1]);
        assert!(c.get("item_created_at_ms").is_none() && c.get("created_at_ms").is_none(), "only when the row is first written");
        assert_eq!(c["rev"], 3);
        // link keys carry the item identity, tag id and kind
        assert_eq!(
            Value::Object(plan.entries[0].key.clone()),
            json!({"item_id": "a", "media_path": "D_media/a.jpg", "service": "instagram", "media_id": "ma", "hash": null, "tag_id": T1, "tag_kind": "tag"})
        );
        // all in the wanted state: nothing to do; a replay: stored
        match plan_tag_links(&[(identity("b"), Some(link(T1, "b", true, None, 3)), None)], &t, true, &ctx(OP)).unwrap() {
            PlanOutcome::NothingToDo(v) => assert_eq!((v["changed"].clone(), v["unchanged"].clone()), (json!([]), json!(["b"]))),
            other => panic!("{other:?}"),
        }
        let mut mine = link(T1, "b", true, None, 4);
        mine.last_op_id = Some(OP.into());
        mine.last_op_hash = Some("a".repeat(64));
        assert!(matches!(plan_tag_links(&[(identity("b"), Some(mine), None)], &t, true, &ctx(OP)).unwrap(), PlanOutcome::AlreadyApplied(v) if v["changed"] == json!(["b"])));
        // limits: 1 to 200 items, each once, an active tag, no position for a tag
        let make = |n: usize| (0..n).map(|i| (identity(&format!("i{i:04}")), None, None)).collect::<Vec<_>>();
        assert_eq!(planned(plan_tag_links(&make(200), &t, true, &ctx(OP)).unwrap()).entries.len(), 200);
        assert_eq!(plan_tag_links(&make(201), &t, true, &ctx(OP)).unwrap_err().code, ErrorCode::TooLarge);
        assert_eq!(plan_tag_links(&[], &t, true, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput);
        assert_eq!(plan_tag_links(&[(identity("a"), None, None), (identity("a"), None, None)], &t, true, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput);
        let mut gone = t.clone();
        gone.sb_state = "merged".into();
        assert_eq!(plan_tag_links(&make(1), &gone, true, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput);
        assert_eq!(plan_tag_links(&[(identity("a"), None, Some("a0".into()))], &t, true, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput);
        assert_eq!(plan_tag_links(&[(identity("a"), Some(link(T2, "a", true, None, 1)), None)], &t, false, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput, "another tag's row");
        // 64 tags per item: the caller's check (decision D-2026-12-04-wp0360-mt01-gaps)
        assert!(check_tags_per_item(&[("a".into(), 0), ("b".into(), 63)]).is_ok());
        let full = check_tags_per_item(&[("a".into(), 3), ("b".into(), 64)]).unwrap_err();
        assert_eq!(full.code, ErrorCode::TooLarge);
        assert!(full.message.contains("Item b already has 64 tags"), "{}", full.message);
        assert!(check_tags_per_item(&[]).is_ok());
    }

    #[test]
    fn wp0360_unlink_detaches_tag_id() {
        let t = tag(T1, TagKind::Tag, "red", 1);
        let items = vec![
            (identity("a"), Some(link(T1, "a", true, None, 5)), None), // linked: detaches
            (identity("b"), Some(link(T1, "b", false, None, 2)), None), // detached already
            (identity("c"), None, None),                                // no row: nothing
        ];
        let plan = planned(plan_tag_links(&items, &t, false, &ctx(OP)).unwrap());
        assert_eq!(plan.expected, vec![(format!("{T1}.a"), 5)]);
        let a = &stored(&plan.params["rows"][0]);
        assert_eq!((a["linked"].clone(), a["tag_id"].clone(), a["pos"].clone()), (json!(false), Value::Null, Value::Null));
        assert_eq!(a["sb_tag_id"], json!(T1), "the row stays and keeps its tag");
        assert_eq!(a["rev"], 6, "revs stay monotonic");
        assert_eq!(plan.entries.len(), 1);
        assert_eq!((plan.entries[0].kind, plan.entries[0].after.clone()), (EntryKind::TagLink, json!(false)));
        // no statement removes the row
        assert!(!LINK_COMMIT_SQL.to_ascii_uppercase().contains("DELETE"));
        assert!(matches!(plan_tag_links(&items[1..], &t, false, &ctx(OP)).unwrap(), PlanOutcome::NothingToDo(_)));
    }

    #[test]
    fn wp0360_album_links_write_pos() {
        let album = tag(A1, TagKind::Album, "best", 1);
        let items = vec![
            (identity("a"), None, Some("a0".to_string())),                                 // new member
            (identity("b"), Some(link(A1, "b", true, Some("a1"), 2)), Some("a2".to_string())), // moves
            (identity("c"), Some(link(A1, "c", true, Some("a3"), 2)), None),               // keeps its key
            (identity("d"), Some(link(A1, "d", true, Some("a4"), 2)), Some("a4".to_string())), // same key
        ];
        let plan = planned(plan_tag_links(&items, &album, true, &ctx(OP)).unwrap());
        assert_eq!(plan.expected, vec![(format!("{A1}.a"), 0), (format!("{A1}.b"), 2)]);
        let kinds: Vec<(EntryKind, Value)> = plan.entries.iter().map(|e| (e.kind, e.after.clone())).collect();
        assert_eq!(kinds, vec![(EntryKind::TagLink, json!(true)), (EntryKind::TagPos, json!("a0")), (EntryKind::TagPos, json!("a2"))]);
        assert!(plan.entries.iter().all(|e| e.key["tag_kind"] == json!("album")));
        let a = &stored(&plan.params["rows"][0]);
        assert_eq!((a["pos"].clone(), a["field_save"].clone()), (json!("a0"), json!({"linked": ctx(OP).save_id, "tag_pos": ctx(OP).save_id})));
        let b = &stored(&plan.params["rows"][1]);
        assert!(b.get("linked").is_none(), "a move changes only the position");
        assert_eq!((b["pos"].clone(), b["field_save"].clone()), (json!("a2"), json!({"tag_pos": ctx(OP).save_id})));
        // an unlink of a member writes tag.link false and tag.pos null
        let plan = planned(plan_tag_links(&[(identity("b"), Some(link(A1, "b", true, Some("a1"), 2)), None)], &album, false, &ctx(OP)).unwrap());
        let kinds: Vec<(EntryKind, Value)> = plan.entries.iter().map(|e| (e.kind, e.after.clone())).collect();
        assert_eq!(kinds, vec![(EntryKind::TagLink, json!(false)), (EntryKind::TagPos, Value::Null)]);
        assert_eq!(plan.params["rows"][0]["fields"]["pos"], Value::Null);
        // a new member needs a position; positions are keys
        assert_eq!(plan_tag_links(&[(identity("z"), None, None)], &album, true, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput);
        assert_eq!(plan_tag_links(&[(identity("z"), None, Some("a00".into()))], &album, true, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput);
        let long = format!("a0{}1", "0".repeat(47));
        assert_eq!(plan_tag_links(&[(identity("z"), None, Some(long))], &album, true, &ctx(OP)).unwrap_err().code, ErrorCode::TooLarge);
        // keys from keys_between append in the order given
        let keys = order_key::keys_between(Some("a4"), None, 3).unwrap();
        let members: Vec<_> = ["x", "y", "z"].iter().zip(&keys).map(|(i, k)| (identity(i), None, Some(k.clone()))).collect();
        let plan = planned(plan_tag_links(&members, &album, true, &ctx(OP)).unwrap());
        let pos: Vec<String> = plan.entries.iter().filter(|e| e.kind == EntryKind::TagPos).map(|e| e.after.as_str().unwrap().to_owned()).collect();
        assert_eq!(pos, keys);
        assert!(pos.windows(2).all(|w| w[0] < w[1]) && pos[0].as_str() > "a4");
    }

    #[test]
    fn wp0360_plan_tag_move() {
        let album = tag(A1, TagKind::Album, "best", 1);
        let row = link(A1, "b", true, Some("a1"), 3);
        let plan = planned(plan_tag_move(&identity("b"), &row, &album, "Zz", 3, &ctx(OP)).unwrap());
        assert_eq!(plan.expected, vec![(format!("{A1}.b"), 3)]);
        assert_eq!(plan.entries.len(), 1);
        assert_eq!((plan.entries[0].kind, plan.entries[0].after.clone(), plan.entries[0].rev), (EntryKind::TagPos, json!("Zz"), 4));
        let fields = &stored(&plan.params["rows"][0]);
        assert_eq!((fields["pos"].clone(), fields["rev"].clone(), fields["field_save"].clone()), (json!("Zz"), json!(4), json!({"tag_pos": ctx(OP).save_id})));
        assert!(fields.get("linked").is_none() && fields.get("tag_id").is_none());
        // undo of a move saves the previous key back exactly
        let mut moved = row.clone();
        moved.pos = Some("Zz".into());
        moved.rev = 4;
        let undo = planned(plan_tag_move(&identity("b"), &moved, &album, "a1", 4, &ctx("22222222-3333-4444-8555-666666666666")).unwrap());
        assert_eq!(undo.params["rows"][0]["fields"]["pos"], json!("a1"));
        // the same key: nothing; refusals
        assert!(matches!(plan_tag_move(&identity("b"), &row, &album, "a1", 3, &ctx(OP)).unwrap(), PlanOutcome::NothingToDo(v) if v["pos"] == json!("a1")));
        assert_eq!(plan_tag_move(&identity("b"), &row, &album, "Zz", 2, &ctx(OP)).unwrap_err().code, ErrorCode::RevConflict);
        assert_eq!(plan_tag_move(&identity("b"), &row, &tag(A1, TagKind::Tag, "t", 1), "Zz", 3, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput);
        assert_eq!(plan_tag_move(&identity("b"), &link(A1, "b", false, None, 3), &album, "Zz", 3, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput);
        assert_eq!(plan_tag_move(&identity("b"), &row, &album, "b1", 3, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput);
        assert_eq!(plan_tag_move(&identity("c"), &row, &album, "Zz", 3, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput, "row of another item");
        let long = format!("a0{}1", "0".repeat(47));
        assert_eq!(plan_tag_move(&identity("b"), &row, &album, &long, 3, &ctx(OP)).unwrap_err().code, ErrorCode::TooLarge);
        let mut mine = row.clone();
        mine.last_op_id = Some(OP.into());
        mine.last_op_hash = Some("a".repeat(64));
        assert!(matches!(plan_tag_move(&identity("b"), &mine, &album, "Zz", 2, &ctx(OP)).unwrap(), PlanOutcome::AlreadyApplied(_)));
    }

    #[test]
    fn wp0360_restore_tag_fill_rule() {
        let mut restore = ctx(OP);
        restore.actor = "restore".into();
        let fields = |id: &str, kind: TagKind, name: Option<&str>, state: Option<&str>| RestoreTagFields {
            tag_id: id.into(),
            kind,
            name: name.map(str::to_owned),
            state: state.map(str::to_owned),
        };
        const T3: &str = "33333333-4444-4555-8666-777777777777";
        const T4: &str = "44444444-5555-4666-8777-888888888888";
        let mine = tag(T1, TagKind::Tag, "Red Gown", 2);
        let defs = vec![
            (Some(mine.clone()), fields(T1, TagKind::Tag, Some("Red Gown"), Some("active"))), // by id, equal: already
            (Some(mine.clone()), fields(T2, TagKind::Tag, Some("red gown"), Some("deleted"))), // by name: kept, kept
            (None, fields(A1, TagKind::Album, Some("best"), Some("active"))),                 // new: written
            (None, fields(T3, TagKind::Tag, Some("old"), Some(&format!("merged:{T1}")))),      // new, merged
            (None, fields(T4, TagKind::Tag, None, Some("active"))),                          // no name: not made
        ];
        // a tag listed twice (by its mapped row) is refused
        assert_eq!(plan_restore_tag_defs(&defs, &restore).unwrap_err().code, ErrorCode::InvalidInput);
        let defs: Vec<_> = defs.into_iter().enumerate().filter(|(i, _)| *i != 1).map(|(_, d)| d).collect();
        let (outcome, tally) = plan_restore_tag_defs(&defs, &restore).unwrap();
        let plan = planned(outcome);
        assert_eq!(plan.commit_sql, TAG_COMMIT_SQL);
        assert_eq!(plan.expected, vec![(A1.to_string(), 0), (T3.to_string(), 0)]);
        let album = &stored(&plan.params["rows"][0]);
        assert_eq!((album["vv_id"].clone(), album["kind"].clone(), album["sb_state"].clone(), album["actor"].clone()), (json!(A1), json!("album"), json!("active"), json!("restore")));
        let merged = &stored(&plan.params["rows"][1]);
        assert_eq!((merged["sb_state"].clone(), merged["merged_into"].clone()), (json!("merged"), json!(T1)));
        assert_eq!(plan.entries.len(), 4);
        assert!(plan.entries.iter().all(|e| e.actor == "restore" && e.rev == 1));
        assert_eq!((n(&tally.written, "tag.name"), n(&tally.written, "tag.state")), (2, 2));
        assert_eq!((n(&tally.already, "tag.name"), n(&tally.already, "tag.state")), (1, 1));
        // mapped by name: this profile's tag keeps its name and state
        let (outcome, tally) = plan_restore_tag_defs(&[(Some(mine.clone()), fields(T2, TagKind::Tag, Some("RED GOWN"), Some("deleted")))], &restore).unwrap();
        assert!(matches!(outcome, PlanOutcome::NothingToDo(_)));
        assert_eq!((n(&tally.kept, "tag.name"), n(&tally.kept, "tag.state")), (1, 1));
        // two new active tags of one fold in one chunk: the second is kept
        let (outcome, tally) = plan_restore_tag_defs(&[(None, fields(T3, TagKind::Tag, Some("x"), None)), (None, fields(T4, TagKind::Tag, Some("X"), None))], &restore).unwrap();
        assert_eq!(planned(outcome).expected.len(), 1);
        assert_eq!(n(&tally.kept, "tag.name"), 1);

        // links
        let t = tag(T1, TagKind::Tag, "red", 2);
        let album = tag(A1, TagKind::Album, "best", 1);
        let mut removed = tag(T2, TagKind::Tag, "gone", 3);
        removed.sb_state = "deleted".into();
        let items = vec![
            (identity("a"), None, t.clone(), Some(true), None),                                  // written
            (identity("a"), None, album.clone(), Some(true), Some(Some("a1".to_string()))),       // written with pos
            (identity("b"), None, t.clone(), Some(false), None),                                 // not linked, no row: already
            (identity("c"), Some(link(T1, "c", true, None, 2)), t.clone(), Some(true), None),     // equal: already
            (identity("d"), Some(link(A1, "d", true, Some("a5"), 2)), album.clone(), Some(true), Some(Some("a2".to_string()))), // kept pos
            (identity("e"), Some(link(T1, "e", false, None, 4)), t.clone(), Some(true), None),    // detached here: kept
            (identity("f"), None, removed.clone(), Some(true), None),                            // removed tag: kept
        ];
        let (outcome, tally) = plan_restore_tag_links(&items, &restore).unwrap();
        let plan = planned(outcome);
        assert_eq!(plan.commit_sql, LINK_COMMIT_SQL);
        assert_eq!(plan.expected, vec![(format!("{T1}.a"), 0), (format!("{A1}.a"), 0)]);
        let kinds: Vec<(EntryKind, Value)> = plan.entries.iter().map(|e| (e.kind, e.after.clone())).collect();
        assert_eq!(kinds, vec![(EntryKind::TagLink, json!(true)), (EntryKind::TagLink, json!(true)), (EntryKind::TagPos, json!("a1"))]);
        let row = &stored(&plan.params["rows"][1]);
        assert_eq!((row["tag_id"].clone(), row["linked"].clone(), row["pos"].clone(), row["actor"].clone()), (json!(A1), json!(true), json!("a1"), json!("restore")));
        assert_eq!(row["field_save"], json!({"linked": ctx(OP).save_id, "tag_pos": ctx(OP).save_id}));
        assert_eq!((n(&tally.written, "tag.link"), n(&tally.written, "tag.pos")), (2, 1));
        assert_eq!(n(&tally.already, "tag.link"), 3, "b (not linked, no row), c (equal), d (equal link)");
        assert_eq!((n(&tally.kept, "tag.link"), n(&tally.kept, "tag.pos")), (2, 1), "e and f; d's position");
        assert_eq!(n(&tally.already, "tag.link") + n(&tally.kept, "tag.link") + n(&tally.written, "tag.link"), 7);
        // a rerun with the rows now present changes nothing
        let again = vec![(identity("a"), Some(link(T1, "a", true, None, 1)), t.clone(), Some(true), None)];
        let (outcome, tally) = plan_restore_tag_links(&again, &restore).unwrap();
        assert!(matches!(outcome, PlanOutcome::NothingToDo(_)));
        assert_eq!(n(&tally.already, "tag.link"), 1);
        // a pair twice and a bad position are refused; 200 lines per chunk
        let twice = vec![(identity("a"), None, t.clone(), Some(true), None), (identity("a"), None, t.clone(), Some(true), None)];
        assert_eq!(plan_restore_tag_links(&twice, &restore).unwrap_err().code, ErrorCode::InvalidInput);
        let bad = vec![(identity("a"), None, album.clone(), Some(true), Some(Some("a00".to_string())))];
        assert_eq!(plan_restore_tag_links(&bad, &restore).unwrap_err().code, ErrorCode::InvalidInput);
        let many: Vec<_> = (0..101).map(|i| (identity(&format!("m{i:04}")), None, album.clone(), Some(true), Some(Some("a1".to_string())))).collect();
        assert_eq!(plan_restore_tag_links(&many, &restore).unwrap_err().code, ErrorCode::TooLarge, "202 lines");
        assert!(plan_restore_tag_links(&many[..100], &restore).is_ok());
    }
}
