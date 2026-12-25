use gitvane_core::ai_help::AiHelpRequestDetails;
use gitvane_core::commit_suggestion::CommitSuggestionBasis;
use shared_errors::{CommitSuggestionRefusal, Error, Result};
use shared_types::ai_help::{AiHelpConsentState, OmittedMaterial, ShortenedMaterial};
use shared_types::commit_suggestion::{
    CommitSuggestionHint, CommitSuggestionHintKind, SuggestedCommitMessage,
};

use super::ai_help_flow::{AskFlow, AskPhase, AskStep, decide_step};
use super::composer::ComposerSnapshot;

pub type CommitSuggestionPhase = AskPhase;
pub type CommitSuggestionRun = super::ai_help_flow::AskRun;
pub type CommitSuggestionStep = AskStep;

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
    flow: AskFlow,
    basis: Option<CommitSuggestionBasis>,
    started_with: ComposerSnapshot,
    applied: Option<SuggestedCommitMessage>,
    offer: Option<SuggestedCommitMessage>,
    facts: CommitSuggestionFacts,
    typed: Vec<ComposerSnapshot>,
}

impl CommitSuggestionModel {
    pub fn phase(&self) -> CommitSuggestionPhase {
        self.flow.phase()
    }

    pub fn running(&self) -> bool {
        !matches!(self.flow.phase(), AskPhase::Idle)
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

    fn holds_typed_text(&self, form: &ComposerSnapshot) -> bool {
        !form.is_blank()
            && self.applied.as_ref().is_none_or(|message| *form != ComposerSnapshot::from(message))
    }

    pub fn start(
        &mut self,
        kind: CommitSuggestionHintKind,
        form: ComposerSnapshot,
    ) -> (CommitSuggestionRun, CommitSuggestionHint) {
        let run = self.flow.start();
        self.basis = None;
        self.dismiss_offer();
        let typed_text = self.holds_typed_text(&form).then(|| form.message());
        self.started_with = form;
        (run, CommitSuggestionHint { kind, typed_text, previous: self.applied.clone() })
    }

    pub fn decide(
        &mut self,
        run: CommitSuggestionRun,
        now: Result<CommitSuggestionBasis>,
        consent: AiHelpConsentState,
        size_must_be_shown: bool,
    ) -> Result<CommitSuggestionStep> {
        if let Some(stale) = self.flow.stale_or_declined(run, consent)? {
            return Ok(stale);
        }
        self.basis = Some(now?);
        Ok(self.flow.apply_decision(decide_step(consent, size_must_be_shown)))
    }

    pub fn allow(
        &mut self,
        run: CommitSuggestionRun,
        now: Result<CommitSuggestionBasis>,
    ) -> Result<CommitSuggestionStep> {
        if !self.flow.begin_send(run) {
            return Ok(CommitSuggestionStep::Stale);
        }
        self.require_unmoved(now)?;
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
        self.flow.cancel();
    }

    pub fn fail(&mut self, run: CommitSuggestionRun) -> bool {
        self.flow.fail(run)
    }

    pub fn complete(
        &mut self,
        run: CommitSuggestionRun,
        now: Result<CommitSuggestionBasis>,
        form: ComposerSnapshot,
        (message, facts): (SuggestedCommitMessage, CommitSuggestionFacts),
    ) -> Result<CommitSuggestionOutcome> {
        if !self.flow.at(run, AskPhase::Running) {
            return Ok(CommitSuggestionOutcome::Stale);
        }
        self.require_unmoved(now)?;
        self.flow.cancel();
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
        if !self.flow.at(run, AskPhase::Idle) {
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
        self.flow.current_run()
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
        self.flow.cancel();
        let flow = self.flow;
        *self = Self { flow, ..Self::default() };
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
