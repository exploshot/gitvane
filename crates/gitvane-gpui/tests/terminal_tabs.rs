use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gitvane_gpui::model::{
    AgentFolder, AgentFolders, TerminalOpenRequest, TerminalTabStatus, TerminalTabs,
    take_whole_lines,
};
use gitvane_terminal::{GridSize, KeyCode, KeyModifiers, KeyPress, Session};
use shared_types::IsolationClass;

const POLL_BUDGET: Duration = Duration::from_secs(5);

fn request() -> TerminalOpenRequest {
    TerminalOpenRequest {
        agent_folder: Default::default(),
        directory: PathBuf::from("."),
        size: GridSize { columns: 80, rows: 24, cell_width: 8, cell_height: 16 },
        descriptor_limit: None,
        environment: Vec::new(),
        shell: Some(PathBuf::from("/bin/sh")),
    }
}

fn send_line(session: &Session, text: &str) {
    session.send_text(text, true).expect("text is accepted as input");
    session
        .send_key(KeyPress { code: KeyCode::Enter, modifiers: KeyModifiers::default() })
        .expect("enter is accepted as input");
}

#[test]
fn open_close_activates_the_remaining_tab() {
    let mut tabs = TerminalTabs::new();
    let first = tabs.open(request()).expect("first tab opens");
    let second = tabs.open(request()).expect("second tab opens");
    assert_eq!(tabs.len(), 2);
    assert_eq!(tabs.active_id(), Some(second));

    tabs.close(second);
    assert_eq!(tabs.len(), 1);
    assert_eq!(tabs.active_id(), Some(first));
}

#[test]
fn a_place_finds_its_tab_again_and_prefers_the_active_one() {
    let mut tabs = TerminalTabs::new();
    let first = tabs.open(request()).expect("first tab opens");
    let second = tabs.open(request()).expect("second tab opens");

    assert_eq!(tabs.in_directory(Path::new(".")), Some(second));
    tabs.activate(first);
    assert_eq!(tabs.in_directory(Path::new(".")), Some(first));
    assert_eq!(tabs.in_directory(Path::new("elsewhere")), None);
}

#[test]
fn newly_opened_tab_is_running_but_not_busy() {
    let mut tabs = TerminalTabs::new();
    let id = tabs.open(request()).expect("tab opens");
    let tab = tabs.tab(id).expect("tab exists");
    assert_eq!(tab.status(), &TerminalTabStatus::Running);
    assert!(!tab.is_busy(), "an idle shell prompt is not a running program");
}

#[test]
fn rename_then_blank_restores_the_default_name() {
    let mut tabs = TerminalTabs::new();
    let id = tabs.open(request()).expect("tab opens");
    let default_name = tabs.tab(id).expect("tab exists").name();

    tabs.rename(id, "build".to_owned());
    assert_eq!(tabs.tab(id).expect("tab exists").name(), "build");

    tabs.rename(id, "   ".to_owned());
    assert_eq!(tabs.tab(id).expect("tab exists").name(), default_name);
}

#[test]
fn next_and_previous_wrap_around_two_tabs() {
    let mut tabs = TerminalTabs::new();
    let first = tabs.open(request()).expect("first tab opens");
    let second = tabs.open(request()).expect("second tab opens");
    tabs.activate(first);

    tabs.previous();
    assert_eq!(tabs.active_id(), Some(second));

    tabs.next();
    assert_eq!(tabs.active_id(), Some(first));
}

