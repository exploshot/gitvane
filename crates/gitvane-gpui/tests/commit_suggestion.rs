use std::path::PathBuf;

use gitvane_core::ai_help::AiHelpRequestDetails;
use gitvane_core::commit_suggestion::CommitSuggestionBasis;
use gitvane_gpui::copy;
use gitvane_gpui::model::{
    AskPhase, AskRun, AskStep, CommitDrafts, CommitSuggestionModel, CommitSuggestionOutcome,
    ComposerModel, ComposerSnapshot,
};
use shared_errors::{AiHelpRefusal, CommitSuggestionRefusal, Error, Result};
use shared_types::account_registry::AccountId;
use shared_types::ai_help::{
    AiHelpAccountIdentity, AiHelpAnswerFacts, AiHelpConsentState, AiHelpFunction,
    AiHelpModelAssignment, AiHelpServiceIdentity, MaterialOmission, OmittedMaterial,
};
use shared_types::commit_suggestion::{CommitSuggestionHintKind, SuggestedCommitMessage};

const STAGED: &str = "1111111111111111111111111111111111111111";
const RESTAGED: &str = "2222222222222222222222222222222222222222";

fn basis() -> CommitSuggestionBasis {
    CommitSuggestionBasis {
        repository: PathBuf::from("/repo"),
        branch: Some("main".to_owned()),
        head_sha: Some("head".to_owned()),
        amend: false,
        staged: vec![STAGED.to_owned()],
    }
}

fn moved_bases() -> [CommitSuggestionBasis; 4] {
    [
        CommitSuggestionBasis { staged: vec![RESTAGED.to_owned()], ..basis() },
        CommitSuggestionBasis { branch: Some("other".to_owned()), ..basis() },
        CommitSuggestionBasis { head_sha: Some("moved".to_owned()), ..basis() },
        CommitSuggestionBasis { amend: true, ..basis() },
    ]
}

fn typed(summary: &str) -> ComposerSnapshot {
    ComposerSnapshot { summary: summary.to_owned(), description: String::new() }
}

fn message(title: &str) -> SuggestedCommitMessage {
    SuggestedCommitMessage { title: title.to_owned(), body: None }
}

fn answer(title: &str) -> (SuggestedCommitMessage, AiHelpAnswerFacts) {
    (message(title), AiHelpAnswerFacts::default())
}

fn running(
    model: &mut CommitSuggestionModel,
    kind: CommitSuggestionHintKind,
    form: &ComposerSnapshot,
) -> AskRun {
    let (run, _) = model.start(kind, form.clone());
    let step = model.decide(run, Ok(basis()), AiHelpConsentState::NotRequired, false);
    assert_eq!(step.expect("decided"), AskStep::Send);
    run
}

fn suggest(
    model: &mut CommitSuggestionModel,
    kind: CommitSuggestionHintKind,
    form: ComposerSnapshot,
    title: &str,
) -> ComposerSnapshot {
    let run = running(model, kind, &form);
    match model.complete(run, Ok(basis()), form, answer(title)).expect("completed") {
        CommitSuggestionOutcome::Apply(shown) => shown,
        other => panic!("expected Apply, got {other:?}"),
    }
}

fn assert_moved<T: std::fmt::Debug>(outcome: Result<T>) {
    match outcome.expect_err("the staged change moved on") {
        Error::CommitSuggestion { reason } => {
            assert_eq!(reason, CommitSuggestionRefusal::StagedChangeMoved)
        }
        other => panic!("expected StagedChangeMoved, got {other:?}"),
    }
}

#[test]
fn every_text_the_person_wrote_comes_back_step_by_step() {
    let mut model = CommitSuggestionModel::default();
    let first = suggest(&mut model, CommitSuggestionHintKind::New, typed("my draft"), "one");
    assert_eq!(first, typed("one"));
    let second =
        suggest(&mut model, CommitSuggestionHintKind::Shorter, typed("one, edited"), "two");
    let third = suggest(&mut model, CommitSuggestionHintKind::Again, second, "three");

    assert_eq!(model.bring_back(third), Some(typed("one, edited")));
    assert_eq!(model.bring_back(typed("one, edited")), Some(typed("my draft")));
}

#[test]
fn a_commit_keeps_the_replaced_text_it_did_not_contain() {
    let mut model = CommitSuggestionModel::default();
    let shown = suggest(&mut model, CommitSuggestionHintKind::New, typed("my draft"), "one");
    model.committed(&shown.message());
    assert_eq!(model.bring_back(typed("")), Some(typed("my draft")));
}

#[test]
fn a_commit_in_a_worktree_that_is_not_shown_keeps_the_replaced_text() {
    let (main, linked) = (std::path::Path::new("/repo"), std::path::Path::new("/linked"));
    let mut drafts = CommitDrafts::default();
    let mut model = CommitSuggestionModel::default();
    let mut composer = ComposerModel::default();
    composer.suggest(suggest(&mut model, CommitSuggestionHintKind::New, typed("my draft"), "one"));
    drafts.switch(&mut composer, &mut model, main.into(), linked);
    drafts.note_committed(main, "one", None);
    assert!(drafts.holds_text_where(|_, _| false));
    drafts.switch(&mut composer, &mut model, linked.into(), main);
    assert_eq!(model.bring_back(composer.snapshot()), Some(typed("my draft")));
}

