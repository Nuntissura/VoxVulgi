//! The book sync driver (lead decisions sync, members, archiver-reads, upload-dates;
//! VV-0361-TD-011, TD-012, TD-015, TD-017): for each subject, read its linked sources'
//! subscriptions (through the host, which calls the engine's read functions), their member items,
//! the titles of group-source items for "member only when named" and the upload dates; compute each
//! item's wanted basis; compare with the subject's book rows; write only rows that differ, in
//! chunks of at most 200 items through the host's save sequence, 50 ms apart, cancel between
//! chunks. A sync that finds nothing new writes nothing and adds no journal line.
//!
//! Also: unlink (detach and recompute without a source read), linking (define and link sources)
//! and the grouping of subscriptions by profile link for the link list. Nothing here writes a
//! subscription, membership, archiver or library row.

use crate::archiver::{available, members, upload_dates, Member};
use crate::names::{fold_titles, names_folded};
use crate::plan::{plan_book, plan_link_stats, plan_source_def, plan_source_link};
use crate::profile::{profile_link, source_key, ProfileLink, SERVICES};
use crate::reads::{book_rows, book_rows_every, check_source_room, groups_of, link_row, links_of, members_of, sources, subject_row};
use crate::retire::Change;
use crate::rows::{BookBasis, BookDates, BookRow, SourceLinkRow, SourceRow, SubjectRow};
use crate::schema::{SubjectKind, CHUNK_ITEMS, CHUNK_PAUSE_MS, LINK_COMMAND, MAX_BOOK_ITEMS, OUT_OF_REACH, READ_CHUNK, SYNC_COMMAND};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use voxvulgi_annotations::{ItemIdentity, PlanOutcome, SaveContext};
use voxvulgi_kernel::{now_ms, CancelFlag, ErrorCode, SbError, StorePort};

/// One subscription as the engine's public read functions answer it (the host converts).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubscriptionRef {
    /// `youtube`, `instagram`, `tiktok` or `image`.
    pub service: String,
    pub subscription_id: String,
    pub title: String,
    pub source_url: String,
    pub canonical_profile_id: Option<String>,
    pub active: bool,
    pub last_checked_at_ms: Option<i64>,
}

