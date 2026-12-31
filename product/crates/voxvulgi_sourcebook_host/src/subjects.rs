//! Subjects, linked subscriptions and books (WP-0361, VV-0361-TD-033 and TD-034): the commands,
//! `HostSync` (the engine's four public subscription read functions, hydration titles, identities
//! and the save sequence) and the `book_sync` and `subject_retire` runs. Records, planners, the
//! archiver reads and the sync driver live in `voxvulgi_subjects`; the host reads subscription rows
//! only through `desktop_{youtube,instagram,tiktok,image}_subscriptions` and writes none.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use voxvulgi_annotations::{fold_tag_name, ItemIdentity, PlanOutcome, SaveContext};
use voxvulgi_kernel::{now_ms, CancelFlag, ErrorCode, OperationId, SbError, StorePort};
use voxvulgi_sourcebook::bulk::{plan_book_action, Action};
use voxvulgi_sourcebook::input::ids_of;
use voxvulgi_subjects::archiver::metadata_key;
use voxvulgi_subjects::names::{names_input, normalise_names};
use voxvulgi_subjects::plan::{plan_member, plan_subject_define};
use voxvulgi_subjects::sync::{concerned_subjects, group_subscriptions, link_sources, matching_subscriptions, run_sync, run_unlink, Progress, SavedChunk};
use voxvulgi_subjects::{profile_link, reads, retire, source_key, ProfileLink, SubjectKind, SubjectRow, SubscriptionRef, SyncHost};

use crate::items::{host_save, host_save_observed, identities, identities_titled};
use crate::port_ext::{decode, engine_error, read_at, text};
use crate::runs::{self, Finished, RunCtx};
use crate::save::{OnStale, SaveResult};
use crate::{canonical_sha256, new_uuid, Host};

/// A book-open sync starts at most once per subject in this time (VV-0361-TD-015).
const OPEN_SYNC_EVERY: Duration = Duration::from_secs(10 * 60);

/// The host side of the sync driver: subscriptions, titles, identities, chunk saves (with the
/// longest save-gate hold), real UUIDs and the run's actor.
pub(crate) struct HostSync<'a>(pub &'a Host, pub &'a str, pub bool, pub AtomicU64);

impl SyncHost for HostSync<'_> {
    fn subscriptions(&self) -> Result<Vec<SubscriptionRef>, SbError> { subscriptions(self.0) }
    fn titles(&self, item_ids: &[String]) -> Result<HashMap<String, Vec<String>>, SbError> { titles(self.0, item_ids) }
    fn new_ids(&self, n: usize) -> Vec<String> { (0..n).map(|_| new_uuid()).collect() }
    fn actor(&self) -> (String, bool) { (self.1.to_owned(), self.2) }
    fn identities(&self, ids: &[String]) -> Result<Vec<ItemIdentity>, SbError> {
        let mut found = identities(self.0, ids)?;
        Ok(ids.iter().filter_map(|id| found.remove(id).map(|(identity, _)| identity)).collect())
    }
    fn save(&self, command: &'static str, items: usize, cancel: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SavedChunk, SbError> {
        let hold = |details: &Value| { self.3.fetch_max(details["hold_ms"].as_u64().unwrap_or(0), Ordering::SeqCst); };
        match host_save_observed(self.0, command, &new_uuid(), self.1, items, cancel, || plan(), OnStale::Retry, &hold)? {
            SaveResult::Stored(_) => Ok(SavedChunk::default()),
            SaveResult::Applied { seqs, .. } => Ok(SavedChunk { applied: true, seqs }),
        }
    }
}

