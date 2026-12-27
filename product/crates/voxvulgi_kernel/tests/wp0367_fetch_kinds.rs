//! WP-0367 (decisions journal-kinds and ports, A05, A06): the two fetch journal kinds (wire names,
//! fields, no subject, not value kinds) and the fetch and capture port traits as trait objects.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use voxvulgi_kernel::fetch::{
    CaptureInput, CapturePort, CaptureStep, Captured, FetchFailure, FetchPort, FetchReply, FetchStop, RequestKind, SkipReason, StopReason,
};
use voxvulgi_kernel::{subject_of, value_kind_for_field, EntryDraft, EntryKind};

fn map(pairs: &[(&str, serde_json::Value)]) -> serde_json::Map<String, serde_json::Value> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
}

fn fetch_key() -> serde_json::Map<String, serde_json::Value> {
    map(&[("fetch_id", serde_json::json!("f".repeat(64))), ("scrape_id", serde_json::json!("a".repeat(64)))])
}

#[test]
fn wp0367_fetch_kinds_wire_and_fields() {
    let kinds = [(EntryKind::FetchCapture, "fetch.capture", "fetch_capture"), (EntryKind::FetchSecond, "fetch.second", "fetch_second")];
    for (kind, wire, field) in kinds {
        assert_eq!(kind.as_str(), wire);
        assert_eq!(serde_json::to_value(kind).unwrap(), serde_json::json!(wire));
        assert_eq!(serde_json::from_value::<EntryKind>(serde_json::json!(wire)).unwrap(), kind);
        assert_eq!(EntryKind::from_wire(wire), kind);
        assert!(!kind.is_unknown());
        assert_eq!(kind.field(), Some(field));
        assert_eq!(value_kind_for_field(field), None, "a repair line never resolves to a fetch kind");
    }
    assert_eq!(EntryKind::FETCH_KINDS, [EntryKind::FetchCapture, EntryKind::FetchSecond]);
    // a draft of each kind with the interface's key and after encodes with the wire name and field
    let common = |extra: &[(&str, serde_json::Value)]| {
        let mut after = map(&[
            ("type", serde_json::json!("jpg")),
            ("size", serde_json::json!(1234)),
            ("picture_link", serde_json::json!("http://127.0.0.1:9/p.jpg")),
            ("page_link", serde_json::json!("http://127.0.0.1:9/")),
            ("source_id", serde_json::json!("s1")),
            ("source_url", serde_json::json!("http://127.0.0.1:9/")),
            ("job_id", serde_json::json!("j1")),
            ("event_id", serde_json::Value::Null),
            ("reason", serde_json::json!("fetched")),
        ]);
        after.extend(map(extra));
        serde_json::Value::Object(after)
    };
    let afters = [
        (EntryKind::FetchCapture, common(&[("store_path", serde_json::json!("aaa/aaaa.jpg"))])),
        (EntryKind::FetchSecond, common(&[("item_id", serde_json::json!("item1"))])),
    ];
    for (kind, after) in afters {
        let draft = EntryDraft {
            kind,
            key: fetch_key(),
            field: kind.field().unwrap().into(),
            rev: 1,
            after: after.clone(),
            save_id: "save1".into(),
            op_id: None,
            actor: "sourcebook".into(),
            actor_verified: true,
            at_ms: 1,
        };
        let wire = serde_json::to_value(&draft).unwrap();
        assert_eq!(wire["kind"], serde_json::json!(kind.as_str()));
        assert_eq!(wire["field"], serde_json::json!(kind.field().unwrap()));
        assert_eq!(wire["key"].as_object().unwrap().keys().collect::<Vec<_>>(), ["fetch_id", "scrape_id"]);
        assert_eq!(wire["after"], after);
        assert_eq!(serde_json::from_value::<EntryKind>(wire["kind"].clone()).unwrap(), kind);
    }
    // every known name decodes to itself (from_wire's 31); a neighbouring name stays unknown
    let known: Vec<EntryKind> =
        EntryKind::VALUE_KINDS.into_iter().chain(EntryKind::FETCH_KINDS).chain([EntryKind::Void, EntryKind::Repair, EntryKind::Checkpoint]).collect();
    assert_eq!(known.len(), 31);
    let wires: std::collections::BTreeSet<&str> = known.iter().map(|k| k.as_str()).collect();
    assert_eq!(wires.len(), 31, "wire names unique");
    for kind in known {
        assert_eq!(EntryKind::from_wire(kind.as_str()), kind);
    }
    assert!(EntryKind::from_wire("fetch.other").is_unknown());
    assert!(EntryKind::from_wire("fetch").is_unknown());
}

