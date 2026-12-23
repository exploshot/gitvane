use std::path::PathBuf;

use shared_errors::{AgentRunError, Error};
use shared_types::AgentRunId;

use super::agent_task_draft::TaskSubmission;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingAgentStart {
    Submit { path: PathBuf, submission: TaskSubmission },
    Rerun { run_id: AgentRunId },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentStartQuestion {
    Choice,
    Fork { head_commit: String },
}

fn question_for(error: &Error) -> Option<AgentStartQuestion> {
    match error {
        Error::AgentRun { reason: AgentRunError::ChoiceRequired { .. } } => {
            Some(AgentStartQuestion::Choice)
        }
        Error::AgentRun { reason: AgentRunError::ForkConfirmationRequired { head_commit, .. } } => {
            Some(AgentStartQuestion::Fork { head_commit: head_commit.clone() })
        }
        _ => None,
    }
}

#[derive(Debug, Default)]
pub struct AgentStartQuestionModel {
    pending: Option<(PendingAgentStart, AgentStartQuestion)>,
}

impl AgentStartQuestionModel {
    pub fn offer(&mut self, start: PendingAgentStart, error: &Error) -> bool {
        match question_for(error) {
            Some(question) => {
                self.pending = Some((start, question));
                true
            }
            None => false,
        }
    }

    pub fn question(&self) -> Option<&AgentStartQuestion> {
        self.pending.as_ref().map(|(_, question)| question)
    }

    pub fn cancel(&mut self) {
        self.pending = None;
    }

    pub fn take_retry(&mut self) -> Option<PendingAgentStart> {
        self.pending.take().map(|(start, _)| start)
    }
}
