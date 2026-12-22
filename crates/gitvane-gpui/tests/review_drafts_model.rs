use gitvane_gpui::model::{
    DraftBinding, DraftPhase, DraftSnapshot, ReviewDrafts, ReviewVerdict, SubmitRoute,
};
use shared_types::provider::{ProviderRepository, ProviderReviewAction, ProviderReviewSubmit};

fn ready() -> ReviewDrafts {
    let mut drafts = ReviewDrafts::default();
    let generation = drafts.begin_load().expect("idle drafts admit a load");
    drafts
        .apply(
            generation,
            DraftSnapshot {
                binding: Some(DraftBinding {
                    pull_request_id: "pr".to_owned(),
                    local_repository_id: "repo".to_owned(),
                    repo_path: "/repo".to_owned(),
                }),
                draft: None,
            },
        )
        .unwrap();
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

fn saved_draft(line_start: i32) -> shared_types::review_draft_ipc::ReviewDraftDto {
    use shared_types::outbox::OutboxState;
    use shared_types::review_draft_ipc::{
        AnchorStateDto, DraftCommentDto, ReviewDraftDto, ReviewDraftVerdictDto,
    };
    ReviewDraftDto {
        id: "draft".into(),
        pull_request_id: "pr".into(),
        local_repository_id: "repo".into(),
        worktree_id: None,
        base_oid: "base".into(),
        head_oid: "head".into(),
        state: OutboxState::Queued,
        verdict: ReviewDraftVerdictDto::Commented,
        body: String::new(),
        updated_at: 0,
        comments: vec![DraftCommentDto {
            id: "comment".into(),
            review_draft_id: "draft".into(),
            path: "a.rs".into(),
            side: shared_types::DiffSide::New,
            line_start,
            line_end: 2,
            context_hash: "context".into(),
            body: "saved".into(),
            anchor_head_oid: "head".into(),
            anchor_state: AnchorStateDto::Fresh,
            updated_at: 0,
        }],
    }
}

#[test]
fn invalid_saved_location_fails_the_draft_without_a_retryable_composer() {
    use gitvane_gpui::model::{CommentTarget, ComposerSurface};
    let mut drafts = ready();
    drafts.finish_save(Ok(saved_draft(1))).unwrap();
    assert_eq!(drafts.rows().len(), 1);
    assert_eq!(drafts.draft_marks().len(), 1);
    drafts.compose(
        CommentTarget { path: "a.rs".into(), side: shared_types::DiffSide::New, first: 1, line: 2 },
        ComposerSurface::Diff,
    );
    drafts.composer_mut().unwrap().set_body("keep me".into());
    drafts.begin_save(None, "head".into()).unwrap();
    assert!(drafts.finish_save(Ok(saved_draft(-1))).is_err());
    assert!(drafts.composer().is_none());
    assert_eq!(drafts.phase(), DraftPhase::Failed);
    assert!(!drafts.can_comment());
    assert!(drafts.begin_save(None, "head".into()).is_err());
    assert!(drafts.rows().is_empty());
    assert!(drafts.draft_marks().is_empty());
    let generation = drafts.begin_load().unwrap();
    drafts
        .apply(
            generation,
            DraftSnapshot {
                binding: Some(DraftBinding {
                    pull_request_id: "pr".into(),
                    local_repository_id: "repo".into(),
                    repo_path: "/repo".into(),
                }),
                draft: Some(saved_draft(1)),
            },
        )
        .unwrap();
    assert_eq!(drafts.phase(), DraftPhase::Ready);
    assert_eq!(drafts.rows().len(), 1);
}

#[test]
fn saved_locations_stay_aligned_after_deleting_a_comment() {
    let mut drafts = ready();
    let mut draft = saved_draft(1);
    let mut second = draft.comments[0].clone();
    second.id = "second".into();
    second.path = "b.rs".into();
    second.line_start = 4;
    second.line_end = 5;
    draft.comments.push(second);
    drafts.finish_save(Ok(draft)).unwrap();
    assert_eq!(drafts.rows().len(), 2);
    assert_eq!(drafts.draft_marks().len(), 2);
    let id = drafts.begin_delete(0).unwrap();
    drafts.finish_delete(&id, Ok(true)).unwrap();
    let rows = drafts.rows();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].location.contains("b.rs"));
    let marks = drafts.draft_marks();
    assert_eq!(marks.len(), 1);
    assert_eq!(marks[0].path, "b.rs");
    let notes = drafts.notes_on("b.rs", (4, 5));
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].line, 5);
}

#[test]
fn a_failed_save_keeps_the_composer_that_was_locked_while_saving() {
    use gitvane_gpui::model::{CommentTarget, ComposerSurface};
    let mut drafts = ready();
    drafts.compose(
        CommentTarget { path: "a.rs".into(), side: shared_types::DiffSide::New, first: 1, line: 2 },
        ComposerSurface::Diff,
    );
    drafts.composer_mut().unwrap().set_body("keep me".into());
    drafts.begin_save(None, "head".into()).unwrap();
    assert!(drafts.composer().unwrap().saving());
    assert!(drafts.begin_save(None, "head".into()).is_err());
    drafts.close_composer();
    assert_eq!(drafts.diff_composer().unwrap().body(), "keep me");
    let failed = shared_errors::Error::Validation { reason: "save failed".into() };
    assert!(drafts.finish_save(Err(failed)).is_err());
    let composer = drafts.diff_composer().expect("composer survives a failed save");
    assert_eq!(composer.body(), "keep me");
    assert!(!composer.saving());
    assert_eq!(drafts.phase(), DraftPhase::Ready);
}