/// The result of one host save (`applied` false: nothing to do or already applied).
#[derive(Debug, Clone, Default)]
pub struct SavedChunk {
    pub applied: bool,
    pub seqs: Vec<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Progress {
    pub phase: &'static str,
    pub done: u64,
    pub total: u64,
}

/// What the host gives a sync, a retire or an undo run.
pub trait SyncHost: Send + Sync {
    /// Every subscription of every service, through the engine's read functions (read-only).
    fn subscriptions(&self) -> Result<Vec<SubscriptionRef>, SbError>;
    /// Per item, its titles (the display title of the engine hydration, plus the provider's raw
    /// title and the library title where they differ); missing items are absent.
    fn titles(&self, item_ids: &[String]) -> Result<HashMap<String, Vec<String>>, SbError>;
    /// Identities of existing library items (missing ids are left out).
    fn identities(&self, ids: &[String]) -> Result<Vec<ItemIdentity>, SbError>;
    /// One save of the host's save sequence; `plan` reads fresh on every call.
    fn save(&self, command: &'static str, items: usize, cancel: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SavedChunk, SbError>;
    /// `n` fresh UUID v4 strings (save and operation ids). The host overrides it with real UUID v4.
    fn new_ids(&self, n: usize) -> Vec<String> {
        pseudo_ids(n)
    }
    /// Who the run's saves are by: (actor, actor_verified).
    fn actor(&self) -> (String, bool) {
        ("operator".to_owned(), false)
    }
}

/// UUID v4-shaped ids from SHA-256 of the time, the process, the thread and a counter (the crate
/// has no random source; hosts override [`SyncHost::new_ids`]).
pub fn pseudo_ids(n: usize) -> Vec<String> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    (0..n)
        .map(|_| {
            let seed = format!("{}.{}.{:?}.{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0), std::process::id(), std::thread::current().id(), COUNTER.fetch_add(1, Ordering::SeqCst));
            let mut b: [u8; 16] = sha2::Sha256::digest(seed.as_bytes())[..16].try_into().expect("16 bytes");
            b[6] = (b[6] & 0x0f) | 0x40;
            b[8] = (b[8] & 0x3f) | 0x80;
            let h = hex::encode(b);
            format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
        })
        .collect()
}

use sha2::Digest;

/// A save context of a run: fresh save and operation ids from the host.
pub fn save_context(host: &dyn SyncHost, at_ms: i64) -> SaveContext {
    let ids = host.new_ids(4);
    let hex = |s: &String| s.replace('-', "");
    let (actor, actor_verified) = host.actor();
    SaveContext { save_id: ids[0].clone(), op_id: ids[1].clone(), op_hash: format!("{}{}", hex(&ids[2]), hex(&ids[3])), actor, actor_verified, at_ms }
}

/// A sync's report (trace row `sourcebook_sync` takes its counts; no names, no URLs).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SyncReport {
    pub subjects: u64,
    pub sources: u64,
    pub subscriptions: u64,
    pub members_read: u64,
    pub in_library: u64,
    pub not_downloaded: u64,
    pub added_to_book: u64,
    pub left_book: u64,
    pub changed: u64,
    pub unchanged: u64,
    pub refused_over_limit: u64,
    pub chunks: u64,
    pub cancelled: bool,
    pub read_ms: u64,
    pub elapsed_ms: u64,
}

impl SyncReport {
    fn add(&mut self, other: &SyncReport) {
        self.subjects += other.subjects;
        self.sources += other.sources;
        self.subscriptions += other.subscriptions;
        self.members_read += other.members_read;
        self.in_library += other.in_library;
        self.not_downloaded += other.not_downloaded;
        self.added_to_book += other.added_to_book;
        self.left_book += other.left_book;
        self.changed += other.changed;
        self.unchanged += other.unchanged;
        self.refused_over_limit += other.refused_over_limit;
        self.chunks += other.chunks;
        self.cancelled |= other.cancelled;
        self.read_ms += other.read_ms;
    }
}

/// The subscriptions a source stands for: every subscription of its service whose source URL gives
/// the same profile link, or (Instagram, TikTok) whose canonical profile id equals the source's.
pub fn matching_subscriptions<'a>(source: &SourceRow, subs: &'a [SubscriptionRef]) -> Vec<&'a SubscriptionRef> {
    subs.iter()
        .filter(|sub| sub.service == source.service)
        .filter(|sub| {
            let link = profile_link(&sub.service, &sub.source_url, sub.canonical_profile_id.as_deref());
            link.link == source.profile_link
                || (matches!(source.service.as_str(), "instagram" | "tiktok") && source.profile_id.is_some() && link.profile_id == source.profile_id)
        })
        .collect()
}

/// One entry of the link list: the subscriptions sharing a profile link.
#[derive(Debug, Clone, Serialize)]
pub struct SubscriptionGroup {
    pub source_key: String,
    pub service: String,
    pub profile_link: String,
    pub profile_id: Option<String>,
    /// The first non-empty subscription title (else the profile link).
    pub label: String,
    pub subscriptions: Vec<SubscriptionRef>,
    /// Two or more subscriptions share the profile link ("subscribed twice").
    pub twice: bool,
}

/// The subscriptions grouped by profile link (decision sources-and-links), sorted by service,
/// label fold and link.
pub fn group_subscriptions(subs: &[SubscriptionRef]) -> Vec<SubscriptionGroup> {
    let mut groups: BTreeMap<(String, String), SubscriptionGroup> = BTreeMap::new();
    for sub in subs {
        let link = profile_link(&sub.service, &sub.source_url, sub.canonical_profile_id.as_deref());
        let group = groups.entry((sub.service.clone(), link.link.clone())).or_insert_with(|| SubscriptionGroup {
            source_key: source_key(&link.link), service: sub.service.clone(), profile_link: link.link.clone(), profile_id: None,
            label: String::new(), subscriptions: Vec::new(), twice: false,
        });
        if group.profile_id.is_none() {
            group.profile_id = link.profile_id.clone();
        }
        if group.label.is_empty() && !sub.title.trim().is_empty() {
            group.label = sub.title.trim().to_owned();
        }
        group.subscriptions.push(sub.clone());
    }
    let mut out: Vec<SubscriptionGroup> = groups
        .into_values()
        .map(|mut g| {
            if g.label.is_empty() {
                g.label = g.profile_link.clone();
            }
            g.twice = g.subscriptions.len() > 1;
            g.subscriptions.sort_by(|a, b| a.subscription_id.cmp(&b.subscription_id));
            g
        })
        .collect();
    out.sort_by(|a, b| (&a.service, a.label.to_lowercase(), &a.profile_link).cmp(&(&b.service, b.label.to_lowercase(), &b.profile_link)));
    out
}

