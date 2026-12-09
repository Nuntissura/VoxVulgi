//! The measurement of a subscription's check and of a source (decisions walk-measurement and
//! qualifying-test). Pure: no store, no clock but `now_ms`.
//!
//! Times count only when above 0 (an upload time of 0 or less is undated; a member without a
//! listing time was not listed; one without a first-seen time could be from any window). Instagram
//! story ids are left out of every test and only counted.

use crate::rows::{walk_key, WalkFacts, WalkRow};
use crate::{IndexReceipt, RefreshEvidence, MAX_MISSING, RULE_VERSION, STORY_PREFIX};

/// Whether the newest check had no item limit, read from its index receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitProof {
    None,
    Limited(Option<u64>),
    Unproven,
}

impl LimitProof {
    pub fn word(self) -> &'static str {
        match self {
            LimitProof::None => "none",
            LimitProof::Limited(_) => "limited",
            LimitProof::Unproven => "unproven",
        }
    }

    /// The proof a stored walk keeps: its limit word and, for `limited`, the number of its reason.
    pub fn of_walk(walk: &WalkRow) -> Option<LimitProof> {
        match walk.limit.as_str() {
            "none" => Some(LimitProof::None),
            "limited" => Some(LimitProof::Limited(if walk.reason == "limited" { walk.a.map(|a| a as u64) } else { None })),
            "unproven" => Some(LimitProof::Unproven),
            _ => None,
        }
    }
}

/// One member of a subscription; each time is Some only when the stored value is above 0.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemberFact {
    pub media_id: String,
    pub first_seen_ms: Option<i64>,
    pub listed_ms: Option<i64>,
    pub downloaded: bool,
    pub operator_deleted: bool,
    pub upload_ms: Option<i64>,
}

/// What the archiver holds of one subscription.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubscriptionFacts {
    pub evidence: RefreshEvidence,
    pub limit: LimitProof,
    pub members: Vec<MemberFact>,
}

pub fn is_story(media_id: &str) -> bool {
    media_id.starts_with(STORY_PREFIX)
}

/// The limit proof of the check at `success_ms` (decision qualifying-test, step 6): unproven
/// without a receipt, when its phase is not `complete`, when the listing is not complete, without
/// a start time above 0, or when the success time is outside the receipt's start and save times;
/// limited when it names an item limit (requested first, then effective) or is a canary; else none.
pub fn limit_proof(success_ms: i64, receipt: Option<&IndexReceipt>) -> LimitProof {
    let Some(r) = receipt else { return LimitProof::Unproven };
    let started = r.started_at_ms.filter(|s| *s > 0);
    let inside = started.is_some_and(|s| s <= success_ms && success_ms <= r.updated_at_ms);
    if r.phase != "complete" || !r.source_complete || !inside {
        return LimitProof::Unproven;
    }
    match r.requested_limit.or(r.effective_limit) {
        Some(n) => LimitProof::Limited(Some(n)),
        None if r.canary_only => LimitProof::Limited(None),
        None => LimitProof::None,
    }
}

fn positive(t: Option<i64>) -> Option<i64> {
    t.filter(|t| *t > 0)
}

/// The facts of the listing at `success`: counts, the bounded lists and the start.
fn listing_facts(row: &mut WalkRow, facts: &SubscriptionFacts, success: Option<i64>) -> (usize, usize) {
    let instagram = facts.evidence.service == "instagram";
    let (mut dated, mut seen) = (Vec::new(), Vec::new());
    let mut members = 0;
    for m in &facts.members {
        if instagram && is_story(&m.media_id) {
            row.stories += 1;
            continue;
        }
        members += 1;
        let listed = success.is_some_and(|s| positive(m.listed_ms).is_some_and(|l| l >= s));
        if m.operator_deleted {
            row.operator_deleted += 1;
        }
        if !listed {
            if success.is_some() && !m.operator_deleted {
                row.vanished += 1;
            }
            continue;
        }
        row.listed += 1;
        if m.downloaded {
            row.downloaded += 1;
        }
        if m.operator_deleted {
            continue;
        }
        let upload = positive(m.upload_ms);
        match upload {
            Some(u) => {
                row.oldest_ms = Some(row.oldest_ms.map_or(u, |o| o.min(u)));
                row.newest_ms = Some(row.newest_ms.map_or(u, |o| o.max(u)));
            }
            None => row.undated += 1,
        }
        if m.downloaded {
            continue;
        }
        match (upload, positive(m.first_seen_ms)) {
            (Some(u), _) => {
                row.missing_dated += 1;
                dated.push(u);
            }
            (None, Some(f)) => {
                row.missing_undated += 1;
                seen.push(f);
            }
            (None, None) => {
                row.missing_undated += 1;
                row.missing_unseen += 1;
            }
        }
    }
    // review-5: when members exist but none is listed, the listing itself could not be placed
    // (membership times before the success time): nothing counts as vanished.
    if row.listed == 0 {
        row.vanished = 0;
    }
    row.start_proven = row.listed > 0 && row.undated == 0 && row.oldest_ms.is_some();
    row.over = dated.len() > MAX_MISSING || seen.len() > MAX_MISSING;
    for list in [&mut dated, &mut seen] {
        list.sort_unstable();
        list.truncate(MAX_MISSING);
    }
    let walk_facts = WalkFacts { sub: Some(facts.evidence.subscription_id.clone()), job: None, missing_dated_ms: dated, missing_undated_seen_ms: seen };
    row.facts_json = serde_json::to_string(&walk_facts).unwrap_or_else(|_| "{}".into());
    (members, row.listed as usize)
}

