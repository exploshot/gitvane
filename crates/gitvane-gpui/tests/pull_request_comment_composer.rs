use gitvane_gpui::copy;
use gitvane_gpui::model::{
    CommentDraftKey, PostedComment, PullRequestBarAction, PullRequestBarEffect,
    PullRequestBarState, PullRequestCommand, PullRequestRowView,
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

fn sent(row: &PullRequestRowView) -> PostedComment {
    PostedComment { key: CommentDraftKey::of(row), body: DRAFT.trim().to_owned() }
}

#[test]
fn an_unconfirmed_post_keeps_the_draft() {
    let row = listed_row();
    let mut bar = PullRequestBarState::default();
    posted(&mut bar, &row);
    assert!(!bar.finish(false, Some(&sent(&row))));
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
        PullRequestBarEffect::Refused(reason) if reason == copy::PR_COMMENT_EMPTY.as_str()
    ));
    assert_eq!(bar.view_for(&row, true).comment_draft, DRAFT);
}

#[test]
fn a_draft_survives_switching_and_a_post_clears_only_what_it_sent() {
    let row = listed_row();
    let elsewhere =
        PullRequestRowView { repository_remote_id: "elsewhere".to_owned(), ..row.clone() };
    let mut bar = PullRequestBarState::default();
    posted(&mut bar, &row);
    bar.reset();
    assert!(bar.view_for(&elsewhere, true).comment_draft.is_empty());
    assert!(!bar.view_for(&elsewhere, true).busy);
    bar.apply(PullRequestBarAction::EditCommentDraft(DRAFT.to_owned()), &elsewhere, true);
    bar.reset();
    assert_eq!(bar.view_for(&row, true).comment_draft, DRAFT);
    assert!(bar.finish(true, Some(&sent(&row))));
    assert!(bar.view_for(&row, true).comment_draft.is_empty());
    assert_eq!(bar.view_for(&elsewhere, true).comment_draft, DRAFT);

    posted(&mut bar, &row);
    let longer = format!("{DRAFT} and more");
    bar.apply(PullRequestBarAction::EditCommentDraft(longer.clone()), &row, true);
    assert!(bar.finish(true, Some(&sent(&row))));
    assert_eq!(bar.view_for(&row, true).comment_draft, longer);
}