/// The wanted basis of one item (pure; decision members): the found own sources that list it, the
/// found group sources that list it and whose item names the person, plus the current row's
/// entries of sources whose subscriptions were not found (they change nothing, open decision 2),
/// and the current `added`.
pub fn wanted_basis(current: Option<&BookBasis>, sources: &BTreeSet<String>, group_sources: &BTreeSet<String>, not_found: &BTreeSet<String>) -> BookBasis {
    let keep = |list: Option<&Vec<String>>| -> Vec<String> { list.map(|l| l.iter().filter(|k| not_found.contains(*k)).cloned().collect()).unwrap_or_default() };
    BookBasis::new(
        sources.iter().cloned().chain(keep(current.map(|c| &c.sources))),
        group_sources.iter().cloned().chain(keep(current.map(|c| &c.group_sources))),
        current.is_some_and(|c| c.added),
    )
}

/// What a subject's sources bring (read once per sync, then compared with the rows).
#[derive(Default)]
struct Wanted {
    /// item -> own source keys listing it
    own: BTreeMap<String, BTreeSet<String>>,
    /// item -> group source keys listing it whose item names the person
    group: BTreeMap<String, BTreeSet<String>>,
    not_found: BTreeSet<String>,
    dates: HashMap<String, BookDates>,
    /// per own link: its statistics
    stats: BTreeMap<String, Value>,
}

/// Subscription members read once per run (the same subscription linked twice or a channel
/// subscribed twice is read once per subscription).
#[derive(Default)]
pub(crate) struct Cache {
    subs: Option<Vec<SubscriptionRef>>,
    members: HashMap<String, Vec<Member>>,
    available: HashMap<String, Option<i64>>,
}

impl Cache {
    fn subs(&mut self, host: &dyn SyncHost) -> Result<&[SubscriptionRef], SbError> {
        if self.subs.is_none() {
            self.subs = Some(host.subscriptions()?);
        }
        Ok(self.subs.as_deref().unwrap_or_default())
    }

    fn members(&mut self, port: &dyn StorePort, id: &str, report: &mut SyncReport) -> Result<Vec<Member>, SbError> {
        if let Some(found) = self.members.get(id) {
            return Ok(found.clone());
        }
        let list = members(port, id)?;
        report.members_read += list.len() as u64;
        report.subscriptions += 1;
        self.members.insert(id.to_owned(), list.clone());
        Ok(list)
    }

    fn available(&mut self, port: &dyn StorePort, ids: &[String]) -> Result<HashMap<String, i64>, SbError> {
        let missing: Vec<String> = ids.iter().filter(|id| !self.available.contains_key(*id)).cloned().collect();
        if !missing.is_empty() {
            let found = available(port, &missing)?;
            for id in missing {
                let at = found.get(&id).copied();
                self.available.insert(id, at);
            }
        }
        Ok(ids.iter().filter_map(|id| self.available.get(id).copied().flatten().map(|at| (id.clone(), at))).collect())
    }
}

fn linked_sources(port: &dyn StorePort, subject_id: &str) -> Result<Vec<SourceRow>, SbError> {
    // WP-0373 (VV-0373-TD-003): a listing of `sourcebook.source.add` brings nothing into a book
    let keys: Vec<String> = links_of(port, subject_id)?.into_iter().filter(|l| l.counts()).map(|l| l.source_key).collect();
    Ok(sources(port, &keys)?.into_iter().filter(|s| s.state != OUT_OF_REACH).collect()) // never read (WP-0363)
}

