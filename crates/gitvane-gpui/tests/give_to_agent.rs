use std::path::Path;

use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    AGENT_MODE_FLOWS_ID, FLOW_RUN_DIALOG_SELECTOR, FLOW_RUN_ID, RAIL_AGENTS_ID,
};
use gitvane_gpui::model::{AgentTaskDraft, IssueTicket, TaskField};
use gpui::{TestAppContext, VisualTestContext};

use crate::click_support::click;
use crate::repository_mount::{self, wait_until};
use crate::support;

fn committed_repository(root: &Path) {
    let repository = repository_mount::init_repository(root);
    let files = [("file.txt".to_owned(), "content\n".to_owned())];
    repository_mount::commit_files(&repository, &files, "initial");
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
fn a_ticket_fills_the_agent_form_once_its_description_is_there() {
    let long = "one\ntwo\nthree\nfour\nfive";
    let mut filled = AgentTaskDraft::for_ticket(&IssueTicket {
        repository: Path::new("/repository").to_owned(),
        key: "PROJ-1".to_owned(),
        summary: "Alpha".to_owned(),
        description: None,
        describing: true,
    });
    assert_eq!(filled.text(TaskField::Title), "PROJ-1: Alpha");
    assert_eq!(filled.blocker(), Some(copy::AGENT_TASK_LOADING_DESCRIPTION));
    filled.described("PROJ-1", Some(Some(long.to_owned())));
    assert_eq!(filled.text(TaskField::Instructions), long);
}

#[test]
fn a_ticket_can_start_with_its_title_once_the_description_could_not_be_loaded() {
    let mut draft = AgentTaskDraft::for_ticket(&IssueTicket {
        repository: Path::new("/repository").to_owned(),
        key: "PROJ-1".to_owned(),
        summary: "Alpha".to_owned(),
        description: None,
        describing: true,
    });
    draft.described("PROJ-1", None);
    assert_eq!(draft.blocker(), None);
    assert!(draft.description_failed());
    assert_eq!(draft.retry_description().as_deref(), Some("PROJ-1"));
    assert_eq!(draft.blocker(), Some(copy::AGENT_TASK_LOADING_DESCRIPTION));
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
