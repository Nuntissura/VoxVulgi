//! WP-0373 MT-01 "Know" on the pinned server (A02 to A05, VV-0373-TD-002 to 007): the three
//! toolbox commands through the registry as a verified seat, as a bridge-token caller and as the
//! operator's window; every free text stored exactly (independent reads with `type::of`); the
//! safety copy lines and Check now; the day budget over a second host on the same store, over the
//! day's end and under two adds at once, its old rows kept (nothing deletes); listings (the links
//! `sourcebook.source.add` makes) changing no book, walk, cell, depth answer, count or status
//! number, also after the operator links the same source to another subject; adoption over a
//! listed account; merge and restore keeping the added facts. The toolbox clock is fixed in every
//! test (`voxvulgi_toolbox::clock::with_now`), so no day budget depends on the wall clock. Each
//! test takes the serial lock. Folders are left in place.

mod adopt_fixture;
mod calendar_fixture;
mod walks_fixture;

use std::sync::Arc;
use std::time::{Duration, Instant};

use calendar_fixture::{cal, settle, wait, win};
use serde_json::{json, Value};
use voxvulgi_sourcebook_host::{CancelFlag, CommandRequest, ErrorCode, Host, SbError, Surface};
use voxvulgi_toolbox::clock::with_now;
use walks_fixture::archiver_fixture::{cmd, kinds_after, last_seq, link, member, new_op, serial, source_of, subject, sync, wait_run, Sub};
use walks_fixture::store_harness::{copy_folder, count, primary_of, run_to_end, Rig};
use walks_fixture::{items, new_sub, publish, Receipt, Seed};

/// The toolbox clock of the tests: 2026-12-14T10:00:00Z.
const T0: i64 = 1_797_242_400_000;
const DAY: u32 = 20261214;
const DAY_MS: i64 = 86_400_000;
const HINT_KNOWN: &str = "VoxVulgi already knows this account from a subscription or an old job. The operator links it on the subject's page.";
const HINT_REMOVED: &str = "This source was removed from this subject. The operator can put it back on the subject's page.";

fn rig_host(name: &str) -> (Rig, Arc<Host>) {
    let rig = Rig::memory(name);
    let (host, _) = rig.host();
    host.start_upkeep();
    (rig, host)
}

/// A command as `actor` from `surface`: a seat (Bridge, verified), a bridge-token caller under a
/// declared name (Bridge, not verified) or the operator's own window (Window); BUSY is asked
/// again after its retry time.
fn call(host: &Host, actor: &str, verified: bool, surface: Surface, command: &str, input: Value) -> Result<Value, SbError> {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let answer = host.dispatch(CommandRequest {
            command: command.into(), input: input.clone(), operation_id: Some(new_op()), actor: actor.into(), actor_verified: verified, surface, cancel: CancelFlag::new(),
        });
        match answer {
            Err(error) if error.code == ErrorCode::Busy && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(error.retry_after_ms.unwrap_or(250).max(50))),
            other => return other,
        }
    }
}

fn add_input(subject_id: &str, kind: &str, link: &str, note: Option<&str>) -> Value {
    json!({"subject_id": subject_id, "kind": kind, "link": link, "note": note})
}

/// `sourcebook.source.add` by a verified seat.
fn add(host: &Host, seat: &str, subject_id: &str, kind: &str, link: &str, note: Option<&str>) -> Result<Value, SbError> {
    call(host, seat, true, Surface::Bridge, "sourcebook.source.add", add_input(subject_id, kind, link, note))
}

/// `sourcebook.source.add` from the operator's own window.
fn typed(host: &Host, subject_id: &str, kind: &str, link: &str, note: Option<&str>) -> Result<Value, SbError> {
    call(host, "operator", true, Surface::Window, "sourcebook.source.add", add_input(subject_id, kind, link, note))
}

fn list(host: &Host, command: &str, input: Value) -> Value {
    call(host, "seat-1", true, Surface::Bridge, command, input).unwrap_or_else(|e| panic!("{command}: {e:?}"))
}