/// Reads what a subject's sources bring (decision members): own sources give every item; for a
/// person, the sources of her active groups give the items whose titles name her.
fn read_wanted(port: &dyn StorePort, host: &dyn SyncHost, subject: &SubjectRow, cache: &mut Cache, report: &mut SyncReport) -> Result<Wanted, SbError> {
    let own = linked_sources(port, &subject.subject_id)?;
    let own_keys: BTreeSet<String> = own.iter().map(|s| s.source_key.clone()).collect();
    let mut group_sources: Vec<SourceRow> = Vec::new();
    if subject.kind == SubjectKind::Person {
        let mut seen = BTreeSet::new();
        for membership in groups_of(port, &subject.subject_id)? {
            if subject_row(port, &membership.group_id)?.is_none_or(|g| !g.is_active()) {
                continue;
            }
            for source in linked_sources(port, &membership.group_id)? {
                if !own_keys.contains(&source.source_key) && seen.insert(source.source_key.clone()) {
                    group_sources.push(source);
                }
            }
        }
    }
    report.sources += (own.len() + group_sources.len()) as u64;
    let mut wanted = Wanted::default();
    // per source: (key, is_group, member items with a library id, subscription ids)
    let mut listed: Vec<(String, bool, Vec<Member>, Vec<String>)> = Vec::new();
    for (source, is_group) in own.iter().map(|s| (s, false)).chain(group_sources.iter().map(|s| (s, true))) {
        let subs: Vec<SubscriptionRef> = matching_subscriptions(source, cache.subs(host)?).into_iter().cloned().collect();
        if subs.is_empty() {
            wanted.not_found.insert(source.source_key.clone());
            if !is_group {
                wanted.stats.insert(source.source_key.clone(), json!({"found": false, "subscriptions": 0, "members": 0, "in_library": 0, "not_downloaded": 0, "dated": 0}));
            }
            continue;
        }
        let mut items: BTreeMap<(String, String), Member> = BTreeMap::new();
        for sub in &subs {
            for m in cache.members(port, &sub.subscription_id, report)? {
                items.entry((m.service.clone(), m.media_id.clone())).or_insert(m);
            }
        }
        listed.push((source.source_key.clone(), is_group, items.into_values().collect(), subs.iter().map(|s| s.subscription_id.clone()).collect()));
    }
    let ids: Vec<String> = listed.iter().flat_map(|(_, _, m, _)| m.iter().filter_map(|m| m.library_item_id.clone())).collect::<BTreeSet<_>>().into_iter().collect();
    let created = cache.available(port, &ids)?;
    // titles of group-source items in the library, to find the person's names
    let group_ids: Vec<String> = listed.iter().filter(|(_, g, _, _)| *g).flat_map(|(_, _, m, _)| m.iter().filter_map(|m| m.library_item_id.clone())).filter(|id| created.contains_key(id)).collect::<BTreeSet<_>>().into_iter().collect();
    let mut named: BTreeSet<String> = BTreeSet::new();
    for chunk in group_ids.chunks(READ_CHUNK) {
        let titles = host.titles(chunk)?;
        for (id, list) in titles {
            let refs: Vec<&str> = list.iter().map(String::as_str).collect();
            if names_folded(&subject.names, &fold_titles(&refs)) {
                named.insert(id);
            }
        }
    }
    let mut in_library: BTreeSet<String> = BTreeSet::new();
    let mut not_downloaded: BTreeSet<(String, String)> = BTreeSet::new();
    let mut dated_members: Vec<(String, String)> = Vec::new();
    let mut identity_of: HashMap<String, (String, String)> = HashMap::new();
    let mut all_subs: BTreeSet<String> = BTreeSet::new();
    for (key, is_group, members, subs) in &listed {
        all_subs.extend(subs.iter().cloned());
        let (mut n_in, mut n_not) = (0u64, 0u64);
        for m in members {
            match m.library_item_id.as_ref().filter(|id| created.contains_key(*id)) {
                Some(id) => {
                    n_in += 1;
                    if *is_group && !named.contains(id) {
                        continue;
                    }
                    in_library.insert(id.clone());
                    identity_of.entry(id.clone()).or_insert_with(|| (m.service.clone(), m.media_id.clone()));
                    let target = if *is_group { &mut wanted.group } else { &mut wanted.own };
                    target.entry(id.clone()).or_default().insert(key.clone());
                }
                None => {
                    n_not += 1;
                    if !is_group {
                        not_downloaded.insert((m.service.clone(), m.media_id.clone()));
                    }
                }
            }
        }
        if !is_group {
            wanted.stats.insert(key.clone(), json!({"found": true, "subscriptions": subs.len(), "members": members.len(), "in_library": n_in, "not_downloaded": n_not, "dated": 0}));
        }
    }
    report.in_library += in_library.len() as u64;
    report.not_downloaded += not_downloaded.len() as u64;
    for id in &in_library {
        dated_members.push(identity_of[id].clone());
    }
    let uploads = upload_dates(port, &dated_members, &all_subs.into_iter().collect::<Vec<_>>())?;
    for id in &in_library {
        let upload = uploads.get(&identity_of[id]).copied();
        wanted.dates.insert(id.clone(), BookDates { upload_at_ms: upload, item_created_at_ms: created[id] });
    }
    for (key, is_group, members, _) in &listed {
        if *is_group {
            continue;
        }
        let dated = members.iter().filter_map(|m| m.library_item_id.as_ref()).filter(|id| wanted.dates.get(*id).is_some_and(|d| d.upload_at_ms.is_some())).count();
        if let Some(stats) = wanted.stats.get_mut(key) {
            stats["dated"] = json!(dated);
        }
    }
    Ok(wanted)
}

