use crate::symbols;
use std::path::{Path, PathBuf};

use shared_errors::{Error, Result};
use shared_types::flow::{FlowDefinition, FlowNode, FlowNodeType, FlowPackage};
use shared_types::release_flow::FlowReleaseSettings;
use shared_types::{BranchRef, RefKind};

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
    title: String,
    brief: String,
    target_branch: String,
    plan: String,
    repository: Option<PathBuf>,
    typed: bool,
    branches: Vec<String>,
    branches_of: Option<PathBuf>,
    pub branch_menu: bool,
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

    pub fn open(&mut self) {
        self.open = true;
        self.branches_of = None;
    }

    pub fn branches(&self) -> &[String] {
        &self.branches
    }

    pub fn pick_branch(&mut self, branch: String) {
        self.set_text(RunField::TargetBranch, branch);
        self.branch_menu = false;
    }

    pub fn branches_wanted(&mut self) -> Option<PathBuf> {
        let repository = self.repository.as_ref().filter(|_| self.open)?;
        if self.branches_of.as_ref() == Some(repository) {
            return None;
        }
        self.branches_of = Some(repository.clone());
        self.branches.clear();
        Some(repository.clone())
    }

    pub fn set_branches(&mut self, repository: &Path, branches: &[BranchRef]) {
        if self.repository.as_deref() != Some(repository) {
            return;
        }
        let local = || branches.iter().filter(|branch| matches!(branch.kind, RefKind::LocalBranch));
        self.branches = local().map(|branch| branch.name.clone()).collect();
        if !self.branches.contains(&self.target_branch) {
            self.target_branch =
                local().filter(|branch| branch.is_head).map(|branch| branch.name.clone()).collect();
        }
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
        self.branches_of = None;
    }

    pub fn close(&mut self) {
        self.open = false;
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
        let plan: Vec<String> = self
            .plan
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect();
        Ok(FlowPackage {
            plan: (!plan.is_empty()).then_some(plan),
            ..flow_package(
                repository,
                self.title.trim(),
                self.brief.trim(),
                self.target_branch.trim(),
            )?
        })
    }
}

pub fn flow_package(
    repository: &Path,
    title: &str,
    brief: &str,
    target_branch: &str,
) -> Result<FlowPackage> {
    let repository_path = repository
        .to_str()
        .ok_or_else(|| Error::Validation { reason: copy::TAB_PATH_NOT_UTF8.to_owned() })?
        .to_owned();
    Ok(FlowPackage {
        repository_path,
        title: title.to_owned(),
        brief: brief.to_owned(),
        target_branch: target_branch.to_owned(),
        plan: None,
        multiplan_approval: None,
    })
}

pub struct StepCard {
    pub id: String,
    pub label: String,
    pub node_kind: FlowNodeType,
    pub summary: String,
}

pub fn step_summary(node: &FlowNode, accounts: &[RunAccount]) -> String {
    let settings = &node.settings;
    let agent = settings.provider.as_deref().map(|value| agent_name(value, accounts).to_owned());
    let parallel =
        settings.concurrency.filter(|concurrency| *concurrency > 1).map(copy::flow_up_to_at_once);
    let tries = settings.max_attempts.map(copy::flow_at_most_times);
    let release = settings.release.as_ref().map(|release| match release {
        FlowReleaseSettings::Fetch { remote } | FlowReleaseSettings::Push { remote } => {
            remote.clone()
        }
        FlowReleaseSettings::Promote { from, to, .. } => copy::flow_branch_to_branch(from, to),
        FlowReleaseSettings::Tag { branch, .. } => copy::flow_on_branch(branch),
        FlowReleaseSettings::Command { command, .. } => command.clone(),
    });
    let first = agent.or(release);
    let automatic =
        (first.is_none() && tries.is_none()).then(|| copy::FLOW_STEP_AUTOMATIC.to_owned());
    let parts: Vec<String> = [automatic, first, parallel, tries].into_iter().flatten().collect();
    parts.join(symbols::DOT_SEPARATOR)
}

pub fn step_cards(definition: &FlowDefinition, accounts: &[RunAccount]) -> Vec<StepCard> {
    definition
        .nodes
        .iter()
        .map(|node| StepCard {
            id: node.id.clone(),
            label: node.label.clone(),
            node_kind: node.kind,
            summary: step_summary(node, accounts),
        })
        .collect()
}