#[test]
fn wp0367_fetch_kinds_have_no_subject() {
    // a key that holds every id any kind reads still gives no subject for a fetch kind
    let mut every = fetch_key();
    for id in ["item_id", "tag_id", "subject_id", "group_id", "person_id", "source_key", "capture_id", "batch_id", "event_id", "attachment_id", "import_id", "vault_id"] {
        every.insert(id.into(), serde_json::json!("x"));
    }
    for kind in EntryKind::FETCH_KINDS {
        assert_eq!(subject_of(kind, &fetch_key()), None, "{kind:?}");
        assert_eq!(subject_of(kind, &every), None, "{kind:?}");
        assert_eq!(subject_of(kind, &serde_json::Map::new()), None, "{kind:?}");
    }
    // the value kinds keep their subjects on the same key
    assert_eq!(subject_of(EntryKind::ItemHash, &every), Some("x".into()));
    assert_eq!(subject_of(EntryKind::VaultLink, &every), Some("x".into()));
    // a repair line naming a fetch field resolves no kind, so it carries no subject either
    assert_eq!(value_kind_for_field("fetch_capture"), None);
    assert_eq!(value_kind_for_field("fetch_second"), None);
}

#[test]
fn wp0367_value_kinds_stay_26() {
    assert_eq!(EntryKind::VALUE_KINDS.len(), 26);
    assert_eq!(EntryKind::FETCH_KINDS.len(), 2);
    for kind in EntryKind::FETCH_KINDS {
        assert!(!EntryKind::VALUE_KINDS.contains(&kind), "{kind:?}");
    }
    // the value kinds' wire names and order are unchanged
    assert_eq!(
        EntryKind::VALUE_KINDS.map(EntryKind::as_str),
        [
            "note.text", "item.hidden_everywhere", "item.hash", "item.removed", "tag.name", "tag.state", "tag.link", "tag.pos",
            "subject.names", "subject.info", "subject.state", "subject.member", "source.def", "source.link", "book.member", "book.hidden",
            "capture.def", "batch.def", "event.def", "event.origin", "event.confirm", "event.state", "event.place", "event.attach",
            "calendar.import", "vault.link",
        ]
    );
    // fields unique across the value kinds and the fetch kinds
    let fields: std::collections::BTreeSet<&str> =
        EntryKind::VALUE_KINDS.iter().chain(EntryKind::FETCH_KINDS.iter()).filter_map(|k| k.field()).collect();
    assert_eq!(fields.len(), 28);
    for kind in [EntryKind::Void, EntryKind::Repair, EntryKind::Checkpoint] {
        assert_eq!(kind.field(), None);
    }
    // declared after vault.link and before void: Void < Repair < Checkpoint holds
    assert!(EntryKind::VaultLink < EntryKind::FetchCapture && EntryKind::FetchCapture < EntryKind::FetchSecond);
    assert!(EntryKind::FetchSecond < EntryKind::Void);
    assert!(EntryKind::Void < EntryKind::Repair && EntryKind::Repair < EntryKind::Checkpoint);
}

#[derive(Default)]
struct FakeFetch {
    calls: Mutex<Vec<String>>,
}