/// One planned row change of a sync chunk.
#[derive(Clone)]
struct Want {
    item_id: String,
    own: BTreeSet<String>,
    group: BTreeSet<String>,
    /// Dates to write; None keeps the row's dates.
    dates: Option<BookDates>,
}

fn basis_of(want: &Want, current: Option<&BookRow>, not_found: &BTreeSet<String>) -> BookBasis {
    wanted_basis(current.map(|r| &r.basis), &want.own, &want.group, not_found)
}

fn differs(want: &Want, current: Option<&BookRow>, not_found: &BTreeSet<String>) -> bool {
    let basis = basis_of(want, current, not_found);
    match current {
        None => basis.in_book(),
        Some(row) => {
            let dates = want.dates.unwrap_or(row.dates());
            let (when, when_basis) = dates.when();
            basis != row.basis.normalised() || row.in_book != basis.in_book() || row.book_when_ms != when || row.when_basis != when_basis || row.upload_at_ms != dates.upload_at_ms || row.item_created_at_ms != dates.item_created_at_ms
        }
    }
}

/// Writes the wants of one subject in chunks; records every basis change as a [`Change`].
#[allow(clippy::too_many_arguments)]
fn write_wants(port: &dyn StorePort, host: &dyn SyncHost, subject_id: &str, wants: &[Want], not_found: &BTreeSet<String>, progress: &dyn Fn(Progress), cancel: &CancelFlag, report: &mut SyncReport, changes: &mut Vec<Change>) -> Result<bool, SbError> {
    for (index, chunk) in wants.chunks(CHUNK_ITEMS).enumerate() {
        if cancel.is_cancelled() {
            report.cancelled = true;
            return Ok(false);
        }
        if index > 0 {
            std::thread::sleep(Duration::from_millis(CHUNK_PAUSE_MS));
        }
        progress(Progress { phase: "write", done: (index * CHUNK_ITEMS) as u64, total: wants.len() as u64 });
        let ids: Vec<String> = chunk.iter().map(|w| w.item_id.clone()).collect();
        let identities: HashMap<String, ItemIdentity> = host.identities(&ids)?.into_iter().map(|i| (i.item_id.clone(), i)).collect();
        let mut planned: Vec<(String, Option<BookRow>, BookBasis)> = Vec::new();
        let saved = {
            let mut plan = || -> Result<PlanOutcome, SbError> {
                planned.clear();
                let Some(subject) = subject_row(port, subject_id)? else { return Err(SbError::new(ErrorCode::NotFound, "This subject no longer exists; reload the subjects.")) };
                let rows = book_rows(port, subject_id, &ids)?;
                let mut items = Vec::new();
                for (want, current) in chunk.iter().zip(rows) {
                    let Some(identity) = identities.get(&want.item_id) else { continue };
                    if !differs(want, current.as_ref(), not_found) {
                        continue;
                    }
                    let basis = basis_of(want, current.as_ref(), not_found);
                    let dates = want.dates.or(current.as_ref().map(BookRow::dates)).unwrap_or(BookDates { upload_at_ms: None, item_created_at_ms: identity.created_at_ms });
                    planned.push((want.item_id.clone(), current.clone(), basis.clone()));
                    items.push((identity.clone(), current, Some(basis), None, dates));
                }
                if items.is_empty() {
                    return Ok(PlanOutcome::NothingToDo(json!({"changed": []})));
                }
                plan_book(&items, &subject, &save_context(host, now_ms()))
            };
            host.save(SYNC_COMMAND, chunk.len(), cancel, &mut plan)?
        };
        if saved.applied {
            report.chunks += 1;
            for (item_id, before, basis) in &planned {
                report.changed += 1;
                let was = before.as_ref().is_some_and(|r| r.in_book);
                match (was, basis.in_book()) {
                    (false, true) => report.added_to_book += 1,
                    (true, false) => report.left_book += 1,
                    _ => {}
                }
                let before_basis = before.as_ref().map(|r| r.basis.normalised()).unwrap_or_default();
                if before.is_none() || before_basis != *basis {
                    changes.push(Change { tag_id: subject_id.to_owned(), item_id: item_id.clone(), field: "book_basis".into(), before: before_basis.value(), after: basis.value() });
                }
            }
        }
    }
    Ok(true)
}