/// Every subscription row of the four services, through the engine's public read functions only.
pub(crate) fn subscriptions(host: &Host) -> Result<Vec<SubscriptionRef>, SbError> {
    let (store, paths) = (&host.store, &host.paths);
    let r = |service: &str, subscription_id: String, title: String, source_url: String, canonical_profile_id: Option<String>, active: bool, last_checked_at_ms: Option<i64>| {
        SubscriptionRef { service: service.into(), subscription_id, title, source_url, canonical_profile_id, active, last_checked_at_ms }
    };
    let mut out: Vec<SubscriptionRef> = store.desktop_youtube_subscriptions(paths).map_err(engine_error)?.into_iter()
        .map(|s| r("youtube", s.id, s.title, s.source_url, None, s.active, s.last_checked_at_ms)).collect();
    out.extend(store.desktop_instagram_subscriptions(paths).map_err(engine_error)?.into_iter()
        .map(|s| r("instagram", s.id, s.title, s.source_url, s.canonical_profile_id, s.active, s.last_success_at_ms)));
    out.extend(store.desktop_tiktok_subscriptions().map_err(engine_error)?.into_iter()
        .map(|s| r("tiktok", s.id, s.title, s.source_url, s.canonical_profile_id, s.active, s.last_success_at_ms)));
    out.extend(store.desktop_image_subscriptions().map_err(engine_error)?.into_iter()
        .map(|s| r("image", s.id, s.title, s.source_url, None, s.active, s.last_success_at_ms)));
    Ok(out)
}

/// The titles an item is named by (decision names-and-matching): the display title of the engine's
/// hydration, the provider's raw title (read by record key) and the library title, each once.
pub(crate) fn titles(host: &Host, ids: &[String]) -> Result<HashMap<String, Vec<String>>, SbError> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    let mut add = |id: &str, title: Option<&str>| {
        let list = out.entry(id.to_owned()).or_default();
        title.filter(|t| !t.trim().is_empty() && !list.iter().any(|l| l == t)).inspect(|t| list.push((*t).to_owned()));
    };
    for chunk in ids.chunks(400) {
        let found = identities_titled(host, chunk)?;
        let keys: Vec<String> = found.values().filter_map(|(i, _, _)| Some(metadata_key(i.service.as_deref()?, i.media_id.as_deref()?))).collect();
        let raw: Vec<(String, String, Option<String>)> = read_at(host.port(),
            "SELECT VALUE [service, media_id, raw_title] FROM $keys.map(|$k| type::record('media_provider_metadata', $k)) WHERE media_id != NONE;",
            json!({"keys": keys}), 0)?;
        let raw: HashMap<(String, String), Option<String>> = raw.into_iter().map(|(s, m, t)| ((s, m), t)).collect();
        for row in host.store.desktop_library_query_rows(&found.keys().cloned().collect::<Vec<_>>(), None).map_err(engine_error)? {
            let row = serde_json::to_value(row).map_err(|e| decode(&e.to_string()))?;
            add(row["id"].as_str().unwrap_or_default(), row["title"].as_str());
        }
        for (id, (identity, _, title)) in &found {
            add(id, title.as_deref());
            let key = (identity.service.clone().unwrap_or_default(), identity.media_id.clone().unwrap_or_default());
            add(id, raw.get(&key).and_then(|t| t.as_deref()));
        }
    }
    Ok(out)
}

pub(crate) fn id_of(input: &Value, field: &str) -> Result<String, SbError> {
    uuid::Uuid::parse_str(text(input, field).unwrap_or_default()).map(|u| u.to_string())
        .map_err(|_| SbError::invalid_input(format!("Send {field} as the id of a subject.")))
}

fn context(op: &str, op_hash: String, actor: &str, actor_verified: bool) -> SaveContext {
    SaveContext { save_id: new_uuid(), op_id: op.to_owned(), op_hash, actor: actor.to_owned(), actor_verified, at_ms: now_ms() }
}

/// The subject record `subject_id`, or NOT_FOUND.
pub(crate) fn subject(port: &dyn StorePort, subject_id: &str) -> Result<SubjectRow, SbError> {
    reads::subject_row(port, subject_id)?.ok_or_else(|| SbError::new(ErrorCode::NotFound, "No such subject exists; reload the list."))
}

