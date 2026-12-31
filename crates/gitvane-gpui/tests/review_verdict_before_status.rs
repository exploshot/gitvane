use gitvane_gpui::copy;
use gitvane_gpui::model::{
    ProviderReviewModel, ReviewTarget, ReviewThreadsStatus, ReviewVerdict, StatusEffect,
    ThreadFilter, ThreadListIntent,
};
use providers::avatar::{AvatarOrigin, AvatarUnavailable};
use shared_errors::Error;
use shared_types::provider::{
    ProviderActorKind, ProviderChangeRequest, ProviderCheckPage, ProviderCommentKind,
    ProviderCommentPage, ProviderFilePage, ProviderRequestState, ProviderReviewAction,
    ProviderReviewComment, ProviderReviewDetail, ProviderReviewState, ProviderReviewStatus,
};

const HEAD: &str = "head-0";
const MOVED_HEAD: &str = "head-1";
const NUMBER: u64 = 7;

pub(super) fn target() -> ReviewTarget {
    ReviewTarget {
        connection_id: "connection".to_owned(),
        remote_id: "remote".to_owned(),
        full_path: "owner/repo".to_owned(),
        web_url: None,
        reference_urls: None,
        avatar_origin: AvatarOrigin::Unavailable(AvatarUnavailable::ConnectionUnavailable),
        can_write: None,
        provider_kind: None,
        number: NUMBER,
        title: "Feature".to_owned(),
        state: None,
        summary: None,
        stack_designation: None,
        source: None,
        list: None,
    }
}

fn check_page() -> ProviderCheckPage {
    ProviderCheckPage { items: Vec::new(), next_cursor: None, diagnostics: Vec::new() }
}

pub(super) fn files_stage() -> ProviderReviewDetail {
    ProviderReviewDetail {
        request: ProviderChangeRequest {
            display: Default::default(),
            id: "id".to_owned(),
            number: NUMBER,
            title: "Feature".to_owned(),
            body: String::new(),
            state: ProviderRequestState::Open,
            draft: false,
            author: "author".to_owned(),
            source_branch: Some("feature".to_owned()),
            target_branch: "main".to_owned(),
            head_oid: HEAD.to_owned(),
            base_oid: None,
            changed_files: None,
            commit_count: None,
            from_fork: false,
            web_url: String::new(),
            updated_at: String::new(),
        },
        files: ProviderFilePage { items: Vec::new(), next_cursor: None },
        comments: ProviderCommentPage {
            items: Vec::new(),
            pending_review: None,
            unread_reviews: 0,
            next_cursor: None,
        },
        checks: check_page(),
        statuses: check_page(),
        actions: Vec::new(),
        diagnostics: Vec::new(),
    }
}

fn status(head: &str, actions: Vec<ProviderReviewAction>) -> ProviderReviewStatus {
    ProviderReviewStatus {
        head_oid: head.to_owned(),
        checks: check_page(),
        statuses: check_page(),
        actions,
        diagnostics: Vec::new(),
    }
}

#[test]
fn verdicts_are_submittable_before_the_status_stage_lands() {
    let mut model = ProviderReviewModel::new(target());
    let generation = model.begin();
    assert!(model.apply(generation, files_stage()).unwrap());
    assert!(ReviewVerdict::ALL.len() >= 3);
    for verdict in ReviewVerdict::ALL {
        assert_eq!(model.verdict_block(verdict), None);
    }
    let landed = model.apply_status(generation, status(HEAD, vec![ProviderReviewAction::Comment]));
    assert_eq!(landed, StatusEffect::Applied);
    assert_eq!(
        model.verdict_block(ReviewVerdict::Approve),
        Some(copy::REVIEW_VERDICT_NOT_OFFERED.as_str())
    );
}

#[test]
fn a_status_for_a_moved_head_is_reported_not_dropped() {
    let mut model = ProviderReviewModel::new(target());
    let generation = model.begin();
    model.apply(generation, files_stage()).unwrap();
    assert_eq!(
        model.apply_status(generation, status(MOVED_HEAD, Vec::new())),
        StatusEffect::HeadMoved
    );
    let stale = generation + 1;
    assert_eq!(model.apply_status(stale, status(HEAD, Vec::new())), StatusEffect::Superseded);
}

fn comment(id: &str) -> ProviderReviewComment {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "threadId": id,
        "path": "src/lib.rs",
        "line": 3,
        "author": { "login": "reviewer", "kind": null },
        "body": "body",
        "createdAt": "2026-12-10T00:00:00Z",
        "reactions": []
    }))
    .unwrap()
}

