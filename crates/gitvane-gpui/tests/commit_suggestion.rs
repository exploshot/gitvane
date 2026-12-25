use gitvane_gpui::model::{
    CommitSuggestionModel, CommitSuggestionOutcome, CommitSuggestionPhase, CommitSuggestionScope,
    CommitSuggestionStep, ComposerSnapshot,
};
use shared_errors::{AiHelpRefusal, Error};
use shared_types::ai_help::AiHelpConsentState;
use shared_types::commit_suggestion::{CommitSuggestionHintKind, SuggestedCommitMessage};

fn scope() -> CommitSuggestionScope {
    CommitSuggestionScope {
        repository: "/repo".to_owned(),
        branch: Some("main".to_owned()),
        amend: false,
        staged_signature: "a.rs".to_owned(),
    }
}

fn other_branch() -> CommitSuggestionScope {
    CommitSuggestionScope {
        repository: "/repo".to_owned(),
        branch: Some("other".to_owned()),
        amend: false,
        staged_signature: "a.rs".to_owned(),
    }
}

fn amend_scope() -> CommitSuggestionScope {
    CommitSuggestionScope { amend: true, ..scope() }
}

fn restaged_scope() -> CommitSuggestionScope {
    CommitSuggestionScope { staged_signature: "b.rs".to_owned(), ..scope() }
}

fn typed(summary: &str) -> ComposerSnapshot {
    ComposerSnapshot { summary: summary.to_owned(), description: String::new() }
}

fn blank() -> ComposerSnapshot {
    ComposerSnapshot { summary: String::new(), description: String::new() }
}

fn message(title: &str) -> SuggestedCommitMessage {
    SuggestedCommitMessage { title: title.to_owned(), body: None }
}

fn run_to_ready(model: &mut CommitSuggestionModel, draft: ComposerSnapshot) {
    model.start(scope(), CommitSuggestionHintKind::New, draft);
    assert_eq!(
        model.decide(&scope(), AiHelpConsentState::NotRequired, false),
        CommitSuggestionStep::Send
    );
}

#[test]
fn a_typed_hint_can_be_brought_back_after_a_suggestion_lands() {
    let mut model = CommitSuggestionModel::default();
    run_to_ready(&mut model, typed("my own draft"));
    assert_eq!(model.phase(), CommitSuggestionPhase::Running);

    let outcome = model.complete(&scope(), Ok(message("feat: add thing")));
    assert_eq!(outcome, CommitSuggestionOutcome::Apply(message("feat: add thing")));
    assert_eq!(
        model.applied().map(|applied| applied.message.title.clone()),
        Some("feat: add thing".to_owned())
    );
    assert!(model.can_bring_back());

    let restored = model.bring_back().expect("stashed text");
    assert_eq!(restored.summary, "my own draft");
    assert!(model.applied().is_none());
    assert!(!model.can_bring_back(), "bringing it back consumes the stash");
}

#[test]
fn a_blank_draft_leaves_nothing_to_bring_back() {
    let mut model = CommitSuggestionModel::default();
    run_to_ready(&mut model, blank());
    model.complete(&scope(), Ok(message("feat: add thing")));
    assert!(!model.can_bring_back());
}

#[test]
fn again_and_shorter_keep_the_previous_suggestion_as_context_not_as_the_stash() {
    let mut model = CommitSuggestionModel::default();
    run_to_ready(&mut model, typed("my own draft"));
    model.complete(&scope(), Ok(message("feat: add thing")));

    let hint = model.start(scope(), CommitSuggestionHintKind::Shorter, typed("feat: add thing"));
    assert_eq!(
        hint.previous.as_ref().map(|previous| previous.title.clone()),
        Some("feat: add thing".to_owned())
    );
    assert!(hint.typed_text.is_none(), "Shorter sends the previous suggestion, not a fresh hint");
    assert!(model.can_bring_back(), "the original draft is still recoverable");
}

