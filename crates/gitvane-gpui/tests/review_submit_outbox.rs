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
fn a_restored_review_keeps_newer_text_and_never_preselects_approve() {
    let mut form = ReviewForm::default();
    form.open(ReviewVerdict::Comment);
    form.set_body("typed meanwhile".to_owned());
    form.give_back(ReviewVerdict::RequestChanges, "first".into());
    assert_eq!(form.verdict(), None);
    assert_eq!(form.body(), "first\n\ntyped meanwhile");

    let mut form = ReviewForm::default();
    form.give_back(ReviewVerdict::Approve, "first".into());
    assert_eq!((form.verdict(), form.body()), (None, "first"));
}
