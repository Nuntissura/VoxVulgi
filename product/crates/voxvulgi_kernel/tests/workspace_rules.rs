//! Workspace rules of the Sourcebook crates (WP-0359 A01, A02, A04; VV-0356-TD-003/004/005;
//! WP-0364 A01, A02, VV-0364-TD-001/002: eight crates, voxvulgi_restore, voxvulgi_handoff and vv;
//! WP-0360 A01, A02, VV-0360-TD-001: nine crates, voxvulgi_sourcebook, the annotations
//! icu_normalizer line and the host's 4,700-line limit; WP-0361 A01, A02, VV-0361-TD-004: ten
//! crates, voxvulgi_subjects and its three edges, the host's 4,400-line limit; WP-0365 A01, A02,
//! VV-0365-TD-001/003: eleven crates, voxvulgi_adopt and its three edges; WP-0362 A01, A03,
//! VV-0362-TD-001/003: twelve crates, voxvulgi_calendar and its three edges, the third from
//! voxvulgi_sourcebook by D-2026-12-05-wp0362-mt03-points; D-2026-12-05-wp0362-mt02-split:
//! thirteen crates, voxvulgi_calendar_io and its one edge from the host; WP-0363 A01, A03:
//! fourteen crates, voxvulgi_walks and its one edge from the host; WP-0367: fifteen crates, voxvulgi_gates and its one edge from the host;
//! WP-0373 A01, VV-0373-TD-001: sixteen crates, voxvulgi_toolbox, its one edge from the host and its edge to voxvulgi_walks;
//! WP-0373 MT-03 ("no single large crate"): nineteen crates, the toolbox in three (voxvulgi_budget, voxvulgi_pages behind voxvulgi_toolbox), each at most 2,000 lines):
//! the exact crate set, dependencies equal to the contract, only the host names the engine, no
//! build script, no [features], no absolute path, at most 5,000 lines of src per crate, and no
//! copied canonical-JSON functions anywhere under product/ (outside build output).
//!
//! Each rule is a function over a crates folder, so a planted violation in a temp copy proves the
//! rule fails (wp0359_rules_fail_planted_violations).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_SRC_LINES: usize = 5_000;
/// WP-0360 A01: the host stays at or under this many src lines, leaving room for packet 5's wiring.
/// WP-0361 (VV-0361-TD-004): lowered from 4,700 to 4,400 after the split.
/// WP-0367 (VV-0367-TD-054, operator decision): raised to 4,450.
const MAX_HOST_SRC_LINES: usize = 4_450;

fn engine() -> String {
    ["voxvulgi", "_engine"].concat()
}

fn crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("crates folder").to_path_buf()
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default().replace("\r\n", "\n")
}