/// The measurement of the check at `success_ms` (default: the evidence's own success time), by the
/// steps of decision qualifying-test in their order. Step 4: an error time at or after the success
/// time makes the newest state blocked, failed (review-5: equal times mean the check failed).
/// `ignore_later_error` skips step 4, so the check at the success time is still measured.
pub fn measure_subscription(facts: &SubscriptionFacts, success_ms: Option<i64>, ignore_later_error: bool) -> WalkRow {
    let ev = &facts.evidence;
    let success = positive(success_ms.or(ev.success_ms));
    let error = positive(ev.error_ms);
    let mut row = WalkRow {
        slot: "last".into(),
        via: "subscription".into(),
        success_ms: success,
        error_ms: error,
        limit: if success.is_some() { facts.limit.word().into() } else { LimitProof::Unproven.word().into() },
        subscriptions: 1,
        rule: RULE_VERSION,
        ..WalkRow::default()
    };
    let (members, listed) = listing_facts(&mut row, facts, success);
    let instagram = ev.service == "instagram";
    let early: Option<(&str, &str, Option<i64>, Option<i64>)> = if ev.service == "image" {
        Some(("cut_off", "image_pages", ev.page_limit.map(|p| p as i64), None))
    } else if instagram && !(ev.include_posts && ev.include_reels) {
        let a = match (ev.include_posts, ev.include_reels) {
            (false, true) => 1,
            (true, false) => 2,
            _ => 3,
        };
        Some(("cut_off", "partial_kinds", Some(a), None))
    } else if success.is_none() {
        Some(match error {
            None => ("empty_unconfirmed", "never_checked", None, None),
            Some(e) => ("blocked", "failed", Some(e), None),
        })
    } else if !ignore_later_error && error.is_some_and(|e| Some(e) >= success) {
        Some(("blocked", "failed", error, None))
    } else {
        None
    };
    match early {
        Some((end, reason, a, b)) => {
            row.end = end.into();
            row.reason = reason.into();
            row.a = a;
            row.b = b;
            row.qualifies = false;
            row
        }
        None => judge_listing(row, facts, members, listed, instagram),
    }
}

/// Steps 5 to 9: the settings test, the limit proof, the listing marks and earlier items.
fn judge_listing(mut row: WalkRow, facts: &SubscriptionFacts, members: usize, listed: usize, instagram: bool) -> WalkRow {
    let success = row.success_ms.unwrap_or(0);
    let (end, reason, a, b): (&str, &str, Option<i64>, Option<i64>) = if instagram && positive(facts.evidence.row_updated_ms).is_some_and(|u| u > success) {
        ("cut_off", "partial_kinds", Some(4), None)
    } else {
        match facts.limit {
            LimitProof::Unproven => ("empty_unconfirmed", "not_measured", None, None),
            LimitProof::Limited(n) => ("cut_off", "limited", n.map(|n| n as i64), None),
            LimitProof::None if members == 0 => ("empty_unconfirmed", "empty_listing", None, None),
            LimitProof::None if listed == 0 => ("empty_unconfirmed", "not_measured", None, None),
            LimitProof::None if row.vanished > 0 => ("cut_off", "vanished", Some(row.vanished as i64), None),
            LimitProof::None => ("true_end", "read_past", Some(success), Some(row.undated as i64)),
        }
    };
    row.end = end.into();
    row.reason = reason.into();
    row.a = a;
    row.b = b;
    row.qualifies = end == "true_end";
    row
}

/// The time of a check's newest state: its error time when later, else its success time.
fn newest(row: &WalkRow) -> i64 {
    row.success_ms.unwrap_or(0).max(row.error_ms.unwrap_or(0))
}

