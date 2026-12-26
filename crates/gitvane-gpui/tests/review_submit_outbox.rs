use gitvane_gpui::model::{ReviewForm, ReviewVerdict};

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
fn a_second_review_is_asked_about_once_and_one_submit_sends_one() {
    let mut form = ReviewForm::default();
    form.open(ReviewVerdict::Approve);
    form.set_waiting(true);
    assert!(form.hold_second());
    assert!(!form.hold_second());
    assert!(form.begin_submit().is_ok());
    assert!(form.begin_submit().is_err());
}
