use shared_types::{PullRequestReviewerDisplay, PullRequestReviewerDisplayKind};

#[test]
fn reviewer_display_kind_round_trips_and_old_cached_identity_is_unavailable() {
    let reviewers = [
        PullRequestReviewerDisplay {
            kind: Some(PullRequestReviewerDisplayKind::User),
            login: "platform".to_owned(),
            avatar_url: None,
            state: None,
        },
        PullRequestReviewerDisplay {
            kind: Some(PullRequestReviewerDisplayKind::Team),
            login: "platform".to_owned(),
            avatar_url: None,
            state: None,
        },
    ];
    let encoded = serde_json::to_value(&reviewers).expect("reviewer display wire value");
    let decoded: Vec<PullRequestReviewerDisplay> =
        serde_json::from_value(encoded).expect("reviewer display wire decode");
    let population = decoded.len();
    assert!(population >= 2);
    assert_eq!(population, reviewers.len());
    assert_eq!(decoded[0].kind, Some(PullRequestReviewerDisplayKind::User));
    assert_eq!(decoded[1].kind, Some(PullRequestReviewerDisplayKind::Team));
    assert_eq!(decoded.as_slice(), reviewers.as_slice());

    let old: PullRequestReviewerDisplay =
        serde_json::from_str(r#"{"login":"platform","avatarUrl":null}"#)
            .expect("old reviewer display decode");
    assert_eq!(old.kind, None);
}
