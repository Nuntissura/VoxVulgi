//! WP-0363 A07 (decisions walk-measurement, qualifying-test): limit_proof, measure_subscription
//! and measure_source over every rule, and the archiver reads (subscription_facts) over a fake
//! store: the three recorded deletions, times of 0 or less, missing membership times, the uuid form
//! and the stored limit word reused without a receipt read.

mod support;

use support::*;
use voxvulgi_kernel::CancelFlag;
use voxvulgi_walks::{is_story, limit_proof, measure_source, measure_subscription, subscription_facts, IndexReceipt, LimitProof, MemberFact, SubscriptionFacts, WalkRow, MAX_MISSING};

fn s0() -> i64 {
    noon(day(-7))
}

fn member(id: &str, listed: Option<i64>, downloaded: bool, upload: Option<i64>) -> MemberFact {
    MemberFact { media_id: id.into(), first_seen_ms: Some(noon(day(-300))), listed_ms: listed, downloaded, operator_deleted: false, upload_ms: upload }
}

/// `n` listed, downloaded, dated items.
fn good(n: usize) -> Vec<MemberFact> {
    (0..n).map(|i| member(&format!("v{i}"), Some(s0()), true, Some(noon(day(-600)) + i as i64 * DAY_MS))).collect()
}

fn facts(service: &str, success: Option<i64>, error: Option<i64>, limit: LimitProof, members: Vec<MemberFact>) -> SubscriptionFacts {
    SubscriptionFacts { evidence: evidence(service, "sub-a", "https://www.youtube.com/@a", success, error), limit, members }
}

fn ok(members: Vec<MemberFact>) -> SubscriptionFacts {
    facts("youtube", Some(s0()), None, LimitProof::None, members)
}

fn judged(row: &WalkRow) -> (&str, &str, Option<i64>, Option<i64>, bool) {
    (row.end.as_str(), row.reason.as_str(), row.a, row.b, row.qualifies)
}

#[test]
fn wp0363_limit_proof_table() {
    let at = s0();
    let r = receipt(at);
    let with = |f: &dyn Fn(&mut IndexReceipt)| {
        let mut x = r.clone();
        f(&mut x);
        x
    };
    let cases: Vec<(&str, Option<IndexReceipt>, LimitProof)> = vec![
        ("no receipt", None, LimitProof::Unproven),
        ("complete, no limit", Some(r.clone()), LimitProof::None),
        ("phase not complete", Some(with(&|x| x.phase = "indexing".into())), LimitProof::Unproven),
        ("listing not complete", Some(with(&|x| x.source_complete = false)), LimitProof::Unproven),
        ("no start time", Some(with(&|x| x.started_at_ms = None)), LimitProof::Unproven),
        ("start time 0", Some(with(&|x| x.started_at_ms = Some(0))), LimitProof::Unproven),
        ("negative start time", Some(with(&|x| x.started_at_ms = Some(-5))), LimitProof::Unproven),
        ("another attempt: success before its start", Some(with(&|x| x.started_at_ms = Some(at + 1))), LimitProof::Unproven),
        ("another attempt: success after its save", Some(with(&|x| x.updated_at_ms = at - 1)), LimitProof::Unproven),
        ("success on the start time", Some(with(&|x| x.started_at_ms = Some(at))), LimitProof::None),
        ("success on the save time", Some(with(&|x| x.updated_at_ms = at)), LimitProof::None),
        ("requested limit", Some(with(&|x| x.requested_limit = Some(50))), LimitProof::Limited(Some(50))),
        ("effective limit alone", Some(with(&|x| x.effective_limit = Some(30))), LimitProof::Limited(Some(30))),
        ("requested before effective", Some(with(&|x| { x.requested_limit = Some(50); x.effective_limit = Some(30) })), LimitProof::Limited(Some(50))),
        ("canary only", Some(with(&|x| x.canary_only = true)), LimitProof::Limited(None)),
        ("canary with a limit names the limit", Some(with(&|x| { x.canary_only = true; x.effective_limit = Some(7) })), LimitProof::Limited(Some(7))),
        ("limited but not complete stays unproven", Some(with(&|x| { x.requested_limit = Some(50); x.phase = "failed".into() })), LimitProof::Unproven),
    ];
    for (name, receipt, want) in cases {
        assert_eq!(limit_proof(at, receipt.as_ref()), want, "{name}");
    }
    assert_eq!((LimitProof::None.word(), LimitProof::Limited(None).word(), LimitProof::Unproven.word()), ("none", "limited", "unproven"));
}

