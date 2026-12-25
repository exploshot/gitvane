use gitvane_gpui::element_ids::{COMPOSER_AMEND_ID, COMPOSER_COMMIT_ID, WORKING_PANEL_SELECTOR};
use gpui::{TestAppContext, px, size};
use tokio::runtime::Runtime;

use crate::click_support;
use crate::repository_mount;
use crate::support;

const WINDOW_WIDTH_PX: f32 = 1100.0;
const WINDOW_HEIGHT_PX: f32 = 700.0;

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