/// One subject's sync; returns the changes of its book rows (for retire's undo).
pub(crate) fn sync_subject(port: &dyn StorePort, host: &dyn SyncHost, subject_id: &str, cache: &mut Cache, progress: &dyn Fn(Progress), cancel: &CancelFlag, report: &mut SyncReport, changes: &mut Vec<Change>) -> Result<(), SbError> {
    let Some(subject) = subject_row(port, subject_id)? else { return Err(SbError::new(ErrorCode::NotFound, "This subject no longer exists; reload the subjects.")) };
    if !subject.is_active() {
        return Ok(());
    }
    report.subjects += 1;
    let read_started = Instant::now();
    progress(Progress { phase: "read", done: 0, total: 0 });
    let wanted = read_wanted(port, host, &subject, cache, report)?;
    let rows: HashMap<String, BookRow> = book_rows_every(port, subject_id)?.into_iter().map(|r| (r.item_id.clone(), r)).collect();
    report.read_ms += read_started.elapsed().as_millis() as u64;
    let items: BTreeSet<&String> = rows.keys().chain(wanted.own.keys()).chain(wanted.group.keys()).collect();
    let mut wants = Vec::new();
    let mut in_book = 0usize;
    for item in items {
        let want = Want {
            item_id: item.clone(),
            own: wanted.own.get(item).cloned().unwrap_or_default(),
            group: wanted.group.get(item).cloned().unwrap_or_default(),
            dates: wanted.dates.get(item).copied(),
        };
        let current = rows.get(item);
        if basis_of(&want, current, &wanted.not_found).in_book() {
            in_book += 1;
        }
        if differs(&want, current, &wanted.not_found) {
            wants.push(want);
        } else if current.is_some() {
            report.unchanged += 1;
        }
    }
    if in_book > MAX_BOOK_ITEMS {
        report.refused_over_limit += 1;
        return Err(SbError::new(ErrorCode::TooLarge, "This book would pass 50,000 items; unlink a source first."));
    }
    if !write_wants(port, host, subject_id, &wants, &wanted.not_found, progress, cancel, report, changes)? {
        return Ok(());
    }
    // link statistics, only when they changed (no journal line)
    let link_rows: Vec<(SourceLinkRow, Value)> = links_of(port, subject_id)?
        .into_iter()
        .filter(|l| l.linked)
        .filter_map(|l| wanted.stats.get(&l.source_key).cloned().map(|s| (l, s)))
        .filter(|(l, s)| &l.sync != s)
        .collect();
    if !link_rows.is_empty() && !cancel.is_cancelled() {
        let keys: Vec<String> = link_rows.iter().map(|(l, _)| l.source_key.clone()).collect();
        let stats: BTreeMap<String, Value> = link_rows.into_iter().map(|(l, s)| (l.source_key, s)).collect();
        let mut plan = || -> Result<PlanOutcome, SbError> {
            let fresh: Vec<(SourceLinkRow, Value)> = keys
                .iter()
                .filter_map(|k| link_row(port, subject_id, k).ok().flatten().map(|l| (l, stats[k].clone())))
                .collect();
            plan_link_stats(&fresh, &save_context(host, now_ms()))
        };
        host.save(SYNC_COMMAND, keys.len(), cancel, &mut plan)?;
    }
    Ok(())
}

/// `sourcebook.book.sync` (VV-0361-TD-015) for `subject_ids` (deleted and merged subjects are
/// skipped). A subject whose book would pass 50,000 items is refused: the run stops with that
/// sentence when it is the only subject, else it is skipped and counted `refused_over_limit`.
pub fn run_sync(port: &dyn StorePort, host: &dyn SyncHost, subject_ids: &[String], progress: &dyn Fn(Progress), cancel: &CancelFlag) -> Result<SyncReport, SbError> {
    let (report, _) = run_sync_with_changes(port, host, subject_ids, progress, cancel)?;
    Ok(report)
}

pub(crate) fn run_sync_with_changes(port: &dyn StorePort, host: &dyn SyncHost, subject_ids: &[String], progress: &dyn Fn(Progress), cancel: &CancelFlag) -> Result<(SyncReport, Vec<Change>), SbError> {
    let started = Instant::now();
    let mut report = SyncReport::default();
    let mut changes = Vec::new();
    let mut cache = Cache::default();
    let ids: Vec<&String> = subject_ids.iter().collect::<BTreeSet<_>>().into_iter().collect();
    for id in &ids {
        if cancel.is_cancelled() {
            report.cancelled = true;
            break;
        }
        crate::check_subject_id(id)?;
        let mut one = SyncReport::default();
        match sync_subject(port, host, id, &mut cache, progress, cancel, &mut one, &mut changes) {
            Ok(()) => report.add(&one),
            Err(error) if error.code == ErrorCode::TooLarge && ids.len() > 1 => report.add(&one),
            Err(error) => return Err(error),
        }
    }
    report.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok((report, changes))
}

