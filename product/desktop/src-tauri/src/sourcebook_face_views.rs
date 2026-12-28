//! Bounded Sourcebook reads for current faces, confirmed People and named jobs.

use std::collections::{BTreeMap, BTreeSet};

use facial_kit::proposal::{
    self, Coverage, EvidenceGap, FaceEvidence, IdentityEvidence, ProposalKind,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use voxvulgi_sourcebook_host::{read_store_rows, ErrorCode, Host, SbError};

use super::super::sourcebook_facial_inference::{review_profile, ReviewProfile};
use super::{actions, parse, store};
use store::{Fact, ListScope, Record, Source, SourceRow};

const PAGE_SIZE: u32 = 30;
const FACT_PAGE_SIZE: u32 = 200;
const MAX_FACT_PAGES: usize = 4;

#[derive(Deserialize)]
#[serde(untagged)]
enum Query {
    Item(ItemQuery),
    People(PeopleQuery),
    Person(PersonQuery),
    Job(JobQuery),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ItemQuery {
    item_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PeopleQuery {
    people: bool,
    #[serde(default)]
    query: String,
    #[serde(default)]
    cursor: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PersonQuery {
    person_id: String,
    #[serde(default)]
    cursor: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JobQuery {
    subject_id: String,
    job_id: String,
    #[serde(default)]
    cursor: String,
}

#[derive(Clone, Deserialize, Serialize)]
struct Person {
    person_id: String,
    label: String,
    subject_id: Option<String>,
    #[serde(default)]
    looks: Vec<Look>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Look {
    look_id: String,
    label: String,
}

pub(super) fn get(host: &Host, input: &Value, actor: &str) -> Result<Value, SbError> {
    match parse(input)? {
        Query::Item(query) => item(host, &query.item_id, actor),
        Query::People(query) if query.people => people(host, query),
        Query::Person(query) => person_items(host, query),
        Query::Job(query) => job_items(host, query),
        Query::People(_) => Err(SbError::invalid_input("Choose the Facial People catalog.")),
    }
}

fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 128
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn validate_cursor(cursor: &str) -> Result<(), SbError> {
    if cursor.is_empty() || valid_key(cursor) {
        Ok(())
    } else {
        Err(SbError::invalid_input(
            "Use the next cursor from this face review list.",
        ))
    }
}

const PERSON_ROWS: &str = "
SELECT <string>person AS person_id, display_name AS label, mapped_subject AS subject_id
FROM sb_face_review
WHERE workspace = $workspace AND fact_kind = 'person' AND active = true";

fn catalog(
    host: &Host,
    workspace: &str,
    after: &str,
    query: &str,
    limit: u32,
) -> Result<(Vec<Person>, Option<String>), SbError> {
    let rows = read_store_rows(
        host.port(),
        &format!(
            "{PERSON_ROWS}
         AND <string>person > <string>$after
         AND ($query = '' OR string::contains(string::lowercase(display_name), $query))
         ORDER BY person_id LIMIT $limit;"
        ),
        json!({"workspace":workspace,"after":after,"query":query,"limit":limit + 1}),
    )?;
    Ok(page(rows, limit, |row: &Person| &row.person_id))
}

fn people(host: &Host, input: PeopleQuery) -> Result<Value, SbError> {
    validate_cursor(&input.cursor)?;
    if input.query.chars().count() > 160 || input.query.chars().any(char::is_control) {
        return Err(SbError::invalid_input(
            "Search People using up to 160 characters.",
        ));
    }
    let workspace = store::workspace(host.port())?;
    let (found, next) = catalog(
        host,
        &workspace,
        &input.cursor,
        &input.query.trim().to_lowercase(),
        PAGE_SIZE,
    )?;
    let mut people: BTreeMap<_, _> = found
        .iter()
        .map(|person| (person.person_id.clone(), person.clone()))
        .collect();
    let more_looks = hydrate_looks(host, &workspace, &mut people)?;
    let people: Vec<_> = found
        .iter()
        .filter_map(|person| people.remove(&person.person_id))
        .collect();
    Ok(json!({"people":people,"next_cursor":next,"more_looks":more_looks}))
}

fn page<T>(mut rows: Vec<T>, limit: u32, key: impl Fn(&T) -> &str) -> (Vec<T>, Option<String>) {
    let limit = limit as usize;
    let cursor = (rows.len() > limit).then(|| key(&rows[limit - 1]).to_owned());
    rows.truncate(limit);
    (rows, cursor)
}

#[derive(Deserialize, Serialize)]
struct LibraryItem {
    item_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
}

#[derive(Deserialize)]
struct AssetRow {
    item_id: String,
    content: String,
}

fn matching_assets(
    host: &Host,
    workspace: &str,
    rows: &[AssetRow],
) -> Result<Vec<SourceRow>, SbError> {
    let mut items = Vec::new();
    for row in rows {
        match store::source_row(host.port(), &row.item_id) {
            Ok(current)
                if current.source.workspace == workspace
                    && current.source.content == row.content =>
            {
                items.push(current);
            }
            Ok(_) => {}
            Err(error) if error.code == ErrorCode::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(items)
}

fn item_titles(host: &Host, ids: &[String]) -> Result<BTreeMap<String, Option<String>>, SbError> {
    let rows: Vec<LibraryItem> = read_store_rows(
        host.port(),
        "SELECT <string>vv_id AS item_id, title FROM $ids.map(|$id| type::record('library_item', $id))
         WHERE vv_id != NONE AND file_status = 'available';",
        json!({"ids":ids}),
    )?;
    Ok(rows
        .into_iter()
        .map(|row| (row.item_id, row.title))
        .collect())
}

fn person_items(host: &Host, input: PersonQuery) -> Result<Value, SbError> {
    validate_cursor(&input.cursor)?;
    if !valid_key(&input.person_id) {
        return Err(SbError::invalid_input("Choose an existing Person."));
    }
    let workspace = store::workspace(host.port())?;
    let rows: Vec<AssetRow> = read_store_rows(
        host.port(),
        "SELECT <string>asset AS item_id, content FROM sb_face_review
         WHERE workspace = $workspace AND fact_kind = 'placement' AND active = true
         AND <string>person = <string>$person AND <string>asset > <string>$after
         AND type::record('sb_face_review', 'person.' + <string>$person).active = true
         AND type::record('sb_item', asset).hash = content
         AND type::record('sb_item', asset).removed != true
         AND type::record('library_item', asset).file_status = 'available'
         AND type::record('sb_face_review', 'face.' + <string>face).active = true
         GROUP BY item_id, content ORDER BY item_id LIMIT $limit;",
        json!({"workspace":workspace,"person":input.person_id,"after":input.cursor,"limit":PAGE_SIZE + 1}),
    )?;
    let (rows, next) = page(rows, PAGE_SIZE, |row| &row.item_id);
    let ids: Vec<_> = matching_assets(host, &workspace, &rows)?
        .into_iter()
        .map(|row| row.source.asset)
        .collect();
    let titles = item_titles(host, &ids)?;
    let items: Vec<_> = ids
        .into_iter()
        .map(|item_id| LibraryItem {
            title: titles.get(&item_id).cloned().flatten(),
            item_id,
        })
        .collect();
    Ok(json!({"items":items,"next_cursor":next}))
}

fn expected_person(host: &Host, workspace: &str, subject: &str) -> Result<Option<Person>, SbError> {
    let mut mapped: Vec<Person> = read_store_rows(
        host.port(),
        &format!("{PERSON_ROWS} AND <string>mapped_subject = string::slice($subject, 1) LIMIT 2;"),
        json!({"workspace":workspace,"subject":format!("~{subject}")}),
    )?;
    Ok(if mapped.len() == 1 {
        mapped.pop()
    } else {
        None
    })
}

fn job_bucket_ids(host: &Host, subject: &str, task: &str) -> Result<Vec<String>, SbError> {
    host.check_bucket_subject(subject)?;
    let subject = format!("~{subject}");
    let task = format!("~{task}");
    let rows: Vec<String> = read_store_rows(
        host.port(),
        "SELECT VALUE body FROM sb_named_task
         WHERE subject_id = string::slice($subject, 1) AND task_id = string::slice($task, 1)
         ORDER BY revision DESC LIMIT 1;",
        json!({"subject":subject,"task":task}),
    )?;
    let body = rows
        .first()
        .ok_or_else(|| SbError::invalid_input("Choose a named task for this subject."))?;
    let row: Value = serde_json::from_str(body)
        .map_err(|_| SbError::new(ErrorCode::StoreRefused, "This task revision is unreadable."))?;
    let adopt_legacy = row["task"]["adopted"] == true;
    read_store_rows(
        host.port(),
        "SELECT VALUE <string>record::id(id) FROM sb_requirement
         WHERE subject_id = string::slice($subject, 1)
         AND (task_id = string::slice($task, 1) OR (task_id = NONE AND $adopt_legacy)) LIMIT 201;",
        json!({"subject":subject,"task":task,"adopt_legacy":adopt_legacy}),
    )
}

fn job_items(host: &Host, input: JobQuery) -> Result<Value, SbError> {
    validate_cursor(&input.cursor)?;
    if !valid_key(&input.job_id) || !valid_key(&input.subject_id) {
        return Err(SbError::invalid_input(
            "Choose a named task and its Sourcebook subject.",
        ));
    }
    let buckets = job_bucket_ids(host, &input.subject_id, &input.job_id)?;
    if buckets.len() > 200 {
        return Err(SbError::new(
            ErrorCode::TooLarge,
            "Too many requirements to review in this task.",
        ));
    }
    let context = ReviewContext::read(host)?;
    let expected = expected_person(host, &context.workspace, &input.subject_id)?;
    let rows: Vec<AssetRow> = read_store_rows(
        host.port(),
        "SELECT <string>item_id AS item_id, scrape_id AS content FROM sb_fetched
         WHERE state = 'registered' AND how = 'stored' AND <string>item_id > <string>$after
         AND type::record('sb_home', scrape_id).bucket_id IN $buckets
         AND type::record('sb_item', item_id).hash = scrape_id
         AND type::record('sb_item', item_id).removed != true
         AND type::record('library_item', item_id).file_status = 'available'
         GROUP BY item_id, content ORDER BY item_id LIMIT $limit;",
        json!({"buckets":buckets,"after":input.cursor,"limit":PAGE_SIZE + 1}),
    )?;
    let (rows, next) = page(rows, PAGE_SIZE, |row| &row.item_id);
    let matching = matching_assets(host, &context.workspace, &rows)?;
    let ids: Vec<_> = matching
        .iter()
        .map(|row| row.source.asset.clone())
        .collect();
    let titles = item_titles(host, &ids)?;
    let mut items = Vec::new();
    for current in matching {
        let id = &current.source.asset;
        let faces = read_faces(host, &context, &current)?;
        let expected_id = expected.as_ref().map(|person| person.person_id.as_str());
        let result = faces.job_proposal(host, &current.source, expected_id)?;
        if store::source_row(host.port(), id)? != current {
            return Err(store::conflict());
        }
        items.push(
            json!({"item_id":id,"title":titles.get(id).and_then(Option::as_ref),
            "state":result.0,"reason":result.1}),
        );
    }
    context.verify(host)?;
    Ok(json!({"job_id":input.job_id,"expected_person":expected,"items":items,"next_cursor":next}))
}

struct ReviewContext {
    workspace: String,
    gallery: u64,
    profile: Option<ReviewProfile>,
}

impl ReviewContext {
    fn read(host: &Host) -> Result<Self, SbError> {
        let workspace = store::workspace(host.port())?;
        let gallery = store::gallery_revision(host.port(), &workspace)?;
        let profile = review_profile(host.frame_paths()).ok();
        Ok(Self {
            workspace,
            gallery,
            profile,
        })
    }

    fn accepts(&self, source: &SourceRow, row: &store::AnalysisRow) -> bool {
        row.analysis.source == source.source
            && row.analysis.scope_revision == source.item_revision
            && row.analysis.gallery_revision == self.gallery
            && row.analysis.index_watermark == self.gallery.to_string()
            && self.profile.as_ref().is_some_and(|profile| {
                row.analysis.model_generation == profile.generation
                    && row.analysis.policy_revision == profile.policy_revision
            })
    }

    fn verify(&self, host: &Host) -> Result<(), SbError> {
        if store::gallery_revision(host.port(), &self.workspace)? != self.gallery {
            return Err(store::conflict());
        }
        let current = review_profile(host.frame_paths()).ok();
        let revisions =
            |profile: &ReviewProfile| (profile.generation.clone(), profile.policy_revision.clone());
        if self.profile.as_ref().map(revisions) != current.as_ref().map(revisions) {
            return Err(store::conflict());
        }
        Ok(())
    }
}

pub(in super::super) struct BatchReview {
    context: ReviewContext,
    target_person_id: String,
}

pub(in super::super) struct BatchEvidence {
    pub state: &'static str,
    pub reason: &'static str,
    pub evidence_revision: String,
}

impl BatchReview {
    pub fn read(host: &Host, target_person_id: &str) -> Result<Self, SbError> {
        if !valid_key(target_person_id) {
            return Err(SbError::invalid_input("Choose an existing active Person."));
        }
        let context = ReviewContext::read(host)?;
        let key = format!("person.{target_person_id}");
        let records = store::read_records(
            host.port(),
            &context.workspace,
            &BTreeSet::from([key.clone()]),
        )?;
        if !records.get(&key).is_some_and(|row| row.active
            && matches!(&row.fact, Fact::Person { person_id, .. } if person_id == target_person_id))
        {
            return Err(SbError::invalid_input("Choose an existing active Person."));
        }
        Ok(Self {
            context,
            target_person_id: target_person_id.to_owned(),
        })
    }

    pub fn workspace_id(&self) -> &str {
        &self.context.workspace
    }

    pub fn gallery_revision(&self) -> u64 {
        self.context.gallery
    }

    pub fn policy_revision(&self) -> &str {
        self.context
            .profile
            .as_ref()
            .map_or("unavailable", |profile| &profile.policy_revision)
    }

    pub fn verify(&self, host: &Host) -> Result<(), SbError> {
        self.context.verify(host)
    }

    pub fn evidence(&self, host: &Host, source: &SourceRow) -> Result<BatchEvidence, SbError> {
        if source.source.workspace != self.context.workspace
            || *source != store::source_row(host.port(), &source.source.asset)?
        {
            return Err(store::conflict());
        }
        let faces = read_faces(host, &self.context, source)?;
        if !faces.complete_facts {
            return Err(SbError::new(
                ErrorCode::TooLarge,
                "Too many face records to freeze this image.",
            ));
        }
        let (state, reason) =
            faces.job_proposal(host, &source.source, Some(&self.target_person_id))?;
        let facts: BTreeMap<_, _> = faces
            .records
            .iter()
            .map(|row| (row.fact.key(), (row.rev, row.active)))
            .collect();
        let input = json!({
            "target": self.target_person_id,
            "source": source,
            "gallery": self.context.gallery,
            "profile": self.context.profile.as_ref().map(|profile| (&profile.generation, &profile.policy_revision)),
            "analysis_revision": faces.analysis.as_ref().map(|row| row.rev),
            "facts": facts,
        });
        Ok(BatchEvidence {
            state,
            reason,
            evidence_revision: hex::encode(Sha256::digest(input.to_string())),
        })
    }
}

#[derive(Clone, Serialize)]
struct Assignment<'a> {
    person_id: &'a str,
    look_id: Option<&'a str>,
}

#[derive(Clone, Serialize)]
struct Candidate<'a> {
    person_id: Option<&'a str>,
    look_id: Option<&'a str>,
    competitor_person_id: Option<&'a str>,
    exemplar_ids: &'a [String],
    state: &'static str,
    reason: &'static str,
}

impl<'a> Candidate<'a> {
    fn from_observation(observation: &'a store::Observation) -> Option<Self> {
        let proposal = observation.proposal.as_ref()?;
        let (state, reason) = match proposal.reason.as_str() {
            "suggested" if proposal.person_id.is_some() => {
                ("suggested", "A reviewed exemplar supports this candidate.")
            }
            "ambiguous" => ("ambiguous", "Eligible People are too close to distinguish."),
            "unknown" => ("unknown", "No eligible Person meets the review threshold."),
            "quality_blocked" => (
                "quality_blocked",
                "This face lacks usable recognition evidence.",
            ),
            "competition_insufficient" => (
                "competition_insufficient",
                "The available gallery cannot support a comparison.",
            ),
            "support_insufficient" => (
                "competition_insufficient",
                "The best match lacks enough independent exemplar support.",
            ),
            "invalid_geometry" => (
                "quality_blocked",
                "Usable landmarks could not be established for this region.",
            ),
            "embedding_failed" => (
                "unavailable",
                "The configured model could not measure this face.",
            ),
            "review_policy_unavailable" => (
                "unavailable",
                "A reviewed recognition policy has not been configured.",
            ),
            "acquisition_unavailable" => (
                "unavailable",
                "The image's acquisition evidence is unavailable.",
            ),
            "detector_only" => (
                "unavailable",
                "This model configuration locates faces for manual review.",
            ),
            _ => (
                "unavailable",
                "Identity evidence is unavailable for this face.",
            ),
        };
        Some(Self {
            person_id: (state == "suggested")
                .then(|| proposal.person_id.as_deref())
                .flatten(),
            look_id: (state == "suggested")
                .then(|| proposal.look_id.as_deref())
                .flatten(),
            competitor_person_id: (state == "suggested")
                .then(|| proposal.competitor_person_id.as_deref())
                .flatten(),
            exemplar_ids: if state == "suggested" {
                &proposal.exemplar_ids
            } else {
                &[]
            },
            state,
            reason,
        })
    }

    fn excluding(self, negatives: &BTreeSet<&str>) -> Self {
        if self.person_id.is_some_and(|id| negatives.contains(id)) {
            Self {
                person_id: None,
                look_id: None,
                competitor_person_id: None,
                exemplar_ids: &[],
                state: "unknown",
                reason:
                    "This Person was excluded for this face. Reanalyze to check other candidates.",
            }
        } else {
            self
        }
    }

    fn evidence(&self) -> IdentityEvidence<'a> {
        match (self.state, self.person_id) {
            ("suggested", Some(person)) => IdentityEvidence::Suggested(person),
            ("unknown", _) => IdentityEvidence::Unknown,
            ("ambiguous", _) => IdentityEvidence::Ambiguous,
            ("quality_blocked", _) => IdentityEvidence::QualityBlocked,
            ("competition_insufficient", _) => IdentityEvidence::CompetitionInsufficient,
            _ => IdentityEvidence::Unavailable,
        }
    }
}

#[derive(Serialize)]
struct FaceView<'a> {
    face_id: &'a str,
    face_revision: u64,
    region: [f32; 4],
    manual: bool,
    assignment: Option<Assignment<'a>>,
    disposition: Option<store::Disposition>,
    proposal: Option<Candidate<'a>>,
    quality: Option<&'static str>,
    trusted: bool,
    exemplar_eligible: bool,
}

#[derive(Serialize)]
struct HeldFace<'a> {
    face_id: &'a str,
    face_revision: u64,
    source_revision: &'a str,
    assignment: Option<Assignment<'a>>,
    disposition: Option<store::Disposition>,
    trusted: bool,
    reason: &'static str,
}

struct FaceReads {
    records: Vec<Record>,
    analysis: Option<store::AnalysisRow>,
    analysis_current: bool,
    complete_facts: bool,
    model_configured: bool,
}

#[derive(Default)]
struct FaceFacts<'a> {
    anchor: Option<&'a store::Face>,
    assignment: Option<Assignment<'a>>,
    individually_reviewed: bool,
    disposition: Option<store::Disposition>,
    negatives: BTreeSet<&'a str>,
    trusted: bool,
}

fn face_facts(records: &[Record]) -> BTreeMap<&str, FaceFacts<'_>> {
    let mut faces: BTreeMap<&str, FaceFacts<'_>> = BTreeMap::new();
    for row in records.iter().filter(|row| row.active) {
        match &row.fact {
            Fact::Face { face } => faces.entry(&face.face_id).or_default().anchor = Some(face),
            Fact::Placement {
                face_id,
                person_id,
                look_id,
                origin,
            } => {
                let entry = faces.entry(face_id).or_default();
                entry.assignment = Some(Assignment {
                    person_id,
                    look_id: look_id.as_deref(),
                });
                entry.individually_reviewed = *origin == store::AssignmentOrigin::Individual;
            }
            Fact::Disposition {
                face_id,
                disposition,
            } => {
                faces.entry(face_id).or_default().disposition = Some(*disposition);
            }
            Fact::Trusted { face_id, .. } => faces.entry(face_id).or_default().trusted = true,
            Fact::Negative { face_id, person_id } => {
                faces
                    .entry(face_id)
                    .or_default()
                    .negatives
                    .insert(person_id);
            }
            _ => {}
        }
    }
    faces
}

fn record_face_id(row: &Record) -> Option<&str> {
    match &row.fact {
        Fact::Face { face } => Some(&face.face_id),
        Fact::Placement { face_id, .. }
        | Fact::Disposition { face_id, .. }
        | Fact::Trusted { face_id, .. }
        | Fact::Negative { face_id, .. } => Some(face_id),
        _ => None,
    }
}

fn read_faces(
    host: &Host,
    context: &ReviewContext,
    item: &SourceRow,
) -> Result<FaceReads, SbError> {
    let port = host.port();
    let analysis = store::read_analysis(port, &item.source)?;
    let analysis_current = analysis
        .as_ref()
        .is_some_and(|row| context.accepts(item, row));
    let mut records = Vec::new();
    let mut cursor = String::new();
    for _ in 0..MAX_FACT_PAGES {
        let (page, next) = store::list(
            port,
            &context.workspace,
            ListScope::Asset(&item.source.asset),
            &cursor,
            FACT_PAGE_SIZE,
        )?;
        records.extend(page);
        cursor = next.unwrap_or_default();
        if cursor.is_empty() {
            break;
        }
    }
    Ok(FaceReads {
        records,
        analysis,
        analysis_current: analysis_current && cursor.is_empty(),
        complete_facts: cursor.is_empty(),
        model_configured: context.profile.is_some(),
    })
}

impl FaceReads {
    fn coverage(&self) -> Coverage {
        if self.complete_facts
            && self.analysis_current
            && self
                .analysis
                .as_ref()
                .is_some_and(|row| row.analysis.coverage_complete)
        {
            Coverage::CompleteEvaluatedView
        } else {
            Coverage::Incomplete
        }
    }

    fn analysis_status(&self) -> (&'static str, &'static str) {
        if !self.complete_facts {
            return (
                "needs_review",
                "The review exceeds the current face record limit.",
            );
        }
        if !self.model_configured {
            return (
                "no_model",
                "Verify the Facial model setup or review faces manually.",
            );
        }
        match self.analysis.as_ref() {
            None => (
                "not_analyzed",
                "Analyze this original or add a manual face region.",
            ),
            Some(_) if !self.analysis_current => (
                "stale",
                "Source, gallery or model evidence changed. Run analysis again.",
            ),
            Some(row) if !row.analysis.held_face_ids.is_empty() => (
                "needs_review",
                "Some previous regions could not be matched uniquely.",
            ),
            Some(row) if !row.analysis.coverage_complete => (
                "needs_review",
                "Analysis could not evaluate all detected regions.",
            ),
            Some(row) if row.analysis.faces.is_empty() => {
                ("no_faces", "Add any faces missed by the detector.")
            }
            Some(_) => (
                "analyzed",
                "Review the detected faces and any faces the model missed.",
            ),
        }
    }

    fn revision(
        &self,
        host: &Host,
        source: &Source,
        id: &str,
        analysis_rev: u64,
    ) -> Result<u64, SbError> {
        let rows: Vec<_> = if self.complete_facts {
            self.records
                .iter()
                .filter(|row| record_face_id(row) == Some(id))
                .cloned()
                .collect()
        } else {
            store::face_facts(host.port(), source, id)?
        };
        actions::face_revision(&rows, analysis_rev)
    }

    fn display<'a>(
        &'a self,
        host: &Host,
        source: &Source,
    ) -> Result<(Vec<FaceView<'a>>, Vec<HeldFace<'a>>), SbError> {
        let facts = face_facts(&self.records);
        let mut current = BTreeMap::new();
        let mut held = Vec::new();
        for (face_id, truth) in &facts {
            let Some(anchor) = truth.anchor else { continue };
            let source_changed = anchor.source.content != source.content;
            let rebind_held = self.analysis.as_ref().is_some_and(|row| {
                row.analysis
                    .held_face_ids
                    .iter()
                    .any(|id| id.as_str() == *face_id)
            });
            let analysis_rev = self.analysis.as_ref().map_or(0, |row| row.rev);
            if source_changed || rebind_held {
                held.push(HeldFace {
                    face_id,
                    face_revision: self.revision(
                        host,
                        &anchor.source,
                        face_id,
                        if source_changed { 0 } else { analysis_rev },
                    )?,
                    source_revision: &anchor.source.content,
                    assignment: truth.assignment.clone(),
                    disposition: truth.disposition,
                    trusted: truth.trusted,
                    reason: if source_changed {
                        "source_changed"
                    } else {
                        "region_unresolved"
                    },
                });
            } else {
                current.insert(
                    *face_id,
                    FaceView {
                        face_id,
                        face_revision: self.revision(host, source, face_id, analysis_rev)?,
                        region: anchor.region.bounds(),
                        manual: anchor.manual,
                        assignment: truth.assignment.clone(),
                        disposition: truth.disposition,
                        proposal: None,
                        quality: None,
                        trusted: truth.trusted,
                        exemplar_eligible: false,
                    },
                );
            }
        }
        if let Some(row) = self.analysis.as_ref().filter(|_| self.analysis_current) {
            for observation in &row.analysis.faces {
                let id = observation
                    .face_id
                    .as_deref()
                    .unwrap_or(&observation.observation_id);
                let proposal = Candidate::from_observation(observation).map(|candidate| {
                    if let Some(truth) = facts.get(id) {
                        candidate.excluding(&truth.negatives)
                    } else {
                        candidate
                    }
                });
                let quality = observation
                    .trust_evidence
                    .as_ref()
                    .map(|_| "Usable exemplar evidence")
                    .or_else(|| {
                        proposal
                            .as_ref()
                            .filter(|candidate| candidate.state == "quality_blocked")
                            .map(|_| "Quality too low for recognition")
                    });
                if let Some(face) = current.get_mut(id) {
                    if !face.manual {
                        face.region = observation.region.bounds();
                    }
                    if face.assignment.is_none()
                        && matches!(face.disposition, None | Some(store::Disposition::NotSure))
                    {
                        face.proposal = proposal;
                    }
                    face.quality = quality;
                    face.exemplar_eligible = observation.trust_evidence.is_some()
                        && facts
                            .get(id)
                            .is_some_and(|entry| entry.individually_reviewed)
                        && face
                            .assignment
                            .as_ref()
                            .is_some_and(|assignment| assignment.look_id.is_some())
                        && face.disposition.is_none();
                } else if observation.face_id.is_none() {
                    current.insert(
                        id,
                        FaceView {
                            face_id: id,
                            face_revision: self.revision(host, source, id, row.rev)?,
                            region: observation.region.bounds(),
                            manual: false,
                            assignment: None,
                            disposition: None,
                            proposal,
                            quality,
                            trusted: false,
                            exemplar_eligible: false,
                        },
                    );
                }
            }
        }
        let mut current: Vec<_> = current.into_values().collect();
        current.sort_by(|left, right| {
            left.region[1]
                .total_cmp(&right.region[1])
                .then_with(|| left.region[0].total_cmp(&right.region[0]))
                .then_with(|| left.face_id.cmp(right.face_id))
        });
        Ok((current, held))
    }

    fn job_proposal(
        &self,
        host: &Host,
        source: &Source,
        expected: Option<&str>,
    ) -> Result<(&'static str, &'static str), SbError> {
        let Some(expected) = expected else {
            return Ok((
                "insufficient_evidence",
                "Map exactly one reviewed Person to this job's subject.",
            ));
        };
        let (faces, held) = self.display(host, source)?;
        let mut evidence: Vec<_> = faces
            .iter()
            .filter_map(|face| {
                let identity = match (&face.assignment, face.disposition, &face.proposal) {
                    (_, Some(store::Disposition::NotAFace), _) => return None,
                    (_, Some(store::Disposition::NotSure), _) => IdentityEvidence::Ambiguous,
                    (_, Some(store::Disposition::Ignore), _) => IdentityEvidence::Unknown,
                    (Some(assignment), None, _) => {
                        IdentityEvidence::Confirmed(assignment.person_id)
                    }
                    (None, None, Some(candidate)) => candidate.evidence(),
                    (None, None, None) => IdentityEvidence::Unknown,
                };
                Some(FaceEvidence {
                    face_id: face.face_id,
                    identity,
                })
            })
            .collect();
        evidence.extend(held.iter().map(|face| FaceEvidence {
            face_id: face.face_id,
            identity: IdentityEvidence::HeldForReconciliation,
        }));
        let result = proposal::propose(Some(expected), self.coverage(), &evidence);
        Ok(proposal_status(&result))
    }
}

