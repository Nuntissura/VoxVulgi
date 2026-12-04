//! WP-0361 sync and book page scale proof (A16, A17; VV-0361-TD-016, TD-030, TD-031, TD-046), ignored
//! by default and run by MT-06 after the memory gate:
//!   cargo test --offline -j 4 -p voxvulgi_sourcebook_host --test store_sync_scale -- --ignored --nocapture --test-threads=1
//! (1) The spike-2 mirror with spike 8's live numbers: 13 YouTube subscriptions, 5,164 membership
//! rows, 3,417 distinct items, three duplicate pairs (@ODD_YOUTH/shorts 867+867, /videos 129+129,
//! @은찡-summer/videos 94 inside 95), largest 1,291, a group with two members. The first sync of a
//! subject linked to all 13 ends within 60 s with every chunk under 250 ms of save-gate hold and at
//! most 200 items; a second sync reads and compares within 3 s and writes 0 lines; member reads
//! take at most 300 ms per 1,000 members. (2) A book of 20,000 items: EXPLAIN of the book page
//! statements shows an index scan honouring LIMIT, a 200-row book page answers in a median of at
//! most 150 ms and the who marks of a 200-row page take at most 20 ms. Result JSON is printed and,
//! with WP0361_SCALE_OUT set, written to that file.

mod archiver_fixture;
mod store_harness;

use std::time::Instant;

use archiver_fixture::*;
use serde_json::{json, Value};
use store_harness::Rig;

/// (url, title, members, downloaded) per subscription, as spike 8 measured them.
const MIRROR: [(&str, &str, usize, usize); 13] = [
    ("http://www.youtube.com/playlist?list=PLfq6T_F4yVoagYifXC1lpr2Os5W-SCFWP", "ODD YOUTH performances", 79, 79),
    ("http://www.youtube.com/@%EC%9D%80%EC%B0%A1-summer/videos", "eunjjing videos", 94, 83),
    ("http://www.youtube.com/playlist?list=PLEVK-TYefoJtpfp-FBhohi531NS7AQhLV", "Summer fancams", 1_291, 1_065),
    ("http://www.youtube.com/@ODD_YOUTH/shorts", "ODD YOUTH shorts", 867, 828),
    ("http://www.youtube.com/playlist?list=PLC4rK9IJiNjTFgMbx9nJWVeb8OX46cXYQ", "odd 1", 158, 158),
    ("http://www.youtube.com/@%EC%9D%80%EC%B0%A1-summer/shorts", "eunjjing shorts", 263, 253),
    ("https://www.youtube.com/@summer_slice/videos", "summer_slice videos", 121, 42),
    ("https://www.youtube.com/@%EC%9D%80%EC%B0%A1-summer/videos", "eunjjing videos https", 95, 83),
    ("http://www.youtube.com/playlist?list=PLFMdqb7vjRjkATwZN7VJGWghir679DEh1", "ODD YOUTH", 750, 624),
    ("https://www.youtube.com/@ODD_YOUTH/videos", "ODD_YOUTH videos https", 129, 123),
    ("http://www.youtube.com/@ODD_YOUTH/videos", "ODD YOUTH videos", 129, 123),
    ("https://www.youtube.com/@ODD_YOUTH/shorts", "ODD_YOUTH shorts https", 867, 828),
    ("https://www.youtube.com/@summer_slice/shorts", "summer_slice shorts", 321, 0),
];

fn median(mut samples: Vec<u64>) -> u64 {
    samples.sort_unstable();
    samples[samples.len() / 2]
}

