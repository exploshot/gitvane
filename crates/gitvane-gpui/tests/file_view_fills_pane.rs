use gitvane_gpui::element_ids::{
    DIFF_FOCUS_ID, DIFF_MODE_FILE_ID, FILE_VIEW_INPUT_SELECTOR, commit_row_selector,
};
use gpui::{TestAppContext, px};
use tokio::runtime::Runtime;

use crate::{click_support, git_fixture, repository_mount, support};

const PATH: &str = "src/lib.rs";
const MIN_FILLED_HEIGHT_PX: f32 = 400.0;

fn long_source(marker: &str) -> String {
    (0..60).map(|line| format!("fn line_{line}() {{ /* {marker} */ }}\n")).collect()
}

#[test]
fn the_file_view_fills_the_diff_pane_height() {
    let root = tempfile::tempdir().expect("root");
    let repository = repository_mount::init_repository(root.path());
    repository_mount::commit_files(
        &repository,
        &[(PATH.to_owned(), long_source("before"))],
        "baseline",
    );
    repository_mount::commit_files(&repository, &[(PATH.to_owned(), long_source("after"))], "edit");
    let head = git_fixture::git(&repository, &["rev-parse", "HEAD"]);
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_shell, _dashboard, window, messages) =
        repository_mount::mount_with_messages(&mut cx, &tokio, root.path());
    repository_mount::wait_until(window, "the commit row never rendered", |window| {
        support::bounds(window, commit_row_selector(&head)).is_some()
    });
    click_support::click(window, commit_row_selector(&head));
    repository_mount::wait_until(window, "the file mode toggle never rendered", |window| {
        support::bounds(window, DIFF_MODE_FILE_ID.to_owned()).is_some()
    });
    click_support::click(window, DIFF_MODE_FILE_ID.to_owned());
    repository_mount::wait_until(window, "the file view input never rendered", |window| {
        support::bounds(window, FILE_VIEW_INPUT_SELECTOR.to_owned()).is_some()
    });
    click_support::click(window, DIFF_FOCUS_ID.to_owned());
    let shown: Vec<_> = messages.read_with(&*window, |messages, _| {
        messages.entries().iter().map(|entry| entry.summary.clone()).collect()
    });
    let unfilled = format!("the file view never filled the focused pane, messages: {shown:?}");
    repository_mount::wait_until(window, &unfilled, |window| {
        support::bounds(window, FILE_VIEW_INPUT_SELECTOR.to_owned())
            .is_some_and(|input| input.size.height > px(MIN_FILLED_HEIGHT_PX))
    });
}
