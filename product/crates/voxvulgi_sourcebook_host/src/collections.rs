//! Tags and albums (WP-0360, VV-0360-TD-020 to TD-027): `sourcebook.tags.list`, `.tag.define`,
//! `.tags.set`, `.tag.move`, `.tag.retire`, `.bulk.apply` and `.bulk.undo`, the `BulkHost` the
//! run driver of `voxvulgi_sourcebook::bulk` saves through, and the links of `item.get`. Reads and
//! planning run outside any lock; every write goes through the save sequence.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::Instant;

use serde_json::{json, Value};
use voxvulgi_annotations::order_key::{key_between, keys_between};
use voxvulgi_annotations::{
    check_tags_per_item, fold_tag_name, link_key, normalise_tag_name, plan_tag_define, plan_tag_links, plan_tag_move,
    ItemIdentity, LinkRow, PlanOutcome, SaveContext, TagKind, TagRow, MAX_ACTIVE_ALBUMS, MAX_ACTIVE_TAGS,
};
use voxvulgi_annotations::WritePlan;
use voxvulgi_kernel::{now_ms, CancelFlag, EntryKind, ErrorCode, OperationId, SbError, StorePort};
use voxvulgi_sourcebook::bulk::{self, BulkHost, BulkInput, Change, SavedChunk, ViewIds};
use voxvulgi_sourcebook::gallery_plans::tag_marks;
use voxvulgi_sourcebook::tags;

use crate::items::{host_save, identities};
use crate::port_ext::{not_found, read_at, text};
use crate::runs::{self, Finished, RunCtx};
use crate::save::{OnStale, SaveResult};
use crate::{canonical_sha256, new_uuid, Host};

fn uuid_of(input: &Value, field: &str) -> Result<String, SbError> {
    let raw = text(input, field).unwrap_or_default();
    uuid::Uuid::parse_str(raw).map(|u| u.to_string())
        .map_err(|_| SbError::invalid_input(format!("Send {field} as the id of a tag or album.")))
}

fn kind_of(input: &Value) -> Result<Option<TagKind>, SbError> {
    match input.get("kind") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => serde_json::from_value(value.clone()).map(Some)
            .map_err(|_| SbError::invalid_input("Send kind as tag or album.")),
    }
}

fn kind_name(kind: TagKind) -> &'static str {
    if kind == TagKind::Album { "album" } else { "tag" }
}

fn context(op: &str, op_hash: String, actor: &str, actor_verified: bool) -> SaveContext {
    SaveContext { save_id: new_uuid(), op_id: op.to_owned(), op_hash, actor: actor.to_owned(), actor_verified, at_ms: now_ms() }
}

/// The tag record `tag_id`, or NOT_FOUND.
pub(crate) fn tag(port: &dyn StorePort, tag_id: &str) -> Result<TagRow, SbError> {
    tags::tag_rows(port, &[tag_id.to_owned()])?.into_iter().next()
        .ok_or_else(|| SbError::new(ErrorCode::NotFound, "No such tag or album exists; reload the list."))
}

fn trace_tag(host: &Host, command: &str, kind: TagKind, outcome: &str) {
    host.emit("sourcebook_tag", json!({"command": command, "kind": kind_name(kind), "outcome": outcome}), "info");
}

/// `sourcebook.tags.list`.
pub(crate) fn list(host: &Host, input: &Value) -> Result<Value, SbError> {
    let started = Instant::now();
    let include_retired = input.get("include_retired").and_then(Value::as_bool).unwrap_or(false);
    let with_counts = input.get("with_counts").and_then(Value::as_bool).unwrap_or(true);
    let entries = tags::list_tags(host.port(), kind_of(input)?, include_retired, with_counts)?;
    Ok(json!({"tags": entries, "elapsed_ms": started.elapsed().as_millis() as u64}))
}

