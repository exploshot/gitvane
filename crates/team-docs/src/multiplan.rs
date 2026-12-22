use std::collections::{BTreeMap, BTreeSet};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use shared_errors::{Result, TeamDocumentRejection};
use shared_types::multiplan::{
    MULTIPLAN_GOAL_MAX_CHARS, MultiplanCiStatus, MultiplanDependencyKind, MultiplanPrStatus,
    MultiplanSize,
};
use shared_types::{MAX_TEAM_DOCUMENT_BYTES, PrReviewDecision, PullRequestMergeability};
use url::Url;

use crate::document::{
    ContainerShape, Records, Schema, TeamDocument, TeamDocumentKind, join, parse_position,
    position_text, split,
};
use crate::identity::from_hex;
use crate::signed_update::{RECORD_DOMAIN, sign_payload, verify_payload};
use crate::{DeviceId, DeviceKey, encode_hex, rejected};

const PROGRAMME_SCHEMA_VERSION: u32 = 3;
const HISTORY_SHARE: usize = 3;
const PLAN_URL_SCHEME: &str = "https";
const AUTHORED_PARTS: usize = 4;
pub const MAX_PROGRAMME_RECORDS: usize = 4096;
pub const MAX_PROGRAMME_STEPS: usize = 128;
pub const MAX_PROGRAMME_ID_BYTES: usize = 512;
pub const MAX_PROGRAMME_TEXT_BYTES: usize = 4096;
pub const MAX_PROGRAMME_PLANS: usize = 1024;
pub const PROGRAMME_FACTS_INTERVAL_MS: i64 = 5 * 60 * 1000;
pub const PROGRAMME_ROTATION_BYTES: usize = MAX_TEAM_DOCUMENT_BYTES / 2;
const MAX_PLAN_MINUTES: i64 = 365 * 24 * 60;

trait Record: Serialize + DeserializeOwned {
    const CONTAINER: &'static str;

    fn verify(&self) -> Result<()>;

