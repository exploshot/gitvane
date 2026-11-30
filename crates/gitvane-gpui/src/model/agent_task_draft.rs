use crate::copy;
use workspace_runtime::agent_author::MAX_AUTHOR_TITLE_BYTES;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskField {
    Title,
    Instructions,
}

#[derive(Debug, Clone, Copy)]
pub struct TaskKindOption {
    pub slug: &'static str,
    pub label: &'static str,
    pub detail: &'static str,
    pub enabled: bool,
}

pub const TASK_KINDS: [TaskKindOption; 3] = [
    TaskKindOption {
        slug: "feature",
        label: copy::AGENT_TASK_KIND_FEATURE,
        detail: copy::AGENT_TASK_KIND_FEATURE_DETAIL,
        enabled: true,
    },
    TaskKindOption {
        slug: "reviewer",
        label: copy::AGENT_RUN_KIND_REVIEWER,
        detail: copy::AGENT_TASK_KIND_REVIEWER_UNAVAILABLE,
        enabled: false,
    },
    TaskKindOption {
        slug: "conflict",
        label: copy::AGENT_RUN_KIND_CONFLICT,
        detail: copy::AGENT_TASK_KIND_CONFLICT_UNAVAILABLE,
        enabled: false,
    },
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTaskDraft {
    title: String,
    instructions: String,
    rerun: bool,
    pending: bool,
}

impl AgentTaskDraft {
    pub fn blank() -> Self {
        Self { title: String::new(), instructions: String::new(), rerun: false, pending: false }
    }

    pub fn rerun(title: String) -> Self {
        Self { title, instructions: String::new(), rerun: true, pending: false }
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
        }
    }

    pub fn set(&mut self, field: TaskField, text: String) {
        match field {
            TaskField::Title if text.len() <= MAX_AUTHOR_TITLE_BYTES => self.title = text,
            TaskField::Title => {}
            TaskField::Instructions => self.instructions = text,
        }
    }

    pub fn blocker(&self) -> Option<&'static str> {
        if self.title.trim().is_empty() {
            Some(copy::AGENT_TASK_NEEDS_TITLE)
        } else if self.instructions.trim().is_empty() {
            Some(copy::AGENT_TASK_NEEDS_INSTRUCTIONS)
        } else {
            None
        }
    }

    pub fn submission(&self) -> Option<(String, String)> {
        self.can_start()
            .then(|| (self.title.trim().to_owned(), self.instructions.trim().to_owned()))
    }
}
