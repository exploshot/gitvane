use gitvane_gpui::model::{QueuedReview, ReviewForm, ReviewVerdict};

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
fn a_restored_review_never_takes_a_newer_verdict_or_approves_a_newer_head() {
    let mut form = ReviewForm::default();
    form.open(ReviewVerdict::Comment);
    form.set_body("typed meanwhile".to_owned());
    form.give_back(ReviewVerdict::RequestChanges, "old".into(), "first".into(), false);
    assert_eq!(form.verdict(), None);
    assert_eq!(form.body(), "first\n\ntyped meanwhile");

    let mut form = ReviewForm::default();
    form.give_back(ReviewVerdict::Approve, "old".into(), "first".into(), true);
    assert_eq!(form.verdict(), None);
    assert!(form.written_for_other(Some("new")));
}

#[test]
fn a_waiting_review_leaves_the_form_empty_and_blocked() {
    let mut form = ReviewForm::default();
    form.wait(QueuedReview {
        pull_request_id: "pr".into(),
        key: "key".into(),
        verdict: ReviewVerdict::Approve,
    });
    form.set_body("second copy".to_owned());
    assert_eq!(form.body(), "");
    assert!(form.begin_submit().is_err());
}
