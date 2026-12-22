use super::*;
use std::sync::Arc;

use gpui::{AppContext, Keystroke, TestAppContext};
use providers::avatar::{AvatarOrigin, AvatarUnavailable};
use shared_types::provider::{ProviderCommentPage, ProviderReviewDetail};
use shared_types::recent_repositories::RecentRepositoryProfile;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

const PATH: &str = "a.rs";
const TEXT: &str = "keep this comment";

fn with_view(run: impl FnOnce(&mut ReviewView, &mut Context<ReviewView>)) {
    let tokio = tokio::runtime::Runtime::new().unwrap();
    let data = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(data.path()).unwrap());
    let session = Arc::new(
        tokio
            .block_on(async {
                DashboardSession::open(
                    store,
                    RecentRepositoryProfile::Development,
                    Arc::new(UnsupportedRemoteReopener),
                )
            })
            .unwrap(),
    );
    let runtime = RepositoryRuntime::new(tokio.handle().clone(), session);
    let mut cx = TestAppContext::single();
    let messages = cx.new(|_| MessageCentre::new());
    let jobs = cx.new(|_| BackgroundJobs::new());
    let panes = cx.new(|_| ReviewPanes::default());
    let target = ReviewTarget {
        connection_id: "connection".into(),
        remote_id: "remote".into(),
        full_path: "owner/repo".into(),
        web_url: Some("https://example.test/owner/repo".into()),
        reference_urls: None,
        avatar_origin: AvatarOrigin::Unavailable(AvatarUnavailable::ConnectionUnavailable),
        can_write: Some(true),
        provider_kind: None,
        number: 7,
        title: "Feature".into(),
        state: None,
        summary: None,
        stack_designation: None,
        source: None,
        list: None,
    };
    let view = cx.new(|cx| ReviewView::new(runtime, target, messages, jobs, None, panes, cx));
    view.update(&mut cx, |view, cx| {
        let detail: ProviderReviewDetail = serde_json::from_value(serde_json::json!({
            "request": {"id":"pr", "number":7, "title":"Feature", "body":"", "state":"open",
                "draft":false, "author":"author", "sourceBranch":"feature", "targetBranch":"main",
                "headOid":"head", "fromFork":false, "webUrl":"", "updatedAt":""},
            "files": {"items":[{"path":PATH, "kind":"modified", "additions":2, "deletions":0,
                "patch":"@@ -0,0 +1,2 @@\n+one\n+two\n"}, {"path":"b.rs", "kind":"modified", "patch":"@@ -0,0 +1 @@\n+other\n"}], "nextCursor":null},
            "comments":{"items":[], "nextCursor":null},
            "checks":{"items":[], "nextCursor":null, "diagnostics":[]},
            "statuses":{"items":[], "nextCursor":null, "diagnostics":[]},
            "actions":[], "diagnostics":[]
        })).unwrap();
        let generation = view.model.begin();
        view.model.apply(generation, detail).unwrap();
        view.model.select(0).unwrap();
        let generation = view.drafts.begin_load().unwrap();
        view.drafts.apply(generation, crate::model::DraftSnapshot {
            binding: Some(crate::model::DraftBinding {
                pull_request_id: "pr".into(), local_repository_id: "repo".into(), repo_path: "/repo".into(),
            }), draft: None,
        }).unwrap();
        run(view, cx);
    });
}

fn compose(view: &mut ReviewView, surface: ComposerSurface) {
    view.drafts.compose(
        CommentTarget { path: PATH.into(), side: DiffSide::New, first: 1, line: 2 },
        surface,
    );
    view.drafts.composer_mut().unwrap().set_body(TEXT.into());
    view.drafts_changed();
}

fn saving(view: &mut ReviewView, surface: ComposerSurface) {
    compose(view, surface);
    view.drafts.begin_save(None, "head".into()).unwrap();
}

#[test]
fn opening_submit_during_save_preserves_the_verdict_and_composer() {
    for surface in [ComposerSurface::Diff, ComposerSurface::Dialog] {
        with_view(|view, cx| {
            view.model.form_mut().open(ReviewVerdict::Approve);
            view.model.form_mut().set_body(TEXT.into());
            saving(view, surface);
            view.handle(ReviewAction::OpenSubmit(ReviewVerdict::RequestChanges), cx);
            assert_eq!(view.model.form().verdict(), Some(ReviewVerdict::Approve));
            assert_eq!(view.model.form().body(), TEXT);
            assert!(view.drafts.composer().unwrap().saving());
            assert_eq!(view.drafts.composer().unwrap().body(), TEXT);
        });
    }
}

