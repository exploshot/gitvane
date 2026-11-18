use std::path::{Path, PathBuf};

use shared_errors::{Error, Result};
use shared_types::flow::{FlowDefinition, FlowNode, FlowNodeType, FlowPackage, FlowRecord};

use crate::copy;

const BRANCH_OUTCOMES: [&str; 6] =
    ["changes_needed", "retry", "exhausted", "failed", "interrupted", "interrupted_before_start"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryChoice {
    pub path: PathBuf,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunField {
    Title,
    Brief,
    TargetBranch,
    Plan,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunDraft {
    pub repository: PathBuf,
    pub title: String,
    pub brief: Option<String>,
}

#[derive(Default)]
pub struct FlowRunForm {
    open: bool,
    plan_open: bool,
    title: String,
    brief: String,
    target_branch: String,
    plan: String,
    repository: Option<PathBuf>,
}

impl FlowRunForm {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn plan_open(&self) -> bool {
        self.plan_open
    }

    pub fn open(&mut self) {
        self.open = true;
    }

    pub fn apply_draft(&mut self, draft: RunDraft) {
        self.title = draft.title;
        self.brief.clear();
        if let Some(brief) = draft.brief {
            self.brief = brief;
        }
        self.repository = Some(draft.repository);
        self.open = true;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.plan_open = false;
    }

    pub fn toggle_plan(&mut self) {
        self.plan_open = !self.plan_open;
    }

    pub fn text(&self, field: RunField) -> &str {
        match field {
            RunField::Title => &self.title,
            RunField::Brief => &self.brief,
            RunField::TargetBranch => &self.target_branch,
            RunField::Plan => &self.plan,
        }
    }

    pub fn set_text(&mut self, field: RunField, text: String) {
        match field {
            RunField::Title => self.title = text,
            RunField::Brief => self.brief = text,
            RunField::TargetBranch => self.target_branch = text,
            RunField::Plan => self.plan = text,
        }
    }

    pub fn repository(&self) -> Option<&Path> {
        self.repository.as_deref()
    }

    pub fn select_repository(&mut self, path: PathBuf) {
        self.repository = Some(path);
    }

    pub fn retain_repository(&mut self, choices: &[RepositoryChoice], active: Option<&Path>) {
        let kept = self
            .repository
            .as_deref()
            .is_some_and(|selected| choices.iter().any(|choice| choice.path == selected));
        if !kept {
            self.repository = active
                .and_then(|path| choices.iter().find(|choice| choice.path == path))
                .or_else(|| choices.first())
                .map(|choice| choice.path.clone());
        }
    }

    pub fn start_blocker(&self, has_version: bool) -> Option<&'static str> {
        if !has_version {
            Some(copy::FLOW_RUN_NEEDS_VERSION)
        } else if self.repository.is_none() {
            Some(copy::FLOW_RUN_NEEDS_REPOSITORY)
        } else if self.title.trim().is_empty() {
            Some(copy::FLOW_RUN_NEEDS_TITLE)
        } else if self.target_branch.trim().is_empty() {
            Some(copy::FLOW_RUN_NEEDS_BRANCH)
        } else {
            None
        }
    }

    pub fn package(&self) -> Result<FlowPackage> {
        let repository = self.repository.as_deref().ok_or_else(|| Error::Validation {
            reason: copy::FLOW_RUN_NEEDS_REPOSITORY.to_owned(),
        })?;
        let repository_path = repository
            .to_str()
            .ok_or_else(|| Error::Validation { reason: copy::TAB_PATH_NOT_UTF8.to_owned() })?
            .to_owned();
        let plan: Vec<String> = self
            .plan
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect();
        Ok(FlowPackage {
            repository_path,
            title: self.title.trim().to_owned(),
            brief: self.brief.trim().to_owned(),
            target_branch: self.target_branch.trim().to_owned(),
            plan: (!plan.is_empty()).then_some(plan),
            multiplan_approval: None,
        })
    }
}

pub struct FlowDetailRow {
    pub label: &'static str,
    pub value: String,
}

pub fn flow_detail_rows(record: &FlowRecord) -> Vec<FlowDetailRow> {
    let definition = &record.draft;
    let entry = definition.nodes.iter().find(|node| node.kind == FlowNodeType::PackageReceived);
    let mut rows = vec![
        FlowDetailRow {
            label: copy::FLOW_DETAIL_VERSION,
            value: record.summary.latest_version.to_string(),
        },
        FlowDetailRow {
            label: copy::FLOW_DETAIL_NODE_COUNT,
            value: definition.nodes.len().to_string(),
        },
    ];
    rows.extend(entry.map(|node| FlowDetailRow {
        label: copy::FLOW_DETAIL_ENTRY_NODE,
        value: node.label.clone(),
    }));
    rows.push(FlowDetailRow {
        label: copy::FLOW_DETAIL_MAX_PARALLEL,
        value: definition.limits.max_parallel_agents.to_string(),
    });
    rows.push(FlowDetailRow {
        label: copy::FLOW_DETAIL_MAX_STEPS,
        value: definition.limits.max_steps.to_string(),
    });
    rows.extend(
        definition
            .nodes
            .iter()
            .find_map(|node| node.settings.workspace.clone())
            .map(|value| FlowDetailRow { label: copy::FLOW_DETAIL_ISOLATION, value }),
    );
    rows
}

pub struct StepCard {
    pub id: String,
    pub index: usize,
    pub label: String,
    pub kind: &'static str,
    pub role: Option<String>,
    pub runner: Option<String>,
    pub workspace: Option<String>,
    pub concurrency: Option<u32>,
    pub attempts: Option<u32>,
    pub condition: Option<String>,
    pub branch: bool,
}

fn flow_kind_label(kind: FlowNodeType) -> &'static str {
    match kind {
        FlowNodeType::PackageReceived => copy::FLOW_KIND_PACKAGE_RECEIVED,
        FlowNodeType::AgentsPlan => copy::FLOW_KIND_PLAN,
        FlowNodeType::AgentsRun => copy::FLOW_KIND_RUN,
        FlowNodeType::AgentsReview => copy::FLOW_KIND_REVIEW,
        FlowNodeType::ControlRetry => copy::FLOW_KIND_RETRY,
        FlowNodeType::ControlAttention => copy::FLOW_KIND_ATTENTION,
        FlowNodeType::DeliveryHarvest => copy::FLOW_KIND_HARVEST,
        FlowNodeType::DeliveryIntegrate => copy::FLOW_KIND_INTEGRATE,
        FlowNodeType::DeliveryCleanup => copy::FLOW_KIND_CLEANUP,
    }
}

fn is_branch(definition: &FlowDefinition, node: &FlowNode) -> bool {
    let mut incoming = definition.edges.iter().filter(|edge| edge.to == node.id).peekable();
    incoming.peek().is_some()
        && incoming.all(|edge| BRANCH_OUTCOMES.contains(&edge.outcome.as_str()))
}

fn condition(definition: &FlowDefinition, node: &FlowNode) -> Option<String> {
    let edges: Vec<String> = definition
        .edges
        .iter()
        .filter(|edge| edge.from == node.id)
        .map(|edge| {
            let target = definition
                .nodes
                .iter()
                .find(|candidate| candidate.id == edge.to)
                .map_or(edge.to.as_str(), |candidate| candidate.label.as_str());
            copy::flow_edge(&edge.outcome, target)
        })
        .collect();
    (!edges.is_empty()).then(|| edges.join(copy::FLOW_LIST_SEPARATOR))
}

pub fn step_cards(record: &FlowRecord) -> Vec<StepCard> {
    let definition = &record.draft;
    definition
        .nodes
        .iter()
        .enumerate()
        .map(|(position, node)| StepCard {
            id: node.id.clone(),
            index: position + 1,
            label: node.label.clone(),
            kind: flow_kind_label(node.kind),
            role: node.settings.role.clone(),
            runner: node.settings.provider.clone(),
            workspace: node.settings.workspace.clone(),
            concurrency: node.settings.concurrency,
            attempts: node.settings.max_attempts,
            condition: condition(definition, node),
            branch: is_branch(definition, node),
        })
        .collect()
}

pub fn step_detail_rows(card: &StepCard) -> Vec<FlowDetailRow> {
    let optional = [
        (copy::FLOW_DETAIL_ROLE, card.role.clone()),
        (copy::FLOW_DETAIL_RUNNER, card.runner.clone()),
        (copy::FLOW_DETAIL_ISOLATION, card.workspace.clone()),
        (copy::FLOW_DETAIL_CONCURRENCY, card.concurrency.map(|value| value.to_string())),
        (copy::FLOW_DETAIL_ATTEMPTS, card.attempts.map(|value| value.to_string())),
        (copy::FLOW_DETAIL_NEXT, card.condition.clone()),
    ];
    let mut rows =
        vec![FlowDetailRow { label: copy::FLOW_DETAIL_KIND, value: card.kind.to_owned() }];
    rows.extend(
        optional
            .into_iter()
            .filter_map(|(label, value)| value.map(|value| FlowDetailRow { label, value })),
    );
    rows
}