impl FetchPort for FakeFetch {
    fn client_name(&self) -> String {
        "VoxVulgi-Sourcebook/test".into()
    }
    fn job_start(&self, job_id: &str, cancel: &dyn Fn() -> bool) -> Result<(), FetchFailure> {
        self.calls.lock().unwrap().push(format!("start {job_id}"));
        if cancel() {
            return Err(FetchFailure::Stop(stop(StopReason::Failed)));
        }
        Ok(())
    }
    fn get(&self, _job_id: &str, url: &str, kind: RequestKind, _cancel: &dyn Fn() -> bool) -> Result<FetchReply, FetchFailure> {
        if kind == RequestKind::Picture && url.ends_with(".gif") {
            return Err(FetchFailure::Skip { reason: SkipReason::NotAPicture, sentence: "not a picture".into() });
        }
        Ok(FetchReply {
            status: 200,
            url: url.into(),
            content_type: "text/html".into(),
            content_encoding: None,
            declared_len: Some(3),
            body: b"<p>".to_vec(),
            widget_marker: false,
        })
    }
    fn check_picture(&self, reply: &FetchReply) -> Result<(), FetchFailure> {
        match reply.declared_len {
            Some(len) if len != reply.body.len() as u64 => Err(FetchFailure::Stop(stop(StopReason::ShortFile))),
            _ => Ok(()),
        }
    }
    fn page_seen(&self, _job_id: &str, _page_url: &str, pictures: usize, links: usize, _first: bool, widget_marker: bool) -> Result<(), FetchFailure> {
        if widget_marker && pictures == 0 && links == 0 {
            return Err(FetchFailure::Stop(stop(StopReason::Blocked)));
        }
        Ok(())
    }
    fn job_end(&self, job_id: &str, stop: Option<&FetchStop>) {
        self.calls.lock().unwrap().push(format!("end {job_id} {}", stop.map_or("none", |s| s.reason.word())));
    }
}

#[derive(Default)]
struct FakeCapture {
    steps: Mutex<Vec<CaptureStep>>,
    ends: AtomicUsize,
}

