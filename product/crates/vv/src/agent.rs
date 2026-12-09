//! WP-0366 read commands (VV-0366-POLICY-013 to 015, VV-0366-TD-018 to 020): `vv doctor`,
//! `vv sourcebook status [--for operator]` and `vv sourcebook lookup <kind> <key>...`. This module
//! opens no socket (client.rs does); it reads the arguments, builds the request, prints the answer
//! as JSON (or the operator lines) and maps every failure to one of the plan's eight errors, printed
//! as {error, msg, next} (plus retry_after_ms) on stdout with exit code 3. It never prints a key.

use crate::client::{self, Answer, Fault};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::hash::{BuildHasher, RandomState};
use std::process::ExitCode;

pub const HELP: &str = "usage:\n  vv doctor [--root <dir>] [--seat <name>]\n  vv sourcebook status [--for operator] [--root <dir>] [--seat <name>]\n  vv sourcebook lookup <source|subject|event|picture> <key>... [--service <s> --url <u>] [--subject <id>] [--from <YYYY-MM-DD>] [--to <YYYY-MM-DD>] [--limit <n>] [--cursor <c>] [--root <dir>] [--seat <name>]\nThe data folder: --root, else VOXVULGI_AGENT_HEADLESS_BASE_DIR, else the app-data folder; the seat: --seat, else VV_SEAT. The key is read from the seat file only.\nKeys: a source key (32 characters), a link like youtube:@name, or --service <s> --url <u>; a subject id or name; an event id (or --subject with --from, --to, --limit, --cursor for a range); a 64-character scrape id.";

/// One of the plan's eight errors with VoxVulgi's sentence (or vv's own) and the answer's wait.
#[derive(Debug)]
pub struct Failure {
    error: &'static str,
    msg: String,
    retry_after_ms: Option<u64>,
}

/// The next move of each error (interface.vv.errors).
fn next(error: &str) -> &'static str {
    match error {
        "BAD_INPUT" => "Check the command against vv sourcebook lookup --help and send it again.",
        "UNKNOWN_ID" => "Look the key up with vv sourcebook lookup and use an id it returns.",
        "NOT_PERMITTED" => "Ask the operator to check this seat in Options > Diagnostics > Agent seats (enabled, or a new key); never open the seat file yourself.",
        "TASK_EXPIRED" => "Ask for the next task (packet 15).",
        "TOO_MANY" => "Wait retry_after_ms milliseconds, then send the same command again.",
        "STORE_BUSY" => "Wait a few seconds, then send the same command again.",
        "NO_TASKS" => "Run vv sourcebook status --for operator (packet 15).",
        _ => "Ask the operator to open VoxVulgi; agents cannot start it.",
    }
}

impl Failure {
    fn new(error: &'static str, msg: impl Into<String>) -> Self {
        Failure { error, msg: msg.into(), retry_after_ms: None }
    }

    fn json(&self) -> Value {
        let mut out = json!({"error": self.error, "msg": self.msg, "next": next(self.error)});
        if let Some(wait) = self.retry_after_ms {
            out["retry_after_ms"] = json!(wait);
        }
        out
    }
}

fn bad(msg: impl Into<String>) -> Failure {
    Failure::new("BAD_INPUT", msg)
}

impl From<Fault> for Failure {
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::NoSeat => Failure::new("NOT_PERMITTED", "No seat named; give --seat <name> or set VV_SEAT."),
            Fault::SeatFile => Failure::new("NOT_PERMITTED", "The seat file of this seat is missing or is not a seat file."),
            Fault::NoRoot => Failure::new("APP_NOT_READY", "No data folder: give --root <dir>, or set VOXVULGI_AGENT_HEADLESS_BASE_DIR or APPDATA."),
            Fault::NoPortFile(path) => Failure::new("APP_NOT_READY", format!("No port number in {}; VoxVulgi is not open on this data folder.", path.display())),
            Fault::NoConnection(port) => Failure::new("APP_NOT_READY", format!("Nothing answers on port {port}.")),
            Fault::NotAnswering(port) => Failure::new("APP_NOT_READY", format!("Port {port} did not answer /agent/health and /agent/capabilities within 3 s.")),
            Fault::NotVoxVulgi(port) => Failure::new("APP_NOT_READY", format!("The program on port {port} did not answer as VoxVulgi.")),
            Fault::OtherRoot(port) => Failure::new("APP_NOT_READY", format!("The VoxVulgi on port {port} uses another data folder.")),
            Fault::CutShort => Failure::new("APP_NOT_READY", "The answer was cut short or had no status line or Content-Length."),
            Fault::Late => Failure::new("STORE_BUSY", "No complete answer within 10 s."),
        }
    }
}