/// Member lists with the mirror's overlaps: each duplicate pair shares one list (the 94 inside the
/// 95), and the 1,291 playlist's first 657 members are the ODD shorts' first 657, so 5,164 rows
/// hold 3,417 distinct items. An item is downloaded when its first list marks it so.
fn mirror_lists() -> Vec<Vec<Member>> {
    let own = |n: usize, (count, downloaded): (usize, usize)| -> Vec<Member> {
        member_list(&format!("m{n:02}"), count, |i| if i % 4 == 0 { format!("Summer fancam {i}") } else if i % 9 == 0 { format!("Yuna stage {i}") } else { format!("ODD YOUTH clip {i}") },
            |i| (i % 9 < 2).then_some(T0 - i as i64 * 3_600_000), &(downloaded..count).collect::<Vec<_>>())
    };
    let shorts = own(3, (867, 828));
    let videos = own(10, (129, 123));
    let eunjjing = own(7, (95, 83));
    let mut fancams = own(2, (1_291 - 657, 1_065 - 657));
    fancams.splice(0..0, shorts[..657].iter().cloned());
    MIRROR.iter().enumerate().map(|(n, entry)| match n {
        3 | 11 => shorts.clone(),
        9 | 10 => videos.clone(),
        7 => eunjjing.clone(),
        1 => eunjjing[..94].to_vec(),
        2 => fancams.clone(),
        _ => own(n, (entry.2, entry.3)),
    }).collect()
}