impl Host {
    /// Read active group identities without triggering book synchronization.
    pub fn linked_group_context(&self, subject_id: &str) -> Result<Vec<Value>, SbError> {
        let port = self.port();
        let ids: Vec<_> = reads::groups_of(port, subject_id)?.into_iter().map(|link| link.group_id).collect();
        let mut groups = reads::subject_rows(port, &ids)?;
        groups.sort_by(|a, b| a.subject_id.cmp(&b.subject_id));
        Ok(groups.into_iter()
            .filter(|group| group.is_active() && group.kind == SubjectKind::Group)
            .map(|group| json!({"subject_id":group.subject_id,"name":group.name}))
            .collect())
    }
}

fn trace<T>(host: &Host, command: &str, kind: Option<SubjectKind>, result: &Result<T, SbError>) {
    let outcome = result.as_ref().map_or_else(|e| e.code.as_str(), |_| "ok");
    host.emit("sourcebook_subject", json!({"command": command, "kind": kind.map(SubjectKind::as_str), "outcome": outcome}), "info");
}

fn step(ctx: &RunCtx, p: Progress) {
    ctx.progress(voxvulgi_sourcebook::bulk::Progress { phase: p.phase, done: p.done, total: p.total });
}

/// `sourcebook.subjects.list`.
pub(crate) fn list(host: &Host, input: &Value) -> Result<Value, SbError> {
    let started = Instant::now();
    let flag = |field: &str, default: bool| input.get(field).and_then(Value::as_bool).unwrap_or(default);
    let mut subjects = reads::list_subjects(host.port(), flag("include_retired", false), flag("with_counts", true))?;
    subjects.retain(|s| reads::matches_query(s, text(input, "query")));
    Ok(json!({"subjects": subjects, "elapsed_ms": started.elapsed().as_millis() as u64}))
}

/// Starts a `book_sync` run of the subjects (`unlink`: those sources leave the subject's books,
/// without a source read), then their calendar syncs (WP-0362; throttled when a book `opened`).
/// Answers `{run_id}`; BUSY while another exclusive run runs.
pub(crate) fn start_sync(host: &Host, run_id: String, subject_ids: Vec<String>, unlink: Option<(String, Vec<String>)>, actor: &str, verified: bool, opened: bool) -> Result<Value, SbError> {
    let actor = actor.to_owned();
    let hash = canonical_sha256(&json!({"command": "sourcebook.book.sync", "subjects": subject_ids, "unlink": unlink, "run_id": run_id}));
    runs::start(host, run_id.clone(), "book_sync", hash, move |host: &Host, ctx: &RunCtx| {
        let started = Instant::now();
        let sync = HostSync(host, &actor, verified, AtomicU64::new(0));
        let result = match &unlink {
            Some((subject_id, keys)) => run_unlink(host.port(), &sync, subject_id, keys, &|p| step(ctx, p), &ctx.cancel),
            None => run_sync(host.port(), &sync, &subject_ids, &|p| step(ctx, p), &ctx.cancel),
        };
        // WP-0363: the colour run measures these subjects also after a sync that ended in an error.
        let mut report = result.map_err(|e| { crate::walks::wanted(host, &subject_ids, &[], &[]); (e, Value::Null) })?;
        report.elapsed_ms = started.elapsed().as_millis() as u64;
        host.emit("sourcebook_sync", json!({
            "run_id": run_id, "subjects": report.subjects, "sources": report.sources, "members_read": report.members_read, "changed": report.changed,
            "chunks": report.chunks, "max_hold_ms": sync.3.load(Ordering::SeqCst), "read_ms": report.read_ms, "elapsed_ms": report.elapsed_ms,
        }), "info");
        crate::calendar::follow(host, &subject_ids, &actor, verified, opened);
        crate::walks::wanted(host, &subject_ids, &[], &[]);
        Ok(Finished { counts: json!({"items": report.members_read, "changed": report.changed}), report: json!(report) })
    })
}