/// The result of a /agent/command answer, or its error by interface.vv.errors (the code first,
/// then the HTTP status).
fn result_of(answer: &Answer) -> Result<Value, Failure> {
    let body = answer.json();
    if answer.status == 200 {
        return body.get("result").filter(|r| !r.is_null()).cloned().ok_or_else(|| Failure::new("APP_NOT_READY", "VoxVulgi answered without a result."));
    }
    let error = match body["code"].as_str().unwrap_or_default() {
        "INVALID_INPUT" | "TOO_LARGE" | "OPERATION_REUSED" | "bad_request" | "body_too_large" | "headers_too_large" | "length_required" => "BAD_INPUT",
        "NOT_FOUND" => "UNKNOWN_ID",
        "NOT_PERMITTED" | "seat_refused" | "not_permitted" | "actor_mismatch" | "token_required" | "origin_refused" | "host_refused" => "NOT_PERMITTED",
        "too_many" => "TOO_MANY",
        "BUSY" | "STORE_SLOW" | "STORE_CONFLICT" | "STORE_REFUSED" | "STORE_UNAVAILABLE" | "JOURNAL_UNAVAILABLE" | "JOURNAL_FAILED" | "REV_CONFLICT" | "CANCELLED"
        | "rate_limited" | "too_many_connections" | "request_timeout" => "STORE_BUSY",
        "NOT_READY" => "APP_NOT_READY",
        _ => match answer.status {
            404 => "APP_NOT_READY",
            400..=499 => "BAD_INPUT",
            500..=599 => "STORE_BUSY",
            _ => "APP_NOT_READY",
        },
    };
    let msg = body["error"].as_str().map(str::to_owned).unwrap_or_else(|| format!("VoxVulgi answered HTTP {}.", answer.status));
    Err(Failure { error, msg, retry_after_ms: body["retry_after_ms"].as_u64() })
}

/// A fresh UUID v4 from two std RandomState hashes (no crate; the bridge only parses it).
pub fn operation_id() -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default();
    let (high, low) = (RandomState::new().hash_one((nanos, 1u8)), RandomState::new().hash_one((nanos, 2u8)));
    let mut id = (u128::from(high) << 64) | u128::from(low);
    id = (id & !(0xfu128 << 76)) | (0x4u128 << 76);
    id = (id & !(0x3u128 << 62)) | (0x2u128 << 62);
    let hex = format!("{id:032x}");
    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
}

/// Words and flags; a flag outside `allowed`, a flag without a value or a repeated flag is BAD_INPUT.
fn parse(raw: &[String], allowed: &[&str]) -> Result<(Vec<String>, BTreeMap<String, String>), Failure> {
    let (mut words, mut flags) = (Vec::new(), BTreeMap::new());
    let mut raw = raw.iter();
    while let Some(arg) = raw.next() {
        if !arg.starts_with("--") {
            words.push(arg.clone());
            continue;
        }
        if !allowed.contains(&arg.as_str()) {
            return Err(bad(format!("{arg} is not a flag of this command.")));
        }
        let value = raw.next().ok_or_else(|| bad(format!("{arg} needs a value.")))?;
        if flags.insert(arg.clone(), value.clone()).is_some() {
            return Err(bad(format!("{arg} is given twice.")));
        }
    }
    Ok((words, flags))
}

/// The six plain lines of interface.vv.operator_lines.
pub fn operator_lines(status: &Value) -> String {
    let t = |v: &Value| match v {
        Value::String(s) => s.clone(),
        Value::Null => "unknown".into(),
        other => other.to_string(),
    };
    let (events, colours, left) = (&status["events"], &status["colours"], &status["calls_left"]);
    let items = if status["over_limit"].as_bool() == Some(true) {
        "Too many items to count.".to_owned()
    } else {
        format!("{} items in books, {} of them under No event yet.", t(&status["items_in_books"]), t(&status["items_no_event_yet"]))
    };
    [
        format!("VoxVulgi {}, seat {}, today {}.", t(&status["app_version"]), t(&status["seat"]), t(&status["today"])),
        format!("{} subjects; {} past and {} upcoming events, {} unconfirmed.", t(&status["subjects_active"]), t(&events["past"]), t(&events["upcoming"]), t(&events["unconfirmed"])),
        format!(
            "Past events: {} dug, {} partly, {} not started, {} before the archives start, {} with no readable source, {} not measured yet.",
            t(&colours["dug"]), t(&colours["partly"]), t(&colours["not_started"]), t(&colours["before_start"]), t(&colours["no_source"]), t(&colours["not_measured"])
        ),
        items,
        format!("{} sources out of reach.", t(&status["sources_out_of_reach"])),
        format!("This seat may make {} more calls this second and {} more this minute.", t(&left["this_second"]), t(&left["this_minute"])),
    ]
    .join("\n")
}

