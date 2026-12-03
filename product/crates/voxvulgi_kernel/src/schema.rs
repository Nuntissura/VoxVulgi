//! Additive-schema guard: the only statements Sourcebook may send through `StorePort::define`.
//!
//! Accepted (keywords case-insensitive, identifiers as written): `DEFINE TABLE IF NOT EXISTS sb_*`,
//! `DEFINE INDEX IF NOT EXISTS idx_sb_*`, `DEFINE FIELD IF NOT EXISTS <field> ON [TABLE] sb_*`;
//! at most one ';' and only at the end; never CONCURRENTLY.

fn is_identifier(text: &str, prefix: &str) -> bool {
    text.len() > prefix.len()
        && text.starts_with(prefix)
        && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub fn is_additive(statement: &str) -> bool {
    let trimmed = statement.trim();
    let body = trimmed.strip_suffix(';').unwrap_or(trimmed);
    if body.contains(';') || body.trim().is_empty() {
        return false;
    }
    let tokens: Vec<&str> = body.split_whitespace().collect();
    if tokens.iter().any(|t| t.to_ascii_uppercase().contains("CONCURRENTLY")) {
        return false;
    }
    if tokens.len() < 6 {
        return false;
    }
    let keyword = |i: usize, word: &str| tokens[i].eq_ignore_ascii_case(word);
    if !(keyword(0, "DEFINE") && keyword(2, "IF") && keyword(3, "NOT") && keyword(4, "EXISTS")) {
        return false;
    }
    let name = tokens[5];
    if keyword(1, "TABLE") {
        is_identifier(name, "sb_")
    } else if keyword(1, "INDEX") {
        is_identifier(name, "idx_sb_")
    } else if keyword(1, "FIELD") {
        if tokens.len() < 8 || !keyword(6, "ON") {
            return false;
        }
        let table = if keyword(7, "TABLE") { tokens.get(8).copied().unwrap_or("") } else { tokens[7] };
        is_identifier(table, "sb_")
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::is_additive;

    #[test]
    fn wp0359_schema_is_additive_accepts_and_refuses() {
        for ok in [
            "DEFINE TABLE IF NOT EXISTS sb_item TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
            "DEFINE INDEX IF NOT EXISTS idx_sb_item_hash ON sb_item FIELDS hash;",
            "  define index if not exists idx_sb_note_target ON sb_note FIELDS target_kind, target_id  ",
            "DEFINE INDEX IF NOT EXISTS idx_sb_library_kind_ext ON TABLE library_item FIELDS file_status;",
            "DEFINE FIELD IF NOT EXISTS removed ON sb_item TYPE bool DEFAULT false;",
            "DEFINE FIELD IF NOT EXISTS removed ON TABLE sb_item TYPE bool;",
        ] {
            assert!(is_additive(ok), "should accept {ok:?}");
        }
        for bad in [
            // DEFINE without IF NOT EXISTS
            "DEFINE TABLE sb_item TYPE NORMAL SCHEMALESS;",
            "DEFINE TABLE OVERWRITE sb_item;",
            "DEFINE INDEX idx_sb_item_hash ON sb_item FIELDS hash;",
            // a non-sb_ table or index name
            "DEFINE TABLE IF NOT EXISTS library_item SCHEMALESS;",
            "DEFINE INDEX IF NOT EXISTS idx_vv_library_kind ON library_item FIELDS file_status;",
            "DEFINE FIELD IF NOT EXISTS kind ON library_item TYPE string;",
            "DEFINE FIELD IF NOT EXISTS kind ON TABLE library_item TYPE string;",
            "DEFINE TABLE IF NOT EXISTS sb_ SCHEMALESS;",
            "DEFINE TABLE IF NOT EXISTS SB_item SCHEMALESS;",
            // CONCURRENTLY
            "DEFINE INDEX IF NOT EXISTS idx_sb_item_hash ON sb_item FIELDS hash CONCURRENTLY;",
            "DEFINE INDEX IF NOT EXISTS idx_sb_item_hash ON sb_item FIELDS hash concurrently",
            // REMOVE and other verbs
            "REMOVE TABLE sb_item;",
            "REMOVE INDEX idx_sb_item_hash ON sb_item;",
            "DELETE sb_item;",
            "UPDATE sb_item SET hidden_everywhere = false;",
            // two statements in one string
            "DEFINE TABLE IF NOT EXISTS sb_a SCHEMALESS; DEFINE TABLE IF NOT EXISTS sb_b SCHEMALESS;",
            "DEFINE TABLE IF NOT EXISTS sb_a SCHEMALESS; REMOVE TABLE library_item;",
            "DEFINE TABLE IF NOT EXISTS sb_a SCHEMALESS;;",
            "",
            ";",
        ] {
            assert!(!is_additive(bad), "should refuse {bad:?}");
        }
    }
}
