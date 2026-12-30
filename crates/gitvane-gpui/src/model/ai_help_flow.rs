use shared_errors::{AiHelpRefusal, Error, Result};
use shared_types::ai_help::AiHelpConsentState;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AskRun(u64);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AskPhase {
    #[default]
    Idle,
    Preparing,
    Confirming,
    Running,
}

#[derive(Debug, PartialEq, Eq)]
pub enum AskStep {
    Stale,
    Confirm,
    Send,
}

#[derive(Debug, Clone, Copy)]
pub enum ConsentAnswer {
    Allow,
    NotNow,
}

pub enum AskDecision {
    Confirm,
    Send,
}

pub fn decide_step(consent: AiHelpConsentState, size_must_be_shown: bool) -> AskDecision {
    if size_must_be_shown || matches!(consent, AiHelpConsentState::NeedsConsent) {
        AskDecision::Confirm
    } else {
        AskDecision::Send
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct AskFlow {
    run: AskRun,
    phase: AskPhase,
}

impl AskFlow {
    pub fn phase(&self) -> AskPhase {
        self.phase
    }

    pub fn current_run(&self) -> AskRun {
        self.run
    }

    pub fn at(&self, run: AskRun, phase: AskPhase) -> bool {
        self.run == run && self.phase == phase
    }

    pub fn start(&mut self) -> AskRun {
        self.run.0 += 1;
        self.phase = AskPhase::Preparing;
        self.run
    }

    pub fn stale_or_declined(
        &self,
        run: AskRun,
        consent: AiHelpConsentState,
    ) -> Result<Option<AskStep>> {
        if !self.at(run, AskPhase::Preparing) {
            return Ok(Some(AskStep::Stale));
        }
        if matches!(consent, AiHelpConsentState::Declined) {
            return Err(Error::AiHelp { reason: AiHelpRefusal::ConsentDeclined });
        }
        Ok(None)
    }

    pub fn apply_decision(&mut self, decision: AskDecision) -> AskStep {
        match decision {
            AskDecision::Confirm => {
                self.phase = AskPhase::Confirming;
                AskStep::Confirm
            }
            AskDecision::Send => {
                self.phase = AskPhase::Running;
                AskStep::Send
            }
        }
    }

    pub fn begin_send(&mut self, run: AskRun) -> bool {
        if !self.at(run, AskPhase::Confirming) {
            return false;
        }
        self.phase = AskPhase::Running;
        true
    }

    pub fn cancel(&mut self) {
        self.phase = AskPhase::Idle;
    }

    pub fn fail(&mut self, run: AskRun) -> bool {
        let current = self.run == run && self.phase != AskPhase::Idle;
        if current {
            self.phase = AskPhase::Idle;
        }
        current
    }
}
