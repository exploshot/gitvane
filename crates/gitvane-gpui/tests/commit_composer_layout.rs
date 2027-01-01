use std::collections::BTreeSet;

use gitvane_gpui::copy::GROUP_UNTRACKED;
use gitvane_gpui::element_ids::{
    COMPOSER_AMEND_ID, COMPOSER_COMMIT_ID, COMPOSER_FOLD_ID, COMPOSER_FOLDED_ID, COMPOSER_SELECTOR,
    COMPOSER_SUMMARY_ID, WORKING_LIST_ID, WORKING_PANEL_SELECTOR, working_group_selector,
    working_row_selector,
};
use gitvane_gpui::model::RepositoryShortcut;
use gpui::{
    Bounds, Modifiers, Pixels, Point, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext,
    point, px, size,
};
use tokio::runtime::Runtime;

use crate::click_support;
use crate::git_fixture::git;
use crate::repository_mount;
use crate::support;

const WINDOW_WIDTH_PX: f32 = 1100.0;
const WINDOW_HEIGHT_PX: f32 = 700.0;
const UNTRACKED_FILES: usize = 8;
const WHEEL_STEPS: usize = 20;
const LONG_LIST_FILES: usize = 5_000;
const UNTRACKED_ONLY_FILES: usize = 8;

fn fixture() -> (tempfile::TempDir, std::path::PathBuf) {
    let root = tempfile::tempdir().expect("directory");
    let repository = repository_mount::init_repository(root.path());
    repository_mount::commit_files(&repository, &[("a.txt".to_owned(), "a\n".to_owned())], "root");
    (root, repository)
}

#[test]
fn the_reserved_amend_note_keeps_the_commit_button_inside_a_1100x700_window() {
    let (root, _repository) = fixture();
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_shell, _dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());

    window.simulate_resize(size(px(WINDOW_WIDTH_PX), px(WINDOW_HEIGHT_PX)));
    support::redraw(window);
    assert!(
        support::bounds(window, WORKING_PANEL_SELECTOR.to_owned()).is_some(),
        "working panel never rendered"
    );

    click_support::click(window, COMPOSER_AMEND_ID.to_owned());
    support::redraw(window);

    let button = support::bounds(window, COMPOSER_COMMIT_ID.to_owned())
        .expect("commit button never rendered while amending");
    let bottom = f32::from(button.bottom());
    assert!(
        bottom <= WINDOW_HEIGHT_PX,
        "commit button bottom {bottom} exceeds the {WINDOW_HEIGHT_PX}px window"
    );
}

#[test]
fn every_changed_file_of_a_small_window_can_be_scrolled_above_the_commit_form() {
    let (root, repository) = fixture();
    for index in 0..UNTRACKED_FILES {
        std::fs::write(repository.join(format!("untracked-{index}")), "new\n").expect("new file");
    }
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_shell, _dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    window.simulate_resize(size(px(WINDOW_WIDTH_PX), px(WINDOW_HEIGHT_PX)));
    repository_mount::wait_until(window, "the changed files", |window| {
        support::bounds(window, working_row_selector(0)).is_some()
    });

    let mut reached = BTreeSet::new();
    for _ in 0..WHEEL_STEPS {
        support::redraw(window);
        let list = support::bounds(window, WORKING_LIST_ID.to_owned()).expect("file list");
        let form = support::bounds(window, COMPOSER_SELECTOR.to_owned()).expect("commit form");
        assert!(list.bottom() <= form.top(), "list {list:?} under the form {form:?}");
        reached.extend((0..UNTRACKED_FILES).filter(|index| {
            support::bounds(window, working_row_selector(*index))
                .is_some_and(|row| row.top() >= list.top() && row.bottom() <= list.bottom())
        }));
        window.simulate_event(ScrollEvent {
            position: list.center(),
            delta: ScrollDelta::Lines(point(0.0, -1.0)),
            ..Default::default()
        });
    }
    assert_eq!(reached, (0..UNTRACKED_FILES).collect::<BTreeSet<_>>());
}

fn wheel_to_row(
    window: &mut VisualTestContext,
    row: usize,
    aim: impl Fn(&mut VisualTestContext, Bounds<Pixels>) -> Point<Pixels>,
) -> bool {
    for _ in 0..WHEEL_STEPS {
        support::redraw(window);
        let list = support::bounds(window, WORKING_LIST_ID.to_owned()).expect("file list");
        if support::bounds(window, working_row_selector(row))
            .is_some_and(|row| row.top() >= list.top() && row.bottom() <= list.bottom())
        {
            return true;
        }
        let position = aim(window, list);
        window.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Lines(point(0.0, -1.0)),
            ..Default::default()
        });
    }
    false
}