#[test]
fn wp0363_measure_subscription_table() {
    let s = s0();
    let e = s + 2 * DAY_MS;
    let ig = |posts: bool, reels: bool, row: Option<i64>| {
        let mut f = facts("instagram", Some(s), None, LimitProof::None, good(3));
        f.evidence.include_posts = posts;
        f.evidence.include_reels = reels;
        f.evidence.row_updated_ms = row;
        f
    };
    let unlisted = vec![member("v0", None, true, Some(s - DAY_MS)), member("v1", Some(s - DAY_MS), true, Some(s - DAY_MS))];
    let mut vanished = good(2);
    vanished.push(member("gone", Some(s - 30 * DAY_MS), false, Some(s - 40 * DAY_MS)));
    let mut deleted = vanished.clone();
    deleted[2].operator_deleted = true;
    let cases: Vec<(&str, SubscriptionFacts, bool, (&str, &str, Option<i64>, Option<i64>, bool))> = vec![
        ("image", facts("image", Some(s), None, LimitProof::None, good(3)), false, ("cut_off", "image_pages", Some(5), None, false)),
        ("instagram posts off", ig(false, true, Some(s)), false, ("cut_off", "partial_kinds", Some(1), None, false)),
        ("instagram reels off", ig(true, false, Some(s)), false, ("cut_off", "partial_kinds", Some(2), None, false)),
        ("instagram both off", ig(false, false, Some(s)), false, ("cut_off", "partial_kinds", Some(3), None, false)),
        ("instagram both on, row time equal to the success time", ig(true, true, Some(s)), false, ("true_end", "read_past", Some(s), Some(0), true)),
        ("instagram row time earlier", ig(true, true, Some(s - DAY_MS)), false, ("true_end", "read_past", Some(s), Some(0), true)),
        ("instagram row changed after its check", ig(true, true, Some(s + DAY_MS)), false, ("cut_off", "partial_kinds", Some(4), None, false)),
        ("instagram row time 0 is none", ig(true, true, Some(0)), false, ("true_end", "read_past", Some(s), Some(0), true)),
        ("never checked", facts("youtube", None, None, LimitProof::Unproven, good(3)), false, ("empty_unconfirmed", "never_checked", None, None, false)),
        ("success time 0 is none", facts("youtube", Some(0), None, LimitProof::None, good(3)), false, ("empty_unconfirmed", "never_checked", None, None, false)),
        ("failed with no success", facts("youtube", None, Some(e), LimitProof::Unproven, good(3)), false, ("blocked", "failed", Some(e), None, false)),
        ("failed after a success", facts("youtube", Some(s), Some(e), LimitProof::None, good(3)), false, ("blocked", "failed", Some(e), None, false)),
        ("failed after a success, the check at its success time", facts("youtube", Some(s), Some(e), LimitProof::None, good(3)), true, ("true_end", "read_past", Some(s), Some(0), true)),
        ("an older error", facts("youtube", Some(s), Some(s - DAY_MS), LimitProof::None, good(3)), false, ("true_end", "read_past", Some(s), Some(0), true)),
        ("an error at the success time: that check failed", facts("youtube", Some(s), Some(s), LimitProof::None, good(3)), false, ("blocked", "failed", Some(s), None, false)),
        ("an error at the success time, instagram", { let mut f = facts("instagram", Some(s), Some(s), LimitProof::None, good(3)); f.evidence.row_updated_ms = Some(s); f }, false, ("blocked", "failed", Some(s), None, false)),
        ("an error at the success time, tiktok", facts("tiktok", Some(s), Some(s), LimitProof::None, good(3)), false, ("blocked", "failed", Some(s), None, false)),
        ("no receipt", facts("youtube", Some(s), None, LimitProof::Unproven, good(3)), false, ("empty_unconfirmed", "not_measured", None, None, false)),
        ("limited with a number", facts("youtube", Some(s), None, LimitProof::Limited(Some(50)), good(3)), false, ("cut_off", "limited", Some(50), None, false)),
        ("limited without a number", facts("youtube", Some(s), None, LimitProof::Limited(None), good(3)), false, ("cut_off", "limited", None, None, false)),
        ("members but none listed", ok(unlisted), false, ("empty_unconfirmed", "not_measured", None, None, false)),
        ("no member at all", ok(vec![]), false, ("empty_unconfirmed", "empty_listing", None, None, false)),
        ("vanished", ok(vanished), false, ("cut_off", "vanished", Some(1), None, false)),
        ("vanished but deleted by the operator", ok(deleted), false, ("true_end", "read_past", Some(s), Some(0), true)),
    ];
    for (name, f, ignore, want) in cases {
        let row = measure_subscription(&f, None, ignore);
        assert_eq!(judged(&row), want, "{name}");
        assert_eq!(row.success_ms, f.evidence.success_ms.filter(|t| *t > 0), "{name}");
    }
}