#[test]
fn exiting_the_shell_marks_the_tab_ended() {
    let mut tabs = TerminalTabs::new();
    let id = tabs.open(request()).expect("tab opens");
    let session = tabs.tab(id).expect("tab exists").session().expect("session exists").clone();
    send_line(&session, "exit");

    let deadline = Instant::now() + POLL_BUDGET;
    while Instant::now() < deadline && !session.is_ended() {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(session.is_ended(), "shell did not exit within the poll budget");

    tabs.poll(id);
    assert!(matches!(tabs.tab(id).expect("tab exists").status(), TerminalTabStatus::Ended(_)));
    assert!(!tabs.tab(id).expect("tab exists").is_busy());
}

#[test]
fn a_running_foreground_program_makes_the_tab_busy() {
    let mut tabs = TerminalTabs::new();
    let id = tabs.open(request()).expect("tab opens");
    let session = tabs.tab(id).expect("tab exists").session().expect("session exists").clone();
    send_line(&session, "sleep 2");

    let deadline = Instant::now() + POLL_BUDGET;
    while Instant::now() < deadline && !tabs.tab(id).expect("tab exists").is_busy() {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        tabs.tab(id).expect("tab exists").is_busy(),
        "a running foreground program was not detected as busy"
    );
}

#[test]
fn small_scroll_deltas_add_up_to_whole_lines_and_keep_the_rest() {
    let (mut remainder, mut total) = (0.0, 0);
    for _ in 0..8 {
        let (lines, rest) = take_whole_lines(remainder, 0.25);
        remainder = rest;
        total += lines;
    }
    assert_eq!((total, remainder), (2, 0.0));
    assert_eq!(take_whole_lines(0.5, -2.0), (-1, -0.5));
}

#[test]
fn an_agent_folder_has_a_terminal_only_for_runs_on_this_computer() {
    let inside = |name: &str| Path::new(git_engine::AGENT_WORKTREE_DIRECTORY).join(name);
    let run = |name: &str, isolation| AgentFolder { path: inside(name), isolation, working: true };
    let mut folders = AgentFolders::default();
    assert!(!folders.allows_terminal(&inside("host")));
    assert!(folders.allows_terminal(Path::new("/work/linked")));
    folders.learn([
        run("host", IsolationClass::Host),
        run("vm", IsolationClass::MicroVm),
        run("vm", IsolationClass::Host),
    ]);
    assert!(folders.allows_terminal(&inside("host")));
    assert!(!folders.allows_terminal(&inside("vm")));
    assert!(folders.is_working(&inside("host")));
    folders.learn([]);
    assert!(folders.allows_terminal(&inside("host")));
    assert!(!folders.is_working(&inside("host")));
}

#[cfg(unix)]
#[test]
fn a_run_folder_swapped_for_a_link_into_a_microvm_folder_is_refused() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap().join(git_engine::AGENT_WORKTREE_DIRECTORY);
    let (host, contained) = (root.join("host"), root.join("vm"));
    std::fs::create_dir_all(&host).unwrap();
    std::fs::create_dir_all(&contained).unwrap();
    let run = |path: &Path, isolation| AgentFolder { path: path.into(), isolation, working: false };
    let mut folders = AgentFolders::default();
    folders.learn([run(&host, IsolationClass::Host), run(&contained, IsolationClass::MicroVm)]);
    assert!(folders.access(&host).is_some());
    let link = scratch.path().join("plain");
    std::os::unix::fs::symlink(&contained, &link).unwrap();
    assert!(folders.access(&link).is_none());
    std::fs::remove_dir(&host).unwrap();
    std::os::unix::fs::symlink(&contained, &host).unwrap();
    assert!(folders.access(&host).is_none());
}

#[test]
fn a_folder_is_written_by_its_shell_until_that_shell_is_gone() {
    let mut tabs = TerminalTabs::new();
    let id = tabs.open(request()).expect("tab opens");
    let folder = Path::new(".");

    assert!(tabs.writers().write_in(folder));
    assert!(!tabs.writers().write_in(Path::new("elsewhere")));

    tabs.close(id);
    let deadline = Instant::now() + POLL_BUDGET;
    while tabs.writers().write_in(folder) {
        assert!(Instant::now() < deadline, "the closed shell was never reaped");
        std::thread::sleep(Duration::from_millis(10));
    }
}
