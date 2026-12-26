use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    COMPOSER_SUMMARY_ID, RAIL_FEEDBACK_ID, REPO_PR_LOCAL_OPEN_ID, REPO_PR_LOCAL_TITLE_ID,
    REVIEW_UNSENT_CONFIRMATION, TERMINAL_CLOSE_TAB_CONFIRMATION, TERMINAL_FOOTER_TOGGLE_ID,
    TERMINAL_PANEL_SELECTOR, TERMINAL_PASTE_SELECTOR, TERMINAL_QUIT_CONFIRMATION, tab_close_id,
    terminal_footer_tab_count_id, terminal_surface_content_id, terminal_tab_close_id,
};
use gitvane_gpui::model::{RepositorySubview, TerminalOpenRequest};
use gitvane_gpui::quit::QuitApplication;
use gitvane_terminal::{GridSize, KeyCode, KeyModifiers, KeyPress, Session};
use gpui::{ClipboardItem, TestAppContext};
use tokio::runtime::Runtime;

use crate::{click_support, repository_mount, support};

const REPOSITORY_TAB_INDEX: usize = 0;
const BUSY_POLL_BUDGET: Duration = Duration::from_secs(5);

fn make_busy(session: &Session) {
    run_until_busy(session, "sleep 60");
}

pub(crate) fn run_until_busy(session: &Session, command: &str) {
    session.send_text(command, true).expect("text is accepted as input");
    session
        .send_key(KeyPress { code: KeyCode::Enter, modifiers: KeyModifiers::default() })
        .expect("enter is accepted as input");
    let deadline = Instant::now() + BUSY_POLL_BUDGET;
    while Instant::now() < deadline && !matches!(session.running_program(), Ok(Some(_))) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        matches!(session.running_program(), Ok(Some(_))),
        "sleep never became the foreground program"
    );
}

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

fn first_terminal_surface_content_selector() -> String {
    let mut probe = gitvane_gpui::model::TerminalTabs::new();
    let id = probe.open(probe_request()).expect("probe tab opens");
    terminal_surface_content_id(id).to_string()
}

fn paste_shortcut() -> &'static str {
    if cfg!(target_os = "macos") { "cmd-v" } else { "ctrl-shift-v" }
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
    assert!(support::bounds(window, TERMINAL_CLOSE_TAB_CONFIRMATION.selector.to_owned()).is_none());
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

#[test]
fn a_busy_terminal_tab_asks_before_it_closes() {
    let (tokio, root) = fixture();
    let mut cx = TestAppContext::single();
    support::install_shortcuts(&mut cx);
    cx.executor().allow_parking();
    let tracker: Rc<RefCell<Vec<Session>>> = Rc::new(RefCell::new(Vec::new()));
    let (_shell, _dashboard, window) = repository_mount::mount_with_terminal_sessions(
        &mut cx,
        &tokio,
        root.path(),
        Rc::clone(&tracker),
    );

    repository_mount::wait_until(window, "terminal footer toggle never appeared", |window| {
        support::bounds(window, TERMINAL_FOOTER_TOGGLE_ID.to_owned()).is_some()
    });
    click_support::click(window, TERMINAL_FOOTER_TOGGLE_ID.to_owned());
    repository_mount::wait_until(window, "terminal panel never opened", |window| {
        support::bounds(window, TERMINAL_PANEL_SELECTOR.to_owned()).is_some()
    });
    repository_mount::wait_until(window, "the terminal session was never tracked", |_window| {
        !tracker.borrow().is_empty()
    });

    let session = tracker.borrow()[0].clone();
    make_busy(&session);

    click_support::click(window, first_terminal_tab_close_selector());
    repository_mount::wait_until(window, "the busy-tab question never appeared", |window| {
        support::bounds(window, TERMINAL_CLOSE_TAB_CONFIRMATION.selector.to_owned()).is_some()
    });
    assert!(support::bounds(window, TERMINAL_PANEL_SELECTOR.to_owned()).is_some());

    window.simulate_keystrokes("escape");
    repository_mount::wait_until(window, "escape never answered the question", |window| {
        support::bounds(window, TERMINAL_CLOSE_TAB_CONFIRMATION.selector.to_owned()).is_none()
    });
    assert!(support::bounds(window, TERMINAL_PANEL_SELECTOR.to_owned()).is_some());

    click_support::click(window, first_terminal_tab_close_selector());
    repository_mount::wait_until(window, "the question never came back", |window| {
        support::bounds(window, TERMINAL_CLOSE_TAB_CONFIRMATION.selector.to_owned()).is_some()
    });
    click_support::click(window, TERMINAL_CLOSE_TAB_CONFIRMATION.confirm_id.to_owned());
    repository_mount::wait_until(window, "the tab never closed after confirmation", |window| {
        support::bounds(window, TERMINAL_PANEL_SELECTOR.to_owned()).is_none()
    });
}