#[test]
fn unknown_write_access_still_offers_to_dismiss_a_review() {
    let mut model = ProviderReviewModel::new(target());
    let generation = model.begin();
    assert!(model.apply(generation, files_stage()).unwrap());
    let mut summary = comment("approval");
    summary.node_id = Some("node".to_owned());
    summary.kind = Some(ProviderCommentKind::ReviewSummary);
    summary.review_state = Some(ProviderReviewState::Approved);
    summary.path = None;
    summary.line = None;
    let page = ProviderCommentPage {
        items: vec![summary],
        pending_review: None,
        unread_reviews: 0,
        next_cursor: None,
    };

    model.apply_comments(generation, Ok(page)).unwrap();

    assert!(model.threads()[0].comments[0].can_dismiss());
}

#[test]
fn thread_stepping_skips_threads_hidden_by_a_filter() {
    let mut model = ProviderReviewModel::new(target());
    let generation = model.begin();
    assert!(model.apply(generation, files_stage()).unwrap());
    let mut bot = comment("bot");
    bot.author.kind = Some(ProviderActorKind::Bot);
    bot.line = Some(9);
    let page = ProviderCommentPage {
        items: vec![comment("person"), bot],
        pending_review: None,
        unread_reviews: 0,
        next_cursor: None,
    };
    model.apply_comments(generation, Ok(page)).unwrap();
    assert_eq!(model.adjacent_unresolved(true), Some(0));

    model.diff.list_threads(ThreadListIntent::Filter(ThreadFilter::Bots));

    assert_eq!(model.adjacent_unresolved(true), Some(1));
    assert_eq!(model.adjacent_unresolved(false), Some(1));
}

#[test]
fn stored_threads_show_until_the_live_threads_replace_them() {
    let mut model = ProviderReviewModel::new(target());
    let generation = model.begin();
    assert!(model.apply(generation, files_stage()).unwrap());
    let shown = |model: &ProviderReviewModel| -> Vec<Option<String>> {
        model.threads().iter().map(|thread| thread.id.clone()).collect()
    };

    model.apply_stored_comments(generation, &[comment("stored")]).unwrap();
    assert_eq!(model.threads_status(), ReviewThreadsStatus::Loading);
    assert_eq!(shown(&model), [Some("stored".to_owned())]);

    let page = ProviderCommentPage {
        items: vec![comment("live")],
        pending_review: None,
        unread_reviews: 0,
        next_cursor: None,
    };
    model.apply_comments(generation, Ok(page)).unwrap();
    model.apply_stored_comments(generation, &[comment("stored")]).unwrap();
    assert_eq!(model.threads_status(), ReviewThreadsStatus::Loaded);
    assert_eq!(shown(&model), [Some("live".to_owned())]);

    let refused = || Err(Error::Validation { reason: "provider is down".to_owned() });
    assert!(model.apply_comments(generation, refused()).is_err());
    assert_eq!(model.threads_status(), ReviewThreadsStatus::Failed);
    assert_eq!(shown(&model), [Some("live".to_owned())]);

    let generation = model.begin();
    assert!(model.apply_comments(generation, refused()).is_err());
    model.apply_stored_comments(generation, &[comment("stored")]).unwrap();
    assert_eq!(model.threads_status(), ReviewThreadsStatus::Failed);
    assert_eq!(shown(&model), [Some("stored".to_owned())]);
}

#[test]
fn a_later_thread_page_adds_to_the_first_and_its_failure_keeps_it() {
    let mut model = ProviderReviewModel::new(target());
    let generation = model.begin();
    assert!(model.apply(generation, files_stage()).unwrap());
    let shown = |model: &ProviderReviewModel| -> Vec<Option<String>> {
        model.threads().iter().map(|thread| thread.id.clone()).collect()
    };
    let mut resolved = comment("first");
    resolved.resolved = Some(true);
    model.apply_comment_page(generation, &[resolved]).unwrap();
    assert_eq!(model.threads_status(), ReviewThreadsStatus::Loading);
    model.apply_comment_page(generation, &[comment("second")]).unwrap();
    assert_eq!(shown(&model), [Some("second".to_owned()), Some("first".to_owned())]);
    let refused = Err(Error::Validation { reason: "provider is down".to_owned() });
    assert!(model.apply_comments(generation, refused).is_err());
    assert_eq!(model.threads_status(), ReviewThreadsStatus::Failed);
    assert_eq!(shown(&model), [Some("second".to_owned()), Some("first".to_owned())]);
}