    fn subject(&self) -> String;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeOutline {
    pub title: String,
    pub goal: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeGroup {
    pub id: String,
    pub label: String,
    pub order: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeStep {
    pub label: String,
    pub done: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammePlan {
    pub id: String,
    pub key: String,
    pub title: String,
    pub repository: String,
    pub group: String,
    pub steps: Vec<ProgrammeStep>,
    pub size: MultiplanSize,
    pub estimated_minutes: Option<i64>,
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeDependency {
    pub from: String,
    pub to: String,
    pub kind: MultiplanDependencyKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanFacts {
    pub plan: String,
    pub status: MultiplanPrStatus,
    pub checks: MultiplanCiStatus,
    pub review: Option<PrReviewDecision>,
    pub mergeable: Option<PullRequestMergeability>,
    pub reported_at_ms: i64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProgrammeArrival {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgrammeStatement {
    pub outline: ProgrammeOutline,
    pub groups: Vec<ProgrammeGroup>,
    pub plans: Vec<ProgrammePlan>,
    pub dependencies: Vec<ProgrammeDependency>,
    pub facts: Vec<PlanFacts>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportedFacts {
    pub facts: PlanFacts,
    pub reporter: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportedPlan {
    pub plan: ProgrammePlan,
    pub author: String,
    pub column: usize,
    pub facts: Option<ReportedFacts>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportedDependency {
    pub from: String,
    pub to: String,
    pub kind: MultiplanDependencyKind,
    pub author: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Programme {
    pub outline: ProgrammeOutline,
    pub authors: Vec<String>,
    pub groups: Vec<ProgrammeGroup>,
    pub plans: Vec<ReportedPlan>,
    pub dependencies: Vec<ReportedDependency>,
    pub cut: bool,
}

fn require(holds: bool, reason: TeamDocumentRejection) -> Result<()> {
    if holds { Ok(()) } else { Err(rejected(reason)) }
}

fn require_bounded(text: &str, limit: usize) -> Result<()> {
    require(text.len() <= limit, TeamDocumentRejection::TooLarge)?;
    require(
        !text.is_empty() && !text.chars().any(char::is_control),
        TeamDocumentRejection::MalformedRecord,
    )
}

fn require_id(id: &str) -> Result<()> {
    require_bounded(id, MAX_PROGRAMME_ID_BYTES)
}

fn require_line(text: &str) -> Result<()> {
    require_bounded(text, MAX_PROGRAMME_TEXT_BYTES)
}

fn require_link(text: &str) -> Result<()> {
    require_line(text)?;
    let url = Url::parse(text).map_err(|_| rejected(TeamDocumentRejection::MalformedRecord))?;
    let anonymous = url.username().is_empty() && url.password().is_none();
    require(
        url.scheme() == PLAN_URL_SCHEME
            && url.host_str().is_some()
            && anonymous
            && url.as_str() == text,
        TeamDocumentRejection::MalformedRecord,
    )
}

fn require_natural(value: i64) -> Result<()> {
    require(value >= 0, TeamDocumentRejection::MalformedRecord)
}

impl Record for ProgrammeOutline {
    const CONTAINER: &'static str = "outlines";

    fn verify(&self) -> Result<()> {
        require_line(&self.title)?;
        self.goal.iter().try_for_each(|goal| {
            require_line(goal)?;
            let short = goal.chars().count() <= MULTIPLAN_GOAL_MAX_CHARS;
            require(short, TeamDocumentRejection::TooLarge)
        })
    }

    fn subject(&self) -> String {
        String::new()
    }
}

impl Record for ProgrammeGroup {
    const CONTAINER: &'static str = "groups";

    fn verify(&self) -> Result<()> {
        require_id(&self.id)?;
        require_line(&self.label)
    }

    fn subject(&self) -> String {
        self.id.clone()
    }
}

impl Record for ProgrammePlan {
    const CONTAINER: &'static str = "plans";

    fn verify(&self) -> Result<()> {
        require_id(&self.id)?;
        require_id(&self.group)?;
        [&self.key, &self.title, &self.repository]
            .into_iter()
            .try_for_each(|text| require_line(text))?;
        self.url.iter().try_for_each(|url| require_link(url))?;
        self.estimated_minutes.into_iter().try_for_each(|minutes| {
            require_natural(minutes)?;
            require(minutes <= MAX_PLAN_MINUTES, TeamDocumentRejection::TooLarge)
        })?;
        require(self.steps.len() <= MAX_PROGRAMME_STEPS, TeamDocumentRejection::TooLarge)?;
        self.steps.iter().try_for_each(|step| require_line(&step.label))
    }

    fn subject(&self) -> String {
        self.id.clone()
    }
}

impl Record for ProgrammeDependency {
    const CONTAINER: &'static str = "dependencies";

    fn verify(&self) -> Result<()> {
        require_id(&self.from)?;
        require_id(&self.to)?;
        require(self.from != self.to, TeamDocumentRejection::SelfEdge)
    }

    fn subject(&self) -> String {
        join(&[&self.from, &self.to])
    }
}

impl Record for PlanFacts {
    const CONTAINER: &'static str = "facts";

    fn verify(&self) -> Result<()> {
        require_id(&self.plan)?;
        require_natural(self.reported_at_ms)
    }

    fn subject(&self) -> String {
        self.plan.clone()
    }
}

impl Record for ProgrammeArrival {
    const CONTAINER: &'static str = "arrivals";

    fn verify(&self) -> Result<()> {
        Ok(())
    }

    fn subject(&self) -> String {
        String::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateOutcome {
    Unchanged,
    FactsWait,
    Stated,
}

struct Stated<T> {
    author: String,
    revision: u64,
    record: T,
}

struct Change {
    container: &'static str,
    removed: Vec<String>,
    added: Vec<String>,
}

impl Change {
    fn is_empty(&self) -> bool {
        self.removed.is_empty() && self.added.is_empty()
    }
}

fn parse<T: Record>(key: &str) -> Result<Stated<T>> {
    let [author, revision, _, text] = split::<AUTHORED_PARTS>(key)?;
    let record: T =
        serde_json::from_str(text).map_err(|_| rejected(TeamDocumentRejection::MalformedRecord))?;
    record.verify()?;
    Ok(Stated { author: author.to_owned(), revision: parse_position(revision)?, record })
}

fn signed_text(container: &str, revision: &str, text: &str) -> Vec<u8> {
    join(&[container, revision, text]).into_bytes()
}

fn verify_signature(document: &str, container: &str, key: &str) -> Result<()> {
    let [author, revision, signature, text] = split::<AUTHORED_PARTS>(key)?;
    let signature =
        from_hex(signature).ok_or_else(|| rejected(TeamDocumentRejection::SignatureInvalid))?;
    let device = DeviceId::from_hex(author)?;
    let signed = signed_text(container, revision, text);
    verify_payload(RECORD_DOMAIN, device, document, &signed, &signature)
}

fn verify_records<T: Record>(records: &Records) -> Result<()> {
    let keys = records.keys(T::CONTAINER);
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for key in keys {
        let [author, revision, ..] = split::<AUTHORED_PARTS>(key)?;
        let stated = parse::<T>(key)?;
        require(
            DeviceId::from_hex(author)?.to_hex() == author,
            TeamDocumentRejection::InvalidIdentifier,
        )?;
        require(
            position_text(stated.revision) == revision && stated.revision <= records.operations(),
            TeamDocumentRejection::MalformedRecord,
        )?;
        let count = counts.entry(stated.author).or_insert(0);
        *count += 1;
        require(*count <= MAX_PROGRAMME_RECORDS, TeamDocumentRejection::TooLarge)?;
    }
    let document = records.document()?;
    keys.iter().try_for_each(|key| verify_signature(document, T::CONTAINER, key))
}

const fn authored(name: &'static str) -> ContainerShape {
    ContainerShape { name, parts: AUTHORED_PARTS, position_last: false, allowed_last: &[] }
}

pub struct Multiplan;

impl Schema for Multiplan {
    const KIND: TeamDocumentKind = TeamDocumentKind::Multiplan;
    const VERSION: u32 = PROGRAMME_SCHEMA_VERSION;
    const CONTAINERS: &'static [ContainerShape] = &[
        authored(ProgrammeOutline::CONTAINER),
        authored(ProgrammeGroup::CONTAINER),
        authored(ProgrammePlan::CONTAINER),
        authored(ProgrammeDependency::CONTAINER),
        authored(PlanFacts::CONTAINER),
        authored(ProgrammeArrival::CONTAINER),
    ];

    fn verify_content(records: &Records) -> Result<()> {
        verify_records::<ProgrammeOutline>(records)?;
        verify_records::<ProgrammeGroup>(records)?;
        verify_records::<ProgrammePlan>(records)?;
        verify_records::<ProgrammeDependency>(records)?;
        verify_records::<PlanFacts>(records)?;
        verify_records::<ProgrammeArrival>(records)
    }
}

pub type MultiplanDocument = TeamDocument<Multiplan>;

impl MultiplanDocument {
    pub fn state(
        &self,
        key: &DeviceKey,
        statement: Option<&ProgrammeStatement>,
    ) -> Result<StateOutcome> {
        self.restate(key, statement, false)
    }

    pub fn state_readable(
        &self,
        key: &DeviceKey,
        statement: &ProgrammeStatement,
    ) -> Result<StateOutcome> {
        self.restate(key, Some(statement), true)
    }

    fn restate(
        &self,
        key: &DeviceKey,
        statement: Option<&ProgrammeStatement>,
        keeps_missing: bool,
    ) -> Result<StateOutcome> {
        let plans = statement.map(|stated| stated.plans.len());
        require(
            plans.is_none_or(|plans| plans <= MAX_PROGRAMME_PLANS),
            TeamDocumentRejection::TooLarge,
        )?;
        let author = key.device_id().to_hex();
        let (outlines, groups, plans, dependencies, facts) = match statement {
            Some(stated) => (
                std::slice::from_ref(&stated.outline),
                stated.groups.as_slice(),
                stated.plans.as_slice(),
                stated.dependencies.as_slice(),
                self.dated(&author, &stated.facts)?,
            ),
            None => (&[] as &[_], &[] as &[_], &[] as &[_], &[] as &[_], Vec::new()),
        };
        let changes = [
            self.changes(&author, outlines, keeps_missing)?,
            self.changes(&author, groups, keeps_missing)?,
            self.changes(&author, plans, keeps_missing)?,
            self.changes(&author, dependencies, keeps_missing)?,
            self.changes(&author, &facts, keeps_missing)?,
        ];
        if changes.iter().all(Change::is_empty) {
            return Ok(StateOutcome::Unchanged);
        }
        let [content @ .., _] = &changes;
        if let Some(stated) = statement
            && content.iter().all(Change::is_empty)
            && self.reported_lately(&author, &stated.facts)?
        {
            return Ok(StateOutcome::FactsWait);
        }
        self.write(key, &changes)?;
        Ok(StateOutcome::Stated)
    }

    pub fn arrive(&self, key: &DeviceKey) -> Result<bool> {
        let arrival = self.changes(&key.device_id().to_hex(), &[ProgrammeArrival {}], false)?;
        let arrives = !arrival.is_empty();
        if arrives {
            self.write(key, &[arrival])?;
        }
        Ok(arrives)
    }

    pub fn present(&self) -> Result<BTreeSet<String>> {
        let mut present = BTreeSet::new();
        for container in [ProgrammeArrival::CONTAINER, ProgrammeOutline::CONTAINER] {
            for key in self.keys(container) {
                let [author, ..] = split::<AUTHORED_PARTS>(&key)?;
                present.insert(author.to_owned());
            }
        }
        Ok(present)
    }

    pub fn outgrown(&self, members: &BTreeSet<String>, stored_bytes: usize) -> Result<bool> {
        let mut current = 0;
        for shape in Multiplan::CONTAINERS {
            for key in self.keys(shape.name) {
                let [author, ..] = split::<AUTHORED_PARTS>(&key)?;
                current += if members.contains(author) { key.len() } else { 0 };
            }
        }
        Ok(stored_bytes > PROGRAMME_ROTATION_BYTES && current < stored_bytes / HISTORY_SHARE)
    }

    fn write(&self, key: &DeviceKey, changes: &[Change]) -> Result<()> {
        let author = key.device_id().to_hex();
        let revision = position_text(self.next_revision()?);
        let document = self.name()?;
        for Change { container, removed, added } in changes {
            removed.iter().try_for_each(|key| self.remove(container, key))?;
            for text in added {
                let signed = signed_text(container, &revision, text);
                let signature = encode_hex(&sign_payload(RECORD_DOMAIN, key, document, &signed));
                self.put(container, &join(&[&author, &revision, &signature, text]))?;
            }
        }
        self.commit();
        Ok(())
    }

    fn next_revision(&self) -> Result<u64> {
        let mut newest = 0;
        for shape in Multiplan::CONTAINERS {
            for key in self.keys(shape.name) {
                let [_, revision, ..] = split::<AUTHORED_PARTS>(&key)?;
                newest = newest.max(parse_position(revision)?);
            }
        }
        newest.checked_add(1).ok_or_else(|| rejected(TeamDocumentRejection::MalformedRecord))
    }

    pub fn programme(&self, members: &BTreeSet<String>) -> Result<Option<Programme>> {
        let mut outlines: Vec<Stated<ProgrammeOutline>> = Vec::new();
        for stated in self.records::<ProgrammeOutline>()? {
            if members.contains(&stated.author) {
                outlines.retain(|held| held.author != stated.author);
                outlines.push(stated);
            }
        }
        let Some(outline) = outlines.last().map(|newest| newest.record.clone()) else {
            return Ok(None);
        };
        let authors: Vec<String> = outlines.into_iter().map(|stated| stated.author).collect();
        let mut groups = BTreeMap::new();
        for Stated { record: group, .. } in self.stated_by::<ProgrammeGroup>(&authors)? {
            groups.insert(group.id.clone(), group);
        }
        let mut plans = BTreeMap::new();
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for Stated { author, record: plan, .. } in self.stated_by::<ProgrammePlan>(&authors)? {
            if groups.contains_key(&plan.group) {
                let count = counts.entry(author.clone()).or_insert(0);
                *count += 1;
                if *count <= MAX_PROGRAMME_PLANS {
                    plans.insert(plan.id.clone(), (author, plan));
                }
            }
        }
        let cut = counts.values().any(|count| *count > MAX_PROGRAMME_PLANS);
        let mut facts: BTreeMap<String, ReportedFacts> = self
            .stated_by::<PlanFacts>(&authors)?
            .into_iter()
            .map(|Stated { author, record, .. }| {
                (record.plan.clone(), ReportedFacts { facts: record, reporter: author })
            })
            .collect();
        let edges: BTreeMap<ProgrammeDependency, String> = self
            .stated_by::<ProgrammeDependency>(&authors)?
            .into_iter()
            .map(|stated| (stated.record, stated.author))
            .filter(|(edge, _)| plans.contains_key(&edge.from) && plans.contains_key(&edge.to))
            .collect();
        let dependencies: Vec<ReportedDependency> = edges
            .into_iter()
            .map(|(ProgrammeDependency { from, to, kind }, author)| ReportedDependency {
                from,
                to,
                kind,
                author,
            })
            .collect();
        let slots: BTreeMap<&str, usize> =
            plans.keys().enumerate().map(|(slot, id)| (id.as_str(), slot)).collect();
        let edges: Vec<(usize, usize)> = dependencies
            .iter()
            .filter(|edge| edge.kind != MultiplanDependencyKind::Relates)
            .filter_map(|edge| {
                slots.get(edge.from.as_str()).copied().zip(slots.get(edge.to.as_str()).copied())
            })
            .collect();
        let columns = dependency_columns(plans.len(), &edges);
        let mut plans: Vec<ReportedPlan> = plans
            .into_values()
            .zip(columns)
            .map(|((author, plan), column)| {
                let facts = facts.remove(&plan.id);
                ReportedPlan { plan, author, column, facts }
            })
            .collect();
        plans.sort_by(|left, right| {
            (left.column, &left.plan.repository, &left.plan.key, &left.plan.id).cmp(&(
                right.column,
                &right.plan.repository,
                &right.plan.key,
                &right.plan.id,
            ))
        });
        let mut groups: Vec<ProgrammeGroup> = groups.into_values().collect();
        groups.sort_by(|left, right| (left.order, &left.id).cmp(&(right.order, &right.id)));
        Ok(Some(Programme { outline, authors, groups, plans, dependencies, cut }))
    }

    fn records<T: Record>(&self) -> Result<Vec<Stated<T>>> {
        let mut records: Vec<Stated<T>> =
            self.keys(T::CONTAINER).iter().map(|key| parse(key)).collect::<Result<_>>()?;
        records.sort_by(|left, right| {
            (left.revision, &left.author).cmp(&(right.revision, &right.author))
        });
        Ok(records)
    }

    fn stated_by<T: Record>(&self, authors: &[String]) -> Result<Vec<Stated<T>>> {
        let mut records = self.records::<T>()?;
        records.retain(|stated| authors.contains(&stated.author));
        Ok(records)
    }

    fn own_facts(&self, author: &str) -> Result<impl Iterator<Item = PlanFacts>> {
        let mut records = self.records::<PlanFacts>()?;
        records.retain(|stated| stated.author == author);
        Ok(records.into_iter().map(|stated| stated.record))
    }

    fn reported_lately(&self, author: &str, stated: &[PlanFacts]) -> Result<bool> {
        let before = self.own_facts(author)?.map(|facts| facts.reported_at_ms).max();
        let now = stated.iter().map(|facts| facts.reported_at_ms).max();
        Ok(before.zip(now).is_some_and(|(before, now)| {
            (0..PROGRAMME_FACTS_INTERVAL_MS).contains(&now.saturating_sub(before))
        }))
    }

    fn dated(&self, author: &str, stated: &[PlanFacts]) -> Result<Vec<PlanFacts>> {
        let held: BTreeMap<String, PlanFacts> =
            self.own_facts(author)?.map(|facts| (facts.plan.clone(), facts)).collect();
        Ok(stated
            .iter()
            .map(|facts| match held.get(&facts.plan) {
                Some(earlier) => {
                    let again =
                        PlanFacts { reported_at_ms: earlier.reported_at_ms, ..facts.clone() };
                    if again == *earlier { again } else { facts.clone() }
                }
                None => facts.clone(),
            })
            .collect())
    }

    fn changes<T: Record>(
        &self,
        author: &str,
        stated: &[T],
        keeps_missing: bool,
    ) -> Result<Change> {
        require(stated.len() <= MAX_PROGRAMME_RECORDS, TeamDocumentRejection::TooLarge)?;
        let own = join(&[author, ""]);
        let mut held: BTreeMap<String, String> = BTreeMap::new();
        let mut removed = Vec::new();
        for key in self.keys(T::CONTAINER).into_iter().filter(|key| key.starts_with(&own)) {
            let [.., text] = split::<AUTHORED_PARTS>(&key)?;
            removed.extend(held.insert(text.to_owned(), key));
        }
        let subjects: BTreeSet<String> = stated.iter().map(Record::subject).collect();
        let stated = stated
            .iter()
            .map(|record| {
                record.verify()?;
                serde_json::to_string(record).map_err(|_| rejected(TeamDocumentRejection::Encode))
            })
            .collect::<Result<BTreeSet<String>>>()?;
        let added = stated.iter().filter(|text| !held.contains_key(*text)).cloned().collect();
        for (_, key) in held.into_iter().filter(|(text, _)| !stated.contains(text)) {
            if !keeps_missing || subjects.contains(&parse::<T>(&key)?.record.subject()) {
                removed.push(key);
            }
        }
        Ok(Change { container: T::CONTAINER, removed, added })
    }
}

pub fn dependency_columns(count: usize, edges: &[(usize, usize)]) -> Vec<usize> {
    let mut columns = vec![0; count];
    for _ in 0..count {
        let mut changed = false;
        for &(from, to) in edges {
            let next = columns[from] + 1;
            if columns[to] < next && next < count {
                columns[to] = next;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    columns
}
