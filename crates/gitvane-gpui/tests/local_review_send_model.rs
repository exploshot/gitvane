use gitvane_gpui::model::{LocalReviewModel, LocalReviewSnapshot};
use shared_types::{
    DiffSide, LocalCommitOid, LocalPullRequestId, LocalPullRequestRecord,
    LocalPullRequestRevisionOid, LocalPullRequestState, LocalRepositoryIdentity,
    LocalReviewAnchorOutcome, LocalReviewAuthor, LocalReviewComment, LocalReviewThread,
    ReviewAnchor,
};

const ID: &str = "local-1";

fn snapshot(body: &str) -> LocalReviewSnapshot {
    let oid = "1".repeat(40);
    LocalReviewSnapshot {
        record: LocalPullRequestRecord {
            repository_identity: LocalRepositoryIdentity::new("/repository"),
            id: LocalPullRequestId::new(ID),
            title: "Title".to_owned(),
            state: LocalPullRequestState::Open,
            base_oid: LocalCommitOid::new(oid.clone()),
            head_oid: LocalCommitOid::new(oid.clone()),
            revision: 1,
            revision_oid: LocalPullRequestRevisionOid::new(oid.clone()),
        },
        threads: vec![LocalReviewThread {
            id: "thread".to_owned(),
            anchor: ReviewAnchor {
                file_path: "src/a.rs".to_owned(),
                side: DiffSide::New,
                line_start: 3,
                line_end: 3,
                base_oid: oid.clone(),
                head_oid: oid,
                context_hash: "context".to_owned(),
                target_hash: "target".to_owned(),
            },
            anchor_outcome: LocalReviewAnchorOutcome::Kept,
            comments: vec![LocalReviewComment {
                id: "comment".to_owned(),
                author: LocalReviewAuthor::Human,
                body: body.to_owned(),
                created_at: 1,
            }],
            resolved: false,
        }],
        check: None,
        agent: None,
        history: Vec::new(),
    }
}

#[test]
fn the_message_shown_before_sending_is_the_message_that_is_sent_once() {
    let mut model = LocalReviewModel::default();
    let generation = model.open(ID.to_owned());
    assert!(model.apply(generation, snapshot("rename this")));
    model.ask_send();
    let shown = model.sending().expect("message").to_owned();
    assert!(shown.ends_with("\"src/a.rs\" line 3\nrename this"));
    let reload = model.begin_reload().expect("reload").0;
    assert!(model.apply(reload, snapshot("changed later")));
    assert_eq!(model.take_send(), Some((ID.to_owned(), shown)));
    assert_eq!(model.take_send(), None);
}

#[test]
fn a_cancelled_send_sends_nothing() {
    let mut model = LocalReviewModel::default();
    let generation = model.open(ID.to_owned());
    assert!(model.apply(generation, snapshot("rename this")));
    model.ask_send();
    model.cancel_send();
    assert_eq!(model.take_send(), None);
}