#[test]
fn escape_during_dialog_save_preserves_the_underlying_verdict() {
    with_view(|view, cx| {
        view.model.form_mut().open(ReviewVerdict::Approve);
        view.model.form_mut().set_body(TEXT.into());
        saving(view, ComposerSurface::Dialog);
        view.submit_key(
            &KeyDownEvent {
                keystroke: Keystroke::parse("escape").unwrap(),
                is_held: false,
                prefer_character_input: false,
            },
            cx,
        );
        assert_eq!(view.model.form().verdict(), Some(ReviewVerdict::Approve));
        assert_eq!(view.model.form().body(), TEXT);
        assert!(view.drafts.dialog_composer().unwrap().saving());
    });
}

#[test]
fn revealing_a_thread_in_the_selected_file_preserves_the_composer() {
    with_view(|view, cx| {
        let page: ProviderCommentPage = serde_json::from_value(serde_json::json!({
            "items":[{"id":"comment", "threadId":"thread", "author":{"login":"author"},
                "body":"thread", "createdAt":"", "path":PATH, "line":1, "side":"new",
                "subject":"line", "headOid":"head", "outdated":false, "resolved":false,
                "reactions":[]}], "nextCursor":null
        }))
        .unwrap();
        view.model.apply_comments(view.model.generation(), Ok(page)).unwrap();
        assert_eq!(view.model.threads().len(), 1);
        compose(view, ComposerSurface::Diff);
        let generation = view.model.diff().generation();
        view.reveal_thread(0, cx);
        assert_eq!(view.drafts.diff_composer().unwrap().body(), TEXT);
        assert_eq!(view.model.diff().generation(), generation);
    });
}

#[test]
fn range_start_installs_escape_watch_before_render() {
    with_view(|view, cx| {
        view.range_gesture(
            RangeGesture::Begin {
                anchor: LineAnchor { file: 0, hunk: 0, index: 0 },
                extend: false,
            },
            cx,
        );
        assert!(view.range_held());
        assert!(view.escape_watch.is_some());
    });
}

#[test]
fn range_end_releases_escape_watch_without_render() {
    with_view(|view, cx| {
        view.range_gesture(
            RangeGesture::Begin {
                anchor: LineAnchor { file: 0, hunk: 0, index: 0 },
                extend: false,
            },
            cx,
        );
        view.sync_escape_watch(cx);
        assert!(view.escape_watch.is_some());
        view.end_gesture(cx);
        assert!(!view.range_held());
        assert!(view.escape_watch.is_none());
    });
}

#[test]
fn failed_save_keeps_the_composer_in_its_visible_file_and_mode() {
    with_view(|view, cx| {
        saving(view, ComposerSurface::Diff);
        view.select(1, cx);
        view.refresh(cx);
        view.set_mode(ReviewMode::Constellation, cx);
        assert!(
            view.drafts
                .finish_save(Err(Error::Validation { reason: "save failed".into() }))
                .is_err()
        );
        view.drafts_changed();
        assert_eq!(view.model.selected_file().unwrap().path, PATH);
        assert_eq!(view.mode, ReviewMode::Files);
        let composer = view.drafts.diff_composer().unwrap();
        assert_eq!(composer.body(), TEXT);
        assert!(!composer.saving());
    });
}

#[test]
fn missing_analysis_file_reports_one_refusal_after_files_settle() {
    with_view(|view, cx| {
        let manifest = shared_types::ReviewAnalysisManifest {
            schema_version: String::new(),
            generation: "analysis".into(),
            scope: ReviewAnalysisScope {
                provider_kind: shared_types::provider::ProviderKind::GitHub,
                provider_account_id: "account".into(),
                provider_repository_id: "repo".into(),
                pull_request_id: "pr".into(),
                base_oid: "base".into(),
                head_oid: "head".into(),
            },
            intent: "intent".into(),
            summary: String::new(),
            confidence: None,
            order_rule_version: 1,
            order_rule_digest: String::new(),
            relations_truncated: false,
            stack_ids: Vec::new(),
            stack_summaries: Vec::new(),
            file_ids: Vec::new(),
            file_tree_stack_ids: Vec::new(),
            pending_stack_ids: Vec::new(),
            complete: true,
        };
        let mut analysis = ReviewIntent::from_manifest(&manifest, ReviewGroups::default());
        analysis.groups.push(crate::model::ReviewGroupRow {
            order: 1,
            title: "group".into(),
            why: String::new(),
            paths: vec!["missing.rs".into()],
        });
        view.analysis = Some(analysis);
        view.files_settled = false;
        view.load_dependencies(cx);
        assert!(view.analysis.is_some());
        view.files_settled = true;
        view.load_dependencies(cx);
        view.load_dependencies(cx);
        assert!(view.analysis.is_none());
        let errors = view.messages.read(cx).entries();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].summary.as_ref(), copy::CONSTELLATION_LOAD_FAILED);
    });
}
