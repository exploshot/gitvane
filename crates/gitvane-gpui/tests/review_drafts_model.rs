use gitvane_gpui::model::{
    DraftBinding, DraftPhase, DraftSnapshot, ReviewDrafts, ReviewVerdict, SubmitRoute,
};
use shared_types::provider::{ProviderRepository, ProviderReviewAction, ProviderReviewSubmit};

fn ready() -> ReviewDrafts {
    let mut drafts = ReviewDrafts::default();
    let generation = drafts.begin_load().expect("idle drafts admit a load");
    drafts.apply(
        generation,
        DraftSnapshot {
            binding: Some(DraftBinding {
                pull_request_id: "pr".to_owned(),
                local_repository_id: "repo".to_owned(),
                repo_path: "/repo".to_owned(),
            }),
            draft: None,
        },
    );
    assert_eq!(drafts.phase(), DraftPhase::Ready);
    drafts
}

fn submission() -> ProviderReviewSubmit {
    ProviderReviewSubmit {
        repository: ProviderRepository {
            connection_id: "connection".to_owned(),
            remote_id: "remote".to_owned(),
            full_path: "owner/name".to_owned(),
            web_url: "https://example.test/owner/name".to_owned(),
            can_write: true,
        },
        number: 1,
        expected_head: "head".to_owned(),
        action: ProviderReviewAction::Approve,
        body: String::new(),
    }
}

#[test]
fn load_is_deferred_while_a_submission_is_in_flight() {
    let mut drafts = ready();
    assert!(matches!(
        drafts.begin_submit(&submission(), ReviewVerdict::Approve),
        SubmitRoute::Plain
    ));
    assert!(!drafts.can_comment());
    assert!(drafts.begin_load().is_none());
    drafts.finish_operation();
    assert!(drafts.take_reload());
    assert!(!drafts.take_reload());
}

#[test]
fn second_submission_is_refused_while_one_is_in_flight() {
    let mut drafts = ready();
    assert!(matches!(
        drafts.begin_submit(&submission(), ReviewVerdict::Approve),
        SubmitRoute::Plain
    ));
    assert!(matches!(
        drafts.begin_submit(&submission(), ReviewVerdict::Approve),
        SubmitRoute::Refused(_)
    ));
}

#[test]
fn submission_is_refused_before_drafts_are_loaded() {
    let mut drafts = ReviewDrafts::default();
    assert!(drafts.begin_load().is_some());
    assert!(matches!(
        drafts.begin_submit(&submission(), ReviewVerdict::Approve),
        SubmitRoute::Refused(_)
    ));
}