/// Finishes a measurement as one record of the source.
fn as_record(mut row: WalkRow, source_key: &str, slot: &str, subscriptions: usize, now_ms: i64) -> WalkRow {
    row.walk_key = walk_key(source_key, slot);
    row.slot = slot.into();
    row.subscriptions = subscriptions as u64;
    row.measured_at_ms = now_ms;
    row.rule = crate::RULE_VERSION;
    row.hash = row.content_hash();
    row.rev = 0;
    row
}

/// The `last` and `clean` records of a source (decision qualifying-test): one source qualifies
/// when any of its subscriptions' checks qualifies; its clean walk is the qualifying measurement
/// with the latest success time (ties: the smallest subscription id) among each subscription's
/// current check and the stored clean walk measured again from today's rows by the listing steps
/// only (its stored limit word; the settings test is skipped for a check whose success time is the
/// stored clean walk's); its last walk is the clean walk when the newest check qualifies, else the
/// newest non-qualifying result. No subscription: last = blocked, subscription_gone; no clean.
pub fn measure_source(source_key: &str, subscriptions: &[SubscriptionFacts], stored_clean: Option<&WalkRow>, now_ms: i64) -> (WalkRow, Option<WalkRow>) {
    let count = subscriptions.len();
    if subscriptions.is_empty() {
        let gone = WalkRow { end: "blocked".into(), reason: "subscription_gone".into(), via: "subscription".into(), limit: "unproven".into(), ..WalkRow::default() };
        return (as_record(gone, source_key, "last", 0, now_ms), None);
    }
    let stored = stored_clean.filter(|c| c.qualifies).map(|c| (c.facts().sub, c.success_ms));
    let mut candidates: Vec<(i64, &str, WalkRow)> = Vec::new();
    let mut current: Vec<(&str, WalkRow)> = Vec::new();
    let mut failed_again: Option<WalkRow> = None;
    for f in subscriptions {
        let id = f.evidence.subscription_id.as_str();
        let mut judged = f.clone();
        if stored.as_ref().is_some_and(|(sub, at)| sub.as_deref() == Some(id) && *at == positive(f.evidence.success_ms)) {
            judged.evidence.row_updated_ms = None;
        }
        let now = measure_subscription(&judged, None, false);
        // only an error strictly later than the success time leaves a good check at the success
        // time; equal times mean that check failed (review-5)
        let later_error = now.reason == "failed" && now.success_ms.is_some_and(|s| now.error_ms.is_some_and(|e| e > s));
        let at_success = if later_error { measure_subscription(&judged, None, true) } else { now.clone() };
        if at_success.qualifies {
            candidates.push((at_success.success_ms.unwrap_or(0), id, at_success));
        }
        if let Some((Some(_), Some(at))) = stored.as_ref().filter(|(sub, _)| sub.as_deref() == Some(id)) {
            let mut again = f.clone();
            again.limit = LimitProof::None;
            again.evidence.include_posts = true;
            again.evidence.include_reels = true;
            again.evidence.row_updated_ms = None;
            again.evidence.error_ms = None;
            let remeasured = measure_subscription(&again, Some(*at), true);
            if remeasured.qualifies {
                candidates.push((*at, id, remeasured));
            } else {
                failed_again = Some(remeasured);
            }
        }
        current.push((id, now));
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    let mut clean = candidates.into_iter().next().map(|(_, _, row)| row);
    // A stored clean walk that no longer qualifies (an earlier item now counts as vanished, or its
    // subscription is no longer among the source's) is withdrawn: nothing is deleted, so the record
    // is written again with qualifies false, and every reader treats such a record as absent.
    if let (None, Some(stored)) = (&clean, stored_clean.filter(|c| c.qualifies)) {
        let mut withdrawn = failed_again.unwrap_or_else(|| WalkRow { end: "blocked".into(), reason: "subscription_gone".into(), a: None, b: None, ..stored.clone() });
        withdrawn.qualifies = false;
        clean = Some(withdrawn);
    }
    current.sort_by(|a, b| newest(&b.1).cmp(&newest(&a.1)).then(a.1.qualifies.cmp(&b.1.qualifies)).then(a.0.cmp(b.0)));
    let newest_check = current.into_iter().next().map(|(_, row)| row).expect("one subscription at least");
    let last = match (&clean, newest_check.qualifies) {
        (Some(c), true) if c.qualifies => c.clone(),
        _ => newest_check,
    };
    (as_record(last, source_key, "last", count, now_ms), clean.map(|c| as_record(c, source_key, "clean", count, now_ms)))
}
