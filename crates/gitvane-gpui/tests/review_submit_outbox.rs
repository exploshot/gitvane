use gitvane_gpui::model::{ReviewForm, ReviewVerdict, replay_held_for};
use shared_types::outbox::{OutboxConflictReason, ReplayReport};

#[test]
fn submitting_a_review_closes_the_form_at_once() {
    let mut form = ReviewForm::default();
    form.open(ReviewVerdict::Comment);
    form.set_body("looks fine".to_owned());

    let body = form.begin_submit().expect("a comment review with a body is valid");

    assert_eq!(body, "looks fine");
    assert_eq!(form.verdict(), None);
    assert_eq!(form.body(), "");
}

#[test]
fn a_failed_queued_review_comes_back_and_keeps_what_was_typed_since() {
    let mut form = ReviewForm::default();
    form.open(ReviewVerdict::Approve);
    form.set_body("first".to_owned());
    let body = form.begin_submit().expect("an approval is valid");
    form.set_body("typed meanwhile".to_owned());

    form.give_back(ReviewVerdict::Approve, body);

    assert_eq!(form.verdict(), Some(ReviewVerdict::Approve));
    assert_eq!(form.body(), "first\n\ntyped meanwhile");
}

#[test]
fn a_sent_review_is_not_failed_by_another_held_entry() {
    let report = |sent: &str| ReplayReport {
        sent: vec![sent.to_owned()],
        conflicts: vec![("other".to_owned(), OutboxConflictReason::Validation)],
        uncertain: Vec::new(),
    };
    assert!(replay_held_for(report("mine"), "mine").is_ok());
    assert!(replay_held_for(report("earlier"), "mine").is_err());
}