#[test]
fn typing_while_a_suggestion_runs_offers_it_instead_of_overwriting() {
    let mut model = CommitSuggestionModel::default();
    model.start(scope(), CommitSuggestionHintKind::New, blank());
    assert_eq!(
        model.decide(&scope(), AiHelpConsentState::NotRequired, false),
        CommitSuggestionStep::Send
    );

    model.note_typed();
    let outcome = model.complete(&scope(), Ok(message("feat: add thing")));
    assert_eq!(outcome, CommitSuggestionOutcome::Offered(message("feat: add thing")));
    assert!(model.applied().is_none(), "typed text during the run is never overwritten");
    assert_eq!(model.pending_offer(), Some(&message("feat: add thing")));

    let accepted = model.accept_offer().expect("offer accepted");
    assert_eq!(accepted.title, "feat: add thing");
    assert!(model.applied().is_some());
}

#[test]
fn switching_repository_during_the_run_discards_the_result() {
    let mut model = CommitSuggestionModel::default();
    model.start(scope(), CommitSuggestionHintKind::New, blank());
    assert_eq!(
        model.decide(&scope(), AiHelpConsentState::NotRequired, false),
        CommitSuggestionStep::Send
    );

    model.repository_changed(&other_branch());
    let outcome = model.complete(&scope(), Ok(message("feat: add thing")));
    assert_eq!(outcome, CommitSuggestionOutcome::Stale);
    assert!(model.applied().is_none());
    assert_eq!(model.phase(), CommitSuggestionPhase::Idle);
}

#[test]
fn switching_branch_discards_a_stashed_draft_and_an_applied_suggestion() {
    let mut model = CommitSuggestionModel::default();
    run_to_ready(&mut model, typed("my own draft"));
    model.complete(&scope(), Ok(message("feat: add thing")));
    assert!(model.applied().is_some());

    model.repository_changed(&other_branch());
    assert!(model.applied().is_none());
    assert!(!model.can_bring_back());
}

#[test]
fn an_already_declined_consent_refuses_before_any_modal_is_shown() {
    let mut model = CommitSuggestionModel::default();
    model.start(scope(), CommitSuggestionHintKind::New, blank());
    let step = model.decide(&scope(), AiHelpConsentState::Declined, false);
    assert_eq!(step, CommitSuggestionStep::Refused(AiHelpRefusal::ConsentDeclined));
    assert_eq!(model.phase(), CommitSuggestionPhase::Idle);
}

#[test]
fn consent_is_asked_for_the_service_shown_and_allow_only_then_proceeds() {
    let mut model = CommitSuggestionModel::default();
    model.start(scope(), CommitSuggestionHintKind::New, blank());
    let step = model.decide(&scope(), AiHelpConsentState::NeedsConsent, false);
    assert_eq!(step, CommitSuggestionStep::Confirm);
    assert!(model.awaiting_consent());

    assert!(model.confirm_allow(&scope()));
    assert_eq!(model.phase(), CommitSuggestionPhase::Running);
    assert!(!model.awaiting_consent());
}

#[test]
fn allow_refuses_when_the_staged_change_moved_on_since_the_modal_was_shown() {
    let mut model = CommitSuggestionModel::default();
    model.start(scope(), CommitSuggestionHintKind::New, blank());
    let step = model.decide(&scope(), AiHelpConsentState::NeedsConsent, false);
    assert_eq!(step, CommitSuggestionStep::Confirm);

    assert!(!model.confirm_allow(&restaged_scope()), "the staged set changed since showing");
    assert!(!model.confirm_allow(&amend_scope()), "the amend toggle changed since showing");
    assert!(model.awaiting_consent(), "still awaiting the original request");
    assert!(model.confirm_allow(&scope()), "the unchanged scope is still allowed");
}

