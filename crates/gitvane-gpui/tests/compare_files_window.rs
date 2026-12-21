use gitvane_gpui::element_ids::{compare_file_id, ref_row_selector};
use gitvane_gpui::theme;
use gpui::{Modifiers, ScrollDelta, ScrollEvent, TestAppContext, point, px};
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
