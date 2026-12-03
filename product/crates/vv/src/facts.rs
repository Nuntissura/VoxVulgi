//! The facts of a safety copy, read with the same read-only reader and item fold as restore
//! (VV-0364-TD-009, TD-010), and the neutral facts file of `vv rebuild` (VV-0364-TD-027).

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::Path;
use voxvulgi_journal::{check_source, encode_canonical, fold_source, ItemFacts, ItemFolder, JournalError, SourceSummary};

/// Facts of the good lines (seq 1 to `summary.last_good_seq`).
pub struct Facts {
    pub summary: SourceSummary,
    pub items: BTreeMap<String, ItemFacts>,
    at_ms: BTreeMap<u64, i64>,
}

/// Pass 1 and pass 2 over `dir` (read only).
pub fn read_facts(dir: &Path) -> Result<Facts, JournalError> {
    let summary = check_source(dir, u64::MAX)?;
    let mut folder = ItemFolder::default();
    let mut at_ms = BTreeMap::new();
    fold_source(dir, &summary, &mut |line| {
        at_ms.insert(line.seq, line.at_ms);
        folder.push(line);
    })?;
    Ok(Facts { summary, items: folder.finish(), at_ms })
}

impl Facts {
    /// Folded facts per kind wire name (items with a value of that kind).
    pub fn facts_per_kind(&self) -> BTreeMap<String, u64> {
        let mut out = BTreeMap::new();
        for facts in self.items.values() {
            for kind in facts.values.keys() {
                *out.entry(kind.as_str().to_owned()).or_default() += 1;
            }
        }
        out
    }

    /// One item as `{identity {hash, service, media_id, media_path, item_id}, facts {<kind>: {after, seq, at_ms}}}`.
    pub fn item_value(&self, facts: &ItemFacts) -> Value {
        let id = &facts.identity;
        let mut by_kind = Map::new();
        for (kind, value) in &facts.values {
            by_kind.insert(
                kind.as_str().to_owned(),
                json!({"after": value.after, "seq": value.seq, "at_ms": self.at_ms.get(&value.seq).copied().unwrap_or(0)}),
            );
        }
        json!({
            "identity": {"hash": id.hash, "service": id.service, "media_id": id.media_id, "media_path": id.media_path, "item_id": id.item_id},
            "facts": by_kind,
        })
    }

    /// The facts file: a header line `{v, kind: "vv.facts", head_sha, last_seq, partial, items}`,
    /// then one line per item sorted by item id, each RFC 8785 bytes plus `\n`.
    pub fn file_bytes(&self) -> Result<Vec<u8>, JournalError> {
        let header = json!({
            "v": 1,
            "kind": "vv.facts",
            "head_sha": self.summary.head_sha,
            "last_seq": self.summary.last_good_seq,
            "partial": self.summary.damage.is_some(),
            "items": self.items.len(),
        });
        let mut out = encode_canonical(&header)?;
        out.push(b'\n');
        for facts in self.items.values() {
            out.extend(encode_canonical(&self.item_value(facts))?);
            out.push(b'\n');
        }
        Ok(out)
    }
}