#[test]
fn not_now_cancels_without_losing_the_stashed_draft() {
    let mut model = CommitSuggestionModel::default();
    model.start(scope(), CommitSuggestionHintKind::New, typed("my own draft"));
    model.decide(&scope(), AiHelpConsentState::NeedsConsent, false);
    assert!(model.awaiting_consent());

    model.decline();
    assert_eq!(model.phase(), CommitSuggestionPhase::Idle);
    assert!(model.can_bring_back(), "declining a single request keeps the earlier draft");
}

#[test]
fn a_first_paid_use_is_confirmed_even_when_consent_is_not_required() {
    let mut model = CommitSuggestionModel::default();
    model.start(scope(), CommitSuggestionHintKind::New, blank());
    let step = model.decide(&scope(), AiHelpConsentState::NotRequired, true);
    assert_eq!(step, CommitSuggestionStep::Confirm);
    assert!(model.confirm_allow(&scope()));
    assert_eq!(model.phase(), CommitSuggestionPhase::Running);
}

#[test]
fn a_stale_confirmation_result_is_ignored() {
    let mut model = CommitSuggestionModel::default();
    model.start(scope(), CommitSuggestionHintKind::New, blank());
    model.repository_changed(&other_branch());
    let step = model.decide(&scope(), AiHelpConsentState::NeedsConsent, false);
    assert_eq!(step, CommitSuggestionStep::Stale);
}

#[test]
fn cancelling_a_running_suggestion_returns_to_idle_and_ignores_the_late_answer() {
    let mut model = CommitSuggestionModel::default();
    model.start(scope(), CommitSuggestionHintKind::New, blank());
    model.decide(&scope(), AiHelpConsentState::NotRequired, false);
    model.cancel();
    assert_eq!(model.phase(), CommitSuggestionPhase::Idle);

    let outcome = model.complete(&scope(), Ok(message("feat: add thing")));
    assert_eq!(outcome, CommitSuggestionOutcome::Stale);
    assert!(model.applied().is_none());
}

#[test]
fn a_service_failure_reports_its_message_and_returns_to_idle() {
    let mut model = CommitSuggestionModel::default();
    model.start(scope(), CommitSuggestionHintKind::New, blank());
    model.decide(&scope(), AiHelpConsentState::NotRequired, false);
    let error = Error::AiHelp { reason: AiHelpRefusal::ServiceNotRunning };
    let outcome = model.complete(&scope(), Err(error));
    match outcome {
        CommitSuggestionOutcome::Failed(line) => assert!(!line.is_empty()),
        other => panic!("expected Failed, got {other:?}"),
    }
    assert_eq!(model.phase(), CommitSuggestionPhase::Idle);
}

#[test]
fn cancelling_while_the_material_is_still_being_collected_discards_the_result() {
    let mut model = CommitSuggestionModel::default();
    model.start(scope(), CommitSuggestionHintKind::New, typed("my own draft"));
    assert_eq!(model.phase(), CommitSuggestionPhase::Preparing);

    model.cancel();
    assert_eq!(model.phase(), CommitSuggestionPhase::Idle);
    assert!(model.can_bring_back(), "cancelling during collection keeps the earlier draft");

    let step = model.decide(&scope(), AiHelpConsentState::NotRequired, false);
    assert_eq!(step, CommitSuggestionStep::Stale, "a late prepare never resumes a cancelled run");
}

#[test]
fn bringing_back_after_again_restores_the_first_typed_text_not_the_latest_suggestion() {
    let mut model = CommitSuggestionModel::default();
    run_to_ready(&mut model, typed("my own draft"));
    model.complete(&scope(), Ok(message("feat: add thing")));

    model.start(scope(), CommitSuggestionHintKind::Again, typed("feat: add thing"));
    assert_eq!(
        model.decide(&scope(), AiHelpConsentState::NotRequired, false),
        CommitSuggestionStep::Send
    );
    model.complete(&scope(), Ok(message("feat: add a better thing")));

    let restored = model.bring_back().expect("the original draft is still stashed");
    assert_eq!(restored.summary, "my own draft");
    assert!(model.applied().is_none());
}
