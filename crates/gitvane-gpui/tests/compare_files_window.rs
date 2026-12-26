use gitvane_gpui::element_ids::{
    GRAPH_LIST_SELECTOR, KEY_ESCAPE, STASH_PAGE_SELECTOR, VIEW_HISTORY_ID, compare_file_id,
    ref_row_selector,
};
use gitvane_gpui::model::CompareBasis;
use gitvane_gpui::runtime::RepositoryRuntime;
use gitvane_gpui::theme;
use gpui::{Modifiers, ScrollDelta, ScrollEvent, TestAppContext, point, px, size};
use std::sync::Arc;
use tokio::runtime::Runtime;

use crate::{git_fixture, repository_mount, support};

const TOTAL_FILES: usize = 240;
const FAR_INDEX: usize = TOTAL_FILES - 5;
const SCROLL_PIXELS: f32 = 100_000.0;
const STASH_ID: &str = "stash:0";

#[test]
fn repository_diff_file_list_reveals_files_beyond_the_old_cap_on_scroll() {
    let root = tempfile::tempdir().expect("root");
    let repository = repository_mount::init_repository(root.path());
    let files: Vec<_> = (0..TOTAL_FILES)
        .map(|index| (format!("file-{index:04}.rs"), "before\n".to_owned()))
        .collect();
    assert!(files.len() > theme::SOURCE_LIST_MAX_ROWS);
    repository_mount::commit_files(&repository, &files, "baseline");
    for (path, _) in &files {
        std::fs::write(repository.join(path), "after\n").expect("modified file");
    }
    git_fixture::git(&repository, &["stash", "push", "--quiet", "-m", "many files"]);
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (shell, _dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    let view = shell
        .read_with(&*window, |shell, _| shell.repository_view().cloned())
        .expect("repository view");
    repository_mount::wait_until(window, "stash never loaded", |window| {
        support::bounds(window, ref_row_selector(STASH_ID)).is_some()
    });
    view.update(window, |view, cx| view.select(STASH_ID, cx));
    repository_mount::wait_until(window, "stash diff never loaded", |window| {
        view.read_with(&*window, |view, _| view.diff_paths().len() == files.len())
            && support::bounds(window, compare_file_id(0).to_string()).is_some()
    });
    assert!(
        support::bounds(window, compare_file_id(FAR_INDEX).to_string()).is_none(),
        "a far file is rendered before scrolling"
    );
    let first = support::bounds(window, compare_file_id(0).to_string()).expect("first file");
    window.simulate_mouse_move(first.center(), None, Modifiers::none());
    window.simulate_event(ScrollEvent {
        position: first.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-SCROLL_PIXELS))),
        ..ScrollEvent::default()
    });
    support::redraw(window);
    assert!(
        support::bounds(window, compare_file_id(FAR_INDEX).to_string()).is_some(),
        "repository diff_file_list cannot reveal a file beyond the old row cap"
    );
}

#[test]
fn compare_ref_pickers_load_the_diff_between_the_selected_named_refs() {
    use gitvane_gpui::element_ids::{
        COMPARE_LOAD_ID, HISTORY_ACTIONS_ID, HISTORY_COMPARE_FORM_MENU_ID, choice_id,
        select_trigger_selector,
    };
    let root = tempfile::tempdir().expect("root");
    let repository = repository_mount::init_repository(root.path());
    repository_mount::commit_files(
        &repository,
        &[("a.txt".to_owned(), "before\n".to_owned())],
        "before",
    );
    git_fixture::git(&repository, &["branch", "before"]);
    repository_mount::commit_files(
        &repository,
        &[("a.txt".to_owned(), "after\n".to_owned())],
        "after",
    );
    let tokio = Runtime::new().expect("runtime");
    let mut cx = TestAppContext::single();
    let (shell, _, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    let view =
        shell.read_with(&*window, |shell, _| shell.repository_view().cloned()).expect("view");
    let refs = view.read_with(&*window, |view, _| view.palette_refs());
    assert_eq!(refs.len(), 2);
    crate::click_support::click(window, HISTORY_ACTIONS_ID.to_owned());
    support::redraw(window);
    crate::click_support::click(window, HISTORY_COMPARE_FORM_MENU_ID.to_owned());
    support::redraw(window);
    for (picker, index) in [("compare-old-ref-picker", 0), ("compare-new-ref-picker", 1)] {
        crate::click_support::click(window, select_trigger_selector(picker));
        support::redraw(window);
        crate::click_support::click(window, choice_id(picker, index).to_string());
        support::redraw(window);
    }
    crate::click_support::click(window, COMPARE_LOAD_ID.to_owned());
    repository_mount::wait_until(window, "selected refs never produced a diff", |window| {
        view.read_with(&*window, |view, _| view.diff_paths() == ["a.txt"])
    });
}

#[test]
fn compare_ref_picker_windows_rows_and_scrolls_to_the_last_reference() {
    use gitvane_gpui::element_ids::{
        HISTORY_ACTIONS_ID, HISTORY_COMPARE_FORM_MENU_ID, choice_id, select_trigger_selector,
    };
    let root = tempfile::tempdir().expect("root");
    let repository = repository_mount::init_repository(root.path());
    repository_mount::commit_files(&repository, &[("a".into(), "a".into())], "baseline");
    for index in 0..TOTAL_FILES {
        git_fixture::git(&repository, &["tag", &format!("tag-{index:04}")]);
    }
    let tokio = Runtime::new().expect("runtime");
    let mut cx = TestAppContext::single();
    let (shell, _, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    repository_mount::wait_until(window, "tags never loaded", |window| {
        shell.read_with(&*window, |shell, cx| {
            shell.repository_view().expect("view").read(cx).palette_refs().len() == TOTAL_FILES + 1
        })
    });
    crate::click_support::click(window, HISTORY_ACTIONS_ID.to_owned());
    support::redraw(window);
    crate::click_support::click(window, HISTORY_COMPARE_FORM_MENU_ID.to_owned());
    support::redraw(window);
    let picker = "compare-old-ref-picker";
    crate::click_support::click(window, select_trigger_selector(picker));
    support::redraw(window);
    let last = choice_id(picker, TOTAL_FILES).to_string();
    assert_eq!(git_fixture::git(&repository, &["tag", "--list"]).lines().count(), TOTAL_FILES);
    assert!(support::bounds(window, last.clone()).is_none());
    let first = support::bounds(window, choice_id(picker, 0).to_string()).expect("first ref");
    window.simulate_mouse_move(first.center(), None, Modifiers::none());
    window.simulate_event(ScrollEvent {
        position: first.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-SCROLL_PIXELS))),
        ..ScrollEvent::default()
    });
    support::redraw(window);
    assert!(support::bounds(window, last.clone()).is_some());
    crate::click_support::click(window, last);
    support::redraw(window);
    assert!(support::bounds(window, choice_id(picker, 0).to_string()).is_none());
}

