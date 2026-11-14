use git_engine::{
    LocalPullRequest, LocalPullRequestCorruption, LocalPullRequestId as EnginePullRequestId,
    LocalPullRequestState, LocalReviewAnchorOutcome as EngineAnchorOutcome,
    LocalReviewAuthor as EngineAuthor, LocalReviewComment as EngineComment,
    LocalReviewThread as EngineThread, LocalReviewThreadRefusal as EngineThreadRefusal,
};
use shared_types::{
    DiffSide, LocalCommitOid, LocalPullRequestId, LocalPullRequestRecord,
    LocalPullRequestRevisionOid, LocalPullRequestSource, LocalPullRequestState as DtoState,
    LocalRepositoryIdentity, LocalReviewAnchorOutcome as DtoAnchorOutcome,
    LocalReviewAuthor as DtoAuthor, LocalReviewComment as DtoComment, LocalReviewThread,
    LocalReviewThreadRefusal as DtoThreadRefusal, LocalReviewUnreadableCause, ReviewAnchor,
};
use workspace_runtime::local_review_quality::{record, source, thread, thread_refusal};

fn anchor(line: u32) -> ReviewAnchor {
    ReviewAnchor {
        file_path: "src/lib.rs".to_owned(),
        side: DiffSide::New,
        line_start: line,
        line_end: line,
        base_oid: "base".to_owned(),
        head_oid: "head".to_owned(),
        context_hash: "context".to_owned(),
        target_hash: "target".to_owned(),
    }
}

fn pull_request(state: LocalPullRequestState) -> LocalPullRequest {
    LocalPullRequest {
        id: EnginePullRequestId::parse("review-1").unwrap(),
        title: "Review".to_owned(),
        state,
        base_oid: "base".to_owned(),
        head_oid: "head".to_owned(),
        revision: 7,
        revision_oid: "revision".to_owned(),
        merge_oid: None,
    }
}

#[test]
fn source_projects_commit_and_branch() {
    assert_eq!(
        source(LocalPullRequestSource::Commit { oid: LocalCommitOid::new("commit") }),
        "commit"
    );
    assert_eq!(source(LocalPullRequestSource::Branch { name: "topic".to_owned() }), "topic");
}

#[test]
fn record_projects_open_and_merged_states() {
    let identity = LocalRepositoryIdentity::new("/repo");
    let expected = |state| LocalPullRequestRecord {
        repository_identity: identity.clone(),
        id: LocalPullRequestId::new("review-1"),
        title: "Review".to_owned(),
        state,
        base_oid: LocalCommitOid::new("base"),
        head_oid: LocalCommitOid::new("head"),
        revision: 7,
        revision_oid: LocalPullRequestRevisionOid::new("revision"),
    };

    assert_eq!(
        record(identity.clone(), &pull_request(LocalPullRequestState::Open)),
        expected(DtoState::Open)
    );
    assert_eq!(
        record(identity.clone(), &pull_request(LocalPullRequestState::Merged)),
        expected(DtoState::Closed)
    );
}

