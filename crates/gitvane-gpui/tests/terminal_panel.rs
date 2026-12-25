use std::path::PathBuf;

use gitvane_gpui::element_ids::{
    TERMINAL_CLOSE_TAB_SELECTOR, TERMINAL_FOOTER_TOGGLE_ID, TERMINAL_PANEL_SELECTOR, tab_close_id,
    terminal_footer_tab_count_id, terminal_tab_close_id,
};
use gitvane_gpui::model::TerminalOpenRequest;
use gitvane_terminal::GridSize;
use gpui::TestAppContext;
use tokio::runtime::Runtime;

use crate::{click_support, repository_mount, support};

const REPOSITORY_TAB_INDEX: usize = 0;

fn probe_request() -> TerminalOpenRequest {
    TerminalOpenRequest {
        directory: PathBuf::from("."),
        size: GridSize { columns: 80, rows: 24, cell_width: 8, cell_height: 16 },
        descriptor_limit: None,
        environment: Vec::new(),
        shell: Some(PathBuf::from("/bin/sh")),
    }
}

fn first_terminal_tab_close_selector() -> String {
    let mut probe = gitvane_gpui::model::TerminalTabs::new();
    let id = probe.open(probe_request()).expect("probe tab opens");
    terminal_tab_close_id(id).to_string()
}

fn fixture() -> (Runtime, tempfile::TempDir) {
    let root = tempfile::tempdir().expect("root");
    let repository = repository_mount::init_repository(root.path());
    repository_mount::commit_files(
        &repository,
        &[("README.md".to_owned(), "hello".to_owned())],
        "init",
    );
    (Runtime::new().expect("tokio runtime"), root)
}

#[test]
fn terminal_panel_toggles_open_and_closed() {
    let (tokio, root) = fixture();
    let mut cx = TestAppContext::single();
    cx.executor().allow_parking();
    let (_shell, _dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());

    assert!(support::bounds(window, TERMINAL_PANEL_SELECTOR.to_owned()).is_none());

    repository_mount::wait_until(window, "terminal footer toggle never appeared", |window| {
        support::bounds(window, TERMINAL_FOOTER_TOGGLE_ID.to_owned()).is_some()
    });
    click_support::click(window, TERMINAL_FOOTER_TOGGLE_ID.to_owned());
    repository_mount::wait_until(window, "terminal panel never opened", |window| {
        support::bounds(window, TERMINAL_PANEL_SELECTOR.to_owned()).is_some()
    });

    click_support::click(window, TERMINAL_FOOTER_TOGGLE_ID.to_owned());
    repository_mount::wait_until(window, "terminal panel never closed", |window| {
        support::bounds(window, TERMINAL_PANEL_SELECTOR.to_owned()).is_none()
    });
}

#[test]
fn an_idle_terminal_tab_closes_without_a_confirmation() {
    let (tokio, root) = fixture();
    let mut cx = TestAppContext::single();
    cx.executor().allow_parking();
    let (_shell, _dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());

    repository_mount::wait_until(window, "terminal footer toggle never appeared", |window| {
        support::bounds(window, TERMINAL_FOOTER_TOGGLE_ID.to_owned()).is_some()
    });
    click_support::click(window, TERMINAL_FOOTER_TOGGLE_ID.to_owned());
    repository_mount::wait_until(window, "terminal panel never opened", |window| {
        support::bounds(window, TERMINAL_PANEL_SELECTOR.to_owned()).is_some()
    });

    click_support::click(window, first_terminal_tab_close_selector());
    repository_mount::wait_until(window, "an idle tab never closed", |window| {
        support::bounds(window, TERMINAL_PANEL_SELECTOR.to_owned()).is_none()
    });
    assert!(support::bounds(window, TERMINAL_CLOSE_TAB_SELECTOR.to_owned()).is_none());
}

#[test]
fn closing_a_repository_tab_ends_its_terminal_tabs() {
    let (tokio, root) = fixture();
    let mut cx = TestAppContext::single();
    cx.executor().allow_parking();
    let (_shell, _dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());

    repository_mount::wait_until(window, "terminal footer toggle never appeared", |window| {
        support::bounds(window, TERMINAL_FOOTER_TOGGLE_ID.to_owned()).is_some()
    });
    click_support::click(window, TERMINAL_FOOTER_TOGGLE_ID.to_owned());
    repository_mount::wait_until(window, "terminal panel never opened", |window| {
        support::bounds(window, TERMINAL_PANEL_SELECTOR.to_owned()).is_some()
    });
    repository_mount::wait_until(window, "the opened terminal tab was never counted", |window| {
        support::bounds(window, terminal_footer_tab_count_id(1)).is_some()
    });

    click_support::click(window, tab_close_id(REPOSITORY_TAB_INDEX).to_string());
    repository_mount::wait_until(
        window,
        "the terminal panel outlived its closed repository",
        |window| support::bounds(window, TERMINAL_PANEL_SELECTOR.to_owned()).is_none(),
    );
    repository_mount::wait_until(
        window,
        "the closed repository's terminal tab was never ended",
        |window| support::bounds(window, terminal_footer_tab_count_id(0)).is_some(),
    );
}
