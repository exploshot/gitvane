use gitvane_core::explain::ExplainBasis;
use shared_errors::{AiHelpRefusal, Error, ExplainRefusal, Result};
use shared_types::ai_help::AiHelpConsentState;
use shared_types::explain::{ExplainSpan, StoredExplainAnswer};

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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ExplainPhase {
    #[default]
    Idle,
    Preparing,
    Confirming,
    Running,
    Answered,
    Failed,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExplainRun(u64);

#[derive(Debug, PartialEq, Eq)]
pub enum ExplainStep {
    Stale,
    Confirm,
    Send,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ExplainOutcome {
    Stale,
    Answered,
}

#[derive(Debug, Default)]
pub struct ExplainModel {
    run: ExplainRun,
    phase: ExplainPhase,
    target: Option<ExplainTarget>,
    basis: Option<ExplainBasis>,
    answer: Option<StoredExplainAnswer>,
    error: Option<String>,
}

impl ExplainModel {
    pub fn phase(&self) -> ExplainPhase {
        self.phase
    }

    pub fn is_open(&self) -> bool {
        self.phase != ExplainPhase::Idle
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

    fn at(&self, run: ExplainRun, phase: ExplainPhase) -> bool {
        self.run == run && self.phase == phase
    }

    pub fn start(&mut self, target: ExplainTarget) -> ExplainRun {
        self.run.0 += 1;
        self.phase = ExplainPhase::Preparing;
        self.target = Some(target);
        self.basis = None;
        self.answer = None;
        self.error = None;
        self.run
    }

    pub fn show_cached(&mut self, run: ExplainRun, answer: StoredExplainAnswer) -> ExplainOutcome {
        if !self.at(run, ExplainPhase::Preparing) {
            return ExplainOutcome::Stale;
        }
        self.phase = ExplainPhase::Answered;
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
        if !self.at(run, ExplainPhase::Preparing) {
            return Ok(ExplainStep::Stale);
        }
        if matches!(consent, AiHelpConsentState::Declined) {
            return Err(Error::AiHelp { reason: AiHelpRefusal::ConsentDeclined });
        }
        self.basis = Some(basis);
        if size_must_be_shown || matches!(consent, AiHelpConsentState::NeedsConsent) {
            self.phase = ExplainPhase::Confirming;
            return Ok(ExplainStep::Confirm);
        }
        self.phase = ExplainPhase::Running;
        Ok(ExplainStep::Send)
    }

    fn require_unmoved(&self, now: Result<ExplainBasis>) -> Result<()> {
        if self.basis != Some(now?) {
            return Err(Error::Explain { reason: ExplainRefusal::SelectionChanged });
        }
        Ok(())
    }

    pub fn begin_send(&mut self, run: ExplainRun) -> bool {
        if !self.at(run, ExplainPhase::Confirming) {
            return false;
        }
        self.phase = ExplainPhase::Running;
        true
    }

    pub fn confirm_unmoved(
        &mut self,
        run: ExplainRun,
        now: Result<ExplainBasis>,
    ) -> Result<ExplainStep> {
        if !self.at(run, ExplainPhase::Running) {
            return Ok(ExplainStep::Stale);
        }
        self.require_unmoved(now)?;
        Ok(ExplainStep::Send)
    }

    pub fn cancel(&mut self) {
        self.phase = ExplainPhase::Idle;
        self.target = None;
        self.basis = None;
        self.answer = None;
        self.error = None;
    }

    pub fn fail(&mut self, run: ExplainRun, message: String) -> bool {
        let current = self.run == run && self.is_open();
        if current {
            self.phase = ExplainPhase::Failed;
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
        if !self.at(run, ExplainPhase::Running) {
            return Ok(ExplainOutcome::Stale);
        }
        self.require_unmoved(now)?;
        self.phase = ExplainPhase::Answered;
        self.answer = Some(answer);
        Ok(ExplainOutcome::Answered)
    }

    pub fn current_run(&self) -> ExplainRun {
        self.run
    }
}

pub fn explain_span_sha<'a>(span: &'a ExplainSpan, target: &'a ExplainTarget) -> Option<&'a str> {
    match span {
        ExplainSpan::Commit(sha) => Some(sha.as_str()),
        ExplainSpan::Path(_) => Some(target.primary_sha()),
        ExplainSpan::Text(_) => None,
    }
}
