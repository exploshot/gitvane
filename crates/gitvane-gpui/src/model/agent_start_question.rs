use std::path::{Path, PathBuf};

use shared_errors::{AgentRunError, Error};
use shared_types::AgentRunId;
use shared_types::account_registry::AccountId;

use super::agent_task_draft::TaskSubmission;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingAgentStart {
    Submit { path: PathBuf, submission: TaskSubmission },
    Rerun { path: PathBuf, run_id: AgentRunId },
    Inspect { path: PathBuf },
}

impl PendingAgentStart {
    pub fn path(&self) -> &Path {
        match self {
            Self::Submit { path, .. } | Self::Rerun { path, .. } | Self::Inspect { path } => path,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountPreferenceQuestion {
    pub key_accounts: Vec<AccountId>,
    pub has_subscription: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentStartQuestion {
    Choice,
    Fork { head_commit: String },
    AccountPreference(AccountPreferenceQuestion),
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
    last_answered: Option<(PathBuf, AgentStartQuestion)>,
}

impl AgentStartQuestionModel {
    pub fn offer(&mut self, start: PendingAgentStart, error: &Error) -> bool {
        let Some(question) = question_for(error) else {
            return false;
        };
        if self
            .last_answered
            .as_ref()
            .is_some_and(|(path, answered)| path.as_path() == start.path() && answered == &question)
        {
            self.last_answered = None;
            return false;
        }
        self.pending = Some((start, question));
        true
    }

    pub fn open_choice(&mut self, path: PathBuf) {
        self.pending = Some((PendingAgentStart::Inspect { path }, AgentStartQuestion::Choice));
    }

    pub fn open_account_preference(
        &mut self,
        path: PathBuf,
        submission: TaskSubmission,
        question: AccountPreferenceQuestion,
    ) {
        self.pending = Some((
            PendingAgentStart::Submit { path, submission },
            AgentStartQuestion::AccountPreference(question),
        ));
    }

    pub fn question(&self) -> Option<&AgentStartQuestion> {
        self.pending.as_ref().map(|(_, question)| question)
    }

    pub fn pending_path(&self) -> Option<&Path> {
        self.pending.as_ref().map(|(start, _)| start.path())
    }

    pub fn cancel(&mut self) {
        *self = Self::default();
    }

    pub fn take_retry(&mut self) -> Option<PendingAgentStart> {
        let (start, question) = self.pending.take()?;
        self.last_answered = Some((start.path().to_path_buf(), question));
        Some(start)
    }
}