#[test]
fn wp0363_measure_counts_and_lists() {
    let s = s0();
    let first = noon(day(-190));
    let mut members = vec![
        member("dated-ok", Some(s), true, Some(noon(day(-500)))),
        member("dated-missing", Some(s), false, Some(noon(day(-247)))),
        member("undated-ok", Some(s), true, None),
        member("zero-date", Some(s), false, Some(0)),
        member("negative-date", Some(s), false, Some(-5)),
        MemberFact { first_seen_ms: None, ..member("unseen", Some(s), false, None) },
        MemberFact { first_seen_ms: Some(0), ..member("unseen-zero", Some(s), false, None) },
        MemberFact { operator_deleted: true, ..member("deleted-listed", Some(s), false, None) },
        MemberFact { operator_deleted: true, ..member("deleted-gone", Some(s - DAY_MS), false, None) },
    ];
    for m in members.iter_mut().filter(|m| ["zero-date", "negative-date"].contains(&m.media_id.as_str())) {
        m.first_seen_ms = Some(first);
    }
    let row = measure_subscription(&ok(members), None, false);
    assert_eq!(judged(&row), ("true_end", "read_past", Some(s), Some(5), true));
    assert_eq!((row.listed, row.downloaded, row.missing_dated, row.missing_undated, row.missing_unseen, row.undated), (8, 2, 1, 4, 2, 5));
    assert_eq!((row.vanished, row.operator_deleted, row.stories, row.subscriptions), (0, 2, 0, 1));
    assert_eq!((row.oldest_ms, row.newest_ms, row.start_proven, row.over), (Some(noon(day(-500))), Some(noon(day(-247))), false, false));
    let f = row.facts();
    assert_eq!(f.sub.as_deref(), Some("sub-a"));
    assert_eq!(f.missing_dated_ms, vec![noon(day(-247))]);
    assert_eq!(f.missing_undated_seen_ms, vec![first, first], "upload 0 and negative are undated; the unseen ones are in no list");
    assert!(f.missing_dated_ms.iter().chain(&f.missing_undated_seen_ms).all(|t| *t > 0));
    // a date of 0 or less behaves exactly like no date
    let none = measure_subscription(&ok(vec![member("x", Some(s), false, None)]), None, false);
    let zero = measure_subscription(&ok(vec![member("x", Some(s), false, Some(0))]), None, false);
    let neg = measure_subscription(&ok(vec![member("x", Some(s), false, Some(-86_400_000))]), None, false);
    assert_eq!(none, zero);
    assert_eq!(none, neg);
    // the start is proven only when every listed item (deleted ones aside) has an upload time
    let proven = measure_subscription(&ok(good(4)), None, false);
    assert!(proven.start_proven && proven.oldest_ms == Some(noon(day(-600))));
    let mut one_undated = good(4);
    one_undated.push(member("u", Some(s), true, None));
    assert!(!measure_subscription(&ok(one_undated), None, false).start_proven);
    // stories of an Instagram subscription are left out and counted
    let mut ig = facts("instagram", Some(s), None, LimitProof::None, good(8));
    ig.members.extend((0..4).map(|i| member(&format!("story:{i}"), Some(s), false, None)));
    let row = measure_subscription(&ig, None, false);
    assert_eq!((judged(&row), row.stories, row.listed, row.missing_undated), (("true_end", "read_past", Some(s), Some(0), true), 4, 8, 0));
    assert!(is_story("story:1") && !is_story("v1:story"));
    let only_stories = facts("instagram", Some(s), None, LimitProof::None, (0..3).map(|i| member(&format!("story:{i}"), Some(s), false, None)).collect());
    assert_eq!(measure_subscription(&only_stories, None, false).reason, "empty_listing");
    // past MAX_MISSING the walk is over and each list holds MAX_MISSING sorted entries
    let many: Vec<MemberFact> = (0..MAX_MISSING + 5).map(|i| member(&format!("m{i}"), Some(s), false, Some(noon(day(-1)) - i as i64 * 1_000))).collect();
    let row = measure_subscription(&ok(many), None, false);
    let f = row.facts();
    assert!(row.over && row.qualifies);
    assert_eq!((row.missing_dated, f.missing_dated_ms.len()), ((MAX_MISSING + 5) as u64, MAX_MISSING));
    assert!(f.missing_dated_ms.windows(2).all(|w| w[0] <= w[1]));
    // no success time: nothing is listed and nothing counts as vanished
    let never = measure_subscription(&facts("youtube", None, None, LimitProof::Unproven, good(3)), None, false);
    assert_eq!((never.listed, never.vanished), (0, 0));
}

