use std::collections::HashMap;

use chrono::Local;
use gpui::SharedString;
use shared_types::AgentCli;
use shared_types::agent_runtime::{AgentRunId, RunKind};
use workspace_runtime::agent_commit_marks::{AgentCommitMark, LoadedCommitMarks};

use super::agent_runs::named_run_title;
use super::times::day_label;
use crate::copy;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentMarkView {
    pub run: AgentRunId,
    pub hint: SharedString,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkLoad {
    pub snapshot: String,
    pub known_clock: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkPlan {
    Idle,
    Load(MarkLoad),
    Cleared,
}

#[derive(Default)]
pub struct AgentMarks {
    enabled: bool,
    snapshot: Option<String>,
    clock: Option<u64>,
    stale: bool,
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
        let Some(snapshot) = snapshot else {
            return MarkPlan::Idle;
        };
        let moved = self.snapshot.as_deref() != Some(snapshot);
        if !std::mem::take(&mut self.stale) && !moved {
            return MarkPlan::Idle;
        }
        if moved {
            self.snapshot = Some(snapshot.to_owned());
            self.clock = None;
        }
        MarkPlan::Load(MarkLoad { snapshot: snapshot.to_owned(), known_clock: self.clock })
    }

    pub fn recheck(&mut self) -> bool {
        self.stale = true;
        self.enabled
    }

    pub fn apply(&mut self, snapshot: &str, loaded: Option<LoadedCommitMarks>) {
        let Some(loaded) = loaded else {
            return;
        };
        let current = self.snapshot.as_deref() == Some(snapshot);
        if current && self.clock <= Some(loaded.clock) {
            self.clock = Some(loaded.clock);
            self.marks =
                loaded.marks.into_iter().map(|(sha, mark)| (sha, mark_view(&mark))).collect();
        }
    }

    pub fn mark(&self, sha: &str) -> Option<&AgentMarkView> {
        self.marks.get(sha)
    }

    pub fn slot(&self, sha: &str) -> Option<Option<&AgentMarkView>> {
        self.enabled.then(|| self.mark(sha))
    }
}

fn program_name(cli: Option<AgentCli>) -> ::texts::Text {
    match cli {
        Some(AgentCli::Codex) => copy::MODEL_CODEX_NAME,
        Some(AgentCli::ClaudeCode) => copy::MODEL_CLAUDE_NAME,
        Some(AgentCli::Antigravity) => copy::MODEL_ANTIGRAVITY_NAME,
        None => copy::AGENT_MARK_PROGRAM_UNKNOWN,
    }
}

fn mark_view(mark: &AgentCommitMark) -> AgentMarkView {
    let name = named_run_title(mark.run_name.as_deref(), RunKind::Author, mark.run_id);
    let day = day_label(mark.written_at_ms, &Local);
    let hint = if mark.changed {
        copy::agent_mark_changed(&name, day.as_deref())
    } else {
        copy::agent_mark_written(program_name(mark.cli).as_str(), &name, day.as_deref())
    };
    AgentMarkView { run: mark.run_id, hint: hint.into() }
}