/// A sync started by a change (link, member, names): its run id, or null while another exclusive
/// run runs (the next open or Update now brings the book up to date).
fn follow_up(host: &Host, subject_ids: Vec<String>, actor: &str, verified: bool) -> Value {
    crate::walks::wanted(host, &subject_ids, &[], &[]);
    start_sync(host, new_uuid(), subject_ids, None, actor, verified, false).map_or(Value::Null, |v| v["run_id"].clone())
}

/// A book opened (subject page or Subject filter): a sync behind it, at most once per subject per
/// 10 minutes and never in Safe Mode; a busy run table waits for the next open.
pub(crate) fn book_opened(host: &Host, subject_id: &str) -> Value {
    if !host.queue_runs.load(Ordering::SeqCst) || crate::restore_host::saves_on(host).is_err() {
        return Value::Null;
    }
    let Ok(mut opens) = host.book_opens.lock() else { return Value::Null };
    if opens.get(subject_id).is_some_and(|at| at.elapsed() < OPEN_SYNC_EVERY) {
        return Value::Null;
    }
    let run = start_sync(host, new_uuid(), vec![subject_id.to_owned()], None, "voxvulgi", true, true).map_or(Value::Null, |v| v["run_id"].clone());
    if !run.is_null() {
        opens.insert(subject_id.to_owned(), Instant::now());
    }
    run
}

/// `sourcebook.book.sync {subject_id | null}` (Update now; also in Safe Mode).
pub(crate) fn sync_start(host: &Host, input: &Value, op: &OperationId, actor: &str, verified: bool) -> Result<Value, SbError> {
    let ids = match input.get("subject_id") {
        None | Some(Value::Null) => voxvulgi_subjects::sync::active_subject_ids(host.port())?,
        Some(_) => vec![subject(host.port(), &id_of(input, "subject_id")?)?.subject_id],
    };
    crate::restore_host::saves_on(host)?;
    start_sync(host, op.as_str().to_owned(), ids, None, actor, verified, false)
}

/// `sourcebook.subject.get`: the subject, its groups, members, note, sources (with the
/// subscriptions each matches, read through the engine) and its book counts. No write.
pub(crate) fn get(host: &Host, input: &Value) -> Result<Value, SbError> {
    let port = host.port();
    let id = id_of(input, "subject_id")?;
    let row = subject(port, &id)?;
    let groups: Vec<String> = reads::groups_of(port, &id)?.into_iter().map(|m| m.group_id).collect();
    let members: Vec<String> = reads::members_of(port, &id)?.into_iter().map(|m| m.person_id).collect();
    let entries = reads::list_subjects(port, true, true)?;
    // Only active groups and members are listed; a retired one's link row stays (D1, Undo brings it back).
    let pick = |ids: &[String]| entries.iter().filter(|e| e.state == "active" && ids.contains(&e.subject_id)).collect::<Vec<_>>();
    let links: Vec<_> = reads::links_of(port, &id)?.into_iter().filter(|l| !l.is_listing()).collect(); // WP-0373: sourcebook.sources.list serves the listings
    let keys: Vec<String> = links.iter().map(|l| l.source_key.clone()).collect();
    let (sources, subs) = (reads::sources(port, &keys)?, subscriptions(host)?);
    let rows: Vec<Value> = links.iter().map(|link| {
        let source = sources.iter().find(|s| s.source_key == link.source_key);
        let matched = source.map(|s| matching_subscriptions(s, &subs)).unwrap_or_default();
        json!({
            "source_key": link.source_key, "service": source.map(|s| &s.service), "profile_link": source.map(|s| &s.profile_link),
            "label": source.map(|s| &s.label), "linked": link.linked, "found": !matched.is_empty(),
            "subscriptions": matched.iter().map(|m| json!({"subscription_id": m.subscription_id, "title": m.title, "active": m.active,
                "last_checked_at_ms": m.last_checked_at_ms})).collect::<Vec<_>>(),
            "items": link.sync.get("in_library"), "not_downloaded": link.sync.get("not_downloaded"), "synced_at_ms": link.synced_at_ms,
        })
    }).collect();
    let counts = reads::book_counts(port, &id)?;
    let note = reads::subject_note(port, &id)?.map(|n| json!({"text": n.text, "rev": n.rev, "updated_at_ms": n.updated_at_ms}));
    let sync_run_id = if row.is_active() { book_opened(host, &id) } else { Value::Null };
    Ok(json!({
        "subject": entries.iter().find(|e| e.subject_id == id), "groups": pick(&groups), "members": pick(&members), "note": note, "sources": rows,
        "book": {"in_book": counts.in_book, "hidden_in_book": counts.hidden_in_book, "undated": counts.undated,
            "last_sync_at_ms": links.iter().filter_map(|l| l.synced_at_ms).max(), "sync_run_id": sync_run_id},
    }))
}