impl CapturePort for FakeCapture {
    fn ready(&self) -> Result<(), FetchStop> {
        Ok(())
    }
    fn app_data(&self) -> PathBuf {
        PathBuf::from("profile")
    }
    fn store_root(&self) -> PathBuf {
        PathBuf::from("store")
    }
    fn place(&self, input: &CaptureInput<'_>) -> Result<Captured, String> {
        self.observe(CaptureStep::PartWritten);
        if input.bytes.is_empty() {
            return Ok(Captured::Skipped { reason: SkipReason::TooLarge, sentence: "empty".into() });
        }
        Ok(Captured::Placed { path: self.store_root().join(&input.scrape_id[..3]).join(input.scrape_id), save_id: "save1".into() })
    }
    fn settle(&self, _input: &CaptureInput<'_>, _save_id: &str, _item_id: &str) -> Result<(), String> {
        self.observe(CaptureStep::RowsSaved);
        Ok(())
    }
    fn refused(&self, _input: &CaptureInput<'_>, _save_id: &str, reason: &str) -> Result<(), String> {
        Err(reason.into())
    }
    fn observe(&self, step: CaptureStep) {
        self.steps.lock().unwrap().push(step);
    }
    fn job_end(&self, _job_id: &str) -> Result<(), String> {
        self.ends.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

fn stop(reason: StopReason) -> FetchStop {
    FetchStop { reason, host: "127.0.0.1".into(), wake_at_ms: None, rule: None, sentence: reason.word().into() }
}

fn send_sync<T: Send + Sync + ?Sized>(_: &T) {}

#[test]
fn wp0367_fetch_ports_are_object_safe() {
    let fetch: Arc<dyn FetchPort> = Arc::new(FakeFetch::default());
    let capture: Arc<dyn CapturePort> = Arc::new(FakeCapture::default());
    send_sync(&*fetch);
    send_sync(&*capture);
    // the trait objects cross threads
    let (f, c) = (Arc::clone(&fetch), Arc::clone(&capture));
    std::thread::spawn(move || {
        f.job_start("j1", &|| false).unwrap();
        let input = CaptureInput { subject_id: None, event_id: None,
            job_id: "j1",
            source_id: "s1",
            source_url: "http://127.0.0.1:9/",
            page_link: "http://127.0.0.1:9/",
            picture_link: "http://127.0.0.1:9/p.jpg",
            bytes: b"abc",
            scrape_id: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            type_hint: "jpg",
        };
        let copied = input;
        match c.place(&copied).unwrap() {
            Captured::Placed { save_id, .. } => c.settle(&input, &save_id, "item1").unwrap(),
            other => panic!("expected Placed, got {other:?}"),
        }
        assert_eq!(c.job_end("j1"), Ok(()));
        f.job_end("j1", None);
    })
    .join()
    .unwrap();
    assert_eq!(fetch.client_name(), "VoxVulgi-Sourcebook/test");
    assert!(matches!(fetch.job_start("j2", &|| true), Err(FetchFailure::Stop(FetchStop { reason: StopReason::Failed, .. }))));
    let reply = fetch.get("j1", "http://127.0.0.1:9/", RequestKind::Page, &|| false).unwrap();
    assert_eq!(fetch.check_picture(&reply), Ok(()));
    let short = FetchReply { declared_len: Some(10), ..reply.clone() };
    assert!(matches!(fetch.check_picture(&short), Err(FetchFailure::Stop(FetchStop { reason: StopReason::ShortFile, .. }))));
    assert_eq!(
        fetch.get("j1", "http://127.0.0.1:9/a.gif", RequestKind::Picture, &|| false).unwrap_err(),
        FetchFailure::Skip { reason: SkipReason::NotAPicture, sentence: "not a picture".into() }
    );
    assert_eq!(fetch.page_seen("j1", "http://127.0.0.1:9/", 0, 0, true, true), Err(FetchFailure::Stop(stop(StopReason::Blocked))));
    assert_eq!(fetch.page_seen("j1", "http://127.0.0.1:9/", 1, 0, true, true), Ok(()));
    assert_eq!(capture.ready(), Ok(()));
    assert_eq!((capture.app_data(), capture.store_root()), (PathBuf::from("profile"), PathBuf::from("store")));
    let empty = CaptureInput { subject_id: None, event_id: None, job_id: "j1", source_id: "s1", source_url: "", page_link: "", picture_link: "", bytes: b"", scrape_id: "", type_hint: "" };
    assert_eq!(capture.place(&empty).unwrap(), Captured::Skipped { reason: SkipReason::TooLarge, sentence: "empty".into() });
    assert_eq!(capture.refused(&empty, "save1", "not registered"), Err("not registered".into()));
    assert_ne!(Captured::SecondFind { item_id: "a".into() }, Captured::Stopped(stop(StopReason::NotSaved)));
    // the stop and skip words are the interface's
    let stops = [
        (StopReason::RateLimited, "rate limited"),
        (StopReason::Blocked, "blocked"),
        (StopReason::RedirectRefused, "redirect refused"),
        (StopReason::AddressRefused, "address refused"),
        (StopReason::ShortFile, "short file"),
        (StopReason::DailyLimit, "daily limit"),
        (StopReason::DiskLow, "disk low"),
        (StopReason::StoreConflict, "store conflict"),
        (StopReason::NotSaved, "not saved"),
        (StopReason::Failed, "failed"),
        (StopReason::Paused, "paused"),
    ];
    for (reason, word) in stops {
        assert_eq!(reason.word(), word);
    }
    let skips = [
        (SkipReason::HostRefused, "host refused"),
        (SkipReason::AddressRefused, "address refused"),
        (SkipReason::TooLarge, "too large"),
        (SkipReason::NotFound, "not found"),
        (SkipReason::NotAPicture, "not a picture"),
        (SkipReason::Unsuccessful, "unsuccessful answer"),
        (SkipReason::NotRegistered, "not registered"),
        (SkipReason::RemovedByOperator, "removed by the operator"),
    ];
    for (reason, word) in skips {
        assert_eq!(reason.word(), word);
    }
    // the crash harness's nine steps are distinct
    let steps = [
        CaptureStep::PartHalfWritten,
        CaptureStep::PartWritten,
        CaptureStep::SecondFindSaved,
        CaptureStep::LineSaved,
        CaptureStep::Placed,
        CaptureStep::EngineRefused,
        CaptureStep::EngineCommitted,
        CaptureStep::RowsSaved,
        CaptureStep::PartRemoved,
    ];
    for (i, a) in steps.iter().enumerate() {
        assert!(steps[i + 1..].iter().all(|b| a != b));
    }
}
