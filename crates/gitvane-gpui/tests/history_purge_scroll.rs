use gitvane_gpui::element_ids::{
    HISTORY_ACTIONS_ID, HISTORY_PURGE_MENU_ID, PURGE_PANEL_SELECTOR, PURGE_PREVIEW_ID,
};
use gpui::{ScrollDelta, ScrollEvent, TestAppContext, point, px, size};
use tokio::runtime::Runtime;

use crate::click_support;
use crate::repository_mount;
use crate::support;

const WINDOW_WIDTH_PX: f32 = 1100.0;
const WINDOW_HEIGHT_PX: f32 = 700.0;
const WHEEL_STEPS: usize = 40;

#[test]
fn the_purge_panel_scrolls_its_preview_button_inside_a_1100x700_window() {
    let root = tempfile::tempdir().expect("root");
    let repository = repository_mount::init_repository(root.path());
    repository_mount::commit_files(&repository, &[("a.txt".to_owned(), "a\n".to_owned())], "root");
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_shell, _dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    window.simulate_resize(size(px(WINDOW_WIDTH_PX), px(WINDOW_HEIGHT_PX)));
    support::redraw(window);

    click_support::click(window, HISTORY_ACTIONS_ID.to_owned());
    support::redraw(window);
    click_support::click(window, HISTORY_PURGE_MENU_ID.to_owned());
    support::redraw(window);

    let panel = support::bounds(window, PURGE_PANEL_SELECTOR.to_owned()).expect("purge panel");
    let mut reached = false;
    for _ in 0..WHEEL_STEPS {
        support::redraw(window);
        if let Some(button) = support::bounds(window, PURGE_PREVIEW_ID.to_owned()) {
            let bottom = f32::from(button.bottom());
            if bottom <= WINDOW_HEIGHT_PX {
                reached = true;
                break;
            }
        }
        window.simulate_event(ScrollEvent {
            position: panel.center(),
            delta: ScrollDelta::Lines(point(0.0, -1.0)),
            ..Default::default()
        });
    }
    assert!(
        reached,
        "the preview button never scrolled inside the {WINDOW_HEIGHT_PX}px window by wheel"
    );
}
