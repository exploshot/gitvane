use std::path::{Path, PathBuf};

use shared_errors::{AgentRunError, Error};
use shared_types::account_registry::KeyAccountUse;
use shared_types::flow::FlowPackage;
use shared_types::{AgentRunId, RepositoryAgentChoice};

use super::agent_task_draft::TaskSubmission;
use super::run_account::RunAccount;
use crate::copy;

pub fn account_preference_body(question: &AccountPreferenceQuestion) -> String {
    let prompt = if question.has_subscription {
        copy::ACCOUNT_PREFERENCE_BOTH_BODY
    } else {
        copy::ACCOUNT_PREFERENCE_SOLO_BODY
    };
    let limits = copy::account_run_limits(question.key_accounts.iter());
    format!("{prompt} {limits} {}", copy::ACCOUNT_PREFERENCE_NO_TOTAL_LIMIT)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingAgentStart {
    Submit { path: PathBuf, submission: TaskSubmission },
    Rerun { path: PathBuf, run_id: AgentRunId },
    Inspect { path: PathBuf },
    Flow { path: PathBuf, flow_id: String, version: u32, package: Box<FlowPackage> },
}

impl PendingAgentStart {
    pub fn path(&self) -> &Path {
        match self {
            Self::Submit { path, .. }
            | Self::Rerun { path, .. }
            | Self::Inspect { path }
            | Self::Flow { path, .. } => path,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountPreferenceQuestion {
    pub key_accounts: Vec<RunAccount>,
    pub has_subscription: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentStartQuestion {
    Choice,
    Fork { head_commit: String },
    AccountPreference(AccountPreferenceQuestion),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartAnswer {
    Access(RepositoryAgentChoice),
    Account(KeyAccountUse),
}

pub fn needs_agent_choice(error: &Error) -> bool {
    question_for(error) == Some(AgentStartQuestion::Choice)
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
    picked: Option<StartAnswer>,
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
        self.ask(start, question);
        true
    }

    pub fn open_choice(&mut self, path: PathBuf) {
        self.ask(PendingAgentStart::Inspect { path }, AgentStartQuestion::Choice);
    }

    pub fn open_account_preference(
        &mut self,
        path: PathBuf,
        submission: TaskSubmission,
        question: AccountPreferenceQuestion,
    ) {
        self.ask(
            PendingAgentStart::Submit { path, submission },
            AgentStartQuestion::AccountPreference(question),
        );
    }

    fn ask(&mut self, start: PendingAgentStart, question: AgentStartQuestion) {
        self.pending = Some((start, question));
        self.picked = None;
    }

    pub fn pick(&mut self, answer: StartAnswer) {
        self.picked = Some(answer);
    }

    pub fn picked(&self) -> Option<StartAnswer> {
        self.picked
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