#[test]
fn a_repository_tab_asks_about_its_busy_terminal_while_the_panel_is_closed() {
    let (tokio, root) = fixture();
    let mut cx = TestAppContext::single();
    cx.executor().allow_parking();
    let tracker: Rc<RefCell<Vec<Session>>> = Rc::new(RefCell::new(Vec::new()));
    let (_shell, _dashboard, window) = repository_mount::mount_with_terminal_sessions(
        &mut cx,
        &tokio,
        root.path(),
        Rc::clone(&tracker),
    );

    repository_mount::wait_until(window, "terminal footer toggle never appeared", |window| {
        support::bounds(window, TERMINAL_FOOTER_TOGGLE_ID.to_owned()).is_some()
    });
    click_support::click(window, TERMINAL_FOOTER_TOGGLE_ID.to_owned());
    repository_mount::wait_until(window, "terminal panel never opened", |window| {
        support::bounds(window, TERMINAL_PANEL_SELECTOR.to_owned()).is_some()
    });
    repository_mount::wait_until(window, "the terminal session was never tracked", |_window| {
        !tracker.borrow().is_empty()
    });

    let session = tracker.borrow()[0].clone();
    make_busy(&session);

    click_support::click(window, TERMINAL_FOOTER_TOGGLE_ID.to_owned());
    repository_mount::wait_until(window, "the terminal panel never closed", |window| {
        support::bounds(window, TERMINAL_PANEL_SELECTOR.to_owned()).is_none()
    });

    click_support::click(window, tab_close_id(REPOSITORY_TAB_INDEX).to_string());
    repository_mount::wait_until(window, "the repository tab closed without a word", |window| {
        support::bounds(window, TERMINAL_CLOSE_TAB_CONFIRMATION.selector.to_owned()).is_some()
    });
    click_support::click(window, TERMINAL_CLOSE_TAB_CONFIRMATION.confirm_id.to_owned());
    repository_mount::wait_until(window, "the repository tab never closed", |window| {
        support::bounds(window, tab_close_id(REPOSITORY_TAB_INDEX).to_string()).is_none()
    });
}

#[test]
fn quitting_with_a_busy_terminal_asks_first() {
    let (tokio, root) = fixture();
    let mut cx = TestAppContext::single();
    cx.executor().allow_parking();
    let tracker: Rc<RefCell<Vec<Session>>> = Rc::new(RefCell::new(Vec::new()));
    let (_shell, _dashboard, window) = repository_mount::mount_with_terminal_sessions(
        &mut cx,
        &tokio,
        root.path(),
        Rc::clone(&tracker),
    );

    repository_mount::wait_until(window, "terminal footer toggle never appeared", |window| {
        support::bounds(window, TERMINAL_FOOTER_TOGGLE_ID.to_owned()).is_some()
    });
    click_support::click(window, TERMINAL_FOOTER_TOGGLE_ID.to_owned());
    repository_mount::wait_until(window, "terminal panel never opened", |window| {
        support::bounds(window, TERMINAL_PANEL_SELECTOR.to_owned()).is_some()
    });
    repository_mount::wait_until(window, "the terminal session was never tracked", |_window| {
        !tracker.borrow().is_empty()
    });

    let session = tracker.borrow()[0].clone();
    make_busy(&session);

    window.dispatch_action(QuitApplication);
    window.run_until_parked();
    repository_mount::wait_until(window, "the quit question never appeared", |window| {
        support::bounds(window, TERMINAL_QUIT_CONFIRMATION.selector.to_owned()).is_some()
    });
    assert!(support::bounds(window, TERMINAL_PANEL_SELECTOR.to_owned()).is_some());

    click_support::click(window, TERMINAL_QUIT_CONFIRMATION.cancel_id.to_owned());
    repository_mount::wait_until(window, "the quit question never went away", |window| {
        support::bounds(window, TERMINAL_QUIT_CONFIRMATION.selector.to_owned()).is_none()
    });
    click_support::click(window, first_terminal_tab_close_selector());
    repository_mount::wait_until(window, "the busy-tab question never appeared", |window| {
        support::bounds(window, TERMINAL_CLOSE_TAB_CONFIRMATION.selector.to_owned()).is_some()
    });
    window.dispatch_action(QuitApplication);
    repository_mount::wait_until(window, "quitting never replaced the open question", |window| {
        support::bounds(window, TERMINAL_QUIT_CONFIRMATION.selector.to_owned()).is_some()
            && support::bounds(window, TERMINAL_CLOSE_TAB_CONFIRMATION.selector.to_owned())
                .is_none()
    });
}

