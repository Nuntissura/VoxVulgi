//! WP-0361 MT-03 test store (lead decision mt03-budget-uuid): the pinned SurrealDB 4.0.1 server
//! started by the test on 127.0.0.1 in memory (the host harness's pattern, std only) and a
//! `StorePort` over its RPC (commits wrapped in one transaction as the engine's port does). The
//! server the test started is stopped when the store drops; nothing is deleted. Also included by
//! voxvulgi_restore's tests through `#[path]`.
#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use voxvulgi_kernel::{StoreError, StorePort};

pub fn pinned_server() -> PathBuf {
    std::env::var_os("VOXVULGI_SURREALDB_EXE").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../desktop/src-tauri/runtime/surrealdb/surreal.exe"),
        PathBuf::from,
    )
}

fn post(port: u16, path: &str, token: Option<&str>, body: &str) -> Option<Value> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(300))).ok()?;
    let mut head = format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
    if let Some(token) = token {
        head.push_str(&format!("Authorization: Bearer {token}\r\nSurreal-NS: t\r\nSurreal-DB: d\r\n"));
    }
    stream.write_all(format!("{head}\r\n{body}").as_bytes()).ok()?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response).ok()?;
    let text = String::from_utf8_lossy(&response);
    let (headers, mut rest) = text.split_once("\r\n\r\n")?;
    if !headers.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        return serde_json::from_str(rest).ok();
    }
    let mut body = String::new();
    while let Some((size, tail)) = rest.split_once("\r\n") {
        let size = usize::from_str_radix(size.trim(), 16).ok()?;
        if size == 0 || tail.len() < size {
            break;
        }
        body.push_str(&tail[..size]);
        rest = tail[size..].trim_start_matches("\r\n");
    }
    serde_json::from_str(&body).ok()
}

/// The pinned server in memory with namespace `t` and database `d`.
pub struct Store {
    child: std::process::Child,
    port: u16,
    token: String,
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Store {
    pub fn start() -> Store {
        use std::os::windows::process::CommandExt;
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let cwd = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
        let child = std::process::Command::new(pinned_server())
            .args(["start", "--user", "root", "--pass", "root", "--bind", &format!("127.0.0.1:{port}"), "memory"])
            .current_dir(cwd).creation_flags(0x0800_0000 | 0x0000_4000)
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
            .spawn().expect("the pinned surreal.exe starts");
        let deadline = Instant::now() + Duration::from_secs(120);
        let token = loop {
            if let Some(token) = post(port, "/signin", None, r#"{"user":"root","pass":"root"}"#).and_then(|a| a["token"].as_str().map(str::to_owned)) {
                break token;
            }
            assert!(Instant::now() < deadline, "the pinned server did not answer");
            std::thread::sleep(Duration::from_millis(100));
        };
        let store = Store { child, port, token };
        store.rpc("DEFINE NAMESPACE IF NOT EXISTS t; USE NS t; DEFINE DATABASE IF NOT EXISTS d;", json!({})).expect("namespace");
        // 4.0.1 refuses a read of a table that is not defined: the engine's and Sourcebook's tables.
        for table in ["library_item", "library_item_tag", "tag", "sb_item", "sb_note", "library_download_lineage", "media_source_identity",
            "media_source_membership", "media_provider_metadata", "provider_subscription_item"] {
            store.rpc(&format!("DEFINE TABLE IF NOT EXISTS {table} SCHEMALESS;"), json!({})).expect("table");
        }
        for statement in voxvulgi_subjects::SUBJECT_SCHEMA {
            store.rpc(statement, json!({})).expect("subject schema");
        }
        store
    }

    fn rpc(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        let body = json!({"id": 1, "method": "query", "params": [sql, params]}).to_string();
        let mut answer = post(self.port, "/rpc", Some(&self.token), &body).ok_or_else(|| StoreError::Unavailable("no answer".into()))?;
        if !answer["result"].is_array() {
            return Err(StoreError::Refused(format!("{answer}")));
        }
        let results = answer["result"].as_array_mut().expect("an array");
        if let Some(failed) = results.iter().find(|r| r["status"] != "OK") {
            return Err(StoreError::Refused(format!("{sql}: {}", failed["result"])));
        }
        Ok(results.iter_mut().map(|r| r["result"].take()).collect())
    }

    pub fn sql(&self, sql: &str, params: Value) -> Vec<Value> {
        self.rpc(sql, params).unwrap_or_else(|e| panic!("{e:?}"))
    }

    /// Rows into `table` (each with its record key as `id`), 2,000 per statement.
    pub fn insert(&self, table: &str, rows: &[Value]) {
        for chunk in rows.chunks(2_000) {
            self.sql(&format!("INSERT INTO {table} $rows RETURN NONE;"), json!({"rows": chunk}));
        }
    }

    /// A library_item row keyed by the UUID value (as the engine and a migration make them; over the
    /// RPC a UUID-shaped param arrives as a uuid) or, with `uuid_key` false, by the id's text.
    pub fn lib(&self, id: &str, created_at_ms: i64, path: &str, uuid_key: bool) {
        let key = Self::form(uuid_key);
        self.sql(&format!("CREATE type::record('library_item', {key}) CONTENT {{vv_id: {key}, created_at_ms: $c, media_path: $p, file_status: 'available', title: <string>$id}} RETURN NONE;"),
            json!({"id": id, "c": created_at_ms, "p": path}));
    }

    /// The SurrealQL of `$id` as a uuid value or as text.
    pub fn form(uuid: bool) -> &'static str {
        if uuid { "<uuid>$id" } else { "<string>$id" }
    }
}

impl StorePort for Store {
    fn read(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        self.rpc(sql, params)
    }
    fn commit(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        let mut results = self.rpc(&format!("BEGIN TRANSACTION; {} COMMIT TRANSACTION;", sql.trim()), params)?;
        results.pop();
        results.remove(0);
        Ok(results)
    }
    fn define(&self, statements: &[&str]) -> Result<(), StoreError> {
        statements.iter().try_for_each(|s| self.rpc(s, json!({})).map(|_| ()))
    }
    fn with_engine_write_lock(&self, work: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError> {
        work()
    }
}

