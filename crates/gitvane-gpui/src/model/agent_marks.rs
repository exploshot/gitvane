use std::collections::HashMap;

use chrono::Local;
use gpui::SharedString;
use shared_types::AgentCli;
use shared_types::agent_runtime::{AgentRunId, RunKind};
use workspace_runtime::agent_commit_marks::{AgentCommitMark, AgentCommitMarks};

use super::agent_runs::named_run_title;
use super::times::day_label;
use crate::copy;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentMarkView {
    pub run: AgentRunId,
    pub hint: SharedString,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkPlan {
    Idle,
    Load,
    Cleared,
}

#[derive(Default)]
pub struct AgentMarks {
    enabled: bool,
    loaded_for: Option<String>,
    marks: HashMap<String, AgentMarkView>,
}

impl AgentMarks {
    pub fn plan(&mut self, enabled: bool, snapshot: Option<&str>) -> MarkPlan {
        if !enabled {
            return match std::mem::take(self).enabled {
                true => MarkPlan::Cleared,
                false => MarkPlan::Idle,
            };
        }
        self.enabled = true;
        match snapshot {
            Some(snapshot) if self.loaded_for.as_deref() != Some(snapshot) => {
                self.loaded_for = Some(snapshot.to_owned());
                MarkPlan::Load
            }
            _ => MarkPlan::Idle,
        }
    }

    pub fn apply(&mut self, marks: AgentCommitMarks) {
        if self.enabled {
            self.marks = marks.into_iter().map(|(sha, mark)| (sha, mark_view(&mark))).collect();
        }
    }

    pub fn mark(&self, sha: &str) -> Option<&AgentMarkView> {
        self.marks.get(sha)
    }

    pub fn slot(&self, sha: &str) -> Option<Option<&AgentMarkView>> {
        self.enabled.then(|| self.mark(sha))
    }
}

fn program_name(cli: Option<AgentCli>) -> &'static str {
    match cli {
        Some(AgentCli::Codex) => copy::MODEL_CODEX_NAME,
        Some(AgentCli::ClaudeCode) => copy::MODEL_CLAUDE_NAME,
        Some(AgentCli::Antigravity) => copy::MODEL_ANTIGRAVITY_NAME,
        None => copy::AGENT_MARK_PROGRAM_UNKNOWN,
    }
}

fn mark_view(mark: &AgentCommitMark) -> AgentMarkView {
    let name = named_run_title(mark.run_name.as_deref(), RunKind::Author, mark.run_id);
    let day = day_label(mark.delivered_at_ms, &Local);
    let hint = if mark.changed {
        copy::agent_mark_changed(&name, day.as_deref())
    } else {
        copy::agent_mark_written(program_name(mark.cli), &name, day.as_deref())
    };
    AgentMarkView { run: mark.run_id, hint: hint.into() }
}
