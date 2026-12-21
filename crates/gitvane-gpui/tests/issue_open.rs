use std::{cell::RefCell, rc::Rc, sync::Arc};

use gpui::{AppContext, Context, Entity, TestAppContext};
use shared_types::provider::ProviderReferenceOutcome;
use shared_types::recent_repositories::RecentRepositoryProfile;
use shared_types::{IssueDetails, TrackerConnection, TrackerIssuePreview, TrackerSource};
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

use gitvane_core::issue_intake::{IssueCursor, IssueListing};
use gitvane_gpui::jobs::BackgroundJobs;
use gitvane_gpui::managed::ManagedBackend;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{
    CardTarget, CardView, CommitDrafts, IssuesAction, ProviderReference, RepositorySubview,
};
use gitvane_gpui::molecules::IssueClick;
use gitvane_gpui::runtime::RepositoryRuntime;
use gitvane_gpui::views::{RepositoryHeader, RepositoryView};

const ISSUE: &str = "NGG-4283";
const MISSING: &str = "NGG-999999";

fn with_repository(
    run: impl FnOnce(&mut RepositoryView, &mut Context<RepositoryView>),
) -> Option<String> {
    with_repository_app(|repository, _, cx| repository.update(cx, run))
}

pub(super) fn with_repository_app(
    run: impl FnOnce(Entity<RepositoryView>, Entity<MessageCentre>, &mut TestAppContext),
) -> Option<String> {
    let root = tempfile::tempdir().expect("temporary directory");
    let runtime = Runtime::new().expect("runtime");
    let _runtime_guard = runtime.enter();
    let database = Arc::new(store::open_app_sql_store(root.path()).expect("store"));
    let session = Arc::new(
        DashboardSession::open(
            Arc::clone(&database),
            RecentRepositoryProfile::Development,
            Arc::new(UnsupportedRemoteReopener),
        )
        .expect("session"),
    );
    let tracker = TrackerConnection {
        connection_id: "yt".into(),
        base_url: "https://tracker.example.com/".into(),
        label: "Tracker".into(),
        source: TrackerSource::YouTrack,
    };
    store::put_tracker_connection(&database, &tracker).expect("tracker");
    let environment = gitvane_core::provider_environment::ProviderEnvironment::from_store(
        Arc::clone(&database),
        providers::transport::SpendCaller::ManualRefresh,
    )
    .expect("environment");
    let managed = ManagedBackend::new(
        runtime.handle().clone(),
        database,
        Arc::clone(environment.provider()),
        root.path().to_path_buf(),
    );
    let backend = RepositoryRuntime::new(runtime.handle().clone(), session);
    let mut cx = TestAppContext::single();
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    let messages = cx.new(|_| MessageCentre::new());
    let jobs = cx.new(|_| BackgroundJobs::new());
    let repository = cx.new(|cx| {
        let mut view = RepositoryView::new(
            backend,
            root.path().to_path_buf(),
            RepositoryHeader { label: ISSUE.into(), location: None, recents: Vec::new() },
            messages.clone(),
            jobs,
            Rc::new(RefCell::new(CommitDrafts::default())),
            cx,
        );
        view.attach_managed(managed, cx);
        view
    });
    let url = "https://tracker.example.com/issue/ngg-4283/Open-issue";
    let mut resolved = false;
    for _ in 0..200 {
        cx.run_until_parked();
        resolved = repository.read_with(&cx, |view, _| {
            assert_eq!(view.subview(), RepositorySubview::History);
            assert_eq!(view.issues.visible().len(), 0);
            view.markdown_link_target(url).is_some()
        });
        if resolved {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(resolved, "tracker registry must load before visiting Issues");
    repository.update(&mut cx, |view, cx| {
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
                connections: vec![tracker],
                linked: true,
                failures: Vec::new(),
                stale: false,
                cursor: IssueCursor::new(),
            },
            false
        ));
        assert_eq!(view.issues.visible().len(), 1);
    });
    run(repository, messages, &mut cx);
    cx.opened_url()
}