/// `sourcebook.subscriptions.list {service, query, subject_id}`: one entry per profile link with
/// the subjects it is linked to (read-only, at most 2,000).
pub(crate) fn subscriptions_list(host: &Host, input: &Value) -> Result<Value, SbError> {
    let started = Instant::now();
    let service = text(input, "service").filter(|s| !s.is_empty());
    if service.is_some_and(|s| !voxvulgi_subjects::profile::SERVICES.contains(&s)) {
        return Err(SbError::invalid_input("Send service as youtube, instagram, tiktok, image or null."));
    }
    let query = text(input, "query").map(fold_tag_name).filter(|q| !q.is_empty());
    let subs: Vec<SubscriptionRef> = subscriptions(host)?.into_iter().filter(|s| service.is_none_or(|w| s.service == w)).collect();
    let mut groups = group_subscriptions(&subs);
    groups.retain(|g| query.as_ref().is_none_or(|q| [&g.profile_link, &g.label].into_iter().chain(g.subscriptions.iter().map(|s| &s.title)).any(|t| fold_tag_name(t).contains(q))));
    let pairs: Vec<(String, String)> = read_at(host.port(), reads::LINKED_LINKS_SQL, json!({}), 0)?;
    let mut linked: BTreeMap<String, Vec<String>> = BTreeMap::new();
    pairs.into_iter().for_each(|(subject, key)| linked.entry(key).or_default().push(subject));
    let total = groups.len();
    let sources: Vec<Value> = groups.into_iter().take(voxvulgi_subjects::schema::MAX_LINK_LIST).map(|g| {
        let mut entry = json!(g);
        entry["linked_to"] = json!(linked.get(&g.source_key).cloned().unwrap_or_default());
        entry
    }).collect();
    Ok(json!({"sources": sources, "total": total, "elapsed_ms": started.elapsed().as_millis() as u64}))
}