/// `sourcebook.tag.define`: create (tag_id null) or rename.
pub(crate) fn define(host: &Host, input: &Value, op: &OperationId, actor: &str, verified: bool, cancel: &CancelFlag) -> Result<Value, SbError> {
    let port = host.port();
    let name = normalise_tag_name(text(input, "name").unwrap_or_default())?;
    let fold = fold_tag_name(&name);
    let expected_rev = input.get("expected_rev").and_then(Value::as_u64).unwrap_or(0);
    let existing = match input.get("tag_id") {
        None | Some(Value::Null) => None,
        Some(_) => Some(tag(port, &uuid_of(input, "tag_id")?)?),
    };
    let kind = match &existing {
        Some(row) => row.kind,
        None => kind_of(input)?.ok_or_else(|| SbError::invalid_input("Send kind as tag or album for a new one."))?,
    };
    if existing.is_none() && tags::active_by_fold(port, kind, &fold)?.is_none() {
        let active = tags::list_tags(port, Some(kind), false, false)?.len();
        let max = if kind == TagKind::Album { MAX_ACTIVE_ALBUMS } else { MAX_ACTIVE_TAGS };
        if active >= max {
            return Err(SbError::new(ErrorCode::TooLarge, format!("There are already {max} {}s; merge or delete some first.", kind_name(kind))));
        }
    }
    let tag_id = existing.as_ref().map_or_else(new_uuid, |row| row.tag_id.clone());
    let op_hash = canonical_sha256(&json!({"command": "sourcebook.tag.define", "tag_id": input.get("tag_id"), "kind": kind_name(kind), "name": name, "expected_rev": expected_rev}));
    let ctx = context(op.as_str(), op_hash, actor, verified);
    let creating = existing.is_none();
    let plan = || {
        let current = if creating { None } else { Some(tag(port, &tag_id)?) };
        let holder = tags::active_by_fold(port, kind, &fold)?.filter(|row| row.tag_id != tag_id);
        plan_tag_define(&tag_id, kind, current.as_ref(), holder.as_ref(), &name, expected_rev, &ctx)
    };
    // A fold held by another active tag answers Stale and the save plans again (mt01-gaps (3)).
    let result = host_save(host, "sourcebook.tag.define", op.as_str(), actor, 1, cancel, plan, OnStale::Retry);
    trace_tag(host, "sourcebook.tag.define", kind, result.as_ref().map_or_else(|e| e.code.as_str(), |r| if matches!(r, SaveResult::Stored(_)) { "stored" } else { "applied" }));
    match result? {
        SaveResult::Stored(value) => Ok(value),
        SaveResult::Applied { plan, .. } => Ok(json!({
            "tag_id": tag_id, "kind": kind_name(kind), "name": name,
            "rev": plan.expected.first().map_or(1, |(_, rev)| rev + 1), "created": creating,
        })),
    }
}

/// Where linked album members go: after `after` (start when None) and before the next member.
fn album_gap(port: &dyn StorePort, album: &str, place: &Value) -> Result<(Option<String>, Option<String>), SbError> {
    match place {
        Value::Null => Ok((tags::album_last_pos(port, album)?, None)),
        Value::String(text) if text == "end" => Ok((tags::album_last_pos(port, album)?, None)),
        Value::Object(map) if map.contains_key("after") => match map.get("after").and_then(Value::as_str) {
            None => Ok((None, first_pos(port, album)?)),
            Some(item) => {
                let row = member(port, album, item)?;
                Ok((row.pos.clone(), tags::album_neighbours(port, album, item)?.1))
            }
        },
        _ => Err(SbError::invalid_input("Send place as \"end\", {after: item id or null} or {pos: key}.")),
    }
}

fn first_pos(port: &dyn StorePort, album: &str) -> Result<Option<String>, SbError> {
    let first: Vec<String> = read_at(port,
        "SELECT VALUE pos FROM library_item_tag WHERE tag_id = $t AND linked = true ORDER BY pos LIMIT 1;", json!({"t": album}), 0)?;
    Ok(first.into_iter().next())
}

/// The linked member row of `item` in `album`, or NOT_FOUND.
fn member(port: &dyn StorePort, album: &str, item: &str) -> Result<LinkRow, SbError> {
    tags::link_rows(port, album, &[item.to_owned()])?.into_iter().next().flatten().filter(|row| row.linked)
        .ok_or_else(|| SbError::new(ErrorCode::NotFound, "That picture is not in this album; reload the album."))
}

