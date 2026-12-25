use gitvane_core::explain::ExplainBasis;
use shared_errors::{Error, ExplainRefusal, Result};
use shared_types::ai_help::AiHelpConsentState;
use shared_types::explain::{ExplainSpan, StoredExplainAnswer};

use super::ai_help_flow::{AskFlow, AskPhase, decide_step};

pub type ExplainRun = super::ai_help_flow::AskRun;
pub type ExplainStep = super::ai_help_flow::AskStep;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExplainTarget {
    Commit(String),
    Range { old: String, new: String },
    File { sha: String, path: String },
}

impl ExplainTarget {
    pub fn revision(&self) -> String {
        match self {
            Self::Commit(sha) | Self::File { sha, .. } => sha.clone(),
            Self::Range { old, new } => format!("{old}..{new}"),
        }
    }

    pub fn path(&self) -> Option<&str> {
        match self {
            Self::File { path, .. } => Some(path.as_str()),
            Self::Commit(_) | Self::Range { .. } => None,
        }
    }

    pub fn primary_sha(&self) -> &str {
        match self {
            Self::Commit(sha) | Self::File { sha, .. } => sha,
            Self::Range { new, .. } => new,
        }
    }

    pub fn include_oldest(&self) -> bool {
        matches!(self, Self::Range { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExplainPhase {
    Idle,
    Preparing,
    Confirming,
    Running,
    Answered,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExplainTerminal {
    Answered,
    Failed,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ExplainOutcome {
    Stale,
    Answered,
}

#[derive(Debug, Default)]
pub struct ExplainModel {
    flow: AskFlow,
    terminal: Option<ExplainTerminal>,
    target: Option<ExplainTarget>,
    basis: Option<ExplainBasis>,
    answer: Option<StoredExplainAnswer>,
    error: Option<String>,
}

impl ExplainModel {
    pub fn phase(&self) -> ExplainPhase {
        match self.terminal {
            Some(ExplainTerminal::Answered) => ExplainPhase::Answered,
            Some(ExplainTerminal::Failed) => ExplainPhase::Failed,
            None => match self.flow.phase() {
                AskPhase::Idle => ExplainPhase::Idle,
                AskPhase::Preparing => ExplainPhase::Preparing,
                AskPhase::Confirming => ExplainPhase::Confirming,
                AskPhase::Running => ExplainPhase::Running,
            },
        }
    }

    pub fn busy(&self) -> bool {
        self.terminal.is_none() && self.flow.phase() != AskPhase::Idle
    }

    pub fn target(&self) -> Option<&ExplainTarget> {
        self.target.as_ref()
    }

    pub fn answer(&self) -> Option<&StoredExplainAnswer> {
        self.answer.as_ref()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn start(&mut self, target: ExplainTarget) -> ExplainRun {
        let run = self.flow.start();
        self.terminal = None;
        self.target = Some(target);
        self.basis = None;
        self.answer = None;
        self.error = None;
        run
    }

    pub fn show_cached(&mut self, run: ExplainRun, answer: StoredExplainAnswer) -> ExplainOutcome {
        if !self.flow.at(run, AskPhase::Preparing) {
            return ExplainOutcome::Stale;
        }
        self.terminal = Some(ExplainTerminal::Answered);
        self.answer = Some(answer);
        ExplainOutcome::Answered
    }

    pub fn decide(
        &mut self,
        run: ExplainRun,
        basis: ExplainBasis,
        consent: AiHelpConsentState,
        size_must_be_shown: bool,
    ) -> Result<ExplainStep> {
        if let Some(stale) = self.flow.stale_or_declined(run, consent)? {
            return Ok(stale);
        }
        self.basis = Some(basis);
        Ok(self.flow.apply_decision(decide_step(consent, size_must_be_shown)))
    }

    fn require_unmoved(&self, now: Result<ExplainBasis>) -> Result<()> {
        let now = now?;
        let unmoved = self.basis.as_ref().is_some_and(|basis| {
            basis.repository_identity == now.repository_identity
                && basis.scope == now.scope
                && basis.path == now.path
                && basis.merge == now.merge
                && basis.commit_count == now.commit_count
                && basis.truncated == now.truncated
        });
        if !unmoved {
            return Err(Error::Explain { reason: ExplainRefusal::SelectionChanged });
        }
        Ok(())
    }

    pub fn begin_send(&mut self, run: ExplainRun) -> bool {
        self.flow.begin_send(run)
    }

    pub fn confirm_unmoved(
        &mut self,
        run: ExplainRun,
        now: Result<ExplainBasis>,
    ) -> Result<ExplainStep> {
        if !self.flow.at(run, AskPhase::Running) {
            return Ok(ExplainStep::Stale);
        }
        self.require_unmoved(now)?;
        Ok(ExplainStep::Send)
    }

    pub fn cancel(&mut self) {
        self.flow.cancel();
        self.terminal = None;
        self.target = None;
        self.basis = None;
        self.answer = None;
        self.error = None;
    }

    pub fn fail(&mut self, run: ExplainRun, message: String) -> bool {
        let current = self.flow.current_run() == run && !matches!(self.phase(), ExplainPhase::Idle);
        if current {
            self.terminal = Some(ExplainTerminal::Failed);
            self.error = Some(message);
        }
        current
    }

    pub fn complete(
        &mut self,
        run: ExplainRun,
        now: Result<ExplainBasis>,
        answer: StoredExplainAnswer,
    ) -> Result<ExplainOutcome> {
        if !self.flow.at(run, AskPhase::Running) {
            return Ok(ExplainOutcome::Stale);
        }
        self.require_unmoved(now)?;
        self.terminal = Some(ExplainTerminal::Answered);
        self.answer = Some(answer);
        Ok(ExplainOutcome::Answered)
    }

    pub fn current_run(&self) -> ExplainRun {
        self.flow.current_run()
    }
}

pub fn explain_span_sha<'a>(span: &'a ExplainSpan, target: &'a ExplainTarget) -> Option<&'a str> {
    match span {
        ExplainSpan::Commit(sha) => Some(sha.as_str()),
        ExplainSpan::Path(_) => Some(target.primary_sha()),
        ExplainSpan::Text(_) => None,
    }
}