/// `sourcebook.subject.define`: create (subject_id null) or change kind, names or begin date.
pub(crate) fn define(host: &Host, input: &Value, op: &OperationId, actor: &str, verified: bool, cancel: &CancelFlag) -> Result<Value, SbError> {
    let port = host.port();
    let kind = SubjectKind::parse(text(input, "kind").unwrap_or_default())?;
    let names = names_input(input.get("names").unwrap_or(&Value::Null))?;
    let fold = normalise_names(&names)?[0].fold.clone();
    let begin = text(input, "begin_date").filter(|t| !t.is_empty()).map(str::to_owned);
    let expected_rev = input.get("expected_rev").and_then(Value::as_u64).unwrap_or(0);
    let confirm = input.get("confirm_duplicate").and_then(Value::as_bool).unwrap_or(false);
    let existing = match input.get("subject_id") {
        None | Some(Value::Null) => None,
        Some(_) => Some(subject(port, &id_of(input, "subject_id")?)?),
    };
    match &existing {
        None => reads::check_new_subject_room(port)?,
        Some(row) => reads::check_kind_change(port, row, kind)?,
    }
    let subject_id = existing.as_ref().map_or_else(new_uuid, |row| row.subject_id.clone());
    let op_hash = canonical_sha256(&json!({"command": "sourcebook.subject.define", "subject_id": input.get("subject_id"), "kind": kind.as_str(),
        "names": names, "begin_date": begin, "expected_rev": expected_rev, "confirm_duplicate": confirm}));
    let ctx = context(op.as_str(), op_hash, actor, verified);
    let plan = || {
        let current = existing.as_ref().map(|_| subject(port, &subject_id)).transpose()?;
        let similar = if current.is_none() { reads::similar_subject(port, kind, &fold, Some(op.as_str()))? } else { None };
        plan_subject_define(&subject_id, current.as_ref(), &names, kind, begin.as_deref(), expected_rev, similar.as_ref(), confirm, &ctx)
    };
    let result = host_save(host, "sourcebook.subject.define", op.as_str(), actor, 1, cancel, plan, OnStale::Conflict);
    trace(host, "sourcebook.subject.define", Some(kind), &result);
    match result? {
        SaveResult::Stored(mut value) => {
            // The similar subjects as list entries, with their groups for "Summer (ODD YOUTH)".
            if let Some(similar) = value.get_mut("similar").and_then(Value::as_array_mut) {
                let entries = reads::list_subjects(port, false, false)?;
                similar.iter_mut().for_each(|s| if let Some(e) = entries.iter().find(|e| s["subject_id"] == e.subject_id.as_str()) { *s = json!(e) });
            }
            Ok(value)
        }
        SaveResult::Applied { plan, .. } => {
            // A names change of a group member re-evaluates her books (decision members).
            let renamed = existing.is_some() && plan.entries.iter().any(|e| e.kind == voxvulgi_kernel::EntryKind::SubjectNames);
            let sync = if renamed && !reads::groups_of(port, &subject_id)?.is_empty() { follow_up(host, vec![subject_id.clone()], actor, verified) } else { Value::Null };
            Ok(json!({"subject_id": subject_id, "rev": plan.expected.first().map_or(1, |(_, rev)| rev + 1), "created": existing.is_none(), "sync_run_id": sync}))
        }
    }
}

/// `sourcebook.subject.retire {subject_id, into_subject_id}` (a `subject_retire` run).
pub(crate) fn retire(host: &Host, input: &Value, op: &OperationId, actor: &str, verified: bool) -> Result<Value, SbError> {
    let port = host.port();
    let source = subject(port, &id_of(input, "subject_id")?)?;
    let into = match input.get("into_subject_id") {
        None | Some(Value::Null) => None,
        Some(_) => Some(subject(port, &id_of(input, "into_subject_id")?)?.subject_id),
    };
    crate::restore_host::saves_on(host)?;
    let (actor, run_id, kind) = (actor.to_owned(), op.as_str().to_owned(), source.kind);
    runs::start(host, run_id, "subject_retire", canonical_sha256(input), move |host: &Host, ctx: &RunCtx| {
        let sync = HostSync(host, &actor, verified, AtomicU64::new(0));
        let result = retire::run_retire(host.port(), &sync, &source.subject_id, into.as_deref(), &|p| step(ctx, p), &ctx.cancel);
        trace(host, "sourcebook.subject.retire", Some(kind), &result);
        crate::walks::wanted(host, &[], &[source.subject_id.clone()].into_iter().chain(into.clone()).collect::<Vec<_>>(), &[]);
        let (report, changes) = result.map_err(|e| (e, Value::Null))?;
        ctx.keep_changes(changes.into_iter().map(|c| voxvulgi_sourcebook::bulk::Change {
            tag_id: c.tag_id, item_id: c.item_id, field: c.field, before: c.before, after: c.after,
        }).collect());
        let report = json!(report);
        Ok(Finished { counts: json!({"links_moved": report["links_moved"], "book_rows_moved": report["book_rows_moved"]}), report })
    })
}