#[test]
fn a_commit_keeps_the_text_typed_into_the_composer_while_it_ran() {
    let mut composer = ComposerModel::default();
    composer.set_active_text("sent".into());
    composer.set_active_text("typed while committing".into());
    assert!(!composer.commit_made("sent"));
    assert_eq!(composer.summary(), "typed while committing");
    assert!(composer.commit_made("typed while committing"));
    assert_eq!(composer.summary(), "");
}

#[test]
fn a_text_typed_during_a_commit_in_a_left_worktree_is_unsaved_again() {
    let path = std::path::Path::new("/repo");
    let mut drafts = CommitDrafts::default();
    let mut composer = ComposerModel::default();
    composer.set_active_text("sent".into());
    let sent = composer.stored_draft();
    composer.set_active_text("typed while committing".into());
    drafts.keep(path.into(), &composer);
    drafts.note_written(path, true);
    drafts.note_committed(path, "sent", sent);
    assert!(drafts.unsaved(path));
    assert!(drafts.holds_text_where(|_, _| false));
}

#[test]
fn a_replaced_text_comes_back_after_its_view_was_closed() {
    let path = std::path::Path::new("/repo");
    let mut drafts = CommitDrafts::default();
    let mut closed = CommitSuggestionModel::default();
    let shown = suggest(&mut closed, CommitSuggestionHintKind::New, typed("my draft"), "one");
    drafts.hand_over(path, &mut closed);
    drafts.hand_over(path, &mut closed);
    assert!(drafts.holds_text_where(|_, _| false));
    let mut reopened = CommitSuggestionModel::default();
    drafts.take_back(path, &mut reopened);
    assert_eq!(reopened.bring_back(shown), Some(typed("my draft")));
}

#[test]
fn an_untouched_suggestion_is_not_kept_as_the_persons_text() {
    let mut model = CommitSuggestionModel::default();
    let shown = suggest(&mut model, CommitSuggestionHintKind::New, typed(""), "one");
    assert!(!model.can_bring_back());

    let (_, hint) = model.start(CommitSuggestionHintKind::Shorter, shown);
    assert_eq!(hint.previous, Some(message("one")));
    assert_eq!(hint.typed_text, None);
    let (_, hint) = model.start(CommitSuggestionHintKind::Shorter, typed("one, edited"));
    assert_eq!(hint.typed_text.as_deref(), Some("one, edited"));
}

#[test]
fn typing_while_a_suggestion_runs_offers_it_and_accepting_keeps_the_typed_text() {
    let mut model = CommitSuggestionModel::default();
    let run = running(&mut model, CommitSuggestionHintKind::New, &typed(""));
    let outcome = model.complete(run, Ok(basis()), typed("typed meanwhile"), answer("one"));
    assert_eq!(outcome.expect("completed"), CommitSuggestionOutcome::Offered);
    assert_eq!(model.pending_offer(), Some(&message("one")));

    for now in moved_bases() {
        assert_moved(model.accept_offer(run, Ok(now), typed("typed meanwhile")));
    }
    let accepted = model.accept_offer(run, Ok(basis()), typed("typed meanwhile"));
    assert_eq!(accepted.expect("accepted"), CommitSuggestionOutcome::Apply(typed("one")));
    assert_eq!(model.bring_back(typed("one")), Some(typed("typed meanwhile")));
}

#[test]
fn a_result_for_another_staged_content_branch_or_amend_state_never_reaches_the_form() {
    for now in moved_bases() {
        let mut model = CommitSuggestionModel::default();
        let run = running(&mut model, CommitSuggestionHintKind::New, &typed("mine"));
        assert_moved(model.complete(run, Ok(now), typed("mine"), answer("one")));
        assert!(model.applied().is_none());
        assert!(model.fail(run), "the failed run is ended and reported once");
        assert!(!model.fail(run));
    }
}

#[test]
fn allow_is_refused_once_the_staged_change_moved_on() {
    for now in moved_bases() {
        let mut model = CommitSuggestionModel::default();
        let (run, _) = model.start(CommitSuggestionHintKind::New, typed(""));
        let step = model.decide(run, Ok(basis()), AiHelpConsentState::NeedsConsent, false);
        assert_eq!(step.expect("decided"), AskStep::Confirm);
        assert_moved(model.allow(run, Ok(now)));
        assert_eq!(model.phase(), AskPhase::Confirming);
        let step = model.allow(run, Ok(basis()));
        assert_eq!(step.expect("allowed"), AskStep::Send);
    }
}