#[test]
fn wp0363_measure_source_rules() {
    let s = s0();
    let now = now_ms();
    let key = "0123456789abcdef0123456789abcdef";
    let sub = |id: &str, success: Option<i64>, error: Option<i64>, limit: LimitProof, members: Vec<MemberFact>| {
        let mut f = facts("youtube", success, error, limit, members);
        f.evidence.subscription_id = id.into();
        f
    };
    // no subscription
    let (last, clean) = measure_source(key, &[], None, now);
    assert_eq!((judged(&last), clean), (("blocked", "subscription_gone", None, None, false), None));
    assert_eq!((last.walk_key.as_str(), last.slot.as_str(), last.subscriptions, last.source_key()), (format!("{key}.last").as_str(), "last", 0, key));
    // subscribed twice: one qualifies, the other's newer check failed
    let (last, clean) = measure_source(key, &[sub("b-ok", Some(s), None, LimitProof::None, good(3)), sub("a-bad", None, Some(s + DAY_MS), LimitProof::Unproven, good(3))], None, now);
    let clean = clean.expect("a clean walk");
    assert_eq!((judged(&last), last.subscriptions), (("blocked", "failed", Some(s + DAY_MS), None, false), 2));
    assert_eq!((clean.walk_key.clone(), clean.qualifies, clean.end.as_str(), clean.limit.as_str(), clean.facts().sub), (format!("{key}.clean"), true, "true_end", "none", Some("b-ok".into())));
    assert_eq!((clean.rule, clean.hash.clone(), clean.measured_at_ms), (1, clean.content_hash(), now));
    // one subscription: a failed attempt after its clean check keeps the clean walk
    let (last, clean) = measure_source(key, &[sub("a", Some(s), Some(s + 2 * DAY_MS), LimitProof::None, good(3))], None, now);
    assert_eq!(judged(&last), ("blocked", "failed", Some(s + 2 * DAY_MS), None, false));
    assert_eq!(judged(&clean.clone().unwrap()), ("true_end", "read_past", Some(s), Some(0), true));
    // the newest check qualifies: last is the clean walk
    let (last, first_clean) = measure_source(key, &[sub("a", Some(s), None, LimitProof::None, good(3))], None, now);
    let first_clean = first_clean.unwrap();
    assert!(last.qualifies && last.slot == "last" && last.success_ms == first_clean.success_ms);
    // a later check that does not qualify keeps the stored clean walk (measured again by the listing)
    let mut later_members = good(3);
    for m in &mut later_members {
        m.listed_ms = Some(s + 3 * DAY_MS);
    }
    let (last, clean) = measure_source(key, &[sub("a", Some(s + 3 * DAY_MS), None, LimitProof::Limited(Some(50)), later_members.clone())], Some(&first_clean), now + 1);
    assert_eq!(judged(&last), ("cut_off", "limited", Some(50), None, false));
    let clean = clean.unwrap();
    assert_eq!((clean.success_ms, clean.qualifies, clean.content_hash()), (Some(s), true, first_clean.content_hash()), "the stored clean walk stays as it was");
    // the latest qualifying success time wins; ties go to the smallest subscription id
    let (_, clean) = measure_source(key, &[sub("z", Some(s), None, LimitProof::None, good(2)), sub("y", Some(s - DAY_MS), None, LimitProof::None, good(2))], None, now);
    assert_eq!(clean.unwrap().facts().sub.as_deref(), Some("z"));
    let (_, clean) = measure_source(key, &[sub("z", Some(s), None, LimitProof::None, good(2)), sub("m", Some(s), None, LimitProof::None, good(2))], None, now);
    assert_eq!(clean.unwrap().facts().sub.as_deref(), Some("m"));
    // a stored clean walk whose earlier item now counts as vanished is withdrawn (qualifies false)
    let mut was_deleted = good(2);
    was_deleted.push(MemberFact { operator_deleted: true, ..member("old", Some(s - 30 * DAY_MS), false, Some(noon(day(-400)))) });
    let (_, stored) = measure_source(key, &[sub("a", Some(s), None, LimitProof::None, was_deleted.clone())], None, now);
    let stored = stored.unwrap();
    was_deleted[2].operator_deleted = false;
    let (last, clean) = measure_source(key, &[sub("a", Some(s), None, LimitProof::None, was_deleted)], Some(&stored), now);
    assert_eq!(judged(&last), ("cut_off", "vanished", Some(1), None, false));
    let withdrawn = clean.unwrap();
    assert_eq!((withdrawn.slot.as_str(), withdrawn.qualifies, withdrawn.reason.as_str()), ("clean", false, "vanished"));
    // a withdrawn record is no clean walk: measured again, nothing is withdrawn twice
    let (_, again) = measure_source(key, &[sub("a", Some(s), None, LimitProof::None, good(2))], Some(&withdrawn), now);
    assert!(again.unwrap().qualifies, "a new qualifying check is a clean walk again");
}