/// `sourcebook.member.set {group_id, person_id, linked}`; a change starts a sync of the person.
pub(crate) fn member_set(host: &Host, input: &Value, op: &OperationId, actor: &str, verified: bool, cancel: &CancelFlag, seat_link_only: bool) -> Result<Value, SbError> {
    let port = host.port();
    let (group_id, person_id) = (id_of(input, "group_id")?, id_of(input, "person_id")?);
    let linked = input.get("linked").and_then(Value::as_bool)
        .ok_or_else(|| SbError::invalid_input("Send linked as true (add the member) or false (take her out)."))?;
    let op_hash = canonical_sha256(&json!({"command": "sourcebook.member.set", "group_id": group_id, "person_id": person_id, "linked": linked}));
    let ctx = context(op.as_str(), op_hash, actor, verified);
    let plan = || {
        let current = reads::member_row(port, &group_id, &person_id)?;
        if seat_link_only && (!linked || current.as_ref().is_some_and(|row| !row.linked)) {
            return Err(SbError::new(ErrorCode::NotPermitted, "Only the operator can restore a removed group membership."));
        }
        if linked && !current.as_ref().is_some_and(|row| row.linked) {
            reads::check_member_room(port, &group_id)?;
        }
        plan_member(&subject(port, &group_id)?, &subject(port, &person_id)?, current.as_ref(), linked, &ctx)
    };
    let result = host_save(host, "sourcebook.member.set", op.as_str(), actor, 1, cancel, plan, OnStale::Retry);
    trace(host, "sourcebook.member.set", Some(SubjectKind::Group), &result);
    match result? {
        SaveResult::Stored(mut value) => {
            value["sync_run_id"] = Value::Null;
            Ok(value)
        }
        SaveResult::Applied { plan, .. } => Ok(json!({"changed": true, "rev": plan.expected.first().map_or(1, |(_, rev)| rev + 1),
            "sync_run_id": follow_up(host, vec![person_id.clone()], actor, verified)})),
    }
}

/// `sourcebook.source.link {subject_id, profile_links, linked}`: linking defines the sources not
/// yet defined (labelled with the matching subscription's title) and links them, then syncs the
/// subject and, for a group, its members; unlinking is a `book_sync` run (BUSY while another
/// exclusive run runs). Never touches a subscription.
pub(crate) fn source_link(host: &Host, input: &Value, op: &OperationId, actor: &str, verified: bool, cancel: &CancelFlag) -> Result<Value, SbError> {
    let port = host.port();
    let row = subject(port, &id_of(input, "subject_id")?)?;
    let linked = input.get("linked").and_then(Value::as_bool)
        .ok_or_else(|| SbError::invalid_input("Send linked as true (link) or false (unlink)."))?;
    let wanted = input.get("profile_links").and_then(Value::as_array).filter(|l| (1..=voxvulgi_subjects::MAX_SOURCES).contains(&l.len()))
        .ok_or_else(|| SbError::new(ErrorCode::TooLarge, "Send profile_links as a list of 1 to 64 {service, profile_link}."))?;
    let groups = group_subscriptions(&subscriptions(host)?);
    let mut links: Vec<(ProfileLink, String)> = Vec::new();
    for entry in wanted {
        let (service, given) = (entry["service"].as_str().unwrap_or_default(), entry["profile_link"].as_str().unwrap_or_default().trim());
        let link = match given.strip_prefix(service).and_then(|rest| rest.strip_prefix(':')) {
            Some(_) => given.to_owned(),
            None => profile_link(service, given, None).link,
        };
        let group = groups.iter().find(|g| g.service == service && g.profile_link == link);
        links.push((ProfileLink { service: service.to_owned(), link: link.clone(), profile_id: group.and_then(|g| g.profile_id.clone()) },
            group.map_or_else(|| link.clone(), |g| g.label.clone())));
    }
    let concerned = concerned_subjects(port, &row.subject_id)?;
    let result = if linked {
        link_sources(port, &HostSync(host, actor, verified, AtomicU64::new(0)), &row.subject_id, &links, cancel)
            .map(|done| json!({"changed": done.changed, "unchanged": done.unchanged,
                "sync_run_id": if done.changed.is_empty() { Value::Null } else { follow_up(host, concerned, actor, verified) }}))
    } else {
        let keys: Vec<String> = links.iter().map(|(l, _)| source_key(&l.link)).collect();
        let (changed, unchanged): (Vec<String>, Vec<String>) = keys.into_iter()
            .partition(|k| reads::link_row(port, &row.subject_id, k).ok().flatten().is_some_and(|l| l.linked));
        if !changed.is_empty() {
            crate::walks::wanted(host, &concerned, &[], &[]);
        }
        let run = if changed.is_empty() { Ok(Value::Null) }
            else { start_sync(host, op.as_str().to_owned(), concerned, Some((row.subject_id.clone(), changed.clone())), actor, verified, false).map(|v| v["run_id"].clone()) };
        run.map(|run| json!({"changed": changed, "unchanged": unchanged, "sync_run_id": run}))
    };
    trace(host, "sourcebook.source.link", Some(row.kind), &result);
    result
}

