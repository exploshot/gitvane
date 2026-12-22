use gitvane_gpui::copy;
use gitvane_gpui::model::{
    BodySegment, PullRequestBarAction, PullRequestBarEffect, PullRequestBarState,
    PullRequestCommand, PullRequestRowView, ReviewTarget, conversation_comments,
};
use pull_request_support::pull_request;
use shared_types::provider::{ProviderCommentPage, ProviderIssueCommentRequest};

use crate::pull_request_support;

const NUMBER: i32 = 7;
const DRAFT: &str = "  looks good  ";
const TRIMMED: &str = "looks good";

fn listed_row() -> PullRequestRowView {
    pull_request_support::listed_rows(vec![pull_request(NUMBER, false)])
        .into_iter()
        .next()
        .expect("listed row")
}

fn posted(bar: &mut PullRequestBarState, row: &PullRequestRowView) -> ProviderIssueCommentRequest {
    bar.apply(PullRequestBarAction::EditCommentDraft(DRAFT.to_owned()), row, true);
    let effect = bar.apply(PullRequestBarAction::PostComment, row, true);
    let PullRequestBarEffect::Run(PullRequestCommand::Comment(request)) = effect else {
        panic!("posting a comment runs a comment command");
    };
    request
}

#[test]
fn posting_a_comment_dispatches_for_the_selected_pull_request() {
    let row = listed_row();
    let mut bar = PullRequestBarState::default();
    let request = posted(&mut bar, &row);
    assert_eq!(request.number, row.number);
    assert_eq!(request.body, TRIMMED);
    assert_eq!(
        format!("{:?}", request.repository),
        format!("{:?}", ReviewTarget::from_row(&row).repository().expect("repository"))
    );
    assert!(bar.view_for(&row, true).busy);
    assert!(matches!(
        bar.apply(PullRequestBarAction::PostComment, &row, true),
        PullRequestBarEffect::Refused(reason) if reason == copy::PR_ACTION_BUSY
    ));
    assert!(bar.finish(true));
    assert!(bar.view_for(&row, true).comment_draft.is_empty());
}

#[test]
fn an_unconfirmed_post_keeps_the_draft() {
    let row = listed_row();
    let mut bar = PullRequestBarState::default();
    posted(&mut bar, &row);
    assert!(!bar.finish(false));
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
fn an_empty_comment_does_not_dispatch() {
    let row = listed_row();
    let mut bar = PullRequestBarState::default();
    bar.apply(PullRequestBarAction::EditCommentDraft("   ".to_owned()), &row, true);
    let effect = bar.apply(PullRequestBarAction::PostComment, &row, true);
    assert!(
        matches!(effect, PullRequestBarEffect::Refused(reason) if reason == copy::PR_COMMENT_EMPTY)
    );
    assert!(!bar.view(true).busy);
}

#[test]
fn a_conversation_comment_is_split_into_segments_when_it_loads() {
    let page: ProviderCommentPage = serde_json::from_value(serde_json::json!({
        "items": [{
            "id": "1",
            "kind": "issueComment",
            "author": { "login": "octocat" },
            "body": "prose\n```mermaid\ngraph TD\n```",
            "createdAt": "2026-01-01T00:00:00Z",
            "reactions": []
        }]
    }))
    .expect("comment page");

    let comments = conversation_comments(page).expect("conversation");

    assert_eq!(
        comments[0].segments.to_vec(),
        vec![
            BodySegment::Markdown("prose".to_owned()),
            BodySegment::Diagram { source: "graph TD".to_owned() },
        ]
    );
}