#[test]
fn wp0363_settings_test_and_the_stored_clean_walk() {
    let s = s0();
    let now = now_ms();
    let key = "fedcba9876543210fedcba9876543210";
    let ig = |row: Option<i64>| {
        let mut f = facts("instagram", Some(s), None, LimitProof::None, good(3));
        f.evidence.row_updated_ms = row;
        f
    };
    // measured for the first time after the row changed: settings changed after the last check
    let (last, clean) = measure_source(key, &[ig(Some(s + DAY_MS))], None, now);
    assert_eq!((judged(&last), clean), (("cut_off", "partial_kinds", Some(4), None, false), None));
    // measured clean first; the row changes later without a new check: still read to its end
    let (_, clean) = measure_source(key, &[ig(Some(s))], None, now);
    let clean = clean.unwrap();
    let (last, again) = measure_source(key, &[ig(Some(s + DAY_MS))], Some(&clean), now + 1);
    assert!(last.qualifies, "the settings test is skipped for the stored clean walk's success time");
    assert_eq!(again.unwrap().content_hash(), clean.content_hash());
    // a switch turned off after the clean measurement: the newest state says so, the clean walk stays
    let mut off = ig(Some(s));
    off.evidence.include_posts = false;
    let (last, again) = measure_source(key, &[off], Some(&clean), now + 2);
    assert_eq!(judged(&last), ("cut_off", "partial_kinds", Some(1), None, false));
    assert!(again.unwrap().qualifies);
}