/// Every active subject id, for `sourcebook.book.sync {subject_id: null}`.
pub fn active_subject_ids(port: &dyn StorePort) -> Result<Vec<String>, SbError> {
    Ok(crate::reads::list_subjects(port, false, false)?.into_iter().map(|e| e.subject_id).collect())
}

/// The subjects a change concerns: the subject and, for a group, its linked members (a group
/// source's items reach them when named).
pub fn concerned_subjects(port: &dyn StorePort, subject_id: &str) -> Result<Vec<String>, SbError> {
    let mut out = vec![subject_id.to_owned()];
    if let Some(row) = subject_row(port, subject_id)? {
        if row.kind == SubjectKind::Group {
            out.extend(members_of(port, subject_id)?.into_iter().map(|m| m.person_id));
        }
    }
    Ok(out)
}

/// What linking did (`sourcebook.source.link` with `linked` true).
#[derive(Debug, Clone, Default, Serialize)]
pub struct LinkOutcome {
    pub changed: Vec<String>,
    pub unchanged: Vec<String>,
}

/// Links profile links to an active subject: defines each source not yet defined (label from the
/// matching subscription's title), then links it. Never touches a subscription. The caller starts
/// the book sync of [`concerned_subjects`].
pub fn link_sources(port: &dyn StorePort, host: &dyn SyncHost, subject_id: &str, links: &[(ProfileLink, String)], cancel: &CancelFlag) -> Result<LinkOutcome, SbError> {
    crate::check_subject_id(subject_id)?;
    if links.is_empty() || links.len() > crate::schema::MAX_SOURCES {
        return Err(SbError::invalid_input("Choose 1 to 64 sources to link."));
    }
    let subject = subject_row(port, subject_id)?.ok_or_else(|| SbError::new(ErrorCode::NotFound, "This subject no longer exists; reload the subjects."))?;
    if !subject.is_active() {
        return Err(SbError::invalid_input(format!("{} was removed; bring it back with Undo before linking.", subject.name)));
    }
    let keys: Vec<String> = links.iter().map(|(l, _)| source_key(&l.link)).collect();
    // WP-0363: every entry is checked before the first save; an old job's account is linked as it is.
    let rows: HashMap<String, SourceRow> = sources(port, &keys)?.into_iter().map(|r| (r.source_key.clone(), r)).collect();
    // WP-0373: an X account only an agent or the operator listed is no old job's account
    let out_of_reach = |key: &String| rows.get(key).is_some_and(|r| r.state == OUT_OF_REACH && !r.listed_only());
    if links.iter().zip(&keys).any(|((l, _), k)| !SERVICES.contains(&l.service.as_str()) && !out_of_reach(k)) {
        return Err(SbError::invalid_input("Only accounts named in a brought-in old job can be linked as out of reach."));
    }
    let new = keys.iter().filter(|k| link_row(port, subject_id, k).ok().flatten().is_none_or(|r| !r.counts())).collect::<BTreeSet<_>>().len();
    check_source_room(port, subject_id, new)?;
    let mut out = LinkOutcome::default();
    for ((link, label), key) in links.iter().zip(&keys) {
        let mut define = || -> Result<PlanOutcome, SbError> {
            let row = sources(port, std::slice::from_ref(key))?.into_iter().next();
            plan_source_def(row.as_ref(), link, label, &save_context(host, now_ms()))
        };
        if !out_of_reach(key) {
            host.save(LINK_COMMAND, 1, cancel, &mut define)?;
        }
        let mut changed = false;
        let mut plan = || -> Result<PlanOutcome, SbError> {
            let subject = subject_row(port, subject_id)?.ok_or_else(|| SbError::new(ErrorCode::NotFound, "This subject no longer exists; reload the subjects."))?;
            let source = sources(port, std::slice::from_ref(key))?.into_iter().next().ok_or_else(|| SbError::new(ErrorCode::NotFound, "The source was not saved; try again."))?;
            let row = link_row(port, subject_id, key)?;
            let outcome = plan_source_link(&subject, &source, row.as_ref(), true, &save_context(host, now_ms()))?;
            changed = matches!(outcome, PlanOutcome::Planned(_));
            Ok(outcome)
        };
        let saved = host.save(LINK_COMMAND, 1, cancel, &mut plan)?;
        if saved.applied && changed {
            out.changed.push(key.clone());
        } else {
            out.unchanged.push(key.clone());
        }
    }
    Ok(out)
}