#[test]
fn a_cut_off_answer_and_left_out_files_are_told_until_the_next_run() {
    let mut model = CommitSuggestionModel::default();
    let run = running(&mut model, CommitSuggestionHintKind::New, &typed(""));
    let omitted = (0..14).map(|index| OmittedMaterial {
        path: format!("deploy{index}/.env"),
        reason: MaterialOmission::SecretLooking,
    });
    let facts = AiHelpAnswerFacts {
        cut_off: true,
        omitted: omitted.collect(),
        ..AiHelpAnswerFacts::default()
    };
    model.complete(run, Ok(basis()), typed(""), (message("one"), facts)).expect("completed");

    let (summary, full) = copy::ai_help_answer_note(model.facts()).expect("note");
    assert!(summary.contains("cut off") && summary.contains("14 files left out"), "{summary}");
    assert!(full.contains("deploy0/.env (looks like a secret)"), "{full}");
    assert!(full.ends_with("and 2 more"), "{full}");

    model.start(CommitSuggestionHintKind::Again, typed("one"));
    assert_eq!(copy::ai_help_answer_note(model.facts()), None);
}

#[test]
fn a_cancelled_run_never_decides_fails_or_completes_the_next_one() {
    let mut model = CommitSuggestionModel::default();
    let (cancelled, _) = model.start(CommitSuggestionHintKind::New, typed(""));
    model.cancel();
    let (next, _) = model.start(CommitSuggestionHintKind::New, typed(""));

    let step = model.decide(cancelled, Ok(basis()), AiHelpConsentState::NotRequired, false);
    assert_eq!(step.expect("ignored"), AskStep::Stale);
    assert!(!model.fail(cancelled));
    assert_eq!(model.phase(), AskPhase::Preparing);

    let step = model.decide(next, Ok(basis()), AiHelpConsentState::NotRequired, false);
    assert_eq!(step.expect("decided"), AskStep::Send);
    let late = model.complete(cancelled, Ok(basis()), typed(""), answer("late"));
    assert_eq!(late.expect("ignored"), CommitSuggestionOutcome::Stale);
    let outcome = model.complete(next, Ok(basis()), typed(""), answer("next"));
    assert_eq!(outcome.expect("completed"), CommitSuggestionOutcome::Apply(typed("next")));
}

#[test]
fn a_commit_forgets_the_texts_and_the_run_that_was_under_way() {
    let mut model = CommitSuggestionModel::default();
    suggest(&mut model, CommitSuggestionHintKind::New, typed("my draft"), "one");
    let run = running(&mut model, CommitSuggestionHintKind::Again, &typed("one"));
    model.committed("my draft");
    assert!(!model.can_bring_back());

    let (next, _) = model.start(CommitSuggestionHintKind::New, typed(""));
    assert_ne!(run, next);
    let late = model.complete(run, Ok(basis()), typed(""), answer("late"));
    assert_eq!(late.expect("ignored"), CommitSuggestionOutcome::Stale);
}

#[test]
fn a_declined_consent_ends_the_run_without_a_question() {
    let mut model = CommitSuggestionModel::default();
    let (run, _) = model.start(CommitSuggestionHintKind::New, typed(""));
    let refusal = model.decide(run, Ok(basis()), AiHelpConsentState::Declined, false);
    assert!(matches!(refusal, Err(Error::AiHelp { reason: AiHelpRefusal::ConsentDeclined })));
    assert!(model.fail(run));
    assert_eq!(model.phase(), AskPhase::Idle);
}

#[test]
fn a_first_paid_use_is_confirmed_even_when_consent_is_not_required() {
    let mut model = CommitSuggestionModel::default();
    let (run, _) = model.start(CommitSuggestionHintKind::New, typed(""));
    let step = model.decide(run, Ok(basis()), AiHelpConsentState::NotRequired, true);
    assert_eq!(step.expect("decided"), AskStep::Confirm);
}

#[test]
fn the_consent_question_names_the_repository_and_the_models_it_allows() {
    let id = AccountId::try_from("12345678-1234-4234-8234-123456789abc".to_owned());
    let mut details = AiHelpRequestDetails {
        repository_directory: "/code/repo".to_owned(),
        function: AiHelpFunction::Explain,
        service: AiHelpServiceIdentity {
            address: "https://api.example.test/v1".to_owned(),
            account: Some(AiHelpAccountIdentity {
                id: id.expect("account id"),
                label: "work".to_owned(),
            }),
            models: AiHelpModelAssignment::PerFunction {
                message: "model-a".to_owned(),
                explain: "model-b".to_owned(),
                split: "model-c".to_owned(),
            },
        },
        model: "model-b".to_owned(),
        prompt: String::new(),
        included: Vec::new(),
        omitted: Vec::new(),
        shortened: Vec::new(),
        named_only: Vec::new(),
        request_bytes: 0,
        estimated_tokens: 0,
        local: false,
        may_cost_money: true,
        size_must_be_shown: true,
        consent: AiHelpConsentState::NeedsConsent,
    };
    let shown = copy::ai_help_consent_request_lines(&details).join("\n");
    for named in
        ["/code/repo", "https://api.example.test/v1", "work", "model-a", "model-b", "model-c"]
    {
        assert!(shown.contains(named), "{named} missing: {shown}");
    }
    details.function = AiHelpFunction::Message;
    details.model = "model-a".to_owned();
    let shown = copy::ai_help_consent_request_lines(&details).join("\n");
    assert!(shown.contains("model-a"), "{shown}");
    assert!(!shown.contains("model-b") && !shown.contains("model-c"), "{shown}");
}
