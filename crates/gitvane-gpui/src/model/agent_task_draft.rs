use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::issues::IssueTarget;
use crate::copy;
use shared_types::account_registry::AccountId;
use shared_types::review_target::ReviewTarget;
use shared_types::{BranchRef, RefKind};
use workspace_runtime::agent_author::{MAX_AUTHOR_TITLE_BYTES, ticket_task, ticket_title};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskField {
    Title,
    Instructions,
    ReviewBase,
    ReviewHead,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BranchSlot {
    Base,
    Review,
    Field(TaskField),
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
    pub label: ::texts::Text,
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
    pub label: ::texts::Text,
}

pub const TASK_KINDS: [TaskKindOption; 2] = [
    TaskKindOption { kind: TaskKind::Feature, slug: "feature", label: copy::AGENT_RUN_KIND_AUTHOR },
    TaskKindOption {
        kind: TaskKind::Reviewer(ReviewTargetKind::Branch),
        slug: "reviewer",
        label: copy::AGENT_RUN_KIND_REVIEWER,
    },
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueTicket {
    pub repository: PathBuf,
    pub issue: IssueTarget,
    pub summary: String,
    pub description: Option<String>,
    pub describing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum AwaitedDescription {
    Loading(IssueTarget),
    Failed(IssueTarget),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowPick {
    pub id: String,
    pub version: u32,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskSubmission {
    pub title: String,
    pub instructions: String,
    pub review: Option<ReviewTarget>,
    pub base_branch: Option<String>,
    pub account: Option<AccountId>,
    pub flow: Option<FlowPick>,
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
            None => copy::AGENT_TASK_BASE_BRANCH_DETACHED.as_str(),
        };
        format!("{} ({branch})", copy::home_relative(&self.path))
    }
}

pub const TASK_FIELD_COUNT: usize = TaskField::ReviewHead as usize + 1;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AgentTaskDraft {
    fields: [String; TASK_FIELD_COUNT],
    pub kind: TaskKind,
    pending: bool,
    base: Option<TaskBase>,
    branches: Vec<String>,
    branches_loaded: bool,
    base_branch: Option<String>,
    review_branch: Option<String>,
    branch_menu: Option<BranchSlot>,
    account: Option<AccountId>,
    pub account_menu: bool,
    from_ticket: bool,
    awaited: Option<AwaitedDescription>,
    flow: Option<FlowPick>,
    pub flow_menu: bool,
}

impl AgentTaskDraft {
    pub fn for_ticket(ticket: &IssueTicket) -> Self {
        let mut draft = Self { from_ticket: true, ..Self::default() };
        draft.set(TaskField::Title, ticket_title(&ticket.issue.issue_id, &ticket.summary));
        if let Some(description) = &ticket.description {
            draft.set(TaskField::Instructions, description.clone());
        }
        draft.awaited =
            ticket.describing.then(|| AwaitedDescription::Loading(ticket.issue.clone()));
        draft
    }

    pub fn describing(&self) -> bool {
        matches!(self.awaited, Some(AwaitedDescription::Loading(_)))
    }

    pub fn description_failed(&self) -> bool {
        matches!(self.awaited, Some(AwaitedDescription::Failed(_)))
    }

    pub fn retry_description(&mut self) -> Option<IssueTarget> {
        let Some(AwaitedDescription::Failed(issue)) = &self.awaited else { return None };
        let issue = issue.clone();
        self.awaited = Some(AwaitedDescription::Loading(issue.clone()));
        Some(issue)
    }

    pub fn described(&mut self, key: &str, loaded: Option<Option<String>>) {
        let awaited = match &self.awaited {
            Some(AwaitedDescription::Loading(awaited) | AwaitedDescription::Failed(awaited)) => {
                awaited
            }
            None => return,
        };
        if awaited.issue_id != key {
            return;
        }
        let Some(description) = loaded else {
            self.awaited = Some(AwaitedDescription::Failed(awaited.clone()));
            return;
        };
        self.awaited = None;
        if let Some(mut full) = description {
            let typed = self.trimmed(TaskField::Instructions);
            if !typed.is_empty() {
                full = format!("{full}\n\n{typed}");
            }
            self.set(TaskField::Instructions, full);
        }
    }

    pub fn from_ticket(&self) -> bool {
        self.from_ticket
    }

    pub fn flow(&self) -> Option<&FlowPick> {
        self.flow.as_ref()
    }

    pub fn pick_flow(&mut self, flow: Option<FlowPick>) {
        if flow.is_some() {
            self.kind = TaskKind::Feature;
        }
        self.flow = flow;
        self.flow_menu = false;
    }

    pub fn written(&self) -> bool {
        self.fields.iter().any(|field| !field.trim().is_empty())
    }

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
        self.branches_loaded = true;
    }

    pub fn branches_loaded(&self) -> bool {
        self.branches_loaded
    }

    pub fn branches(&self) -> &[String] {
        &self.branches
    }

    pub fn base_branch(&self) -> Option<&str> {
        self.base_branch.as_deref()
    }

    pub fn review_branch(&self) -> Option<&str> {
        self.review_branch.as_deref()
    }

    pub fn pick_branch(&mut self, slot: BranchSlot, name: String) {
        if self.branches.contains(&name) {
            match slot {
                BranchSlot::Base => self.base_branch = Some(name),
                BranchSlot::Review => self.review_branch = Some(name),
                BranchSlot::Field(field) => self.set(field, name),
            }
        }
        self.branch_menu = None;
    }

    pub fn branch_menu(&self, slot: BranchSlot) -> bool {
        self.branch_menu == Some(slot)
    }

    pub fn set_branch_menu(&mut self, slot: BranchSlot, open: bool) {
        self.branch_menu = open.then_some(slot);
    }

    pub fn account(&self) -> Option<&AccountId> {
        self.account.as_ref()
    }

    pub fn pick_account(&mut self, account: Option<AccountId>) {
        self.account = account;
        self.account_menu = false;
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
                self.review_branch.clone().map(|name| ReviewTarget::Branch { name })
            }
            TaskKind::Reviewer(ReviewTargetKind::CommitRange) => Some(ReviewTarget::CommitRange {
                base_oid: self.trimmed(TaskField::ReviewBase),
                head_oid: self.trimmed(TaskField::ReviewHead),
            }),
            TaskKind::Feature => None,
        }
    }

    fn lacks_target(&self) -> bool {
        match (self.kind, self.review_target()) {
            (TaskKind::Feature, _) => false,
            (_, Some(ReviewTarget::CommitRange { base_oid, head_oid })) => {
                base_oid.is_empty() || head_oid.is_empty()
            }
            (_, Some(target)) => target.validate().is_err(),
            (_, None) => true,
        }
    }

    pub fn blocker(&self) -> Option<::texts::Text> {
        if self.text(TaskField::Title).trim().is_empty() {
            Some(copy::AGENT_TASK_NEEDS_TITLE)
        } else if self.describing() {
            Some(copy::AGENT_TASK_LOADING_DESCRIPTION)
        } else if !self.from_ticket && self.text(TaskField::Instructions).trim().is_empty() {
            Some(copy::AGENT_TASK_NEEDS_INSTRUCTIONS)
        } else if self.lacks_target() || self.flow.is_some() && self.base_branch.is_none() {
            Some(copy::AGENT_TASK_NEEDS_TARGET)
        } else {
            None
        }
    }

    pub fn submission(&self) -> Option<TaskSubmission> {
        let mut instructions = self.trimmed(TaskField::Instructions);
        if instructions.is_empty() {
            instructions = self.trimmed(TaskField::Title);
        }
        if self.from_ticket && self.flow.is_none() {
            instructions = ticket_task(&instructions);
        }
        self.can_start().then(|| TaskSubmission {
            title: self.trimmed(TaskField::Title),
            instructions,
            review: self.review_target(),
            base_branch: self.base_branch.clone(),
            account: self.account.clone(),
            flow: self.flow.clone(),
        })
    }
}

#[derive(Debug, Default)]
pub struct TaskDrafts {
    kept: HashMap<PathBuf, AgentTaskDraft>,
}

impl TaskDrafts {
    pub fn holds_text(&self) -> bool {
        !self.kept.is_empty()
    }

    pub fn keep(&mut self, repository: Option<&Path>, draft: Option<AgentTaskDraft>) {
        if let (Some(repository), Some(mut draft)) = (repository, draft)
            && !draft.pending
            && !draft.from_ticket
            && draft.written()
        {
            draft.branch_menu = None;
            draft.account_menu = false;
            self.kept.insert(repository.to_path_buf(), draft);
        }
    }

    pub fn resume(&mut self, repository: Option<&Path>) -> Option<AgentTaskDraft> {
        let kept = repository.and_then(|repository| self.kept.remove(repository));
        kept.or(Some(AgentTaskDraft::default()))
    }
}