/// The lookup input: {kind, keys, subject_id, from_day, to_day, limit, cursor}, keys in order.
fn lookup_input(words: &[String], flags: &BTreeMap<String, String>) -> Result<Value, Failure> {
    let kind = words.get(1).map(String::as_str).filter(|k| ["source", "subject", "event", "picture"].contains(k));
    let kind = kind.ok_or_else(|| bad("kind must be source, subject, event or picture."))?;
    let mut input = Map::new();
    input.insert("kind".into(), json!(kind));
    let mut keys: Vec<Value> = words[2..].iter().map(|k| json!(k)).collect();
    match (flags.get("--service"), flags.get("--url")) {
        (Some(service), Some(url)) => keys.push(json!({"service": service, "url": url})),
        (None, None) => {}
        _ => return Err(bad("--service and --url go together.")),
    }
    if !keys.is_empty() {
        input.insert("keys".into(), Value::Array(keys));
    }
    for (flag, field) in [("--subject", "subject_id"), ("--from", "from_day"), ("--to", "to_day"), ("--cursor", "cursor")] {
        if let Some(value) = flags.get(flag) {
            input.insert(field.into(), json!(value));
        }
    }
    if let Some(limit) = flags.get("--limit") {
        input.insert("limit".into(), json!(limit.parse::<u64>().map_err(|_| bad("--limit takes a number from 1 to 100."))?));
    }
    Ok(Value::Object(input))
}

/// The whole read: discovery, port file, seat file, the app check, one command.
fn call(flags: &BTreeMap<String, String>, command: &str, input: &Value) -> Result<(Value, Value, &'static str, String), Failure> {
    let env = |name: &str| std::env::var(name).ok();
    let seat = client::find_seat(flags.get("--seat").map(String::as_str), &env).ok_or(Fault::NoSeat)?;
    let (root, root_from) = client::find_root(flags.get("--root").map(String::as_str), &env).ok_or(Fault::NoRoot)?;
    let port = client::read_port(&root)?;
    let key = client::read_key(&root, &seat)?;
    let capabilities = client::check_app(port, &root)?;
    let answer = client::command(port, &key, &operation_id(), command, input)?;
    let result = result_of(&answer).map_err(|mut failure| {
        failure.msg = failure.msg.replace(&key, "<seat key>");
        failure
    })?;
    Ok((result, capabilities, root_from, seat))
}

fn read(raw: &[String]) -> Result<String, Failure> {
    let (command, rest) = match raw {
        [doctor, rest @ ..] if doctor == "doctor" => ("doctor", rest),
        [sourcebook, sub, ..] if sourcebook == "sourcebook" && (sub == "status" || sub == "lookup") => (sub.as_str(), &raw[1..]),
        _ => return Err(bad("Unknown command; the read commands are vv doctor, vv sourcebook status and vv sourcebook lookup.")),
    };
    let allowed: &[&str] = match command {
        "doctor" => &["--root", "--seat"],
        "status" => &["--for", "--root", "--seat"],
        _ => &["--root", "--seat", "--service", "--url", "--subject", "--from", "--to", "--limit", "--cursor"],
    };
    let (words, flags) = parse(rest, allowed)?;
    match command {
        "doctor" if words.is_empty() => {
            let (status, capabilities, root_from, seat) = call(&flags, "sourcebook.status", &json!({}))?;
            let report = json!({
                "ok": true, "app": capabilities["app_version"], "seat": seat, "root_from": root_from,
                "seat_commands": capabilities["seat_commands"], "calls_left": status["calls_left"],
            });
            Ok(report.to_string())
        }
        "status" if words.len() == 1 => {
            let operator = match flags.get("--for").map(String::as_str) {
                None => false,
                Some("operator") => true,
                Some(_) => return Err(bad("--for takes operator.")),
            };
            let (status, ..) = call(&flags, "sourcebook.status", &json!({}))?;
            Ok(if operator { operator_lines(&status) } else { status.to_string() })
        }
        "lookup" => {
            let input = lookup_input(&words, &flags)?;
            Ok(call(&flags, "sourcebook.lookup", &input)?.0.to_string())
        }
        _ => Err(bad(format!("Too many words for {command}."))),
    }
}

/// `vv doctor` and `vv sourcebook ...`: 0 with the answer, 3 with one of the eight errors.
pub fn run(raw: &[String]) -> ExitCode {
    if raw.iter().any(|a| a == "--help") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    match read(raw) {
        Ok(out) => {
            println!("{out}");
            ExitCode::SUCCESS
        }
        Err(failure) => {
            println!("{}", failure.json());
            ExitCode::from(3)
        }
    }
}