/// Unlink (VV-0361-TD-015): detaches the link rows of `source_keys` (rows kept), then removes those
/// sources from `sources` of every book row of the subject and, for a group, from `group_sources`
/// of its members' rows, without a source read; rows left with an empty basis and not added leave
/// the book (`in_book` false, row kept); `added` and `hidden_in_book` stay.
pub fn run_unlink(port: &dyn StorePort, host: &dyn SyncHost, subject_id: &str, source_keys: &[String], progress: &dyn Fn(Progress), cancel: &CancelFlag) -> Result<SyncReport, SbError> {
    let started = Instant::now();
    crate::check_subject_id(subject_id)?;
    let keys: BTreeSet<String> = source_keys.iter().cloned().collect();
    for key in &keys {
        crate::check_source_key(key)?;
        let mut plan = || -> Result<PlanOutcome, SbError> {
            let subject = subject_row(port, subject_id)?.ok_or_else(|| SbError::new(ErrorCode::NotFound, "This subject no longer exists; reload the subjects."))?;
            let Some(source) = sources(port, std::slice::from_ref(key))?.into_iter().next() else { return Ok(PlanOutcome::NothingToDo(Value::Null)) };
            let row = link_row(port, subject_id, key)?;
            plan_source_link(&subject, &source, row.as_ref(), false, &save_context(host, now_ms()))
        };
        host.save(LINK_COMMAND, 1, cancel, &mut plan)?;
    }
    let mut report = SyncReport { subjects: 1, sources: keys.len() as u64, ..SyncReport::default() };
    let mut changes = Vec::new();
    let mut targets = vec![(subject_id.to_owned(), false)];
    if subject_row(port, subject_id)?.is_some_and(|s| s.kind == SubjectKind::Group) {
        targets.extend(members_of(port, subject_id)?.into_iter().map(|m| (m.person_id, true)));
    }
    for (target, group_side) in targets {
        let Some(subject) = subject_row(port, &target)? else { continue };
        if !subject.is_active() {
            continue;
        }
        // a source still linked to the person herself stays hers
        let own_keys: BTreeSet<String> = if group_side { links_of(port, &target)?.into_iter().filter(|l| l.counts()).map(|l| l.source_key).collect() } else { BTreeSet::new() };
        let wants: Vec<Want> = book_rows_every(port, &target)?
            .into_iter()
            .filter(|r| if group_side { r.basis.group_sources.iter().any(|k| keys.contains(k) && !own_keys.contains(k)) } else { r.basis.sources.iter().any(|k| keys.contains(k)) })
            .map(|r| {
                let (own, group): (BTreeSet<String>, BTreeSet<String>) = if group_side {
                    (r.basis.sources.iter().cloned().collect(), r.basis.group_sources.iter().filter(|k| !keys.contains(*k)).cloned().collect())
                } else {
                    (r.basis.sources.iter().filter(|k| !keys.contains(*k)).cloned().collect(), r.basis.group_sources.iter().cloned().collect())
                };
                Want { item_id: r.item_id, own, group, dates: None }
            })
            .collect();
        let mut one = SyncReport::default();
        write_wants(port, host, &target, &wants, &BTreeSet::new(), progress, cancel, &mut one, &mut changes)?;
        report.changed += one.changed;
        report.left_book += one.left_book;
        report.chunks += one.chunks;
        report.cancelled |= one.cancelled;
        if cancel.is_cancelled() {
            report.cancelled = true;
            break;
        }
    }
    report.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(report)
}

/// The items a sync would put in a subject's book now (for the hidden-app and store proofs): the
/// subject's sources and her groups' named items, without writing.
pub fn preview_book(port: &dyn StorePort, host: &dyn SyncHost, subject_id: &str) -> Result<BTreeSet<String>, SbError> {
    let subject = subject_row(port, subject_id)?.ok_or_else(|| SbError::new(ErrorCode::NotFound, "This subject no longer exists; reload the subjects."))?;
    let mut report = SyncReport::default();
    let wanted = read_wanted(port, host, &subject, &mut Cache::default(), &mut report)?;
    Ok(wanted.own.keys().chain(wanted.group.keys()).cloned().collect())
}