fn ids_of(input: &Value, max: usize) -> Result<Vec<String>, SbError> {
    let list = input.get("item_ids").and_then(Value::as_array)
        .ok_or_else(|| SbError::invalid_input(format!("Send item_ids as a list of 1 to {max} item ids.")))?;
    let mut ids: Vec<String> = Vec::new();
    for value in list {
        let id = voxvulgi_kernel::ItemId::try_from(value.as_str().unwrap_or_default().trim())?.as_str().to_owned();
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    if ids.is_empty() || ids.len() > max {
        return Err(SbError::new(ErrorCode::TooLarge, format!("Send 1 to {max} item ids ({} were sent).", ids.len())));
    }
    Ok(ids)
}

/// One link chunk: `(identity, current row, wanted pos)` per item, the 64-tags-per-item rule.
fn link_items(port: &dyn StorePort, host: &Host, tag: &TagRow, ids: &[String], linked: bool, place: &Value)
    -> Result<Vec<(ItemIdentity, Option<LinkRow>, Option<String>)>, SbError> {
    let found = identities(host, ids)?;
    let rows = tags::link_rows(port, &tag.tag_id, ids)?;
    let mut items = Vec::with_capacity(ids.len());
    for (id, row) in ids.iter().zip(rows) {
        let (identity, _) = found.get(id).ok_or_else(|| not_found(id))?;
        items.push((identity.clone(), row, None));
    }
    if !linked {
        return Ok(items);
    }
    let new: Vec<usize> = (0..items.len()).filter(|&i| !items[i].1.as_ref().is_some_and(|r| r.linked)).collect();
    if tag.kind == TagKind::Tag {
        let new_ids: Vec<String> = new.iter().map(|&i| items[i].0.item_id.clone()).collect();
        // The 64-tags-per-item rule (D-2026-12-04-wp0360-mt01-gaps (1)).
        let marks = tag_marks(port, &new_ids)?;
        let counts: Vec<(String, usize)> = new_ids.iter()
            .map(|id| (id.clone(), marks.get(id).map_or(0, |(shown, more)| shown.len() + more))).collect();
        check_tags_per_item(&counts)?;
    } else if !new.is_empty() || place.get("pos").is_some() {
        if let Some(pos) = place.get("pos") {
            let pos = pos.as_str().filter(|p| voxvulgi_annotations::order_key::is_key(p))
                .ok_or_else(|| SbError::invalid_input("Send pos as an album order key."))?;
            items.iter_mut().for_each(|item| item.2 = Some(pos.to_owned()));
        } else {
            let (a, b) = album_gap(port, &tag.tag_id, place)?;
            let keys = keys_between(a.as_deref(), b.as_deref(), new.len())?;
            for (&i, key) in new.iter().zip(keys) {
                items[i].2 = Some(key);
            }
        }
    }
    Ok(items)
}

/// `sourcebook.tags.set {tag_id, item_ids 1..200, linked, place}`: one save; in an album whose
/// keys would pass 48 bytes (D9), an album_respace run first and the save after it ({run_id}).
/// An exact `{pos}` (a move's Undo) is first resolved to the member it stands before, and placed
/// before that member's new key after the respace (D10); relative places plan again as they are.
pub(crate) fn set(host: &Host, input: &Value, op: &OperationId, actor: &str, verified: bool, cancel: &CancelFlag) -> Result<Value, SbError> {
    match set_once(host, input, op, actor, verified, cancel, None) {
        Err(error) if needs_respace(&error) && tag(host.port(), &uuid_of(input, "tag_id")?)?.kind == TagKind::Album => {
            let (album, actor, input, op_id) = (uuid_of(input, "tag_id")?, actor.to_owned(), input.clone(), op.as_str().to_owned());
            let anchors: Option<Anchors> = match input["place"]["pos"].as_str() {
                Some(key) => {
                    let ids = ids_of(&input, voxvulgi_annotations::MAX_ITEMS_PER_CHUNK)?;
                    let movers: Movers = ids.iter().map(|id| (album.clone(), id.clone())).collect();
                    let member = anchor_of(host.port(), &album, key, &movers)?;
                    Some(ids.into_iter().map(|id| ((album.clone(), id), (key.to_owned(), member.clone()))).collect())
                }
                None => None,
            };
            runs::start(host, op_id.clone(), "album_respace", canonical_sha256(&input), move |host: &Host, ctx: &RunCtx| {
                let bulk_host = HostBulk::new(host, &actor, verified);
                let (report, changes) = bulk::run_respace(host.port(), &bulk_host, &album, &|p| step(ctx, p), &ctx.cancel)
                    .map_err(|e| (e, Value::Null))?;
                ctx.keep_changes(changes);
                let op = OperationId::try_from(new_uuid().as_str()).map_err(|e| (e, Value::Null))?;
                let set = set_once(host, &input, &op, &actor, verified, &ctx.cancel, anchors.as_ref()).map_err(|e| (e, Value::Null))?;
                Ok(Finished { counts: json!({"items": report.items, "changed": report.changed}), report: json!({"respace": report, "set": set, "run_id": op_id}) })
            })
        }
        other => other,
    }
}

fn set_once(host: &Host, input: &Value, op: &OperationId, actor: &str, verified: bool, cancel: &CancelFlag, anchors: Option<&Anchors>) -> Result<Value, SbError> {
    let port = host.port();
    let tag_id = uuid_of(input, "tag_id")?;
    let ids = ids_of(input, voxvulgi_annotations::MAX_ITEMS_PER_CHUNK)?;
    let linked = input.get("linked").and_then(Value::as_bool)
        .ok_or_else(|| SbError::invalid_input("Send linked as true (add) or false (remove)."))?;
    let place = input.get("place").cloned().unwrap_or(Value::Null);
    let op_hash = canonical_sha256(&json!({"command": "sourcebook.tags.set", "tag_id": tag_id, "item_ids": ids, "linked": linked, "place": place}));
    let ctx = context(op.as_str(), op_hash, actor, verified);
    let mut kind = TagKind::Tag;
    let plan = || {
        let row = tag(port, &tag_id)?;
        kind = row.kind;
        let items = link_items(port, host, &row, &ids, linked, &place)?;
        match (anchors, plan_tag_links(&items, &row, linked, &ctx)?) {
            (Some(anchors), PlanOutcome::Planned(mut planned)) => {
                reanchor(port, &mut planned, anchors)?;
                Ok(PlanOutcome::Planned(planned))
            }
            (_, other) => Ok(other),
        }
    };
    let result = host_save(host, "sourcebook.tags.set", op.as_str(), actor, ids.len(), cancel, plan, OnStale::Retry);
    trace_tag(host, "sourcebook.tags.set", kind, result.as_ref().map_or_else(|e| e.code.as_str(), |_| "ok"));
    match result? {
        SaveResult::Stored(value) => Ok(value),
        SaveResult::Applied { seqs, plan, retries, .. } => {
            let (changed, unchanged): (Vec<&String>, Vec<&String>) = ids.iter()
                .partition(|id| plan.expected.iter().any(|(key, _)| *key == link_key(&tag_id, id)));
            Ok(json!({
                "changed": changed, "unchanged": unchanged,
                "journal_seqs": seqs.first().zip(seqs.last()).map(|(a, b)| json!([a, b])), "retries": retries,
            }))
        }
    }
}

/// Members of an album holding each of `$ps` (one indexed lookup per key, idx_sb_tag_pos).
const HOLDERS_SQL: &str = "RETURN $ps.map(|$p| (SELECT VALUE item_id FROM library_item_tag WHERE tag_id = $t AND pos = $p AND linked = true));";
/// The members' keys below `$p`, nearest first.
const BELOW_SQL: &str = "SELECT VALUE [item_id, pos] FROM library_item_tag WHERE tag_id = $t AND linked = true AND pos < $p ORDER BY pos DESC LIMIT $n;";
/// The members' keys from `$p` up, nearest first (the member a key stands before).
const FROM_SQL: &str = "SELECT VALUE [item_id, pos] FROM library_item_tag WHERE tag_id = $t AND linked = true AND pos >= $p ORDER BY pos LIMIT $n;";
/// The album's last keys, last first.
const LAST_SQL: &str = "SELECT VALUE [item_id, pos] FROM library_item_tag WHERE tag_id = $t AND linked = true ORDER BY pos DESC LIMIT $n;";
const MEMBER_POS_SQL: &str = "SELECT VALUE pos FROM type::record('library_item_tag', $k) WHERE linked = true;";

/// Where a link row's key goes: its wanted key (unless another member holds it), directly before
/// a member's key, or at the end of the album.
enum Want { Key(String), Before(String), End }

/// `(album, item)` of a link save's wanted key -> (that key, the member it stood before; None: the
/// end), resolved before a respace and placed again from the members' new keys after it (D10).
pub(crate) type Anchors = HashMap<(String, String), (String, Option<String>)>;
type Movers = HashSet<(String, String)>;

fn row_text(row: &Value, name: &str) -> Option<String> {
    row["fields"][name].as_str().map(str::to_owned)
}

/// Rows that set a key: (row index, album, item, key).
fn pos_rows(plan: &WritePlan) -> Vec<(usize, String, String, String)> {
    plan.params["rows"].as_array().into_iter().flatten().enumerate()
        .filter_map(|(i, r)| Some((i, row_text(r, "sb_tag_id")?, row_text(r, "item_id")?, row_text(r, "pos")?))).collect()
}

/// Members whose key this save rewrites (also to null): their old keys do not count.
fn movers_of(plan: &WritePlan) -> Movers {
    plan.params["rows"].as_array().into_iter().flatten().filter(|r| r["fields"].get("pos").is_some())
        .filter_map(|r| Some((row_text(r, "sb_tag_id")?, row_text(r, "item_id")?))).collect()
}

/// The nearest stored member in `sql`'s direction from `key` that this save does not move.
fn nearest(port: &dyn StorePort, sql: &str, album: &str, key: Option<&str>, movers: &Movers) -> Result<Option<(String, String)>, SbError> {
    let rows: Vec<(String, String)> = read_at(port, sql, json!({"t": album, "p": key, "n": movers.len() + 1}), 0)?;
    Ok(rows.into_iter().find(|(item, _)| !movers.contains(&(album.to_owned(), item.clone()))))
}

/// The highest key this save already gave out in `album` below `key` (None: no bound).
fn given_below(given: &BTreeSet<(String, String)>, album: &str, key: Option<&str>) -> Option<String> {
    given.iter().filter(|e| e.0 == album && key.is_none_or(|k| e.1.as_str() < k)).map(|e| e.1.clone()).max()
}

/// Gives each row its key (D9: never a key another member holds) and changes the row and its
/// `tag.pos` line together. A key over 48 bytes answers TOO_LARGE ("respace").
fn assign_keys(port: &dyn StorePort, plan: &mut WritePlan, wants: Vec<(usize, String, String, Want)>) -> Result<(), SbError> {
    let movers = movers_of(plan);
    let mut held: HashSet<(String, String)> = HashSet::new();
    for album in wants.iter().filter(|w| matches!(w.3, Want::Key(_))).map(|w| w.1.clone()).collect::<BTreeSet<_>>() {
        let keys: Vec<&str> = wants.iter().filter(|w| w.1 == album).filter_map(|w| match &w.3 { Want::Key(k) => Some(k.as_str()), _ => None }).collect();
        let holders: Vec<Vec<String>> = read_at(port, HOLDERS_SQL, json!({"t": album, "ps": keys}), 0)?;
        for (key, items) in keys.iter().zip(holders) {
            if items.iter().any(|item| !movers.contains(&(album.clone(), item.clone()))) {
                held.insert((album.clone(), (*key).to_owned()));
            }
        }
    }
    let mut given: BTreeSet<(String, String)> = BTreeSet::new();
    let mut fixes = Vec::new();
    for (index, album, item, want) in wants {
        let key = match &want {
            Want::Key(k) if !held.contains(&(album.clone(), k.clone())) && !given.contains(&(album.clone(), k.clone())) => k.clone(),
            Want::Key(k) | Want::Before(k) => {
                let stored = nearest(port, BELOW_SQL, &album, Some(k), &movers)?.map(|(_, pos)| pos);
                key_between(stored.max(given_below(&given, &album, Some(k))).as_deref(), Some(k))?
            }
            Want::End => {
                let stored = nearest(port, LAST_SQL, &album, None, &movers)?.map(|(_, pos)| pos);
                key_between(stored.max(given_below(&given, &album, None)).as_deref(), None)?
            }
        };
        given.insert((album.clone(), key.clone()));
        if !matches!(&want, Want::Key(k) if *k == key) {
            fixes.push((index, album, item, key));
        }
    }
    for (index, album, item, key) in fixes {
        plan.params["rows"][index]["fields"]["pos"] = json!(key);
        for entry in plan.entries.iter_mut().filter(|e| e.kind == EntryKind::TagPos
            && e.key.get("tag_id") == Some(&json!(album)) && e.key.get("item_id") == Some(&json!(item))) {
            entry.after = json!(key);
        }
    }
    Ok(())
}

/// D9 (D-2026-12-04-wp0360-d9-unique-album-keys): a link save never writes an album key another
/// member holds; a held key is replaced by a fresh key directly before its holder.
pub(crate) fn unique_album_keys(port: &dyn StorePort, plan: &mut WritePlan) -> Result<(), SbError> {
    let wants = pos_rows(plan).into_iter().map(|(i, album, item, key)| (i, album, item, Want::Key(key))).collect();
    assign_keys(port, plan, wants)
}

/// D10: the member each of `items`' wanted `key` stands before (holder or first follower, not one
/// of `items`), read before a respace.
fn anchor_of(port: &dyn StorePort, album: &str, key: &str, movers: &Movers) -> Result<Option<String>, SbError> {
    Ok(nearest(port, FROM_SQL, album, Some(key), movers)?.map(|(item, _)| item))
}

/// D10: anchors of every key a planned chunk writes.
fn anchors_of(port: &dyn StorePort, plan: &WritePlan) -> Result<Anchors, SbError> {
    let movers = movers_of(plan);
    pos_rows(plan).into_iter().map(|(_, album, item, key)| {
        let anchor = anchor_of(port, &album, &key, &movers)?;
        Ok(((album, item), (key, anchor)))
    }).collect()
}

/// D10: after a respace, every anchored row goes directly before its member's new key (or at the
/// end), in the order of the old keys (ties by item id); other rows keep the D9 rule.
fn reanchor(port: &dyn StorePort, plan: &mut WritePlan, anchors: &Anchors) -> Result<(), SbError> {
    let (mut anchored, mut wants) = (Vec::new(), Vec::new());
    for (index, album, item, key) in pos_rows(plan) {
        match anchors.get(&(album.clone(), item.clone())) {
            Some((old, member)) => anchored.push((old.clone(), item.clone(), index, album, member.clone())),
            None => wants.push((index, album, item, Want::Key(key))),
        }
    }
    anchored.sort();
    for (_, item, index, album, member) in anchored {
        let new_key: Option<String> = match member {
            Some(member) => read_at::<Vec<String>>(port, MEMBER_POS_SQL, json!({"k": link_key(&album, &member)}), 0)?.into_iter().next(),
            None => None,
        };
        wants.push((index, album, item, new_key.map_or(Want::End, Want::Before)));
    }
    assign_keys(port, plan, wants)
}

/// Whether an error asks for an album respace (a key would pass 48 bytes, or two keys tie).
fn needs_respace(error: &SbError) -> bool {
    matches!(error.code, ErrorCode::TooLarge | ErrorCode::InvalidInput) && error.message.contains("key")
}

/// A link chunk of a run (bulk, retire, respace, undo) or of a restore: on a key over 48 bytes,
/// the chunk's albums are respaced here and the chunk saved again with every wanted key placed
/// before the member it stood before (D9, D10).
pub(crate) fn save_respacing(via: &HostBulk, command: &'static str, items: usize, cancel: &CancelFlag,
    plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>, on_save: &dyn Fn(&Value)) -> Result<SaveResult, SbError> {
    let host = via.host;
    let once = |plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>| {
        crate::items::host_save_observed(host, command, &new_uuid(), via.actor, items, cancel, || plan(), OnStale::Retry, on_save)
    };
    match once(plan) {
        Err(error) if needs_respace(&error) => {
            let PlanOutcome::Planned(raw) = plan()? else { return Err(error) };
            let anchors = anchors_of(host.port(), &raw)?;
            let albums: BTreeSet<&String> = anchors.keys().map(|(album, _)| album).collect();
            if albums.is_empty() { return Err(error); }
            for album in albums {
                bulk::run_respace(host.port(), via, album, &|_| {}, cancel)?;
            }
            once(&mut || match plan()? {
                PlanOutcome::Planned(mut planned) => {
                    reanchor(host.port(), &mut planned, &anchors)?;
                    Ok(PlanOutcome::Planned(planned))
                }
                other => Ok(other),
            })
        }
        other => other,
    }
}

/// The key for a move of `item` in `album`, or None when it is already there.
fn move_key(port: &dyn StorePort, album: &str, item: &str, row: &LinkRow, to: &Value) -> Result<Option<String>, SbError> {
    let mine = row.pos.as_deref();
    let (a, b) = match to {
        Value::String(t) if t == "start" => (None, first_pos(port, album)?),
        Value::String(t) if t == "end" => (tags::album_last_pos(port, album)?, None),
        Value::Object(map) => {
            let (key, other) = map.iter().next().ok_or_else(|| SbError::invalid_input("Send to as start, end, {after} or {before}."))?;
            let other = other.as_str().unwrap_or_default();
            if other == item {
                return Ok(None);
            }
            let other_pos = member(port, album, other)?.pos;
            let (before, after) = tags::album_neighbours(port, album, other)?;
            match key.as_str() {
                "after" if after.as_deref() == mine && mine.is_some() => return Ok(None),
                "after" => (other_pos, after),
                "before" if before.as_deref() == mine && mine.is_some() => return Ok(None),
                "before" => (before, other_pos),
                _ => return Err(SbError::invalid_input("Send to as start, end, {after} or {before}.")),
            }
        }
        _ => return Err(SbError::invalid_input("Send to as start, end, {after} or {before}.")),
    };
    if (a.is_some() && a.as_deref() == mine) || (b.is_some() && b.as_deref() == mine) {
        return Ok(None);
    }
    key_between(a.as_deref(), b.as_deref()).map(Some)
}

fn save_move(host: &Host, op: &str, actor: &str, verified: bool, album: &str, item: &str, to: &Value, expected_rev: u64, cancel: &CancelFlag) -> Result<Value, SbError> {
    let port = host.port();
    let op_hash = canonical_sha256(&json!({"command": "sourcebook.tag.move", "tag_id": album, "item_id": item, "to": to, "expected_rev": expected_rev}));
    let ctx = context(op, op_hash, actor, verified);
    let ids = vec![item.to_owned()];
    let mut moved: Option<(String, Option<String>)> = None;
    let plan = || {
        let album_row = tag(port, album)?;
        let row = member(port, album, item)?;
        let Some(pos) = move_key(port, album, item, &row, to)? else {
            return Ok(PlanOutcome::NothingToDo(json!({"item_id": item, "pos": row.pos, "previous_pos": row.pos, "rev": row.rev})));
        };
        let found = identities(host, &ids)?;
        let (identity, _) = found.get(item).ok_or_else(|| not_found(item))?;
        moved = Some((pos.clone(), row.pos.clone()));
        plan_tag_move(identity, &row, &album_row, &pos, expected_rev, &ctx)
    };
    match host_save(host, "sourcebook.tag.move", op, actor, 1, cancel, plan, OnStale::Conflict)? {
        SaveResult::Stored(value) => Ok(value),
        SaveResult::Applied { plan, .. } => {
            let (pos, previous) = moved.unwrap_or_default();
            Ok(json!({"item_id": item, "pos": pos, "previous_pos": previous, "rev": plan.expected.first().map_or(1, |(_, r)| r + 1)}))
        }
    }
}

/// `sourcebook.tag.move {tag_id, item_id, to, expected_rev}`; a respace run first when the key
/// would pass 48 bytes (or two members share a key).
pub(crate) fn move_item(host: &Host, input: &Value, op: &OperationId, actor: &str, verified: bool, cancel: &CancelFlag) -> Result<Value, SbError> {
    let album = uuid_of(input, "tag_id")?;
    if tag(host.port(), &album)?.kind != TagKind::Album {
        return Err(SbError::invalid_input("Move works only inside an album."));
    }
    let item = voxvulgi_kernel::ItemId::try_from(text(input, "item_id").unwrap_or_default())?.as_str().to_owned();
    let to = input.get("to").cloned().unwrap_or(Value::Null);
    let expected_rev = input.get("expected_rev").and_then(Value::as_u64)
        .ok_or_else(|| SbError::invalid_input("Send expected_rev: the member's rev."))?;
    match save_move(host, op.as_str(), actor, verified, &album, &item, &to, expected_rev, cancel) {
        Err(error) if needs_respace(&error) => {
            let (actor, op_id) = (actor.to_owned(), op.as_str().to_owned());
            runs::start(host, op_id.clone(), "album_respace", canonical_sha256(input), move |host: &Host, ctx: &RunCtx| {
                let bulk_host = HostBulk::new(host, &actor, verified);
                let (report, changes) = bulk::run_respace(host.port(), &bulk_host, &album, &|p| step(ctx, p), &ctx.cancel)
                    .map_err(|e| (e, Value::Null))?;
                ctx.keep_changes(changes);
                let rev = member(host.port(), &album, &item).map_err(|e| (e, Value::Null))?.rev;
                let moved = save_move(host, &new_uuid(), &actor, verified, &album, &item, &to, rev, &ctx.cancel).map_err(|e| (e, Value::Null))?;
                Ok(Finished { counts: json!({"items": report.items, "changed": report.changed}), report: json!({"respace": report, "move": moved, "run_id": op_id}) })
            })
        }
        other => other,
    }
}

/// The host side of the bulk driver: saves through the save sequence with the run's actor.
pub(crate) struct HostBulk<'a> {
    pub host: &'a Host,
    pub actor: &'a str,
    pub verified: bool,
    /// The longest save-gate hold of the run's chunk saves (remediation D4).
    pub max_hold_ms: std::sync::atomic::AtomicU64,
}

