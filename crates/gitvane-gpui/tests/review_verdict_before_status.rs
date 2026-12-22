use gitvane_gpui::copy;
use gitvane_gpui::model::{
    ProviderReviewModel, ReviewTarget, ReviewVerdict, StatusEffect, SyntaxKind,
};
use providers::avatar::{AvatarOrigin, AvatarUnavailable};
use shared_types::provider::{
    ProviderChangeRequest, ProviderCheckPage, ProviderCommentPage, ProviderFilePage, ProviderKind,
    ProviderRequestState, ProviderReviewAction, ProviderReviewDetail, ProviderReviewStatus,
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
            id: "id".to_owned(),
            number: NUMBER,
            title: "Feature".to_owned(),
            body: String::new(),
            state: ProviderRequestState::Open,
            draft: false,
            author: "author".to_owned(),
            source_branch: "feature".to_owned(),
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
    assert_eq!(model.verdict_block(ReviewVerdict::Approve), Some(copy::REVIEW_VERDICT_NOT_OFFERED));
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

#[test]
fn review_form_blocks_gitlab_approve_with_a_body_only() {
    for (kind, blocked) in
        [(Some(ProviderKind::GitLab), true), (Some(ProviderKind::GitHub), false), (None, false)]
    {
        let mut model = ProviderReviewModel::new(ReviewTarget { provider_kind: kind, ..target() });
        model.form_mut().open(ReviewVerdict::Approve);
        model.form_mut().set_body("looks good".to_owned());
        let expected = blocked.then_some(copy::REVIEW_APPROVAL_BODY_UNSUPPORTED);
        assert_eq!(model.form().block(), expected);
    }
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
                next_cursor: None,
            }),
        )
        .unwrap();
    assert!(model.comment_write(&write, repository, Some(HEAD.into())).is_ok());
}
#[test]
fn a_typescript_thread_hunk_colors_each_side_on_its_own() {
    let mut model = ProviderReviewModel::new(target());
    let generation = model.begin();
    model.apply(generation, files_stage()).unwrap();
    let page: ProviderCommentPage = serde_json::from_value(serde_json::json!({
        "items": [{
            "id": "1",
            "author": { "login": "octocat" },
            "body": "why",
            "createdAt": "2026-01-01T00:00:00Z",
            "path": "src/a.ts",
            "line": 2,
            "diffHunk": "@@ -1,2 +1,2 @@\n-/* const a = 1;\n+const a = 1;\n const b = 2; */",
            "reactions": []
        }]
    }))
    .unwrap();
    model.apply_comments(generation, Ok(page)).unwrap();

    let added = &model.threads()[0].hunk_emphases[1];
    let kinds: Vec<SyntaxKind> = added.syntax().iter().map(|entry| entry.kind).collect();

    assert!(kinds.contains(&SyntaxKind::Keyword), "{kinds:?}");
    assert!(!kinds.contains(&SyntaxKind::Comment), "{kinds:?}");
}
