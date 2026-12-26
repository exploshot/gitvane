use gitvane_gpui::copy;
use gitvane_gpui::model::{
    PullRequestBarAction, PullRequestBarEffect, PullRequestBarState, PullRequestCommand,
    PullRequestRowView,
};
use pull_request_support::pull_request;
use shared_types::provider::ProviderIssueCommentRequest;

use crate::pull_request_support;

const NUMBER: i32 = 7;
const DRAFT: &str = "  looks good  ";

fn listed_row() -> PullRequestRowView {
    pull_request_support::listed_rows(vec![pull_request(NUMBER, false)])
        .into_iter()
        .next()
        .expect("listed row")
}

fn posted(bar: &mut PullRequestBarState, row: &PullRequestRowView) -> ProviderIssueCommentRequest {
    bar.apply(PullRequestBarAction::EditCommentDraft(DRAFT.to_owned()), row, true);
    let effect = bar.apply(PullRequestBarAction::PostComment, row, true);
    let PullRequestBarEffect::Run(PullRequestCommand::Comment { request, .. }) = effect else {
        panic!("posting a comment runs a comment command");
    };
    request
}

#[test]
fn an_unconfirmed_post_keeps_the_draft() {
    let row = listed_row();
    let mut bar = PullRequestBarState::default();
    posted(&mut bar, &row);
    assert!(!bar.finish(false, Some(&row.key)));
    assert_eq!(bar.view_for(&row, true).comment_draft, DRAFT);
}

#[test]
fn the_draft_belongs_to_one_pull_request() {
    let row = listed_row();
    let other =
        PullRequestRowView { key: "other".to_owned(), number: row.number + 1, ..row.clone() };
    let mut bar = PullRequestBarState::default();
    bar.apply(PullRequestBarAction::EditCommentDraft(DRAFT.to_owned()), &row, true);
    assert!(bar.view_for(&other, true).comment_draft.is_empty());
    assert!(matches!(
        bar.apply(PullRequestBarAction::PostComment, &other, true),
        PullRequestBarEffect::Refused(reason) if reason == copy::PR_COMMENT_EMPTY
    ));
    assert_eq!(bar.view_for(&row, true).comment_draft, DRAFT);
}

#[test]
fn a_draft_survives_switching_and_a_post_clears_only_its_own() {
    let row = listed_row();
    let other =
        PullRequestRowView { key: "other".to_owned(), number: row.number + 1, ..row.clone() };
    let mut bar = PullRequestBarState::default();
    posted(&mut bar, &row);
    bar.reset();
    bar.apply(PullRequestBarAction::EditCommentDraft(DRAFT.to_owned()), &other, true);
    bar.reset();
    assert_eq!(bar.view_for(&row, true).comment_draft, DRAFT);
    assert!(bar.finish(true, Some(&row.key)));
    assert!(bar.view_for(&row, true).comment_draft.is_empty());
    assert_eq!(bar.view_for(&other, true).comment_draft, DRAFT);
}
