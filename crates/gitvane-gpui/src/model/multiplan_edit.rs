use std::collections::HashSet;
use std::path::PathBuf;

use shared_errors::Result;
use shared_types::multiplan::{
    MultiplanDependencyKind, MultiplanEdit, MultiplanPatchOp, MultiplanPr, MultiplanPrSource,
    MultiplanPrStatus, MultiplanSize, MultiplanSnapshot, MultiplanStep,
};
use workspace_runtime::multiplan::reached;
use workspace_runtime::multiplan_imports::group_id;

use super::multiplan::{find_pr, near_key};
use super::{MultiplanTab, invalid};
use crate::copy;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanField {
    Programme,
    Title(String),
    Estimate(String),
    NewGroup(String),
    GroupName(String),
    NewStep(String),
    Step { pr: String, step: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanMenu {
    Group(String),
    Order(String),
    Link(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanOpen {
    Field(PlanField),
    Menu(PlanMenu),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanAction {
    Open(PlanOpen),
    Close,
    Edit(String),
    Submit,
    Pick(Vec<MultiplanEdit>),
    Apply(Vec<MultiplanEdit>),
    NewTitle(String),
    NewRepository(String),
    PlanPr,
    Undo,
}

#[derive(Debug, Clone, Default)]
pub struct PlanInput {
    open: Option<PlanOpen>,
    opened: Option<(i64, String)>,
    pub text: String,
    pub title: String,
    pub repository: RepositoryPick,
    pub edited: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct RepositoryPick {
    pub paths: Vec<String>,
    pub chosen: Option<String>,
}

pub type EditRequest = (String, Vec<MultiplanEdit>, i64);

pub struct PlanChoice {
    pub label: String,
    pub edits: Vec<MultiplanEdit>,
}

pub struct PlanCardView {
    pub id: String,
    pub size: MultiplanSize,
    pub estimate: Option<i64>,
    pub group: Option<(String, String)>,
    pub groups: Vec<String>,
    pub after: Vec<(String, String)>,
    pub planned: bool,
    pub steps: Vec<MultiplanStep>,
}

pub(super) fn named_group<'a>(
    snapshot: &'a MultiplanSnapshot,
    pr: &MultiplanPr,
) -> Option<(&'a str, &'a str)> {
    let default = group_id(snapshot);
    snapshot
        .groups
        .iter()
        .find(|group| group.id == pr.group_id && group.id != default)
        .map(|group| (group.id.as_str(), group.label.as_str()))
}

pub(super) fn building(pr: &MultiplanPr) -> bool {
    pr.status == MultiplanPrStatus::InProgress
}

fn blocking(snapshot: &MultiplanSnapshot) -> impl Iterator<Item = (&str, &str)> {
    snapshot
        .dependencies
        .iter()
        .filter(|edge| edge.kind != MultiplanDependencyKind::Relates)
        .map(|edge| (edge.from_pr_id.as_str(), edge.to_pr_id.as_str()))
}

fn blockers<'a>(snapshot: &'a MultiplanSnapshot, id: &str) -> HashSet<&'a str> {
    blocking(snapshot).filter(|(_, to)| *to == id).map(|(from, _)| from).collect()
}

pub fn unorder(blocker: &str, pr: &str) -> MultiplanEdit {
    MultiplanEdit::Patch(MultiplanPatchOp::RemoveDependency {
        from_pr_key: blocker.to_owned(),
        to_pr_key: pr.to_owned(),
    })
}

fn order(snapshot: &MultiplanSnapshot, blocker: &MultiplanPr, pr: &MultiplanPr) -> PlanChoice {
    let related = snapshot
        .dependencies
        .iter()
        .any(|edge| edge.from_pr_id == blocker.id && edge.to_pr_id == pr.id);
    let stacked = blocker.stack_id.is_some() && blocker.stack_id == pr.stack_id;
    let kind = if stacked {
        MultiplanDependencyKind::Production
    } else {
        MultiplanDependencyKind::MergeFirst
    };
    let add = MultiplanEdit::Patch(MultiplanPatchOp::AddDependency {
        from_pr_key: blocker.id.clone(),
        to_pr_key: pr.id.clone(),
        kind,
    });
    PlanChoice {
        label: copy::multiplan_dotted(&near_key(blocker, pr), &blocker.title),
        edits: related.then(|| unorder(&blocker.id, &pr.id)).into_iter().chain([add]).collect(),
    }
}

impl PlanField {
    pub fn plan(&self) -> Option<&str> {
        match self {
            Self::Title(pr)
            | Self::Estimate(pr)
            | Self::NewGroup(pr)
            | Self::NewStep(pr)
            | Self::Step { pr, .. } => Some(pr),
            Self::Programme | Self::GroupName(_) => None,
        }
    }

    fn saved(&self, snapshot: &MultiplanSnapshot) -> Result<String> {
        Ok(match self {
            Self::Programme => snapshot.multiplan.title.clone(),
            Self::Title(pr) => find_pr(snapshot, pr)?.title.clone(),
            Self::Estimate(pr) => find_pr(snapshot, pr)?
                .estimated_minutes
                .map_or_else(String::new, |minutes| minutes.to_string()),
            Self::GroupName(id) => snapshot
                .groups
                .iter()
                .find(|group| &group.id == id)
                .map(|group| group.label.clone())
                .ok_or_else(|| invalid(copy::MULTIPLAN_MISSING_GROUP.as_str()))?,
            Self::Step { pr, step } => find_pr(snapshot, pr)?
                .steps
                .iter()
                .find(|known| &known.id == step)
                .map(|known| known.label.clone())
                .ok_or_else(|| invalid(copy::MULTIPLAN_MISSING_STEP.as_str()))?,
            Self::NewGroup(_) | Self::NewStep(_) => String::new(),
        })
    }

    fn edit(&self, typed: &str) -> Result<MultiplanEdit> {
        let typed = typed.trim();
        let text = || match typed {
            "" => Err(invalid(copy::COMMON_ENTER_A_NAME_FIRST.as_str())),
            text => Ok(text.to_owned()),
        };
        Ok(match self {
            Self::Programme => MultiplanEdit::SetTitle { title: text()? },
            Self::Title(pr) => MultiplanEdit::RenamePr { pr: pr.clone(), title: text()? },
            Self::Estimate(pr) => MultiplanEdit::SetEstimate {
                pr: pr.clone(),
                minutes: match typed {
                    "" => None,
                    minutes => Some(
                        minutes
                            .parse()
                            .map_err(|_| invalid(copy::MULTIPLAN_ESTIMATE_INVALID.as_str()))?,
                    ),
                },
            },
            Self::NewGroup(pr) => MultiplanEdit::SetGroup { pr: pr.clone(), label: Some(text()?) },
            Self::GroupName(group) => {
                MultiplanEdit::RenameGroup { group: group.clone(), label: text()? }
            }
            Self::NewStep(pr) => MultiplanEdit::Patch(MultiplanPatchOp::AddStep {
                pr_key: pr.clone(),
                label: text()?,
                selector: None,
            }),
            Self::Step { pr, step } => {
                MultiplanEdit::RenameStep { pr: pr.clone(), step_id: step.clone(), label: text()? }
            }
        })
    }
}

impl PlanInput {
    pub fn field(&self) -> Option<&PlanField> {
        match &self.open {
            Some(PlanOpen::Field(field)) => Some(field),
            Some(PlanOpen::Menu(_)) | None => None,
        }
    }

    pub fn shows(&self, menu: &PlanMenu) -> bool {
        matches!(&self.open, Some(PlanOpen::Menu(open)) if open == menu)
    }

    pub fn close(&mut self) {
        self.open = None;
        self.opened = None;
        self.text.clear();
    }

    pub fn finish(&mut self) {
        match self.field() {
            Some(PlanField::NewStep(_)) => self.text.clear(),
            _ => self.close(),
        }
    }
}

impl MultiplanTab {
    fn saved_field(&self, field: &PlanField) -> Result<(i64, String)> {
        let snapshot = self.loaded_snapshot()?;
        Ok((snapshot.multiplan.revision, field.saved(snapshot)?))
    }

    pub fn accept_change(&mut self) {
        self.plan.opened = self.plan.field().and_then(|field| self.saved_field(field).ok());
    }

    pub fn open_plan(&mut self, open: PlanOpen) -> Result<()> {
        let opened = match &open {
            PlanOpen::Field(field) => Some(self.saved_field(field)?),
            PlanOpen::Menu(menu) if self.plan.shows(menu) => {
                self.plan.close();
                return Ok(());
            }
            PlanOpen::Menu(_) => None,
        };
        self.plan.text = opened.as_ref().map_or_else(String::new, |(_, saved)| saved.clone());
        self.plan.opened = opened;
        self.plan.open = Some(open);
        Ok(())
    }

    pub fn offer_repositories(&mut self, paths: Vec<String>) {
        let mut used = self.repositories().into_iter().filter_map(|repository| repository.path);
        let kept = self.plan.repository.chosen.take().filter(|path| paths.contains(path));
        let chosen = kept
            .or_else(|| used.find(|path| paths.contains(path)))
            .or_else(|| paths.first().cloned());
        self.plan.repository = RepositoryPick { paths, chosen };
    }

    pub fn typed_request(&self) -> Result<EditRequest> {
        let field =
            self.plan.field().ok_or_else(|| invalid(copy::COMMON_ENTER_A_NAME_FIRST.as_str()))?;
        let (id, edits, current) = self.edit_request(vec![field.edit(&self.plan.text)?])?;
        let changed = self
            .plan
            .opened
            .as_ref()
            .filter(|(_, saved)| !self.saved_field(field).is_ok_and(|(_, now)| now == *saved));
        Ok((id, edits, changed.map_or(current, |(opened, _)| *opened)))
    }

    pub fn edit_request(&self, edits: Vec<MultiplanEdit>) -> Result<EditRequest> {
        let multiplan = &self.loaded_snapshot()?.multiplan;
        Ok((multiplan.id.clone(), edits, multiplan.revision))
    }

    pub fn new_pr_request(&self) -> Result<(String, PathBuf, String, i64)> {
        let multiplan = &self.loaded_snapshot()?.multiplan;
        let title = self.plan.title.trim();
        let path = self
            .plan
            .repository
            .chosen
            .as_ref()
            .filter(|_| !title.is_empty())
            .ok_or_else(|| invalid(copy::COMMON_ENTER_A_NAME_FIRST.as_str()))?;
        Ok((multiplan.id.clone(), PathBuf::from(path), title.to_owned(), multiplan.revision))
    }

    pub fn focused_removal(&self) -> Option<Vec<MultiplanEdit>> {
        let id = self.graph_focus().filter(|id| self.can_open(id) && !self.busy())?;
        Some(vec![MultiplanEdit::RemovePr { pr: id.to_owned() }])
    }

    fn own_pr(&self, id: &str) -> Option<(&MultiplanSnapshot, &MultiplanPr)> {
        let snapshot = self.snapshot.as_ref().filter(|_| self.can_open(id))?;
        snapshot.prs.iter().find(|pr| pr.id == id).map(|pr| (snapshot, pr))
    }

    pub fn is_building(&self, id: &str) -> bool {
        self.own_pr(id).is_some_and(|(_, pr)| building(pr))
    }

    pub fn order_choices(&self, id: &str) -> Vec<PlanChoice> {
        let Some((snapshot, pr)) = self.own_pr(id) else {
            return Vec::new();
        };
        let blockers = blockers(snapshot, id);
        let after = reached(id, |from| {
            blocking(snapshot).filter(move |(blocker, _)| *blocker == from).map(|(_, to)| to)
        });
        snapshot
            .prs
            .iter()
            .filter(|other| {
                let known = other.id.as_str();
                !building(other) && !after.contains(known) && !blockers.contains(known)
            })
            .map(|other| order(snapshot, other, pr))
            .collect()
    }

    pub fn link_choices(&self, id: &str) -> Vec<PlanChoice> {
        let Some((_, pr)) = self.own_pr(id) else {
            return Vec::new();
        };
        self.nearby
            .iter()
            .filter(|other| other.repository_id == pr.repository_id)
            .filter_map(|other| match &other.source {
                MultiplanPrSource::Provider { identity } => Some(PlanChoice {
                    label: copy::multiplan_dotted(&near_key(other, pr), &other.title),
                    edits: vec![MultiplanEdit::LinkPr {
                        pr: pr.id.clone(),
                        identity: identity.clone(),
                    }],
                }),
                MultiplanPrSource::Local { .. } => None,
            })
            .collect()
    }

    pub fn plan_card(&self, id: &str) -> Option<PlanCardView> {
        let (snapshot, pr) = self.own_pr(id).filter(|(_, pr)| !building(pr))?;
        let blockers = blockers(snapshot, id);
        let group = named_group(snapshot, pr);
        let default = group_id(snapshot);
        Some(PlanCardView {
            id: pr.id.clone(),
            size: pr.size,
            estimate: pr.estimated_minutes,
            group: group.map(|(id, label)| (id.to_owned(), label.to_owned())),
            groups: snapshot
                .groups
                .iter()
                .filter(|known| known.id != default && known.id != pr.group_id)
                .map(|known| known.label.clone())
                .collect(),
            after: snapshot
                .prs
                .iter()
                .filter(|other| blockers.contains(other.id.as_str()))
                .map(|other| (other.id.clone(), near_key(other, pr)))
                .collect(),
            planned: matches!(pr.source, MultiplanPrSource::Local { .. }),
            steps: pr.steps.clone(),
        })
    }
}