impl<'a> HostBulk<'a> {
    pub(crate) fn new(host: &'a Host, actor: &'a str, verified: bool) -> Self {
        HostBulk { host, actor, verified, max_hold_ms: std::sync::atomic::AtomicU64::new(0) }
    }

    fn max_hold(&self) -> u64 {
        self.max_hold_ms.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl BulkHost for HostBulk<'_> {
    fn save(&self, command: &'static str, items: usize, cancel: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SavedChunk, SbError> {
        let hold = |details: &Value| {
            let ms = details["hold_ms"].as_u64().unwrap_or(0);
            self.max_hold_ms.fetch_max(ms, std::sync::atomic::Ordering::SeqCst);
        };
        match save_respacing(self, command, items, cancel, plan, &hold)? {
            SaveResult::Stored(_) => Ok(SavedChunk::default()),
            SaveResult::Applied { seqs, .. } => Ok(SavedChunk { applied: true, seqs }),
        }
    }

    fn identities(&self, ids: &[String]) -> Result<Vec<ItemIdentity>, SbError> {
        let mut found = identities(self.host, ids)?;
        Ok(ids.iter().filter_map(|id| found.remove(id).map(|(identity, _)| identity)).collect())
    }

    fn view_ids(&self, view: &Value, cap: usize, cancel: &CancelFlag) -> Result<ViewIds, SbError> {
        let (ids, over_cap) = crate::gallery::view_ids(self.host, view, cap, cancel)?;
        Ok(ViewIds { ids, over_cap })
    }

    fn new_ids(&self, n: usize) -> Vec<String> {
        (0..n).map(|_| new_uuid()).collect()
    }

    fn actor(&self) -> (String, bool) {
        (self.actor.to_owned(), self.verified)
    }
}

fn step(ctx: &RunCtx, p: bulk::Progress) {
    ctx.progress(voxvulgi_restore::Progress { phase: p.phase, done: p.done, total: p.total });
}

fn run_finished(report: Value, items: u64, changed: u64) -> Finished {
    Finished { counts: json!({"items": items, "changed": changed}), report }
}

fn trace_bulk(host: &Host, run_id: &str, action: &str, report: &Value, max_hold_ms: u64, started: Instant) {
    host.emit("sourcebook_bulk", json!({
        "run_id": run_id, "action": action, "kind": report["kind"], "items": report["items"], "changed": report["changed"],
        "already": report["already"], "chunks": report["chunks"], "max_hold_ms": max_hold_ms,
        "elapsed_ms": started.elapsed().as_millis() as u64,
    }), "info");
}

/// `sourcebook.bulk.apply` (a `bulk` run).
pub(crate) fn bulk_apply(host: &Host, input: &Value, op: &OperationId, actor: &str, verified: bool) -> Result<Value, SbError> {
    let parsed: BulkInput = serde_json::from_value(input.clone()).map_err(|e| SbError::invalid_input(format!(
        "Send action (link or unlink), tag_id and target {{item_ids}} or {{view}} ({e}).",
    )))?;
    crate::restore_host::saves_on(host)?;
    tag(host.port(), &uuid_of(input, "tag_id")?)?;
    let (actor, run_id) = (actor.to_owned(), op.as_str().to_owned());
    let action = text(input, "action").unwrap_or_default().to_owned();
    runs::start(host, run_id.clone(), "bulk", canonical_sha256(input), move |host: &Host, ctx: &RunCtx| {
        let started = Instant::now();
        let bulk_host = HostBulk::new(host, &actor, verified);
        let (report, changes) = bulk::run_bulk(host.port(), &bulk_host, &parsed, &|p| step(ctx, p), &ctx.cancel)
            .map_err(|e| (e, Value::Null))?;
        ctx.keep_changes(changes);
        let report = json!(report);
        trace_bulk(host, &run_id, &action, &report, bulk_host.max_hold(), started);
        Ok(run_finished(report.clone(), report["items"].as_u64().unwrap_or(0), report["changed"].as_u64().unwrap_or(0)))
    })
}

/// `sourcebook.tag.retire {tag_id, into_tag_id}` (a `tag_retire` run: delete or merge).
pub(crate) fn retire(host: &Host, input: &Value, op: &OperationId, actor: &str, verified: bool) -> Result<Value, SbError> {
    let port = host.port();
    let tag_id = uuid_of(input, "tag_id")?;
    let source = tag(port, &tag_id)?;
    let into = match input.get("into_tag_id") {
        None | Some(Value::Null) => None,
        Some(_) => {
            let target = tag(port, &uuid_of(input, "into_tag_id")?)?;
            if target.kind != source.kind || target.tag_id == source.tag_id || target.sb_state != "active" {
                return Err(SbError::invalid_input("Merge only into another active tag of the same kind (a tag into a tag, an album into an album)."));
            }
            Some(target.tag_id)
        }
    };
    crate::restore_host::saves_on(host)?;
    let (actor, run_id) = (actor.to_owned(), op.as_str().to_owned());
    runs::start(host, run_id.clone(), "tag_retire", canonical_sha256(input), move |host: &Host, ctx: &RunCtx| {
        let started = Instant::now();
        let bulk_host = HostBulk::new(host, &actor, verified);
        let (report, changes) = bulk::run_retire(host.port(), &bulk_host, &tag_id, into.as_deref(), &|p| step(ctx, p), &ctx.cancel)
            .map_err(|e| (e, Value::Null))?;
        ctx.keep_changes(changes);
        let report = json!(report);
        trace_bulk(host, &run_id, if into.is_some() { "merge" } else { "delete" }, &report, bulk_host.max_hold(), started);
        Ok(run_finished(report.clone(), report["items"].as_u64().unwrap_or(0), report["changed"].as_u64().unwrap_or(0)))
    })
}

/// `sourcebook.bulk.undo {run_id}` (a `bulk_undo` run over the run's change list).
pub(crate) fn undo(host: &Host, input: &Value, op: &OperationId, actor: &str, verified: bool) -> Result<Value, SbError> {
    let of = text(input, "run_id").filter(|t| !t.is_empty())
        .ok_or_else(|| SbError::invalid_input("Send the run_id of the run to undo."))?;
    let changes: Vec<Change> = match host.runs.changes(of) {
        Some(changes) if !changes.is_empty() => changes,
        // Remediation D6: a run this session knows that wrote nothing has nothing to undo.
        found => return Err(SbError::new(ErrorCode::NotFound, match host.runs.status(Some(of)) {
            Err(_) => "Undo is not available after a restart",
            Ok(run) if run["state"] == "running" => "That run is still going; wait for it to end, then undo it.",
            Ok(run) if !matches!(run["kind"].as_str(), Some("bulk" | "tag_retire" | "album_respace")) => "Only tag, album, delete, merge and order runs can be undone.",
            Ok(_) if found.is_none() && host.runs.wrote(of) => "Undo is not available for a run of more than 20,000 changes.",
            Ok(_) => "Nothing to undo: that run changed nothing.",
        })),
    };
    crate::restore_host::saves_on(host)?;
    let (actor, run_id) = (actor.to_owned(), op.as_str().to_owned());
    runs::start(host, run_id.clone(), "bulk_undo", canonical_sha256(input), move |host: &Host, ctx: &RunCtx| {
        let started = Instant::now();
        let bulk_host = HostBulk::new(host, &actor, verified);
        let report = bulk::run_undo(host.port(), &bulk_host, &changes, &|p| step(ctx, p), &ctx.cancel)
            .map_err(|e| (e, Value::Null))?;
        // The run line reads rows changed since the run under `already` (MT-04); both are kept.
        let mut report = json!(report);
        report["already"] = json!(report["already"].as_u64().unwrap_or(0) + report["changed_since"].as_u64().unwrap_or(0));
        trace_bulk(host, &run_id, "undo", &report, bulk_host.max_hold(), started);
        Ok(run_finished(report.clone(), report["items"].as_u64().unwrap_or(0), report["changed"].as_u64().unwrap_or(0)))
    })
}

/// `item.get`'s links: the item's linked tags and albums with pos and rev.
pub(crate) fn item_links(host: &Host, item_id: &str) -> Result<Vec<Value>, SbError> {
    let port = host.port();
    let links = tags::item_links(port, item_id)?;
    let ids: Vec<String> = links.iter().map(|l| l.sb_tag_id.clone()).collect();
    let kinds: HashMap<String, TagKind> = tags::tag_rows(port, &ids)?.into_iter().map(|t| (t.tag_id, t.kind)).collect();
    let mut out: BTreeMap<(String, String), Value> = BTreeMap::new();
    for link in links.into_iter().filter(|l| l.linked) {
        let kind = kinds.get(&link.sb_tag_id).copied().unwrap_or(TagKind::Tag);
        out.insert((kind_name(kind).to_owned(), link.sb_tag_id.clone()),
            json!({"tag_id": link.sb_tag_id, "kind": kind_name(kind), "pos": link.pos, "rev": link.rev}));
    }
    Ok(out.into_values().collect())
}