/// The exact dependency lines of interface.crates (whitespace removed), per crate and section.
fn contract() -> BTreeMap<&'static str, BTreeMap<&'static str, Vec<&'static str>>> {
    let serde = r#"serde={version="1",features=["derive"]}"#;
    let serde_json = r#"serde_json="1""#;
    let kernel = r#"voxvulgi_kernel={path="../voxvulgi_kernel"}"#;
    let annotations = r#"voxvulgi_annotations={path="../voxvulgi_annotations"}"#;
    let journal = r#"voxvulgi_journal={path="../voxvulgi_journal"}"#;
    let restore = r#"voxvulgi_restore={path="../voxvulgi_restore"}"#;
    let handoff = r#"voxvulgi_handoff={path="../voxvulgi_handoff"}"#;
    let sourcebook = r#"voxvulgi_sourcebook={path="../voxvulgi_sourcebook"}"#;
    let subjects = r#"voxvulgi_subjects={path="../voxvulgi_subjects"}"#;
    let adopt = r#"voxvulgi_adopt={path="../voxvulgi_adopt"}"#;
    let calendar = r#"voxvulgi_calendar={path="../voxvulgi_calendar"}"#;
    let calendar_io = r#"voxvulgi_calendar_io={path="../voxvulgi_calendar_io"}"#;
    let walks = r#"voxvulgi_walks={path="../voxvulgi_walks"}"#;
    let gates = r#"voxvulgi_gates={path="../voxvulgi_gates"}"#;
    let toolbox = r#"voxvulgi_toolbox={path="../voxvulgi_toolbox"}"#;
    let budget = r#"voxvulgi_budget={path="../voxvulgi_budget"}"#;
    let pages = r#"voxvulgi_pages={path="../voxvulgi_pages"}"#;
    // WP-0360 decision skeleton-first: the fallback form, because icu_normalizer's default features
    // add utf16_iter and write16 to the lock (MT-01 S1 attempt 1, wp_runs/WP-0360/mt01).
    let icu_normalizer = r#"icu_normalizer={version="2.1.1",default-features=false,features=["compiled_data"]}"#;
    BTreeMap::from([
        ("voxvulgi_tiles", BTreeMap::new()),
        ("voxvulgi_kernel", BTreeMap::from([("dependencies", vec![serde, serde_json])])),
        ("voxvulgi_annotations", BTreeMap::from([("dependencies", vec![kernel, serde, serde_json, icu_normalizer])])),
        (
            "voxvulgi_journal",
            BTreeMap::from([(
                "dependencies",
                vec![
                    kernel,
                    serde,
                    serde_json,
                    r#"sha2="0.10.9""#,
                    r#"hex="0.4.3""#,
                    r#"handshake_canonical_json={git="https://github.com/Nuntissura/assets.git",rev="388f29fb7a152a0131f87fdae44ea7b558aac776"}"#,
                ],
            )]),
        ),
        (
            "voxvulgi_sourcebook_host",
            BTreeMap::from([
                (
                    "dependencies",
                    vec![
                        kernel,
                        annotations,
                        journal,
                        restore,
                        handoff,
                        sourcebook,
                        subjects,
                        adopt,
                        calendar,
                        calendar_io,
                        walks,
                        gates,
                        toolbox,
                        r#"voxvulgi_pictures={path="../voxvulgi_pictures"}"#,
                        r#"voxvulgi_engine={path="../../engine"}"#,
                        serde,
                        serde_json,
                        r#"sha2="0.10.9""#,
                        r#"hex="0.4.3""#,
                        r#"uuid={version="1.18.1",features=["v4"]}"#,
                    ],
                ),
                ("dev-dependencies", vec![r#"tempfile="3.20.0""#]),
            ]),
        ),
        (
            "voxvulgi_restore",
            BTreeMap::from([("dependencies", vec![kernel, annotations, journal, handoff, subjects, adopt, calendar, serde, serde_json])]),
        ),
        (
            "voxvulgi_handoff",
            BTreeMap::from([("dependencies", vec![serde, serde_json, r#"sha2="0.10.9""#, r#"hex="0.4.3""#])]),
        ),
        ("vv", BTreeMap::from([("dependencies", vec![kernel, journal, serde, serde_json])])),
        (
            "voxvulgi_sourcebook",
            BTreeMap::from([("dependencies", vec![kernel, annotations, journal, subjects, adopt, calendar, serde, serde_json])]),
        ),
        (
            "voxvulgi_subjects",
            BTreeMap::from([(
                "dependencies",
                vec![kernel, annotations, serde, serde_json, r#"sha2="0.10.9""#, r#"hex="0.4.3""#],
            )]),
        ),
        (
            "voxvulgi_adopt",
            BTreeMap::from([(
                "dependencies",
                vec![kernel, annotations, handoff, subjects, serde, serde_json, r#"sha2="0.10.9""#, r#"hex="0.4.3""#],
            )]),
        ),
        (
            "voxvulgi_calendar",
            BTreeMap::from([(
                "dependencies",
                vec![kernel, annotations, subjects, adopt, handoff, serde, serde_json, r#"sha2="0.10.9""#, r#"hex="0.4.3""#],
            )]),
        ),
        (
            "voxvulgi_calendar_io",
            BTreeMap::from([(
                "dependencies",
                vec![calendar, kernel, annotations, subjects, adopt, handoff, serde, serde_json, r#"sha2="0.10.9""#, r#"hex="0.4.3""#],
            )]),
        ),
        (
            "voxvulgi_walks",
            BTreeMap::from([(
                "dependencies",
                vec![kernel, annotations, subjects, calendar, serde, serde_json, r#"sha2="0.10.9""#, r#"hex="0.4.3""#],
            )]),
        ),
        (
            // WP-0373 (VV-0373-TD-001): no engine, no network; the plan types come from voxvulgi_annotations
            "voxvulgi_toolbox",
            BTreeMap::from([(
                "dependencies",
                vec![kernel, annotations, subjects, walks, budget, pages, serde, serde_json, r#"sha2="0.10.9""#, r#"hex="0.4.3""#],
            )]),
        ),
        (
            "voxvulgi_pictures",
            BTreeMap::from([("dependencies", vec![kernel, annotations, subjects, calendar, budget, pages, toolbox, serde_json, r#"imagesize="=0.15.0""#, r#"sha2="0.10.9""#, r#"uuid={version="1.18.1",features=["v4"]}"#])]),
        ),
        (
            // WP-0373 MT-03: who calls, day budgets and the toolbox clock; the base of the toolbox's crates
            "voxvulgi_budget",
            BTreeMap::from([("dependencies", vec![kernel, serde, serde_json, r#"sha2="0.10.9""#, r#"hex="0.4.3""#])]),
        ),
        (
            // WP-0373 MT-03: page reading, its cache and visits, the pause; behind voxvulgi_toolbox
            "voxvulgi_pages",
            // MT-02: encoding_rs decodes a page by its charset (no network, no file work)
            BTreeMap::from([("dependencies", vec![kernel, budget, subjects, serde, serde_json, r#"encoding_rs="0.8.35""#])]),
        ),
        (
            // WP-0367 (interface.crates.gates_manifest)
            "voxvulgi_gates",
            BTreeMap::from([(
                "dependencies",
                vec![
                    kernel,
                    serde,
                    serde_json,
                    r#"sha2="0.10.9""#,
                    r#"hex="0.4.3""#,
                    r#"url="2.5.7""#,
                    r#"ureq=">=3.2.0,<3.3.0""#, // WP-0367 R6: the range of ~3.2.0
                    r#"address_guard={git="https://github.com/Nuntissura/assets.git",rev="513b686eb6f03003688cc30e61a358c68b3ff967"}"#,
                    r#"host_pacing_gate={git="https://handshake-portal.com/git/kk-292617b031e44c67b6c2164f464e9fd7/software-assets.git",rev="89b8d41a679ffa615db057b9fcdad4273fd1339d"}"#,
                ],
            )]),
        ),
    ])
}

/// Sections of a manifest: name -> non-empty, non-comment lines without whitespace.
fn sections(manifest: &str) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut current = String::new();
    for line in manifest.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        if line.starts_with('[') {
            current = line.trim_matches(|c| c == '[' || c == ']').to_owned();
            out.entry(current.clone()).or_default();
        } else {
            out.entry(current.clone()).or_default().push(line.split_whitespace().collect());
        }
    }
    out
}

fn crate_dirs(root: &Path) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = fs::read_dir(root)
        .unwrap()
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .collect();
    out.sort();
    out
}

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rs_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn check_crate_set_and_dependencies(root: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    let contract = contract();
    let names: Vec<String> = crate_dirs(root).into_iter().map(|(n, _)| n).collect();
    let expected: Vec<String> = contract.keys().map(|k| k.to_string()).collect();
    if names != expected {
        problems.push(format!("crates folder holds {names:?}, expected {expected:?}"));
    }
    for (name, dir) in crate_dirs(root) {
        let Some(want) = contract.get(name.as_str()) else { continue };
        let manifest = sections(&read(&dir.join("Cargo.toml")));
        for (section, lines) in &manifest {
            let is_dependency_section = section.contains("dependencies");
            if !is_dependency_section {
                continue;
            }
            let wanted: Vec<String> = want.get(section.as_str()).map(|v| v.iter().map(|s| s.to_string()).collect()).unwrap_or_default();
            let mut have = lines.clone();
            let mut wanted_sorted = wanted.clone();
            have.sort();
            wanted_sorted.sort();
            if have != wanted_sorted {
                problems.push(format!("{name} [{section}] is {have:?}, the contract says {wanted_sorted:?}"));
            }
        }
        for section in want.keys() {
            if !manifest.contains_key(*section) {
                problems.push(format!("{name} lacks [{section}]"));
            }
        }
    }
    problems
}

fn check_only_host_names_engine(root: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    let needle = engine();
    for (name, dir) in crate_dirs(root) {
        let mut files = vec![dir.join("Cargo.toml")];
        rs_files(&dir.join("src"), &mut files);
        for file in files {
            if read(&file).contains(&needle) && name != "voxvulgi_sourcebook_host" {
                problems.push(format!("{} names the engine", file.display()));
            }
        }
    }
    problems
}

fn check_no_build_scripts_features_or_absolute_paths(root: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    for (name, dir) in crate_dirs(root) {
        if dir.join("build.rs").exists() {
            problems.push(format!("{name} has build.rs"));
        }
        let text = read(&dir.join("Cargo.toml"));
        let manifest = sections(&text);
        let package = manifest.get("package").cloned().unwrap_or_default();
        for required in ["version.workspace=true", "edition.workspace=true", "publish=false"] {
            if !package.iter().any(|l| l == required) {
                problems.push(format!("{name} [package] lacks {required}"));
            }
        }
        if package.iter().any(|l| l.starts_with("build=")) {
            problems.push(format!("{name} sets a build script"));
        }
        if manifest.keys().any(|s| s == "features" || s.starts_with("target.")) {
            problems.push(format!("{name} has [features] or target sections"));
        }
        let bytes = text.as_bytes();
        for (i, window) in bytes.windows(3).enumerate() {
            let drive = window[0].is_ascii_alphabetic() && window[1] == b':' && (window[2] == b'\\' || window[2] == b'/');
            let preceded = i > 0 && bytes[i - 1].is_ascii_alphanumeric();
            if drive && !preceded {
                problems.push(format!("{name} manifest has a drive path near byte {i}"));
            }
        }
        for quoted in text.split('"').skip(1).step_by(2) {
            if quoted.starts_with('/') || quoted.starts_with('\\') || quoted.starts_with('~') {
                problems.push(format!("{name} manifest has an absolute path {quoted:?}"));
            }
        }
    }
    problems
}

fn check_crate_size(root: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    for (name, dir) in crate_dirs(root) {
        let mut files = Vec::new();
        rs_files(&dir.join("src"), &mut files);
        let lines: usize = files.iter().map(|f| read(f).lines().count()).sum();
        if lines > MAX_SRC_LINES {
            problems.push(format!("{name} src has {lines} lines (limit {MAX_SRC_LINES}); report it to the lead for a split"));
        }
    }
    problems
}

/// WP-0360 A01: the host's src/ at most MAX_HOST_SRC_LINES.
fn check_host_size(root: &Path) -> Vec<String> {
    match crate_sizes(root).get("voxvulgi_sourcebook_host") {
        Some(lines) if *lines > MAX_HOST_SRC_LINES => vec![format!(
            "voxvulgi_sourcebook_host src has {lines} lines (limit {MAX_HOST_SRC_LINES}); move engine-free code to voxvulgi_sourcebook"
        )],
        Some(_) => Vec::new(),
        None => vec!["voxvulgi_sourcebook_host is missing".into()],
    }
}

/// Source lines of each crate's src/ (the size report of VV-0364-TD-001).
fn crate_sizes(root: &Path) -> BTreeMap<String, usize> {
    crate_dirs(root)
        .into_iter()
        .map(|(name, dir)| {
            let mut files = Vec::new();
            rs_files(&dir.join("src"), &mut files);
            (name, files.iter().map(|f| read(f).lines().count()).sum())
        })
        .collect()
}

/// Names that would make vv reach a store, a network or another process (VV-0364-TD-027).
const VV_FORBIDDEN_DEPENDENCIES: [&str; 9] = ["surreal", "reqwest", "hyper", "tokio", "ureq", "curl", "tauri", "rusqlite", "voxvulgi_sourcebook_host"];
const VV_FORBIDDEN_SOURCE: [&str; 4] = ["std::net", "process::Command", "TcpStream", "UdpSocket"];

fn check_vv_isolated(root: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    let dir = root.join("vv");
    let manifest = sections(&read(&dir.join("Cargo.toml")));
    let bin = manifest.get("bin").cloned().unwrap_or_default();
    if !(bin.iter().any(|l| l == r#"name="vv""#) && bin.iter().any(|l| l == r#"path="src/main.rs""#)) {
        problems.push(format!("vv [[bin]] is {bin:?}, expected name vv and path src/main.rs"));
    }
    for (section, lines) in &manifest {
        if !section.contains("dependencies") {
            continue;
        }
        for line in lines {
            if line.contains(&engine()) || VV_FORBIDDEN_DEPENDENCIES.iter().any(|f| line.contains(f)) {
                problems.push(format!("vv [{section}] names {line}"));
            }
        }
    }
    let mut files = Vec::new();
    rs_files(&dir.join("src"), &mut files);
    if files.is_empty() {
        problems.push("vv has no src files".into());
    }
    // WP-0366 (VV-0366-TD-018): src/client.rs alone may use std::net and TcpStream, under its own
    // checks; no vv source names the bridge token or its file.
    let client = dir.join("src").join("client.rs");
    for file in files {
        let text = read(&file);
        for needle in VV_FORBIDDEN_SOURCE.iter().copied().chain([engine().as_str(), "voxvulgi_annotations", "StorePort", "agent_bridge.json", "bridge_token"]) {
            if file == client && (needle == "std::net" || needle == "TcpStream") {
                continue;
            }
            if text.contains(needle) {
                problems.push(format!("{} uses {needle}", file.display()));
            }
        }
        if file == client {
            problems.extend(check_vv_client(&text).into_iter().map(|p| format!("{} {p}", file.display())));
        }
    }
    problems
}

/// What src/client.rs may take from std::net (interface.vv.source_rules, review-1 m4).
const VV_CLIENT_NET: [&str; 4] = ["TcpStream", "SocketAddr", "SocketAddrV4", "Ipv4Addr"];
/// Never in src/client.rs: listeners, name lookups, other addresses, processes, printing and
/// (decision standing-rule) deletes.
const VV_CLIENT_FORBIDDEN: [&str; 21] = [
    "UdpSocket", "TcpListener", "ToSocketAddrs", "lookup_host", "process::Command", "Command::new", "TcpStream::connect(", "core::net",
    "Ipv6Addr", "IpAddr::", "Ipv4Addr::new", "SocketAddrV6", "println!", "eprintln!", "print!", "eprint!", "stdout", "stderr", "remove_file",
    "remove_dir", "DELETE ",
];
/// Endings of a host name in a string (a planted `example.com` is found).
const VV_CLIENT_HOST_ENDINGS: [&str; 10] = ["com", "net", "org", "io", "dev", "local", "lan", "internal", "localdomain", "arpa"];

/// The checks of src/client.rs beyond the shared needles: std::net only for VV_CLIENT_NET, no
/// needle of VV_CLIENT_FORBIDDEN, and no host other than 127.0.0.1 or Ipv4Addr::LOCALHOST.
fn check_vv_client(text: &str) -> Vec<String> {
    let mut problems = Vec::new();
    for (at, _) in text.match_indices("std::net") {
        let rest = &text[at + "std::net".len()..];
        let names: Vec<&str> = match rest.strip_prefix("::") {
            Some(list) if list.starts_with('{') => list[1..list.find('}').unwrap_or(list.len())].split(',').map(str::trim).collect(),
            Some(one) => vec![&one[..one.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(one.len()).max(1).min(one.len())]],
            None => vec![""],
        };
        for name in names.into_iter().filter(|n| !VV_CLIENT_NET.contains(n)) {
            problems.push(format!("uses std::net item {name:?} (only {VV_CLIENT_NET:?})"));
        }
    }
    for needle in VV_CLIENT_FORBIDDEN {
        if text.contains(needle) {
            problems.push(format!("uses {needle}"));
        }
    }
    if text.replace("Ipv4Addr::LOCALHOST", "").to_ascii_lowercase().contains("localhost") {
        problems.push("names localhost (only 127.0.0.1 or Ipv4Addr::LOCALHOST)".into());
    }
    for (marker, allowed) in [("://", "127.0.0.1"), ("Host:", " 127.0.0.1:")] {
        for (at, _) in text.match_indices(marker) {
            if !text[at + marker.len()..].starts_with(allowed) {
                problems.push(format!("names a host after {marker:?} other than 127.0.0.1"));
            }
        }
    }
    for token in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '-')) {
        let parts: Vec<&str> = token.split('.').collect();
        let quad = parts.len() == 4 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
        if (quad && token != "127.0.0.1") || parts.len() > 1 && VV_CLIENT_HOST_ENDINGS.contains(&parts[parts.len() - 1].to_ascii_lowercase().as_str()) {
            problems.push(format!("names the host {token:?} (only 127.0.0.1)"));
        }
    }
    problems
}

fn check_no_copied_canonical_json(product: &Path) -> Vec<String> {
    let needles = [["fn jcs", "_bytes"].concat(), ["fn jcs", "_from_slice"].concat()];
    let skip = ["build_target", "target", "node_modules", ".git", "dist"];
    let mut problems = Vec::new();
    let mut stack = vec![product.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                if !skip.contains(&name.as_str()) {
                    stack.push(path);
                }
            } else if name.ends_with(".rs") {
                let text = read(&path);
                for needle in &needles {
                    if text.contains(needle.as_str()) {
                        problems.push(format!("{} defines `{needle}`", path.display()));
                    }
                }
            }
        }
    }
    problems
}

fn assert_none(problems: Vec<String>) {
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn wp0359_crate_dependencies_match_contract() {
    assert_none(check_crate_set_and_dependencies(&crates_dir()));
}

#[test]
fn wp0359_only_host_names_engine() {
    assert_none(check_only_host_names_engine(&crates_dir()));
}

#[test]
fn wp0359_no_build_scripts_or_absolute_paths() {
    assert_none(check_no_build_scripts_features_or_absolute_paths(&crates_dir()));
}

#[test]
fn wp0359_crate_size_limit() {
    assert_none(check_crate_size(&crates_dir()));
}

#[test]
fn wp0359_no_copied_canonical_json() {
    let product = crates_dir().parent().expect("product folder").to_path_buf();
    assert!(product.join("Cargo.toml").exists(), "product workspace at {}", product.display());
    assert_none(check_no_copied_canonical_json(&product));
}

#[test]
fn wp0364_crate_list() {
    let names: Vec<String> = crate_dirs(&crates_dir()).into_iter().map(|(n, _)| n).collect();
    assert_eq!(
        names,
        [
            "voxvulgi_adopt",
            "voxvulgi_annotations",
            "voxvulgi_budget",
            "voxvulgi_calendar",
            "voxvulgi_calendar_io",
            "voxvulgi_gates",
            "voxvulgi_handoff",
            "voxvulgi_journal",
            "voxvulgi_kernel",
            "voxvulgi_pages",
            "voxvulgi_pictures",
            "voxvulgi_restore",
            "voxvulgi_sourcebook",
            "voxvulgi_sourcebook_host",
            "voxvulgi_subjects",
            "voxvulgi_tiles",
            "voxvulgi_toolbox",
            "voxvulgi_walks",
            "vv"
        ]
    );
    // the size report (every crate's src/ stays under 5,000 lines)
    let sizes = crate_sizes(&crates_dir());
    for (name, lines) in &sizes {
        println!("size report: {name} src {lines} lines");
        assert!(*lines <= MAX_SRC_LINES, "{name} src has {lines} lines");
    }
    // WP-0360 (decision earlier-tests): crate list 8 to 9 (voxvulgi_sourcebook); WP-0361: 9 to 10
    // (voxvulgi_subjects); WP-0365: 10 to 11 (voxvulgi_adopt); WP-0362: 11 to 12 (voxvulgi_calendar),
    // 12 to 13 (voxvulgi_calendar_io); WP-0363: 13 to 14 (voxvulgi_walks); WP-0367: 14 to 15 (voxvulgi_gates);
    // WP-0373: 15 to 16 (voxvulgi_toolbox); MT-03: 16 to 18 (voxvulgi_budget, voxvulgi_pages)
    assert_eq!(sizes.len(), 19);
}

#[test]
fn wp0360_crate_list_nine() {
    let names: Vec<String> = crate_dirs(&crates_dir()).into_iter().map(|(n, _)| n).collect();
    // WP-0361: 9 to 10 (voxvulgi_subjects); WP-0365: 10 to 11 (voxvulgi_adopt); WP-0362: 11 to 12
    // (voxvulgi_calendar), 12 to 13 (voxvulgi_calendar_io); WP-0363: 13 to 14 (voxvulgi_walks); WP-0367: 14 to 15 (voxvulgi_gates)
    assert_eq!(names.len(), 19);
    assert!(names.iter().any(|n| n == "voxvulgi_sourcebook"), "{names:?}");
    // voxvulgi_sourcebook: workspace version and edition, publish = false, no build.rs, no
    // [features], and only kernel, annotations, journal, serde and serde_json (WP-0361: and
    // voxvulgi_subjects; WP-0365: and voxvulgi_adopt; WP-0362: and voxvulgi_calendar)
    let dir = crates_dir().join("voxvulgi_sourcebook");
    let manifest = sections(&read(&dir.join("Cargo.toml")));
    let package = manifest.get("package").cloned().unwrap_or_default();
    for required in ["version.workspace=true", "edition.workspace=true", "publish=false"] {
        assert!(package.iter().any(|l| l == required), "voxvulgi_sourcebook [package] lacks {required}");
    }
    assert!(!dir.join("build.rs").exists());
    let mut deps = manifest.get("dependencies").cloned().unwrap_or_default();
    deps.sort();
    assert_eq!(
        deps,
        [
            r#"serde={version="1",features=["derive"]}"#,
            r#"serde_json="1""#,
            r#"voxvulgi_adopt={path="../voxvulgi_adopt"}"#,
            r#"voxvulgi_annotations={path="../voxvulgi_annotations"}"#,
            r#"voxvulgi_calendar={path="../voxvulgi_calendar"}"#,
            r#"voxvulgi_journal={path="../voxvulgi_journal"}"#,
            r#"voxvulgi_kernel={path="../voxvulgi_kernel"}"#,
            r#"voxvulgi_subjects={path="../voxvulgi_subjects"}"#,
        ]
    );
    assert_eq!(manifest.keys().filter(|s| s.contains("dependencies")).count(), 1, "no dev or build dependencies");
    assert!(!manifest.keys().any(|s| s == "features"));
    // the annotations crate gains only icu_normalizer; the host only voxvulgi_sourcebook; nothing
    // else names voxvulgi_sourcebook
    let annotations = sections(&read(&crates_dir().join("voxvulgi_annotations").join("Cargo.toml")));
    assert!(annotations["dependencies"].iter().any(|l| l.starts_with("icu_normalizer=")));
    for (name, dir) in crate_dirs(&crates_dir()) {
        let text = read(&dir.join("Cargo.toml"));
        if text.contains("voxvulgi_sourcebook=") || text.contains("voxvulgi_sourcebook =") {
            assert_eq!(name, "voxvulgi_sourcebook_host", "{name} depends on voxvulgi_sourcebook");
        }
        if text.contains("icu_normalizer") {
            assert_eq!(name, "voxvulgi_annotations", "{name} names icu_normalizer");
        }
    }
    assert_none(check_crate_set_and_dependencies(&crates_dir()));
}

#[test]
fn wp0360_host_size_limit() {
    let sizes = crate_sizes(&crates_dir());
    for (name, lines) in &sizes {
        println!("size report: {name} src {lines} lines");
    }
    assert_none(check_host_size(&crates_dir()));
}

#[test]
fn wp0364_vv_has_no_store_or_network_dependency() {
    assert_none(check_vv_isolated(&crates_dir()));
}

#[test]
fn wp0364_handoff_dependencies() {
    let manifest = sections(&read(&crates_dir().join("voxvulgi_handoff").join("Cargo.toml")));
    let mut deps = manifest.get("dependencies").cloned().unwrap_or_default();
    deps.sort();
    assert_eq!(deps, [r#"hex="0.4.3""#, r#"serde={version="1",features=["derive"]}"#, r#"serde_json="1""#, r#"sha2="0.10.9""#]);
    assert!(manifest.keys().filter(|s| s.contains("dependencies")).count() == 1, "no dev or build dependencies");
    // only the host names voxvulgi_restore and voxvulgi_handoff besides restore itself (WP-0365:
    // voxvulgi_adopt also names voxvulgi_handoff; WP-0362: voxvulgi_calendar and voxvulgi_calendar_io too)
    for (name, dir) in crate_dirs(&crates_dir()) {
        let text = read(&dir.join("Cargo.toml"));
        if text.contains("voxvulgi_restore") && !["voxvulgi_restore", "voxvulgi_sourcebook_host"].contains(&name.as_str()) {
            panic!("{name} depends on voxvulgi_restore");
        }
        if text.contains("voxvulgi_handoff") && !["voxvulgi_handoff", "voxvulgi_restore", "voxvulgi_sourcebook_host", "voxvulgi_adopt", "voxvulgi_calendar", "voxvulgi_calendar_io"].contains(&name.as_str()) {
            panic!("{name} depends on voxvulgi_handoff");
        }
    }
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap().flatten() {
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

#[test]
fn wp0359_rules_fail_planted_violations() {
    // A temp copy inside the cargo target folder (left in place: tests delete nothing).
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("wp0359_planted_{}_{nanos}", std::process::id()));
    let crates = root.join("crates");
    for (name, dir) in crate_dirs(&crates_dir()) {
        let to = crates.join(&name);
        fs::create_dir_all(&to).unwrap();
        fs::copy(dir.join("Cargo.toml"), to.join("Cargo.toml")).unwrap();
        copy_tree(&dir.join("src"), &to.join("src"));
    }
    fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
    // the clean copy passes every rule
    assert_none(check_crate_set_and_dependencies(&crates));
    assert_none(check_only_host_names_engine(&crates));
    assert_none(check_no_build_scripts_features_or_absolute_paths(&crates));
    assert_none(check_crate_size(&crates));
    assert_none(check_host_size(&crates));
    assert_none(check_no_copied_canonical_json(&root));
    assert_none(check_vv_isolated(&crates));

    // WP-0360: a host over 4,700 lines (WP-0361: 4,400) and a voxvulgi_sourcebook dependency outside
    // the contract
    let host_src = crates.join("voxvulgi_sourcebook_host").join("src");
    fs::write(host_src.join("planted_size.rs"), "//\n".repeat(MAX_HOST_SRC_LINES)).unwrap();
    assert!(check_host_size(&crates).iter().any(|p| p.contains("4450")), "{:?}", check_host_size(&crates));
    let sb = crates.join("voxvulgi_sourcebook");
    let sb_manifest = read(&sb.join("Cargo.toml"));
    fs::write(sb.join("Cargo.toml"), format!("{sb_manifest}voxvulgi_restore = {{ path = \"../voxvulgi_restore\" }}\n")).unwrap();
    assert!(check_crate_set_and_dependencies(&crates).iter().any(|p| p.contains("voxvulgi_sourcebook [dependencies]")));
    fs::write(sb.join("Cargo.toml"), &sb_manifest).unwrap();

    // vv reaching the network or a store is found (manifest and source)
    let vv = crates.join("vv");
    let vv_manifest = read(&vv.join("Cargo.toml"));
    fs::write(vv.join("Cargo.toml"), format!("{vv_manifest}reqwest = \"0.12\"\n")).unwrap();
    fs::write(vv.join("src").join("net.rs"), "use std::net::TcpStream;\n").unwrap();
    let problems = check_vv_isolated(&crates);
    assert!(problems.iter().any(|p| p.contains("reqwest")), "{problems:?}");
    assert!(problems.iter().any(|p| p.contains("std::net")), "{problems:?}");
    assert!(!check_crate_set_and_dependencies(&crates).is_empty(), "a vv dependency outside the contract");

    let kernel = crates.join("voxvulgi_kernel");
    let manifest = read(&kernel.join("Cargo.toml"));
    // engine named outside the host, and a dependency not in the contract
    fs::write(kernel.join("Cargo.toml"), format!("{manifest}{} = {{ path = \"../../engine\" }}\n", engine())).unwrap();
    assert!(!check_only_host_names_engine(&crates).is_empty());
    assert!(!check_crate_set_and_dependencies(&crates).is_empty());
    // build script, [features], a drive path and an absolute path
    fs::write(kernel.join("build.rs"), "fn main() {}\n").unwrap();
    fs::write(kernel.join("Cargo.toml"), format!("{manifest}x = {{ path = \"C:/x\" }}\ny = {{ path = \"/x\" }}\n[features]\na = []\n")).unwrap();
    let problems = check_no_build_scripts_features_or_absolute_paths(&crates);
    for expected in ["build.rs", "[features]", "drive path", "absolute path"] {
        assert!(problems.iter().any(|p| p.contains(expected)), "{expected} not found in {problems:?}");
    }
    // oversize src
    fs::write(kernel.join("src").join("big.rs"), "//\n".repeat(MAX_SRC_LINES + 1)).unwrap();
    assert!(!check_crate_size(&crates).is_empty());
    // an extra crate folder
    fs::create_dir_all(crates.join("voxvulgi_extra")).unwrap();
    assert!(check_crate_set_and_dependencies(&crates).iter().any(|p| p.contains("voxvulgi_extra")));
    // a copied canonical-JSON function
    fs::write(root.join("copied.rs"), format!("pub {}(v: &[u8]) {{}}\n", ["fn jcs", "_bytes"].concat())).unwrap();
    assert!(!check_no_copied_canonical_json(&root).is_empty());
}

#[test]
fn wp0366_vv_client_rules_fail_planted_violations() {
    // WP-0366 A18 (interface.vv.source_rules): a temp copy of vv (left in place) with a planted
    // src/client.rs; a lawful client passes, each planted case is found.
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let crates = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("wp0366_vv_planted_{}_{nanos}", std::process::id())).join("crates");
    let vv = crates.join("vv");
    fs::create_dir_all(&vv).unwrap();
    fs::copy(crates_dir().join("vv").join("Cargo.toml"), vv.join("Cargo.toml")).unwrap();
    copy_tree(&crates_dir().join("vv").join("src"), &vv.join("src"));
    let lawful = "use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream};\nuse std::time::Duration;\n\
        fn open(port: u16) -> std::io::Result<TcpStream> {\n    let to = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port));\n    \
        TcpStream::connect_timeout(&to, Duration::from_secs(3))\n}\nfn head(port: u16) -> String {\n    format!(\"GET /agent/health HTTP/1.1\\r\\nHost: 127.0.0.1:{port}\\r\\n\\r\\n\")\n}\n\
        const PORT_FILE: &str = \"agent_bridge_port.txt\";\nconst APP: &str = \"com.voxvulgi.voxvulgi\";\n";
    let client = vv.join("src").join("client.rs");
    fs::write(&client, lawful).unwrap();
    assert_none(check_vv_isolated(&crates));
    let planted = |extra: &str| {
        fs::write(&client, format!("{lawful}{extra}\n")).unwrap();
        let problems = check_vv_isolated(&crates);
        fs::write(&client, lawful).unwrap();
        problems
    };
    for (extra, expected) in [
        ("use std::net::TcpListener;", "TcpListener"),
        ("const F: &str = \"agent_bridge.json\";", "agent_bridge.json"),
        ("const H: &str = \"Host: example.com\\r\\n\";", "example.com"),
        ("const U: &str = \"http://example.org/agent/health\";", "\"://\""),
        ("const A: &str = \"10.0.0.7:8080\";", "10.0.0.7"),
        ("const L: &str = \"localhost\";", "localhost"),
        ("fn f() { let _ = std::net::TcpStream::connect(\"127.0.0.1:1\"); }", "TcpStream::connect("),
        ("use std::net::UdpSocket;", "UdpSocket"),
        ("use std::net::*;", "std::net item \"*\""),
        ("use std::net::{TcpStream, IpAddr};", "std::net item \"IpAddr\""),
        ("fn f() { let _ = std::net::Ipv4Addr::new(10, 0, 0, 1); }", "Ipv4Addr::new"),
        ("fn f() { std::process::Command::new(\"curl\"); }", "process::Command"),
        ("fn f() { println!(\"x\"); }", "println!"),
        ("fn f() { eprintln!(\"x\"); }", "eprintln!"),
        ("fn f() { let _ = std::io::stdout(); }", "stdout"),
        ("const T: &str = \"bridge_token\";", "bridge_token"),
        ("fn f() { let _ = std::fs::remove_file(\"x\"); }", "remove_file"),
    ] {
        let problems = planted(extra);
        assert!(problems.iter().any(|p| p.contains(expected)), "{extra}: {expected} not found in {problems:?}");
    }
    // outside client.rs every needle stays forbidden, std::net and TcpStream included
    let main = vv.join("src").join("main.rs");
    let main_text = read(&main);
    for (extra, expected) in [("use std::net::TcpStream;", "std::net"), ("const T: &str = \"bridge_token\";", "bridge_token"), ("const F: &str = \"agent_bridge.json\";", "agent_bridge.json")] {
        fs::write(&main, format!("{main_text}{extra}\n")).unwrap();
        let problems = check_vv_isolated(&crates);
        assert!(problems.iter().any(|p| p.contains("main.rs") && p.contains(expected)), "{extra}: {problems:?}");
        fs::write(&main, &main_text).unwrap();
    }
    assert_none(check_vv_isolated(&crates));
}

#[test]
fn wp0361_crate_list_ten() {
    // WP-0361 A02 (VV-0361-TD-004): exactly ten crates, voxvulgi_subjects among them with the
    // manifest of interface.crates, and its three edges (voxvulgi_sourcebook, voxvulgi_restore and
    // the host depend on it; it depends on none of them and on no engine, journal or restore).
    let names: Vec<String> = crate_dirs(&crates_dir()).into_iter().map(|(n, _)| n).collect();
    // WP-0365: 10 to 11 (voxvulgi_adopt); WP-0362: 11 to 12 (voxvulgi_calendar), 12 to 13
    // (voxvulgi_calendar_io); WP-0363: 13 to 14 (voxvulgi_walks); WP-0367: 14 to 15 (voxvulgi_gates)
    assert_eq!(names.len(), 19, "{names:?}");
    assert!(names.iter().any(|n| n == "voxvulgi_subjects"), "{names:?}");
    let dir = crates_dir().join("voxvulgi_subjects");
    let manifest = sections(&read(&dir.join("Cargo.toml")));
    let package = manifest.get("package").cloned().unwrap_or_default();
    for required in ["version.workspace=true", "edition.workspace=true", "publish=false"] {
        assert!(package.iter().any(|l| l == required), "voxvulgi_subjects [package] lacks {required}");
    }
    assert!(!dir.join("build.rs").exists());
    assert!(!manifest.keys().any(|s| s == "features"));
    assert_eq!(manifest.keys().filter(|s| s.contains("dependencies")).count(), 1, "no dev or build dependencies");
    let mut deps = manifest.get("dependencies").cloned().unwrap_or_default();
    deps.sort();
    assert_eq!(
        deps,
        [
            r#"hex="0.4.3""#,
            r#"serde={version="1",features=["derive"]}"#,
            r#"serde_json="1""#,
            r#"sha2="0.10.9""#,
            r#"voxvulgi_annotations={path="../voxvulgi_annotations"}"#,
            r#"voxvulgi_kernel={path="../voxvulgi_kernel"}"#,
        ]
    );
    let mut dependents: Vec<String> = Vec::new();
    for (name, dir) in crate_dirs(&crates_dir()) {
        let text = read(&dir.join("Cargo.toml"));
        if name != "voxvulgi_subjects" && text.contains("voxvulgi_subjects") {
            dependents.push(name);
        }
    }
    // WP-0365: voxvulgi_adopt depends on voxvulgi_subjects too (interface.crates); WP-0362:
    // voxvulgi_calendar and voxvulgi_calendar_io too; WP-0363: voxvulgi_walks too; WP-0373: voxvulgi_toolbox too, and voxvulgi_pages
    assert_eq!(dependents, ["voxvulgi_adopt", "voxvulgi_calendar", "voxvulgi_calendar_io", "voxvulgi_pages", "voxvulgi_pictures", "voxvulgi_restore", "voxvulgi_sourcebook", "voxvulgi_sourcebook_host", "voxvulgi_toolbox", "voxvulgi_walks"]);
    assert_none(check_crate_set_and_dependencies(&crates_dir()));
    let sizes = crate_sizes(&crates_dir());
    println!("size report: voxvulgi_subjects src {} lines", sizes.get("voxvulgi_subjects").copied().unwrap_or(0));
    assert!(sizes.get("voxvulgi_subjects").copied().unwrap_or(0) <= MAX_SRC_LINES);
}

#[test]
fn wp0361_host_size_limit_4400() {
    // WP-0361 A02: the host limit is 4,400 (lowered from 4,700 after the split); the size report
    // names every crate, each at most 5,000.
    assert_eq!(MAX_HOST_SRC_LINES, 4_450);
    let sizes = crate_sizes(&crates_dir());
    for (name, lines) in &sizes {
        println!("size report: {name} src {lines} lines");
        assert!(*lines <= MAX_SRC_LINES, "{name} src has {lines} lines");
    }
    assert!(sizes["voxvulgi_sourcebook_host"] <= 4_450, "host src {}", sizes["voxvulgi_sourcebook_host"]);
    assert_none(check_host_size(&crates_dir()));
}

#[test]
fn wp0365_crate_list_eleven() {
    // WP-0365 A01, A02 (VV-0365-TD-001, TD-003): exactly eleven crates, voxvulgi_adopt among them
    // with the manifest of interface.crates, and its three edges (voxvulgi_sourcebook,
    // voxvulgi_restore and the host depend on it; it depends on none of them and on no engine,
    // journal or HTTP client); a planted cycle edge is found.
    let names: Vec<String> = crate_dirs(&crates_dir()).into_iter().map(|(n, _)| n).collect();
    // WP-0362: 11 to 12 (voxvulgi_calendar), 12 to 13 (voxvulgi_calendar_io); WP-0363: 13 to 14; WP-0367: 14 to 15 (voxvulgi_gates)
    // (voxvulgi_walks)
    assert_eq!(names.len(), 19, "{names:?}");
    assert!(names.iter().any(|n| n == "voxvulgi_adopt"), "{names:?}");
    let dir = crates_dir().join("voxvulgi_adopt");
    let manifest = sections(&read(&dir.join("Cargo.toml")));
    let package = manifest.get("package").cloned().unwrap_or_default();
    for required in ["version.workspace=true", "edition.workspace=true", "publish=false"] {
        assert!(package.iter().any(|l| l == required), "voxvulgi_adopt [package] lacks {required}");
    }
    assert!(!dir.join("build.rs").exists());
    assert!(!manifest.keys().any(|s| s == "features"));
    assert_eq!(manifest.keys().filter(|s| s.contains("dependencies")).count(), 1, "no dev or build dependencies");
    let mut deps = manifest.get("dependencies").cloned().unwrap_or_default();
    deps.sort();
    assert_eq!(
        deps,
        [
            r#"hex="0.4.3""#,
            r#"serde={version="1",features=["derive"]}"#,
            r#"serde_json="1""#,
            r#"sha2="0.10.9""#,
            r#"voxvulgi_annotations={path="../voxvulgi_annotations"}"#,
            r#"voxvulgi_handoff={path="../voxvulgi_handoff"}"#,
            r#"voxvulgi_kernel={path="../voxvulgi_kernel"}"#,
            r#"voxvulgi_subjects={path="../voxvulgi_subjects"}"#,
        ]
    );
    let mut dependents: Vec<String> = Vec::new();
    for (name, dir) in crate_dirs(&crates_dir()) {
        if name != "voxvulgi_adopt" && read(&dir.join("Cargo.toml")).contains("voxvulgi_adopt") {
            dependents.push(name);
        }
    }
    // WP-0362: voxvulgi_calendar and voxvulgi_calendar_io depend on voxvulgi_adopt too (interface.crates)
    assert_eq!(dependents, ["voxvulgi_calendar", "voxvulgi_calendar_io", "voxvulgi_restore", "voxvulgi_sourcebook", "voxvulgi_sourcebook_host"]);
    assert_none(check_crate_set_and_dependencies(&crates_dir()));
    let sizes = crate_sizes(&crates_dir());
    println!("size report: voxvulgi_adopt src {} lines", sizes.get("voxvulgi_adopt").copied().unwrap_or(0));
    assert!(sizes.get("voxvulgi_adopt").copied().unwrap_or(0) <= MAX_SRC_LINES);

    // A temp copy of the manifests inside the cargo target folder (left in place: tests delete
    // nothing) in which voxvulgi_adopt names voxvulgi_sourcebook: the cycle edge is found.
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let crates = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("wp0365_planted_{}_{nanos}", std::process::id())).join("crates");
    for (name, dir) in crate_dirs(&crates_dir()) {
        let to = crates.join(&name);
        fs::create_dir_all(&to).unwrap();
        let mut text = read(&dir.join("Cargo.toml"));
        if name == "voxvulgi_adopt" {
            text.push_str("voxvulgi_sourcebook = { path = \"../voxvulgi_sourcebook\" }\n");
        }
        fs::write(to.join("Cargo.toml"), text).unwrap();
    }
    let problems = check_crate_set_and_dependencies(&crates);
    assert!(!problems.is_empty() && problems.iter().all(|p| p.contains("voxvulgi_adopt [dependencies]")), "{problems:?}");
}

#[test]
fn wp0362_crate_list_twelve() {
    // WP-0362 A01, A03 (VV-0362-TD-001, TD-003): exactly twelve crates, voxvulgi_calendar among
    // them with the manifest of interface.crates, and its three edges (voxvulgi_restore, the host
    // and, by D-2026-12-05-wp0362-mt03-points, voxvulgi_sourcebook depend on it; it depends on none
    // of voxvulgi_sourcebook, voxvulgi_restore, voxvulgi_journal or the host, and on no engine, HTTP
    // client or chrono); planted cycle edges are found.
    let names: Vec<String> = crate_dirs(&crates_dir()).into_iter().map(|(n, _)| n).collect();
    // D-2026-12-05-wp0362-mt02-split: 12 to 13 (voxvulgi_calendar_io); WP-0363: 13 to 14 (voxvulgi_walks); WP-0367: 14 to 15 (voxvulgi_gates)
    assert_eq!(names.len(), 19, "{names:?}");
    assert!(names.iter().any(|n| n == "voxvulgi_calendar"), "{names:?}");
    let dir = crates_dir().join("voxvulgi_calendar");
    let manifest = sections(&read(&dir.join("Cargo.toml")));
    let package = manifest.get("package").cloned().unwrap_or_default();
    for required in ["version.workspace=true", "edition.workspace=true", "publish=false"] {
        assert!(package.iter().any(|l| l == required), "voxvulgi_calendar [package] lacks {required}");
    }
    assert!(!dir.join("build.rs").exists());
    assert!(!manifest.keys().any(|s| s == "features"));
    assert_eq!(manifest.keys().filter(|s| s.contains("dependencies")).count(), 1, "no dev or build dependencies");
    let mut deps = manifest.get("dependencies").cloned().unwrap_or_default();
    deps.sort();
    assert_eq!(
        deps,
        [
            r#"hex="0.4.3""#,
            r#"serde={version="1",features=["derive"]}"#,
            r#"serde_json="1""#,
            r#"sha2="0.10.9""#,
            r#"voxvulgi_adopt={path="../voxvulgi_adopt"}"#,
            r#"voxvulgi_annotations={path="../voxvulgi_annotations"}"#,
            r#"voxvulgi_handoff={path="../voxvulgi_handoff"}"#,
            r#"voxvulgi_kernel={path="../voxvulgi_kernel"}"#,
            r#"voxvulgi_subjects={path="../voxvulgi_subjects"}"#,
        ]
    );
    for line in &deps {
        for forbidden in ["voxvulgi_sourcebook", "voxvulgi_restore", "voxvulgi_journal", "chrono", "reqwest", "hyper", "ureq", "curl"] {
            assert!(!line.contains(forbidden), "voxvulgi_calendar names {forbidden}: {line}");
        }
    }
    let mut dependents: Vec<String> = Vec::new();
    for (name, dir) in crate_dirs(&crates_dir()) {
        if name != "voxvulgi_calendar" && read(&dir.join("Cargo.toml")).contains("voxvulgi_calendar") {
            dependents.push(name);
        }
    }
    // D-2026-12-05-wp0362-mt03-points: voxvulgi_sourcebook names voxvulgi_calendar (its verify and
    // repair READERS table), as it names voxvulgi_adopt; D-2026-12-05-wp0362-mt02-split:
    // voxvulgi_calendar_io depends on it; WP-0363: voxvulgi_walks too
    assert_eq!(dependents, ["voxvulgi_calendar_io", "voxvulgi_pictures", "voxvulgi_restore", "voxvulgi_sourcebook", "voxvulgi_sourcebook_host", "voxvulgi_walks"]);
    assert_none(check_crate_set_and_dependencies(&crates_dir()));
    assert_eq!(MAX_HOST_SRC_LINES, 4_450, "VV-0367-TD-054: the host limit is 4,450");
    let sizes = crate_sizes(&crates_dir());
    println!("size report: voxvulgi_calendar src {} lines", sizes.get("voxvulgi_calendar").copied().unwrap_or(0));
    assert!(sizes.get("voxvulgi_calendar").copied().unwrap_or(0) <= MAX_SRC_LINES);

    // A temp copy of the manifests inside the cargo target folder (left in place: tests delete
    // nothing) in which voxvulgi_calendar names voxvulgi_sourcebook and voxvulgi_subjects names
    // voxvulgi_calendar (both close a cycle): both edges are found, while the allowed edge
    // voxvulgi_sourcebook -> voxvulgi_calendar raises nothing.
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let crates = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("wp0362_planted_{}_{nanos}", std::process::id())).join("crates");
    for (name, dir) in crate_dirs(&crates_dir()) {
        let to = crates.join(&name);
        fs::create_dir_all(&to).unwrap();
        let mut text = read(&dir.join("Cargo.toml"));
        if name == "voxvulgi_calendar" {
            text.push_str("voxvulgi_sourcebook = { path = \"../voxvulgi_sourcebook\" }\n");
        }
        if name == "voxvulgi_subjects" {
            text.push_str("voxvulgi_calendar = { path = \"../voxvulgi_calendar\" }\n");
        }
        fs::write(to.join("Cargo.toml"), text).unwrap();
    }
    assert!(read(&crates.join("voxvulgi_sourcebook").join("Cargo.toml")).contains("voxvulgi_calendar"), "the copy keeps sourcebook -> calendar");
    let problems = check_crate_set_and_dependencies(&crates);
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems.iter().any(|p| p.contains("voxvulgi_calendar [dependencies]")), "{problems:?}");
    assert!(problems.iter().any(|p| p.contains("voxvulgi_subjects [dependencies]")), "{problems:?}");
    assert!(!problems.iter().any(|p| p.contains("voxvulgi_sourcebook [dependencies]")), "{problems:?}");
}

#[test]
fn wp0362_crate_list_thirteen() {
    // D-2026-12-05-wp0362-mt02-split: exactly thirteen crates, voxvulgi_calendar_io among them with
    // voxvulgi_calendar's dependency set plus voxvulgi_calendar itself; only the host depends on it;
    // voxvulgi_calendar never names it; src at most 5,000 lines; planted refused edges
    // voxvulgi_calendar -> voxvulgi_calendar_io and voxvulgi_sourcebook -> voxvulgi_calendar_io are found.
    let names: Vec<String> = crate_dirs(&crates_dir()).into_iter().map(|(n, _)| n).collect();
    // WP-0363: 13 to 14 (voxvulgi_walks); WP-0367: 14 to 15 (voxvulgi_gates)
    assert_eq!(names.len(), 19, "{names:?}");
    assert!(names.iter().any(|n| n == "voxvulgi_calendar_io"), "{names:?}");
    let dir = crates_dir().join("voxvulgi_calendar_io");
    let manifest = sections(&read(&dir.join("Cargo.toml")));
    let package = manifest.get("package").cloned().unwrap_or_default();
    for required in ["version.workspace=true", "edition.workspace=true", "publish=false"] {
        assert!(package.iter().any(|l| l == required), "voxvulgi_calendar_io [package] lacks {required}");
    }
    assert!(!dir.join("build.rs").exists());
    assert!(!manifest.keys().any(|s| s == "features"));
    assert_eq!(manifest.keys().filter(|s| s.contains("dependencies")).count(), 1, "no dev or build dependencies");
    let mut deps = manifest.get("dependencies").cloned().unwrap_or_default();
    deps.sort();
    assert_eq!(
        deps,
        [
            r#"hex="0.4.3""#,
            r#"serde={version="1",features=["derive"]}"#,
            r#"serde_json="1""#,
            r#"sha2="0.10.9""#,
            r#"voxvulgi_adopt={path="../voxvulgi_adopt"}"#,
            r#"voxvulgi_annotations={path="../voxvulgi_annotations"}"#,
            r#"voxvulgi_calendar={path="../voxvulgi_calendar"}"#,
            r#"voxvulgi_handoff={path="../voxvulgi_handoff"}"#,
            r#"voxvulgi_kernel={path="../voxvulgi_kernel"}"#,
            r#"voxvulgi_subjects={path="../voxvulgi_subjects"}"#,
        ]
    );
    let mut dependents: Vec<String> = Vec::new();
    for (name, dir) in crate_dirs(&crates_dir()) {
        if name != "voxvulgi_calendar_io" && read(&dir.join("Cargo.toml")).contains("voxvulgi_calendar_io") {
            dependents.push(name);
        }
    }
    assert_eq!(dependents, ["voxvulgi_sourcebook_host"]);
    assert_none(check_crate_set_and_dependencies(&crates_dir()));
    let sizes = crate_sizes(&crates_dir());
    println!("size report: voxvulgi_calendar_io src {} lines", sizes.get("voxvulgi_calendar_io").copied().unwrap_or(0));
    assert!(sizes.get("voxvulgi_calendar_io").copied().unwrap_or(0) <= MAX_SRC_LINES);
    assert_none(check_crate_size(&crates_dir()));

    // A temp copy of the manifests inside the cargo target folder (left in place: tests delete
    // nothing) in which voxvulgi_calendar and voxvulgi_sourcebook name voxvulgi_calendar_io: both
    // edges are found.
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let crates = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("wp0362_io_planted_{}_{nanos}", std::process::id())).join("crates");
    for (name, dir) in crate_dirs(&crates_dir()) {
        let to = crates.join(&name);
        fs::create_dir_all(&to).unwrap();
        let mut text = read(&dir.join("Cargo.toml"));
        if name == "voxvulgi_calendar" || name == "voxvulgi_sourcebook" {
            text.push_str("voxvulgi_calendar_io = { path = \"../voxvulgi_calendar_io\" }\n");
        }
        fs::write(to.join("Cargo.toml"), text).unwrap();
    }
    let problems = check_crate_set_and_dependencies(&crates);
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems.iter().any(|p| p.contains("voxvulgi_calendar [dependencies]")), "{problems:?}");
    assert!(problems.iter().any(|p| p.contains("voxvulgi_sourcebook [dependencies]")), "{problems:?}");
}

#[test]
fn wp0363_crate_list_fourteen() {
    // WP-0363 A01, A03 (decisions crates and skeleton-first): exactly fourteen crates (WP-0367: fifteen),
    // voxvulgi_walks among them with the manifest of interface.crates; only the host depends on it;
    // it names no engine, journal, restore, sourcebook, adopt, calendar_io, HTTP client or chrono;
    // src at most 5,000 lines; planted refused edges voxvulgi_calendar -> voxvulgi_walks and
    // voxvulgi_subjects -> voxvulgi_walks are found.
    let names: Vec<String> = crate_dirs(&crates_dir()).into_iter().map(|(n, _)| n).collect();
    assert_eq!(names.len(), 19, "{names:?}");
    assert!(names.iter().any(|n| n == "voxvulgi_walks"), "{names:?}");
    let dir = crates_dir().join("voxvulgi_walks");
    let manifest = sections(&read(&dir.join("Cargo.toml")));
    let package = manifest.get("package").cloned().unwrap_or_default();
    for required in ["version.workspace=true", "edition.workspace=true", "publish=false"] {
        assert!(package.iter().any(|l| l == required), "voxvulgi_walks [package] lacks {required}");
    }
    assert!(!dir.join("build.rs").exists());
    assert!(!manifest.keys().any(|s| s == "features"));
    assert_eq!(manifest.keys().filter(|s| s.contains("dependencies")).count(), 1, "no dev or build dependencies");
    let mut deps = manifest.get("dependencies").cloned().unwrap_or_default();
    deps.sort();
    assert_eq!(
        deps,
        [
            r#"hex="0.4.3""#,
            r#"serde={version="1",features=["derive"]}"#,
            r#"serde_json="1""#,
            r#"sha2="0.10.9""#,
            r#"voxvulgi_annotations={path="../voxvulgi_annotations"}"#,
            r#"voxvulgi_calendar={path="../voxvulgi_calendar"}"#,
            r#"voxvulgi_kernel={path="../voxvulgi_kernel"}"#,
            r#"voxvulgi_subjects={path="../voxvulgi_subjects"}"#,
        ]
    );
    let forbidden = [engine().as_str(), "voxvulgi_journal", "voxvulgi_restore", "voxvulgi_sourcebook", "voxvulgi_adopt", "voxvulgi_calendar_io", "chrono", "reqwest", "hyper", "ureq", "curl"]
        .map(str::to_owned);
    for line in &deps {
        for name in &forbidden {
            assert!(!line.starts_with(name.as_str()), "voxvulgi_walks names {name}: {line}");
        }
    }
    let mut dependents: Vec<String> = Vec::new();
    for (name, dir) in crate_dirs(&crates_dir()) {
        if name != "voxvulgi_walks" && read(&dir.join("Cargo.toml")).contains("voxvulgi_walks") {
            dependents.push(name);
        }
    }
    // WP-0373 (VV-0373-TD-001): voxvulgi_toolbox reads a source's walks through it
    assert_eq!(dependents, ["voxvulgi_sourcebook_host", "voxvulgi_toolbox"]);
    assert_none(check_crate_set_and_dependencies(&crates_dir()));
    assert_eq!(MAX_HOST_SRC_LINES, 4_450, "VV-0367-TD-054: the host limit is 4,450");
    let sizes = crate_sizes(&crates_dir());
    println!("size report: voxvulgi_walks src {} lines", sizes.get("voxvulgi_walks").copied().unwrap_or(0));
    assert!(sizes.get("voxvulgi_walks").copied().unwrap_or(0) <= MAX_SRC_LINES);
    assert_none(check_crate_size(&crates_dir()));

    // A temp copy of the manifests inside the cargo target folder (left in place: tests delete
    // nothing) in which voxvulgi_calendar and voxvulgi_subjects name voxvulgi_walks: both edges
    // are found.
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let crates = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("wp0363_walks_planted_{}_{nanos}", std::process::id())).join("crates");
    for (name, dir) in crate_dirs(&crates_dir()) {
        let to = crates.join(&name);
        fs::create_dir_all(&to).unwrap();
        let mut text = read(&dir.join("Cargo.toml"));
        if name == "voxvulgi_calendar" || name == "voxvulgi_subjects" {
            text.push_str("voxvulgi_walks = { path = \"../voxvulgi_walks\" }\n");
        }
        fs::write(to.join("Cargo.toml"), text).unwrap();
    }
    let problems = check_crate_set_and_dependencies(&crates);
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems.iter().any(|p| p.contains("voxvulgi_calendar [dependencies]")), "{problems:?}");
    assert!(problems.iter().any(|p| p.contains("voxvulgi_subjects [dependencies]")), "{problems:?}");
}

// ---- WP-0367 (interface.crates.new_workspace_rules; decisions crates, asset-consumption, http-client; OD3) ----

const WP0373_PACING_REV: &str = "89b8d41a679ffa615db057b9fcdad4273fd1339d";
const WP0367_ASSET_REV: &str = "513b686eb6f03003688cc30e61a358c68b3ff967";
const WP0367_GATES_MAX_SRC_LINES: usize = 1_700;

/// The three lockfiles, relative to product/.
const WP0367_LOCKS: [&str; 3] = ["Cargo.lock", "engine/Cargo.lock", "desktop/src-tauri/Cargo.lock"];

/// No crate manifest but voxvulgi_gates names ureq; voxvulgi_gates' line is exactly `ureq=">=3.2.0,<3.3.0"` (R6).
fn check_only_gates_names_ureq(root: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    for (name, dir) in crate_dirs(root) {
        let manifest = sections(&read(&dir.join("Cargo.toml")));
        let lines: Vec<&String> = manifest.iter().filter(|(s, _)| s.contains("dependencies")).flat_map(|(_, l)| l).filter(|l| l.starts_with("ureq")).collect();
        if name == "voxvulgi_gates" {
            if lines != [r#"ureq=">=3.2.0,<3.3.0""#] {
                problems.push(format!("voxvulgi_gates names ureq as {lines:?}, expected exactly ureq=\">=3.2.0,<3.3.0\""));
            }
        } else if !lines.is_empty() {
            problems.push(format!("{name} names ureq ({lines:?}); only voxvulgi_gates may"));
        }
    }
    problems
}

/// The [[package]] blocks of a lockfile: (name, version, source).
fn lock_packages(text: &str) -> Vec<(String, String, String)> {
    let field = |block: &str, key: &str| {
        block.lines().find_map(|l| l.strip_prefix(&format!("{key} = \""))).map(|v| v.trim_end_matches('"').to_string()).unwrap_or_default()
    };
    text.split("[[package]]").skip(1).map(|b| (field(b, "name"), field(b, "version"), field(b, "source"))).collect()
}

/// Each lockfile holds exactly one [[package]] name = "ureq" with version = "3.2.0".
fn check_ureq_locks(locks: &[(&str, String)]) -> Vec<String> {
    let mut problems = Vec::new();
    for (label, text) in locks {
        let ureq: Vec<_> = lock_packages(text).into_iter().filter(|(n, _, _)| n == "ureq").collect();
        if ureq.len() != 1 || ureq[0].1 != "3.2.0" {
            problems.push(format!("{label} holds ureq {ureq:?}; exactly one 3.2.0 is required (re-prove the guard on any ureq change)"));
        }
    }
    problems
}

/// WP-0373 updates pacing independently of the original address guard.
fn check_asset_revisions(gates_manifest: &str, locks: &[(&str, String)]) -> Vec<String> {
    let mut problems = Vec::new();
    let manifest = sections(gates_manifest);
    let deps = manifest.get("dependencies").cloned().unwrap_or_default();
    for (name, version, url, rev) in [
        ("address_guard", "0.1.0", "https://github.com/Nuntissura/assets.git", WP0367_ASSET_REV),
        ("host_pacing_gate", "0.2.0", "https://handshake-portal.com/git/kk-292617b031e44c67b6c2164f464e9fd7/software-assets.git", WP0373_PACING_REV),
    ] {
        let expected = format!(r#"{name}={{git="{url}",rev="{rev}"}}"#);
        if !deps.contains(&expected) {
            problems.push(format!("voxvulgi_gates names an unexpected source for {name}"));
        }
        let source = format!("git+{url}?rev={rev}#{rev}");
        for (label, text) in locks {
            let found: Vec<_> = lock_packages(text).into_iter().filter(|(n, _, _)| n == name).collect();
            if found.len() != 1 || found[0].1 != version || found[0].2 != source {
                problems.push(format!("{label} holds {name} as {found:?}, expected {version} from {source}"));
            }
        }
    }
    problems
}

/// Fifteen crates (WP-0373: nineteen); voxvulgi_gates' dependencies are the contract's; only the host depends on it; it names no other
/// Sourcebook crate but the kernel, no engine and no other HTTP stack; src at most 1,700 lines.
fn check_gates_crate(root: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    let names: Vec<String> = crate_dirs(root).into_iter().map(|(n, _)| n).collect();
    if names.len() != 19 || !names.iter().any(|n| n == "voxvulgi_gates") {
        problems.push(format!("crates {names:?}: nineteen with voxvulgi_gates expected"));
    }
    let manifest = sections(&read(&root.join("voxvulgi_gates").join("Cargo.toml")));
    let mut deps = manifest.get("dependencies").cloned().unwrap_or_default();
    let mut want: Vec<String> = contract()["voxvulgi_gates"]["dependencies"].iter().map(|s| s.to_string()).collect();
    deps.sort();
    want.sort();
    if deps != want || manifest.keys().filter(|s| s.contains("dependencies")).count() != 1 {
        problems.push(format!("voxvulgi_gates [dependencies] is {deps:?}, the contract says {want:?} (and no other dependency section)"));
    }
    let forbidden = [
        engine(), "voxvulgi_journal".into(), "voxvulgi_restore".into(), "voxvulgi_sourcebook".into(), "voxvulgi_adopt".into(), "voxvulgi_calendar".into(),
        "voxvulgi_walks".into(), "voxvulgi_subjects".into(), "voxvulgi_annotations".into(), "voxvulgi_handoff".into(), "reqwest".into(), "hyper".into(),
        "curl".into(), "tokio".into(), "voxvulgi_toolbox".into(), "voxvulgi_budget".into(), "voxvulgi_pages".into(),
    ];
    for line in &deps {
        for name in &forbidden {
            if line.starts_with(name.as_str()) {
                problems.push(format!("voxvulgi_gates names {name}: {line}"));
            }
        }
    }
    for (name, dir) in crate_dirs(root) {
        if name != "voxvulgi_gates" && name != "voxvulgi_sourcebook_host" && read(&dir.join("Cargo.toml")).contains("voxvulgi_gates") {
            problems.push(format!("{name} depends on voxvulgi_gates; only the host may"));
        }
    }
    let lines = crate_sizes(root).get("voxvulgi_gates").copied().unwrap_or(0);
    if lines > WP0367_GATES_MAX_SRC_LINES {
        problems.push(format!("voxvulgi_gates src has {lines} lines (limit {WP0367_GATES_MAX_SRC_LINES})"));
    }
    problems
}

/// No manifest under product/ names fforager (OD3: Ferric_Forager is not touched or used).
fn check_no_ferric(product: &Path) -> Vec<String> {
    let skip = ["build_target", "target", "node_modules", ".git", "dist"];
    let mut problems = Vec::new();
    let mut stack = vec![product.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let (path, name) = (entry.path(), entry.file_name().to_string_lossy().into_owned());
            if path.is_dir() {
                if !skip.contains(&name.as_str()) {
                    stack.push(path);
                }
            } else if name == "Cargo.toml" && read(&path).to_ascii_lowercase().contains("fforager") {
                problems.push(format!("{} names fforager", path.display()));
            }
        }
    }
    problems
}

fn wp0367_product() -> PathBuf {
    crates_dir().parent().expect("product folder").to_path_buf()
}

fn wp0367_locks() -> Vec<(&'static str, String)> {
    WP0367_LOCKS.iter().map(|l| (*l, read(&wp0367_product().join(l)))).collect()
}

/// A temp copy of every crate manifest (left in place: tests delete nothing) after `plant` changed them.
fn wp0367_planted_manifests(label: &str, plant: impl Fn(&str, &mut String)) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let crates = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{label}_{}_{nanos}", std::process::id())).join("crates");
    for (name, dir) in crate_dirs(&crates_dir()) {
        let to = crates.join(&name);
        fs::create_dir_all(&to).unwrap();
        let mut text = read(&dir.join("Cargo.toml"));
        plant(&name, &mut text);
        fs::write(to.join("Cargo.toml"), text).unwrap();
    }
    crates
}

#[test]
fn wp0367_only_gates_names_ureq() {
    assert_none(check_only_gates_names_ureq(&crates_dir()));
    // planted: ureq in voxvulgi_walks' manifest copy, and a loosened gates line
    let crates = wp0367_planted_manifests("wp0367_ureq_planted", |name, text| {
        if name == "voxvulgi_walks" {
            text.push_str("ureq = \"3.2.0\"\n");
        }
        if name == "voxvulgi_gates" {
            *text = text.replace("ureq = \">=3.2.0, <3.3.0\"", "ureq = \"3\"");
        }
    });
    let problems = check_only_gates_names_ureq(&crates);
    assert!(problems.iter().any(|p| p.starts_with("voxvulgi_walks names ureq")), "{problems:?}");
    assert!(problems.iter().any(|p| p.starts_with("voxvulgi_gates names ureq as")), "{problems:?}");
    assert_eq!(problems.len(), 2, "{problems:?}");
}

#[test]
fn wp0367_ureq_pinned_in_every_lock() {
    let locks = wp0367_locks();
    assert!(locks.iter().all(|(_, text)| !text.is_empty()), "a lockfile is missing");
    assert_none(check_ureq_locks(&locks));
    // planted: one lockfile moved to another ureq, one holding two
    let mut planted = locks.clone();
    planted[1].1 = planted[1].1.replace("name = \"ureq\"\nversion = \"3.2.0\"", "name = \"ureq\"\nversion = \"3.5.2\"");
    planted[2].1.push_str("\n[[package]]\nname = \"ureq\"\nversion = \"2.12.1\"\n");
    let problems = check_ureq_locks(&planted);
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems[0].starts_with("engine/Cargo.lock") && problems[1].starts_with("desktop/src-tauri/Cargo.lock"), "{problems:?}");
}

#[test]
fn wp0367_crate_list_fifteen() {
    assert_none(check_gates_crate(&crates_dir()));
    assert_none(check_crate_set_and_dependencies(&crates_dir()));
    let sizes = crate_sizes(&crates_dir());
    println!("size report: voxvulgi_gates src {} lines (limit {WP0367_GATES_MAX_SRC_LINES})", sizes.get("voxvulgi_gates").copied().unwrap_or(0));
    // planted refused edges voxvulgi_adopt -> voxvulgi_gates and voxvulgi_gates -> voxvulgi_adopt
    let crates = wp0367_planted_manifests("wp0367_gates_planted", |name, text| {
        if name == "voxvulgi_adopt" {
            text.push_str("voxvulgi_gates = { path = \"../voxvulgi_gates\" }\n");
        }
        if name == "voxvulgi_gates" {
            text.push_str("voxvulgi_adopt = { path = \"../voxvulgi_adopt\" }\n");
        }
    });
    let problems = check_crate_set_and_dependencies(&crates);
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems.iter().any(|p| p.contains("voxvulgi_adopt [dependencies]")), "{problems:?}");
    assert!(problems.iter().any(|p| p.contains("voxvulgi_gates [dependencies]")), "{problems:?}");
    let problems = check_gates_crate(&crates);
    assert!(problems.iter().any(|p| p.starts_with("voxvulgi_adopt depends on voxvulgi_gates")), "{problems:?}");
    assert!(problems.iter().any(|p| p.starts_with("voxvulgi_gates names voxvulgi_adopt")), "{problems:?}");
}

#[test]
fn wp0367_asset_revisions_match() {
    let gates = read(&crates_dir().join("voxvulgi_gates").join("Cargo.toml"));
    let locks: Vec<(&str, String)> = wp0367_locks().into_iter().filter(|(l, _)| *l != "engine/Cargo.lock").collect();
    assert_none(check_asset_revisions(&gates, &locks));
    assert!(gates.contains(WP0367_ASSET_REV), "the manifest names the published revision");
    // the engine lockfile does not change: it holds neither asset
    let engine_lock = read(&wp0367_product().join("engine/Cargo.lock"));
    assert!(!engine_lock.contains("address_guard") && !engine_lock.contains("host_pacing_gate"));
    // Reject drift in either asset.
    let other = "1111111111111111111111111111111111111111";
    let split = gates.replacen(WP0373_PACING_REV, other, 1);
    assert!(check_asset_revisions(&split, &locks).iter().any(|p| p.starts_with("voxvulgi_gates names")));
    let mut moved = locks.clone();
    moved[0].1 = moved[0].1.replacen(WP0367_ASSET_REV, other, 2);
    let problems = check_asset_revisions(&gates, &moved);
    assert!(problems.iter().any(|p| p.starts_with("Cargo.lock holds")), "{problems:?}");
}

#[test]
fn wp0367_no_ferric_dependency() {
    assert_none(check_no_ferric(&wp0367_product()));
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("wp0367_ferric_planted_{}_{nanos}", std::process::id()));
    fs::create_dir_all(root.join("x")).unwrap();
    fs::write(root.join("x").join("Cargo.toml"), "[dependencies]\nfforager-net = { git = \"https://example.invalid/ferric.git\" }\n").unwrap();
    assert_eq!(check_no_ferric(&root).len(), 1);
}

// ---- WP-0373 (A01, VV-0373-TD-001): the agent toolbox crate ----

/// The toolbox's four crates (MT-03, "no single large crate"): each at most this many src lines, tests included.
const WP0373_TOOLBOX_MAX_SRC_LINES: usize = 2_000;
const WP0373_TOOLBOX_CRATES: [&str; 4] = ["voxvulgi_pictures", "voxvulgi_budget", "voxvulgi_pages", "voxvulgi_toolbox"];

/// Only the host calls the picture runner. Check all four toolbox crates for undeclared
/// dependencies, direct network or file access and the shared source size limit.
fn check_toolbox_crate(root: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    let names: Vec<String> = crate_dirs(root).into_iter().map(|(n, _)| n).collect();
    if names.len() != 19 || WP0373_TOOLBOX_CRATES.iter().any(|c| !names.iter().any(|n| n == c)) {
        problems.push(format!("crates {names:?}: nineteen with voxvulgi_budget, voxvulgi_pages and voxvulgi_toolbox expected"));
    }
    let sizes = crate_sizes(root);
    for own in WP0373_TOOLBOX_CRATES {
        let dir = root.join(own);
        let manifest = sections(&read(&dir.join("Cargo.toml")));
        let mut deps = manifest.get("dependencies").cloned().unwrap_or_default();
        let mut want: Vec<String> = contract()[own]["dependencies"].iter().map(|s| s.to_string()).collect();
        deps.sort();
        want.sort();
        if deps != want || manifest.keys().filter(|s| s.contains("dependencies")).count() != 1 {
            problems.push(format!("{own} [dependencies] is {deps:?}, the contract says {want:?} (and no other dependency section)"));
        }
        let forbidden = [
            engine(), "voxvulgi_journal".into(), "voxvulgi_restore".into(), "voxvulgi_sourcebook".into(), "voxvulgi_handoff".into(), "voxvulgi_gates".into(),
            "ureq".into(), "reqwest".into(), "hyper".into(), "curl".into(), "tokio".into(), "url".into(),
        ];
        for line in &deps {
            for name in &forbidden {
                if line.starts_with(name.as_str()) {
                    problems.push(format!("{own} names {name}: {line}"));
                }
            }
        }
        let mut files = Vec::new();
        rs_files(&dir.join("src"), &mut files);
        for file in files {
            let text = read(&file);
            for needle in ["std::net", "TcpStream", "UdpSocket", "process::Command", "ureq::", "std::fs"] {
                if text.contains(needle) {
                    problems.push(format!("{} uses {needle}", file.display()));
                }
            }
        }
        let lines = sizes.get(own).copied().unwrap_or(0);
        if lines > WP0373_TOOLBOX_MAX_SRC_LINES {
            problems.push(format!("{own} src has {lines} lines (limit {WP0373_TOOLBOX_MAX_SRC_LINES})"));
        }
    }
    // who may depend on which: the host on the toolbox, the toolbox on the pages, the two on the budget
    let may: [(&str, &[&str]); 4] = [
        ("voxvulgi_pictures", &["voxvulgi_sourcebook_host"]),
        ("voxvulgi_toolbox", &["voxvulgi_sourcebook_host", "voxvulgi_pictures"]),
        ("voxvulgi_pages", &["voxvulgi_toolbox", "voxvulgi_pictures"]),
        ("voxvulgi_budget", &["voxvulgi_pages", "voxvulgi_toolbox", "voxvulgi_pictures"]),
    ];
    for (name, dir) in crate_dirs(root) {
        let deps = sections(&read(&dir.join("Cargo.toml"))).get("dependencies").cloned().unwrap_or_default();
        for (own, users) in may {
            if name != own && !users.contains(&name.as_str()) && deps.iter().any(|line| line.starts_with(&format!("{own}="))) {
                problems.push(format!("{name} depends on {own}; only {} may", users.join(" and ")));
            }
        }
    }
    problems
}

#[test]
fn wp0373_crate_list_nineteen() {
    assert_none(check_toolbox_crate(&crates_dir()));
    assert_none(check_crate_set_and_dependencies(&crates_dir()));
    assert_none(check_only_host_names_engine(&crates_dir()));
    assert_none(check_only_gates_names_ureq(&crates_dir()));
    // the host limit is not raised for the toolbox, and every crate stays under its own
    assert_eq!(MAX_HOST_SRC_LINES, 4_450);
    assert_none(check_host_size(&crates_dir()));
    assert_none(check_crate_size(&crates_dir()));
    let sizes = crate_sizes(&crates_dir());
    for own in WP0373_TOOLBOX_CRATES {
        println!("size report: {own} src {} lines (limit {WP0373_TOOLBOX_MAX_SRC_LINES})", sizes.get(own).copied().unwrap_or(0));
    }
    println!("size report: voxvulgi_sourcebook_host src {} lines (limit {MAX_HOST_SRC_LINES})", sizes.get("voxvulgi_sourcebook_host").copied().unwrap_or(0));
    assert_eq!(WP0373_TOOLBOX_MAX_SRC_LINES, 2_000);
    // planted refused edges: voxvulgi_subjects -> voxvulgi_toolbox, voxvulgi_toolbox -> voxvulgi_gates,
    // voxvulgi_sourcebook_host -> voxvulgi_pages, voxvulgi_walks -> voxvulgi_budget, voxvulgi_pages -> voxvulgi_gates
    let crates = wp0367_planted_manifests("wp0373_toolbox_planted", |name, text| {
        // into [dependencies] itself (the host's manifest ends with its dev-dependencies)
        let mut edge = |to: &str| *text = text.replacen("[dependencies]", &format!("[dependencies]\n{to} = {{ path = \"../{to}\" }}"), 1);
        match name {
            "voxvulgi_subjects" => edge("voxvulgi_toolbox"),
            "voxvulgi_toolbox" | "voxvulgi_pages" => edge("voxvulgi_gates"),
            "voxvulgi_sourcebook_host" => edge("voxvulgi_pages"),
            "voxvulgi_walks" => edge("voxvulgi_budget"),
            _ => {}
        }
    });
    let problems = check_crate_set_and_dependencies(&crates);
    assert_eq!(problems.len(), 5, "{problems:?}");
    for name in ["voxvulgi_subjects", "voxvulgi_toolbox", "voxvulgi_pages", "voxvulgi_sourcebook_host", "voxvulgi_walks"] {
        assert!(problems.iter().any(|p| p.contains(&format!("{name} [dependencies]"))), "{name}: {problems:?}");
    }
    let problems = check_toolbox_crate(&crates);
    for found in ["voxvulgi_subjects depends on voxvulgi_toolbox; only voxvulgi_sourcebook_host and voxvulgi_pictures may", "voxvulgi_toolbox names voxvulgi_gates", "voxvulgi_pages names voxvulgi_gates",
        "voxvulgi_sourcebook_host depends on voxvulgi_pages; only voxvulgi_toolbox and voxvulgi_pictures may", "voxvulgi_walks depends on voxvulgi_budget; only voxvulgi_pages and voxvulgi_toolbox and voxvulgi_pictures may"] {
        assert!(problems.iter().any(|p| p.starts_with(found)), "{found}: {problems:?}");
    }
    let gates = check_gates_crate(&crates);
    assert!(gates.iter().any(|p| p.starts_with("voxvulgi_toolbox depends on voxvulgi_gates")) && gates.iter().any(|p| p.starts_with("voxvulgi_pages depends on voxvulgi_gates")), "the gates rule finds the edges too");
}

/// WP-0373: the toolbox clock is fixed only by tests. `with_now` (`voxvulgi_budget::clock`, also named
/// `voxvulgi_toolbox::clock`) is named in no `src` of a crate under `crates`, of the engine or of the desktop shell,
/// but for its own definition in voxvulgi_budget's clock.rs (once before that file's tests) and the test modules of
/// the toolbox's three crates (clock.rs after `#[cfg(test)]`, each crate's tests.rs).
fn check_toolbox_clock(sources: &[(String, PathBuf)]) -> Vec<String> {
    let mut problems = Vec::new();
    for (name, src) in sources {
        let mut files = Vec::new();
        rs_files(src, &mut files);
        for file in files {
            let text = read(&file);
            let leaf = file.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            let named = text.matches("with_now").count();
            let allowed = match (name.as_str(), leaf.as_str()) {
                ("voxvulgi_toolbox" | "voxvulgi_pages" | "voxvulgi_budget", "tests.rs") => named,
                ("voxvulgi_budget", "clock.rs") => {
                    let code = text.split("#[cfg(test)]").next().unwrap_or_default();
                    if code.matches("with_now").count() != 1 || !code.contains("pub fn with_now<") {
                        problems.push(format!("{}: outside its tests clock.rs names with_now only where it defines it", file.display()));
                    }
                    named
                }
                _ => 0,
            };
            if named > allowed {
                problems.push(format!("{} names with_now: only the toolbox's tests fix its clock", file.display()));
            }
        }
    }
    problems
}

#[test]
fn wp0373_toolbox_clock_is_fixed_only_by_tests() {
    let product = crates_dir().parent().expect("product folder").to_path_buf();
    let mut sources: Vec<(String, PathBuf)> = crate_dirs(&crates_dir()).into_iter().map(|(name, dir)| (name, dir.join("src"))).collect();
    sources.push(("engine".into(), product.join("engine").join("src")));
    sources.push(("src-tauri".into(), product.join("desktop").join("src-tauri").join("src")));
    for (name, src) in &sources {
        assert!(src.is_dir(), "{name}: {} is a source folder", src.display());
    }
    assert!(sources.len() >= 20 && sources.iter().any(|(n, _)| n == "voxvulgi_sourcebook_host"));
    assert_none(check_toolbox_clock(&sources));
    assert!(read(&crates_dir().join("voxvulgi_budget").join("src").join("clock.rs")).contains("pub fn with_now<"), "the clock is still there");
    assert!(read(&crates_dir().join("voxvulgi_toolbox").join("src").join("lib.rs")).contains("pub use voxvulgi_budget::clock;"), "and the toolbox still names it");
    // planted: a caller in the host's src, one in the toolbox outside its tests, and one in clock.rs before its tests
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("wp0373_clock_planted_{}_{nanos}", std::process::id()));
    let call = "pub fn late() -> i64 {\n    voxvulgi_toolbox::clock::with_now(1, voxvulgi_toolbox::clock::now_ms)\n}\n";
    let plant = |name: &str, leaf: &str, text: &str| {
        let src = root.join(name).join("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join(leaf), text).unwrap();
        (name.to_owned(), src)
    };
    let clock = read(&crates_dir().join("voxvulgi_budget").join("src").join("clock.rs"));
    let planted = vec![
        plant("voxvulgi_sourcebook_host", "registry.rs", call),
        plant("voxvulgi_toolbox", "add.rs", call),
        plant("voxvulgi_toolbox", "tests.rs", call),
        plant("voxvulgi_pages", "page.rs", call),
        plant("voxvulgi_pages", "tests.rs", call),
        plant("voxvulgi_budget", "tests.rs", call),
        plant("voxvulgi_budget", "clock.rs", &clock.replacen("#[cfg(test)]", "pub fn late() -> i64 {\n    with_now(1, now_ms)\n}\n\n#[cfg(test)]", 1)),
    ];
    let mut unique = planted.clone();
    unique.dedup();
    let problems = check_toolbox_clock(&unique);
    assert_eq!(problems.len(), 4, "{problems:?}");
    assert!(problems.iter().any(|p| p.contains("voxvulgi_sourcebook_host") && p.contains("registry.rs")), "{problems:?}");
    assert!(problems.iter().any(|p| p.contains("add.rs")) && problems.iter().any(|p| p.contains("page.rs")) && problems.iter().any(|p| p.contains("clock.rs names with_now only where")), "{problems:?}");
}
