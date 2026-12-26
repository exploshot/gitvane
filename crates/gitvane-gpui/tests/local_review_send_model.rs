use gitvane_gpui::model::{LocalReviewModel, LocalReviewSnapshot};
use shared_types::{
    AgentRunId, DiffSide, LocalCommitOid, LocalPullRequestId, LocalPullRequestRecord,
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
    let run = AgentRunId::generate().expect("run id");
    model.ask_send(ID, run);
    let sending = model.sending().expect("message").clone();
    assert_eq!((sending.run, sending.recipient.as_str()), (run, run.to_hex().as_str()));
    let shown = sending.message.clone().expect("own comments");
    assert!(shown.ends_with("\"src/a.rs\" line 3\nrename this"));
    let reload = model.begin_reload().expect("reload").0;
    assert!(model.apply(reload, snapshot("changed later")));
    assert_eq!(model.take_send(), Some((ID.to_owned(), shown.clone(), run)));
    assert_eq!(model.take_send(), None);
    assert!(shown.ends_with("rename this"));
}

#[test]
fn a_cancelled_send_sends_nothing() {
    let mut model = LocalReviewModel::default();
    let generation = model.open(ID.to_owned());
    assert!(model.apply(generation, snapshot("rename this")));
    model.ask_send("local-2", AgentRunId::generate().expect("run id"));
    assert!(model.sending().is_none());
    model.ask_send(ID, AgentRunId::generate().expect("run id"));
    model.cancel_send();
    assert_eq!(model.take_send(), None);
}

#[test]
fn a_comment_of_unknown_author_is_sent_only_after_it_is_chosen() {
    let mut model = LocalReviewModel::default();
    let generation = model.open(ID.to_owned());
    let mut stored = snapshot("older comment");
    stored.threads[0].comments[0].author = LocalReviewAuthor::Unverified;
    assert!(model.apply(generation, stored));
    let run = AgentRunId::generate().expect("run id");
    model.ask_send(ID, run);
    assert_eq!(model.sending().expect("dialog").unverified.len(), 1);
    assert_eq!(model.take_send(), None);

    model.toggle_unverified(0);

    let (_, message, _) = model.take_send().expect("chosen comment");
    assert!(message.ends_with("older comment"));
}