#[test]
fn one_quit_question_lists_unsent_text_and_running_programs_and_cancel_keeps_both() {
    let (tokio, root) = fixture();
    let mut cx = TestAppContext::single();
    cx.executor().allow_parking();
    let tracker: Rc<RefCell<Vec<Session>>> = Rc::new(RefCell::new(Vec::new()));
    let (_shell, _dashboard, window) = repository_mount::mount_with_terminal_sessions(
        &mut cx,
        &tokio,
        root.path(),
        Rc::clone(&tracker),
    );

    repository_mount::wait_until(window, "the commit composer never appeared", |window| {
        support::bounds(window, COMPOSER_SUMMARY_ID.to_owned()).is_some()
    });
    click_support::click(window, COMPOSER_SUMMARY_ID.to_owned());
    window.simulate_input("half a message");
    click_support::click(window, TERMINAL_FOOTER_TOGGLE_ID.to_owned());
    repository_mount::wait_until(window, "the terminal session was never tracked", |_window| {
        !tracker.borrow().is_empty()
    });
    let session = tracker.borrow()[0].clone();
    make_busy(&session);

    for _ in 0..2 {
        window.dispatch_action(QuitApplication);
        repository_mount::wait_until(window, "the quit question never appeared", |window| {
            support::bounds(window, TERMINAL_QUIT_CONFIRMATION.selector.to_owned()).is_some()
        });
        assert!(support::bounds(window, REVIEW_UNSENT_CONFIRMATION.selector.to_owned()).is_none());
        click_support::click(window, TERMINAL_QUIT_CONFIRMATION.cancel_id.to_owned());
        repository_mount::wait_until(window, "the quit question never went away", |window| {
            support::bounds(window, TERMINAL_QUIT_CONFIRMATION.selector.to_owned()).is_none()
        });
        assert!(matches!(session.running_program(), Ok(Some(_))), "cancel ended the program");
    }
}

#[test]
fn opening_feedback_blanks_the_terminal_picture() {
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

    repository_mount::wait_until(window, "the terminal content never appeared", |window| {
        support::bounds(window, first_terminal_surface_content_selector()).is_some()
    });

    click_support::click(window, RAIL_FEEDBACK_ID.to_owned());
    repository_mount::wait_until(window, "the terminal picture was never blanked", |window| {
        support::bounds(window, TERMINAL_PANEL_SELECTOR.to_owned()).is_some()
            && support::bounds(window, first_terminal_surface_content_selector()).is_none()
    });
}

#[test]
fn pasting_multiple_lines_asks_before_it_reaches_the_terminal() {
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
    repository_mount::wait_until(window, "terminal surface never appeared", |window| {
        support::bounds(window, first_terminal_surface_content_selector()).is_some()
    });
    click_support::click(window, first_terminal_surface_content_selector());

    window.write_to_clipboard(ClipboardItem::new_string("echo one\necho two\n".to_owned()));
    window.simulate_keystrokes(paste_shortcut());
    repository_mount::wait_until(window, "the paste question never appeared", |window| {
        support::bounds(window, TERMINAL_PASTE_SELECTOR.to_owned()).is_some()
    });
    window.simulate_keystrokes("escape");
    repository_mount::wait_until(window, "escape never answered the paste question", |window| {
        support::bounds(window, TERMINAL_PASTE_SELECTOR.to_owned()).is_none()
    });

    window.simulate_keystrokes(paste_shortcut());
    repository_mount::wait_until(window, "the terminal never got the keyboard back", |window| {
        support::bounds(window, TERMINAL_PASTE_SELECTOR.to_owned()).is_some()
    });
}