fn proposal_status(result: &proposal::Proposal<'_>) -> (&'static str, &'static str) {
    let gaps = &result.gaps;
    match result.kind {
        ProposalKind::TargetOnlyCandidate => (
            "target_only",
            "One face supports the expected Person in the evaluated view. Check for missed faces.",
        ),
        ProposalKind::TargetWithOthers => (
            "target_with_others",
            "The evaluated view includes the expected Person and at least one other face.",
        ),
        ProposalKind::RivalCandidate => (
            "rival",
            "The evaluated faces support other People. Check the original before deciding.",
        ),
        ProposalKind::NeedsReview if gaps.contains(&EvidenceGap::UnresolvedLineage) => (
            "needs_review",
            "Earlier reviewed regions are held for reconciliation.",
        ),
        ProposalKind::NeedsReview
            if gaps.contains(&EvidenceGap::RepeatedPerson)
                || gaps.contains(&EvidenceGap::DuplicateOrMissingFace) =>
        {
            (
                "ambiguous",
                "Multiple regions conflict with the current face evidence.",
            )
        }
        ProposalKind::NeedsReview if gaps.contains(&EvidenceGap::AmbiguousFace) => (
            "ambiguous",
            "At least one face still needs an identity decision.",
        ),
        _ if gaps.contains(&EvidenceGap::IncompleteView) => (
            "insufficient_evidence",
            "Current analysis does not cover the whole evaluated view.",
        ),
        _ if gaps.contains(&EvidenceGap::InsufficientCompetition) => (
            "insufficient_evidence",
            "The available gallery cannot support a comparison.",
        ),
        _ if gaps.contains(&EvidenceGap::QualityBlocked) => (
            "insufficient_evidence",
            "Face quality leaves the expected Person unresolved.",
        ),
        _ => (
            "insufficient_evidence",
            "The evaluated faces leave the expected Person unresolved.",
        ),
    }
}