#[test]
fn history_tab_and_escape_return_from_stash_to_graph() {
    const WINDOW_WIDTH_PX: f32 = 1920.0;
    const WINDOW_HEIGHT_PX: f32 = 1080.0;
    let root = tempfile::tempdir().expect("root");
    let repository = repository_mount::init_repository(root.path());
    let path = "a.txt";
    repository_mount::commit_files(
        &repository,
        &[(path.to_owned(), "before\n".to_owned())],
        "baseline",
    );
    std::fs::write(repository.join(path), "after\n").expect("modified file");
    git_fixture::git(&repository, &["stash", "push", "--quiet", "-m", "work"]);
    let tokio = Runtime::new().expect("runtime");
    let mut cx = TestAppContext::single();
    let (shell, _, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    window.simulate_resize(size(px(WINDOW_WIDTH_PX), px(WINDOW_HEIGHT_PX)));
    let view =
        shell.read_with(&*window, |shell, _| shell.repository_view().cloned()).expect("view");
    repository_mount::wait_until(window, "stash never loaded", |window| {
        support::bounds(window, ref_row_selector(STASH_ID)).is_some()
    });
    for escape in [false, true] {
        crate::click_support::click(window, ref_row_selector(STASH_ID));
        repository_mount::wait_until(window, "stash page never opened", |window| {
            support::bounds(window, STASH_PAGE_SELECTOR.to_owned()).is_some()
                && !view.read_with(&*window, |view, _| view.diff_paths().is_empty())
        });
        if escape {
            window.simulate_keystrokes(KEY_ESCAPE);
        } else {
            crate::click_support::click(window, VIEW_HISTORY_ID.to_owned());
        }
        repository_mount::wait_until(window, "stash page did not return to graph", |window| {
            support::bounds(window, STASH_PAGE_SELECTOR.to_owned()).is_none()
                && support::bounds(window, GRAPH_LIST_SELECTOR.to_owned()).is_some()
        });
        assert!(view.read_with(&*window, |view, _| view.diff_paths().is_empty()));
    }
}

#[test]
fn branches_that_went_apart_can_show_only_the_changes_since_they_split() {
    let root = tempfile::tempdir().expect("root");
    let repository = repository_mount::init_repository(root.path());
    let file = |name: &str| vec![(name.to_owned(), format!("{name}\n"))];
    repository_mount::commit_files(&repository, &file("base.rs"), "baseline");
    git_fixture::git(&repository, &["branch", "other"]);
    repository_mount::commit_files(&repository, &file("ours.rs"), "ours");
    git_fixture::git(&repository, &["branch", "ours"]);
    git_fixture::git(&repository, &["checkout", "--quiet", "other"]);
    repository_mount::commit_files(&repository, &file("theirs.rs"), "theirs");
    let tokio = Runtime::new().expect("tokio runtime");
    let data = tempfile::tempdir().expect("data");
    let database = Arc::new(store::open_app_sql_store(data.path()).expect("app store"));
    let session = support::open_session(&tokio, database);
    let repository =
        tokio.block_on(session.open_repository(repository.clone())).expect("opened repository");
    let runtime = RepositoryRuntime::new(tokio.handle().clone(), session);
    let paths = |basis| {
        let compared = runtime.compare_files(
            repository.clone(),
            "ours".to_owned(),
            "other".to_owned(),
            None,
            basis,
        );
        let summary = tokio.block_on(compared).expect("comparison");
        summary
            .files
            .into_iter()
            .filter_map(|file| file.new_path.or(file.old_path))
            .collect::<Vec<_>>()
    };
    assert_eq!(paths(CompareBasis::SinceSplit), ["theirs.rs"]);
    assert_eq!(paths(CompareBasis::Direct).len(), 2);
}