#[test]
fn wp0363_subscription_facts_reads() {
    let host = FakeHost::new();
    let s = s0();
    let sub = "9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f";
    let ev = evidence("youtube", sub, "https://www.youtube.com/@facts", Some(s), None);
    let (svc, early, gone) = ("youtube", noon(day(-400)), s - 30 * DAY_MS);
    host.membership(sub, svc, "listed-ok", Some(("aaaaaaaa-0000-4000-8000-000000000001", "available")), Some(early), Some(s));
    host.membership(sub, svc, "removed", None, Some(early), Some(gone));
    host.membership(sub, svc, "excluded", None, Some(early), Some(gone));
    host.membership(sub, svc, "op-deleted-state", None, Some(early), Some(gone));
    host.membership(sub, svc, "op-deleted-file", Some(("item-text-2", "operator_deleted")), Some(early), Some(gone));
    host.membership(sub, svc, "restored", None, Some(early), Some(gone));
    host.membership(sub, svc, "pending", Some(("item-text-3", "delete_pending")), Some(early), Some(gone));
    host.membership(sub, svc, "removed-state", None, Some(early), Some(gone));
    host.membership(sub, svc, "zero", None, Some(0), Some(0));
    host.membership(sub, svc, "migrated", None, None, None);
    host.item_state(sub, svc, "excluded", "excluded");
    host.item_state(sub, svc, "op-deleted-state", "operator_deleted");
    host.item_state(sub, svc, "removed-state", "removed");
    host.removals.lock().unwrap().insert(sub.into(), vec!["removed".into()]);
    host.upload(svc, "listed-ok", noon(day(-500)));
    host.upload(svc, "zero", 0);
    host.upload(svc, "migrated", -7);
    host.receipt_ok(sub, s);
    let cancel = CancelFlag::new();
    let f = subscription_facts(&host.port, &host, &ev, None, &cancel).unwrap();
    let by = |id: &str| f.members.iter().find(|m| m.media_id == id).unwrap().clone();
    assert_eq!(f.members.len(), 10);
    assert_eq!((f.limit, host.receipt_calls.load(std::sync::atomic::Ordering::SeqCst)), (LimitProof::None, 1));
    let ok = by("listed-ok");
    assert_eq!((ok.downloaded, ok.operator_deleted, ok.upload_ms, ok.listed_ms, ok.first_seen_ms), (true, false, Some(noon(day(-500))), Some(s), Some(early)));
    for deleted in ["removed", "excluded", "op-deleted-state", "op-deleted-file"] {
        assert!(by(deleted).operator_deleted, "{deleted} is recorded deleted by the operator");
    }
    for kept in ["restored", "pending", "removed-state"] {
        assert!(!by(kept).operator_deleted, "{kept} is not a recorded deletion");
    }
    let zero = by("zero");
    assert_eq!((zero.first_seen_ms, zero.listed_ms, zero.upload_ms), (None, None, None), "times of 0 are unknown");
    let migrated = by("migrated");
    assert_eq!((migrated.first_seen_ms, migrated.listed_ms, migrated.upload_ms), (None, None, None), "missing and negative times are unknown");
    assert!(host.port.statements.lock().unwrap().iter().any(|q| q.starts_with("LET $sid_uuid = <uuid>$sid;")), "a uuid subscription id is read in both forms");
    let row = measure_subscription(&f, None, false);
    assert_eq!(judged(&row), ("cut_off", "vanished", Some(5), None, false), "restored, pending, removed-state, zero and migrated left the listing");
    // the stored limit word for the same success time is reused without a receipt read
    let reused = subscription_facts(&host.port, &host, &ev, Some((s, LimitProof::Limited(Some(9)))), &cancel).unwrap();
    assert_eq!((reused.limit, host.receipt_calls.load(std::sync::atomic::Ordering::SeqCst)), (LimitProof::Limited(Some(9)), 1));
    let other_time = subscription_facts(&host.port, &host, &ev, Some((s - DAY_MS, LimitProof::None)), &cancel).unwrap();
    assert_eq!((other_time.limit, host.receipt_calls.load(std::sync::atomic::Ordering::SeqCst)), (LimitProof::None, 2));
    // never checked: no receipt read
    let never = evidence("youtube", sub, "https://www.youtube.com/@facts", None, None);
    assert_eq!(subscription_facts(&host.port, &host, &never, None, &cancel).unwrap().limit, LimitProof::Unproven);
    assert_eq!(host.receipt_calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    // cancel is looked at before the engine reads
    let cancelled = CancelFlag::new();
    cancelled.cancel();
    assert_eq!(subscription_facts(&host.port, &host, &ev, None, &cancelled).unwrap_err().code, voxvulgi_kernel::ErrorCode::Cancelled);
}

#[test]
fn wp0363_subscription_facts_request_bound() {
    // per measured subscription at most 4 + ceil(members / 200) store requests
    for n in [0usize, 1, 199, 200, 450, 1_000] {
        let host = FakeHost::new();
        let s = s0();
        let sub = "sub-text-id";
        for i in 0..n {
            let media = format!("v{i}");
            let item = format!("item-{i}");
            host.membership(sub, "youtube", &media, Some((&item, "available")), Some(s - DAY_MS), Some(s));
            if i % 2 == 0 {
                host.upload("youtube", &media, s - 9 * DAY_MS);
            }
        }
        let ev = evidence("youtube", sub, "https://www.youtube.com/@bound", Some(s), None);
        let before = host.port.requests();
        subscription_facts(&host.port, &host, &ev, None, &CancelFlag::new()).unwrap();
        let used = host.port.requests() - before;
        assert!(used <= 4 + (n as u64).div_ceil(200), "{n} members: {used} requests");
    }
}

#[test]
fn wp0363_review5_real_data_shapes() {
    let s = s0();
    let key = "0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f";
    // equal error and success times (the old engine's failed checks): no clean walk from that check
    let (last, clean) = measure_source(key, &[facts("youtube", Some(s), Some(s), LimitProof::None, good(3))], None, now_ms());
    assert_eq!((judged(&last), clean), (("blocked", "failed", Some(s), None, false), None));
    // members listed a few seconds before the success time: the listing cannot be placed
    let early: Vec<MemberFact> = (0..1_291).map(|i| member(&format!("v{i}"), Some(s - 1_000 - (i as i64 % 18) * 1_000), i % 3 == 0, Some(noon(day(-400))))).collect();
    let row = measure_subscription(&ok(early.clone()), None, false);
    assert_eq!(judged(&row), ("empty_unconfirmed", "not_measured", None, None, false));
    assert_eq!((row.listed, row.downloaded, row.vanished, row.missing_dated, row.missing_undated, row.missing_unseen, row.undated), (0, 0, 0, 0, 0, 0, 0));
    assert!(row.facts().missing_dated_ms.is_empty() && row.facts().missing_undated_seen_ms.is_empty());
    // and with a failed check at the same time: failed, still nothing vanished
    let failed = measure_subscription(&facts("youtube", Some(s), Some(s), LimitProof::None, early.clone()), None, false);
    assert_eq!((failed.reason.as_str(), failed.vanished, failed.listed), ("failed", 0, 0));
    // the readers show no vanished or missing number for such a walk: the cell carries no numbers
    let (last, clean) = measure_source(key, &[ok(early)], None, now_ms());
    assert_eq!((last.vanished, clean), (0, None));
    let window = voxvulgi_walks::EventWindow { event_id: "e".repeat(64), first_day: 20260615, last_day: 20260617, offset_min: 540, ev_rev: 1 };
    let source = voxvulgi_walks::KnownSource { source_key: key.into(), out_of_reach: false, via_group: false, last: Some(last), clean: None };
    let cell = voxvulgi_walks::source_cell(&window, &source);
    assert_eq!((cell.s.as_deref(), cell.r.as_str(), cell.a, cell.b), (Some("open"), "not_measured", None, None));
}
