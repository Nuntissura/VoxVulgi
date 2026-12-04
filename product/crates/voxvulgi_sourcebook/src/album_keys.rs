//! Album key placement (WP-0360 D9, D10; moved from the host's collections.rs by the WP-0361
//! split, VV-0361-TD-001): where linked album members go, unique album keys, anchors across a
//! respace and the key of a move. Reads through the store port only.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde_json::{json, Value};
use voxvulgi_annotations::order_key::key_between;
use voxvulgi_annotations::{link_key, LinkRow, WritePlan};
use voxvulgi_kernel::{EntryKind, ErrorCode, SbError, StorePort};

use crate::port::read_at;
use crate::tags;

/// Where linked album members go: after `after` (start when None) and before the next member.
pub fn album_gap(port: &dyn StorePort, album: &str, place: &Value) -> Result<(Option<String>, Option<String>), SbError> {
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

pub fn first_pos(port: &dyn StorePort, album: &str) -> Result<Option<String>, SbError> {
    let first: Vec<String> = read_at(port,
        "SELECT VALUE pos FROM library_item_tag WHERE tag_id = $t AND linked = true ORDER BY pos LIMIT 1;", json!({"t": album}), 0)?;
    Ok(first.into_iter().next())
}

/// The linked member row of `item` in `album`, or NOT_FOUND.
pub fn member(port: &dyn StorePort, album: &str, item: &str) -> Result<LinkRow, SbError> {
    tags::link_rows(port, album, &[item.to_owned()])?.into_iter().next().flatten().filter(|row| row.linked)
        .ok_or_else(|| SbError::new(ErrorCode::NotFound, "That picture is not in this album; reload the album."))
}

/// Members of an album holding each of `$ps` (one indexed lookup per key, idx_sb_tag_pos).
pub const HOLDERS_SQL: &str = "RETURN $ps.map(|$p| (SELECT VALUE item_id FROM library_item_tag WHERE tag_id = $t AND pos = $p AND linked = true));";
/// The members' keys below `$p`, nearest first.
pub const BELOW_SQL: &str = "SELECT VALUE [item_id, pos] FROM library_item_tag WHERE tag_id = $t AND linked = true AND pos < $p ORDER BY pos DESC LIMIT $n;";
/// The members' keys from `$p` up, nearest first (the member a key stands before).
pub const FROM_SQL: &str = "SELECT VALUE [item_id, pos] FROM library_item_tag WHERE tag_id = $t AND linked = true AND pos >= $p ORDER BY pos LIMIT $n;";
/// The album's last keys, last first.
pub const LAST_SQL: &str = "SELECT VALUE [item_id, pos] FROM library_item_tag WHERE tag_id = $t AND linked = true ORDER BY pos DESC LIMIT $n;";
pub const MEMBER_POS_SQL: &str = "SELECT VALUE pos FROM type::record('library_item_tag', $k) WHERE linked = true;";

/// Where a link row's key goes: its wanted key (unless another member holds it), directly before
/// a member's key, or at the end of the album.
pub enum Want { Key(String), Before(String), End }

/// `(album, item)` of a link save's wanted key -> (that key, the member it stood before; None: the
/// end), resolved before a respace and placed again from the members' new keys after it (D10).
pub type Anchors = HashMap<(String, String), (String, Option<String>)>;
pub type Movers = HashSet<(String, String)>;

pub fn row_text(row: &Value, name: &str) -> Option<String> {
    row["fields"][name].as_str().map(str::to_owned)
}

/// Rows that set a key: (row index, album, item, key).
pub fn pos_rows(plan: &WritePlan) -> Vec<(usize, String, String, String)> {
    plan.params["rows"].as_array().into_iter().flatten().enumerate()
        .filter_map(|(i, r)| Some((i, row_text(r, "sb_tag_id")?, row_text(r, "item_id")?, row_text(r, "pos")?))).collect()
}

/// Members whose key this save rewrites (also to null): their old keys do not count.
pub fn movers_of(plan: &WritePlan) -> Movers {
    plan.params["rows"].as_array().into_iter().flatten().filter(|r| r["fields"].get("pos").is_some())
        .filter_map(|r| Some((row_text(r, "sb_tag_id")?, row_text(r, "item_id")?))).collect()
}

/// The nearest stored member in `sql`'s direction from `key` that this save does not move.
pub fn nearest(port: &dyn StorePort, sql: &str, album: &str, key: Option<&str>, movers: &Movers) -> Result<Option<(String, String)>, SbError> {
    let rows: Vec<(String, String)> = read_at(port, sql, json!({"t": album, "p": key, "n": movers.len() + 1}), 0)?;
    Ok(rows.into_iter().find(|(item, _)| !movers.contains(&(album.to_owned(), item.clone()))))
}

/// The highest key this save already gave out in `album` below `key` (None: no bound).
pub fn given_below(given: &BTreeSet<(String, String)>, album: &str, key: Option<&str>) -> Option<String> {
    given.iter().filter(|e| e.0 == album && key.is_none_or(|k| e.1.as_str() < k)).map(|e| e.1.clone()).max()
}

/// Gives each row its key (D9: never a key another member holds) and changes the row and its
/// `tag.pos` line together. A key over 48 bytes answers TOO_LARGE ("respace").
pub fn assign_keys(port: &dyn StorePort, plan: &mut WritePlan, wants: Vec<(usize, String, String, Want)>) -> Result<(), SbError> {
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
pub fn unique_album_keys(port: &dyn StorePort, plan: &mut WritePlan) -> Result<(), SbError> {
    let wants = pos_rows(plan).into_iter().map(|(i, album, item, key)| (i, album, item, Want::Key(key))).collect();
    assign_keys(port, plan, wants)
}

/// D10: the member each of `items`' wanted `key` stands before (holder or first follower, not one
/// of `items`), read before a respace.
pub fn anchor_of(port: &dyn StorePort, album: &str, key: &str, movers: &Movers) -> Result<Option<String>, SbError> {
    Ok(nearest(port, FROM_SQL, album, Some(key), movers)?.map(|(item, _)| item))
}

/// D10: anchors of every key a planned chunk writes.
pub fn anchors_of(port: &dyn StorePort, plan: &WritePlan) -> Result<Anchors, SbError> {
    let movers = movers_of(plan);
    pos_rows(plan).into_iter().map(|(_, album, item, key)| {
        let anchor = anchor_of(port, &album, &key, &movers)?;
        Ok(((album, item), (key, anchor)))
    }).collect()
}

/// D10: after a respace, every anchored row goes directly before its member's new key (or at the
/// end), in the order of the old keys (ties by item id); other rows keep the D9 rule.
pub fn reanchor(port: &dyn StorePort, plan: &mut WritePlan, anchors: &Anchors) -> Result<(), SbError> {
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
pub fn needs_respace(error: &SbError) -> bool {
    matches!(error.code, ErrorCode::TooLarge | ErrorCode::InvalidInput) && error.message.contains("key")
}

/// The key for a move of `item` in `album`, or None when it is already there.
pub fn move_key(port: &dyn StorePort, album: &str, item: &str, row: &LinkRow, to: &Value) -> Result<Option<String>, SbError> {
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
