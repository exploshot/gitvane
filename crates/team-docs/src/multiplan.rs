use std::collections::{BTreeMap, BTreeSet};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use shared_errors::{Result, TeamDocumentRejection};
use shared_types::multiplan::{
    MULTIPLAN_GOAL_MAX_CHARS, MultiplanCiStatus, MultiplanDependencyKind, MultiplanPrStatus,
    MultiplanSize,
};
use shared_types::{PrReviewDecision, PullRequestMergeability};

use crate::document::{
    ContainerShape, Records, Schema, TeamDocument, TeamDocumentKind, join, split,
};
use crate::{DeviceId, rejected};

const PROGRAMME_SCHEMA_VERSION: u32 = 2;
const AUTHORED_PARTS: usize = 2;
pub const MAX_PROGRAMME_RECORDS: usize = 4096;
pub const MAX_PROGRAMME_STEPS: usize = 128;
pub const MAX_PROGRAMME_ID_BYTES: usize = 512;
pub const MAX_PROGRAMME_TEXT_BYTES: usize = 4096;
const MAX_PLAN_MINUTES: i64 = 365 * 24 * 60;

trait Record: Serialize + DeserializeOwned {
    const CONTAINER: &'static str;

    fn verify(&self) -> Result<()>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeOutline {
    pub title: String,
    pub goal: Option<String>,
    pub updated_at_ms: i64,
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
pub struct Programme {
    pub outline: ProgrammeOutline,
    pub authors: Vec<String>,
    pub groups: Vec<ProgrammeGroup>,
    pub plans: Vec<ReportedPlan>,
    pub dependencies: Vec<ProgrammeDependency>,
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

fn require_natural(value: i64) -> Result<()> {
    require(value >= 0, TeamDocumentRejection::MalformedRecord)
}

impl Record for ProgrammeOutline {
    const CONTAINER: &'static str = "outlines";

    fn verify(&self) -> Result<()> {
        require_line(&self.title)?;
        require_natural(self.updated_at_ms)?;
        self.goal.iter().try_for_each(|goal| {
            require_line(goal)?;
            let short = goal.chars().count() <= MULTIPLAN_GOAL_MAX_CHARS;
            require(short, TeamDocumentRejection::TooLarge)
        })
    }
}

impl Record for ProgrammeGroup {
    const CONTAINER: &'static str = "groups";

    fn verify(&self) -> Result<()> {
        require_id(&self.id)?;
        require_line(&self.label)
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
        self.estimated_minutes.into_iter().try_for_each(|minutes| {
            require_natural(minutes)?;
            require(minutes <= MAX_PLAN_MINUTES, TeamDocumentRejection::TooLarge)
        })?;
        require(self.steps.len() <= MAX_PROGRAMME_STEPS, TeamDocumentRejection::TooLarge)?;
        self.steps.iter().try_for_each(|step| require_line(&step.label))
    }
}

impl Record for ProgrammeDependency {
    const CONTAINER: &'static str = "dependencies";

    fn verify(&self) -> Result<()> {
        require_id(&self.from)?;
        require_id(&self.to)?;
        require(self.from != self.to, TeamDocumentRejection::SelfEdge)
    }
}

impl Record for PlanFacts {
    const CONTAINER: &'static str = "facts";

    fn verify(&self) -> Result<()> {
        require_id(&self.plan)?;
        require_natural(self.reported_at_ms)
    }
}

fn parse<T: Record>(key: &str) -> Result<(&str, T)> {
    let [author, text] = split::<AUTHORED_PARTS>(key)?;
    let record: T =
        serde_json::from_str(text).map_err(|_| rejected(TeamDocumentRejection::MalformedRecord))?;
    record.verify()?;
    Ok((author, record))
}

fn verify_records<T: Record>(records: &Records) -> Result<()> {
    let mut author = "";
    let mut count = 0;
    for key in records.keys(T::CONTAINER) {
        let (stated_by, _) = parse::<T>(key)?;
        if author != stated_by {
            require(
                DeviceId::from_hex(stated_by)?.to_hex() == stated_by,
                TeamDocumentRejection::InvalidIdentifier,
            )?;
            author = stated_by;
            count = 0;
        }
        count += 1;
        require(count <= MAX_PROGRAMME_RECORDS, TeamDocumentRejection::TooLarge)?;
    }
    Ok(())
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
    ];

    fn verify_content(records: &Records) -> Result<()> {
        verify_records::<ProgrammeOutline>(records)?;
        verify_records::<ProgrammeGroup>(records)?;
        verify_records::<ProgrammePlan>(records)?;
        verify_records::<ProgrammeDependency>(records)?;
        verify_records::<PlanFacts>(records)
    }
}

pub type MultiplanDocument = TeamDocument<Multiplan>;

impl MultiplanDocument {
    pub fn state(&self, author: &DeviceId, statement: Option<&ProgrammeStatement>) -> Result<bool> {
        let author = author.to_hex();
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
            self.changes(&author, outlines)?,
            self.changes(&author, groups)?,
            self.changes(&author, plans)?,
            self.changes(&author, dependencies)?,
            self.changes(&author, &facts)?,
        ];
        let mut changed = false;
        for (container, removed, added) in changes {
            changed |= !removed.is_empty() || !added.is_empty();
            removed.iter().try_for_each(|key| self.remove(container, key))?;
            added.iter().try_for_each(|key| self.put(container, key))?;
        }
        if changed {
            self.commit();
        }
        Ok(changed)
    }

    pub fn programme(&self) -> Result<Option<Programme>> {
        let mut outlines: BTreeMap<String, ProgrammeOutline> = BTreeMap::new();
        for (author, outline) in self.records::<ProgrammeOutline>()? {
            if outlines.get(&author).is_none_or(|held| held.updated_at_ms <= outline.updated_at_ms)
            {
                outlines.insert(author, outline);
            }
        }
        let mut ranked: Vec<(i64, String)> = outlines
            .iter()
            .map(|(author, outline)| (outline.updated_at_ms, author.clone()))
            .collect();
        ranked.sort();
        let Some(outline) = ranked.last().and_then(|(_, author)| outlines.get(author)).cloned()
        else {
            return Ok(None);
        };
        let authors: Vec<String> = ranked.into_iter().map(|(_, author)| author).collect();
        let mut groups = BTreeMap::new();
        for (_, group) in self.ranked::<ProgrammeGroup>(&authors)? {
            groups.insert(group.id.clone(), group);
        }
        let mut plans = BTreeMap::new();
        for (author, plan) in self.ranked::<ProgrammePlan>(&authors)? {
            if groups.contains_key(&plan.group) {
                plans.insert(plan.id.clone(), (author, plan));
            }
        }
        let mut facts: BTreeMap<String, ReportedFacts> = BTreeMap::new();
        for (reporter, stated) in self.ranked::<PlanFacts>(&authors)? {
            if facts
                .get(&stated.plan)
                .is_none_or(|held| held.facts.reported_at_ms <= stated.reported_at_ms)
            {
                facts.insert(stated.plan.clone(), ReportedFacts { facts: stated, reporter });
            }
        }
        let dependencies: BTreeSet<ProgrammeDependency> = self
            .ranked::<ProgrammeDependency>(&authors)?
            .into_iter()
            .map(|(_, dependency)| dependency)
            .filter(|edge| plans.contains_key(&edge.from) && plans.contains_key(&edge.to))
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
        let dependencies = dependencies.into_iter().collect();
        Ok(Some(Programme { outline, authors, groups, plans, dependencies }))
    }

    fn records<T: Record>(&self) -> Result<Vec<(String, T)>> {
        self.keys(T::CONTAINER)
            .iter()
            .map(|key| parse(key).map(|(author, record)| (author.to_owned(), record)))
            .collect()
    }

    fn ranked<T: Record>(&self, authors: &[String]) -> Result<Vec<(String, T)>> {
        let mut ranked: Vec<(usize, String, T)> = self
            .records::<T>()?
            .into_iter()
            .filter_map(|(author, record)| {
                let rank = authors.iter().position(|known| *known == author)?;
                Some((rank, author, record))
            })
            .collect();
        ranked.sort_by_key(|(rank, ..)| *rank);
        Ok(ranked.into_iter().map(|(_, author, record)| (author, record)).collect())
    }

    fn dated(&self, author: &str, stated: &[PlanFacts]) -> Result<Vec<PlanFacts>> {
        let held: BTreeMap<String, PlanFacts> = self
            .records::<PlanFacts>()?
            .into_iter()
            .filter(|(reporter, _)| reporter == author)
            .map(|(_, facts)| (facts.plan.clone(), facts))
            .collect();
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
    ) -> Result<(&'static str, Vec<String>, Vec<String>)> {
        require(stated.len() <= MAX_PROGRAMME_RECORDS, TeamDocumentRejection::TooLarge)?;
        let own = join(&[author, ""]);
        let held: BTreeSet<String> =
            self.keys(T::CONTAINER).into_iter().filter(|key| key.starts_with(&own)).collect();
        let stated = stated
            .iter()
            .map(|record| {
                record.verify()?;
                let text = serde_json::to_string(record)
                    .map_err(|_| rejected(TeamDocumentRejection::Encode))?;
                Ok(join(&[author, &text]))
            })
            .collect::<Result<BTreeSet<String>>>()?;
        let removed = held.difference(&stated).cloned().collect();
        let added = stated.difference(&held).cloned().collect();
        Ok((T::CONTAINER, removed, added))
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
