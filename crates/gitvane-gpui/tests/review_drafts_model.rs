use gitvane_gpui::model::{
    DraftBinding, DraftPhase, DraftSnapshot, ReviewDrafts, ReviewVerdict, SubmitRoute,
};
use gitvane_gpui::model::{ReviewDelivery, unsent_delivery};
use shared_types::outbox::{OutboxConflictReason, OutboxEntry, OutboxOperation, OutboxState};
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
                unsettled: None,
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
fn a_refused_review_keeps_its_entry_and_a_missing_one_is_not_called_sent() {
    let refused = OutboxState::Conflict(OutboxConflictReason::Rejected);
    let entries = [OutboxEntry {
        pull_request_id: "pr".into(),
        idempotency_key: "mine".into(),
        expected_head: "head".into(),
        operation: OutboxOperation::Review(submission()),
        state: refused,
        enqueued_at: 0,
    }];
    assert_eq!(unsent_delivery(&entries, "mine"), ReviewDelivery::Kept(refused));
    assert_eq!(unsent_delivery(&[], "mine"), ReviewDelivery::Gone);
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
        revision: "revision".into(),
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
        "head".into(),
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
                unsettled: None,
            },
        )
        .unwrap();
    assert_eq!(drafts.phase(), DraftPhase::Ready);
    assert_eq!(drafts.rows().len(), 1);
}