/// `sourcebook.book.set {subject_id, item_ids 1..200, action}`: one save (decision bulk-book);
/// hide and show need the item in the book.
pub(crate) fn book_set(host: &Host, input: &Value, op: &OperationId, actor: &str, verified: bool, cancel: &CancelFlag) -> Result<Value, SbError> {
    let port = host.port();
    let subject_id = id_of(input, "subject_id")?;
    let ids = ids_of(input, voxvulgi_annotations::MAX_ITEMS_PER_CHUNK)?;
    let action = match text(input, "action").unwrap_or_default() {
        "add" => Action::BookAdd,
        "remove_added" => Action::BookRemoveAdded,
        "hide" => Action::BookHide,
        "show" => Action::BookShow,
        _ => return Err(SbError::invalid_input("Send action as add, remove_added, hide or show.")),
    };
    let op_hash = canonical_sha256(&json!({"command": "sourcebook.book.set", "subject_id": subject_id, "item_ids": ids, "action": input["action"]}));
    let ctx = context(op.as_str(), op_hash, actor, verified);
    let mut outcome = None;
    let plan = || {
        let found: Vec<ItemIdentity> = identities(host, &ids)?.into_values().map(|(identity, _)| identity).collect();
        let (plan, book) = plan_book_action(port, &found, &subject_id, action, &ids, &ctx)?;
        outcome = Some(book);
        Ok(plan)
    };
    let result = host_save(host, "sourcebook.book.set", op.as_str(), actor, ids.len(), cancel, plan, OnStale::Retry);
    trace(host, "sourcebook.book.set", None, &result);
    let answer = |book: voxvulgi_sourcebook::bulk::BookOutcome, seqs: Vec<u64>, retries: u32| json!({
        "changed": book.changed, "unchanged": book.unchanged, "still_from_source": book.still_from_source, "not_found": book.not_found,
        "journal_seqs": seqs.first().zip(seqs.last()).map(|(a, b)| json!([a, b])), "retries": retries,
    });
    match (result?, outcome) {
        (SaveResult::Applied { seqs, retries, .. }, Some(book)) => Ok(answer(book, seqs, retries)),
        (SaveResult::Stored(Value::Null), Some(book)) => Ok(answer(book, Vec::new(), 0)),
        (SaveResult::Stored(value), _) => Ok(value),
        (SaveResult::Applied { .. }, None) => Err(decode("the book save answered without its outcome")),
    }
}

/// `item.get`'s books and the sources they come from.
pub(crate) fn item_books(host: &Host, item_id: &str) -> Result<(Value, Value), SbError> {
    let port = host.port();
    let books = reads::item_books(port, item_id)?;
    let mut keys: Vec<String> = books.iter().flat_map(|b| b.book.basis.sources.iter().chain(&b.book.basis.group_sources).cloned()).collect();
    keys.sort();
    keys.dedup();
    let sources: Vec<Value> = reads::sources(port, &keys)?.into_iter()
        .map(|s| json!({"source_key": s.source_key, "label": s.label, "service": s.service})).collect();
    let books: Vec<Value> = books.iter().map(|b| b.answer()).collect();
    Ok((json!(books), json!(sources)))
}
