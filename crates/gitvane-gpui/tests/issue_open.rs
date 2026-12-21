use std::{cell::RefCell, rc::Rc, sync::Arc};

use gpui::{AppContext, Context, TestAppContext};
use shared_types::recent_repositories::RecentRepositoryProfile;
use shared_types::{IssueDetails, TrackerConnection, TrackerIssuePreview, TrackerSource};
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

use gitvane_core::issue_intake::{IssueCursor, IssueListing};
use gitvane_gpui::jobs::BackgroundJobs;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{CommitDrafts, IssuesAction, RepositorySubview};
use gitvane_gpui::molecules::IssueClick;
use gitvane_gpui::runtime::RepositoryRuntime;
use gitvane_gpui::views::{RepositoryHeader, RepositoryView};

const ISSUE: &str = "NGG-4283";
const MISSING: &str = "NGG-999999";

fn with_repository(run: impl FnOnce(&mut RepositoryView, &mut Context<RepositoryView>)) {
    let root = tempfile::tempdir().expect("temporary directory");
    let runtime = Runtime::new().expect("runtime");
    let _runtime_guard = runtime.enter();
    let database = Arc::new(store::open_app_sql_store(root.path()).expect("store"));
    let session = Arc::new(
        DashboardSession::open(
            database,
            RecentRepositoryProfile::Development,
            Arc::new(UnsupportedRemoteReopener),
        )
        .expect("session"),
    );
    let backend = RepositoryRuntime::new(runtime.handle().clone(), session);
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let messages = cx.new(|_| MessageCentre::new());
    let jobs = cx.new(|_| BackgroundJobs::new());
    let repository = cx.new(|cx| {
        let mut view = RepositoryView::new(
            backend,
            root.path().to_path_buf(),
            RepositoryHeader { label: ISSUE.into(), location: None, recents: Vec::new() },
            messages,
            jobs,
            Rc::new(RefCell::new(CommitDrafts::default())),
            cx,
        );
        view.show_subview(RepositorySubview::Issues, cx);
        let generation = view.issues.begin_refresh();
        let issue: TrackerIssuePreview = serde_json::from_value(serde_json::json!({
            "connectionId": "yt", "issueId": ISSUE, "summary": "Open issue",
            "project": {"key": "NGG", "name": "NGG"}, "stateCategory": "open",
            "assignees": [], "labels": [], "linkedIssues": []
        }))
        .expect("issue fixture");
        assert!(view.issues.apply(
            generation,
            IssueListing {
                issues: vec![issue],
                connections: vec![TrackerConnection {
                    connection_id: "yt".into(),
                    base_url: "https://tracker.example.com/".into(),
                    label: "Tracker".into(),
                    source: TrackerSource::YouTrack,
                }],
                linked: true,
                failures: Vec::new(),
                stale: false,
                cursor: IssueCursor::new(),
            },
            false
        ));
        assert_eq!(view.issues.visible().len(), 1);
        view
    });
    repository.update(&mut cx, run);
}

#[test]
fn production_issue_navigation_preserves_details_and_separates_browser_from_preview_and_open() {
    with_repository(|view, cx| {
        let (generation, _) = view.issues.select(0).expect("description read");
        let mut detail = view.issues.visible()[0].clone();
        let details: IssueDetails = serde_json::from_value(serde_json::json!({
            "description": "Full body beyond the list excerpt",
            "comments": [{"body": "A reply with **Markdown**", "author": "ada", "createdAtMillis": 42}]
        })).expect("issue details");
        detail.details = Some(details.clone());
        assert!(view.issues.settle_description(generation, Some(Box::new(detail))));
        view.issues_action(IssuesAction::SelectIssue(0), cx);
        assert!(!view.issues.detail_expanded());
        view.issues_action(IssuesAction::OpenIssue(0), cx);
        assert!(view.issues.detail_expanded());
        assert!(!view.issues.write_busy());
        let visible = view.issues.visible();
        assert_eq!(visible.len(), 1);
        assert_eq!(view.issues.detail_issue(visible[0]).details.as_ref(), Some(&details));
        view.open_issue(MISSING, IssueClick::Navigate, Default::default(), cx);
        assert!(view.issues.selected().is_none());
        assert!(!view.issues.detail_expanded());
        assert!(view.issues.clear_request().is_none());
        view.issues_action(IssuesAction::SelectIssue(0), cx);
        assert!(view.issues.selected().is_some());
        assert!(!view.issues.detail_expanded());
        view.open_issue(ISSUE, IssueClick::Navigate, Default::default(), cx);
        assert!(view.issues.detail_expanded());
        assert_eq!(view.issues.selected().expect("selected").issue_id, ISSUE);
        assert!(!view.issues.write_busy());
        view.issues_action(IssuesAction::SetDetailMenu(true), cx);
        assert!(view.issues.detail_menu_open());
        view.issues_action(IssuesAction::OpenInBrowser(0), cx);
        assert!(view.issues.write_busy());
        assert!(!view.issues.detail_menu_open());
    });
}
