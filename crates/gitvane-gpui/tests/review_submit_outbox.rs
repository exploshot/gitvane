use gitvane_gpui::copy;
use gitvane_gpui::model::{OfflineMark, ReviewForm, ReviewVerdict};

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
fn a_review_in_flight_marks_the_row_as_submitting() {
    let mark = OfflineMark { reviewing: true, ..OfflineMark::default() };

    assert!(mark.texts(0).contains(&copy::OFFLINE_REVIEW_SUBMITTING.to_owned()));
    assert!(!OfflineMark::default().texts(0).contains(&copy::OFFLINE_REVIEW_SUBMITTING.to_owned()));
}
