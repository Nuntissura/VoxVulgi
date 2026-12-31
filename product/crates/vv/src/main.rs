//! vv: standalone rebuild of a Sourcebook safety copy (WP-0364, VV-0364-TD-027).
//!
//! No engine, no store, no network, no other process: it reads a safety-copy folder (a primary, a
//! mirror or any copy) with the journal crate's read-only reader and item fold, and writes at most
//! one file, `<head SHA>.jsonl`, never inside the source folder and never over another file.
//!
//! ```text
//! vv verify <folder>
//! vv rebuild <folder> --out <folder> [--allow-partial]
//! vv show <folder> (--hash <hex> | --service <s> --media-id <id> | --item-id <id>)
//! ```
//! Exit codes: 0 intact (or done), 2 the copy is damaged, 1 usage or read error (`show`: also no
//! item found). Run it from `product/` with `cargo run --offline -p vv -- verify <folder>`.
//! WP-0361: the facts file and `show` carry subjects, members, sources, source links and books;
//! `verify` counts the subject kinds and the lines of an unknown kind (`unknown_kind_lines`).
//! WP-0365: the facts file carries batches and captures; `verify` counts them; `show --hash` also
//! prints the captures of that picture and their batches.
//! WP-0362: the facts file and `verify` carry the eight calendar kinds; `show` also prints the
//! item's placements and the events they name. vv never opens an old job, the notes or the store.

mod agent;
mod client;
mod facts;

use facts::{read_facts, Facts};
use serde_json::{json, Value};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "usage:\n  vv verify <folder>\n  vv rebuild <folder> --out <folder> [--allow-partial]\n  vv show <folder> (--hash <hex> | --service <s> --media-id <id> | --item-id <id>)\n  vv sourcebook start --person <name-or-id> [--group <name-or-id>] [--title <task>] [--root <dir>] [--seat <name>]\n    For commissioned public research, start or resume first. Follow the saved brief from public predebut through today and separately record announced future appearances. Revisit dates in multiple languages.\n  vv doctor [--root <dir>] [--seat <name>]\n  vv sourcebook status [--for operator] [--root <dir>] [--seat <name>]\n  vv sourcebook lookup <source|subject|event|picture> <key>... [--service <s> --url <u>] [--subject <id>] [--from <YYYY-MM-DD>] [--to <YYYY-MM-DD>] [--limit <n>] [--cursor <c>] [--root <dir>] [--seat <name>]\n  vv sourcebook help\n  vv sourcebook sources [--subject <id>] [--limit <n>] [--cursor <c>] [--root <dir>] [--seat <name>]\n  vv sourcebook sites [--limit <n>] [--cursor <c>] [--site <key>] [--include-hints] [--root <dir>] [--seat <name>]\n  vv sourcebook library-videos --input <JSON object> [--root <dir>] [--seat <name>]\n  vv sourcebook extract-frames --input <JSON object> [--root <dir>] [--seat <name>]\n  vv sourcebook task-list --input <JSON object> [--root <dir>] [--seat <name>]\n  vv sourcebook task-save --input <JSON object> [--operation-id <UUID v4>] [--root <dir>] [--seat <name>]\n  vv sourcebook task-next --input <JSON object> [--root <dir>] [--seat <name>]\n  vv sourcebook task-answer --input <JSON object> [--root <dir>] [--seat <name>]\n  vv sourcebook job-amend --input <JSON object> [--root <dir>] [--seat <name>]\n  vv sourcebook job-resume --input <JSON object> [--root <dir>] [--seat <name>]\n  vv sourcebook job-file --input <JSON object> [--root <dir>] [--seat <name>]\n  vv sourcebook site-finding --input <JSON object> [--root <dir>] [--seat <name>]\n  vv sourcebook site-pace --site <key> --page-gap-ms <ms> --picture-gap-ms <ms> [--slow-down-ms <ms>] [--blocked-ms <ms>] [--root <dir>] [--seat <name>]\n  vv sourcebook add-source --subject <id> --kind <account|site|page|video> --link <url> [--note <text>] [--root <dir>] [--seat <name>]\n  vv sourcebook read-page --url <u> [--subject <id>] [--event <id>] [--branch <id>] [--max-age <seconds>] [--cache-only] [--root <dir>] [--seat <name>]";

fn print(value: &Value) {
    println!("{}", serde_json::to_string(value).unwrap_or_else(|_| "{}".into()));
}

fn fail(message: &str) -> ExitCode {
    eprintln!("vv: {message}");
    ExitCode::from(1)
}

fn usage(message: &str) -> ExitCode {
    eprintln!("vv: {message}\n{USAGE}");
    ExitCode::from(1)
}

struct Args {
    command: String,
    folder: PathBuf,
    options: Vec<(String, Option<String>)>,
}

