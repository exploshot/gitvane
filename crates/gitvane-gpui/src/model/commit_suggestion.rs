use gitvane_core::ai_help::AiHelpRequestDetails;
use gitvane_core::commit_suggestion::CommitSuggestionBasis;
use shared_errors::{AiHelpRefusal, CommitSuggestionRefusal, Error, Result};
use shared_types::ai_help::{AiHelpConsentState, OmittedMaterial, ShortenedMaterial};
use shared_types::commit_suggestion::{
    CommitSuggestionHint, CommitSuggestionHintKind, SuggestedCommitMessage,
};

use super::composer::ComposerSnapshot;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CommitSuggestionPhase {
    #[default]
    Idle,
    Preparing,
    Confirming,
    Running,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CommitSuggestionRun(u64);

#[derive(Debug, PartialEq, Eq)]
pub enum CommitSuggestionStep {
    Stale,
    Confirm,
    Send,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CommitSuggestionOutcome {
    Stale,
    Offered,
    Apply(ComposerSnapshot),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommitSuggestionFacts {
    pub cut_off: bool,
    pub omitted: Vec<OmittedMaterial>,
    pub shortened: Vec<ShortenedMaterial>,
}

impl From<&AiHelpRequestDetails> for CommitSuggestionFacts {
    fn from(details: &AiHelpRequestDetails) -> Self {
        Self {
            cut_off: false,
            omitted: details.omitted.clone(),
            shortened: details.shortened.clone(),
        }
    }
}

#[derive(Debug, Default)]
pub struct CommitSuggestionModel {
    run: CommitSuggestionRun,
    phase: CommitSuggestionPhase,
    basis: Option<CommitSuggestionBasis>,
    started_with: ComposerSnapshot,
    applied: Option<SuggestedCommitMessage>,
    offer: Option<SuggestedCommitMessage>,
    facts: CommitSuggestionFacts,
    typed: Vec<ComposerSnapshot>,
}

impl CommitSuggestionModel {
    pub fn phase(&self) -> CommitSuggestionPhase {
        self.phase
    }

    pub fn running(&self) -> bool {
        !matches!(self.phase, CommitSuggestionPhase::Idle)
    }

    pub fn can_bring_back(&self) -> bool {
        !self.typed.is_empty()
    }

    pub fn applied(&self) -> Option<&SuggestedCommitMessage> {
        self.applied.as_ref()
    }

    pub fn pending_offer(&self) -> Option<&SuggestedCommitMessage> {
        self.offer.as_ref()
    }

    pub fn facts(&self) -> &CommitSuggestionFacts {
        &self.facts
    }

    fn at(&self, run: CommitSuggestionRun, phase: CommitSuggestionPhase) -> bool {
        self.run == run && self.phase == phase
    }

    fn holds_typed_text(&self, form: &ComposerSnapshot) -> bool {
        !form.is_blank()
            && self.applied.as_ref().is_none_or(|message| *form != ComposerSnapshot::from(message))
    }

    pub fn start(
        &mut self,
        kind: CommitSuggestionHintKind,
        form: ComposerSnapshot,
    ) -> (CommitSuggestionRun, CommitSuggestionHint) {
        self.run.0 += 1;
        self.phase = CommitSuggestionPhase::Preparing;
        self.basis = None;
        self.dismiss_offer();
        let typed_text = self.holds_typed_text(&form).then(|| form.message());
        self.started_with = form;
        (self.run, CommitSuggestionHint { kind, typed_text, previous: self.applied.clone() })
    }

    pub fn decide(
        &mut self,
        run: CommitSuggestionRun,
        now: Result<CommitSuggestionBasis>,
        consent: AiHelpConsentState,
        size_must_be_shown: bool,
    ) -> Result<CommitSuggestionStep> {
        if !self.at(run, CommitSuggestionPhase::Preparing) {
            return Ok(CommitSuggestionStep::Stale);
        }
        if matches!(consent, AiHelpConsentState::Declined) {
            return Err(Error::AiHelp { reason: AiHelpRefusal::ConsentDeclined });
        }
        self.basis = Some(now?);
        if size_must_be_shown || matches!(consent, AiHelpConsentState::NeedsConsent) {
            self.phase = CommitSuggestionPhase::Confirming;
            return Ok(CommitSuggestionStep::Confirm);
        }
        self.phase = CommitSuggestionPhase::Running;
        Ok(CommitSuggestionStep::Send)
    }

    pub fn allow(
        &mut self,
        run: CommitSuggestionRun,
        now: Result<CommitSuggestionBasis>,
    ) -> Result<CommitSuggestionStep> {
        if !self.at(run, CommitSuggestionPhase::Confirming) {
            return Ok(CommitSuggestionStep::Stale);
        }
        self.require_unmoved(now)?;
        self.phase = CommitSuggestionPhase::Running;
        Ok(CommitSuggestionStep::Send)
    }

    fn require_unmoved(&self, now: Result<CommitSuggestionBasis>) -> Result<()> {
        if self.basis != Some(now?) {
            return Err(Error::CommitSuggestion {
                reason: CommitSuggestionRefusal::StagedChangeMoved,
            });
        }
        Ok(())
    }

    pub fn cancel(&mut self) {
        self.phase = CommitSuggestionPhase::Idle;
    }

    pub fn fail(&mut self, run: CommitSuggestionRun) -> bool {
        let current = self.run == run && self.running();
        if current {
            self.cancel();
        }
        current
    }

    pub fn complete(
        &mut self,
        run: CommitSuggestionRun,
        now: Result<CommitSuggestionBasis>,
        form: ComposerSnapshot,
        (message, facts): (SuggestedCommitMessage, CommitSuggestionFacts),
    ) -> Result<CommitSuggestionOutcome> {
        if !self.at(run, CommitSuggestionPhase::Running) {
            return Ok(CommitSuggestionOutcome::Stale);
        }
        self.require_unmoved(now)?;
        self.phase = CommitSuggestionPhase::Idle;
        self.facts = facts;
        if form != self.started_with {
            self.offer = Some(message);
            return Ok(CommitSuggestionOutcome::Offered);
        }
        Ok(CommitSuggestionOutcome::Apply(self.replace(form, message)))
    }

    fn replace(
        &mut self,
        form: ComposerSnapshot,
        message: SuggestedCommitMessage,
    ) -> ComposerSnapshot {
        if self.holds_typed_text(&form) {
            self.typed.push(form);
        }
        let shown = ComposerSnapshot::from(&message);
        self.applied = Some(message);
        shown
    }

    pub fn accept_offer(
        &mut self,
        run: CommitSuggestionRun,
        now: Result<CommitSuggestionBasis>,
        form: ComposerSnapshot,
    ) -> Result<CommitSuggestionOutcome> {
        if !self.at(run, CommitSuggestionPhase::Idle) {
            return Ok(CommitSuggestionOutcome::Stale);
        }
        self.require_unmoved(now)?;
        let Some(message) = self.offer.take() else {
            return Ok(CommitSuggestionOutcome::Stale);
        };
        Ok(CommitSuggestionOutcome::Apply(self.replace(form, message)))
    }

    pub fn dismiss_offer(&mut self) {
        self.offer = None;
        self.facts = CommitSuggestionFacts::default();
    }

    pub fn current_run(&self) -> CommitSuggestionRun {
        self.run
    }

    pub fn bring_back(&mut self, form: ComposerSnapshot) -> Option<ComposerSnapshot> {
        let typed = self.typed.pop()?;
        if self.holds_typed_text(&form) && form != typed {
            self.typed.insert(0, form);
        }
        self.applied = None;
        self.dismiss_offer();
        Some(typed)
    }

    pub fn committed(&mut self) {
        *self = Self { run: self.run, ..Self::default() };
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitSuggestionAvailability {
    Available,
    Off,
    Remote,
    OperationInProgress,
    NothingStaged,
}

pub fn commit_suggestion_availability(
    remote: bool,
    operation_in_progress: bool,
    ai_help_off: bool,
    nothing_staged: bool,
) -> CommitSuggestionAvailability {
    if remote {
        CommitSuggestionAvailability::Remote
    } else if operation_in_progress {
        CommitSuggestionAvailability::OperationInProgress
    } else if ai_help_off {
        CommitSuggestionAvailability::Off
    } else if nothing_staged {
        CommitSuggestionAvailability::NothingStaged
    } else {
        CommitSuggestionAvailability::Available
    }
}