#[test]
fn pending_review_submission_refuses_a_moved_head() {
    use gitvane_gpui::model::ThreadWrite;
    use shared_types::provider::{ProviderPendingReview, ProviderRepository};
    let mut model = ProviderReviewModel::new(target());
    let generation = model.begin();
    let mut detail = files_stage();
    detail.comments.pending_review = Some(ProviderPendingReview {
        review_id: "pending".into(),
        commit_oid: MOVED_HEAD.into(),
        body: "review".into(),
    });
    let comments = detail.comments.clone();
    model.apply(generation, detail).unwrap();
    model.apply_comments(generation, Ok(comments)).unwrap();
    assert!(model.pending_review().is_some());
    let repository = ProviderRepository {
        connection_id: "connection".into(),
        remote_id: "remote".into(),
        full_path: "owner/repo".into(),
        web_url: "https://example.test/owner/repo".into(),
        can_write: true,
    };
    let write = ThreadWrite::SubmitPending(ProviderReviewAction::Approve);
    assert!(matches!(
        model.comment_write(&write, repository.clone(), Some(HEAD.into())),
        Err(shared_errors::Error::ReviewHeadChanged { .. })
    ));
    assert!(model.comment_write(&write, repository.clone(), Some(MOVED_HEAD.into())).is_err());
    model
        .apply_comments(
            generation,
            Ok(ProviderCommentPage {
                items: Vec::new(),
                pending_review: Some(ProviderPendingReview {
                    review_id: "pending".into(),
                    commit_oid: HEAD.into(),
                    body: "review".into(),
                }),
                unread_reviews: 0,
                next_cursor: None,
            }),
        )
        .unwrap();
    assert!(model.comment_write(&write, repository, Some(HEAD.into())).is_ok());
}

#[test]
fn ordinary_review_requests_lfs_text_locally_and_again_after_a_download() {
    use shared_types::provider::ProviderChangedFile;
    use shared_types::{DiffBlob, DiffFile, DiffFileStatus, LfsBlobStatus};

    let path = "document.txt";
    let pointer = |oid: &str| {
        format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize 16\n")
    };
    let old = pointer(&"a".repeat(64));
    let new = pointer(&"b".repeat(64));
    let patch = format!(
        "@@ -1,3 +1,3 @@\n{}{}",
        old.lines().map(|line| format!("-{line}\n")).collect::<String>(),
        new.lines().map(|line| format!("+{line}\n")).collect::<String>()
    );
    let mut detail = files_stage();
    detail.request.base_oid = Some("base".to_owned());
    detail.files.items.push(ProviderChangedFile {
        path: path.to_owned(),
        previous_path: None,
        mode_change: None,
        kind: DiffFileStatus::Modified,
        additions: Some(3),
        deletions: Some(3),
        binary: Some(false),
        patch: Some(patch),
        blob_oid: None,
        patch_gap: None,
    });
    assert_eq!(detail.files.items.len(), 1);
    let mut model = ProviderReviewModel::new(target());
    let generation = model.begin();
    assert!(model.apply(generation, detail).unwrap());
    model.select(0).unwrap().unwrap();
    let expected = Some(("base".to_owned(), HEAD.to_owned(), path.to_owned(), None));
    assert_eq!(model.local_diff_request(), expected);
    let blob = |oid: &str| {
        Some(DiffBlob {
            working: None,
            oid: Some(oid.to_owned()),
            bytes: 16,
            lfs: Some(LfsBlobStatus::NotDownloaded { size: 16 }),
        })
    };
    let missing = DiffFile {
        binary: true,
        old_blob: blob("old-blob"),
        new_blob: blob("new-blob"),
        ..crate::diff_support::file(path, Vec::new())
    };
    let generation = model.diff.generation();
    model.apply_local_diff(generation, Ok(Some(missing))).unwrap();
    assert!(model.diff.has_hunks(), "keep the provider pointer patch");
    assert!(model.diff.visible(0..model.diff.len()).iter().any(|row| matches!(
        row,
        gitvane_gpui::model::DiffRow::Binary { notice, .. }
            if notice.old.is_some() && notice.new.is_some()
    )));
    assert!(model.diff.mark_lfs_found("new-blob", 16));
    assert_eq!(model.local_diff_request(), expected);
}
