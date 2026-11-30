use crate::copy;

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
    pub unavailable: Option<&'static str>,
}

pub const TASK_KINDS: [TaskKindOption; 3] = [
    TaskKindOption {
        slug: "feature",
        label: copy::AGENT_TASK_KIND_FEATURE,
        detail: copy::AGENT_TASK_KIND_FEATURE_DETAIL,
        unavailable: None,
    },
    TaskKindOption {
        slug: "reviewer",
        label: copy::AGENT_TASK_KIND_REVIEWER,
        detail: copy::AGENT_TASK_KIND_REVIEWER_UNAVAILABLE,
        unavailable: Some(copy::AGENT_TASK_KIND_REVIEWER_UNAVAILABLE),
    },
    TaskKindOption {
        slug: "conflict",
        label: copy::AGENT_TASK_KIND_CONFLICT,
        detail: copy::AGENT_TASK_KIND_CONFLICT_UNAVAILABLE,
        unavailable: Some(copy::AGENT_TASK_KIND_CONFLICT_UNAVAILABLE),
    },
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTaskSubmission {
    pub title: String,
    pub instructions: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTaskDraft {
    title: String,
    instructions: String,
    rerun: bool,
}

impl AgentTaskDraft {
    pub fn blank() -> Self {
        Self { title: String::new(), instructions: String::new(), rerun: false }
    }

    pub fn rerun(title: String) -> Self {
        Self { title, instructions: String::new(), rerun: true }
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
            TaskField::Title => self.title = text,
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

    pub fn submission(&self) -> Option<AgentTaskSubmission> {
        self.blocker().is_none().then(|| AgentTaskSubmission {
            title: self.title.trim().to_owned(),
            instructions: self.instructions.trim().to_owned(),
        })
    }
}
