//! Path normalisation for the path rung (decision path-normalisation, VV-0364-TD-011): a pure
//! function, no file system call, no drive letter in this code.

use serde::Deserialize;

/// Most path prefix changes one restore takes.
pub const MAX_PATH_PREFIXES: usize = 8;

/// One operator path prefix change (a drive letter change, a NAS share mapped as a letter).
#[derive(Debug, Clone, Deserialize)]
pub struct PathPrefix {
    pub from: String,
    pub to: String,
}

/// Case-insensitive ASCII prefix test.
fn starts_with_ignore_case(text: &str, prefix: &str) -> bool {
    text.len() >= prefix.len() && text.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

/// `\\?\UNC\server\share` to `\\server\share`, a verbatim drive path to its ordinary form, '/' to '\', repeated
/// separators collapsed (the leading `\\` of a UNC path kept), a trailing separator dropped,
/// then `str::to_lowercase` (the fold of the engine's `media_path.?.lowercase()`). 8.3 short names
/// are not expanded.
pub fn normalise_path(path: &str) -> String {
    let mut text = path.trim().replace('/', "\\");
    if starts_with_ignore_case(&text, r"\\?\UNC\") {
        text = format!(r"\\{}", &text[8..]);
    } else if starts_with_ignore_case(&text, r"\\?\") && text.as_bytes().get(5) == Some(&b':') {
        text = text[4..].to_owned();
    }
    let unc = text.starts_with(r"\\");
    let body = if unc { &text[2..] } else { text.as_str() };
    let mut out = String::with_capacity(text.len());
    if unc {
        out.push_str(r"\\");
    }
    let mut previous_separator = false;
    for ch in body.chars() {
        if ch == '\\' {
            if previous_separator {
                continue;
            }
            previous_separator = true;
        } else {
            previous_separator = false;
        }
        out.push(ch);
    }
    while out.ends_with('\\') && out.len() > if unc { 2 } else { 0 } {
        out.pop();
    }
    out.to_lowercase()
}

/// True when `path` (normalised) is `prefix` or lies under it (whole components only).
fn under(path: &str, prefix: &str) -> bool {
    !prefix.is_empty() && (path == prefix || (path.starts_with(prefix) && path[prefix.len()..].starts_with('\\')))
}

/// Applies the longest matching prefix change (compared normalised) and returns the normalised
/// result; without a match the path is only normalised.
pub fn apply_prefixes(path: &str, prefixes: &[PathPrefix]) -> String {
    let normal = normalise_path(path);
    let best = prefixes.iter()
        .map(|p| (normalise_path(&p.from), normalise_path(&p.to)))
        .filter(|(from, _)| under(&normal, from))
        .max_by_key(|(from, _)| from.len());
    match best {
        Some((from, to)) => normalise_path(&format!("{to}{}", &normal[from.len()..])),
        None => normal,
    }
}

/// The forms a normalised path may have in `library_item.media_path` (lowercased, as the import
/// path index holds it): the ordinary form, the verbatim form and the forward-slash form.
pub(crate) fn stored_forms(normal: &str) -> Vec<String> {
    let mut forms = vec![normal.to_owned()];
    if let Some(rest) = normal.strip_prefix(r"\\") {
        forms.push(format!(r"\\?\unc\{rest}"));
    } else if normal.as_bytes().get(1) == Some(&b':') {
        forms.push(format!(r"\\?\{normal}"));
    }
    let slashed = normal.replace('\\', "/");
    if slashed != normal {
        forms.push(slashed);
    }
    forms
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prefix(from: &str, to: &str) -> PathPrefix {
        PathPrefix { from: from.into(), to: to.into() }
    }

    #[test]
    fn wp0364_paths_table() {
        // The drive letters below are test data only (no product path holds one).
        let table = [
            (r"\\?\D:\Media\A.JPG", r"d:\media\a.jpg"),
            (r"D:\Media\A.jpg", r"d:\media\a.jpg"),
            ("D:/Media/a.jpg", r"d:\media\a.jpg"),
            (r"\\?\UNC\nas\share\Pics\x.png", r"\\nas\share\pics\x.png"),
            (r"\\NAS\Share\\Pics\\\x.png\", r"\\nas\share\pics\x.png"),
            (r"D:\\Media\\\sub\\", r"d:\media\sub"),
            ("  D:\\Media\\b.gif  ", r"d:\media\b.gif"),
            (r"\\?\d:\Media\Ü.jpg", r"d:\media\ü.jpg"),
            (r"m/item-1.mkv", r"m\item-1.mkv"),
            (r"\\", r"\\"),
        ];
        for (input, want) in table {
            assert_eq!(normalise_path(input), want, "{input}");
        }
        // Verbatim and ordinary forms normalise to one value.
        assert_eq!(normalise_path(r"\\?\E:\x\y.jpg"), normalise_path(r"e:/x//y.jpg"));
        assert_eq!(stored_forms(r"d:\media\a.jpg"), [r"d:\media\a.jpg", r"\\?\d:\media\a.jpg", "d:/media/a.jpg"]);
        assert_eq!(stored_forms(r"\\nas\s\a.jpg"), [r"\\nas\s\a.jpg", r"\\?\unc\nas\s\a.jpg", "//nas/s/a.jpg"]);
    }

    #[test]
    fn wp0364_prefix_longest_first() {
        let prefixes = [prefix(r"D:\", r"E:\"), prefix(r"D:\Media", r"\\nas\share\media"), prefix("D:/Media/Old", r"F:\archive")];
        assert_eq!(apply_prefixes(r"\\?\D:\Media\Old\a.jpg", &prefixes), r"f:\archive\a.jpg");
        assert_eq!(apply_prefixes(r"D:\Media\b.jpg", &prefixes), r"\\nas\share\media\b.jpg");
        assert_eq!(apply_prefixes(r"D:\Other\c.jpg", &prefixes), r"e:\other\c.jpg");
        // Whole components only: D:\Media2 is not under D:\Media.
        assert_eq!(apply_prefixes(r"D:\Media2\d.jpg", &prefixes[1..2]), r"d:\media2\d.jpg");
        // No match: only normalised.
        assert_eq!(apply_prefixes(r"G:\x.jpg", &prefixes), r"g:\x.jpg");
        // A NAS share mapped as a letter, and back.
        assert_eq!(apply_prefixes(r"\\?\UNC\nas\share\x.jpg", &[prefix(r"\\nas\share", "Z:")]), r"z:\x.jpg");
        assert_eq!(MAX_PATH_PREFIXES, 8);
    }

    #[test]
    fn wp0364_product_code_holds_no_drive_letter() {
        for source in [include_str!("paths.rs"), include_str!("ladder.rs"), include_str!("run.rs"), include_str!("removed.rs"), include_str!("hashing.rs"), include_str!("report.rs"), include_str!("lib.rs")] {
            let product = &source[..source.find("#[cfg(test)]").unwrap_or(source.len())];
            for line in product.lines().filter(|l| !l.trim_start().starts_with("//")) {
                for (index, _) in line.match_indices(":\\") {
                    let before = line[..index].chars().last().unwrap_or(' ');
                    assert!(!before.is_ascii_alphabetic(), "drive letter in {line}");
                }
            }
        }
    }
}