#[test]
fn quitting_with_new_pull_request_text_and_a_running_program_names_the_text() {
    let (tokio, root) = fixture();
    let mut cx = TestAppContext::single();
    cx.executor().allow_parking();
    let tracker: Rc<RefCell<Vec<Session>>> = Rc::new(RefCell::new(Vec::new()));
    let (shell, _dashboard, window) = repository_mount::mount_with_terminal_sessions(
        &mut cx,
        &tokio,
        root.path(),
        Rc::clone(&tracker),
    );

    repository_mount::wait_until(window, "terminal footer toggle never appeared", |window| {
        support::bounds(window, TERMINAL_FOOTER_TOGGLE_ID.to_owned()).is_some()
    });
    click_support::click(window, TERMINAL_FOOTER_TOGGLE_ID.to_owned());
    repository_mount::wait_until(window, "the terminal session was never tracked", |_window| {
        !tracker.borrow().is_empty()
    });
    let session = tracker.borrow()[0].clone();
    make_busy(&session);

    let view = shell
        .read_with(&*window, |shell, _| shell.repository_view().cloned())
        .expect("repository view");
    view.update(window, |view, cx| view.show_subview(RepositorySubview::PullRequests, cx));
    repository_mount::wait_until(window, "the local section never appeared", |window| {
        support::bounds(window, REPO_PR_LOCAL_OPEN_ID.to_owned()).is_some()
    });
    click_support::click(window, REPO_PR_LOCAL_OPEN_ID.to_owned());
    click_support::click(window, REPO_PR_LOCAL_TITLE_ID.to_owned());
    window.simulate_input("half a title");

    window.dispatch_action(QuitApplication);
    repository_mount::wait_until(window, "the quit question never appeared", |window| {
        support::bounds(window, TERMINAL_QUIT_CONFIRMATION.selector.to_owned()).is_some()
    });
    let unsent = view.read_with(&*window, |view, _| view.bar_unsent_text());
    assert_eq!(unsent, [copy::REVIEW_UNSENT_NEW_PULL_REQUEST]);
}

#[test]
fn closing_a_busy_tab_with_new_pull_request_text_asks_once_about_both() {
    let (tokio, root) = fixture();
    let mut cx = TestAppContext::single();
    cx.executor().allow_parking();
    let tracker: Rc<RefCell<Vec<Session>>> = Rc::new(RefCell::new(Vec::new()));
    let (shell, _dashboard, window) = repository_mount::mount_with_terminal_sessions(
        &mut cx,
        &tokio,
        root.path(),
        Rc::clone(&tracker),
    );

    repository_mount::wait_until(window, "terminal footer toggle never appeared", |window| {
        support::bounds(window, TERMINAL_FOOTER_TOGGLE_ID.to_owned()).is_some()
    });
    click_support::click(window, TERMINAL_FOOTER_TOGGLE_ID.to_owned());
    repository_mount::wait_until(window, "the terminal session was never tracked", |_window| {
        !tracker.borrow().is_empty()
    });
    let session = tracker.borrow()[0].clone();
    make_busy(&session);

    let view = shell
        .read_with(&*window, |shell, _| shell.repository_view().cloned())
        .expect("repository view");
    view.update(window, |view, cx| view.show_subview(RepositorySubview::PullRequests, cx));
    repository_mount::wait_until(window, "the local section never appeared", |window| {
        support::bounds(window, REPO_PR_LOCAL_OPEN_ID.to_owned()).is_some()
    });
    click_support::click(window, REPO_PR_LOCAL_OPEN_ID.to_owned());
    click_support::click(window, REPO_PR_LOCAL_TITLE_ID.to_owned());
    window.simulate_input("half a title");
    window.simulate_keystrokes("escape");

    click_support::click(window, tab_close_id(REPOSITORY_TAB_INDEX).to_string());
    repository_mount::wait_until(window, "the busy question never appeared", |window| {
        support::bounds(window, TERMINAL_CLOSE_TAB_CONFIRMATION.selector.to_owned()).is_some()
    });
    assert!(support::bounds(window, REVIEW_UNSENT_CONFIRMATION.selector.to_owned()).is_none());
    let unsent = view.read_with(&*window, |view, _| view.bar_unsent_text());
    assert_eq!(unsent, [copy::REVIEW_UNSENT_NEW_PULL_REQUEST]);
}