#[test]
#[ignore]
fn wp0361_sync_scale_spike2_mirror() {
    let _serial = serial();
    let rig = Rig::memory("sync_scale");
    let (host, _) = rig.host();
    let lists = mirror_lists();
    let mut items: Vec<String> = lists.iter().flat_map(|l| downloaded(l)).collect();
    items.sort();
    items.dedup();
    library(rig.port(), &items, T0);
    let distinct: std::collections::BTreeSet<&String> = lists.iter().flatten().map(|m| &m.media_id).collect();
    let rows: usize = lists.iter().map(Vec::len).sum();
    assert_eq!((rows, distinct.len()), (5_164, 3_417), "the mirror holds spike 8's live numbers");
    let subs: Vec<Sub> = MIRROR.iter().map(|(url, title, _, _)| Sub::new("youtube", url, title)).collect();
    for (sub, list) in subs.iter().zip(&lists) {
        subscription(rig.port(), sub);
        members(rig.port(), sub, list);
    }
    let group = subject(&host, "group", &[("ODD YOUTH", true)]);
    let summer = subject(&host, "person", &[("Summer", true), ("\u{c368}\u{be38}", true)]);
    let yuna = subject(&host, "person", &[("Yuna", true)]);
    member(&host, &group, &summer, true);
    member(&host, &group, &yuna, true);
    let mut links: Vec<(String, String)> = subs.iter().map(|s| source_of(&host, &s.id)).collect();
    links.sort();
    links.dedup();
    assert_eq!(links.len(), 10, "13 subscriptions, 10 profile links");
    let pairs: Vec<(&str, &str)> = links.iter().map(|(s, l)| (s.as_str(), l.as_str())).collect();
    // The first sync of a subject linked to all 13 subscriptions (link without its sync, then a timed sync).
    rig.traces.lock().unwrap().clear();
    let started = Instant::now();
    link(&host, &summer, &pairs, true);
    let first_ms = started.elapsed().as_millis() as u64;
    let saves: Vec<Value> = rig.traced("sourcebook_save").into_iter().filter(|s| s["command"] != "sourcebook.source.link").collect();
    let max_hold = saves.iter().filter_map(|s| s["hold_ms"].as_u64()).max().unwrap_or(0);
    let max_items = saves.iter().filter_map(|s| s["items"].as_u64()).max().unwrap_or(0);
    let syncs = rig.traced("sourcebook_sync");
    let first = syncs.last().cloned().unwrap_or(Value::Null);
    let in_book = book(rig.port(), &summer).len();
    assert_eq!(in_book, items.len(), "every downloaded item once in her book");
    // A second sync: nothing new, nothing written.
    let seq = last_seq(&host);
    let started = Instant::now();
    let second = sync(&host, Some(&summer));
    let second_ms = started.elapsed().as_millis() as u64;
    let second_lines = last_seq(&host) - seq;
    let member_ms_per_1000 = first["read_ms"].as_u64().unwrap_or(0) as f64 * 1_000.0 / first["members_read"].as_u64().unwrap_or(1).max(1) as f64;
    // (2) A book of 20,000 items for the page and marks budgets.
    let big = member_list("big", 20_000, |i| format!("clip {i}"), |i| (i % 5 == 0).then_some(T0 - i as i64 * 60_000), &[]);
    library(rig.port(), &downloaded(&big), T0 - 1);
    let channel = Sub::new("youtube", "https://www.youtube.com/@scale_big/videos", "big channel");
    subscription(rig.port(), &channel);
    members(rig.port(), &channel, &big);
    let bigger = subject(&host, "person", &[("Big book", true)]);
    let (s, l) = source_of(&host, &channel.id);
    link(&host, &bigger, &[(&s, &l)], true);
    assert_eq!(book(rig.port(), &bigger).len(), 20_000);
    let mut explains = Vec::new();
    for (plan, statement, mut params) in voxvulgi_sourcebook_host::plan_statements().into_iter().filter(|(p, _, _)| p.starts_with("book_when") || p.starts_with("book_hidden")) {
        params["s"] = json!(bigger);
        let explain = rig.sql(&format!("{} EXPLAIN;", statement.trim_end_matches(';')), params);
        let text = explain[0].to_string();
        explains.push(json!({"plan": plan, "statement": statement, "explain": explain[0], "index_scan": text.contains("IndexScan"),
            "sort": text.contains("\"Sort\""), "table_scan": text.contains("TableScan") || text.contains("Iterate Table")}));
    }
    let request = json!({"view": "all", "subject_id": bigger, "limit": 200});
    let first_page = cmd(&host, "sourcebook.gallery.page", request.clone(), None).unwrap();
    let mut samples = Vec::new();
    for _ in 0..20 {
        let started = Instant::now();
        cmd(&host, "sourcebook.gallery.page", request.clone(), None).unwrap();
        samples.push(started.elapsed().as_millis() as u64);
    }
    let page_median = median(samples);
    let page_ids: Vec<String> = first_page["rows"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().to_owned()).collect();
    let mut marks = Vec::new();
    for _ in 0..21 {
        let started = Instant::now();
        voxvulgi_sourcebook::book_filters::who_marks(rig.port(), &page_ids).unwrap();
        marks.push(started.elapsed().as_millis() as u64);
    }
    let marks_ms = median(marks[1..].to_vec());
    let result = json!({
        "wp": "WP-0361", "test": "wp0361_sync_scale_spike2_mirror", "membership_rows": rows, "distinct_items": distinct.len(), "downloaded": items.len(),
        "first_sync": {"wall_ms": first_ms, "trace": first, "max_hold_ms": max_hold, "max_chunk_items": max_items, "saves": saves.len()},
        "second_sync": {"wall_ms": second_ms, "report": second, "lines": second_lines},
        "member_read_ms_per_1000": member_ms_per_1000,
        "book_20000": {"first_page_ms": first_page["elapsed_ms"], "median_ms": page_median, "rows": page_ids.len(), "explain": explains},
        "who_marks_200_median_ms": marks_ms,
    });
    println!("WP0361 SCALE RESULT {}", serde_json::to_string_pretty(&result).unwrap());
    if let Some(out) = std::env::var_os("WP0361_SCALE_OUT") {
        std::fs::write(out, serde_json::to_vec_pretty(&result).unwrap()).unwrap();
    }
    assert!(first_ms <= 60_000, "first sync {first_ms} ms");
    assert!(max_hold < 250, "save-gate hold {max_hold} ms");
    assert!(max_items <= 200, "chunk of {max_items} items");
    assert!(second_ms <= 3_000 && second_lines == 0, "second sync {second_ms} ms, {second_lines} lines");
    assert!(member_ms_per_1000 <= 300.0, "member reads {member_ms_per_1000} ms per 1,000");
    for entry in &explains {
        assert_eq!((entry["index_scan"].clone(), entry["table_scan"].clone()), (json!(true), json!(false)), "{entry}");
    }
    assert_eq!(page_ids.len(), 200);
    assert!(page_median <= 150, "book page median {page_median} ms");
    assert!(marks_ms <= 20, "who marks {marks_ms} ms");
}
