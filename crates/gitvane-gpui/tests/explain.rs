use std::path::PathBuf;

use gitvane_core::explain::ExplainBasis;
use gitvane_gpui::model::{
    AskStep, ExplainModel, ExplainOutcome, ExplainPhase, ExplainTarget, explain_span_sha,
};
use shared_errors::{AiHelpRefusal, Error, ExplainRefusal, Result};
use shared_types::ai_help::AiHelpConsentState;
use shared_types::explain::{ExplainScope, ExplainSpan, StoredExplainAnswer};

const COMMIT_SHA: &str = "1111111111111111111111111111111111111111";
const OLD_SHA: &str = "2222222222222222222222222222222222222222";
const NEW_SHA: &str = "3333333333333333333333333333333333333333";
const FILE_PATH: &str = "src/lib.rs";

fn basis() -> ExplainBasis {
    ExplainBasis {
        repository: PathBuf::from("/repo"),
        repository_directory: "/repo".to_owned(),
        repository_identity: "/repo/.git".to_owned(),
        scope: ExplainScope::Commit { sha: COMMIT_SHA.to_owned() },
        path: None,
        merge: false,
        commit_count: 1,
        truncated: false,
    }
}

fn moved_basis() -> ExplainBasis {
    ExplainBasis { commit_count: 2, ..basis() }
}

fn answer(model: &str) -> StoredExplainAnswer {
    StoredExplainAnswer {
        spans: vec![ExplainSpan::Text("hello".to_owned())],
        model: model.to_owned(),
        language: "en".to_owned(),
        set_at_ms: 0,
    }
}

fn assert_selection_changed<T: std::fmt::Debug>(outcome: Result<T>) {
    match outcome.expect_err("the selection or repository changed") {
        Error::Explain { reason } => assert_eq!(reason, ExplainRefusal::SelectionChanged),
        other => panic!("expected SelectionChanged, got {other:?}"),
    }
}

#[test]
fn opening_from_a_commit_a_range_or_a_files_history_builds_the_right_request() {
    let commit = ExplainTarget::Commit(COMMIT_SHA.to_owned());
    assert_eq!(commit.revision(), COMMIT_SHA);
    assert_eq!(commit.path(), None);
    assert_eq!(commit.primary_sha(), COMMIT_SHA);

    let range = ExplainTarget::Range { old: OLD_SHA.to_owned(), new: NEW_SHA.to_owned() };
    assert_eq!(range.revision(), format!("{OLD_SHA}..{NEW_SHA}"));
    assert_eq!(range.path(), None);
    assert_eq!(range.primary_sha(), NEW_SHA);

    let file = ExplainTarget::File { sha: COMMIT_SHA.to_owned(), path: FILE_PATH.to_owned() };
    assert_eq!(file.revision(), COMMIT_SHA);
    assert_eq!(file.path(), Some(FILE_PATH));
    assert_eq!(file.primary_sha(), COMMIT_SHA);
}

#[test]
fn nothing_is_sent_before_the_yes() {
    let mut model = ExplainModel::default();
    let run = model.start(ExplainTarget::Commit(COMMIT_SHA.to_owned()));
    assert_eq!(model.phase(), ExplainPhase::Preparing);

    let step = model.decide(run, basis(), AiHelpConsentState::NeedsConsent, false);
    assert_eq!(step.expect("decided"), AskStep::Confirm);
    assert_eq!(model.phase(), ExplainPhase::Confirming);

    assert!(model.begin_send(run));
    assert_eq!(model.phase(), ExplainPhase::Running);

    let step = model.confirm_unmoved(run, Ok(basis()));
    assert_eq!(step.expect("confirmed"), AskStep::Send);
    assert_eq!(model.phase(), ExplainPhase::Running);
}

#[test]
fn begin_send_is_a_noop_outside_confirming() {
    let mut model = ExplainModel::default();
    let run = model.start(ExplainTarget::Commit(COMMIT_SHA.to_owned()));
    assert!(!model.begin_send(run));
    assert_eq!(model.phase(), ExplainPhase::Preparing);
}

#[test]
fn a_declined_consent_ends_the_run_without_a_question() {
    let mut model = ExplainModel::default();
    let run = model.start(ExplainTarget::Commit(COMMIT_SHA.to_owned()));
    let refusal = model.decide(run, basis(), AiHelpConsentState::Declined, false);
    assert!(matches!(&refusal, Err(Error::AiHelp { reason: AiHelpRefusal::ConsentDeclined })));
    let message = refusal.expect_err("declined").to_string();
    assert!(model.fail(run, message));
    assert_eq!(model.phase(), ExplainPhase::Failed);
    assert!(model.error().is_some());
}

