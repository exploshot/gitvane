use crate::copy;
use shared_types::review_target::ReviewTarget;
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
pub enum TaskKind {
    Feature,
    Reviewer,
    Conflict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewTargetKind {
    Branch,
    CommitRange,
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
        kind: TaskKind::Reviewer,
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTaskDraft {
    title: String,
    instructions: String,
    kind: TaskKind,
    review_target_kind: ReviewTargetKind,
    branch: String,
    base: String,
    head: String,
    rerun: bool,
    pending: bool,
}

impl AgentTaskDraft {
    pub fn blank() -> Self {
        Self::new(String::new(), false)
    }

    pub fn rerun(title: String) -> Self {
        Self::new(title, true)
    }

    fn new(title: String, rerun: bool) -> Self {
        Self {
            title,
            instructions: String::new(),
            kind: TaskKind::Feature,
            review_target_kind: ReviewTargetKind::Branch,
            branch: String::new(),
            base: String::new(),
            head: String::new(),
            rerun,
            pending: false,
        }
    }

    pub fn kind(&self) -> TaskKind {
        self.kind
    }

    pub fn set_kind(&mut self, kind: TaskKind) {
        if TASK_KINDS.iter().any(|option| option.kind == kind && option.enabled) {
            self.kind = kind;
        }
    }

    pub fn review_target_kind(&self) -> ReviewTargetKind {
        self.review_target_kind
    }

    pub fn set_review_target_kind(&mut self, mode: ReviewTargetKind) {
        self.review_target_kind = mode;
    }

    pub fn set_pending(&mut self, pending: bool) {
        self.pending = pending;
    }

    pub fn can_start(&self) -> bool {
        !self.pending && self.blocker().is_none()
    }

    pub fn is_rerun(&self) -> bool {
        self.rerun
    }

    pub fn text(&self, field: TaskField) -> &str {
        match field {
            TaskField::Title => &self.title,
            TaskField::Instructions => &self.instructions,
            TaskField::ReviewBranch => &self.branch,
            TaskField::ReviewBase => &self.base,
            TaskField::ReviewHead => &self.head,
        }
    }

    pub fn set(&mut self, field: TaskField, text: String) {
        match field {
            TaskField::Title if text.len() <= MAX_AUTHOR_TITLE_BYTES => self.title = text,
            TaskField::Title => {}
            TaskField::Instructions => self.instructions = text,
            TaskField::ReviewBranch => self.branch = text,
            TaskField::ReviewBase => self.base = text,
            TaskField::ReviewHead => self.head = text,
        }
    }

    fn review_target(&self) -> Option<ReviewTarget> {
        match (self.kind, self.review_target_kind) {
            (TaskKind::Reviewer, ReviewTargetKind::Branch) => {
                Some(ReviewTarget::Branch { name: self.branch.trim().to_owned() })
            }
            (TaskKind::Reviewer, ReviewTargetKind::CommitRange) => {
                Some(ReviewTarget::CommitRange {
                    base_oid: self.base.trim().to_owned(),
                    head_oid: self.head.trim().to_owned(),
                })
            }
            _ => None,
        }
    }

    pub fn blocker(&self) -> Option<&'static str> {
        if self.title.trim().is_empty() {
            Some(copy::AGENT_TASK_NEEDS_TITLE)
        } else if self.instructions.trim().is_empty() {
            Some(copy::AGENT_TASK_NEEDS_INSTRUCTIONS)
        } else if self.review_target().is_some_and(|target| target.validate().is_err()) {
            Some(copy::AGENT_TASK_NEEDS_TARGET)
        } else {
            None
        }
    }

    pub fn submission(&self) -> Option<TaskSubmission> {
        self.can_start().then(|| TaskSubmission {
            title: self.title.trim().to_owned(),
            instructions: self.instructions.trim().to_owned(),
            review: self.review_target(),
        })
    }
}
