//! The tag ladder (WP-0360 decision restore, VV-0360-TD-023): each source tag maps to a tag of
//! this profile by (1) the same `tag_id`, else (2) an active tag of the same kind whose
//! `name_fold` equals the fold of the source tag's latest name (this profile's tag keeps its id
//! and name), else (3) a tag made with the source id, name and state. Reads only, so a preview
//! maps exactly as the run does.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{json, Map, Value};
use voxvulgi_annotations::tags::{fold_tag_name, normalise_tag_name, TagKind, TagRow, READ_TAGS_SQL};
use voxvulgi_journal::TagFacts;
use voxvulgi_kernel::{SbError, StorePort};

use crate::ladder::{decode, read_final};

/// Source tags per ladder read.
pub const TAG_BATCH: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TagRung {
    Id,
    Name,
    Created,
}

impl TagRung {
    pub fn as_str(self) -> &'static str {
        match self {
            TagRung::Id => "id",
            TagRung::Name => "name",
            TagRung::Created => "created",
        }
    }
}

/// Where one source tag landed: this profile's tag id and row (None for a tag still to make).
#[derive(Debug, Clone)]
pub struct MappedTag {
    pub target: String,
    pub rung: TagRung,
    pub kind: TagKind,
    pub row: Option<TagRow>,
}

#[derive(Debug, Clone, Default)]
pub struct TagMapping {
    pub tags: BTreeMap<String, MappedTag>,
}

impl TagMapping {
    pub fn target(&self, source_tag_id: &str) -> Option<&str> {
        self.tags.get(source_tag_id).map(|m| m.target.as_str())
    }
}

/// The latest name of a source tag (display form) and its kind.
fn kind_of(facts: &TagFacts) -> Option<TagKind> {
    match facts.kind.as_str() {
        "tag" => Some(TagKind::Tag),
        "album" => Some(TagKind::Album),
        _ => None,
    }
}

pub(crate) fn name_of(facts: &TagFacts) -> Option<String> {
    facts.name.as_ref().and_then(|v| v.after.as_str()).and_then(|n| normalise_tag_name(n).ok())
}

/// One read looking up active tags by (kind, fold): statement `i` answers `$k<i>`, `$f<i>` (the
/// fold as computed, finding one stored typed before WP-0372) and `$g<i>` (guarded, finding one
/// stored as text, preferred; VV-0372-TD-005).
pub fn by_fold_sql(n: usize) -> String {
    (0..n).map(|i| format!(
        "SELECT vv_id AS tag_id, name, name_fold, kind, sb_state, merged_into, rev, field_save, last_op_id, last_op_hash, type::is_string(name_fold) AS exact_fold FROM tag WHERE kind = $k{i} AND (name_fold = string::slice($g{i}, 1) OR name_fold = $f{i}) AND sb_state = 'active' ORDER BY exact_fold DESC LIMIT 1;\n"
    )).collect()
}

/// This profile's Sourcebook tag rows of the given ids.
pub fn read_tags(port: &dyn StorePort, ids: &[String]) -> Result<BTreeMap<String, TagRow>, SbError> {
    let mut out = BTreeMap::new();
    for batch in ids.chunks(200) {
        let rows: Vec<TagRow> = read_final(port, READ_TAGS_SQL, json!({"tag_ids": batch}))?;
        out.extend(rows.into_iter().filter(|r| !r.sb_state.is_empty()).map(|r| (r.tag_id.clone(), r)));
    }
    Ok(out)
}

/// Maps every source tag of a copy (tags of an unknown kind are left out).
pub fn map_tags(port: &dyn StorePort, defs: &BTreeMap<String, TagFacts>) -> Result<TagMapping, SbError> {
    let ids: Vec<String> = defs.keys().cloned().collect();
    let by_id = read_tags(port, &ids)?;
    let mut mapping = TagMapping::default();
    let mut by_name: Vec<(&String, TagKind, String)> = Vec::new();
    for (id, facts) in defs {
        let Some(kind) = kind_of(facts) else { continue };
        match by_id.get(id) {
            Some(row) => {
                mapping.tags.insert(id.clone(), MappedTag { target: id.clone(), rung: TagRung::Id, kind, row: Some(row.clone()) });
            }
            None => match name_of(facts) {
                Some(name) => by_name.push((id, kind, fold_tag_name(&name))),
                None => {
                    mapping.tags.insert(id.clone(), MappedTag { target: id.clone(), rung: TagRung::Created, kind, row: None });
                }
            },
        }
    }
    for batch in by_name.chunks(TAG_BATCH) {
        let mut params = Map::new();
        for (i, (_, kind, fold)) in batch.iter().enumerate() {
            params.insert(format!("k{i}"), json!(kind.as_str()));
            params.insert(format!("f{i}"), json!(fold));
            params.insert(format!("g{i}"), voxvulgi_kernel::text::text(fold));
        }
        let results = port.read(&by_fold_sql(batch.len()), Value::Object(params))?;
        for (i, (id, kind, fold)) in batch.iter().enumerate() {
            let value = results.get(i).cloned().ok_or_else(|| decode("a statement result is missing"))?;
            let rows: Vec<TagRow> = serde_json::from_value(value).map_err(|e| decode(&e.to_string()))?;
            let mapped = match rows.into_iter().next() {
                Some(row) => MappedTag { target: row.tag_id.clone(), rung: TagRung::Name, kind: *kind, row: Some(TagRow { name_fold: fold.clone(), ..row }) },
                None => MappedTag { target: (*id).clone(), rung: TagRung::Created, kind: *kind, row: None },
            };
            mapping.tags.insert((*id).clone(), mapped);
        }
    }
    Ok(mapping)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{tag_facts, Fake};

    #[test]
    fn wp0360_map_tags_by_id_then_name_then_create() {
        let fake = Fake::default();
        let (same, named, fresh, album) = (
            "11111111-1111-4111-8111-111111111111", "22222222-2222-4222-8222-222222222222",
            "33333333-3333-4333-8333-333333333333", "44444444-4444-4444-8444-444444444444",
        );
        let mine = "55555555-5555-4555-8555-555555555555";
        fake.tag(same, "tag", "Stage", "active", None);
        fake.tag(mine, "tag", "RED gown", "active", None);
        // An album named like the source tag does not take a tag (kinds apart).
        fake.tag("66666666-6666-4666-8666-666666666666", "album", "Best", "active", None);
        let defs: BTreeMap<String, TagFacts> = [
            tag_facts(same, "tag", Some("stage renamed"), Some("active")),
            tag_facts(named, "tag", Some("red gown"), Some("active")),
            tag_facts(fresh, "tag", Some("best"), Some("deleted")),
            tag_facts(album, "album", Some("Trip"), None),
        ].into_iter().map(|f| (f.tag_id.clone(), f)).collect();
        let mapping = map_tags(&fake.port, &defs).unwrap();
        let rung = |id: &str| (mapping.tags[id].target.clone(), mapping.tags[id].rung);
        assert_eq!(rung(same), (same.to_owned(), TagRung::Id));
        assert_eq!(rung(named), (mine.to_owned(), TagRung::Name), "case folds");
        assert_eq!(rung(fresh), (fresh.to_owned(), TagRung::Created), "a tag 'best' does not map to the album 'Best'");
        assert_eq!(rung(album), (album.to_owned(), TagRung::Created));
        assert!(mapping.tags[named].row.as_ref().is_some_and(|r| r.name == "RED gown"), "this profile keeps its name");
    }
}