#[test]
fn thread_projects_anchor_and_author_variants() {
    let current_anchor = anchor(4);
    let previous_anchor = anchor(3);
    let comments = vec![
        EngineComment {
            id: "human-comment".to_owned(),
            author: EngineAuthor::Human,
            body: "Looks good".to_owned(),
            created_at: 10,
        },
        EngineComment {
            id: "agent-comment".to_owned(),
            author: EngineAuthor::Agent { name: "reviewer".to_owned() },
            body: "Check this".to_owned(),
            created_at: 11,
        },
    ];
    let assert_outcome = |engine_outcome, dto_outcome| {
        let expected = LocalReviewThread {
            id: "thread-1".to_owned(),
            anchor: current_anchor.clone(),
            anchor_outcome: dto_outcome,
            comments: vec![
                DtoComment {
                    id: "human-comment".to_owned(),
                    author: DtoAuthor::Human,
                    body: "Looks good".to_owned(),
                    created_at: 10,
                },
                DtoComment {
                    id: "agent-comment".to_owned(),
                    author: DtoAuthor::Agent { name: "reviewer".to_owned() },
                    body: "Check this".to_owned(),
                    created_at: 11,
                },
            ],
            resolved: true,
        };
        assert_eq!(
            thread(EngineThread {
                id: "thread-1".to_owned(),
                anchor: current_anchor.clone(),
                anchor_outcome: engine_outcome,
                comments: comments.clone(),
                resolved: true,
            }),
            expected
        );
    };

    assert_outcome(EngineAnchorOutcome::Kept, DtoAnchorOutcome::Kept);
    assert_outcome(
        EngineAnchorOutcome::Moved { previous: previous_anchor.clone() },
        DtoAnchorOutcome::Moved { previous: previous_anchor },
    );
    assert_outcome(
        EngineAnchorOutcome::Orphaned { reason: "FileRemoved".to_owned() },
        DtoAnchorOutcome::Orphaned { reason: "FileRemoved".to_owned() },
    );
}

#[test]
fn thread_refusal_projects_all_variants() {
    assert_eq!(
        thread_refusal(EngineThreadRefusal::Changed {
            expected_revision_oid: "expected".to_owned(),
            observed_revision_oid: Some("observed".to_owned()),
        }),
        DtoThreadRefusal::Changed {
            expected_revision_oid: LocalPullRequestRevisionOid::new("expected"),
            observed_revision_oid: Some(LocalPullRequestRevisionOid::new("observed")),
        }
    );
    assert_eq!(
        thread_refusal(EngineThreadRefusal::Changed {
            expected_revision_oid: "expected".to_owned(),
            observed_revision_oid: None,
        }),
        DtoThreadRefusal::Changed {
            expected_revision_oid: LocalPullRequestRevisionOid::new("expected"),
            observed_revision_oid: None,
        }
    );
    assert_eq!(
        thread_refusal(EngineThreadRefusal::PullRequestMissing),
        DtoThreadRefusal::PullRequestMissing
    );
    assert_eq!(
        thread_refusal(EngineThreadRefusal::PullRequestNotOpen),
        DtoThreadRefusal::PullRequestNotOpen
    );
    assert_eq!(thread_refusal(EngineThreadRefusal::ThreadMissing), DtoThreadRefusal::ThreadMissing);
    assert_eq!(
        thread_refusal(EngineThreadRefusal::DuplicateThread),
        DtoThreadRefusal::DuplicateThread
    );
    assert_eq!(
        thread_refusal(EngineThreadRefusal::DuplicateComment),
        DtoThreadRefusal::DuplicateComment
    );
    assert_eq!(
        thread_refusal(EngineThreadRefusal::ThreadLimit { max: 4 }),
        DtoThreadRefusal::ThreadLimit { max: 4 }
    );
    assert_eq!(
        thread_refusal(EngineThreadRefusal::CommentLimit { max: 5 }),
        DtoThreadRefusal::CommentLimit { max: 5 }
    );
    assert_eq!(
        thread_refusal(EngineThreadRefusal::BodyTooLarge { max_bytes: 6 }),
        DtoThreadRefusal::BodyTooLarge { max_bytes: 6 }
    );
    assert_eq!(
        thread_refusal(EngineThreadRefusal::AnchorOutsideDiff),
        DtoThreadRefusal::AnchorOutsideDiff
    );
    assert_eq!(thread_refusal(EngineThreadRefusal::Busy), DtoThreadRefusal::Busy);
    assert_eq!(
        thread_refusal(EngineThreadRefusal::Corrupt(LocalPullRequestCorruption::UnsupportedState)),
        DtoThreadRefusal::Corrupt { cause: LocalReviewUnreadableCause::Manifest }
    );
}
