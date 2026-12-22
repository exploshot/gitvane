use std::path::{Path, PathBuf};

use crate::copy;
use gitvane_core::antigravity::AntigravityAvailability;
use shared_types::account_registry::AccountId;
use shared_types::review_target::ReviewTarget;
use shared_types::{BranchRef, RefKind};
use workspace_runtime::agent_author::MAX_AUTHOR_TITLE_BYTES;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskField {
    Title,
    Instructions,
    ReviewBranch,
    ReviewBase,
    ReviewHead,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewTargetKind {
    Branch,
    CommitRange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TaskKind {
    #[default]
    Feature,
    Reviewer(ReviewTargetKind),
    Conflict,
}

impl TaskKind {
    pub fn same_row(self, other: Self) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&other)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ReviewTargetOption {
    pub mode: ReviewTargetKind,
    pub slug: &'static str,
    pub label: &'static str,
}

pub const REVIEW_TARGET_KINDS: [ReviewTargetOption; 2] = [
    ReviewTargetOption {
        mode: ReviewTargetKind::Branch,
        slug: "target-branch",
        label: copy::AGENT_TASK_TARGET_BRANCH,
    },
    ReviewTargetOption {
        mode: ReviewTargetKind::CommitRange,
        slug: "target-range",
        label: copy::AGENT_TASK_TARGET_RANGE,
    },
];

#[derive(Debug, Clone, Copy)]
pub struct TaskKindOption {
    pub kind: TaskKind,
    pub slug: &'static str,
    pub label: &'static str,
    pub detail: &'static str,
    pub enabled: bool,
}

pub const TASK_KINDS: [TaskKindOption; 3] = [
    TaskKindOption {
        kind: TaskKind::Feature,
        slug: "feature",
        label: copy::AGENT_TASK_KIND_FEATURE,
        detail: copy::AGENT_TASK_KIND_FEATURE_DETAIL,
        enabled: true,
    },
    TaskKindOption {
        kind: TaskKind::Reviewer(ReviewTargetKind::Branch),
        slug: "reviewer",
        label: copy::AGENT_RUN_KIND_REVIEWER,
        detail: copy::AGENT_TASK_KIND_REVIEWER_DETAIL,
        enabled: true,
    },
    TaskKindOption {
        kind: TaskKind::Conflict,
        slug: "conflict",
        label: copy::AGENT_RUN_KIND_CONFLICT,
        detail: copy::AGENT_TASK_KIND_CONFLICT_UNAVAILABLE,
        enabled: false,
    },
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskSubmission {
    pub title: String,
    pub instructions: String,
    pub review: Option<ReviewTarget>,
    pub base_branch: Option<String>,
    pub antigravity_account: Option<AccountId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskAgents {
    pub antigravity: Vec<(AccountId, String)>,
    pub availability: AntigravityAvailability,
}

impl TaskAgents {
    pub fn unavailable(&self) -> Option<&'static str> {
        match self.availability {
            AntigravityAvailability::Ready => None,
            AntigravityAvailability::DownloadRequired => {
                Some(copy::MODEL_ANTIGRAVITY_DOWNLOAD_REQUIRED)
            }
            AntigravityAvailability::GuestImageOutdated => {
                Some(copy::MODEL_ANTIGRAVITY_IMAGE_OUTDATED)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskBase {
    path: PathBuf,
    branch: Option<String>,
}

impl TaskBase {
    pub fn new(path: &str, branch: Option<String>) -> Self {
        Self { path: PathBuf::from(path), branch }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn label(&self) -> String {
        let branch = match &self.branch {
            Some(branch) => branch,
            None => copy::AGENT_TASK_BASE_BRANCH_DETACHED,
        };
        format!("{} ({branch})", copy::home_relative(&self.path))
    }
}

pub const TASK_FIELD_COUNT: usize = TaskField::ReviewHead as usize + 1;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AgentTaskDraft {
    fields: [String; TASK_FIELD_COUNT],
    kind: TaskKind,
    pending: bool,
    base: Option<TaskBase>,
    branches: Vec<String>,
    base_branch: Option<String>,
    branch_menu: bool,
    agents: Option<TaskAgents>,
    agent: Option<AccountId>,
    agent_menu: bool,
}

impl AgentTaskDraft {
    pub fn set_base(&mut self, base: TaskBase) {
        self.base = Some(base);
    }

    pub fn base(&self) -> Option<&TaskBase> {
        self.base.as_ref()
    }

    pub fn clear_base(&mut self) {
        self.base = None;
    }

    pub fn set_branches(&mut self, branches: Vec<BranchRef>) {
        let local = || branches.iter().filter(|branch| matches!(branch.kind, RefKind::LocalBranch));
        self.base_branch = local().find(|branch| branch.is_head).map(|branch| branch.name.clone());
        self.branches = local().map(|branch| branch.name.clone()).collect();
    }

    pub fn branches(&self) -> &[String] {
        &self.branches
    }

    pub fn base_branch(&self) -> Option<&str> {
        self.base_branch.as_deref()
    }

    pub fn pick_branch(&mut self, name: String) {
        if self.branches.contains(&name) {
            self.base_branch = Some(name);
        }
        self.branch_menu = false;
    }

    pub fn branch_menu(&self) -> bool {
        self.branch_menu
    }

    pub fn set_branch_menu(&mut self, open: bool) {
        self.branch_menu = open;
    }

    pub fn set_agents(&mut self, agents: TaskAgents) {
        self.agents = Some(agents);
    }

    pub fn agents(&self) -> Option<&TaskAgents> {
        self.agents.as_ref().filter(|agents| !agents.antigravity.is_empty())
    }

    pub fn agent_label(&self) -> &str {
        self.agents
            .iter()
            .flat_map(|agents| &agents.antigravity)
            .find(|(account, _)| self.agent.as_ref() == Some(account))
            .map_or(copy::AGENT_TASK_AGENT_DEFAULT, |(_, label)| label.as_str())
    }

    pub fn pick_agent(&mut self, agent: Option<AccountId>) {
        self.agent = agent;
        self.agent_menu = false;
    }

    pub fn agent_menu(&self) -> bool {
        self.agent_menu
    }

    pub fn set_agent_menu(&mut self, open: bool) {
        self.agent_menu = open;
    }

    pub fn kind(&self) -> TaskKind {
        self.kind
    }

    pub fn set_kind(&mut self, kind: TaskKind) {
        if TASK_KINDS.iter().any(|option| option.kind.same_row(kind) && option.enabled) {
            self.kind = kind;
        }
    }

    pub fn set_pending(&mut self, pending: bool) {
        self.pending = pending;
    }

    pub fn is_pending(&self) -> bool {
        self.pending
    }

    pub fn can_start(&self) -> bool {
        !self.pending && self.blocker().is_none()
    }

    pub fn text(&self, field: TaskField) -> &str {
        &self.fields[field as usize]
    }

    pub fn set(&mut self, field: TaskField, text: String) {
        if field != TaskField::Title || text.len() <= MAX_AUTHOR_TITLE_BYTES {
            self.fields[field as usize] = text;
        }
    }

    fn trimmed(&self, field: TaskField) -> String {
        self.text(field).trim().to_owned()
    }

    fn review_target(&self) -> Option<ReviewTarget> {
        match self.kind {
            TaskKind::Reviewer(ReviewTargetKind::Branch) => {
                Some(ReviewTarget::Branch { name: self.trimmed(TaskField::ReviewBranch) })
            }
            TaskKind::Reviewer(ReviewTargetKind::CommitRange) => Some(ReviewTarget::CommitRange {
                base_oid: self.trimmed(TaskField::ReviewBase),
                head_oid: self.trimmed(TaskField::ReviewHead),
            }),
            TaskKind::Feature | TaskKind::Conflict => None,
        }
    }

    pub fn blocker(&self) -> Option<&'static str> {
        if self.text(TaskField::Title).trim().is_empty() {
            Some(copy::AGENT_TASK_NEEDS_TITLE)
        } else if self.text(TaskField::Instructions).trim().is_empty() {
            Some(copy::AGENT_TASK_NEEDS_INSTRUCTIONS)
        } else if self.review_target().is_some_and(|target| target.validate().is_err()) {
            Some(copy::AGENT_TASK_NEEDS_TARGET)
        } else {
            None
        }
    }

    pub fn submission(&self) -> Option<TaskSubmission> {
        self.can_start().then(|| TaskSubmission {
            title: self.trimmed(TaskField::Title),
            instructions: self.trimmed(TaskField::Instructions),
            review: self.review_target(),
            base_branch: self.base_branch.clone(),
            antigravity_account: self.agent.clone(),
        })
    }
}
