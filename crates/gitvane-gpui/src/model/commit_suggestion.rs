use shared_errors::{AiHelpRefusal, Error};
use shared_types::ai_help::AiHelpConsentState;
use shared_types::commit_suggestion::{
    CommitSuggestionHint, CommitSuggestionHintKind, SuggestedCommitMessage,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerSnapshot {
    pub summary: String,
    pub description: String,
}

impl ComposerSnapshot {
    pub fn is_blank(&self) -> bool {
        self.summary.trim().is_empty() && self.description.trim().is_empty()
    }

    fn combined(&self) -> String {
        let summary = self.summary.trim();
        let description = self.description.trim();
        if description.is_empty() {
            summary.to_owned()
        } else {
            format!("{summary}\n\n{description}")
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitSuggestionScope {
    pub repository: String,
    pub branch: Option<String>,
    pub amend: bool,
    pub staged_signature: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitSuggestionPhase {
    Idle,
    Preparing,
    Confirming,
    Running,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedSuggestion {
    pub message: SuggestedCommitMessage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitSuggestionStep {
    Stale,
    Refused(AiHelpRefusal),
    Confirm,
    Send,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitSuggestionOutcome {
    Stale,
    Failed(String),
    Apply(SuggestedCommitMessage),
    Offered(SuggestedCommitMessage),
}

#[derive(Debug, Default)]
pub struct CommitSuggestionModel {
    scope: Option<CommitSuggestionScope>,
    phase: CommitSuggestionPhase,
    applied: Option<AppliedSuggestion>,
    stashed_typed: Option<ComposerSnapshot>,
    pending_offer: Option<SuggestedCommitMessage>,
    diverged: bool,
}

impl Default for CommitSuggestionPhase {
    fn default() -> Self {
        Self::Idle
    }
}

impl CommitSuggestionModel {
    pub fn phase(&self) -> CommitSuggestionPhase {
        self.phase
    }

    pub fn running(&self) -> bool {
        !matches!(self.phase, CommitSuggestionPhase::Idle)
    }

    pub fn awaiting_consent(&self) -> bool {
        matches!(self.phase, CommitSuggestionPhase::Confirming)
    }

    pub fn can_bring_back(&self) -> bool {
        self.stashed_typed.is_some()
    }

    pub fn applied(&self) -> Option<&AppliedSuggestion> {
        self.applied.as_ref()
    }

    pub fn pending_offer(&self) -> Option<&SuggestedCommitMessage> {
        self.pending_offer.as_ref()
    }

    fn to_idle_keep_stash(&mut self) {
        self.phase = CommitSuggestionPhase::Idle;
        self.diverged = false;
    }

    /// Captures the typed hint, moves to `Preparing`, and returns the hint to send.
    /// Resets everything first when `scope` names a different repository or branch
    /// than the one currently tracked, so a result can never land in the wrong form.
    pub fn start(
        &mut self,
        scope: CommitSuggestionScope,
        kind: CommitSuggestionHintKind,
        typed: ComposerSnapshot,
    ) -> CommitSuggestionHint {
        if self.scope.as_ref() != Some(&scope) {
            self.reset();
        }
        self.scope = Some(scope);
        self.phase = CommitSuggestionPhase::Preparing;
        self.diverged = false;
        self.pending_offer = None;
        if matches!(kind, CommitSuggestionHintKind::New)
            && self.applied.is_none()
            && self.stashed_typed.is_none()
            && !typed.is_blank()
        {
            self.stashed_typed = Some(typed.clone());
        }
        let previous = self.applied.as_ref().map(|applied| applied.message.clone());
        let typed_text = matches!(kind, CommitSuggestionHintKind::New)
            .then(|| typed.combined())
            .filter(|text| !text.is_empty());
        CommitSuggestionHint { kind, typed_text, previous }
    }

    /// Decides what to do once a request has been prepared, from the consent
    /// state and whether this request's size must be shown before it is sent.
    pub fn decide(
        &mut self,
        scope: &CommitSuggestionScope,
        consent: AiHelpConsentState,
        size_must_be_shown: bool,
    ) -> CommitSuggestionStep {
        if self.scope.as_ref() != Some(scope)
            || !matches!(self.phase, CommitSuggestionPhase::Preparing)
        {
            return CommitSuggestionStep::Stale;
        }
        match consent {
            AiHelpConsentState::Declined => {
                self.to_idle_keep_stash();
                CommitSuggestionStep::Refused(AiHelpRefusal::ConsentDeclined)
            }
            AiHelpConsentState::NeedsConsent => {
                self.phase = CommitSuggestionPhase::Confirming;
                CommitSuggestionStep::Confirm
            }
            AiHelpConsentState::Granted | AiHelpConsentState::NotRequired => {
                if size_must_be_shown {
                    self.phase = CommitSuggestionPhase::Confirming;
                    CommitSuggestionStep::Confirm
                } else {
                    self.phase = CommitSuggestionPhase::Running;
                    CommitSuggestionStep::Send
                }
            }
        }
    }

    /// Moves from the confirmation step to `Running`; `false` when nothing was
    /// awaiting confirmation (a stale click, already cancelled, or the staged
    /// change, branch or amend state moved on since the modal was shown).
    pub fn confirm_allow(&mut self, scope: &CommitSuggestionScope) -> bool {
        if self.scope.as_ref() != Some(scope)
            || !matches!(self.phase, CommitSuggestionPhase::Confirming)
        {
            return false;
        }
        self.phase = CommitSuggestionPhase::Running;
        true
    }

    pub fn decline(&mut self) {
        if matches!(self.phase, CommitSuggestionPhase::Confirming) {
            self.to_idle_keep_stash();
        }
    }

    pub fn note_typed(&mut self) {
        if matches!(self.phase, CommitSuggestionPhase::Confirming | CommitSuggestionPhase::Running)
        {
            self.diverged = true;
        }
    }

    pub fn cancel(&mut self) {
        if self.running() {
            self.to_idle_keep_stash();
        }
    }

    /// Applies the answer, unless the repository/branch moved on or this run
    /// was already cancelled (both reported as `Stale`, never misapplied).
    pub fn complete(
        &mut self,
        scope: &CommitSuggestionScope,
        outcome: Result<SuggestedCommitMessage, Error>,
    ) -> CommitSuggestionOutcome {
        if self.scope.as_ref() != Some(scope)
            || !matches!(self.phase, CommitSuggestionPhase::Running)
        {
            return CommitSuggestionOutcome::Stale;
        }
        self.phase = CommitSuggestionPhase::Idle;
        match outcome {
            Err(error) => CommitSuggestionOutcome::Failed(error.to_string()),
            Ok(message) => {
                if self.diverged {
                    self.diverged = false;
                    self.pending_offer = Some(message.clone());
                    CommitSuggestionOutcome::Offered(message)
                } else {
                    self.applied = Some(AppliedSuggestion { message: message.clone() });
                    CommitSuggestionOutcome::Apply(message)
                }
            }
        }
    }

    pub fn accept_offer(&mut self) -> Option<SuggestedCommitMessage> {
        let message = self.pending_offer.take()?;
        self.applied = Some(AppliedSuggestion { message: message.clone() });
        Some(message)
    }

    pub fn dismiss_offer(&mut self) {
        self.pending_offer = None;
    }

    pub fn bring_back(&mut self) -> Option<ComposerSnapshot> {
        let typed = self.stashed_typed.take()?;
        self.applied = None;
        self.pending_offer = None;
        Some(typed)
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Clears every trace of a suggestion once the repository or branch no
    /// longer matches the one this model is bound to.
    pub fn repository_changed(&mut self, scope: &CommitSuggestionScope) {
        if self.scope.as_ref() != Some(scope) {
            self.reset();
        }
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
