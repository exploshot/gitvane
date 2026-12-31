use std::path::Path;

use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    AGENT_ACCESS_CHOICE_MODAL_SELECTOR, AGENT_MODE_FLOWS_ID, AGENT_TASK_DIALOG_SELECTOR,
    AGENT_TASK_INSTRUCTIONS_ID, AGENT_TASK_START_ID, FLOW_RUN_DIALOG_SELECTOR, FLOW_RUN_ID,
    ISSUE_DETAIL_AGENT_ID, RAIL_AGENTS_ID,
};
use gitvane_gpui::model::{AgentTaskDraft, IssueTicket, RepositorySubview, TaskField};
use gpui::{TestAppContext, VisualTestContext};
use shared_types::{
    RepositoryTrackerBinding, TrackerConnection, TrackerIssuePreview, TrackerProject,
    TrackerSource, TrackerStateCategory,
};

use crate::click_support::click;
use crate::repository_mount::{self, wait_until};
use crate::support;

const CONNECTION: &str = "yt";

fn ticket() -> TrackerIssuePreview {
    TrackerIssuePreview {
        connection_id: CONNECTION.to_owned(),
        issue_id: "PROJ-1".to_owned(),
        summary: "Alpha".to_owned(),
        project: TrackerProject { key: "PROJ".to_owned(), name: "PROJ".to_owned(), icon: None },
        issue_type: None,
        state: None,
        state_category: TrackerStateCategory::Open,
        priority: None,
        assignees: Vec::new(),
        labels: Vec::new(),
        more_assignees: false,
        more_labels: false,
        due_date_millis: None,
        resolved_at_millis: None,
        description_excerpt: Some("Make alpha work".to_owned()),
        reporter: None,
        created_at_millis: None,
        updated_at_millis: None,
        linked_issues: Vec::new(),
        subtask_progress: None,
        estimate_minutes: None,
        spent_minutes: None,
        comment_count: None,
        latest_comment: None,
        details: None,
    }
}

fn committed_repository(root: &Path) -> std::path::PathBuf {
    let repository = repository_mount::init_repository(root);
    let files = [("file.txt".to_owned(), "content\n".to_owned())];
    repository_mount::commit_files(&repository, &files, "initial");
    repository
}

fn click_until(window: &mut VisualTestContext, pressed: &str, shown: &str) {
    wait_until(window, shown, |window| {
        if support::bounds(window, pressed.to_owned()).is_some()
            && support::bounds(window, shown.to_owned()).is_none()
        {
            click(window, pressed.to_owned());
        }
        support::redraw(window);
        support::bounds(window, shown.to_owned()).is_some()
    });
}

#[test]
fn give_to_agent_opens_the_filled_form_and_start_asks_for_the_agent_choice() {
    let mut single = TestAppContext::single();
    let cx = &mut single;
    cx.executor().allow_parking();
    let tokio = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("runtime");
    let directory = tempfile::tempdir().expect("directory");
    let root = directory.path().canonicalize().expect("root");
    let repository = committed_repository(&root);
    let (shell, window, _, store) = repository_mount::mount_with_engine(cx, &tokio, &root);
    let connection = TrackerConnection {
        connection_id: CONNECTION.to_owned(),
        base_url: "https://tracker.example.com/".to_owned(),
        label: "Tracker".to_owned(),
        source: TrackerSource::YouTrack,
    };
    store::put_tracker_connection(&store, &connection).expect("connection");
    let binding = RepositoryTrackerBinding {
        repository_path: repository.to_str().expect("path").to_owned(),
        connection_id: CONNECTION.to_owned(),
        prefixes: vec!["PROJ".to_owned()],
    };
    store::put_repository_tracker_binding(&store, &binding).expect("binding");
    let view = shell
        .read_with(window, |shell, _| shell.repository_view().cloned())
        .expect("repository view");
    view.update(window, |view, cx| view.show_subview(RepositorySubview::Issues, cx));
    wait_until(window, "the issue is not opened", |window| {
        view.update(window, |view, cx| view.open_tracker_reference(ticket(), cx));
        support::redraw(window);
        support::bounds(window, ISSUE_DETAIL_AGENT_ID.to_owned()).is_some()
    });

    let long = "one\ntwo\nthree\nfour\nfive";
    let mut filled = AgentTaskDraft::for_ticket(&IssueTicket {
        repository,
        key: "PROJ-1".to_owned(),
        summary: "Alpha".to_owned(),
        description: None,
        describing: true,
    });
    assert_eq!(filled.text(TaskField::Title), "PROJ-1: Alpha");
    assert_eq!(filled.blocker(), Some(copy::AGENT_TASK_LOADING_DESCRIPTION));
    filled.described("PROJ-1", Some(long.to_owned()));
    assert_eq!(filled.text(TaskField::Instructions), long);
    click_until(window, ISSUE_DETAIL_AGENT_ID, AGENT_TASK_DIALOG_SELECTOR);
    click(window, AGENT_TASK_INSTRUCTIONS_ID.to_owned());
    window.simulate_input("Make alpha work");
    click_until(window, AGENT_TASK_START_ID, AGENT_ACCESS_CHOICE_MODAL_SELECTOR);
}

#[test]
fn run_flow_without_an_agent_choice_opens_quietly() {
    let mut single = TestAppContext::single();
    let cx = &mut single;
    cx.executor().allow_parking();
    let tokio = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("runtime");
    let directory = tempfile::tempdir().expect("directory");
    let root = directory.path().canonicalize().expect("root");
    committed_repository(&root);
    let (_shell, window, messages, _) = repository_mount::mount_with_engine(cx, &tokio, &root);
    support::install_shortcuts(window);

    click(window, RAIL_AGENTS_ID.to_owned());
    click_until(window, AGENT_MODE_FLOWS_ID, FLOW_RUN_ID);
    click_until(window, FLOW_RUN_ID, FLOW_RUN_DIALOG_SELECTOR);

    let reported = repository_mount::polled(window, |window| {
        messages.read_with(window, |messages, _| !messages.entries().is_empty())
    });
    let summaries: Vec<_> = messages.read_with(window, |messages, _| {
        messages.entries().iter().map(|entry| entry.summary.clone()).collect()
    });
    assert!(!reported, "{summaries:?}");
}