fn parse(raw: Vec<String>) -> Result<Args, String> {
    let mut raw = raw.into_iter();
    let command = raw.next().ok_or("no command")?;
    let folder = PathBuf::from(raw.next().ok_or("no folder")?);
    let mut options = Vec::new();
    while let Some(flag) = raw.next() {
        match flag.as_str() {
            "--allow-partial" => options.push((flag, None)),
            "--out" | "--hash" | "--service" | "--media-id" | "--item-id" => {
                let value = raw.next().ok_or_else(|| format!("{flag} needs a value"))?;
                options.push((flag, Some(value)));
            }
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok(Args { command, folder, options })
}

impl Args {
    fn get(&self, flag: &str) -> Option<&str> {
        self.options.iter().find(|(f, _)| f == flag).and_then(|(_, v)| v.as_deref())
    }
    fn has(&self, flag: &str) -> bool {
        self.options.iter().any(|(f, _)| f == flag)
    }
    fn only(&self, allowed: &[&str]) -> Result<(), String> {
        match self.options.iter().find(|(f, _)| !allowed.contains(&f.as_str())) {
            Some((f, _)) => Err(format!("{f} does not apply to {}", self.command)),
            None => Ok(()),
        }
    }
}

fn summary_value(facts: &Facts) -> Value {
    let s = &facts.summary;
    json!({
        "segments": s.segments,
        "bytes": s.bytes,
        "lines": s.lines,
        "last_good_seq": s.last_good_seq,
        "head_sha": s.head_sha,
        "damage": s.damage,
        "torn_tail": s.torn_tail,
        "bound_store_id": s.bound_store_id,
        "lines_per_kind": s.lines_per_kind,
        "facts_per_kind": facts.facts_per_kind(),
        "items": facts.items.len(),
        "tags": facts.tags.len(),
        "subjects": facts.subjects.subjects.len(),
        "batches": facts.adopt.batches.len(),
        "captures": facts.adopt.captures.len(),
        "events": facts.calendar.events.len(),
        "placements": facts.calendar.placements.len(),
        "attachments": facts.calendar.attachments.len(),
        "unknown_kind_lines": facts.unknown_kind_lines,
    })
}

fn verify(args: &Args) -> ExitCode {
    if let Err(e) = args.only(&[]) {
        return usage(&e);
    }
    match read_facts(&args.folder) {
        Ok(facts) => {
            print(&summary_value(&facts));
            if facts.summary.damage.is_some() { ExitCode::from(2) } else { ExitCode::SUCCESS }
        }
        Err(e) => fail(&format!("the safety copy cannot be read: {e}")),
    }
}

/// `inner` is `outer` or inside it (both resolved).
fn within(inner: &Path, outer: &Path) -> bool {
    inner.starts_with(outer)
}

fn rebuild(args: &Args) -> ExitCode {
    if let Err(e) = args.only(&["--out", "--allow-partial"]) {
        return usage(&e);
    }
    let Some(out) = args.get("--out") else { return usage("rebuild needs --out <folder>") };
    let (Ok(source), Ok(out)) = (fs::canonicalize(&args.folder), fs::canonicalize(out)) else {
        return fail("the safety-copy folder and the --out folder must both exist");
    };
    if !out.is_dir() {
        return fail("--out must be a folder");
    }
    if within(&out, &source) {
        return fail("--out must not be the safety-copy folder or inside it; vv never writes into a safety copy");
    }
    let facts = match read_facts(&source) {
        Ok(f) => f,
        Err(e) => return fail(&format!("the safety copy cannot be read: {e}")),
    };
    if let Some(damage) = &facts.summary.damage {
        if !args.has("--allow-partial") {
            print(&json!({"result": "damaged", "damage": damage, "last_good_seq": facts.summary.last_good_seq}));
            eprintln!("vv: the safety copy is damaged; nothing was written (use --allow-partial for the lines before the damage)");
            return ExitCode::from(2);
        }
    }
    let bytes = match facts.file_bytes() {
        Ok(b) => b,
        Err(e) => return fail(&format!("the facts cannot be encoded: {e}")),
    };
    let name = format!("{}.jsonl", facts.summary.head_sha);
    let path = out.join(&name);
    let report = |result: &str| {
        json!({
            "result": result,
            "file": name,
            "head_sha": facts.summary.head_sha,
            "last_seq": facts.summary.last_good_seq,
            "partial": facts.summary.damage.is_some(),
            "items": facts.items.len(),
            "facts_per_kind": facts.facts_per_kind(),
        })
    };
    match OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(mut file) => {
            if let Err(e) = file.write_all(&bytes).and_then(|_| file.sync_all()) {
                return fail(&format!("{name} could not be written: {e}"));
            }
            print(&report("written"));
            ExitCode::SUCCESS
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => match fs::read(&path) {
            Ok(existing) if existing == bytes => {
                print(&report("already there"));
                ExitCode::SUCCESS
            }
            _ => fail(&format!("{name} already exists in --out with other content; it is left as it is")),
        },
        Err(e) => fail(&format!("{name} could not be created: {e}")),
    }
}

fn show(args: &Args) -> ExitCode {
    if let Err(e) = args.only(&["--hash", "--service", "--media-id", "--item-id"]) {
        return usage(&e);
    }
    let (hash, service, media_id, item_id) = (args.get("--hash"), args.get("--service"), args.get("--media-id"), args.get("--item-id"));
    let by_source = service.is_some() || media_id.is_some();
    let ways = [hash.is_some(), by_source, item_id.is_some()].iter().filter(|w| **w).count();
    if ways != 1 || by_source && (service.is_none() || media_id.is_none()) {
        return usage("show needs exactly one of --hash, --service with --media-id, or --item-id");
    }
    let facts = match read_facts(&args.folder) {
        Ok(f) => f,
        Err(e) => return fail(&format!("the safety copy cannot be read: {e}")),
    };
    let found: Vec<Value> = facts
        .items
        .values()
        .filter(|f| {
            let id = &f.identity;
            match (hash, item_id) {
                (Some(h), _) => id.hash.as_deref() == Some(&h.to_ascii_lowercase()),
                (_, Some(i)) => id.item_id == i,
                _ => id.service.as_deref() == service && id.media_id.as_deref() == media_id,
            }
        })
        .map(|f| facts.item_value(f))
        .collect();
    let none = found.is_empty();
    // WP-0360: each item prints its links; the definitions of the tags they name come along.
    let named: std::collections::BTreeSet<&str> = found.iter().filter_map(|i| i.get("links")).filter_map(Value::as_object).flat_map(|l| l.keys().map(String::as_str)).collect();
    let tags: Vec<Value> = facts.tags_value().as_array().into_iter().flatten().filter(|t| t["tag_id"].as_str().is_some_and(|id| named.contains(id))).cloned().collect();
    let mut answer = json!({"items": found, "damage": facts.summary.damage, "last_good_seq": facts.summary.last_good_seq});
    if !tags.is_empty() {
        answer["tags"] = Value::Array(tags);
    }
    // WP-0361: each item prints its books; the subjects they name come along.
    let in_books: std::collections::BTreeSet<&str> = found.iter().filter_map(|i| i.get("books")).filter_map(Value::as_object).flat_map(|b| b.keys().map(String::as_str)).collect();
    let subjects: Vec<Value> = facts
        .subject_lists()
        .into_iter()
        .filter(|(name, _)| *name == "subjects")
        .flat_map(|(_, list)| list.as_array().cloned().unwrap_or_default())
        .filter(|s| s["subject_id"].as_str().is_some_and(|id| in_books.contains(id)))
        .collect();
    if !subjects.is_empty() {
        answer["subjects"] = Value::Array(subjects);
    }
    // WP-0365: a picture's captures by its scrape id, and the batches they name.
    let captures = hash.map(|h| facts.capture_values(Some(h))).unwrap_or_default();
    if !captures.is_empty() {
        let named: std::collections::BTreeSet<&str> = captures.iter().filter_map(|c| c["capture"]["batch_id"].as_str()).collect();
        let batches: Vec<Value> = facts.batches_value().as_array().into_iter().flatten().filter(|b| b["batch_id"].as_str().is_some_and(|id| named.contains(id))).cloned().collect();
        answer["captures"] = Value::Array(captures.clone());
        answer["batches"] = Value::Array(batches);
    }
    // WP-0362: the placements of the found items (or of the --item-id) and the events they name.
    let ids: std::collections::BTreeSet<String> = found.iter().filter_map(|i| i["identity"]["item_id"].as_str().map(str::to_owned)).chain(item_id.map(str::to_owned)).collect();
    let (_, lines) = facts.calendar_lists();
    let placements: Vec<Value> = lines.into_iter().filter(|l| l["placement"]["item_id"].as_str().is_some_and(|i| ids.contains(i))).collect();
    if !placements.is_empty() {
        let named: std::collections::BTreeSet<&str> = placements.iter().filter_map(|p| p["placement"]["event_id"].as_str()).collect();
        let events: Vec<Value> = facts.calendar.events.values().filter(|e| named.contains(e.event_id.as_str())).map(|e| json!({"event_id": e.event_id, "def": e.def.as_ref().map(|v| v.after.clone())})).collect();
        answer["placements"] = Value::Array(placements.clone());
        answer["events"] = Value::Array(events);
    }
    let none = none && captures.is_empty() && placements.is_empty();
    print(&answer);
    if facts.summary.damage.is_some() {
        ExitCode::from(2)
    } else if none {
        eprintln!("vv: no item of the safety copy matches");
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    // WP-0366: the read commands go to agent.rs; verify, rebuild and show keep their parser.
    if matches!(raw.first().map(String::as_str), Some("doctor" | "sourcebook")) {
        return agent::run(&raw);
    }
    let args = match parse(raw) {
        Ok(a) => a,
        Err(e) => return usage(&e),
    };
    match args.command.as_str() {
        "verify" => verify(&args),
        "rebuild" => rebuild(&args),
        "show" => show(&args),
        other => usage(&format!("unknown command {other}")),
    }
}