#[test]
fn a_parked_edit_of_a_vanished_comment_is_handed_back() {
    let mut drafts = ready();
    drafts.finish_save(Ok(saved_draft(1))).unwrap();
    drafts.begin_inline_edit(0);
    drafts.set_inline_buffer("parked text".to_owned());
    drafts.hold_inline_edit();
    let mut empty = saved_draft(1);
    empty.comments.clear();
    assert_eq!(drafts.finish_save(Ok(empty)).unwrap(), ["parked text"]);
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
        "head".into(),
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

#[test]
fn a_stale_draft_on_pointer_line_two_reconciles_with_local_lfs_objects() {
    use gitvane_core::review_drafts::{
        StaleAnchorRequest, resolve_review_draft_anchors, validate_review_draft_anchor_resolutions,
    };
    use shared_types::{AnchorResolution, DiffSide};

    let fixture = test_support::init_repo("draft-lfs-pointer-reconcile");
    let path = "document.txt";
    let objects = [
        ("1e4ca14ae4ede728d220e6302de2c3bfcf31e8a1edfa020874e0f24c74edadee", "shared\nold text\n"),
        ("b455b9ea3a4c22b5791f392b88106ebcf5aa2b853c749fd79bd2c7548ea7985d", "shared\nnew text\n"),
    ];
    for (oid, content) in objects {
        let object =
            fixture.repo.path().join("lfs/objects").join(&oid[..2]).join(&oid[2..4]).join(oid);
        std::fs::create_dir_all(object.parent().unwrap()).unwrap();
        std::fs::write(object, content).unwrap();
    }
    let pointer = |oid: &str| {
        format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize 16\n")
    };
    test_support::commit_file_at(&fixture.repo, path, &pointer(objects[0].0));
    let base = fixture.repo.head().unwrap().target().unwrap().to_string();
    test_support::commit_file_at(&fixture.repo, path, &pointer(objects[1].0));
    let previous_head = fixture.repo.head().unwrap().target().unwrap().to_string();
    let next_pointer = format!("{}ext-0-test extension\n", pointer(objects[1].0));
    test_support::commit_file_at(&fixture.repo, path, &next_pointer);
    let head = fixture.repo.head().unwrap().target().unwrap().to_string();
    let display = git_engine::checked_review_file_diff(
        fixture.path(),
        &base,
        &head,
        path,
        None,
        git_engine::ReviewDiffContent::Display,
        &|| Ok(()),
    )
    .unwrap()
    .unwrap();
    assert!(!display.binary);
    assert_eq!(display.hunks.len(), 1);
    assert!(!display.has_provider_line_numbers());
    let requests = vec![StaleAnchorRequest {
        path: path.to_owned(),
        side: DiffSide::New,
        line_start: 2,
        line_end: 2,
        previous_oid: previous_head,
    }];
    let resolutions = resolve_review_draft_anchors(
        fixture.path().to_owned(),
        base.clone(),
        head.clone(),
        requests.clone(),
    )
    .unwrap();
    assert_eq!(resolutions.len(), 1);
    let AnchorResolution::Relocated { anchor, .. } = &resolutions[0] else {
        panic!("the unchanged oid line must relocate after pointer context changes");
    };
    assert_eq!((anchor.line_start, anchor.line_end), (2, 2));
    validate_review_draft_anchor_resolutions(fixture.path(), &base, &head, requests, resolutions)
        .expect("pointer line counts remain available during reconciliation");
}

#[test]
fn typed_text_of_a_new_comment_or_an_edit_counts_as_unsent() {
    use gitvane_gpui::model::{CommentTarget, ComposerSurface};
    let mut drafts = ready();
    drafts.finish_save(Ok(saved_draft(1))).unwrap();
    assert!(!drafts.unsaved_text());
    drafts.begin_inline_edit(0);
    assert!(!drafts.unsaved_text());
    drafts.set_inline_buffer("changed".into());
    assert!(drafts.unsaved_text() && !drafts.unsent_comment());
    drafts.drop_unsaved_text();
    drafts.compose(
        CommentTarget { path: "a.rs".into(), side: shared_types::DiffSide::New, first: 1, line: 2 },
        ComposerSurface::Diff,
        "head".into(),
    );
    assert!(!drafts.unsaved_text() && !drafts.unsent_comment());
    drafts.composer_mut().unwrap().set_body("keep me".into());
    assert!(drafts.unsaved_text() && drafts.unsent_comment());
}

#[test]
fn a_reply_or_edit_is_unsent_only_after_it_was_typed_in() {
    use gitvane_gpui::model::{ThreadCompose, ThreadComposeKind};
    let mut compose = ThreadCompose::new(ThreadComposeKind::Conversation, "as posted".into());
    assert!(!compose.unsaved());
    compose.set_body("changed".into());
    assert!(compose.unsaved());
}

#[test]
fn saveable_text_is_stored_before_a_close_and_nothing_is_left_to_ask_about() {
    use gitvane_gpui::model::{CommentTarget, ComposerSurface};
    let mut drafts = ready();
    drafts.compose(
        CommentTarget { path: "a.rs".into(), side: shared_types::DiffSide::New, first: 1, line: 2 },
        ComposerSurface::Diff,
        "head".into(),
    );
    drafts.composer_mut().unwrap().set_body("keep me".into());
    assert!(drafts.unsaved_text() && !drafts.unkeepable_text());
    drafts.begin_save(None, "head".into()).unwrap();
    drafts.finish_save(Ok(saved_draft(1))).unwrap();
    assert!(!drafts.unsaved_text());
    drafts.begin_inline_edit(0);
    drafts.set_inline_buffer(String::new());
    assert!(drafts.unsaved_text() && drafts.unkeepable_text());
}

#[test]
fn a_quick_review_is_held_unless_exactly_the_shown_drafts_are_sent() {
    let binding = DraftBinding {
        pull_request_id: "pr".to_owned(),
        local_repository_id: "repo".to_owned(),
        repo_path: "/repo".to_owned(),
    };
    let mut draft = saved_draft(1);
    let route = |draft: &shared_types::review_draft_ipc::ReviewDraftDto| {
        gitvane_gpui::model::snapshot_route(
            Some(&binding),
            Some(draft),
            &submission(),
            ReviewVerdict::Approve,
            &Default::default(),
        )
    };
    let shown = route(&draft).sent_rows().unwrap();
    assert_eq!(shown.len(), 1);
    assert_eq!(route(&draft).changed_drafts(&shown).unwrap(), None);
    draft.comments[0].body = "rewritten elsewhere".into();
    assert!(route(&draft).changed_drafts(&shown).unwrap().is_some());
}

#[test]
fn a_typed_review_summary_and_pull_request_comment_count_as_unsent() {
    use gitvane_gpui::model::{PullRequestBarState, ReviewForm, UnsavedWork};
    let bar = PullRequestBarState::default();
    let mut form = ReviewForm::default();
    let work = |form: &ReviewForm| UnsavedWork::of_review(&ready(), true, None, form, &bar);
    assert!(work(&form).is_empty());
    form.open(ReviewVerdict::Comment);
    form.set_body("half a summary".into());
    assert_eq!(work(&form).names(), gitvane_gpui::copy::REVIEW_UNSENT_SUMMARY);
}

#[test]
fn a_saveable_comment_is_saved_before_the_rest_is_asked_about() {
    use gitvane_gpui::model::{
        CommentTarget, ComposerSurface, PullRequestBarState, ReviewForm, ThreadCompose,
        ThreadComposeKind, UnsavedWork,
    };
    let bar = PullRequestBarState::default();
    let form = ReviewForm::default();
    let mut reply = ThreadCompose::new(ThreadComposeKind::Conversation, String::new());
    reply.set_body("unsent reply".into());
    let mut drafts = ready();
    drafts.compose(
        CommentTarget { path: "a.rs".into(), side: shared_types::DiffSide::New, first: 1, line: 2 },
        ComposerSurface::Diff,
        "head".into(),
    );
    drafts.composer_mut().unwrap().set_body("keep me".into());
    let work = UnsavedWork::of_review(&drafts, true, Some(&reply), &form, &bar);
    assert!(work.saveable() && !work.is_empty());
    let save = drafts.begin_save(None, "moved".into()).unwrap();
    assert_eq!(save.head_oid, "head");
    assert!(drafts.saving());
    drafts.finish_save(Ok(saved_draft(1))).unwrap();
    let work = UnsavedWork::of_review(&drafts, true, Some(&reply), &form, &bar);
    assert!(!work.saveable() && !work.is_empty());
}

#[test]
fn a_comment_left_with_escape_comes_back_and_counts_as_unsent() {
    use gitvane_gpui::model::{
        CommentTarget, ComposerSurface, HeldComposes, ThreadCompose, ThreadComposeKind,
    };
    let mut held = HeldComposes::default();
    let mut compose = ThreadCompose::new(ThreadComposeKind::Conversation, String::new());
    compose.set_body("half a comment".into());
    held.keep(compose);
    assert_eq!(held.titles().count(), 1);
    let resumed = held.resume(ThreadComposeKind::Conversation, String::new());
    assert_eq!(resumed.body(), "half a comment");
    assert!(resumed.unsaved());

    let target =
        CommentTarget { path: "a.rs".into(), side: shared_types::DiffSide::New, first: 1, line: 2 };
    let mut drafts = ready();
    drafts.compose(target.clone(), ComposerSurface::Diff, "head".into());
    drafts.composer_mut().unwrap().set_body("half a line comment".into());
    drafts.hold_composer();
    assert!(drafts.composer().is_none() && drafts.held_text());
    drafts.compose(target, ComposerSurface::Diff, "head".into());
    assert_eq!(drafts.composer().unwrap().body(), "half a line comment");
}

#[test]
fn a_new_pull_request_title_survive_escape() {
    use gitvane_gpui::model::{LocalPullRequestField, LocalPullRequestForm};
    let mut form = LocalPullRequestForm::default();
    form.open();
    form.set_text(LocalPullRequestField::Title, "half a title".into());
    form.escape();
    assert!(!form.is_open() && form.holds_text());
    form.open();
    assert_eq!(form.text(LocalPullRequestField::Title), "half a title");
    form.close();
    assert!(!form.holds_text());
}

#[test]
fn a_cancelled_inbox_comment_is_gone_and_a_kept_one_stays_with_its_tracker() {
    use gitvane_gpui::model::triage::IssueComments;
    let mut comments = IssueComments::default();
    assert!(comments.open("one", "ABC-1").is_empty());
    comments.cancel();
    assert!(!comments.holds("cancelled"));

    comments.open("one", "ABC-1");
    comments.keep("for the first tracker");
    assert!(comments.open("two", "ABC-1").is_empty());
    comments.keep("");
    assert_eq!(comments.open("one", "ABC-1"), "for the first tracker");
}

#[test]
fn a_stale_comment_is_not_sent_unless_it_was_chosen_for_the_file() {
    use shared_types::review_draft_ipc::AnchorStateDto;
    let mut drafts = ready();
    let mut draft = saved_draft(1);
    draft.comments[0].anchor_state = AnchorStateDto::Stale;
    drafts.finish_save(Ok(draft)).unwrap();
    assert!(drafts.rows()[0].stale && !drafts.rows()[0].on_file);
    assert!(drafts.needs_placing("head"));
    assert!(matches!(
        drafts.begin_submit(&submission(), ReviewVerdict::Approve),
        SubmitRoute::Refused(_)
    ));
    drafts.toggle_on_file(0);
    assert!(drafts.rows()[0].on_file);
    let SubmitRoute::Draft(plan) = drafts.begin_submit(&submission(), ReviewVerdict::Approve)
    else {
        panic!("a stale comment chosen for the file is sent");
    };
    assert_eq!(plan.on_file, ["comment"]);
}

#[test]
fn placing_drafts_on_a_newer_head_keeps_the_text_being_typed() {
    use gitvane_gpui::model::{CommentTarget, ComposerSurface};
    let mut drafts = ready();
    drafts.compose(
        CommentTarget { path: "a.rs".into(), side: shared_types::DiffSide::New, first: 1, line: 2 },
        ComposerSurface::Diff,
        "head".into(),
    );
    drafts.composer_mut().unwrap().set_body("half typed".into());
    let mut moved = saved_draft(1);
    moved.head_oid = "newer".into();
    let generation = drafts.begin_load().expect("idle drafts admit a load");
    let binding = DraftBinding {
        pull_request_id: "pr".to_owned(),
        local_repository_id: "repo".to_owned(),
        repo_path: "/repo".to_owned(),
    };
    let snapshot = DraftSnapshot { binding: Some(binding), draft: Some(moved), unsettled: None };
    drafts.apply(generation, snapshot).unwrap();
    assert!(drafts.needs_placing("head"));
    assert_eq!(drafts.composer().map(|composer| composer.body()), Some("half typed"));
}