#[test]
fn wheeling_over_the_untracked_heading_scrolls_the_list_to_its_last_file() {
    let (root, repository) = fixture();
    for index in 0..UNTRACKED_ONLY_FILES {
        std::fs::write(repository.join(format!("file{index}.txt")), "new\n").expect("new file");
    }
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_shell, _dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    window.simulate_resize(size(px(WINDOW_WIDTH_PX), px(WINDOW_HEIGHT_PX)));
    repository_mount::wait_until(window, "the untracked files", |window| {
        support::bounds(window, working_row_selector(0)).is_some()
    });

    let heading = support::bounds(window, working_group_selector(GROUP_UNTRACKED.as_str()))
        .expect("untracked heading never rendered");
    let last = UNTRACKED_ONLY_FILES - 1;
    let reached_last = wheel_to_row(window, last, |_, _| heading.center());
    assert!(
        reached_last,
        "file{last}.txt never scrolled into the list's visible bounds while wheeling over \
         the \"{GROUP_UNTRACKED}\" heading"
    );

    let button = support::bounds(window, COMPOSER_COMMIT_ID.to_owned())
        .expect("commit button never rendered");
    let bottom = f32::from(button.bottom());
    assert!(bottom <= WINDOW_HEIGHT_PX, "commit button bottom {bottom} exceeds the window");
}

const SCROLLBAR_EDGE_MARGIN_PX: f32 = 3.0;

#[test]
fn wheeling_over_the_overlay_scrollbar_track_scrolls_the_list_to_its_last_file() {
    let (root, repository) = fixture();
    for index in 0..UNTRACKED_ONLY_FILES {
        std::fs::write(repository.join(format!("thumb{index}.txt")), "new\n").expect("new file");
    }
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_shell, _dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    window.simulate_resize(size(px(WINDOW_WIDTH_PX), px(WINDOW_HEIGHT_PX)));
    repository_mount::wait_until(window, "the untracked files", |window| {
        support::bounds(window, working_row_selector(0)).is_some()
    });

    let last = UNTRACKED_ONLY_FILES - 1;
    let reached_last = wheel_to_row(window, last, |window, list| {
        let thumb = point(list.right() - px(SCROLLBAR_EDGE_MARGIN_PX), list.center().y);
        window.simulate_mouse_move(thumb, None, Modifiers::default());
        thumb
    });
    assert!(
        reached_last,
        "file{last}.txt never scrolled into the list's visible bounds while wheeling over \
         the overlay scrollbar's track"
    );
}

#[test]
fn a_long_list_stays_inside_the_panel_and_draws_only_its_window() {
    let (root, repository) = fixture();
    for index in 0..LONG_LIST_FILES {
        std::fs::write(repository.join(format!("untracked-{index}")), "new\n").expect("new file");
    }
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (shell, _dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    window.simulate_resize(size(px(WINDOW_WIDTH_PX), px(WINDOW_HEIGHT_PX)));
    repository_mount::wait_until(window, "the changed files", |window| {
        support::bounds(window, working_row_selector(0)).is_some()
    });
    support::redraw(window);

    let changes = shell.read_with(&*window, |shell, cx| {
        let view = shell.repository_view().expect("repository").read(cx);
        view.footer_branch(cx).map(|branch| branch.changes)
    });
    assert_eq!(changes, Some(LONG_LIST_FILES));
    let mut bounds = |selector: &str| {
        support::bounds(window, selector.to_owned()).expect("element never rendered")
    };
    let panel = bounds(WORKING_PANEL_SELECTOR);
    let list = bounds(WORKING_LIST_ID);
    let composer = bounds(COMPOSER_SELECTOR);
    assert!(f32::from(panel.bottom()) <= WINDOW_HEIGHT_PX, "panel {panel:?}");
    assert!(list.bottom() <= composer.top(), "list {list:?} under the form {composer:?}");
    assert!(composer.bottom() <= panel.bottom(), "form {composer:?} outside {panel:?}");
    assert!(support::bounds(window, working_row_selector(LONG_LIST_FILES - 1)).is_none());
}

#[test]
fn folding_keeps_the_typed_message_and_the_commit_shortcut_only_opens_the_section() {
    let (root, repository) = fixture();
    git(&repository, &["config", "user.name", "Ada"]);
    git(&repository, &["config", "user.email", "ada@example.com"]);
    std::fs::write(repository.join("staged.txt"), "new\n").expect("new file");
    git(&repository, &["add", "staged.txt"]);
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (shell, _dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    window.simulate_resize(size(px(WINDOW_WIDTH_PX), px(WINDOW_HEIGHT_PX)));
    repository_mount::wait_until(window, "the staged file", |window| {
        support::bounds(window, working_row_selector(0)).is_some()
    });
    click_support::click(window, COMPOSER_SUMMARY_ID.to_owned());
    window.simulate_input("kept while folded");

    click_support::click(window, COMPOSER_FOLD_ID.to_owned());
    support::redraw(window);
    assert!(support::bounds(window, COMPOSER_FOLDED_ID.to_owned()).is_some());
    assert!(support::bounds(window, COMPOSER_COMMIT_ID.to_owned()).is_none());

    let view =
        shell.read_with(&*window, |shell, _| shell.repository_view().cloned()).expect("repository");
    view.update(window, |view, cx| view.shortcut(RepositoryShortcut::Commit, cx));
    support::redraw(window);
    assert!(support::bounds(window, COMPOSER_COMMIT_ID.to_owned()).is_some());
    assert_eq!(git(&repository, &["log", "-1", "--format=%s"]), "root");

    view.update(window, |view, cx| view.shortcut(RepositoryShortcut::Commit, cx));
    repository_mount::wait_until(window, "the commit", |_| {
        git(&repository, &["log", "-1", "--format=%s"]) == "kept while folded"
    });
}