/// Waits until no run runs and no colour run runs or waits.
fn quiet(host: &Host) {
    let deadline = Instant::now() + Duration::from_secs(600);
    loop {
        settle(host);
        if voxvulgi_walks::pending_run().is_none() {
            settle(host);
            if voxvulgi_walks::pending_run().is_none() {
                return;
            }
        }
        assert!(Instant::now() < deadline, "the colour run did not end");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// One record by key (an independent read), with the listed fields and the type of each.
fn record(rig: &Rig, table: &str, key: &str, fields: &[&str]) -> Value {
    let cols: Vec<String> = fields.iter().map(|f| format!("{f}, type::of({f}) AS {f}_type")).collect();
    rig.sql(&format!("SELECT {} FROM ONLY type::record('{table}', $k);", cols.join(", ")), json!({ "k": key }))[0].clone()
}

fn link_key(subject_id: &str, source_key: &str) -> String {
    format!("{subject_id}.{source_key}")
}

/// The link row of (subject, source): its flag, its added facts and its listing mark.
fn link_row(rig: &Rig, subject_id: &str, source_key: &str) -> Value {
    rig.sql("SELECT linked, listing ?? NULL AS listing, added_by ?? NULL AS added_by, added_at_ms ?? NULL AS added_at_ms, added_verified ?? NULL AS added_verified, added_via ?? NULL AS added_via, note ?? NULL AS note, rev FROM ONLY type::record('sb_source_link', $k);",
        json!({"k": link_key(subject_id, source_key)}))[0].clone()
}

fn day_rows(rig: &Rig) -> Vec<Value> {
    rig.sql("SELECT actor, verified, day, sources_added, rev FROM sb_meta WHERE kind = 'toolbox_day' ORDER BY actor, verified, day;", json!({}))[0].as_array().cloned().unwrap_or_default()
}

fn day_row(actor: &str, verified: bool, day: u32, sources_added: u64) -> Value {
    json!({"actor": actor, "verified": verified, "day": day, "sources_added": sources_added, "rev": sources_added})
}

fn verified_equal(host: &Host) {
    let verify = cmd(host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "{verify}");
}

#[test]
fn wp0373_one_reading_of_a_host() {
    // Whatever link the toolbox takes, its site key is the fetch client's key of the same link: the gate paces
    // and guards the host the toolbox recorded. A host form the two would read differently is refused.
    let gate = |url: &str| voxvulgi_gates::rules::parse(url).and_then(|u| voxvulgi_gates::host_key(&u));
    let forms = [
        "https://Fan.Example.com/a?b=1#c", "HTTP://EXAMPLE.com:80", "https://example.com:00443/", "http://example.com:08080/x", "http://example.com:/", "http://example.com:0/",
        "https://a-b.example.co.uk:8443/", "https://xn--9d0bm53a.example/", "https://www.example.org./", "http://localhost:8080/p", "http://127.0.0.1:41000/x", "http://127.0.0.1./",
        "http://1.2.3.4.:80/x.", "https://0.0.0.0/", "https://255.255.255.255/", "https://1.example.com/", "https://example.com1/", "https://0xy.example/", "https://4chan.example/",
        "http://example.com#@evil.example/", "http://example.com?@evil.example/", "http://example.com/@evil.example/", "https://example.com/a/../b",
        // forms the toolbox refuses (below); listed here too: a form it takes must never have another key at the gate
        "http://2130706433/", "http://127.1/", "http://0x7f.0.0.1/", "http://0X7F.0.0.1/", "http://1.2.3.4.5/", "http://1.2.3/", "http://0177.0.0.1/", "http://127.0.0.01/",
        "http://256.1.1.1/", "http://017700000001/", "http://0x/", "http://fan.example.123/", "http://fan.0x10/", "http://example.com\\@evil.example/", "http://example.com\\path",
        "http://user@example.com/", "http://user:pw@example.com/", "http://[::1]/", "http://[::ffff:127.0.0.1]/", "https://fan_site.example/", "https://fan%2eexample.com/",
        "https://\u{D55C}\u{AD6D}.example/", "https://\u{FF45}xample.com/", "https://example\u{3002}com/", "http:/example.com/", "http:///example.com/", "//example.com/", "ftp://example.com/",
        "http://exa mple.com/", "http://example.com:99999/", "http://example.com:8o/", "http://-a.example/", "http://a..example/", "http://.example.com/",
    ];
    let mut taken = 0;
    for url in forms {
        if let Some(key) = voxvulgi_subjects::site_key(url) {
            taken += 1;
            assert_eq!(Some(&key), gate(url).as_ref(), "{url}");
            assert_eq!(voxvulgi_toolbox::site_record_key(&key), voxvulgi_gates::pace::host_record_key(&key), "{url}");
            // and the link the toolbox sends to the fetch client has that key too
            let page = voxvulgi_subjects::profile::added_link("page", url).expect(url).link;
            assert_eq!(gate(&page["page:".len()..]), Some(key), "{url}");
        } else {
            assert_eq!(voxvulgi_subjects::profile::added_link("page", url), None, "{url}");
        }
    }
    assert_eq!(taken, 23, "the forms the toolbox takes");
    // The numeric host forms the fetch client reads as an IPv4 address other than the text says: the gate's own
    // reading is shown beside each; the toolbox refuses them before any request (the page read and source.add).
    for (url, at_the_gate) in [("http://2130706433/", Some("127.0.0.1")), ("http://127.1/", Some("127.0.0.1")), ("http://0x7f.0.0.1/", Some("127.0.0.1")), ("http://0177.0.0.1/", Some("127.0.0.1")), ("http://1.2.3.4.5/", None)] {
        assert_eq!((voxvulgi_subjects::site_key(url), gate(url).as_deref()), (None, at_the_gate), "{url}");
        for kind in ["page", "site", "video"] {
            let refused = voxvulgi_toolbox::add::parse_link(kind, url).unwrap_err();
            assert_eq!((refused.code, refused.message.as_str()), (ErrorCode::InvalidInput, "Give a full http or https link with a plain host name and no user name or password."), "{kind} {url}");
        }
    }
}

#[test]
fn wp0373_site_keys_agree_with_the_host_gate() {
    // The site key is the host gate's host key, and the site row's record key the gate's (VV-0373-TD-004).
    for url in ["https://Fan.Example.com/a?b=1#c", "http://fan.example.com:80/", "https://fan.example.com:8443/x", "http://localhost:8080/p", "https://www.example.org./", "http://127.0.0.1:41000/x"] {
        let gate = voxvulgi_gates::rules::parse(url).and_then(|u| voxvulgi_gates::host_key(&u));
        assert_eq!(voxvulgi_subjects::site_key(url), gate, "{url}");
        let key = gate.unwrap();
        assert_eq!(voxvulgi_toolbox::site_record_key(&key), voxvulgi_gates::pace::host_record_key(&key), "{url}");
    }
    // The refused hosts are the gate's own lists (moved to the kernel, re-exported by the gates).
    assert_eq!(voxvulgi_gates::rules::SUBSCRIPTION_DOMAINS, voxvulgi_kernel::domains::SUBSCRIPTION_DOMAINS);
    assert_eq!(voxvulgi_gates::rules::OUT_OF_REACH_DOMAINS, voxvulgi_kernel::domains::OUT_OF_REACH_DOMAINS);
    for domain in voxvulgi_gates::rules::SUBSCRIPTION_DOMAINS.iter().chain(&voxvulgi_gates::rules::OUT_OF_REACH_DOMAINS) {
        let refused = voxvulgi_toolbox::add::parse_link("page", &format!("https://media.{domain}/a")).unwrap_err();
        let pointer = voxvulgi_gates::rules::refused_domain(domain).unwrap();
        assert_eq!(refused.message, voxvulgi_gates::rules::provider_sentence(&format!("media.{domain}"), pointer), "{domain}");
    }
}

#[test]
fn wp0373_know_on_the_pinned_server() {
    let _serial = serial();
    let (rig, host) = rig_host("wp0373_know");
    let group = subject(&host, "group", &[("Know group", true)]);
    let summer = subject(&host, "person", &[("Know Summer", true)]);
    let winter = subject(&host, "person", &[("Know Winter", true)]);
    member(&host, &group, &summer, true);
    quiet(&host);
    with_now(T0, || {
    let seat = "codex:agent1";

    // A site by a seat whose name has the shape of a record id, with a note that has the shape of a date.
    let seq = last_seq(&host);
    let site = add(&host, seat, &summer, "site", "http://Localhost:8080/gallery?x=1", Some("2004-02-29")).unwrap();
    let site_key = voxvulgi_subjects::source_key("site:http://localhost:8080");
    assert_eq!(site, json!({"source_key": site_key, "service": "site", "created": true, "linked": true, "state": "listed", "site_key": "localhost:8080", "hint": null}));
    assert_eq!(kinds_after(&host, seq), ["source.def", "source.link"]);
    let source = record(&rig, "sb_source", &site_key, &["service", "profile_link", "label", "via", "state", "added_by", "added_at_ms", "added_verified", "actor"]);
    assert_eq!((source["service"].clone(), source["profile_link"].clone(), source["label"].clone(), source["via"].clone(), source["state"].clone(), source["added_by"].clone(), source["actor"].clone()),
        (json!("site"), json!("site:http://localhost:8080"), json!("localhost:8080"), json!("agent"), json!("listed"), json!(seat), json!(seat)), "{source}");
    assert_eq!((source["added_at_ms"].clone(), source["added_verified"].clone()), (json!(T0), json!(true)));
    for field in ["profile_link_type", "label_type", "added_by_type", "actor_type"] {
        assert_eq!(source[field], "string", "{field}: {source}");
    }
    assert_eq!(link_row(&rig, &summer, &site_key), json!({"linked": true, "listing": true, "added_by": seat, "added_at_ms": T0, "added_verified": true, "added_via": "agent", "note": "2004-02-29", "rev": 1}));
    let types = record(&rig, "sb_source_link", &link_key(&summer, &site_key), &["note", "added_by"]);
    assert_eq!((types["note_type"].clone(), types["added_by_type"].clone()), (json!("string"), json!("string")));
    let site_row = record(&rig, "sb_site", &voxvulgi_toolbox::site_record_key("localhost:8080"), &["site_key", "state", "added_by", "pages", "rev"]);
    assert_eq!((site_row["site_key"].clone(), site_row["site_key_type"].clone(), site_row["state"].clone(), site_row["added_by"].clone(), site_row["added_by_type"].clone(), site_row["pages"].clone(), site_row["rev"].clone()),
        (json!("localhost:8080"), json!("string"), json!("not_tried"), json!(seat), json!("string"), json!(0), json!(1)), "{site_row}");
    assert_eq!(day_rows(&rig), [day_row(seat, true, DAY, 1)]);
    let actor_type = rig.sql("SELECT VALUE type::of(actor) FROM sb_meta WHERE kind = 'toolbox_day';", json!({}));
    assert_eq!(actor_type[0], json!(["string"]));
    // The link's line carries who added it, the note and the listing mark in its after.
    let lines = host.journal().unwrap().lines_after(seq, u64::MAX).unwrap();
    assert_eq!(lines[1].after, json!({"linked": true, "added_by": seat, "added_at_ms": T0, "added_verified": true, "via": "agent", "note": "2004-02-29", "listing": true}));
    assert_eq!(lines[0].after, json!({"profile_id": null, "label": "localhost:8080", "via": "agent", "state": "listed", "added_by": seat, "added_at_ms": T0, "added_verified": true}));

    // The same link again (written another way): one row, no line, no budget.
    let seq = last_seq(&host);
    let again = add(&host, seat, &summer, "site", "http://localhost:8080/", Some("another note")).unwrap();
    assert_eq!(again, json!({"source_key": site_key, "service": "site", "created": false, "linked": true, "state": "listed", "site_key": "localhost:8080", "hint": null}));
    assert_eq!((last_seq(&host), count(&rig, "sb_source"), count(&rig, "sb_site"), day_rows(&rig)), (seq, 1, 1, vec![day_row(seat, true, DAY, 1)]));
    assert_eq!(link_row(&rig, &summer, &site_key)["note"], "2004-02-29", "the first note stays");

    // Every risky text shape as a note, each on its own page: stored exactly, as text.
    let long = "n".repeat(500);
    let shapes = ["2004-02-29T10:00:00Z", "a:b", "mailto:x", "tel:123", "x:@summer", "0f8fad5b-d9cb-469f-a165-70867728950e", "D:\\x", "250426", "\u{D55C}\u{AD6D}\u{C5B4} e\u{301}", " padded ", long.as_str()];
    for (i, shape) in shapes.iter().enumerate() {
        let page = add(&host, "seat-2", &summer, "page", &format!("https://Fan.Example.com/shape/{i}?utm_source=x&p={i}#top"), Some(shape)).unwrap();
        assert_eq!((page["created"].clone(), page["site_key"].clone()), (json!(true), json!("fan.example.com")), "{shape}");
        let key = page["source_key"].as_str().unwrap();
        assert_eq!(key, voxvulgi_subjects::source_key(&format!("page:https://fan.example.com/shape/{i}?p={i}")));
        let stored = record(&rig, "sb_source_link", &link_key(&summer, key), &["note"]);
        assert_eq!((stored["note"].as_str(), stored["note_type"].as_str()), (Some(*shape), Some("string")), "{shape}");
        let label = record(&rig, "sb_source", key, &["label", "profile_link"]);
        assert_eq!((label["label"].clone(), label["label_type"].clone(), label["profile_link_type"].clone()), (json!(format!("fan.example.com/shape/{i}?p={i}")), json!("string"), json!("string")));
    }
    assert_eq!(count(&rig, "sb_site"), 2, "one row for the second site, made by its first page");

    // A video, and accounts: YouTube as its own service, X and Weibo out of reach.
    let video = add(&host, "seat-2", &winter, "video", "https://www.youtube.com/watch?v=abc123&utm_medium=y", None).unwrap();
    assert_eq!((video["service"].clone(), video["site_key"].clone(), video["state"].clone()), (json!("video"), json!("www.youtube.com"), json!("listed")));
    assert_eq!(count(&rig, "sb_site"), 2, "a video makes no site row");
    let channel = add(&host, "seat-2", &group, "account", "https://www.youtube.com/@Know_Group/videos", Some("the group's channel")).unwrap();
    assert_eq!((channel["service"].clone(), channel["source_key"].clone()), (json!("youtube"), json!(voxvulgi_subjects::source_key("youtube:@know_group/videos"))));
    let x = add(&host, "seat-2", &winter, "account", "https://x.com/Winter_Fansite", None).unwrap();
    assert_eq!((x["service"].clone(), x["state"].clone(), x["source_key"].clone()), (json!("x"), json!("out_of_reach"), json!(voxvulgi_subjects::source_key("x:@winter_fansite"))));
    let weibo = add(&host, "seat-2", &winter, "account", "https://weibo.com/u/1234567890", None).unwrap();
    assert_eq!((weibo["service"].clone(), weibo["state"].clone()), (json!("x"), json!("out_of_reach")));
    // The operator's own window: via operator, verified, not metered.
    let blog = typed(&host, &winter, "page", "https://blog.example.net/post/1", Some("typed in")).unwrap();
    let blog_key = blog["source_key"].as_str().unwrap();
    let typed_row = record(&rig, "sb_source", blog_key, &["via", "added_by", "added_verified"]);
    assert_eq!((typed_row["via"].clone(), typed_row["added_by"].clone(), typed_row["added_verified"].clone()), (json!("operator"), json!("operator"), json!(true)));
    assert_eq!(link_row(&rig, &winter, blog_key)["added_via"], "operator");
    assert_eq!(day_rows(&rig), [day_row(seat, true, DAY, 1), day_row("seat-2", true, DAY, shapes.len() as u64 + 4)]);

    // Refusals write nothing: refused hosts with their pointer, what is no link, an unknown subject.
    let seq = last_seq(&host);
    let refused = |kind: &str, link: &str| add(&host, "seat-2", &summer, kind, link, None).unwrap_err();
    assert_eq!((refused("page", "https://www.instagram.com/p/Cabc/").code, refused("page", "https://www.instagram.com/p/Cabc/").message),
        (ErrorCode::InvalidInput, "Sourcebook does not fetch www.instagram.com: add the account as a subscription.".to_owned()));
    assert_eq!(refused("site", "https://x.com/").message, "Sourcebook does not fetch x.com: out of reach in this version.");
    assert_eq!(refused("page", "ftp://fan.example.com/a").code, ErrorCode::InvalidInput);
    assert_eq!(refused("account", "https://help.x.com/en").code, ErrorCode::InvalidInput);
    assert_eq!(refused("site", "https://fan..example.com/").code, ErrorCode::InvalidInput);
    assert_eq!(refused("page", &format!("https://fan.example.com/{}", "a".repeat(2_048))).message, "The link is longer than 2,048 characters; give a shorter link.");
    assert_eq!(refused("feed", "https://fan.example.com/").code, ErrorCode::InvalidInput);
    assert_eq!(add(&host, "seat-2", "00000000-0000-4000-8000-000000000404", "site", "https://fan.example.com", None).unwrap_err().code, ErrorCode::NotFound);
    assert_eq!(add(&host, "seat-2", &summer, "site", "https://fan.example.com", Some(&"n".repeat(501))).unwrap_err().code, ErrorCode::InvalidInput);
    // A write needs an operation id like every write.
    let no_op = host.dispatch(CommandRequest { command: "sourcebook.source.add".into(), input: add_input(&summer, "site", "https://fan.example.com", None),
        operation_id: None, actor: "seat-2".into(), actor_verified: true, surface: Surface::Bridge, cancel: CancelFlag::new() }).unwrap_err();
    assert_eq!(no_op.code, ErrorCode::InvalidInput);
    assert_eq!(last_seq(&host), seq, "no refusal wrote a line");
    verified_equal(&host);

    // sources.list of a person: her own, then the group's (through_group), with notes as written.
    let listed = list(&host, "sourcebook.sources.list", json!({"subject_id": summer}));
    let rows = listed["rows"].as_array().unwrap();
    assert_eq!(rows.len(), shapes.len() + 2, "{listed}");
    let notes: Vec<&str> = rows.iter().filter(|r| r["service"] == "page").map(|r| r["note"].as_str().unwrap()).collect();
    let mut want: Vec<&str> = shapes.to_vec();
    want.sort_by_key(|shape| shapes.iter().position(|s| s == shape).map(|i| format!("fan.example.com/shape/{i}?p={i}")));
    assert_eq!(notes, want, "pages by label, each with its note");
    let site_listed = rows.iter().find(|r| r["service"] == "site").unwrap();
    assert_eq!(*site_listed, json!({
        "source_key": site_key, "service": "site", "link": "site:http://localhost:8080", "label": "localhost:8080", "state": "listed", "via": "agent",
        "added_by": seat, "added_at_ms": T0, "added_verified": true, "note": "2004-02-29", "listing": true, "subjects": [{"subject_id": summer, "name": "Know Summer"}],
        "through_group": null, "site_key": "localhost:8080", "read": {"state": "not_measured", "reason": null, "as_of_ms": null},
    }));
    let last = rows.last().unwrap();
    assert_eq!((last["service"].clone(), last["through_group"].clone(), last["note"].clone(), last["added_by"].clone(), last["listing"].clone(), last["subjects"].clone()),
        (json!("youtube"), json!(group), json!("the group's channel"), json!("seat-2"), json!(true), json!([{"subject_id": group, "name": "Know group"}])));
    let of_winter = list(&host, "sourcebook.sources.list", json!({"subject_id": winter}));
    let services: Vec<(&str, &str, &str)> = of_winter["rows"].as_array().unwrap().iter().map(|r| (r["service"].as_str().unwrap(), r["via"].as_str().unwrap(), r["read"]["state"].as_str().unwrap())).collect();
    assert_eq!(services, [("page", "operator", "not_measured"), ("video", "agent", "not_measured"), ("x", "agent", "out_of_reach"), ("x", "agent", "out_of_reach")]);
    // The add answer and the list row give the same site key: the host for a page and a video, none for an account.
    let site_keys: Vec<Value> = of_winter["rows"].as_array().unwrap().iter().map(|r| r["site_key"].clone()).collect();
    assert_eq!(site_keys, [blog["site_key"].clone(), video["site_key"].clone(), Value::Null, Value::Null]);
    assert_eq!((blog["site_key"].clone(), x["site_key"].clone(), weibo["site_key"].clone(), channel["site_key"].clone()), (json!("blog.example.net"), Value::Null, Value::Null, Value::Null));
    assert_eq!(call(&host, "seat-1", true, Surface::Bridge, "sourcebook.sources.list", json!({"subject_id": "00000000-0000-4000-8000-000000000404"})).unwrap_err().code, ErrorCode::NotFound);
    // Listings are served by sources.list only: subject.get lists none of them and counts them apart.
    let got = cmd(&host, "sourcebook.subject.get", json!({"subject_id": summer}), None).unwrap();
    assert_eq!((got["sources"].clone(), got["subject"]["sources"].clone(), got["subject"]["sources_listed"].clone()), (json!([]), json!(0), json!(shapes.len() + 1)), "{got}");
    quiet(&host);
    // Every source, five a page, in one fixed order; no note without a subject.
    let total = count(&rig, "sb_source") as usize;
    assert_eq!(total, shapes.len() + 6);
    let (mut keys, mut request, mut pages) = (Vec::new(), json!({"limit": 5}), 0);
    loop {
        let page = list(&host, "sourcebook.sources.list", request.clone());
        let rows = page["rows"].as_array().unwrap();
        assert!(rows.len() <= 5 && rows.iter().all(|r| r.get("note").is_none() && r.get("listing").is_none()));
        keys.extend(rows.iter().map(|r| (r["service"].as_str().unwrap().to_owned(), r["label"].as_str().unwrap().to_lowercase(), r["source_key"].as_str().unwrap().to_owned())));
        pages += 1;
        if page["next_cursor"].is_null() {
            break;
        }
        request["cursor"] = page["next_cursor"].clone();
    }
    let mut sorted = keys.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!((keys.len(), pages, &keys), (total, total.div_ceil(5), &sorted), "every source once, in order");
    assert_eq!(call(&host, "seat-1", true, Surface::Bridge, "sourcebook.sources.list", json!({"limit": 4, "cursor": list(&host, "sourcebook.sources.list", json!({"limit": 5}))["next_cursor"]})).unwrap_err().code, ErrorCode::InvalidInput);

    // sites.list: the sites with a row, their sources and the host gate's wait when it lies ahead.
    rig.write("UPSERT type::record('sb_host', $k) CONTENT {host: 'fan.example.com', wait_until_ms: $w} RETURN NONE; UPSERT type::record('sb_host', $l) CONTENT {host: string::slice($h, 1), wait_until_ms: 5} RETURN NONE;",
        json!({"k": voxvulgi_gates::pace::host_record_key("fan.example.com"), "w": T0 + 3_600_000, "l": voxvulgi_gates::pace::host_record_key("localhost:8080"), "h": "~localhost:8080"}));
    let sites = list(&host, "sourcebook.sites.list", json!({}));
    assert_eq!(sites["rows"], json!([
        {"site_key": "blog.example.net", "state": "not_tried", "wait_until_ms": null, "first_visit_ms": null, "last_visit_ms": null, "pages": 0, "pictures_new": 0,
            "pictures_known": 0, "revision": 1, "findings": [], "historical_hint": null, "added_by": "operator", "sources": 1},
        {"site_key": "fan.example.com", "state": "not_tried", "wait_until_ms": T0 + 3_600_000, "first_visit_ms": null, "last_visit_ms": null, "pages": 0, "pictures_new": 0,
            "pictures_known": 0, "revision": 1, "findings": [], "historical_hint": null, "added_by": "seat-2", "sources": shapes.len()},
        {"site_key": "localhost:8080", "state": "not_tried", "wait_until_ms": null, "first_visit_ms": null, "last_visit_ms": null, "pages": 0, "pictures_new": 0,
            "pictures_known": 0, "revision": 1, "findings": [], "historical_hint": null, "added_by": seat, "sources": 1},
    ]), "{sites}");
    let second = list(&host, "sourcebook.sites.list", json!({"limit": 1, "cursor": list(&host, "sourcebook.sites.list", json!({"limit": 1}))["next_cursor"]}));
    assert_eq!(second["rows"][0]["site_key"], "fan.example.com");

    // The operator unlinks a listing with the existing unlink (sourcebook.source.link linked false).
    let seq = last_seq(&host);
    let unlinked = link(&host, &summer, &[("site", "site:http://localhost:8080")], false);
    assert_eq!(unlinked["changed"], json!([site_key]), "{unlinked}");
    quiet(&host);
    assert_eq!(kinds_after(&host, seq), ["source.link"]);
    let facts = |linked: bool, note: &str, rev: u64| json!({"linked": linked, "listing": true, "added_by": seat, "added_at_ms": T0, "added_verified": true, "added_via": "agent", "note": note, "rev": rev});
    assert_eq!(link_row(&rig, &summer, &site_key), facts(false, "2004-02-29", 2), "unlinked, its facts kept");
    assert!(!list(&host, "sourcebook.sources.list", json!({"subject_id": summer}))["rows"].as_array().unwrap().iter().any(|r| r["source_key"] == site_key.as_str()));
    // A seat or a token caller adding it again does not put it back: no line, no budget, a hint.
    let (seq, days) = (last_seq(&host), day_rows(&rig));
    let removed = json!({"source_key": site_key, "service": "site", "created": false, "linked": false, "state": "listed", "site_key": "localhost:8080", "hint": HINT_REMOVED});
    assert_eq!(add(&host, "seat-2", &summer, "site", "http://localhost:8080", Some("back again")).unwrap(), removed);
    assert_eq!(add(&host, seat, &summer, "site", "http://localhost:8080", None).unwrap(), removed);
    assert_eq!(call(&host, "codex.agent-9", false, Surface::Bridge, "sourcebook.source.add", add_input(&summer, "site", "http://localhost:8080", None)).unwrap(), removed);
    assert_eq!((last_seq(&host), day_rows(&rig), link_row(&rig, &summer, &site_key)), (seq, days.clone(), facts(false, "2004-02-29", 2)));
    verified_equal(&host);
    // The operator's window adds it again (Undo of the unlink): linked, with the agent's facts and note.
    let back = with_now(T0 + 60_000, || typed(&host, &summer, "site", "http://localhost:8080", None)).unwrap();
    assert_eq!(back, json!({"source_key": site_key, "service": "site", "created": false, "linked": true, "state": "listed", "site_key": "localhost:8080", "hint": null}));
    assert_eq!((kinds_after(&host, seq), link_row(&rig, &summer, &site_key), day_rows(&rig)), (vec!["source.link".to_owned()], facts(true, "2004-02-29", 3), days.clone()));
    let lines = host.journal().unwrap().lines_after(seq, u64::MAX).unwrap();
    assert_eq!(lines[0].after, json!({"linked": true, "added_by": seat, "added_at_ms": T0, "added_verified": true, "via": "agent", "note": "2004-02-29", "listing": true}));
    // A note sent with the operator's add replaces the note; who added it stays.
    link(&host, &summer, &[("site", "site:http://localhost:8080")], false);
    quiet(&host);
    assert_eq!(typed(&host, &summer, "site", "http://localhost:8080", Some("checked by me")).unwrap()["linked"], true);
    assert_eq!(link_row(&rig, &summer, &site_key), facts(true, "checked by me", 5));
    quiet(&host);
    // A listed account (the group's YouTube channel) is served by sources.list only and is unlinked the same way.
    let channel_key = channel["source_key"].as_str().unwrap();
    let got = cmd(&host, "sourcebook.subject.get", json!({"subject_id": group}), None).unwrap();
    assert_eq!((got["sources"].clone(), got["subject"]["sources_listed"].clone()), (json!([]), json!(1)), "{got}");
    assert_eq!(list(&host, "sourcebook.sources.list", json!({"subject_id": group}))["rows"][0]["source_key"], channel_key);
    assert_eq!(link(&host, &group, &[("youtube", "youtube:@know_group/videos")], false)["changed"], json!([channel_key]));
    quiet(&host);
    assert_eq!((link_row(&rig, &group, channel_key)["linked"].clone(), list(&host, "sourcebook.sources.list", json!({"subject_id": group}))["rows"].clone()), (json!(false), json!([])));
    verified_equal(&host);
    });
    host.shutdown(Duration::from_secs(2));
}

#[test]
fn wp0373_day_budget_persists() {
    let _serial = serial();
    let (rig, host) = rig_host("wp0373_budget");
    let subjects = [subject(&host, "person", &[("Budget one", true)]), subject(&host, "person", &[("Budget two", true)])];
    quiet(&host);
    let page = |n: usize| format!("https://fan.example.com/budget/{n}");
    // A day row of ten days ago: it stays (no Sourcebook crate deletes a row).
    with_now(T0 - 10 * DAY_MS, || add(&host, "seat-old", &subjects[0], "page", "https://fan.example.com/old", None)).unwrap();
    assert_eq!(day_rows(&rig), [day_row("seat-old", true, 20261204, 1)]);
    with_now(T0, || {
        for n in 0..49 {
            let added = add(&host, "seat-1", &subjects[n % 2], "page", &page(n), None).unwrap_or_else(|e| panic!("add {n}: {e:?}"));
            assert_eq!(added["created"], true, "{n}");
        }
    });
    let old = day_row("seat-old", true, 20261204, 1);
    assert_eq!(day_rows(&rig), [day_row("seat-1", true, DAY, 49), old.clone()], "the row of ten days ago stays");
    // Both concurrent additions must commit across the old cutoff.
    let results: Vec<Result<Value, SbError>> = std::thread::scope(|scope| {
        let threads: Vec<_> = [49usize, 50].into_iter().map(|n| {
            let (host, subject_id, link) = (&host, &subjects[n % 2], page(n));
            scope.spawn(move || with_now(T0, || add(host, "seat-1", subject_id, "page", &link, None)))
        }).collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    assert!(results.iter().all(|r| r.as_ref().is_ok_and(|v| v["created"] == true)), "{results:?}");
    assert_eq!(day_rows(&rig), [day_row("seat-1", true, DAY, 51), old.clone()]);
    with_now(T0, || {
        // A link already added still answers; another seat and the operator's window are not held.
        assert_eq!(add(&host, "seat-1", &subjects[0], "page", &page(0), None).unwrap()["linked"], true);
        assert_eq!(add(&host, "seat-2", &subjects[0], "page", &page(61), None).unwrap()["created"], true);
        assert_eq!(typed(&host, &subjects[0], "page", &page(62), None).unwrap()["created"], true);
        // A bridge-token caller declaring the seat's name: its own day, the seat's untouched, the row says not verified.
        let declared = call(&host, "seat-1", false, Surface::Bridge, "sourcebook.source.add", add_input(&subjects[1], "page", &page(63), None)).unwrap();
        assert_eq!(declared["created"], true);
        let row = record(&rig, "sb_source", declared["source_key"].as_str().unwrap(), &["added_by", "added_verified", "via"]);
        assert_eq!((row["added_by"].clone(), row["added_verified"].clone(), row["via"].clone()), (json!("seat-1"), json!(false), json!("agent")));
        let listed = list(&host, "sourcebook.sources.list", json!({"subject_id": subjects[1]}));
        let listed_row = listed["rows"].as_array().unwrap().iter().find(|r| r["source_key"] == declared["source_key"]).unwrap().clone();
        assert_eq!((listed_row["added_by"].clone(), listed_row["added_verified"].clone()), (json!("seat-1"), json!(false)));
        // A declared "operator" is never the operator.
        let unnamed = call(&host, "operator", false, Surface::Bridge, "sourcebook.source.add", add_input(&subjects[1], "page", &page(64), None)).unwrap();
        let row = record(&rig, "sb_source", unnamed["source_key"].as_str().unwrap(), &["added_by", "added_verified", "via"]);
        assert_eq!((row["added_by"].clone(), row["added_verified"].clone(), row["via"].clone()), (json!("unnamed"), json!(false), json!("agent")));
        assert_eq!(day_rows(&rig), [day_row("seat-1", false, DAY, 1), day_row("seat-1", true, DAY, 51), day_row("seat-2", true, DAY, 1), old.clone(), day_row("unnamed", false, DAY, 1)]);
        // A verified seat is never named operator: refused, nothing written.
        let seq = last_seq(&host);
        let refused = add(&host, " Operator ", &subjects[1], "page", &page(67), None).unwrap_err();
        assert_eq!((refused.code, refused.message.as_str(), last_seq(&host)), (ErrorCode::InvalidInput, "An agent cannot be named operator.", seq));
    });
    host.shutdown(Duration::from_secs(2));

    // A second host on the same store (the app started again): the day's count is still there.
    let (host, _) = rig.host();
    with_now(T0 + 14 * 3_600_000 - 1, || assert_eq!(add(&host, "seat-1", &subjects[1], "page", &page(60), None).unwrap()["created"], true));
    // The next UTC day starts at none, through the registry.
    let seq = last_seq(&host);
    let tomorrow = with_now(T0 + 14 * 3_600_000, || add(&host, "seat-1", &subjects[1], "page", &page(65), None)).unwrap();
    assert_eq!((tomorrow["created"].clone(), tomorrow["linked"].clone(), kinds_after(&host, seq)), (json!(true), json!(true), vec!["source.def".to_owned(), "source.link".to_owned()]));
    let rows = day_rows(&rig);
    assert!(rows.contains(&day_row("seat-1", true, DAY, 52)) && rows.contains(&day_row("seat-1", true, DAY + 1, 1)), "{rows:?}");
    // Eight days on, every earlier day's row is still there.
    with_now(T0 + 8 * DAY_MS, || add(&host, "seat-1", &subjects[0], "page", &page(66), None)).unwrap();
    assert_eq!(day_rows(&rig), [day_row("seat-1", false, DAY, 1), day_row("seat-1", true, DAY, 52), day_row("seat-1", true, DAY + 1, 1), day_row("seat-1", true, DAY + 8, 1),
        day_row("seat-2", true, DAY, 1), old, day_row("unnamed", false, DAY, 1)]);
    verified_equal(&host);
    host.shutdown(Duration::from_secs(2));
}

fn strip(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for key in ["elapsed_ms", "run_id", "sync_run_id", "as_of_ms", "measured_at_ms", "sources_listed"] {
                map.remove(key);
            }
            map.values_mut().for_each(strip);
        }
        Value::Array(list) => list.iter_mut().for_each(strip),
        _ => {}
    }
}

/// Everything VV-0373-TD-003 says a listing must not move, per subject, per event and for the
/// whole store: books, walks, cells, the depth answers, the out-of-reach list, the status
/// numbers, the links that count (the statement the colour graph and the queue-for-measuring
/// check read), `subject.get` (its sources and its sources number), the `subjects.list` rows and
/// `sourcebook.lookup`'s `sources_linked`.
fn picture(rig: &Rig, host: &Host, subjects: &[&str], events: &[&str]) -> Value {
    quiet(host);
    let counting: Vec<(String, String)> = serde_json::from_value(rig.sql(voxvulgi_subjects::reads::LINKED_LINKS_SQL, json!({}))[0].clone()).unwrap();
    let listed = cmd(host, "sourcebook.subjects.list", json!({}), None).unwrap();
    let looked = cmd(host, "sourcebook.lookup", json!({"kind": "subject", "keys": subjects}), None).unwrap();
    let mut per_subject = serde_json::Map::new();
    for (i, subject_id) in subjects.iter().enumerate() {
        let mut links: Vec<&String> = counting.iter().filter(|(s, _)| s == subject_id).map(|(_, k)| k).collect();
        links.sort();
        per_subject.insert((*subject_id).to_owned(), json!({
            "book": rig.sql("SELECT * FROM sb_book_item WHERE subject_id = $s ORDER BY id;", json!({"s": subject_id}))[0],
            "depth_sources": win(host, "sourcebook.depth.sources", json!({"subject_id": subject_id}), None),
            "get": cmd(host, "sourcebook.subject.get", json!({"subject_id": subject_id}), None).unwrap(),
            "list_row": listed["subjects"].as_array().unwrap().iter().find(|e| e["subject_id"] == *subject_id),
            "lookup": looked["rows"][i],
            "counting_links": links,
        }));
    }
    quiet(host);
    let mut per_event = serde_json::Map::new();
    for event_id in events {
        per_event.insert((*event_id).to_owned(), json!({
            "cell": rig.sql("SELECT * OMIT id FROM ONLY type::record('sb_cell', $k);", json!({"k": event_id}))[0],
            "depth_event": win(host, "sourcebook.depth.event", json!({"event_id": event_id}), None),
        }));
    }
    let mut out = json!({
        "subjects": per_subject, "events": per_event,
        "books": rig.sql("SELECT * FROM sb_book_item ORDER BY id;", json!({}))[0],
        "walks": rig.sql("SELECT * OMIT id, rev FROM sb_walk ORDER BY walk_key;", json!({}))[0],
        "out_of_reach": win(host, "sourcebook.depth.out_of_reach", json!({"subject_id": null, "query": null}), None),
        "status": cmd(host, "sourcebook.status", json!({}), None).unwrap(),
        "counting_links": counting.len(),
    });
    strip(&mut out);
    out
}

fn check(host: &Host) {
    let started = win(host, "sourcebook.depth.check", json!({}), Some(&new_op()));
    assert_eq!(wait(host, &started["run_id"])["state"], "done");
    quiet(host);
    std::thread::sleep(Duration::from_millis(5_200)); // the status counts are shared for 5,000 ms
}

fn event(host: &Host, name: &str, day: u32, subject_id: &str) -> String {
    let day = format!("{}-{:02}-{:02}", day / 10_000, day / 100 % 100, day % 100);
    let made = win(host, "sourcebook.calendar.event.define", json!({"event_id": null, "name": name, "other_names": [], "kind": "fansign",
        "when": {"start": {"value": day, "precision": "date", "timezone": null, "basis": null, "confidence": null}, "end": null},
        "zone": null, "venue": "KSPO Dome", "city": "Seoul", "subject_ids": [subject_id]}), Some(&new_op()));
    made["event_id"].as_str().unwrap().to_owned()
}

fn sources_listed(host: &Host, subject_id: &str) -> (u64, u64) {
    let listed = cmd(host, "sourcebook.subjects.list", json!({}), None).unwrap();
    let row = listed["subjects"].as_array().unwrap().iter().find(|e| e["subject_id"] == subject_id).unwrap().clone();
    (row["sources"].as_u64().unwrap(), row["sources_listed"].as_u64().unwrap())
}

#[test]
fn wp0373_listings_change_no_book_colour_or_count() {
    let _serial = serial();
    let (rig, host) = rig_host("wp0373_invariance");
    let seed = Seed::now();
    let fixture = |name: &str, n: usize| -> Sub {
        let sub = new_sub(&rig, "youtube", &format!("https://www.youtube.com/@wp0373{name}/videos"), &format!("{name} fixture"), seed.at(-900, 0));
        let dates = [-647, -500, -300, -176, -120, -30];
        publish(&rig, &sub, seed.at(-7, 0), &items("youtube", &format!("wp0373{name}"), n, |i| Some(seed.at(dates[i], 0)), &[]), Receipt::Complete);
        sub
    };
    let (full, other, chan) = (fixture("full", 6), fixture("other", 4), fixture("chan", 4));
    let subscription_bytes = || serde_json::to_vec(&rig.sql("SELECT * FROM youtube_subscription ORDER BY id;", json!({}))[0]).unwrap();
    let before_bytes = subscription_bytes();
    assert_eq!(count(&rig,"youtube_subscription"), 3);
    // Summer has one linked subscription and is in a group. A, B, a second group and its member
    // (named so that every fixture title names her) have none.
    let group = subject(&host, "group", &[("Invariance group", true)]);
    let summer = subject(&host, "person", &[("Invariance Summer", true)]);
    member(&host, &group, &summer, true);
    let (a, b) = (subject(&host, "person", &[("Person A", true)]), subject(&host, "person", &[("Person B", true)]));
    let (g, m) = (subject(&host, "group", &[("Group G", true)]), subject(&host, "person", &[("Title", true)]));
    member(&host, &g, &m, true);
    let (service, profile) = source_of(&host, &full.id);
    link(&host, &summer, &[(&service, &profile)], true);
    let events = [event(&host, "Invariance event", seed.day(-176), &summer), event(&host, "B event", seed.day(-176), &b), event(&host, "G event", seed.day(-120), &g)];
    let events: Vec<&str> = events.iter().map(String::as_str).collect();
    let everyone = [summer.as_str(), group.as_str(), a.as_str(), b.as_str(), g.as_str(), m.as_str()];
    sync(&host, None);
    check(&host);
    let before = picture(&rig, &host, &everyone, &events);
    let cell = &before["events"][events[0]]["cell"];
    assert_eq!((cell["colour"].as_str(), cell["n"].as_u64(), cell["m"].as_u64()), (Some("green"), Some(1), Some(1)), "the fixture is measured: {cell}");
    assert_eq!((before["books"].as_array().unwrap().len(), before["status"]["items_in_books"].as_u64(), before["status"]["sources_out_of_reach"].as_u64(), before["counting_links"].as_u64()), (6, Some(6), Some(0), Some(1)));
    assert_eq!(before["subjects"][&summer]["depth_sources"]["counts"], json!({"reachable": 1, "out_of_reach": 0, "read_to_end": 1}));
    assert_eq!((before["subjects"][&summer]["get"]["subject"]["sources"].clone(), before["subjects"][&summer]["lookup"]["sources_linked"].clone()), (json!(1), json!(1)));

    // Agents and the operator add sources of every kind: to her and to her group (also the channel
    // of a subscription nobody linked, which would bring four items into her book if it counted),
    // the channel of a third subscription to B and to group G, and 65 pages to A.
    let seq = last_seq(&host);
    let other_channel = add(&host, "seat-1", &summer, "account", "https://www.youtube.com/@wp0373other/videos", Some("found")).unwrap();
    assert_eq!((other_channel["created"].clone(), other_channel["linked"].clone()), (json!(true), json!(true)));
    for (subject_id, kind, link) in [
        (&summer, "site", "https://fan.example.com"), (&summer, "page", "https://fan.example.com/summer"), (&summer, "video", "https://www.youtube.com/watch?v=zzzzzzzzzzz"),
        (&summer, "account", "https://x.com/summer_fansite"), (&summer, "account", "https://weibo.com/u/7777"), (&summer, "account", "https://www.instagram.com/summer.unofficial/"),
        (&group, "site", "https://group.example.org"), (&group, "account", "https://x.com/group_fansite"), (&group, "account", "https://www.tiktok.com/@group.clips"),
        (&b, "account", "https://www.youtube.com/@wp0373chan/videos"),
    ] {
        assert_eq!(add(&host, "seat-1", subject_id, kind, link, None).unwrap()["linked"], true, "{kind} {link}");
    }
    let chan_key = voxvulgi_subjects::source_key("youtube:@wp0373chan/videos");
    assert_eq!(add(&host, "seat-2", &g, "account", "https://www.youtube.com/@wp0373chan/videos", Some("the group's")).unwrap(), json!({"source_key": chan_key, "service": "youtube", "created": false, "linked": true, "state": "listed", "site_key": null, "hint": null}));
    assert_eq!(typed(&host, &summer, "page", "https://blog.example.net/summer", None).unwrap()["created"], true);
    assert_eq!(kinds_after(&host, seq).len(), 25, "twelve new sources (a definition and a link each) and one more link");
    for n in 0..65 {
        assert_eq!(typed(&host, &a, "page", &format!("https://fan.example.com/a/{n}"), None).unwrap()["linked"], true, "{n}");
    }
    // The channel of her own linked subscription is known already: left as it is, nothing written, a hint.
    let seq = last_seq(&host);
    let known = add(&host, "seat-1", &group, "account", "https://www.youtube.com/@wp0373full/videos", None).unwrap();
    assert_eq!((known["created"].clone(), known["linked"].clone(), known["hint"].clone(), last_seq(&host)), (json!(false), json!(false), json!(HINT_KNOWN), seq));
    sync(&host, None);
    check(&host);
    let after = picture(&rig, &host, &everyone, &events);
    for part in ["subjects", "events", "books", "walks", "out_of_reach", "status", "counting_links"] {
        assert_eq!(after[part], before[part], "{part} moved");
    }
    assert_eq!((sources_listed(&host, &summer), sources_listed(&host, &group), sources_listed(&host, &a), sources_listed(&host, &b), sources_listed(&host, &g)), ((1, 8), (0, 3), (0, 65), (0, 1), (0, 1)));
    assert_eq!(list(&host, "sourcebook.sources.list", json!({"subject_id": summer}))["rows"].as_array().unwrap().len(), 12, "her subscription, the eight added to her and the group's three");
    verified_equal(&host);

    // The operator links that third subscription to A only (65 listings do not stand in the way):
    // A's book fills; B, group G and its member, who only have the listing, are as before.
    let (service, profile) = source_of(&host, &chan.id);
    let linked = link(&host, &a, &[(&service, &profile)], true);
    assert_eq!(linked["changed"], json!([chan_key]), "{linked}");
    sync(&host, None);
    check(&host);
    let now = picture(&rig, &host, &everyone, &events);
    for subject_id in [&summer, &group, &b, &g, &m] {
        assert_eq!(now["subjects"][subject_id], before["subjects"][subject_id], "{subject_id} moved");
    }
    assert_eq!(now["events"], before["events"], "no cell and no event depth moved");
    assert_eq!((now["subjects"][&a]["book"].as_array().unwrap().len(), now["subjects"][&a]["get"]["subject"]["sources"].clone(), now["subjects"][&a]["lookup"]["sources_linked"].clone(), sources_listed(&host, &a)), (4, json!(1), json!(1), (1, 65)));
    let mut expected_status = before["status"].clone();
    for number in ["items_in_books", "items_no_event_yet"] {
        expected_status[number] = json!(before["status"][number].as_u64().unwrap() + 4);
    }
    assert_eq!((now["status"].clone(), now["counting_links"].as_u64(), now["out_of_reach"].clone()), (expected_status, Some(2), before["out_of_reach"].clone()), "only A's four items are new");
    for (subject_id, by) in [(&b, "seat-1"), (&g, "seat-2")] {
        let row = link_row(&rig, subject_id, &chan_key);
        assert_eq!((row["linked"].clone(), row["listing"].clone(), row["added_by"].clone()), (json!(true), json!(true), json!(by)), "still a listing");
    }
    assert_eq!(link_row(&rig, &a, &chan_key)["listing"], Value::Null, "the operator's link is no listing");

    // The operator links the subscription an agent listed for her, on her own page: that listing
    // becomes a link that counts (the mark is cleared, who added it stays), is measured and fills her book.
    let seq = last_seq(&host);
    let (service, profile) = source_of(&host, &other.id);
    let linked = link(&host, &summer, &[(&service, &profile)], true);
    assert_eq!(linked["changed"], json!([other_channel["source_key"]]), "a listing that starts to count is a change: {linked}");
    assert_eq!(kinds_after(&host, seq).iter().filter(|k| *k == "source.link").count(), 1);
    let row = link_row(&rig, &summer, other_channel["source_key"].as_str().unwrap());
    assert_eq!((row["linked"].clone(), row["listing"].clone(), row["added_by"].clone(), row["note"].clone()), (json!(true), json!(false), json!("seat-1"), json!("found")));
    sync(&host, None);
    check(&host);
    let last = picture(&rig, &host, &everyone, &events);
    let cell = &last["events"][events[0]]["cell"];
    assert_eq!((cell["m"].as_u64(), last["subjects"][&summer]["book"].as_array().unwrap().len(), sources_listed(&host, &summer)), (Some(2), 10, (2, 7)), "{cell}");
    assert_eq!(last["subjects"][&summer]["depth_sources"]["counts"]["reachable"], 2);
    for subject_id in [&b, &g, &m] {
        assert_eq!(last["subjects"][subject_id], before["subjects"][subject_id], "{subject_id} moved");
    }
    assert_eq!(subscription_bytes(), before_bytes);
    // her group's page shows her as a member with her new numbers; nothing of the group's own moved
    for part in ["book", "depth_sources", "list_row", "lookup", "counting_links"] {
        assert_eq!(last["subjects"][&group][part], before["subjects"][&group][part], "the group's {part} moved");
    }
    verified_equal(&host);
    host.shutdown(Duration::from_secs(2));
}

#[test]
fn wp0373_adoption_over_a_listed_account() {
    let _serial = serial();
    let (rig, host) = rig_host("wp0373_adoption");
    let summer = subject(&host, "person", &[("Adoption Summer", true)]);
    quiet(&host);
    // A seat lists an X account an old job also names (the fixture roster's Summer_Fan_01).
    let listed = with_now(T0, || add(&host, "seat-1", &summer, "account", "https://x.com/Summer_Fan_01", Some("her fansite"))).unwrap();
    let key = voxvulgi_subjects::source_key("x:@summer_fan_01");
    assert_eq!((listed["source_key"].clone(), listed["state"].clone(), listed["created"].clone()), (json!(key), json!("out_of_reach"), json!(true)));
    let before = (cmd(&host, "sourcebook.status", json!({}), None).unwrap()["sources_out_of_reach"].clone(), win(&host, "sourcebook.depth.sources", json!({"subject_id": summer}), None)["counts"].clone());
    assert_eq!(before, (json!(0), json!({"reachable": 0, "out_of_reach": 0, "read_to_end": 0})));
    // The old job is brought in through the product's own path.
    let job = adopt_fixture::build(&rig.root.join("jobs"), 0);
    let bring_in = || {
        let started = cal(&host, "sourcebook.adopt.preview", json!({"job_root": job.task_dir.to_string_lossy()}), None, Surface::Window).unwrap();
        let preview = wait(&host, &started["run_id"]);
        assert_eq!(preview["state"], "done", "{preview}");
        let start = json!({"preview_run_id": preview["run_id"], "report_hash": preview["report"]["report_hash"], "copy_allowed": false, "include_unlisted": false, "book_subject_id": null});
        let run = cal(&host, "sourcebook.adopt.start", start, Some(&new_op()), Surface::Window).unwrap();
        assert_eq!(wait(&host, &run["run_id"])["state"], "done");
        quiet(&host);
    };
    let seq = last_seq(&host);
    bring_in();
    assert_eq!(kinds_after(&host, seq).iter().filter(|k| *k == "source.def").count(), 3, "the three accounts of the roster, hers among them");
    // Her account is the old job's now and keeps who listed it first; the line and the row agree.
    let row = record(&rig, "sb_source", &key, &["via", "state", "added_by", "added_at_ms", "added_verified", "rev"]);
    assert_eq!((row["via"].clone(), row["state"].clone(), row["added_by"].clone(), row["added_at_ms"].clone(), row["added_verified"].clone(), row["rev"].clone()),
        (json!("old_job"), json!("out_of_reach"), json!("seat-1"), json!(T0), json!(true), json!(2)));
    verified_equal(&host);
    // The seat's link is still a listing: nothing of her depth, her sources number or her page's sources moved.
    assert_eq!(link_row(&rig, &summer, &key)["listing"], true);
    assert_eq!(win(&host, "sourcebook.depth.sources", json!({"subject_id": summer}), None)["counts"], before.1);
    let got = cmd(&host, "sourcebook.subject.get", json!({"subject_id": summer}), None).unwrap();
    assert_eq!((got["sources"].clone(), got["subject"]["sources"].clone(), got["subject"]["sources_listed"].clone()), (json!([]), json!(0), json!(1)));
    quiet(&host);
    std::thread::sleep(Duration::from_millis(5_200));
    assert_eq!(cmd(&host, "sourcebook.status", json!({}), None).unwrap()["sources_out_of_reach"], 3, "the old job's three accounts");
    // A second bring-in of the same job defines nothing again.
    let (seq, rev) = (last_seq(&host), row["rev"].clone());
    bring_in();
    assert!(!kinds_after(&host, seq).iter().any(|k| k == "source.def"), "{:?}", kinds_after(&host, seq));
    assert_eq!(record(&rig, "sb_source", &key, &["rev"])["rev"], rev);
    verified_equal(&host);
    // The operator links the old job's account on her page: the listing becomes a link that counts.
    let linked = link(&host, &summer, &[("x", "x:@summer_fan_01")], true);
    assert_eq!(linked["changed"], json!([key]), "{linked}");
    quiet(&host);
    assert_eq!((link_row(&rig, &summer, &key)["listing"].clone(), win(&host, "sourcebook.depth.sources", json!({"subject_id": summer}), None)["counts"]["out_of_reach"].clone()), (json!(false), json!(1)));
    verified_equal(&host);
    host.shutdown(Duration::from_secs(2));
}

/// The added sources, their links and what the lists answer, sorted (independent reads).
fn added_facts(rig: &Rig, host: &Host, subjects: &[&str]) -> Value {
    let read = |sql: &str| {
        let mut rows = rig.sql(sql, json!({}))[0].as_array().cloned().unwrap_or_default();
        rows.sort_by_key(|r| r.to_string());
        json!(rows)
    };
    let mut lists = json!({
        "sources": subjects.iter().map(|s| list(host, "sourcebook.sources.list", json!({"subject_id": s}))).collect::<Vec<_>>(),
        "all": list(host, "sourcebook.sources.list", json!({})),
        "sites": list(host, "sourcebook.sites.list", json!({})),
    });
    strip(&mut lists);
    json!({
        "sources": read("SELECT VALUE [source_key, service, profile_link, type::of(profile_link), label, type::of(label), via, state, added_by ?? NULL, type::of(added_by), added_at_ms ?? NULL, added_verified ?? NULL] FROM sb_source;"),
        "links": read("SELECT VALUE [subject_id, source_key, linked, added_by ?? NULL, added_at_ms ?? NULL, note ?? NULL, type::of(note), added_verified ?? NULL, added_via ?? NULL, listing ?? NULL] FROM sb_source_link;"),
        "lists": lists,
    })
}

fn assert_restored_listings(restored: &Value, mut expected: Value) {
    // VV-0373-TD-004: the source survives, but its derived sb_site row is not journaled.
    for site in expected["lists"]["sites"]["rows"].as_array_mut().unwrap() {
        assert_eq!(site["revision"], 1);
        site["revision"] = json!(0);
    }
    assert_eq!(restored, &expected, "sources, links, provenance, notes, listing marks and lists");
}

fn restore_into(host: &Host, command: &str, source: &std::path::Path) -> Value {
    let run = run_to_end(host, command, json!({"source_dir": source}), command.ends_with(".run").then(new_op).as_deref());
    assert_eq!(run["state"], "done", "{run}");
    wait_run(host, &run["report"]["book_sync_run_id"]);
    run["report"].clone()
}

#[test]
fn wp0373_merge_and_restore_keep_added_facts() {
    let _serial = serial();
    let a = Rig::memory("wp0373_merge_a");
    let (host, _) = a.host();
    let sub = Sub::new("youtube", "https://www.youtube.com/@wp0373merge/videos", "merge channel");
    walks_fixture::archiver_fixture::subscription(a.port(), &sub);
    let (from, into) = (subject(&host, "person", &[("Merge from", true)]), subject(&host, "person", &[("Merge into", true)]));
    let (service, profile) = source_of(&host, &sub.id);
    let channel_key = voxvulgi_subjects::source_key(&profile);
    link(&host, &from, &[(&service, &profile)], true);
    let key_of = |v: &Value| v["source_key"].as_str().unwrap().to_owned();
    let (moved, shared, counted) = with_now(T0, || {
        // From: a listing only she has, a listing both have, and a listed account.
        let moved = key_of(&add(&host, "seat-1", &from, "site", "https://fan.example.com", Some("2004-02-29")).unwrap());
        let shared = key_of(&add(&host, "seat-1", &from, "page", "https://fan.example.com/both", Some("from's note")).unwrap());
        let counted = key_of(&add(&host, "seat-2", &from, "account", "https://x.com/merge_fansite", Some("a:b")).unwrap());
        // Into: her own listing of the shared page, and her own listing of the channel From has linked.
        with_now(T0 + 1_000, || {
            call(&host, "codex.agent-3", false, Surface::Bridge, "sourcebook.source.add", add_input(&into, "page", "https://fan.example.com/both", Some("into's note"))).unwrap();
        });
        (moved, shared, counted)
    });
    // Into lists the channel herself: not through source.add (it is a subscription source), so the
    // operator's unlinked-then-listed case is made with the planner's own state: a listing row.
    a.write("UPSERT type::record('sb_source_link', $k) MERGE {subject_id: $s, source_key: $key, linked: true, listing: true, added_by: string::slice($by, 1), added_at_ms: 5, added_verified: true, added_via: 'agent', note: NULL, rev: 1, sync: {}} RETURN NONE;",
        json!({"k": link_key(&into, &channel_key), "s": into, "key": channel_key, "by": "~seat-9"}));
    settle(&host);
    let listing = |by: &str, at: i64, verified: bool, note: Value, listing: bool| json!({"linked": true, "listing": listing, "added_by": by, "added_at_ms": at, "added_verified": verified, "added_via": "agent", "note": note});
    let row = |subject_id: &str, key: &str| { let mut r = link_row(&a, subject_id, key); r.as_object_mut().unwrap().remove("rev"); r };

    // Merge From into Into.
    let merge = run_to_end(&host, "sourcebook.subject.retire", json!({"subject_id": from, "into_subject_id": into}), Some(&new_op()));
    assert_eq!((merge["state"].clone(), merge["report"]["links_moved"].clone()), (json!("done"), json!(4)), "{merge}");
    settle(&host);
    // A listing moves as a listing with who added it and its note; where both listed, Into's own
    // facts stay; From's linked channel makes Into's listing of it count, with Into's facts kept.
    assert_eq!(row(&into, &moved), listing("seat-1", T0, true, json!("2004-02-29"), true));
    assert_eq!(row(&into, &shared), listing("codex.agent-3", T0 + 1_000, false, json!("into's note"), true));
    assert_eq!(row(&into, &counted), listing("seat-2", T0, true, json!("a:b"), true));
    assert_eq!(row(&into, &channel_key), listing("seat-9", 5, true, Value::Null, false));
    for key in [&moved, &shared, &counted, &channel_key] {
        assert_eq!(link_row(&a, &from, key)["linked"], false, "From's links are detached");
    }
    assert_eq!(row(&from, &moved)["note"], "2004-02-29", "a detached link keeps its facts");
    assert_eq!((sources_listed(&host, &into), win(&host, "sourcebook.depth.sources", json!({"subject_id": into}), None)["counts"]["reachable"].clone()), ((1, 3), json!(1)));
    verified_equal(&host);
    let merged = added_facts(&a, &host, &[&into]);

    // Undo puts every link back as it was: From's listings linked again as listings, Into's own as before.
    assert_eq!(run_to_end(&host, "sourcebook.bulk.undo", json!({"run_id": merge["run_id"]}), Some(&new_op()))["state"], "done");
    settle(&host);
    assert_eq!(row(&from, &moved), listing("seat-1", T0, true, json!("2004-02-29"), true));
    assert_eq!(row(&from, &shared), listing("seat-1", T0, true, json!("from's note"), true));
    assert_eq!(link_row(&a, &from, &channel_key)["listing"], Value::Null);
    assert_eq!((link_row(&a, &into, &moved)["linked"].clone(), link_row(&a, &into, &moved)["note"].clone()), (json!(false), json!("2004-02-29")));
    assert_eq!(row(&into, &shared), listing("codex.agent-3", T0 + 1_000, false, json!("into's note"), true));
    assert_eq!(row(&into, &channel_key), listing("seat-9", 5, true, Value::Null, true), "Into's listing of the channel is a listing again");
    assert_eq!((sources_listed(&host, &from), sources_listed(&host, &into)), ((1, 3), (0, 2)));
    verified_equal(&host);

    // Merge again, then restore the copy into a fresh profile: the merged facts come back.
    let again = run_to_end(&host, "sourcebook.subject.retire", json!({"subject_id": from, "into_subject_id": into}), Some(&new_op()));
    assert_eq!(again["state"], "done", "{again}");
    settle(&host);
    assert_eq!(added_facts(&a, &host, &[&into]), merged, "the same merge gives the same facts");
    verified_equal(&host);
    host.shutdown(Duration::from_secs(2));
    let b = Rig::memory("wp0373_merge_b");
    let (host_b, _) = b.host();
    let source = b.paths.base_dir.join("copy_of_a");
    copy_folder(&primary_of(&a), &source);
    restore_into(&host_b, "sourcebook.restore.run", &source);
    settle(&host_b);
    let mut restored = added_facts(&b, &host_b, &[&into]);
    let mut linked = merged.clone();
    for facts in [&mut linked, &mut restored] {
        facts["links"].as_array_mut().unwrap().retain(|l| l[2] == true);
    }
    // Into's listing of the channel was written into A as a row (no line of its own before the
    // merge); its facts are in the copy from the merge's line on.
    assert_restored_listings(&restored, linked);
    verified_equal(&host_b);
    host_b.shutdown(Duration::from_secs(2));
}

#[test]
fn wp0373_restore_brings_added_sources_back() {
    let _serial = serial();
    // Profile A: a group and a person; an agent adds a site with a date-shaped note, a page with a
    // record-shaped note to the group, an X account; the operator types a video in; one listing is
    // unlinked, one unlinked and put back by the operator with a new note.
    let a = Rig::memory("wp0373_restore_a");
    let (host_a, _) = a.host();
    let group = subject(&host_a, "group", &[("Restore toolbox group", true)]);
    let summer = subject(&host_a, "person", &[("Restore toolbox Summer", true)]);
    member(&host_a, &group, &summer, true);
    // each add a millisecond after the one before, so "who added a site first" has one answer
    let step = std::cell::Cell::new(0);
    let at = |work: &dyn Fn() -> Value| { step.set(step.get() + 1); with_now(T0 + step.get(), work) };
    at(&|| add(&host_a, "codex:agent1", &summer, "site", "http://localhost:8080/gallery", Some("2004-02-29")).unwrap());
    at(&|| add(&host_a, "codex:agent1", &group, "page", "https://fan.example.com/group?p=1", Some("a:b")).unwrap());
    at(&|| add(&host_a, "seat-2", &summer, "account", "https://x.com/summer_fansite", Some("0f8fad5b-d9cb-469f-a165-70867728950e")).unwrap());
    at(&|| add(&host_a, "seat-2", &summer, "page", "https://fan.example.com/gone", Some("unlinked later")).unwrap());
    at(&|| add(&host_a, "seat-2", &summer, "page", "https://fan.example.com/back", Some("first")).unwrap());
    at(&|| call(&host_a, "codex.agent-3", false, Surface::Bridge, "sourcebook.source.add", add_input(&summer, "page", "https://fan.example.com/declared", Some("by a token caller"))).unwrap());
    at(&|| typed(&host_a, &summer, "video", "https://tv.example.com/v/1", Some("typed in")).unwrap());
    link(&host_a, &summer, &[("page", "page:https://fan.example.com/gone"), ("page", "page:https://fan.example.com/back")], false);
    assert_eq!(at(&|| add(&host_a, "seat-3", &summer, "page", "https://fan.example.com/back", Some("not by a seat")).unwrap())["hint"], HINT_REMOVED);
    assert_eq!(at(&|| typed(&host_a, &summer, "page", "https://fan.example.com/back", Some("second")).unwrap())["linked"], true);
    settle(&host_a);
    let facts_a = added_facts(&a, &host_a, &[&summer, &group]);
    assert_eq!(facts_a["sources"].as_array().unwrap().len(), 7);
    assert_eq!(count(&a, "sb_site"), 2);
    verified_equal(&host_a);
    // MT-02 (F13 e): A is paused; the switch is one row outside the safety copy
    let state = |host: &Host| call(host, "operator", true, Surface::Window, "sourcebook.fetch.state", json!({})).unwrap();
    assert_eq!(call(&host_a, "operator", true, Surface::Window, "sourcebook.fetch.pause", json!({"paused": true})).unwrap(), json!({"paused": true}));
    assert_eq!(state(&host_a)["paused"], true);
    host_a.shutdown(Duration::from_secs(2));

    // A fresh profile B, restored from a copy of A's safety copy.
    let b = Rig::memory("wp0373_restore_b");
    let (host_b, _) = b.host();
    let source = b.paths.base_dir.join("copy_of_a");
    copy_folder(&primary_of(&a), &source);
    let seen = restore_into(&host_b, "sourcebook.restore.preview", &source);
    let before = last_seq(&host_b);
    let report = restore_into(&host_b, "sourcebook.restore.run", &source);
    for kind in ["source.def", "source.link"] {
        assert_eq!(report["per_kind"][kind], seen["per_kind"][kind], "{kind}: the preview's counts are the run's");
    }
    settle(&host_b);
    let mut facts_b = added_facts(&b, &host_b, &[&summer, &group]);
    // A's unlinked link has no row in B (the fill rule writes only linked links); everything else is equal.
    let unlinked = |facts: &Value| facts["links"].as_array().unwrap().iter().filter(|l| l[2] == false).count();
    assert_eq!((unlinked(&facts_a), unlinked(&facts_b)), (1, 0));
    let mut linked_a = facts_a.clone();
    for facts in [&mut linked_a, &mut facts_b] {
        facts["links"].as_array_mut().unwrap().retain(|l| l[2] == true);
    }
    assert_restored_listings(&facts_b, linked_a);
    let links: Vec<(String, String, String, bool, Value)> = facts_b["links"].as_array().unwrap().iter()
        .map(|l| (l[5].as_str().unwrap().to_owned(), l[6].as_str().unwrap().to_owned(), l[3].as_str().unwrap().to_owned(), l[7].as_bool().unwrap(), l[9].clone())).collect();
    for (note, by, verified) in [("2004-02-29", "codex:agent1", true), ("a:b", "codex:agent1", true), ("0f8fad5b-d9cb-469f-a165-70867728950e", "seat-2", true), ("second", "seat-2", true),
        ("by a token caller", "codex.agent-3", false), ("typed in", "operator", true)] {
        assert!(links.contains(&(note.to_owned(), "string".to_owned(), by.to_owned(), verified, json!(true))), "{note} by {by} in {links:?}");
    }
    // A's pause does not come with its safety copy: the restored profile is not paused.
    assert_eq!(state(&host_b), json!({"paused": false, "actor": null, "verified": null, "updated_at_ms": null}));
    // The site rows are not in the safety copy: the list is rebuilt from the sources; no budget row comes back.
    assert_eq!((count(&b, "sb_site"), day_rows(&b).len()), (0, 0));
    assert_eq!(facts_b["lists"]["sites"]["rows"].as_array().unwrap().iter().map(|r| r["site_key"].as_str().unwrap()).collect::<Vec<_>>(), ["fan.example.com", "localhost:8080"]);
    let lines = host_b.journal().unwrap().lines_after(before, u64::MAX).unwrap();
    assert!(lines.iter().filter(|l| l.kind.as_str() == "source.link").all(|l| l.actor == "restore" && l.after["listing"] == true && l.after["added_by"].is_string()), "restored links keep who added them in their line");
    verified_equal(&host_b);
    // A second restore adds nothing; an add in B after the restore sees the restored source. A pause set in B
    // before that restore is kept by it (a restore does not touch the switch).
    assert_eq!(call(&host_b, "operator", true, Surface::Window, "sourcebook.fetch.pause", json!({"paused": true})).unwrap(), json!({"paused": true}));
    let last = last_seq(&host_b);
    restore_into(&host_b, "sourcebook.restore.run", &source);
    assert_eq!(last_seq(&host_b), last, "a second restore adds no line");
    assert_eq!((state(&host_b)["paused"].clone(), state(&host_b)["actor"].clone()), (json!(true), json!("operator")));
    let again = with_now(T0, || add(&host_b, "seat-9", &summer, "site", "http://localhost:8080", None)).unwrap();
    assert_eq!((again["created"].clone(), again["linked"].clone()), (json!(false), json!(true)));
    assert_eq!(last_seq(&host_b), last);
    host_b.shutdown(Duration::from_secs(2));
}

#[test]
fn wp0373_seat_timeline_create_only() {
    let _serial = serial();
    let (rig, host) = rig_host("seat_timeline");
    let define = "sourcebook.subject.define";
    let event = "sourcebook.calendar.event.define";
    let seat = |cmd, input| call(&host, "seat-1", true, Surface::Bridge, cmd, input);
    let subject = json!({"kind":"person", "names":[{"name":"Summer","match":true}], "expected_rev":0});
    let id = seat(define, subject.clone()).unwrap()["subject_id"].clone();
    assert!(id.is_string());
    assert_eq!(seat(define, subject.clone()).unwrap()["similar"][0]["subject_id"], id);
    for (field, value) in [("subject_id",id.clone()),("expected_rev",json!(1)),("confirm_duplicate",json!(true))] {
        let mut edit = subject.clone();
        edit[field] = value;
        assert_eq!(seat(define, edit).unwrap_err().code, ErrorCode::NotPermitted);
    }
    let input = json!({"event_id":null, "name":"Gocheok first pitch", "kind":"press", "expected_rev":0,
        "when":{"start":{"value":"2026-04-12","precision":"date","timezone":null,"basis":null,"confidence":null},"end":null},
        "city":"Seoul", "subject_ids":[id]});
    let first = seat(event, input.clone()).unwrap();
    assert_eq!(first["created"], true);
    quiet(&host);
    let repeat = call(&host, "seat-2", true, Surface::Bridge, event, input.clone()).unwrap();
    assert_eq!(repeat["event_id"], first["event_id"]);
    assert_eq!(repeat["created"], false);
    for (field, value, code) in [
        ("event_id",first["event_id"].clone(),ErrorCode::NotPermitted),
        ("expected_rev",json!(1),ErrorCode::NotPermitted),
        ("subject_ids",json!([]),ErrorCode::InvalidInput),
        ("city",json!("Different"),ErrorCode::RevConflict),
    ] {
        let mut edit = input.clone();
        edit[field] = value;
        assert_eq!(seat(event, edit).unwrap_err().code, code, "{field}");
    }
    let key = first["event_id"].as_str().unwrap().to_owned();
    let row = voxvulgi_calendar::rows::event_map(rig.port(), &[key.clone()]).unwrap().remove(&key).unwrap();
    assert_eq!(row.city.as_deref(), Some("Seoul"));
    assert_eq!(row.def_source.as_deref(), Some("agent"));
    assert_eq!(row.actor.as_deref(), Some("seat-1"));
    assert_eq!(row.rev, 1);
    host.shutdown(Duration::from_secs(2));
}

#[test]
fn wp0374_shared_findings_survive_a_second_host_without_linking_or_closing_jobs() {
    let _serial = serial();
    let (rig, host) = rig_host("wp0374_shared");
    let summer = subject(&host, "person", &[("Summer", true)]);
    let other = subject(&host, "person", &[("Other member", true)]);
    quiet(&host);
    with_now(T0, || {
        let sites = "sourcebook.sites.list";
        let write = "sourcebook.site.finding";
        let hint = list(&host, sites, json!({"site_key":"www.xportsnews.com"}))["rows"][0].clone();
        assert!(hint["historical_hint"].as_str().unwrap().contains("thm_"));
        assert_eq!(hint["pages"], 0);
        assert!(hint["last_visit_ms"].is_null());
        assert_eq!(hint["findings"], json!([]));
        assert_eq!(list(&host, sites, json!({}))["rows"], json!([]));
        let seeds = list(&host, sites, json!({"include_hints":true}));
        for &(name, text) in voxvulgi_subjects::site::HINTS {
            assert!(seeds["rows"].as_array().unwrap().iter().any(|r| r["site_key"] == name && r["historical_hint"] == text));
        }
        assert_eq!(count(&rig, "sb_site"), 0);

        let site = "press.example.com";
        let url = "https://press.example.com/gallery/1";
        assert_eq!(call(&host, "seat-1", true, Surface::Bridge, write, json!({
            "site_key":site,"revision":0,"evidence_url":url,"locale":"ko-KR","pagination":"Page links"
        })).unwrap_err().code, ErrorCode::NotFound);
        add(&host, "seat-1", &summer, "page", url, None).unwrap();
        rig.write("UPDATE sb_site SET pages = 3, pictures_new = 5, pictures_known = 2 RETURN NONE;
            UPSERT type::record('sb_host', $key) CONTENT {host: 'press.example.com', wait_until_ms: $until} RETURN NONE;",
            json!({"key":voxvulgi_gates::pace::host_record_key(site),"until":T0 + 600_000}));
        let lookup = |host: &Host| call(host, "seat-2", true, Surface::Bridge, sites, json!({"site_key":site})).unwrap()["rows"][0].clone();
        let report = |host: &Host, id: &str| list(host, "sourcebook.dig.report", json!({"subject_id":id}));
        let original = report(&host, &summer);
        let before = lookup(&host);
        assert_eq!(before["wait_until_ms"], T0 + 600_000);
        let input = json!({"site_key":site,"revision":before["revision"],"evidence_url":url,"locale":"ko-KR",
            "account":"pressdesk","aliases":["보도사진"],"tags":["press"],"original_rule":"Use the full image link",
            "pagination":"Next page link","dead_end":"Archive ends on page 2"});
        let saved = list(&host, write, input.clone());
        assert_eq!(saved["created"], true);
        let replay = list(&host, write, input.clone());
        assert_eq!(replay["created"], false);
        assert_eq!(replay["revision"], saved["revision"]);
        let observed = lookup(&host);
        assert_eq!(observed["revision"], before["revision"].as_u64().unwrap() + 1);
        assert_eq!(observed["findings"].as_array().unwrap().len(), 1);
        let first = &observed["findings"][0];
        for key in ["evidence_url","locale","account","aliases","tags","original_rule","pagination","dead_end"] {
            assert_eq!(first[key], input[key], "{key}");
        }
        assert_eq!(first["actor"], "seat-1");
        assert_eq!(first["verified"], true);
        assert_eq!(first["checked_at_ms"], T0);
        let submit = |data| call(&host, "seat-2", true, Surface::Bridge, write, data);
        let mut next = input.clone();
        next["pagination"] = json!("Numbered links");
        assert_eq!(submit(next.clone()).unwrap_err().code, ErrorCode::RevConflict);
        next["revision"] = observed["revision"].clone();
        let mut foreign = next.clone();
        foreign["evidence_url"] = json!("https://other.example.com/gallery/1");
        assert_eq!(submit(foreign).unwrap_err().code, ErrorCode::InvalidInput);
        assert_eq!(lookup(&host), observed);
        submit(next).unwrap();
        host.shutdown(Duration::from_secs(2));

        let (again, _) = rig.host();
        let shared = lookup(&again);
        assert_eq!(shared["findings"].as_array().unwrap().len(), 2);
        assert!(shared["findings"].as_array().unwrap().contains(first));
        assert!(shared["findings"].as_array().unwrap().iter().any(|r| r["actor"] == "seat-2" && r["pagination"] == "Numbered links"));
        for field in ["pages","pictures_new","pictures_known","wait_until_ms","last_visit_ms","sources"] {
            assert_eq!(shared[field], before[field], "{field}");
        }
        let lead = call(&again, "seat-2", true, Surface::Bridge, "sourcebook.branch.save", json!({
            "subject_id":other,"market":"KR","locale":first["locale"],"query":"다른 멤버","alias":"Other member",
            "criterion":"press","site_key":shared["site_key"],"page":first["evidence_url"],"next_action":first["original_rule"]
        })).unwrap();
        assert_ne!(lead["job_id"], original["job_id"]);
        assert_eq!(report(&again, &other)["open"], 1);
        assert_eq!(report(&again, &summer), original);
        assert_eq!(list(&again, "sourcebook.sources.list", json!({"subject_id":other}))["rows"], json!([]));
        assert_eq!(count(&rig, "sb_visit"), 0);
        assert_eq!(count(&rig, "sb_book_item"), 0);
        again.shutdown(Duration::from_secs(2));
    });
}

#[test]
fn wp0388_plans_reports_and_review_are_distinct_after_restart() {
    let _serial = serial();
    let (rig, host) = rig_host("wp0388_attempt");
    let id = subject(&host,"person",&[("Research",true)]);
    quiet(&host);
    let mut lead = json!({"subject_id":id,"market":"KR","locale":"ko","query":"사진",
        "alias":"가","site_key":"press.example.org","criterion":"press","next_action":"Look at the archives"});
    let plan = list(&host,"sourcebook.branch.save",lead.clone());
    let read = json!({"subject_id":id});
    let initial = list(&host,"sourcebook.dig.report",read.clone());
    assert_eq!(initial["coverage"]["latest_by_branch"]["planned"],1);
    assert_eq!(initial["coverage"]["reported_search_locales"],json!([]));
    lead["revision"] = plan["revision"].clone();
    lead["attempt"] = json!("no_results");
    lead["provider"] = json!("Public archive");
    assert_eq!(call(&host,"seat-1",true,Surface::Bridge,"sourcebook.branch.save",lead.clone()).unwrap_err().code,ErrorCode::InvalidInput);
    lead["evidence"] = json!("2026-01-03, archive page 1 returned no results");
    list(&host,"sourcebook.branch.save",lead.clone());
    lead["criterion"] = json!("review");
    lead["revision"] = json!(0);
    lead["attempt"] = json!("review_gap");
    lead["provider"] = json!("independent review");
    lead["evidence"] = json!("Only one archive checked");
    lead["next_action"] = json!("Check the credited photographer");
    call(&host,"seat-2",true,Surface::Bridge,"sourcebook.branch.save",lead).unwrap();
    host.shutdown(Duration::from_secs(2));
    let (again, _) = rig.host();
    quiet(&again);
    let report = list(&again,"sourcebook.dig.report",read);
    assert_eq!(report["coverage"]["latest_by_branch"],json!({"external":1,"review":1}));
    assert_eq!(report["coverage"]["reported_search_locales"],json!(["ko"]));
    let rows = report["rows"].as_array().unwrap();
    assert!(rows.iter().all(|r| r["calls"] == 0));
    assert!(rows.iter().any(|r| r["activity"]=="review" && r["reported_by"]=="seat-2"));
    assert!(rows.iter().any(|r| r["attempt"]=="no_results" && r["provider"]=="Public archive"));
    again.shutdown(Duration::from_secs(2));
}

#[test]
fn wp0371_claim_survives_restart_and_hands_back_continuation() {
    let _serial = serial();
    let (rig, host) = rig_host("wp0371_claim");
    let id = subject(&host, "person", &[("Summer", true)]);
    quiet(&host);
    let saved = list(&host, "sourcebook.branch.save", json!({
        "subject_id":id, "market":"JP", "locale":"ja", "query":"オッドユース サマー", "alias":"サマー",
        "site_key":"press.example.org", "criterion":"press","next_action":"Read page 2", "continuation":"page:2"
    }));
    let key = voxvulgi_toolbox::site_record_key(&format!("{}:{}", saved["job_id"].as_str().unwrap(), saved["branch"].as_str().unwrap()));
    let request = json!({"subject_id":id, "locale":"ja", "site_key":"press.example.org"});
    let claim = list(&host, "sourcebook.task.next", request.clone());
    assert_eq!(claim["revision"], 2);
    host.shutdown(Duration::from_secs(2));
    let (again, _) = rig.host();
    quiet(&again);
    let seat2 = || call(&again,"seat-2",true,Surface::Bridge,"sourcebook.task.next",request.clone()).unwrap();
    assert_eq!(seat2()["status"],"NO_TASKS");
    assert_eq!(list(&again,"sourcebook.task.next",request.clone())["claim_id"],claim["claim_id"]);
    let answer = json!({"subject_id":id,"branch":saved["branch"],"revision":claim["revision"],"claim_id":claim["claim_id"],
        "next_action":"Read page 3", "continuation":"page:3", "evidence":"2ページ目"});
    assert_eq!(list(&again, "sourcebook.task.answer", answer)["revision"], 3);
    let stored = record(&rig,"sb_branch",&key,&["rev","claimed_by","continuation","answer_evidence"]);
    assert_eq!(stored["rev"],3);
    assert!(stored["claimed_by"].is_null());
    assert_eq!(stored["continuation"],"page:3");
    assert_eq!(stored["answer_evidence"][0]["evidence"],"2ページ目");
    let next = seat2();
    assert_eq!(next["task"]["next_action"],"Read page 3");
    assert_eq!(next["task"]["claimed_by"],"seat-2");
    again.shutdown(Duration::from_secs(2));
}

#[test]
fn wp0373_dig_job_survives_a_second_host_and_preserves_native_queries() {
    let _serial = serial();
    let (rig, host) = rig_host("wp0373_dig_job");
    let summer = subject(&host, "person", &[("Summer", true), ("써머", true), ("Lee Eunseo", true), ("이은서", true)]);
    let event = calendar_fixture::write(&host, "sourcebook.calendar.event.define", json!({
        "event_id": null, "name": "ODD YOUTH debut showcase", "kind": "press", "other_names": [],
        "when": {"start":{"value":"2024-11-01","precision":"date","timezone":null,"basis":null,"confidence":null},"end":null},
        "zone": null, "venue": null, "city": null, "subject_ids": [summer]
    }))["event_id"].as_str().expect("event_id").to_owned();
    quiet(&host);
    // Job 0007 event_registry.jsonl, 2024-11-01. Only store the lead, never request the page.
    let site = "www.spotvnews.co.kr";
    let page = "https://www.spotvnews.co.kr/news/articleView.html?idxno=710932";
    let source = add(&host, "seat-1", &summer, "page", page, None).unwrap();
    let job = json!({"subject_id":summer, "event_id":event});
    assert_eq!(list(&host, "sourcebook.dig.open", job.clone())["open"], 2);
    let mut lead = json!({"subject_id":summer, "event_id":event, "market":"KR", "locale":"ko-KR",
        "query":"오드유스 써머 데뷔 쇼케이스 241101", "alias":"써머", "criterion":"press",
        "site_key":site, "source_key":source["source_key"], "page":page, "next_action":"Check credited photographer",
        "status":"budget_stop", "continuation":"page:2", "evidence":"2024-11-01"});
    let first = list(&host, "sourcebook.branch.save", lead.clone());
    assert_eq!(first, list(&host, "sourcebook.branch.save", lead.clone()));
    let key = voxvulgi_toolbox::site_record_key(&format!("{}:{}", first["job_id"].as_str().unwrap(), first["branch"].as_str().unwrap()));
    let stored = record(&rig,"sb_branch",&key,&["query","continuation","evidence","actor","verified","rev"]);
    assert_eq!(stored["query"],lead["query"]);
    assert_eq!(stored["continuation_type"],"string");
    assert_eq!(stored["evidence_type"],"string");
    assert_eq!(stored["actor"],"seat-1");
    assert_eq!(stored["verified"],true);
    assert_eq!(stored["rev"],1);
    lead["market"] = json!("JP");
    lead["locale"] = json!("ja-JP");
    lead["alias"] = json!("サマー");
    lead["query"] = json!("オッドユース サマー デビューショーケース");
    let second = list(&host,"sourcebook.branch.save",lead);
    assert_ne!(first["branch"],second["branch"]);
    let mut close = job.clone();
    close["branch"] = first["branch"].clone();
    close["state"] = json!("nothing_new");
    assert_eq!(call(&host,"seat-1",true,Surface::Bridge,"sourcebook.branch.close",close).unwrap_err().code,ErrorCode::InvalidInput);
    let report = list(&host,"sourcebook.dig.report",job.clone());
    assert_eq!(report["open"],4);
    assert_eq!(report["job_id"],first["job_id"]);
    host.shutdown(Duration::from_secs(2));
    let (again, _) = rig.host();
    assert_eq!(list(&again,"sourcebook.dig.report",job), report);
    again.shutdown(Duration::from_secs(2));
}

#[test]
fn wp0376_subject_timeline() {
    let _serial = serial();
    let (rig,host) = rig_host("wp0376_subject_timeline");
    let group = subject(&host,"group",&[("Group",true)]);
    let id = subject(&host,"person",&[("Summer",true)]);
    member(&host,&group,&id,true);
    quiet(&host);
    for (name,day,subjects) in [("Arrival","2024-11-15",json!([group])),("Post","2024-10-25",json!([group,id]))] {
        calendar_fixture::write(&host,"sourcebook.calendar.event.define",json!({
            "event_id":null,"name":name,"kind":"press","subject_ids":subjects,"timeline_state":"proposed",
            "when":{"start":{"value":day,"precision":"date"}}
        }));
        quiet(&host);
    }
    list(&host,"sourcebook.branch.save",json!({"subject_id":id,"market":"KR","locale":"ko-KR","query":"Summer",
        "alias":"Summer","criterion":"press","site_key":"example.org","next_action":"Find the date"}));
    quiet(&host);
    let resolve = |cursor:Value| list(&host,"sourcebook.calendar.resolve",json!({"subject_id":id,"limit":1,"cursor":cursor}));
    let first = resolve(Value::Null);
    assert_eq!(first["rows"][0]["group_only"],false,"{first}");
    assert_eq!(first["rows"][0]["timeline_state"],"proposed");
    let second = resolve(first["next_cursor"].clone());
    assert_eq!(second["rows"][0]["group_only"],true,"{second}");
    let third = resolve(second["next_cursor"].clone());
    assert_eq!(third["rows"][0]["timeline_state"],"undated","{third}");
    assert_eq!(third["rows"][0]["markets"],json!(["KR"]));
    assert_eq!(third["next_cursor"],Value::Null);
    rig.write("UPDATE sb_branch SET state = 'wrong_or_noisy', closed_new = 0;",json!({}));
    assert_eq!(resolve(second["next_cursor"].clone())["rows"],json!([]));
    host.shutdown(Duration::from_secs(2));
}

#[test]
fn wp0383_timeline_ties_partial_dates_and_undated_pages() {
    let _serial = serial();
    let (_rig, host) = rig_host("wp0383_timeline");
    let brand = subject(&host, "brand", &[("Label", true)]);
    let person = subject(&host, "person", &[("Member", true)]);
    quiet(&host);
    let resolve = |sub: &str, cursor: Value, limit: u32| list(&host, "sourcebook.calendar.resolve",
        json!({"subject_id":sub,"cursor":cursor,"limit":limit}));
    assert_eq!(resolve(&brand, Value::Null, 1)["rows"], json!([]));
    let evidence = "https://example.org/campaign";
    let mut ids = Vec::new();
    for (name, kind, value, precision) in [
        ("Preview", "release", "2024-01", "month"),
        ("Launch", "press", "2024-02-29", "date"),
        ("Post", "social_post", "2024-02-29", "date"),
    ] {
        let event = calendar_fixture::write(&host, "sourcebook.calendar.event.define", json!({
            "event_id":null,"name":name,"kind":kind,"subject_ids":[brand,person],
            "when":{"start":{"value":value,"precision":precision}},
            "evidence_url":evidence,"published_on":"2024-03-01","timeline_state":"proposed"
        }));
        ids.push(event["event_id"].clone());
        quiet(&host);
    }
    calendar_fixture::write(&host,"sourcebook.calendar.attachment.add",json!({"event_id":ids[1],"link":"https://example.org/link"}));
    let bytes = calendar_fixture::png(256, 1);
    let upload = new_op();
    calendar_fixture::write(&host,"sourcebook.calendar.attachment.part",json!({"upload_id":upload,"index":0,"total":1,
        "data_base64":voxvulgi_calendar::attach::encode_base64(&bytes)}));
    calendar_fixture::write(&host,"sourcebook.calendar.attachment.add",json!({"event_id":ids[2],
        "upload_id":upload,"sha256":adopt_fixture::sha(&bytes),"size":bytes.len()}));
    for query in ["Campaign venue", "Campaign credits"] {
        list(&host,"sourcebook.branch.save",json!({"subject_id":brand,"market":"KR","locale":"ko-KR","query":query,
            "alias":"Label","criterion":"press","site_key":"example.org","next_action":"Find the date"}));
    }
    quiet(&host);
    let mut cursor = Value::Null;
    let mut rows = Vec::new();
    for index in 0..5 {
        let page = resolve(&brand, cursor, 1);
        assert_eq!(page["rows"].as_array().unwrap().len(), 1, "{page}");
        rows.push(page["rows"][0].clone());
        cursor = page["next_cursor"].clone();
        assert_eq!(cursor.is_null(), index == 4);
    }
    assert_eq!(resolve(&brand, Value::Null, 10)["rows"], json!(rows));
    assert_eq!(resolve(&person, Value::Null, 10)["rows"], json!(&rows[..3]));
    assert_eq!(rows[0]["precision"], "month");
    assert!(rows[0]["civil_day"].is_null());
    assert_ne!(rows[1]["event_id"], rows[2]["event_id"]);
    for row in &rows[1..3] {
        let canonical = win(&host,"sourcebook.calendar.event.get",json!({"event_id":row["event_id"]}),None);
        assert_eq!(row["civil_day"], "2024-02-29");
        assert_eq!(row["published_on"], "2024-03-01");
        assert_eq!(row["evidence_url"], evidence);
        assert_eq!(row["source_count"], 1);
        for field in ["kind","published_on","evidence_url","source_count","precision"] {
            assert_eq!(row[field], canonical[field], "{field}");
        }
        assert_eq!(row["media_count"], if row["event_id"] == ids[2] {1} else {0});
    }
    assert_ne!(rows[3]["branch"], rows[4]["branch"]);
    assert!(rows[3..].iter().all(|row| row["kind"] == "lead" && row["civil_day"].is_null()));
    host.shutdown(Duration::from_secs(2));
}

#[test]
fn wp0384_scoped_grid_counts_all_events_before_paging() {
    let _serial = serial();
    let (_rig, host) = rig_host("wp0384_scoped_grid");
    let group = subject(&host,"group",&[("Group",true)]);
    let person = subject(&host,"person",&[("Member",true)]);
    let brand = subject(&host,"brand",&[("Brand",true)]);
    member(&host,&group,&person,true);
    quiet(&host);
    for (name, value, precision, subjects) in [
        ("Tour","2024-01-31","date",json!([group])),
        ("Midnight","2024-02-29T00:15:00+09:00","second",json!([person,group,brand])),
        ("Appearance","2024-02-29","date",json!([person])),
        ("Campaign","2024-02","month",json!([brand])),
        ("Unknown","2024-02-29","date",json!([])),
        ("Planned","2100-01-01","date",json!([brand])),
    ] {
        let mut when = json!({"start":{"value":value,"precision":precision}});
        if name == "Tour" { when["end"] = json!({"value":"2024-02-02","precision":"date"}); }
        calendar_fixture::write(&host,"sourcebook.calendar.event.define",json!({
            "event_id":null,"name":name,"kind":"release","subject_ids":subjects,
            "zone":"Asia/Seoul","when":when
        }));
        quiet(&host);
    }
    let grid = |input: Value| win(&host,"sourcebook.calendar.grid",input,None);
    let count = |answer: &Value, day: &str| answer["cells"].as_array().unwrap().iter()
        .find(|c| c["day"] == day).unwrap()["count"].as_u64().unwrap();
    let mut request = json!({"view":"month","focus":"2024-02-29","scope":"combined","limit":1});
    let month = grid(request.clone());
    assert_eq!(month["period_total"],5,"{month}");
    assert_eq!(month["partial_count"],1);
    assert_eq!(month["rows"].as_array().unwrap().len(),1);
    assert_eq!(count(&month,"2024-02-01"),1);
    assert_eq!(count(&month,"2024-02-02"),1);
    assert_eq!(count(&month,"2024-02-03"),0);
    assert_eq!(count(&month,"2024-02-29"),3);
    request["scope"] = json!("subject");
    request["subject_id"] = json!(person);
    let individual = grid(request.clone());
    assert_eq!(individual["total"],3);
    assert_eq!(individual["rows"][0]["group_only"],true);
    request["selected"] = json!("2024-02-29");
    let first = grid(request.clone());
    assert_eq!(first["total"],2);
    assert_eq!(first["period_total"],3);
    request["cursor"] = first["next_cursor"].clone();
    let second = grid(request);
    assert!(second["next_cursor"].is_null());
    let rows = [&first["rows"][0], &second["rows"][0]];
    assert_ne!(rows[0]["event_id"],rows[1]["event_id"]);
    let midnight = rows.iter().find(|r| r["name"]=="Midnight").unwrap();
    assert_eq!(midnight["civil_day"],"2024-02-29");
    assert_eq!(midnight["zone"],"Asia/Seoul");
    assert_eq!(midnight["group_only"],false);
    assert_eq!(midnight["media_count"],0);
    assert_eq!(midnight["subject_ids"].as_array().unwrap().len(),3);
    let year = grid(json!({"view":"year","focus":"2024-02-01","scope":"combined"}));
    assert_eq!(year["total"],5);
    assert_eq!(count(&year,"2024-01-01"),1);
    assert_eq!(count(&year,"2024-02-01"),5);
    let unknown = grid(json!({"view":"month","focus":"2024-02-29","scope":"unassigned"}));
    assert_eq!(unknown["total"],1);
    assert_eq!(unknown["rows"][0]["name"],"Unknown");
    let future = grid(json!({"view":"year","focus":"2100-01-01","scope":"subject","subject_id":brand}));
    assert_eq!(future["rows"][0]["timeline_state"],"planned");
    host.shutdown(Duration::from_secs(2));
}

#[test]
fn wp0385_revisit_preserves_prior_finding_wait_and_claim() {
    let _serial = serial();
    let (rig, host) = rig_host("wp0385_revisit");
    let person = subject(&host,"person",&[("Member",true)]);
    let event = calendar_fixture::write(&host,"sourcebook.calendar.event.define",json!({
        "event_id":null,"name":"Showcase","kind":"press","subject_ids":[person],
        "when":{"start":{"value":"2024-02-29","precision":"date"}}
    }))["event_id"].clone();
    quiet(&host);
    let site = "press.example.org";
    let job = json!({"subject_id":person,"event_id":event});
    let saved = list(&host,"sourcebook.branch.save",json!({
        "subject_id":person,"event_id":event,"site_key":site,"market":"KR","locale":"ko",
        "query":"쇼케이스","alias":"가수","criterion":"press","page":"https://press.example.org/1",
        "next_action":"Check new reports","evidence":"Initial gallery"
    }));
    let branch = saved["branch"].clone();
    for i in 1..=3 {
        rig.write("CREATE type::record('sb_visit',$id) SET visit_id=$id, subject_id=$s, event_id=$e,
            site_key=$site, branch=$branch, at_ms=$at, actor='seat-1', verified=true, kind='page',
            outcome='ok', page_key=$id, pictures_seen=0, pictures_new=0 RETURN NONE;",
            json!({"id":format!("page{i}"),"s":person,"e":event,"branch":branch,"site":site,"at":T0-i}));
    }
    let close = json!({"subject_id":person,"event_id":event,"branch":branch,"revision":1,
        "state":"nothing_new","note":"No new pictures in the first gallery"});
    let closed = with_now(T0,|| list(&host,"sourcebook.branch.close",close));
    assert_eq!(closed["revision"],2);
    assert_eq!(list(&host,"sourcebook.task.next",job.clone())["status"],"NO_TASKS");
    let request = json!({"subject_id":person,"event_id":event,"branch":branch,"revision":2,
        "task_id":"named","revisit":true});
    let claim = |host: &Host, actor: &str| call(host,actor,true,Surface::Bridge,"sourcebook.task.next",request.clone());
    assert_eq!(claim(&host,"seat-1").unwrap_err().code,ErrorCode::InvalidInput);
    rig.write("CREATE sb_named_task SET subject_id=string::slice($subject,1), task_id='named', revision=1 RETURN NONE;
        UPSERT type::record('sb_host',$site) SET host=$host, wait_until_ms=$until RETURN NONE;",
        json!({"subject":format!("~{person}"),"site":voxvulgi_gates::pace::host_record_key(site),"host":site,"until":T0+5000}));
    let refused = with_now(T0+10,|| claim(&host,"seat-2").unwrap());
    assert_eq!(refused["status"],"NO_TASKS");
    assert_eq!(refused["wait_until_ms"],T0+5000);
    let claimed = with_now(T0+5001,|| claim(&host,"seat-2").unwrap());
    assert_eq!(claimed["revision"],3,"{claimed}");
    assert_eq!(claimed["task"]["history"][1]["state"],"nothing_new");
    host.shutdown(Duration::from_secs(2));
    let (again, _) = rig.host();
    with_now(T0+6000,|| {
        assert_eq!(claim(&again,"seat-1").unwrap()["status"],"NO_TASKS");
        assert_eq!(claim(&again,"seat-2").unwrap()["claim_id"],claimed["claim_id"]);
        let mut answer = json!({"subject_id":person,"event_id":event,"branch":branch,"revision":3,"task_id":"named",
            "claim_id":claimed["claim_id"],"page":"https://press.example.org/2",
            "next_action":"Read page 3","evidence":"추가 사진","continuation":"page:3"});
        let submit = |input| call(&again,"seat-2",true,Surface::Bridge,"sourcebook.task.answer",input);
        let receipt = submit(answer.clone()).unwrap();
        assert_eq!(receipt["revision"],4);
        assert_eq!(submit(answer.clone()).unwrap(),receipt);
        answer["evidence"] = json!("changed");
        assert_eq!(submit(answer).unwrap_err().code,ErrorCode::RevConflict);
        assert_eq!(claim(&again,"seat-2").unwrap_err().code,ErrorCode::RevConflict);
    });
    again.shutdown(Duration::from_secs(2));
    let (last, _) = rig.host();
    let report = list(&last,"sourcebook.dig.report",job);
    assert_eq!(report["job_id"],saved["job_id"]);
    assert_eq!(report["accepted_originals"],0);
    let row = &report["rows"][0];
    assert_eq!(row["revision"],4);
    assert_eq!(row["history"].as_array().unwrap().len(),3);
    assert_eq!(row["history"][1]["state"],"nothing_new");
    assert_eq!(row["history"][1]["actor"],"seat-1");
    assert_eq!(row["history"][1]["updated_at_ms"],T0);
    assert_eq!(row["history"][1]["page"],"https://press.example.org/1");
    assert_eq!(row["history"][2]["claim_id"],claimed["claim_id"]);
    assert_eq!(row["visits"].as_array().unwrap().len(),3);
    assert_eq!(row["task_id"],"named");
    assert_eq!(row["evidence"],"추가 사진");
    assert_eq!(row["answer_evidence"].as_array().unwrap().len(),1);
    assert_eq!(row["page"],"https://press.example.org/2");
    assert_eq!(row["continuation"],"page:3");
    last.shutdown(Duration::from_secs(2));
}
