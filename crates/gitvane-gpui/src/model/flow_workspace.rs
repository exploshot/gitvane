use std::path::{Path, PathBuf};

use shared_errors::{Error, Result};
use shared_types::flow::{
    FlowDefinition, FlowEdge, FlowNode, FlowNodeType, FlowPackage, FlowRecord,
};

use super::flow_edits::flow_kind_label;
use super::run_account::{RunAccount, agent_name};
use crate::copy;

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
    typed: bool,
}

impl FlowRunForm {
    pub fn holds_text(&self) -> bool {
        self.typed
            && [&self.title, &self.brief, &self.plan].iter().any(|text| !text.trim().is_empty())
    }

    pub fn discard(&mut self) {
        self.close();
        self.typed = false;
        self.title.clear();
        self.brief.clear();
        self.plan.clear();
    }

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
        self.typed = false;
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
        self.typed |= field != RunField::TargetBranch;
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

impl FlowDetailRow {
    pub(super) fn new(label: &'static str, value: String) -> Self {
        Self { label, value }
    }
}

pub fn flow_detail_rows(record: &FlowRecord, definition: &FlowDefinition) -> Vec<FlowDetailRow> {
    let entry = definition.nodes.iter().find(|node| node.kind == FlowNodeType::PackageReceived);
    let mut rows = vec![
        FlowDetailRow::new(copy::FLOW_DETAIL_VERSION, record.summary.latest_version.to_string()),
        FlowDetailRow::new(copy::FLOW_DETAIL_NODE_COUNT, definition.nodes.len().to_string()),
    ];
    rows.extend(
        entry.map(|node| FlowDetailRow::new(copy::FLOW_DETAIL_ENTRY_NODE, node.label.clone())),
    );
    rows.push(FlowDetailRow::new(
        copy::FLOW_DETAIL_MAX_PARALLEL,
        definition.limits.max_parallel_agents.to_string(),
    ));
    rows.push(FlowDetailRow::new(
        copy::FLOW_DETAIL_MAX_STEPS,
        definition.limits.max_steps.to_string(),
    ));
    rows.extend(
        definition
            .nodes
            .iter()
            .find_map(|node| node.settings.workspace.clone())
            .map(|value| FlowDetailRow::new(copy::FLOW_DETAIL_ISOLATION, value)),
    );
    rows
}

pub struct StepCard {
    pub id: String,
    pub index: usize,
    pub label: String,
    pub kind: &'static str,
    pub node_kind: FlowNodeType,
    pub role: Option<String>,
    pub runner: Option<String>,
}

pub fn edge_target<'a>(definition: &'a FlowDefinition, edge: &FlowEdge) -> Option<&'a FlowNode> {
    definition.nodes.iter().find(|candidate| candidate.id == edge.to)
}

pub fn step_cards(definition: &FlowDefinition, accounts: &[RunAccount]) -> Vec<StepCard> {
    definition
        .nodes
        .iter()
        .enumerate()
        .map(|(position, node)| StepCard {
            id: node.id.clone(),
            index: position + 1,
            label: node.label.clone(),
            kind: flow_kind_label(node.kind),
            node_kind: node.kind,
            role: node.settings.role.clone(),
            runner: node
                .settings
                .provider
                .as_deref()
                .map(|provider| agent_name(provider, accounts).to_owned()),
        })
        .collect()
}