#[test]
fn production_issue_navigation_preserves_details_and_separates_browser_from_preview_and_open() {
    let opened_url = with_repository(|view, cx| {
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
        view.open_issue(ISSUE, IssueClick::Navigate, Default::default(), cx);
        assert!(view.issues.detail_expanded());
        assert_eq!(view.issues.selected().expect("selected").issue_id, ISSUE);
        assert!(!view.issues.write_busy());
    });
    assert_eq!(opened_url, None);
    let _ = with_repository(|view, cx| {
        view.issues_action(IssuesAction::SetDetailMenu(true), cx);
        assert!(view.issues.detail_menu_open());
        view.issues_action(IssuesAction::OpenInBrowser(0), cx);
        assert!(view.issues.write_busy());
        assert!(!view.issues.detail_menu_open());
    });
}

#[test]
fn pull_request_card_opens_in_app_without_navigating_to_an_issue_or_browser() {
    let opened_url = with_repository(|view, cx| {
        let reference: ProviderReferenceOutcome = serde_json::from_value(serde_json::json!({
            "kind": "pullRequest",
            "request": {
                "id": "572", "number": 572, "title": "Fix issue opening", "body": "",
                "state": "open", "draft": false, "author": "ada",
                "sourceBranch": "fix", "targetBranch": "main", "headOid": "a".repeat(40),
                "fromFork": false, "webUrl": "https://github.com/acme/widgets/pull/572",
                "updatedAt": ""
            },
            "diagnostics": []
        }))
        .expect("pull request reference");
        let card = CardView::of(&ProviderReference::Preview(Box::new(reference)), "#572")
            .expect("pull request card");
        assert_eq!(card.target, CardTarget::PullRequest(572));
        view.issues_action(IssuesAction::OpenIssue(0), cx);
        assert!(view.issues.detail_expanded());
        view.open_issue("#572", IssueClick::OpenCard(card.target), Default::default(), cx);
        assert_eq!(view.subview(), RepositorySubview::PullRequests);
        assert_eq!(view.issues.selected().expect("issue selection preserved").issue_id, ISSUE);
        assert!(view.issues.detail_expanded());
        assert!(view.issues.clear_request().is_none());
    });
    assert_eq!(opened_url, None);
}

#[test]
fn unlisted_tracker_reference_opens_in_app_without_opening_a_url() {
    let opened_url = with_repository(|view, cx| {
        assert_eq!(view.issues.visible().len(), 1);
        assert!(view.issues.visible().iter().all(|issue| issue.issue_id != MISSING));
        let mut reference = view.issues.visible()[0].clone();
        reference.issue_id = MISSING.into();
        view.open_tracker_reference(reference, cx);
        assert!(view.issues.detail_expanded());
        assert_eq!(view.issues.selected().expect("reference selected").issue_id, MISSING);
        assert!(view.issues.clear_request().is_none());
        assert!(!view.issues.write_busy());
    });
    assert_eq!(opened_url, None);
}

#[test]
fn markdown_tracker_link_opens_the_issue_in_app_without_opening_a_browser() {
    let opened = with_repository(|view, cx| {
        let target = view
            .markdown_link_target(
                "https://tracker.example.com/issue/ngg-4283/Open-issue?tab=comments#reply",
            )
            .expect("connected tracker target");
        view.open_issue("", IssueClick::OpenCard(target), Default::default(), cx);
        assert_eq!(view.subview(), RepositorySubview::Issues);
        assert!(view.issues.detail_expanded());
        let selected = view.issues.selected().expect("selected issue");
        assert_eq!(selected.issue_id, ISSUE);
        view.issues.set_scope(gitvane_gpui::model::IssueFilter::Assigned);
        assert_eq!(view.issues.visible().len(), 0);
        assert_eq!(
            view.markdown_link_target("https://tracker.example.com/issue/ngg-4283/Open-issue"),
            Some(CardTarget::Reference(ISSUE.into()))
        );
        assert_eq!(view.markdown_link_target("https://unconnected.example/issue/NGG-4283"), None);
    });
    assert_eq!(opened, None);
}