#[derive(Deserialize)]
struct PersonLook {
    person_id: String,
    look_id: String,
    label: String,
}

fn item_people(
    host: &Host,
    workspace: &str,
    faces: &[FaceView<'_>],
    held: &[HeldFace<'_>],
) -> Result<(Vec<Person>, bool), SbError> {
    let (catalog, next) = catalog(host, workspace, "", "", PAGE_SIZE)?;
    let mut people: BTreeMap<_, _> = catalog
        .into_iter()
        .map(|person| (person.person_id.clone(), person))
        .collect();
    let mut referenced = BTreeSet::new();
    for face in faces {
        referenced.extend(face.assignment.as_ref().map(|value| value.person_id));
        if let Some(candidate) = &face.proposal {
            referenced.extend(candidate.person_id);
            referenced.extend(candidate.competitor_person_id);
        }
    }
    referenced.extend(
        held.iter()
            .filter_map(|face| face.assignment.as_ref().map(|value| value.person_id)),
    );
    let missing: Vec<_> = referenced
        .into_iter()
        .filter(|id| !people.contains_key(*id))
        .collect();
    let rows: Vec<Person> = read_store_rows(
        host.port(),
        &format!("{PERSON_ROWS} AND <string>person IN $people.map(|$id| <string>$id);"),
        json!({"workspace":workspace,"people":missing}),
    )?;
    people.extend(
        rows.into_iter()
            .map(|person| (person.person_id.clone(), person)),
    );
    let truncated = hydrate_looks(host, workspace, &mut people)? || next.is_some();
    let mut people: Vec<_> = people.into_values().collect();
    people.sort_by(|left, right| {
        left.label
            .cmp(&right.label)
            .then(left.person_id.cmp(&right.person_id))
    });
    Ok((people, truncated))
}

fn hydrate_looks(
    host: &Host,
    workspace: &str,
    people: &mut BTreeMap<String, Person>,
) -> Result<bool, SbError> {
    let rows: Vec<PersonLook> = read_store_rows(
        host.port(),
        "SELECT <string>person AS person_id, <string>look AS look_id, display_name AS label FROM sb_face_review
         WHERE workspace = $workspace AND fact_kind = 'look' AND active = true
         AND <string>person IN $people.map(|$id| <string>$id)
         ORDER BY look_id LIMIT 201;",
        json!({"workspace":workspace,"people":people.keys().collect::<Vec<_>>()}),
    )?;
    let truncated = rows.len() > 200;
    for row in rows.into_iter().take(200) {
        if let Some(person) = people.get_mut(&row.person_id) {
            person.looks.push(Look {
                look_id: row.look_id,
                label: row.label,
            });
        }
    }
    Ok(truncated)
}

fn fact_label(key: &str) -> &'static str {
    match key.split('.').next() {
        Some("face") => "Face region",
        Some("person") => "Person and subject mapping",
        Some("look") => "Look",
        Some("placement") => "Confirmed assignment",
        Some("disposition") => "Review state",
        Some("negative") => "Excluded identity",
        Some("trusted") => "Exemplar authorization",
        _ => "Face review fact",
    }
}

fn operation_history(host: &Host, source: &Source, actor: &str) -> Result<Vec<Value>, SbError> {
    let receipts = store::asset_receipts(host.port(), &source.workspace, &source.asset, actor, 10)?;
    let keys = receipts
        .iter()
        .flat_map(|receipt| receipt.facts.iter().map(|fact| fact.key.clone()))
        .collect();
    let current = store::read_records(host.port(), &source.workspace, &keys)?;
    let reversed: BTreeMap<_, BTreeSet<_>> = receipts
        .iter()
        .filter_map(|receipt| {
            receipt
                .undo_of
                .as_ref()
                .map(|prior| (prior, &receipt.facts))
        })
        .fold(BTreeMap::new(), |mut all, (prior, facts)| {
            all.entry(prior)
                .or_default()
                .extend(facts.iter().map(|fact| &fact.key));
            all
        });
    Ok(receipts.iter().map(|receipt| {
        let facts: Vec<_> = receipt.facts.iter().map(|fact| {
            json!({"key":fact.key,"rev":fact.rev,"summary":fact_label(&fact.key),
                "current":current.get(&fact.key).is_some_and(|row| row.rev == fact.rev)})
        }).collect();
        let undone = reversed.get(&receipt.operation_id)
            .is_some_and(|keys| receipt.facts.iter().all(|fact| keys.contains(&fact.key)));
        let summary = if receipt.undo_of.is_some() { "Undo face review" } else { "Face review" };
        json!({"operation_id":receipt.operation_id,"summary":summary,"applied_at_ms":receipt.applied_at_ms,
            "undone":undone,"facts":facts})
    }).collect())
}

pub(super) fn item(host: &Host, item_id: &str, actor: &str) -> Result<Value, SbError> {
    let context = ReviewContext::read(host)?;
    let current = store::source_row(host.port(), item_id)?;
    if current.source.workspace != context.workspace {
        return Err(store::conflict());
    }
    let reads = read_faces(host, &context, &current)?;
    let (faces, held) = reads.display(host, &current.source)?;
    let (people, more_people_or_looks) = item_people(host, &context.workspace, &faces, &held)?;
    let operations = operation_history(host, &current.source, actor)?;
    if store::source_row(host.port(), item_id)? != current {
        return Err(store::conflict());
    }
    context.verify(host)?;
    let (state, reason) = reads.analysis_status();
    let analysis = reads.analysis.as_ref().filter(|_| reads.analysis_current);
    Ok(json!({
        "item_id": current.source.asset,
        "item_revision": current.item_revision,
        "source_revision": current.source.content,
        "analysis": {
            "state": state,
            "reason": reason,
            "revision": analysis.map(|row| row.rev),
            "coverage_complete": reads.coverage() == Coverage::CompleteEvaluatedView,
            "gallery_revision": context.gallery,
            "model_generation": analysis.map(|row| &row.analysis.model_generation),
        },
        "faces": faces,
        "held_faces": held,
        "people": people,
        "more_people_or_looks": more_people_or_looks,
        "groups": [],
        "operations": operations,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn current_analysis() -> (ReviewContext, SourceRow, store::AnalysisRow) {
        let context = ReviewContext {
            workspace: "workspace".into(),
            gallery: 4,
            profile: Some(ReviewProfile {
                generation: "a".repeat(64),
                policy_revision: "policy".into(),
            }),
        };
        let source = Source {
            workspace: context.workspace.clone(),
            asset: "picture".into(),
            content: "b".repeat(64),
        };
        let projection = serde_json::from_value(json!({
            "rev": 2,
            "analysis": {
                "source": source,
                "scope_revision": 9,
                "gallery_revision": 4,
                "policy_revision": "policy",
                "index_watermark": "4",
                "model_generation": "a".repeat(64),
                "coverage_complete": true,
                "faces": []
            }
        }))
        .unwrap();
        (
            context,
            SourceRow {
                source,
                item_revision: 9,
            },
            projection,
        )
    }

    #[test]
    fn views_refuse_every_stale_proposal_fence() {
        let (context, source, analysis) = current_analysis();
        assert!(context.accepts(&source, &analysis));
        let cases: [fn(&mut store::Analysis); 6] = [
            |row| row.source.content = "c".repeat(64),
            |row| row.scope_revision += 1,
            |row| row.gallery_revision += 1,
            |row| row.policy_revision = "old-policy".into(),
            |row| row.index_watermark = "3".into(),
            |row| row.model_generation = "d".repeat(64),
        ];
        for change in cases {
            let mut stale = analysis.clone();
            change(&mut stale.analysis);
            assert!(!context.accepts(&source, &stale));
        }
    }

    #[test]
    fn face_candidate_only_exposes_identity_for_a_suggestion() {
        let mut observation: store::Observation = serde_json::from_value(json!({
            "observation_id":"draft",
            "region":[0.2,0.2,0.3,0.3],
            "proposal":{"person_id":"person","look_id":"look","reason":"ambiguous"}
        }))
        .unwrap();
        let candidate = Candidate::from_observation(&observation).unwrap();
        assert_eq!(candidate.person_id, None);
        assert_eq!(candidate.evidence(), IdentityEvidence::Ambiguous);
        observation.proposal.as_mut().unwrap().reason = "suggested".into();
        let candidate = Candidate::from_observation(&observation).unwrap();
        assert_eq!(candidate.person_id, Some("person"));
        assert_eq!(candidate.look_id, Some("look"));
        let unrelated = candidate.clone().excluding(&BTreeSet::from(["rival"]));
        assert_eq!(unrelated.evidence(), IdentityEvidence::Suggested("person"));
        let excluded = candidate.excluding(&BTreeSet::from(["person"]));
        assert_eq!(excluded.person_id, None);
        assert_eq!(excluded.look_id, None);
        assert_eq!(excluded.evidence(), IdentityEvidence::Unknown);
    }
}