#[test]
fn a_cached_answer_is_shown_at_once_without_sending_anything() {
    let mut model = ExplainModel::default();
    let run = model.start(ExplainTarget::Commit(COMMIT_SHA.to_owned()));
    let outcome = model.show_cached(run, answer("model-a"));
    assert_eq!(outcome, ExplainOutcome::Answered);
    assert_eq!(model.phase(), ExplainPhase::Answered);
    assert_eq!(model.answer().expect("answer").model, "model-a");
}

#[test]
fn a_late_answer_after_closing_is_dropped() {
    let mut model = ExplainModel::default();
    let run = model.start(ExplainTarget::Commit(COMMIT_SHA.to_owned()));
    model.decide(run, basis(), AiHelpConsentState::NotRequired, false).expect("decided");
    model.cancel();
    assert_eq!(model.phase(), ExplainPhase::Idle);

    let next = model.start(ExplainTarget::Commit(COMMIT_SHA.to_owned()));
    assert_ne!(run, next);
    model.decide(next, basis(), AiHelpConsentState::NotRequired, false).expect("decided");

    let late = model.complete(run, Ok(basis()), answer("model-a"));
    assert_eq!(late.expect("ignored"), ExplainOutcome::Stale);

    let current = model.complete(next, Ok(basis()), answer("model-b"));
    assert_eq!(current.expect("completed"), ExplainOutcome::Answered);
    assert_eq!(model.answer().expect("answer").model, "model-b");
}

#[test]
fn a_selection_or_repository_change_refuses_the_stale_basis() {
    let mut model = ExplainModel::default();
    let run = model.start(ExplainTarget::Commit(COMMIT_SHA.to_owned()));
    let step = model.decide(run, basis(), AiHelpConsentState::NeedsConsent, false);
    assert_eq!(step.expect("decided"), AskStep::Confirm);

    assert!(model.begin_send(run));
    assert_eq!(model.phase(), ExplainPhase::Running);
    assert_selection_changed(model.confirm_unmoved(run, Ok(moved_basis())));
    assert_selection_changed(model.complete(run, Ok(moved_basis()), answer("model-a")));
}

#[test]
fn switching_the_inspected_worktree_does_not_invalidate_a_matching_basis() {
    let mut model = ExplainModel::default();
    let run = model.start(ExplainTarget::Commit(COMMIT_SHA.to_owned()));
    model.decide(run, basis(), AiHelpConsentState::NotRequired, false).expect("decided");
    let other_worktree = ExplainBasis { repository: PathBuf::from("/other-worktree"), ..basis() };
    let completed = model.complete(run, Ok(other_worktree), answer("model-a"));
    assert_eq!(completed.expect("completed"), ExplainOutcome::Answered);
}

#[test]
fn busy_is_true_only_while_a_run_is_in_flight() {
    let mut model = ExplainModel::default();
    assert!(!model.busy());
    let run = model.start(ExplainTarget::Commit(COMMIT_SHA.to_owned()));
    assert!(model.busy());
    model.decide(run, basis(), AiHelpConsentState::NotRequired, false).expect("decided");
    assert!(model.busy());
    model.complete(run, Ok(basis()), answer("model-a")).expect("completed");
    assert!(!model.busy());
    assert_eq!(model.phase(), ExplainPhase::Answered);

    let again = model.start(ExplainTarget::Commit(COMMIT_SHA.to_owned()));
    assert_ne!(run, again);
    assert!(model.busy());
    assert_eq!(model.phase(), ExplainPhase::Preparing);
}

#[test]
fn a_late_failure_for_a_stale_run_leaves_the_current_run_untouched() {
    let mut model = ExplainModel::default();
    let run = model.start(ExplainTarget::Commit(COMMIT_SHA.to_owned()));
    model.cancel();
    let next = model.start(ExplainTarget::Commit(COMMIT_SHA.to_owned()));
    assert_ne!(run, next);

    assert!(!model.fail(run, "stale failure".to_owned()));
    assert_eq!(model.phase(), ExplainPhase::Preparing);

    assert!(model.fail(next, "current failure".to_owned()));
    assert_eq!(model.phase(), ExplainPhase::Failed);
}

#[test]
fn a_link_opens_the_commit_it_names() {
    let target = ExplainTarget::Commit(COMMIT_SHA.to_owned());
    let span = ExplainSpan::Commit(COMMIT_SHA.to_owned());
    assert_eq!(explain_span_sha(&span, &target), Some(COMMIT_SHA));

    let range = ExplainTarget::Range { old: OLD_SHA.to_owned(), new: NEW_SHA.to_owned() };
    let path_span = ExplainSpan::Path(FILE_PATH.to_owned());
    assert_eq!(explain_span_sha(&path_span, &range), Some(NEW_SHA));
}

#[test]
fn an_unknown_id_stays_text_and_is_never_a_link() {
    let target = ExplainTarget::Commit(COMMIT_SHA.to_owned());
    let span = ExplainSpan::Text(format!("see {COMMIT_SHA} too"));
    assert_eq!(explain_span_sha(&span, &target), None);
}
