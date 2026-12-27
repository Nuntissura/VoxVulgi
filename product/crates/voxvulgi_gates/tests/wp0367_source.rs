//! WP-0367 source tests (decisions crates, client-name, fixes F4, trigger, limits; A24, A45): no cookie, arbitrary credential
//! or Referer header anywhere in the crate, no engine name, the only ureq user, and the exact descriptor, schema and
//! limits of the contract's interface block.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
use voxvulgi_gates::{FetchConfig, Fetcher, DESCRIPTORS, GATE_SCHEMA};
use voxvulgi_kernel::{Effect, StoreError, StorePort};

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The crate's src files with line comments removed.
fn code() -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let mut dirs = vec![crate_dir().join("src")];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            if entry.path().is_dir() {
                dirs.push(entry.path());
                continue;
            }
            let text = fs::read_to_string(entry.path()).unwrap();
            let code: String = text.lines().map(|l| l.split("//").next().unwrap_or("")).collect::<Vec<_>>().join("\n");
            out.push((entry.path(), code));
        }
    }
    assert!(out.len() >= 12, "{out:?}");
    out
}

#[test]
fn wp0367_source_no_cookie_no_engine_only_ureq_user() {
    for (path, code) in code() {
        let mut lower = code.to_ascii_lowercase();
        if path.ends_with("fetcher/search.rs") {
            for allowed in [r#".header("x-naver-client-id", id.as_str())"#, r#".header("x-naver-client-secret", secret.as_str())"#, r#".header("x-subscription-token", token.as_str())"#] {
                assert_eq!(lower.matches(allowed).count(), 1);
                lower = lower.replace(allowed, "");
            }
        }
        for never in ["cookie", "authorization", "referer", ".header(", "set_header", "voxvulgi_engine", "remove_file", "remove_dir", "delete "] {
            assert!(!lower.contains(never), "{} names {never}", path.display());
        }
    }
    let manifest = fs::read_to_string(crate_dir().join("Cargo.toml")).unwrap();
    assert!(!manifest.contains("voxvulgi_engine") && !manifest.contains("cookies") && !manifest.contains("[features]"), "{manifest}");
    assert!(manifest.lines().any(|l| l == "ureq = \">=3.2.0, <3.3.0\""), "ureq with its default features only");
    // the only workspace crate naming ureq
    let crates = crate_dir().parent().unwrap().to_path_buf();
    for entry in fs::read_dir(&crates).unwrap().flatten() {
        let text = fs::read_to_string(entry.path().join("Cargo.toml")).unwrap_or_default();
        let names = text.lines().any(|l| l.trim_start().starts_with("ureq"));
        assert_eq!(names, entry.file_name() == "voxvulgi_gates", "{}", entry.path().display());
    }
}

struct NoStore;

impl StorePort for NoStore {
    fn read(&self, _: &str, _: Value) -> Result<Vec<Value>, StoreError> {
        Ok(vec![Value::Array(vec![])])
    }
    fn commit(&self, _: &str, _: Value) -> Result<Vec<Value>, StoreError> {
        Ok(vec![])
    }
    fn define(&self, _: &[&str]) -> Result<(), StoreError> {
        Ok(())
    }
    fn with_engine_write_lock(&self, work: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError> {
        work()
    }
}

#[test]
fn wp0367_source_descriptor_schema_and_limits() {
    assert_eq!(DESCRIPTORS.len(), 1);
    let d = DESCRIPTORS[0];
    assert_eq!((d.name, d.effect, d.max_input_bytes), ("sourcebook.fetch.start", Effect::Write, 4_096));
    assert_eq!(d.summary, "Starts one Sourcebook fetch of a source now (isolated test profiles with fixture hosts only in this version).");
    assert_eq!(
        GATE_SCHEMA,
        ["DEFINE TABLE IF NOT EXISTS sb_host TYPE NORMAL SCHEMALESS PERMISSIONS NONE;", "DEFINE TABLE IF NOT EXISTS sb_image_source TYPE NORMAL SCHEMALESS PERMISSIONS NONE;"]
    );
    for statement in GATE_SCHEMA {
        assert!(voxvulgi_kernel::schema::is_additive(statement), "{statement}");
    }
    let config = FetchConfig {
        app_version: "0.2.1".into(),
        fixture_origins: vec!["127.0.0.1:5001".parse().unwrap(), "127.0.0.1:5002".parse().unwrap()],
        data_root: PathBuf::from("data_root"),
        db_root: PathBuf::from("db_root"),
        free_bytes: Arc::new(|_: &Path| None),
    };
    let info = Fetcher::new(config.clone(), Arc::new(NoStore), Arc::new(|_: &str, _: Value| {})).unwrap().info();
    assert_eq!(info["live"], false);
    assert_eq!(info["client_name"], "VoxVulgi/0.2.1 (personal archive)");
    assert_eq!(info["fixture_origins"], serde_json::json!(["http://127.0.0.1:5001/", "http://127.0.0.1:5002/"]));
    // the limits equal interface.limits of the contract
    let contract_path = crate_dir().join("../../../governance/workflow/work_packets/WP-0367_SOURCEBOOK_CAPTURE_v1.json");
    let mut contract: Value = serde_json::from_str(&fs::read_to_string(&contract_path).unwrap()).unwrap();
    // WP-0373 replaces only these two defaults.
    contract["interface"]["limits"]["pace_per_host"] = "one Sourcebook request in flight; default page gap 2 s, picture 1 s; per-site gaps double on refusal up to 120 s; jitter 0 to 25 % added".into();
    contract["interface"]["limits"]["wait_after_refusal"] = "429 and 503 default 10 min, 403 and challenges 1 h; doubling to 1 day; Retry-After wins, clamped 1 s to 7 days".into();
    assert_eq!(info["limits"], contract["interface"]["limits"]);
    // a Fetcher refuses a bad origin list; an installed profile has none and still builds
    let mut bad = config.clone();
    bad.fixture_origins = vec!["127.0.0.2:5001".parse().unwrap()];
    assert!(Fetcher::new(bad, Arc::new(NoStore), Arc::new(|_: &str, _: Value| {})).is_err());
    let mut none = config;
    none.fixture_origins.clear();
    assert!(Fetcher::new(none, Arc::new(NoStore), Arc::new(|_: &str, _: Value| {})).is_ok());
}
